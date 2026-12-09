//! Trim at Crossings: remove the stretch of a path between the places where other paths, or the
//! path itself, cross it. The command takes the stretch at a point, every stretch a rectangle
//! touches, or every stretch a line through some points crosses. It works on every path that can
//! be edited, selected or not. What it removes is worked out by
//! [`vectorcraft_tools::addons::trim::plan`], which the tool also uses to show it beforehand.

use std::collections::HashSet;

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::addons::trim::plan::{self, Limits, Pick, Stretches};

use super::super::super::draw2::replace_with_pieces;
use super::super::super::pathops::Beside;
use super::super::super::{CommandSpec, bad, cmd, finite_numbers, has_doc, number_or, switch_or};
use crate::{Result, Session};

#[cfg(test)]
mod tests;

mod profiles;

/// The undo step's name.
const LABEL: &str = "Trim at Crossings";
/// How near `at` a path counts as under it by default (pt), and the most.
const TOLERANCE: f64 = 3.0;
const MAX_TOLERANCE: f64 = 100.0;
/// Most points of `points`.
const MAX_POINTS: usize = 100_000;
/// The farthest coordinate the command takes.
const MAX_COORD: f64 = 1e7;

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.trim",
        "Trim at Crossings",
        [],
        None,
        "{at: [x, y], tolerance?: pt 0..100 (3; how near `at` a path counts as under it), preferSelected?: bool (false), join?: bool (true), joinEnds?: false | true | {sameLayer?, sameStyle?} (false), selectResult?: bool (false), splitProfiles?: bool (false), weldProfiles?: bool (false)} or {rect: [x, y, width, height], preferSelected?, join?, joinEnds?, selectResult?, splitProfiles?, weldProfiles?} or {points: [[x, y]…] (2 to 100000 points), preferSelected?, join?, joinEnds?, selectResult?, splitProfiles?, weldProfiles?} remove stretches of paths, a stretch running between two neighboring places where the path is crossed by another path or by itself, or from such a place to an open end: `at` removes the stretch of the nearest path at that point, `rect` every stretch the rectangle touches, `points` every stretch the line through the points crosses. Give exactly one of the three. With `join` true the stretches a path keeps side by side stay one piece; with false, in a subpath that loses a stretch, each stretch that stays between two crossings or between a crossing and an open end becomes a piece of its own. Every path that can be edited takes part, selected or not, compound path members included; hidden and locked paths, guides and clipping paths (compound ones' members included) are neither trimmed nor counted as crossing; in isolation mode only paths inside the isolated object are trimmed. A path that ends on another, or within 0.001 pt of it, marks a place on the other; paths that lie along each other don't cross. A closed path that loses a stretch becomes open, with `join` true an open path of only one subpath that loses just one middle stretch becomes two paths with its appearance in its place in the stacking order (with `join` false each stretch that stays between two crossings or between a crossing and an open end in a trimmed subpath becomes a piece of its own), and a path nothing crosses is removed whole; a live shape becomes a plain path. With preferSelected, when the pick reaches selected and unselected paths, only the selected ones (or ones inside a selected object) are trimmed; every path still crosses them. With joinEnds, afterwards each new end a trim leaves is joined to another open end lying on it (within 0.001 pt), as Join joins two paths with both handles kept, preferring an end that was already there, whose path keeps its look and place; two new ends join with the lower path keeping its look, and the two ends of one subpath close it; with sameLayer (true by default) only paths on the same layer join, with sameStyle (false by default) only paths with the same appearance, opacity and blending mode. Each piece of a path with a width profile keeps the whole profile, fitted to its length; with splitProfiles, a piece of a path of one subpath keeps the part of the profile it was. A joined path keeps the profile of the path that keeps its look, turned with it when the join turns it, fitted to its new length; with weldProfiles, the two paths' profiles run one after the other (a stroke without one is plain). With selectResult, what is left of the trimmed paths, after joining, becomes the selection (otherwise the pieces of selected paths are selected). One undo step, none when nothing is removed → {ids (the paths left of those trimmed, and the paths they joined), removed (stretches), joined (joins made, with joinEnds)}",
        has_doc,
        trim
    )]
}

fn pick(p: &Value) -> Result<Pick> {
    const C: &str = "addon.pathtools.trim";
    let given = |key: &str| p.get(key).filter(|v| !v.is_null());
    let within = |v: &[f64]| v.iter().all(|x| x.abs() <= MAX_COORD);
    match (given("at"), given("rect"), given("points")) {
        (Some(at), None, None) => {
            let [x, y] = finite_numbers(at).filter(|v| within(v)).ok_or_else(|| bad(C, "`at` must be a point [x, y]"))?;
            let tolerance = number_or(p, "tolerance", TOLERANCE, C)?;
            if !(0.0..=MAX_TOLERANCE).contains(&tolerance) {
                return Err(bad(C, "`tolerance` must be from 0 to 100 pt"));
            }
            Ok(Pick::At(Point::new(x, y), tolerance))
        }
        (None, Some(rect), None) => {
            let [x, y, w, h] = finite_numbers(rect).filter(|v| within(v)).ok_or_else(|| bad(C, "`rect` must be [x, y, width, height]"))?;
            Ok(Pick::Rect(Rect::new(x, y, x + w, y + h).abs()))
        }
        (None, None, Some(points)) => {
            let list = points.as_array().ok_or_else(|| bad(C, "`points` must be a list of [x, y] points"))?;
            if !(2..=MAX_POINTS).contains(&list.len()) {
                return Err(bad(C, "`points` must hold from 2 to 100000 points"));
            }
            let pts = list
                .iter()
                .map(|v| {
                    finite_numbers(v)
                        .filter(|xy| within(xy))
                        .map(|[x, y]| Point::new(x, y))
                        .ok_or_else(|| bad(C, format!("bad point {v}: expected [x, y]")))
                })
                .collect::<Result<Vec<Point>>>()?;
            let bounds = pts.iter().fold(None, |r: Option<Rect>, q| Some(r.map_or(Rect::from_points(*q, *q), |r| r.union_pt(*q))));
            Ok(Pick::Line(pts, bounds.unwrap_or_default()))
        }
        _ => Err(bad(C, "give exactly one of `at`, `rect` and `points`")),
    }
}

/// When the new ends a trim leaves are welded to other open ends that lie on them.
#[derive(Clone, Copy, Debug, PartialEq)]
struct JoinRule {
    /// Only ends of paths on the same top-level layer.
    same_layer: bool,
    /// Only ends of paths that look the same (appearance, opacity and blending mode).
    same_style: bool,
}

/// `joinEnds`: absent or false is no joining; true joins with the default conditions (same layer,
/// any style); an object sets `sameLayer` and `sameStyle`.
fn join_rule(p: &Value) -> Result<Option<JoinRule>> {
    const C: &str = "addon.pathtools.trim";
    match p.get("joinEnds") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(None),
        Some(Value::Bool(true)) => Ok(Some(JoinRule { same_layer: true, same_style: false })),
        Some(Value::Object(o)) => {
            let flag = |key: &str, default: bool| match o.get(key) {
                None | Some(Value::Null) => Ok(default),
                Some(Value::Bool(b)) => Ok(*b),
                Some(_) => Err(bad(C, format!("`joinEnds.{key}` must be true or false"))),
            };
            Ok(Some(JoinRule { same_layer: flag("sameLayer", true)?, same_style: flag("sameStyle", false)? }))
        }
        Some(_) => Err(bad(C, "`joinEnds` must be true, false or {sameLayer?, sameStyle?}")),
    }
}

fn flag(p: &Value, key: &str) -> Result<bool> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(bad("addon.pathtools.trim", format!("`{key}` must be true or false"))),
    }
}

/// How near two ends lie to count as one place for joining (pt): the same nearness at which a
/// path ending on another marks a place on it.
const JOIN_REACH: f64 = 1e-3;

/// An open end of a path: the path, the subpath and whether it is the subpath's first anchor.
type End = (NodeId, usize, bool);

/// The open ends of editable paths (not guides or clipping paths) within [`JOIN_REACH`] of `at`,
/// in paint order. In isolation mode only paths inside the isolated object count.
fn open_ends_at(d: &vectorcraft_doc::Document, scope: Option<NodeId>, at: Point) -> Vec<End> {
    let editable = d.editable();
    let mut out = vec![];
    d.walk(|n| {
        let NodeKind::Path { path, guide: false, clipping: false, .. } = &n.kind else { return };
        if !editable(n.id) || scope.is_some_and(|s| n.id != s && !d.ancestry(n.id).is_some_and(|a| a.contains(&s))) {
            return;
        }
        for (si, sp) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed && sp.anchors.len() >= 2) {
            if let (Some(f), Some(l)) = (sp.anchors.first(), sp.anchors.last()) {
                if f.p.distance(at) <= JOIN_REACH {
                    out.push((n.id, si, true));
                }
                if l.p.distance(at) <= JOIN_REACH {
                    out.push((n.id, si, false));
                }
            }
        }
    });
    out
}

/// Whether paths `a` and `b` may be joined under `rule`.
fn may_join(d: &vectorcraft_doc::Document, a: NodeId, b: NodeId, rule: JoinRule) -> bool {
    if a == b {
        return true;
    }
    if rule.same_layer && d.layer_of(a) != d.layer_of(b) {
        return false;
    }
    if rule.same_style {
        let (Some(x), Some(y)) = (d.node(a), d.node(b)) else { return false };
        if *x.appearance != *y.appearance || x.opacity != y.opacity || x.blend != y.blend {
            return false;
        }
    }
    true
}

/// Move end `e` of a path onto `to`, with its handle.
fn snap_end(d: &mut vectorcraft_doc::Document, (id, si, first): End, to: Point) -> Result<()> {
    let path = super::super::super::path::path_mut(d, id)?;
    if let Some(sp) = path.subpaths.get_mut(si) {
        let a = if first { sp.anchors.first_mut() } else { sp.anchors.last_mut() };
        if let Some(a) = a {
            let dv = to - a.p;
            a.p = to;
            a.h_in += dv;
            a.h_out += dv;
        }
    }
    Ok(())
}

/// What [`weld`] did: the paths left that took part, each join of two paths as (kept, joined into
/// it), and how many joins.
type Welded = (Vec<NodeId>, Vec<(NodeId, NodeId)>, usize);

/// The ends of the open subpaths of the paths `ids`.
fn ends_of(d: &vectorcraft_doc::Document, ids: &[NodeId]) -> HashSet<End> {
    let mut out = HashSet::new();
    for &id in ids {
        let Some(path) = d.node(id).and_then(|n| n.path_data()) else { continue };
        for (si, _) in path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed) {
            out.extend([(id, si, true), (id, si, false)]);
        }
    }
    out
}

/// `new` after end `keep` was joined by end `other` (`keep`'s subpath taking the result, its far end
/// first and `other`'s far end last): the joined subpath's ends are new when the far ends were, and
/// the subpaths after one a join removed move down one.
fn after_join(new: &mut HashSet<End>, keep: End, other: End) {
    let (far_keep, far_other) = (new.contains(&(keep.0, keep.1, !keep.2)), new.contains(&(other.0, other.1, !other.2)));
    new.retain(|e| !((e.0 == keep.0 && e.1 == keep.1) || (e.0 == other.0 && e.1 == other.1)));
    if keep.0 == other.0 && keep.1 == other.1 {
        // The subpath closed: it has no ends.
        return;
    }
    // Joined within one path, the result takes the lower index once the other subpath is gone.
    let at = if keep.0 == other.0 && keep.1 > other.1 { keep.1 - 1 } else { keep.1 };
    *new = new.drain().map(|(id, si, first)| if id == other.0 && si > other.1 { (id, si - 1, first) } else { (id, si, first) }).collect();
    if far_keep {
        new.insert((keep.0, at, true));
    }
    if far_other {
        new.insert((keep.0, at, false));
    }
}

/// Weld the new ends a trim left at the cut points `at` to other open ends lying on them, as
/// Join does, with the anchor where they meet keeping both handles (a corner unless they line
/// up). `fresh` holds the paths the trim left; the ends of their open subpaths are new, and stay
/// new when a join carries them onto another path. A new end joins an end that was there before
/// when there is one (that path keeps its look, layer and place), and otherwise another new end,
/// the lower path in paint order keeping its look. The two ends of one subpath close it. Returns
/// the paths that took part in a join and are still there, each join between two paths as (the
/// path kept, the path joined into it), and how many joins were made.
fn weld(
    d: &mut vectorcraft_doc::Document,
    scope: Option<NodeId>,
    at: &[Point],
    fresh: &[NodeId],
    rule: JoinRule,
    weld_profiles: bool,
) -> Result<Welded> {
    use super::super::super::path::{join_subpaths_in_node, join_two};
    let mut kept: Vec<NodeId> = vec![];
    let mut merged: Vec<(NodeId, NodeId)> = vec![];
    let mut count = 0;
    let mut new = ends_of(d, fresh);
    for &p in at {
        // Each join takes two ends away from this place, so the loop ends.
        loop {
            let ends = open_ends_at(d, scope, p);
            let is_new = |e: &End| new.contains(e);
            let mut pair = None;
            'find: for a in ends.iter().filter(|e| is_new(e)) {
                // Ends that were already there first, then new ones; each in paint order.
                let mut others: Vec<&End> = ends.iter().filter(|b| *b != a).collect();
                others.sort_by_key(|b| is_new(b));
                for b in others {
                    if may_join(d, a.0, b.0, rule) {
                        pair = Some((*a, *b));
                        break 'find;
                    }
                }
            }
            let Some((a, b)) = pair else { break };
            // `keep` is the path whose look and place the joined path keeps; `other` joins it.
            let (keep, other) = if !is_new(&b) { (b, a) } else { (a, b) };
            let at_keep = {
                let sp = d.node(keep.0).and_then(|n| n.path_data()).and_then(|pd| pd.subpaths.get(keep.1));
                sp.and_then(|sp| if keep.2 { sp.anchors.first() } else { sp.anchors.last() }).map(|a| a.p).unwrap_or(p)
            };
            snap_end(d, other, at_keep)?;
            // Join takes the first subpath's end last and the second's first.
            let r = (keep.2, !other.2);
            if keep.0 == other.0 {
                join_subpaths_in_node(d, keep.0, (keep.1, other.1), r, None)?;
            } else {
                // The profiles run along each path's one subpath: read before the join turns them.
                let one = |id: NodeId| d.node(id).and_then(|n| n.path_data()).filter(|pd| pd.subpaths.len() == 1).map(|pd| pd.subpaths[0].clone());
                let before = match (one(keep.0), one(other.0)) {
                    (Some(x), Some(y)) => {
                        let len = |sp: &craft_geom::SubPath| profiles::length_at(sp, sp.segment_count() as f64);
                        Some((len(&x), len(&y), profiles::of(d, other.0)))
                    }
                    _ => None,
                };
                join_two(d, keep.0, other.0, (keep.1, other.1), r, None)?;
                if let Some((lx, ly, theirs)) = before {
                    let turn = |p: &vectorcraft_doc::WidthProfile, on: bool| if on { profiles::reversed(p) } else { p.clone() };
                    if weld_profiles {
                        // Either side's profile carries on; a side without one is plain there.
                        profiles::set_each(d, keep.0, |k, mine| {
                            let theirs = theirs.get(k).cloned().flatten();
                            if mine.is_none() && theirs.is_none() {
                                return None;
                            }
                            let mine = mine.map(|m| turn(m, r.0)).unwrap_or_default();
                            Some(profiles::welded(&mine, lx, &turn(&theirs.unwrap_or_default(), r.1), ly))
                        });
                    } else {
                        profiles::set(d, keep.0, |_, mine| Some(turn(mine, r.0)));
                    }
                }
                kept.retain(|k| *k != other.0);
                merged.push((keep.0, other.0));
            }
            after_join(&mut new, keep, other);
            count += 1;
            if !kept.contains(&keep.0) {
                kept.push(keep.0);
            }
        }
    }
    kept.retain(|k| d.node(*k).is_some());
    Ok((kept, merged, count))
}

/// Whether `id` or an object it is inside is selected.
fn in_selection(d: &vectorcraft_doc::Document, objects: &HashSet<NodeId>, id: NodeId) -> bool {
    objects.contains(&id) || d.ancestry(id).is_some_and(|a| a.iter().any(|x| objects.contains(x)))
}

fn trim(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.trim";
    let pick = pick(p)?;
    let join = join_rule(p)?;
    let together = switch_or(p, "join", true, C)?;
    let prefer_selected = flag(p, "preferSelected")?;
    let select_result = flag(p, "selectResult")?;
    let split_profiles = flag(p, "splitProfiles")?;
    let weld_profiles = flag(p, "weldProfiles")?;
    let st = s.doc()?;
    // In isolation mode only the isolated object's paths are trimmed; paths outside it still cross them.
    let root = crate::cmd::ordinary_isolation(st);
    let mut trimmed =
        plan::plan_joined(&st.doc, root, &pick, Limits::COMMAND, &mut Stretches::default(), together).map_err(|e| bad(C, e.message()))?;
    if prefer_selected {
        // When the pick reaches selected and unselected paths, only the selected ones are
        // trimmed; every path still crosses them, so where they are cut doesn't change.
        let objects: HashSet<NodeId> = st.selection.objects.iter().copied().collect();
        if trimmed.iter().any(|t| in_selection(&st.doc, &objects, t.id)) {
            trimmed.retain(|t| in_selection(&st.doc, &objects, t.id));
        }
    }
    let removed: usize = trimmed.iter().map(|t| t.count).sum();
    // Where the removed stretches ended: the places new ends may be joined.
    let mut cuts: Vec<Point> = vec![];
    if join.is_some() {
        for sp in trimmed.iter().flat_map(|t| &t.removed) {
            for q in [sp.anchors.first(), sp.anchors.last()].into_iter().flatten() {
                if !cuts.iter().any(|c| c.distance(q.p) <= JOIN_REACH) {
                    cuts.push(q.p);
                }
            }
        }
    }
    let plan: Vec<(NodeId, Vec<_>, Vec<_>)> = trimmed.into_iter().map(|t| (t.id, t.pieces, t.spans)).collect();
    if plan.is_empty() {
        let mut r = json!({ "ids": [], "removed": 0 });
        if join.is_some() {
            r["joined"] = json!(0);
        }
        return Ok(r);
    }
    let mut joined = 0usize;
    let ids = s.edit(LABEL, |d, sel| {
        let trimmed: Vec<NodeId> = plan.iter().map(|(id, ..)| *id).collect();
        // The compound paths that may lose their last member.
        let mut compounds: Vec<NodeId> = trimmed
            .iter()
            .filter_map(|id| d.parent_of(*id))
            .filter(|c| matches!(d.node(*c).map(|n| &n.kind), Some(NodeKind::Compound { .. })))
            .collect();
        compounds.dedup();
        let mut beside = Beside::replacing(d, &trimmed);
        let mut all = vec![];
        // The selection is read through a set and changed once at the end, so a trim of many
        // paths does not go through the selected objects once per path and per piece.
        let mut selected_ids: HashSet<NodeId> = sel.objects.iter().copied().collect();
        let mut joining: Vec<NodeId> = vec![];
        let mut gone: Vec<NodeId> = vec![];
        // Each piece of a path of one subpath with the part of it it is, as fractions of its length.
        let mut parts: Vec<(NodeId, f64, f64)> = vec![];
        for (id, pieces, spans) in plan {
            let selected = selected_ids.contains(&id);
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
            let whole = d.node(id).and_then(|n| n.path_data()).filter(|pd| pd.subpaths.len() == 1).map(|pd| pd.subpaths[0].clone());
            let count = pieces.len();
            let made = replace_with_pieces(d, &mut beside, id, pieces)?;
            if let Some(sp) = whole.filter(|_| split_profiles && spans.len() == count && made.len() == count) {
                let total = profiles::length_at(&sp, sp.segment_count() as f64);
                if total > 0.0 {
                    for (n, (a, b)) in made.iter().zip(&spans) {
                        parts.push((*n, profiles::length_at(&sp, *a) / total, profiles::length_at(&sp, *b) / total));
                    }
                }
            }
            // The pieces of a selected path are selected; what was not selected stays so.
            if made.is_empty() {
                gone.push(id);
            } else if selected {
                joining.extend(made.iter().copied().filter(|n| selected_ids.insert(*n)));
            }
            all.extend(made);
        }
        beside.finish(d)?;
        for (n, a, b) in parts {
            profiles::set(d, n, |_, p| Some(profiles::part(p, a, b)));
        }
        for c in compounds {
            if d.node(c).is_some_and(|n| n.children().is_some_and(|ch| ch.is_empty())) {
                d.remove(c)?;
                gone.push(c);
            }
        }
        sel.remove_all(gone);
        if let Some(rule) = join {
            let (kept, merged, count) = weld(d, root, &cuts, &all, rule, weld_profiles)?;
            joined = count;
            // A path that took in a selected one is selected in its place.
            for (keep, other) in merged {
                if selected_ids.contains(&other) && selected_ids.insert(keep) {
                    joining.push(keep);
                }
            }
            // What a join took away is gone from the selection and the result.
            let still: Vec<NodeId> = sel.objects.iter().copied().filter(|o| d.node(*o).is_none()).collect();
            sel.remove_all(still);
            all.retain(|n| d.node(*n).is_some());
            for k in kept {
                if !all.contains(&k) {
                    all.push(k);
                }
            }
            joining.retain(|n| d.node(*n).is_some());
        }
        if select_result {
            // What is left of the trimmed paths, after joining, becomes the selection.
            let mut picked: Vec<NodeId> = vec![];
            for n in &all {
                let o = super::super::super::path::compound_or_self(d, *n);
                if !picked.contains(&o) {
                    picked.push(o);
                }
            }
            sel.set(picked);
        } else if let Some((first, rest)) = joining.split_first() {
            // `add` clears what any change to the object selection clears; the rest are new ids.
            sel.add(*first);
            sel.objects.extend_from_slice(rest);
        }
        Ok(all)
    })?;
    let mut r = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "removed": removed });
    if join.is_some() {
        r["joined"] = json!(joined);
    }
    Ok(r)
}
