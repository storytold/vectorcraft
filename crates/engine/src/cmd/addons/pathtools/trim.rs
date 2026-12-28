//! Trim at Crossings: remove the stretch of a path between the places where other paths, or the
//! path itself, cross it. The command takes the stretch at a point, every stretch a rectangle
//! touches, or every stretch a line through some points crosses. It works on every path that can
//! be edited, selected or not. What it removes is worked out by
//! [`vectorcraft_tools::addons::trim::plan`], which the tool also uses to show it beforehand.

use serde_json::{Value, json};
use std::collections::HashSet;
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_tools::addons::trim::plan::{self, Limits, Stretches};

use super::super::super::draw2::{pieces_in_place, replace_with_pieces};
use super::super::super::pathops::Beside;
use super::super::super::{CommandSpec, bad, cmd, has_doc, switch_or};
use super::{anchor_in_pieces, key_on};
use crate::{Result, Session};

#[cfg(test)]
mod tests;

use vectorcraft_addons::pathtools::trim::pick;

/// The undo step's name.
const LABEL: &str = "Trim at Crossings";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.pathtools.trim",
        "Trim at Crossings",
        [],
        None,
        "{at: [x, y], tolerance?: pt 0..100 (3; how near `at` a path counts as under it), join?: bool (true)} or {rect: [x, y, width, height], join?} or {points: [[x, y]…] (2 to 100000 points), join?} remove stretches of paths, a stretch running between two neighboring places where the path is crossed by another path or by itself, or from such a place to an open end: `at` removes the stretch of the nearest path at that point, `rect` every stretch the rectangle touches, `points` every stretch the line through the points crosses. Give exactly one of the three. With `join` true the stretches a path keeps side by side stay one piece; with false, in a subpath that loses a stretch, each stretch that stays between two crossings or between a crossing and an open end becomes a piece of its own. Every path that can be edited takes part, selected or not, compound path members included; hidden and locked paths, guides and clipping paths (compound ones' members included) are neither trimmed nor counted as crossing; in isolation mode only paths inside the isolated object are trimmed. A path that ends on another, or within 0.001 pt of it, marks a place on the other; paths that lie along each other don't cross. A closed path that loses a stretch becomes open, with `join` true an open path of only one subpath that loses just one middle stretch becomes two paths with its appearance in its place in the stacking order (with `join` false each stretch that stays between two crossings or between a crossing and an open end in a trimmed subpath becomes a piece of its own), and a path nothing crosses is removed whole; a live shape becomes a plain path. One undo step, none when nothing is removed → {ids (the paths left of those trimmed), removed (stretches)}",
        has_doc,
        trim
    )]
}

fn trim(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.pathtools.trim";
    let pick = pick(p)?;
    let join = switch_or(p, "join", true, C)?;
    let st = s.doc()?;
    // In isolation mode only the isolated object's paths are trimmed; paths outside it still cross them.
    let root = crate::cmd::ordinary_isolation(st);
    let plan = plan::plan_joined(&st.doc, root, &pick, Limits::COMMAND, &mut Stretches::default(), join).map_err(|e| bad(C, e.message()))?;
    let removed: usize = plan.iter().map(|t| t.count).sum();
    if plan.is_empty() {
        return Ok(json!({ "ids": [], "removed": 0 }));
    }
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
        for plan::Trimmed { id, pieces, from, .. } in plan {
            let selected = selected_ids.contains(&id);
            let pieces = pieces_in_place(d, id, pieces);
            // A key anchor the trim leaves stays on its anchor.
            let spot = key_on(sel, id).and_then(|r| anchor_in_pieces(d.node(id)?.path_data()?, r, &pieces, &from));
            sel.select_path_whole(id);
            let made = replace_with_pieces(d, &mut beside, id, pieces)?;
            if let Some((n, r)) = spot {
                sel.key_anchor = made.get(n).map(|id| (*id, r));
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
        if let Some((first, rest)) = joining.split_first() {
            // `add` clears what any change to the object selection clears; the rest are new ids.
            sel.add(*first);
            sel.objects.extend_from_slice(rest);
        }
        Ok(all)
    })?;
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "removed": removed }))
}
