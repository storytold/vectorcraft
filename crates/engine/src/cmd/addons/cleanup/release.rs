//! Artwork Cleanup's Release All Containers (`addon.cleanup.releaseAll`): every group, clipping
//! mask and compound path in the selection, the objects named or the whole document, taken apart
//! at every level of nesting as one undo step, so that only the objects they held are left.

#[cfg(test)]
mod tests;

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use vectorcraft_doc::{Document, Node, NodeId, Selection};

use super::checks::Scope;
use super::{named, retain_targets, scope_of};
use crate::cmd::intertwine::fit_freed_wraps;
use crate::cmd::textwrap_results::{warn_dropped, with_dropped};
use crate::cmd::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, selected_root_ids, switch_or};
use crate::{Result, Session};

use vectorcraft_addons::cleanup::release::{Kinds, Release, held_art};
pub(super) use vectorcraft_addons::cleanup::release::{in_clipping_mask, remap_clip_paint};

/// The command.
const COMMAND: &str = "addon.cleanup.releaseAll";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.cleanup.releaseAll",
        "Release All Containers…",
        ["Object", "Plug-ins", "Artwork Cleanup"],
        None,
        "{scope?: \"selection\"|\"document\" (default: the selection, or the document while nothing is selected), ids?: [id…] (the objects, groups and layers to release in, instead of `scope`; duplicate ids are an error), groups?: bool (true: groups are ungrouped), clipGroups?: bool (true: clipping groups are ungrouped and layers stop clipping unless their clipping path or clipped artwork overlaps a locked artboard, their released clipping paths kept as plain paths), compoundPaths?: bool (true: compound paths, and paths of several subpaths, become one path per subpath); at least one of the three true; `scope` and the three are never null} take apart every container of the kinds asked for, at every level of nesting, as one undo step when one goes; layers stay; each object keeps the opacity of the groups and compound paths it was in, and a compound path's paths take its paint; a shown object takes the text wrap options of the outermost of them that has some (in a clipping group, the clipping path does and the art it clipped has none); objects with live effects on their appearance or fill and stroke rows, groups with fill or stroke rows of their own, objects with an opacity mask, compound shapes, Live Paint groups, graphs, dimensions, flares, Objects on Path, generated art, Shaper Groups, Image Trace objects, paths with Live Corners, blends, envelopes, repeats, intertwines and other live objects stay whole, including directly selected or named descendants; the entire clipping mask subtree of a clipping group or layer that stays is left as it is, including directly selected or named descendants; from the selection or the document, locked and hidden objects, and objects on a locked artboard, stay whole; named by `ids`, locked and hidden ones are taken apart too (their objects become locked or hidden as they were), but not those on a locked artboard; the selection keeps what it held, each object taken apart replaced by what it left, locked and hidden objects left out → {scope (\"selection\", \"document\" or \"ids\"), ids (the objects selected), groups, clipGroups, compoundPaths (how many of each were released), warning? (objects lost text wrap options because wrapping text around them would take too much work)}",
        has_doc,
        release_all
    )]
}

/// Whether Release All Containers with default options would take apart a container in the selected art.
pub fn selection_has_releasable_container(s: &Session) -> bool {
    let Some(st) = s.active() else { return false };
    let d = &st.doc;
    let mut roots = selected_root_ids(s);
    retain_targets(d, &mut roots, false, |id| *id);
    let kinds = Kinds::ALL;
    let held = held_art(d, &roots, kinds);
    let run = Release::new(kinds, false, &held);
    roots.into_iter().any(|id| run.starts_at(d, id) && d.node(id).is_some_and(|n| run.has_container(n)))
}

/// The groups and layers at or above `ids` that keep separated clipping paint out of the bounds their
/// effects measure ([`Node::clip_paint_bounds`]).
pub(super) fn clip_paint_holders(d: &Document, ids: impl IntoIterator<Item = NodeId>) -> Vec<NodeId> {
    let mut seen = HashSet::new();
    let around = ids.into_iter().filter_map(|id| d.ancestry(id)).flatten().filter(|id| seen.insert(*id));
    around.filter(|id| d.node(*id).is_some_and(|n| n.clip_paint_bounds().is_some())).collect()
}

/// Adds to `out` the clipping path of each layer among `layers`, and of each sublayer, that does not clip
/// in `after`.
fn released_layer_masks(layers: &[Arc<Node>], after: &Document, out: &mut Vec<NodeId>) {
    for layer in layers.iter().filter(|n| n.is_layer()) {
        if let Some(clip) = layer.clipping_path()
            && !after.node(layer.id).is_some_and(Node::clips)
        {
            out.push(clip.id);
        }
        released_layer_masks(layer.children().map_or(&[], Vec::as_slice), after, out);
    }
}

/// Has the groups and layers at or above `around` keep the objects `left` in place of others out of the
/// bounds their effects measure, where they kept those others out ([`clip_paint_holders`]).
pub(in crate::cmd) fn keep_clip_paint(d: &mut Document, around: &[NodeId], left: &HashMap<NodeId, Vec<NodeId>>) {
    for holder in clip_paint_holders(d, around.iter().copied()) {
        if let Some(node) = d.node_mut(holder) {
            remap_clip_paint(node, left);
        }
    }
}

/// The layers around `id` that keep it out of the bounds their effects measure, as separated clipping
/// paint or as part of such paint ([`vectorcraft_doc::ClipPaintBounds::excludes_node`]).
pub(in crate::cmd) fn layers_keeping_out(d: &Document, id: NodeId) -> Vec<NodeId> {
    let above = d.ancestry(id).unwrap_or_default();
    let mut holders = clip_paint_holders(d, [id]);
    holders.retain(|holder| {
        let Some(n) = d.node(*holder).filter(|n| n.is_layer()) else { return false };
        let inside = above.iter().skip_while(|a| *a != holder).skip(1);
        n.clip_paint_bounds().is_some_and(|bounds| inside.filter_map(|a| d.node(*a)).any(|a| bounds.excludes_node(a)))
    });
    holders
}

/// Has the layers `holders` ([`layers_keeping_out`] for `id`) keep the sublayers `new`, made of the art of
/// `id`, out of those bounds too, in place of `id` when it is gone. A sublayer whose art a holder already
/// keeps out is not listed, so it counts once other art is in it, and of one with a single object only that
/// object is listed. One with several copies is listed as a whole: Build makes far too many copies to list
/// each.
pub(in crate::cmd) fn keep_out(d: &mut Document, holders: &[NodeId], id: NodeId, new: &[NodeId]) {
    let gone = d.node(id).is_none();
    for holder in holders {
        let Some(bounds) = d.node(*holder).and_then(Node::clip_paint_bounds) else { continue };
        let layers = new.iter().filter_map(|l| d.node(*l)).filter(|l| !bounds.excludes_node(l));
        let listed: Vec<NodeId> = layers
            .map(|l| match l.children().map(Vec::as_slice) {
                Some([only]) => only.id,
                _ => l.id,
            })
            .collect();
        if let Some(bounds) = d.node_mut(*holder).and_then(|n| n.extras_if_any()).and_then(|extras| extras.clip_paint_bounds.as_mut()) {
            bounds.paint.retain(|paint| !gone || *paint != id);
            bounds.paint.extend(listed);
        }
    }
}

/// Takes apart the requested containers and selects the artwork they leave behind.
fn release_all(s: &mut Session, p: &Value) -> Result<Value> {
    if !p.is_object() {
        return Err(bad(COMMAND, "parameters must be an object"));
    }
    for key in ["groups", "clipGroups", "compoundPaths"] {
        if p.get(key).is_some_and(|v| !v.is_boolean()) {
            return Err(bad(COMMAND, format!("`{key}` must be true or false")));
        }
    }
    if p.get("scope").is_some_and(|v| !matches!(v.as_str(), Some("selection" | "document"))) {
        return Err(bad(COMMAND, "`scope` must be \"selection\" or \"document\""));
    }
    if let Some(ids) = p.get("ids").filter(|v| !v.is_null()) {
        let ids = ids.as_array().ok_or_else(|| bad(COMMAND, "`ids` must be an array of non-negative integer object ids"))?;
        let mut seen = HashSet::new();
        for id in ids {
            let id = id.as_u64().ok_or_else(|| bad(COMMAND, "`ids` must contain non-negative integer object ids"))?;
            if !seen.insert(id) {
                return Err(bad(COMMAND, format!("duplicate object id {id} in `ids`")));
            }
        }
    }
    let kinds = Kinds {
        groups: switch_or(p, "groups", Kinds::ALL.groups, COMMAND)?,
        clips: switch_or(p, "clipGroups", Kinds::ALL.clips, COMMAND)?,
        compounds: switch_or(p, "compoundPaths", Kinds::ALL.compounds, COMMAND)?,
    };
    if !(kinds.groups || kinds.clips || kinds.compounds) {
        return Err(bad(COMMAND, "`groups`, `clipGroups` and `compoundPaths` are all false: there is nothing to release"));
    }
    let named = named(p);
    if named && p.get("scope").is_some() {
        return Err(bad(COMMAND, "give `scope` or `ids`, not both"));
    }
    let (roots, name) = if named {
        let mut roots = checked_ids_or_selection(s, p, COMMAND)?;
        retain_targets(&s.doc()?.doc, &mut roots, true, |id| *id);
        (roots, "ids")
    } else {
        match scope_of(s, p, COMMAND)? {
            (Scope::Document, name) => (s.doc()?.doc.layers.iter().map(|l| l.id).collect(), name),
            (Scope::Objects(mut roots), name) => {
                retain_targets(&s.doc()?.doc, &mut roots, false, |id| *id);
                (roots, name)
            }
        }
    };
    let st = s.doc()?;
    let (mut d, mut sel) = ((*st.doc).clone(), st.selection.clone());
    let held = held_art(&d, &roots, kinds);
    let mut run = Release::new(kinds, named, &held);
    let mut items = vec![];
    for id in roots {
        if !run.starts_at(&d, id) {
            continue;
        }
        let Some(n) = d.node_arc(id).cloned() else { continue };
        let before = run.total();
        let mut out = vec![];
        run.node(&mut d, n, false, &mut out)?;
        if run.total() != before {
            items.push((id, out.into_iter().map(Arc::unwrap_or_clone).collect()));
        }
    }
    let [groups, clips, compounds] = run.counts;
    // With nothing to release, the document, the selection and the undo history stay as they are.
    if run.total() == 0 {
        let ids: Vec<u64> = sel.objects.iter().map(|i| i.0).collect();
        return Ok(json!({ "scope": name, "ids": ids, "groups": 0, "clipGroups": 0, "compoundPaths": 0 }));
    }
    for holder in clip_paint_holders(&d, items.iter().map(|(id, _)| *id)) {
        if let Some(node) = d.node_mut(holder) {
            remap_clip_paint(node, &run.left);
        }
    }
    let mut left: Vec<NodeId> = run.left.values().flatten().copied().collect();
    left.sort_unstable();
    d.insert_beside(items, true)?;
    let mut ids = vec![];
    for id in sel.objects.iter() {
        run.replaced(*id, &mut ids);
    }
    // Locked and hidden objects, and those in locked or hidden groups, are not selected.
    {
        let editable = d.editable();
        ids.retain(|id| editable(*id));
    }
    let kept: HashSet<NodeId> = ids.iter().copied().collect();
    let removed: Vec<NodeId> = sel.objects.iter().copied().filter(|id| run.left.contains_key(id) || !kept.contains(id)).collect();
    sel.remove_all(removed);
    let mut seen = HashSet::new();
    sel.objects = ids.into_iter().filter(|id| seen.insert(*id)).collect();
    sel.prune(&d);
    let ids: Vec<u64> = sel.objects.iter().map(|i| i.0).collect();
    let release = |doc: &mut Document, selection: &mut Selection| {
        let before = std::mem::replace(doc, d);
        *selection = sel;
        // The clipping path of a layer stays in it when groups are not taken apart, with the outline of
        // all its members.
        let mut freed = left;
        released_layer_masks(&before.layers, doc, &mut freed);
        fit_freed_wraps(&before, doc, freed)
    };
    let ((), wrap_dropped) = with_dropped(|| s.edit("Release All Containers", release))?;
    let mut reply = json!({ "scope": name, "ids": ids, "groups": groups, "clipGroups": clips, "compoundPaths": compounds });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}
