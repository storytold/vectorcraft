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
/// The farthest coordinate the command takes.
const MAX_COORD: f64 = 1e7;

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.trim",
        "Trim at Crossings",
        [],
        None,
        "{at: [x, y], tolerance?: pt 0..100 (3; how near `at` a path counts as under it), join?: bool (true), joinEnds?: false | true | {sameLayer?: true, sameStyle?: false} (weld each new end a trim leaves to another open end lying on it, as Join does: an end that was there before when there is one, that path keeping its look and place, else another new end, the lower path in paint order keeping its look; the two ends of one subpath close it; sameLayer: only paths on the same top-level layer; sameStyle: only paths with the same appearance, opacity and blending mode; only ends a cut made are new: a subpath the trim leaves whole keeps its ends as they were, and the clipping path of a clip group, compound members included, takes no part; the joining is bounded: at most 4000 places, 1000 joins, 100000 pairs of ends compared and 1000000 ends looked at per trim; past a limit the trim still applies, each join made is whole and the other new ends stay open)} or {rect: [x, y, width, height], join?, joinEnds?} or {points: [[x, y]…] (2 to 100000 points), join?, joinEnds?} remove stretches of paths, a stretch running between two neighboring places where the path is crossed by another path or by itself, or from such a place to an open end: `at` removes the stretch of the nearest path at that point, `rect` every stretch the rectangle touches, `points` every stretch the line through the points crosses. Give exactly one of the three. With `join` true the stretches a path keeps side by side stay one piece; with false, in a subpath that loses a stretch, each stretch that stays between two crossings or between a crossing and an open end becomes a piece of its own. Every path that can be edited takes part, selected or not, compound path members included; hidden and locked paths, guides and clipping paths (compound ones' members included) are neither trimmed nor counted as crossing; in isolation mode only paths inside the isolated object are trimmed. A path that ends on another, or within 0.001 pt of it, marks a place on the other; paths that lie along each other don't cross. A closed path that loses a stretch becomes open, with `join` true an open path of only one subpath that loses just one middle stretch becomes two paths with its appearance in its place in the stacking order (with `join` false each stretch that stays between two crossings or between a crossing and an open end in a trimmed subpath becomes a piece of its own), and a path nothing crosses is removed whole; a live shape becomes a plain path. One undo step, none when nothing is removed → {ids (the paths left of those trimmed, after joining), removed (stretches), joined? (with joinEnds: how many joins), joinLimit?: true (with joinEnds, when a limit stopped the joining)}",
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

/// A path to trim: its id, the pieces that take its place, and which of their ends cuts made.
type Planned = (NodeId, Vec<craft_geom::PathData>, Vec<(bool, bool)>);

fn trim(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.trim";
    let pick = pick(p)?;
    let join = switch_or(p, "join", true, C)?;
    let join_ends = join::join_rule(p)?;
    let st = s.doc()?;
    // In isolation mode only the isolated object's paths are trimmed; paths outside it still cross them.
    let root = crate::cmd::ordinary_isolation(st);
    let trimmed = plan::plan_joined(&st.doc, root, &pick, Limits::COMMAND, &mut Stretches::default(), join).map_err(|e| bad(C, e.message()))?;
    let removed: usize = trimmed.iter().map(|t| t.count).sum();
    // Where the cuts were made: the places new ends may be joined (the planner leaves out where a
    // stretch ran to an open end, which leaves no new end).
    let (cuts, too_many_cuts) = match join_ends {
        Some(_) => join::places(trimmed.iter().flat_map(|t| t.cuts.iter().copied())),
        None => (vec![], false),
    };
    let plan: Vec<Planned> = trimmed.into_iter().map(|t| (t.id, t.pieces, t.cut_ends)).collect();
    if plan.is_empty() {
        let mut r = json!({ "ids": [], "removed": 0 });
        if join_ends.is_some() {
            r["joined"] = json!(0);
        }
        return Ok(r);
    }
    let mut welded = join::Welded::default();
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
        // The ends cuts made, on the paths that take the pieces' places.
        let mut new_ends: HashSet<join::End> = HashSet::new();
        // Pieces selected through a selected compound path (or group) they are in: a path that
        // takes one in by a join is selected in its place, as for a piece selected itself.
        let mut held: HashSet<NodeId> = HashSet::new();
        for (id, pieces, cut_ends) in plan {
            let selected = selected_ids.contains(&id);
            let inherited = !selected && within_selected(d, &selected_ids, id);
            sel.anchors.remove(&id);
            sel.segments.remove(&id);
            let shapes: Vec<usize> = pieces.iter().map(|pd| pd.subpaths.len()).collect();
            let made = replace_with_pieces(d, &mut beside, id, pieces)?;
            // Each piece became a path, in order, its subpaths in order.
            if made.len() == shapes.len() {
                let mut flags = cut_ends.iter();
                for (n, count) in made.iter().zip(&shapes) {
                    for si in 0..*count {
                        let Some((first, last)) = flags.next() else { break };
                        if *first {
                            new_ends.insert((*n, si, true));
                        }
                        if *last {
                            new_ends.insert((*n, si, false));
                        }
                    }
                }
            }
            // The pieces of a selected path are selected; what was not selected stays so.
            if made.is_empty() {
                gone.push(id);
            } else if selected {
                joining.extend(made.iter().copied().filter(|n| selected_ids.insert(*n)));
            } else if inherited {
                held.extend(made.iter().copied());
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
        if let Some(rule) = join_ends {
            welded = join::weld(d, root, &cuts, std::mem::take(&mut new_ends), rule, join::Limits::TRIM)?;
            // A path a join changed has its anchors numbered anew: what was direct-selected on it goes.
            for id in &welded.changed {
                sel.anchors.remove(id);
                sel.segments.remove(id);
            }
            // A path that took in a selected one is selected in its place.
            for (keep, other) in &welded.merged {
                if !selected_ids.contains(other) && !held.contains(other) {
                    continue;
                }
                // Inside a selected compound path the path is selected with it already.
                if within_selected(d, &selected_ids, *keep) {
                    held.insert(*keep);
                } else if selected_ids.insert(*keep) {
                    joining.push(*keep);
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
            joining.retain(|n| d.node(*n).is_some());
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
        }
    }
    Ok(r)
}
