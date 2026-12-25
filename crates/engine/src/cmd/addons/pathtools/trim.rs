//! Trim at Crossings: remove the stretch of a path between the places where other paths, or the
//! path itself, cross it. The command takes the stretch at a point, every stretch a rectangle
//! touches, or every stretch a line through some points crosses. It works on every path that can
//! be edited, selected or not. What it removes is worked out by
//! [`vectorcraft_tools::addons::trim::plan`], which the tool also uses to show it beforehand.

use std::collections::{HashMap, HashSet};

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::addons::trim::plan::{self, Limits, Pick, Stretches};

use super::super::super::draw2::{pieces_in_place, replace_with_pieces};
use super::super::super::pathops::Beside;
use super::super::super::{CommandSpec, bad, cmd, finite_numbers, has_doc, number_or, switch_or};
use super::{anchor_in_pieces, key_on};
use crate::{Result, Session};

mod join;
/// Whether a compound path or group that `id` is in is among `selected`.
fn within_selected(d: &vectorcraft_doc::Document, selected: &HashSet<NodeId>, id: NodeId) -> bool {
    let mut at = d.parent_of(id);
    while let Some(p) = at {
        if selected.contains(&p) {
            return true;
        }
        at = d.parent_of(p);
    }
    false
}

#[cfg(test)]
mod tests;

/// The undo step's name.
const LABEL: &str = "Trim at Crossings";
/// How near `at` a path counts as under it by default (pt), and the most.
const TOLERANCE: f64 = 3.0;
const MAX_TOLERANCE: f64 = 100.0;
/// Most points of `points`.
const MAX_POINTS: usize = 100_000;
/// The farthest coordinate the command takes on a standard canvas.
const MAX_COORD: f64 = 1e7;

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.trim",
        "Trim at Crossings",
        [],
        None,
        "{at: [x, y], tolerance?: pt 0..100 (3; how near `at` a path counts as under it), join?: bool (true), joinEnds?: bool (false) | {sameLayer?: bool (true), sameStyle?: bool (false)} (weld each new end a trim leaves to another open end lying on it, as Join does, the anchor where they meet keeping both handles and staying smooth only while they line up: an end that was there before when there is one, that path keeping its look and place, else another new end, the lower path in paint order keeping its look; the two ends of one subpath close it; sameLayer: only paths on the same top-level layer; sameStyle: only paths with the same appearance, opacity and blending mode; only ends a cut made are new: a subpath the trim leaves whole keeps its ends as they were, and the clipping path of a clip group, compound members included, takes no part; the joining is bounded: at most 4000 places, 1000 joins, 100000 pairs of ends compared and 1000000 ends looked at per trim; past a limit the trim still applies, each join made is whole and the other new ends stay open)} or {rect: [x, y, width, height], join?, joinEnds?} or {points: [[x, y]…] (2 to 100000 points), join?, joinEnds?} remove stretches of paths, a stretch running between two neighboring places where the path is crossed by another path or by itself, or from such a place to an open end: `at` removes the stretch of the nearest path at that point, `rect` every stretch the rectangle touches, `points` every stretch the line through the points crosses. Give exactly one of the three. With `join` true the stretches a path keeps side by side stay one piece; with false, in a subpath that loses a stretch, each stretch that stays between two crossings or between a crossing and an open end becomes a piece of its own. Every path that can be edited takes part, selected or not, compound path members included; hidden and locked paths, guides and clipping paths (compound ones' members included) are neither trimmed nor counted as crossing; in isolation mode only paths inside the isolated object are trimmed. A path that ends on another, or within 0.001 pt of it, marks a place on the other; paths that lie along each other don't cross. A closed path that loses a stretch becomes open, with `join` true an open path of only one subpath that loses just one middle stretch becomes two paths with its appearance in its place in the stacking order (with `join` false each stretch that stays between two crossings or between a crossing and an open end in a trimmed subpath becomes a piece of its own), and a path nothing crosses is removed whole; a live shape becomes a plain path. One undo step, none when nothing is removed → {ids (the paths left of those trimmed, after joining), removed (stretches), joined? (with joinEnds: how many joins), joinLimit?: true and warning (with joinEnds, when a limit stopped the joining)}",
        has_doc,
        trim
    )]
}

fn pick(p: &Value) -> Result<Pick> {
    const C: &str = "addon.pathtools.trim";
    let given = |key: &str| p.get(key).filter(|v| !v.is_null());
    // An infinite canvas takes coordinates up to its own, larger limit.
    let limit = crate::coord_limit().max(MAX_COORD);
    let within = |v: &[f64]| v.iter().all(|x| x.abs() <= limit);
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
            // A rectangle across the whole canvas is twice as wide as the farthest coordinate.
            let [x, y, w, h] = finite_numbers(rect)
                .filter(|[x, y, w, h]| within(&[*x, *y, w / 2.0, h / 2.0]))
                .ok_or_else(|| bad(C, "`rect` must be [x, y, width, height]"))?;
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

fn trim(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.trim";
    let pick = pick(p)?;
    let join = switch_or(p, "join", true, C)?;
    let join_ends = join::join_rule(p)?;
    let st = s.doc()?;
    // In isolation mode only the isolated object's paths are trimmed; paths outside it still cross them.
    let root = crate::cmd::ordinary_isolation(st);
    let plan = plan::plan_joined(&st.doc, root, &pick, Limits::COMMAND, &mut Stretches::default(), join).map_err(|e| bad(C, e.message()))?;
    let removed: usize = plan.iter().map(|t| t.count).sum();
    // Where the cuts were made: the places new ends may be joined (the planner leaves out where a
    // stretch ran to an open end, which leaves no new end).
    let (cuts, too_many_cuts) = match join_ends {
        Some(_) => join::places(plan.iter().flat_map(|t| t.cuts.iter().copied())),
        None => (vec![], false),
    };
    if plan.is_empty() {
        let mut r = json!({ "ids": [], "removed": 0 });
        if join_ends.is_some() {
            r["joined"] = json!(0);
        }
        return Ok(r);
    }
    let mut welded = join::Welded::default();
    let ids = s.edit(LABEL, |d, sel| {
        let trimmed: Vec<NodeId> = plan.iter().map(|t| t.id).collect();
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
        // The ends cuts made, on the paths that take the pieces' places.
        let mut new_ends: HashSet<join::End> = HashSet::new();
        // The ends where the trim only divided a path (`join` off): no join takes them, as no end
        // would be there with `join` on.
        let mut divided: HashSet<join::End> = HashSet::new();
        for plan::Trimmed { id, pieces, from, cut_ends, divided_ends, .. } in plan {
            let selected = selected_ids.contains(&id);
            let pieces = pieces_in_place(d, id, pieces);
            // A key anchor the trim leaves stays on its anchor.
            let spot = key_on(sel, id).and_then(|r| anchor_in_pieces(d.node(id)?.path_data()?, r, &pieces, &from));
            sel.select_path_whole(id);
            let shapes: Vec<usize> = pieces.iter().map(|pd| pd.subpaths.len()).collect();
            let made = replace_with_pieces(d, &mut beside, id, pieces)?;
            if let Some((n, r)) = spot {
                sel.key_anchor = made.get(n).map(|id| (*id, r));
            }
            // Each piece became a path, in order, its subpaths in order.
            if made.len() == shapes.len() {
                let mut flags = cut_ends.iter().zip(&divided_ends);
                for (n, count) in made.iter().zip(&shapes) {
                    for si in 0..*count {
                        let Some(((first, last), (split_first, split_last))) = flags.next() else { break };
                        for (on, end) in [(*first, true), (*last, false)] {
                            if on {
                                new_ends.insert((*n, si, end));
                            }
                        }
                        for (on, end) in [(*split_first, true), (*split_last, false)] {
                            if on {
                                divided.insert((*n, si, end));
                            }
                        }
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
        for c in compounds {
            if d.node(c).is_some_and(|n| n.children().is_some_and(|ch| ch.is_empty())) {
                d.remove(c)?;
                gone.push(c);
            }
        }
        sel.remove_all(gone);
        // With no cut place or no new end there is nothing to join: the end index is not built.
        if let Some(rule) = join_ends.filter(|_| !cuts.is_empty() && !new_ends.is_empty()) {
            // Paths selected through a selected compound path or group they are in, trimmed or not,
            // taken before any join: a path that takes one in is selected in its place, as for a
            // path selected itself, and so on along each join.
            let mut held: HashSet<NodeId> = HashSet::new();
            for id in &selected_ids {
                if let Some(n) = d.node(*id).filter(|n| n.children().is_some()) {
                    n.walk(&mut |m| {
                        if m.id != *id && m.path_data().is_some() {
                            held.insert(m.id);
                        }
                    });
                }
            }
            // The subpaths that carry selection, before any join: each subpath of a path selected
            // itself or through a selected compound path or group. A join passes it on only with the
            // subpath it joins.
            let mut carriers: HashMap<NodeId, HashSet<usize>> = HashMap::new();
            for id in selected_ids.iter().chain(&held) {
                if let Some(pd) = d.node(*id).and_then(|n| n.path_data()) {
                    carriers.insert(*id, (0..pd.subpaths.len()).collect());
                }
            }
            welded = join::weld(d, root, &cuts, std::mem::take(&mut new_ends), divided, rule, join::Limits::TRIM)?;
            // A path a join changed has its anchors numbered anew: what was direct-selected on it goes,
            // Align's key anchor included.
            for id in &welded.changed {
                sel.select_path_whole(*id);
            }
            // A path that took in a subpath carrying selection is selected in its place.
            for (keep, other) in &welded.merged {
                let mut take = |n: NodeId, si: usize| carriers.get_mut(&n).is_some_and(|c| c.remove(&si));
                let carried = take(other.0, other.1) | take(keep.0, keep.1);
                // `other`'s subpath went (unless the subpath closed on itself): those after it on its
                // path move down one. Only that path's own subpaths are gone through.
                if (keep.0, keep.1) != (other.0, other.1)
                    && let Some(c) = carriers.get_mut(&other.0)
                {
                    *c = c.iter().map(|si| if *si > other.1 { si - 1 } else { *si }).collect();
                }
                let at = if keep.0 == other.0 && other.1 < keep.1 { keep.1 - 1 } else { keep.1 };
                if !carried {
                    continue;
                }
                carriers.entry(keep.0).or_default().insert(at);
                // Inside a selected compound path or group the path is selected with it already.
                if within_selected(d, &selected_ids, keep.0) {
                    held.insert(keep.0);
                } else if selected_ids.insert(keep.0) {
                    joining.push(keep.0);
                }
            }
            // What a join took away is gone from the selection and the result.
            let still: Vec<NodeId> = sel.objects.iter().copied().filter(|o| d.node(*o).is_none()).collect();
            sel.remove_all(still);
            all.retain(|n| d.node(*n).is_some());
            for k in &welded.kept {
                if !all.contains(k) {
                    all.push(*k);
                }
            }
            // A path a join selected stays so only while a subpath of it still carries selection: a
            // later join can take that subpath on to another path.
            joining.retain(|n| d.node(*n).is_some() && carriers.get(n).is_some_and(|c| !c.is_empty()));
        }
        if let Some((first, rest)) = joining.split_first() {
            // `add` clears what any change to the object selection clears; the rest are new ids.
            sel.add(*first);
            sel.objects.extend_from_slice(rest);
        }
        Ok(all)
    })?;
    let mut r = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "removed": removed });
    if join_ends.is_some() {
        r["joined"] = json!(welded.count);
        if welded.limited || too_many_cuts {
            r["joinLimit"] = json!(true);
            // The tool shows a warning in the status bar: the person sees that ends stayed open.
            r["warning"] = json!("Trim reached its limit for joining ends: some cut ends were left open.");
        }
    }
    Ok(r)
}
