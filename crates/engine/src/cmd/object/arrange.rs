use std::collections::{BTreeSet, HashMap, HashSet};

use super::align::choice;
use super::{Arc, Document, EngineError, Node, NodeId, NodeKind, Result, Session, Value, bad, json, object_param, ok, selected_roots};
use crate::cmd::textwrap_results::{WRAPS_DROPPED, warn_dropped, with_dropped};

pub(super) enum Arrange {
    Front,
    Forward,
    Backward,
    Back,
}

pub(super) fn arrange(s: &mut Session, how: Arrange) -> Result<Value> {
    // A smart connector's label stays directly above it, so that its backing covers the line.
    let mut ids = crate::cmd::connector::with_labels_once(&s.doc()?.doc, &selected_roots(s)?);
    if matches!(how, Arrange::Forward | Arrange::Front) {
        ids.reverse();
    }
    let label = match how {
        Arrange::Front => "Bring to Front",
        Arrange::Forward => "Bring Forward",
        Arrange::Backward => "Send Backward",
        Arrange::Back => "Send to Back",
    };
    // When nothing changes order, the document and its undo history stay as they are.
    crate::cmd::overprint::edit_counted(s, label, |d| {
        let mut moved = 0;
        // Arrange within each parent independently (selections may span layers/groups).
        let mut by_parent: Vec<(Option<vectorcraft_doc::NodeId>, Vec<vectorcraft_doc::NodeId>)> = vec![];
        for id in &ids {
            let par = d.parent_of(*id);
            match by_parent.iter_mut().find(|(p, _)| *p == par) {
                Some((_, v)) => v.push(*id),
                None => by_parent.push((par, vec![*id])),
            }
        }
        for (par, mut group) in by_parent {
            // Keep a Shaper group's source shapes at the bottom.
            let floor = usize::from(par.and_then(|p| d.node(p)).is_some_and(|n| n.extras().shaper.is_some()));
            if floor > 0 {
                group.retain(|id| d.position(*id).is_some_and(|(_, idx, _)| idx >= floor));
            }
            // The boundary stays last and never consumes a selected source's destination slot.
            let boundary = par.and_then(|p| d.node(p)).and_then(|n| match &n.kind {
                NodeKind::Repeat(r) => r.boundary().map(|b| b.id),
                _ => None,
            });
            // The parent's art, without the ruler guides that stay above it.
            let len = d.children(par).map_or(0, |ch| Node::guide_run_start(ch));
            let len = len.saturating_sub(usize::from(boundary.is_some()));
            group.retain(|id| Some(*id) != boundary && d.position(*id).is_some_and(|(_, idx, _)| idx < len));
            for (k, id) in group.iter().enumerate() {
                let Some((_, idx, _)) = d.position(*id) else { continue };
                if len <= floor {
                    continue;
                }
                let last = len - 1;
                let to = match how {
                    Arrange::Front => last.saturating_sub(k).max(floor),
                    Arrange::Back => (floor + k).min(last),
                    Arrange::Forward => (idx + 1).min(last.saturating_sub(k)).max(idx),
                    Arrange::Backward => idx.saturating_sub(1).max(floor + k.min(idx.saturating_sub(floor))),
                };
                if to != idx {
                    d.move_node(*id, par, to)?;
                    moved += 1;
                }
            }
        }
        Ok(moved)
    })?;
    ok()
}

pub(super) fn send_to_current_layer(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    // Ids are reused after undo: the remembered current layer must still be a layer.
    let st = s.doc()?;
    // A smart connector's label goes to the layer with it.
    let ids = crate::cmd::connector::with_labels_once(&st.doc, &ids);
    let layer = st.current_layer().or_else(|| st.doc.default_layer()).ok_or_else(|| EngineError::Other("no current layer".into()))?;
    // When the current layer is hidden or locked, or is inside a hidden or locked layer, the
    // command fails with the error that `DocState::target_parent` gives for new art.
    if !st.doc.is_editable(layer) {
        return Err(EngineError::Other("the target layer is locked or hidden".into()));
    }
    // When the selected objects are already the topmost in the current layer, in paint order, the
    // document and its undo history stay as they are.
    // (The layer's ruler guides stay above its art.)
    let art = |c: &&std::sync::Arc<Node>| !c.is_ruler_guide();
    if st.doc.children(Some(layer)).is_some_and(|c| c.iter().rev().filter(art).map(|n| n.id).take(ids.len()).eq(ids.iter().rev().copied())) {
        return ok();
    }
    let placed = crate::cmd::intertwine::Placed::leaving(&st.doc, &ids, Some(layer));
    let left = crate::cmd::intertwine::groups_of(&st.doc, &ids);
    let before = crate::cmd::intertwine::Placed::needs_before(&placed, &left).then(|| Arc::clone(&st.doc));
    let ((), wrap_dropped) = with_dropped(|| {
        s.edit("Send to Current Layer", |d, sel| {
            d.keep_template_sources(&ids, |d| -> Result<()> {
                let moved = d.remove_many(&ids)?;
                let ch = d.children_mut(Some(layer))?;
                let at = Node::guide_run_start(ch);
                ch.splice(at..at, moved);
                // Members sent out of an Intertwine group leave it as ordinary art.
                crate::cmd::intertwine::settle_members(d, &placed, &left)?.fit(before.as_deref(), d)
            })?;
            sel.prune(d);
            Ok(())
        })
    })?;
    let mut reply = Value::Null;
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

pub(super) fn group(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    // A smart connector's label goes into the group with it.
    let ids = crate::cmd::connector::with_labels_once(&s.doc()?.doc, &ids);
    let (gid, wrap_dropped) = with_dropped(|| {
        s.edit("Group", |d, sel| {
            let ids = take_clips_whole(d, &ids)?;
            // The group goes where the topmost object was, which can be in an Intertwine group.
            crate::cmd::intertwine::check_joining(d, &ids, "object.group")?;
            let gid = crate::cmd::intertwine::joining_with_wraps_fitted(d, &ids, |d| group_nodes(d, &ids))?;
            sel.set([gid]);
            Ok(gid)
        })
    })?;
    let mut reply = json!({ "id": gid.0 });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// `object.newGroup`: an empty group, or with `compound` an empty compound path, in a layer or a
/// group (default: the current layer) that takes new art ([`crate::cmd::create::check_art_parent`]),
/// on top of its contents or at `index` (0 = bottom). The selection stays as it is.
pub(super) fn new_group(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.newGroup";
    // Only an omitted key takes its default; `null` is refused like any other bad value.
    let compound = match p.get("compound") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(C, "compound must be true or false"))?,
    };
    let st = s.doc()?;
    let parent = match p.get("parent") {
        None => st.current_layer().or_else(|| st.doc.default_layer()).ok_or_else(|| bad(C, "the document has no layer"))?,
        Some(v) => NodeId(v.as_u64().ok_or_else(|| bad(C, "parent must be a layer or group id"))?),
    };
    let index = match p.get("index") {
        None => usize::MAX,
        Some(v) => v.as_u64().and_then(|i| usize::try_from(i).ok()).ok_or_else(|| bad(C, "index must be a whole number"))?,
    };
    crate::cmd::create::check_art_parent(&st.doc, parent, C)?;
    let label = if compound { "Compound Path" } else { "Group" };
    let gid = s.edit(label, |d, _| {
        let gid = d.alloc_id();
        let node = if compound {
            Node::new(gid, NodeKind::Compound { children: Vec::new(), rule: craft_geom::FillRule::NonZero })
        } else {
            Node::group(gid, Vec::new())
        };
        d.insert(Some(parent), index, node)?;
        Ok(gid)
    })?;
    Ok(json!({ "id": gid.0 }))
}

/// A clip group or clipping layer that a group takes whole ([`whole_clips`]).
struct WholeClip {
    /// The clip group or clipping layer.
    clip: NodeId,
    /// Its clipping path.
    path: NodeId,
    /// Its members to group, in paint order, the clipping path included.
    members: Vec<NodeId>,
}

/// Whether `n` holds shown art that `taken` leaves out. Guides, which are locked by default, are not in the art that
/// prints and exports. The members of plain groups and layers count one by one, a live group as one object.
fn clip_art_left_out(n: &Node, taken: &HashSet<NodeId>) -> bool {
    if taken.contains(&n.id) || !n.visible || n.is_guide() {
        return false;
    }
    let extra = n.extras();
    match &n.kind {
        NodeKind::Layer { children, .. } => children.iter().any(|c| clip_art_left_out(c, taken)),
        NodeKind::Group { children, .. }
            if !children.is_empty()
                && !n.is_compound_shape()
                && !vectorcraft_tools::builder::is_live_paint(n)
                && !vectorcraft_doc::is_trace_group(n)
                && extra.shaper.is_none()
                && extra.graph.is_none()
                && extra.objects_on_path.is_none()
                && extra.dimension.is_none()
                && extra.flare.is_none()
                && extra.generated.is_none() =>
        {
            children.iter().any(|c| clip_art_left_out(c, taken))
        }
        _ => true,
    }
}

/// The clip groups and clipping layers whose clipping path is among `ids` (top-level objects, in paint order) with
/// all the art it clips ([`clip_art_left_out`]). Of clips inside one another, only the innermost.
fn whole_clips(d: &Document, ids: &[NodeId]) -> Vec<WholeClip> {
    if ids.len() < 2 {
        return Vec::new();
    }
    let taken: HashSet<_> = ids.iter().copied().collect();
    let paths = d.index_paths(ids.iter().copied());
    let mut selected: Vec<_> = ids.iter().enumerate().filter_map(|(i, id)| Some((paths.get(id)?.as_slice(), i))).collect();
    selected.sort_unstable();
    // Every candidate is the parent of a selected mask.
    let parents: BTreeSet<_> = selected.iter().filter_map(|(path, _)| path.split_last().map(|(_, up)| up)).collect();
    let mut clips = Vec::new();
    let mut inner: Option<&[usize]> = None;
    for up in parents.into_iter().rev() {
        if inner.is_some_and(|p| p.starts_with(up)) {
            continue;
        }
        let Some(clip) = d.node_at(up) else { continue };
        let Some(path) = clip.clipping_path().filter(|path| taken.contains(&path.id)) else { continue };
        // Descendants occupy one range in the sorted paths.
        let start = selected.partition_point(|(p, _)| *p <= up);
        let count = selected[start..].partition_point(|(p, _)| p.starts_with(up));
        if count < 2 || clip.children().into_iter().flatten().any(|c| clip_art_left_out(c, &taken)) {
            continue;
        }
        let mut members: Vec<_> = selected[start..start + count].iter().map(|(_, i)| *i).collect();
        members.sort_unstable();
        clips.push(WholeClip { clip: clip.id, path: path.id, members: members.into_iter().map(|i| ids[i]).collect() });
        inner = Some(up);
    }
    clips.reverse();
    clips
}

/// The objects to group for `ids` (top-level objects, in paint order) so that each clipping path taken with all the
/// art it clips clips that art and nothing else. When `ids` holds other objects too, a clip group stands for its
/// members, those left out of `ids` included, and a new clip group in a clipping layer for the layer's. A command
/// that checks what it groups checks these.
pub(crate) fn take_clips_whole(d: &mut Document, ids: &[NodeId]) -> Result<Vec<NodeId>> {
    let mut ids = ids.to_vec();
    // Each pass takes clips inside other clips one level up.
    loop {
        let clips = whole_clips(d, &ids);
        if clips.iter().all(|clip| clip.members.len() == ids.len()) {
            return Ok(ids);
        }
        let mut stand_ins: HashMap<NodeId, Option<NodeId>> = HashMap::new();
        for WholeClip { clip, path, members } in clips {
            let whole = if d.node(clip).is_some_and(Node::is_layer) { join(d, &members, Some(path))? } else { clip };
            stand_ins.extend(members.iter().enumerate().map(|(i, id)| (*id, (i == 0).then_some(whole))));
        }
        ids = ids.into_iter().filter_map(|id| stand_ins.get(&id).copied().unwrap_or(Some(id))).collect();
    }
}

/// Put `ids` in a new group where the last of them was. `path`: the one of them the group clips by.
fn join(d: &mut Document, ids: &[NodeId], path: Option<NodeId>) -> Result<NodeId> {
    let gid = d.alloc_id();
    let group = |children| {
        let mut group = Node::group(gid, children);
        if let Some(path) = path {
            for child in group.children_mut().into_iter().flatten().filter(|c| c.id == path) {
                Arc::make_mut(child).set_clipping_path(true);
            }
            group.set_clips(true);
        }
        group
    };
    Ok(crate::cmd::textwrap::wrap_objects(d, ids, group)?)
}

/// Put `ids` (top-level objects, in paint order) in a new group where the front-most one was. A clipping path
/// among them with all the art it clips goes on clipping that art ([`take_clips_whole`]): when they are all of
/// `ids`, the new group is a clip group.
pub(crate) fn group_nodes(d: &mut Document, ids: &[NodeId]) -> Result<NodeId> {
    if ids.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let ids = take_clips_whole(d, ids)?;
    let path = whole_clips(d, &ids).first().map(|clip| clip.path);
    join(d, &ids, path)
}

/// Whether `ids` hold a clipping path and all the art it clips, so that [`group_nodes`] keeps the clip.
pub(crate) fn has_whole_clip(d: &Document, ids: &[NodeId]) -> bool {
    !whole_clips(d, ids).is_empty()
}

/// Put `ids` in a new plain group where the front-most one was, for a Pathfinder effect on it. The effect combines the
/// members of a plain group and leaves a clip group as it is, so a clipping path among them becomes a member.
pub(crate) fn group_operands(d: &mut Document, ids: &[NodeId]) -> Result<NodeId> {
    join(d, ids, None)
}

/// The status message of an Ungroup that leaves every selected group whole because each is a clip group or the
/// clipping path of one.
const UNGROUP_KEEPS_CLIP_GROUPS: &str =
    "Ungroup leaves clipping masks whole: select the clip group and use Object › Clipping Mask › Release to remove its mask";

/// The status message of an Ungroup that leaves every selected group whole because each is the clipping path of a
/// clipping layer.
const UNGROUP_KEEPS_LAYER_CLIPS: &str =
    "Ungroup leaves clipping masks whole: use Make/Release Clipping Mask in the Layers panel on the layer to remove its mask";

/// The status message of an Ungroup that leaves every selected group whole when the selection holds both kinds.
const UNGROUP_KEEPS_BOTH_CLIPS: &str = "Ungroup leaves clipping masks whole: select a clip group and use Object › Clipping Mask › Release, \
     or use Make/Release Clipping Mask in the Layers panel on a clipping layer, to remove its mask";

/// The clip group or clipping layer that `id` is the clipping path of.
fn clip_of(d: &Document, id: NodeId) -> Option<&Node> {
    d.parent_of(id).and_then(|p| d.node(p)).filter(|p| p.clipping_path().is_some_and(|c| c.id == id))
}

/// Is `id` the clipping path of a clipping layer?
fn is_layer_clipping_path(d: &Document, id: NodeId) -> bool {
    clip_of(d, id).is_some_and(Node::is_layer)
}

/// Is `id` a group that Ungroup leaves whole when it keeps clipping masks: a clip group, or a group that is
/// the clipping path of the clip group or clipping layer that holds it?
fn is_mask_group(d: &Document, id: NodeId) -> bool {
    d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. }) && (n.clips() || clip_of(d, id).is_some()))
}

/// Is `id` a group that Ungroup takes apart (`clips`: clip groups and groups used as clipping paths too)?
fn ungroup_takes(d: &Document, id: NodeId, clips: bool) -> bool {
    d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. })) && (clips || !is_mask_group(d, id))
}

/// Whether Ungroup can take apart an outermost selected object, with General › Ungroup Keeps Clipping Masks
/// as it is set.
pub fn selection_has_ungroup_target(s: &Session) -> bool {
    can_ungroup_selection(s).is_ok()
}

/// [`selection_has_ungroup_target`], with the reason when there is none: the message of an Ungroup that keeps the
/// selected clipping masks whole, else that no group is selected.
pub(crate) fn can_ungroup_selection(s: &Session) -> std::result::Result<(), String> {
    let ids = selected_roots(s).map_err(|error| error.to_string())?;
    let d = &s.doc().map_err(|error| error.to_string())?.doc;
    let clips = !s.prefs.ungroup_keeps_clipping_masks;
    if ids.iter().any(|id| ungroup_takes(d, *id, clips)) {
        return Ok(());
    }
    Err(kept_masks_message(d, &ids).unwrap_or("select a group").into())
}

/// The status message of an Ungroup that finds only clip groups and groups used as clipping paths among `ids` and
/// keeps them whole. `None` when `ids` holds neither.
fn kept_masks_message(d: &Document, ids: &[NodeId]) -> Option<&'static str> {
    let masks: Vec<NodeId> = ids.iter().copied().filter(|id| is_mask_group(d, *id)).collect();
    if masks.is_empty() {
        return None;
    }
    // A clip group that is also the clipping path of a clipping layer holds both masks.
    let layer = masks.iter().any(|id| is_layer_clipping_path(d, *id));
    let group = masks.iter().any(|id| !is_layer_clipping_path(d, *id) || d.node(*id).is_some_and(Node::clips));
    Some(match (layer, group) {
        (true, true) => UNGROUP_KEEPS_BOTH_CLIPS,
        (true, false) => UNGROUP_KEEPS_LAYER_CLIPS,
        _ => UNGROUP_KEEPS_CLIP_GROUPS,
    })
}

pub(super) fn ungroup(s: &mut Session, p: &Value) -> Result<Value> {
    let clips = ungroups_clip_groups(s, p)?;
    let ids = selected_roots(s)?;
    // With no group to take apart, the document, the selection and the undo history stay as they are.
    let d = &s.doc()?.doc;
    if !ids.iter().any(|id| ungroup_takes(d, *id, clips)) {
        return kept_masks_message(d, &ids).map_or_else(ok, |warning| Ok(json!({ "warning": warning })));
    }
    s.edit_keeping_template_sources("Ungroup", &ids, |d, sel| {
        let mut new_sel = vec![];
        let mut ungrouped = vec![];
        for id in &ids {
            let Some(n) = d.node(*id) else { continue };
            let NodeKind::Group { children, clip } = &n.kind else {
                new_sel.push(*id);
                continue;
            };
            if !clips && is_mask_group(d, *id) {
                new_sel.push(*id);
                continue;
            }
            let mut out = Vec::with_capacity(children.len());
            for c in n.members_with_text_wrap() {
                let mut c = Arc::unwrap_or_clone(c);
                // The clipping path keeps its paint (none, unless painted after Make) and loses the
                // mark only a clip holds.
                if *clip {
                    c.set_clipping_path(false);
                }
                // Each member keeps its own opacity; the group's opacity goes with the group.
                new_sel.push(c.id);
                out.push(c);
            }
            // The marks of a graph are not drawn again once it is ungrouped, so their symbol sets get densities.
            let densities = d.graph_set_densities(n);
            d.add_set_densities(densities);
            // The one object of a group used as a clipping path clips in its place.
            if let [only] = out.as_slice()
                && clip_of(d, *id).is_some()
            {
                let only = only.id;
                d.clipping_replacements.push((*id, only));
            }
            ungrouped.push((*id, out));
        }
        let left = ungrouped.iter().map(|(id, out): &(NodeId, Vec<Node>)| (*id, out.iter().map(|n| n.id).collect())).collect();
        crate::cmd::addons::keep_clip_paint(d, &ids, &left);
        d.insert_beside(ungrouped, true)?;
        sel.set(new_sel);
        Ok(())
    })?;
    ok()
}

/// Does Ungroup take clip groups apart (`includeClipGroups` param, else General › Ungroup Keeps Clipping
/// Masks off)? Noted in the journal, so a replay ungroups the same way whatever the preference is at the
/// time. A saved step without `includeClipGroups` was recorded before the preference existed, so it takes
/// clip groups apart as it did then. Outside a replay, params that are not an object are refused, since
/// the journal could not note the value in them.
fn ungroups_clip_groups(s: &mut Session, p: &Value) -> Result<bool> {
    if !s.replaying() && !matches!(p, Value::Null | Value::Object(_)) {
        return Err(bad("object.ungroup", "params must be an object"));
    }
    let default = s.replaying() || !s.prefs.ungroup_keeps_clipping_masks;
    let on = crate::cmd::switch_or(p, "includeClipGroups", default, "object.ungroup")?;
    s.note_journal("includeClipGroups", json!(on));
    Ok(on)
}

pub(super) fn lock(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_lock_hide_roots(s)?;
    let d = &s.doc()?.doc;
    // A smart connector's label is locked with it. Ruler guides are not objects in paint order.
    let (objects, guides): (Vec<_>, Vec<_>) = ids.into_iter().partition(|id| d.node(*id).is_some());
    let mut ids = crate::cmd::connector::with_labels_after(d, &objects);
    ids.extend(guides);
    // With every selected object already locked, the document and its undo history stay as they
    // are, and the objects are deselected.
    if ids.iter().all(|id| d.node(*id).is_none_or(|n| n.locked)) {
        s.select(|_, sel| sel.clear())?;
        return ok();
    }
    s.edit("Lock", |d, sel| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                n.locked = true;
            }
        }
        sel.clear();
        Ok(())
    })?;
    ok()
}

/// The selected objects ([`selected_roots`]) and ruler guides that Lock › Selection and Hide ›
/// Selection change: in isolation mode, only the objects inside the isolated object, where a path
/// of the isolated compound path is an object of its own. A guide counts while it can be edited
/// (it and its layer shown and unlocked, and Lock Guides off).
fn selected_lock_hide_roots(s: &Session) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    match crate::cmd::ordinary_isolation(st) {
        Some(root) => crate::cmd::edit::selected_roots_inside(s, root, false),
        None => {
            let mut ids = selected_roots(s)?;
            if !s.guides_locked() {
                let d = &st.doc;
                ids.extend(st.selection.guides.iter().copied().filter(|id| d.ruler_guide(*id).is_some_and(|g| d.guide_editable(&g))));
            }
            Ok(ids)
        }
    }
}

/// The objects and ruler guides in `d` that `f` picks (layers never).
fn collect_flag(d: &Document, f: impl Fn(&Node) -> bool) -> Vec<NodeId> {
    let mut v = vec![];
    d.walk(|n| {
        if !n.is_layer() && f(n) {
            v.push(n.id)
        }
    });
    v
}

/// Select what Unlock All or Show All changed (`ids`): the objects, and the ruler guides among
/// them as guides (a guide that still can't be edited is then dropped from the selection).
fn select_changed(d: &Document, sel: &mut vectorcraft_doc::Selection, ids: &[NodeId]) {
    let guides: std::collections::HashSet<NodeId> = d.ruler_guides().into_iter().filter_map(|g| g.id).collect();
    let (on_guides, objects): (Vec<NodeId>, Vec<NodeId>) = ids.iter().copied().partition(|id| guides.contains(id));
    sel.set(objects);
    sel.guides = on_guides;
}

/// The objects that `f` picks for `object.unlockAll` and `object.showAll` (`cmd`): in the whole
/// document (its ruler guides included), inside the isolated object in isolation mode, or with `scope: "group"` inside the
/// groups that hold the selected objects (in isolation mode, only the objects of those groups
/// that are inside the isolated object). A selected group is the group that holds its own
/// members, and the objects of a group inside another such group are taken once. With
/// `scope: "group"` and no selected object in a group, it returns an error.
fn collect_flag_in_scope(s: &Session, cmd: &str, p: &Value, f: impl Fn(&Node) -> bool) -> Result<Vec<NodeId>> {
    let st = s.doc()?;
    let d = &st.doc;
    if choice(p, cmd, "scope", &["document", "group"])? != Some("group") {
        if let Some(root) = crate::cmd::ordinary_isolation(st) {
            let mut ids = vec![];
            if let Some(node) = d.node(root) {
                for child in node.children().into_iter().flatten() {
                    child.walk(&mut |n| {
                        if !n.is_layer() && !n.is_ruler_guide() && f(n) {
                            ids.push(n.id);
                        }
                    });
                }
            }
            return Ok(ids);
        }
        return Ok(collect_flag(d, f));
    }
    let is_group = |id: &NodeId| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. }));
    let mut groups: Vec<NodeId> = st.selection.objects.iter().filter_map(|id| d.ancestry(*id)?.into_iter().rev().find(is_group)).collect();
    groups.sort();
    groups.dedup();
    if groups.is_empty() {
        return Err(EngineError::Other("nothing selected is in a group".into()));
    }
    let mut v = vec![];
    for g in &groups {
        if d.ancestry(*g).is_some_and(|a| a.iter().any(|up| up != g && groups.contains(up))) {
            continue;
        }
        for c in d.node(*g).and_then(Node::children).into_iter().flatten() {
            c.walk(&mut |n| {
                if !n.is_layer() && !n.is_ruler_guide() && f(n) {
                    v.push(n.id)
                }
            });
        }
    }
    // In isolation mode only the objects inside the isolated object are taken.
    if let Some(root) = crate::cmd::ordinary_isolation(st) {
        v.retain(|id| crate::cmd::inside_isolation(d, root, *id));
    }
    Ok(v)
}

pub(super) fn unlock_all(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = collect_flag_in_scope(s, "object.unlockAll", p, |n| n.locked)?;
    // With nothing locked, the document, the selection and the undo history stay as they are.
    if ids.is_empty() {
        return Ok(json!({ "count": 0 }));
    }
    s.edit("Unlock All", |d, sel| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                n.locked = false;
            }
        }
        select_changed(d, sel, &ids);
        Ok(())
    })?;
    Ok(json!({ "count": ids.len() }))
}

pub(super) fn hide(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_lock_hide_roots(s)?;
    let d = &s.doc()?.doc;
    // A smart connector's label is hidden with it. Ruler guides are not objects in paint order.
    let (objects, guides): (Vec<_>, Vec<_>) = ids.into_iter().partition(|id| d.node(*id).is_some());
    let mut ids = crate::cmd::connector::with_labels_after(d, &objects);
    ids.extend(guides);
    // With every selected object already hidden, the document and its undo history stay as they
    // are, and the objects are deselected.
    if ids.iter().all(|id| d.node(*id).is_none_or(|n| !n.visible)) {
        s.select(|_, sel| sel.clear())?;
        return ok();
    }
    s.edit("Hide", |d, sel| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                n.visible = false;
            }
        }
        sel.clear();
        Ok(())
    })?;
    ok()
}

pub(super) fn show_all(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = collect_flag_in_scope(s, "object.showAll", p, |n| !n.visible)?;
    // With nothing hidden, the document, the selection and the undo history stay as they are.
    if ids.is_empty() {
        return Ok(json!({ "count": 0 }));
    }
    s.edit("Show All", |d, sel| {
        for id in &ids {
            if let Some(n) = d.node_mut(*id) {
                n.visible = true;
            }
        }
        select_changed(d, sel, &ids);
        Ok(())
    })?;
    Ok(json!({ "count": ids.len() }))
}

/// The reply of `run`, with the Text Wrap warning when a Live Paint group that took the paths drawn in it
/// ([`add_drawn_live_paint`]) lost its text wrap options.
fn warning_of_drawn_paths(s: &mut Session, p: &Value, run: fn(&mut Session, &Value) -> Result<Value>) -> Result<Value> {
    let (mut reply, wrap_dropped) = with_dropped(|| run(s, p))?;
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

pub(super) fn isolate(s: &mut Session, p: &Value) -> Result<Value> {
    warning_of_drawn_paths(s, p, isolate_object)
}

pub(super) fn exit_isolation(s: &mut Session, p: &Value) -> Result<Value> {
    warning_of_drawn_paths(s, p, leave_isolation)
}

fn isolate_object(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "object.isolate")?
        .or_else(|| s.active().and_then(|d| d.selection.objects.first().copied()))
        .or_else(|| {
            // General › Enter Isolation Mode Isolates the Active Layer When Nothing Is Selected
            // (off by default): with no id and no selection, isolate the active layer, but only
            // when the document has more than one top-level layer and no isolation mode is active.
            // A guide- or slice-only selection is still a selection, so it stays as it was.
            if !s.prefs.isolate_active_layer_when_nothing_selected {
                return None;
            }
            let st = s.active()?;
            let nothing_selected = st.selection.guides.is_empty() && st.selection.slices.is_empty();
            (st.isolation.is_none() && nothing_selected && st.doc.layers.len() > 1).then(|| st.current_layer()).flatten()
        })
        .ok_or_else(|| bad("object.isolate", "missing id"))?;
    let guides_locked = s.menu.guides_locked;
    let (isolation, prev, layer_name) = {
        let st = s.doc_mut()?;
        // Groups, layers and single objects (a path, a compound path, an image…); type isn't
        // isolated: a double-click on it edits its text.
        if matches!(st.doc.node(id).ok_or(EngineError::NoNode(id))?.kind, NodeKind::Text(_)) {
            return Err(bad("object.isolate", "type objects can't be isolated"));
        }
        if st.doc.node(id).is_some_and(|n| n.is_ruler_guide()) {
            return Err(bad("object.isolate", "ruler guides can't be isolated"));
        }
        let isolation =
            st.doc.node(id).filter(|n| n.extras().shaper.is_some()).and_then(|n| n.children()).and_then(|c| c.first()).map_or(id, |n| n.id);
        // A hidden or locked object, one in a hidden or locked group or layer, and a guide path while
        // Lock Guides is on aren't isolated either: a click with the Selection tool doesn't select them.
        // A Shaper Group isolates its source group, so that group is the one checked.
        if !st.doc.is_editable(isolation) {
            return Err(bad("object.isolate", "the object is hidden or locked"));
        }
        if guides_locked && crate::is_guide_path(&st.doc, isolation) {
            return Err(EngineError::Other("guides are locked".into()));
        }
        // While a symbol is edited, only its art on the editing layer is isolated.
        if let Some(layer) = st.doc.symbol_edit.as_ref().map(|e| e.layer)
            && !st.doc.ancestry(isolation).is_some_and(|a| a.contains(&layer))
        {
            return Err(bad("object.isolate", "the object is outside the isolated group"));
        }
        // The name a toast names when the isolated object is a layer (shown by the app).
        let layer_name = st.doc.node(isolation).filter(|n| n.is_layer()).map(|n| n.display_name());
        (isolation, st.isolation, layer_name)
    };
    if let Some(prev) = prev
        && prev != isolation
    {
        crate::cmd::settle_interaction(s)?;
        add_drawn_live_paint(s, prev, Some(isolation))?;
        let st = s.doc_mut()?;
        crate::cmd::distortcmds::finish_edit_text(st, prev);
    }
    {
        let st = s.doc_mut()?;
        st.choose_isolation(Some(isolation));
        st.selection.clear();
        // New art on a locked artboard, now deselected, is protected.
        st.sync_new_art();
        st.revision += 1;
    }
    // Entering isolation mode on a layer tells the user which layer it is.
    if prev != Some(isolation)
        && let Some(name) = layer_name
    {
        s.toast(crate::cmd::toast::Toast::own(format!("Layer [{name}] entered isolation mode."), crate::cmd::toast::Level::Info));
    }
    ok()
}

/// Leaving isolation mode in `isolated` for `next` (None: out of isolation mode) adds the paths drawn
/// in each Live Paint group that is `isolated` or holds it to that group, as `livePaint.merge` does,
/// innermost group first, one undo step per group ([`crate::cmd::buildcmds::merge_drawn_in_isolation`]).
/// A group that `next` is or is inside is skipped, since isolation stays in it. → the outermost group
/// that paths were added to. The groups done stay as they are when a later one fails, so the error then
/// also says that they lost text wrap options.
fn add_drawn_live_paint(s: &mut Session, isolated: NodeId, next: Option<NodeId>) -> Result<Option<NodeId>> {
    let d = &s.doc()?.doc;
    let stays = next.and_then(|n| d.ancestry(n)).unwrap_or_default();
    let left: Vec<NodeId> = crate::cmd::buildcmds::isolated_live_paints(d, isolated).into_iter().filter(|g| !stays.contains(g)).collect();
    let (mut added, mut lost) = (None, false);
    for g in left {
        match with_dropped(|| crate::cmd::buildcmds::merge_drawn_in_isolation(s, g)) {
            Ok((merged, wrap_dropped)) => {
                lost |= wrap_dropped;
                if merged {
                    added = Some(g);
                }
            }
            Err(e) if lost => return Err(EngineError::Other(format!("{e}. {WRAPS_DROPPED}"))),
            Err(e) => return Err(e),
        }
    }
    Ok(added)
}

fn leave_isolation(s: &mut Session, p: &Value) -> Result<Value> {
    let key = "all";
    let all = match p.get(key) {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("object.exitIsolation", format!("`{key}` must be true or false")))?,
    };
    // Opacity mask editing, pattern editing and symbol editing isolate their editing layer. Leaving
    // isolation mode then leaves that mode, as Stop Editing Opacity Mask and the isolation bar's
    // Done do. A group isolated inside the symbol's art goes back to the symbol's layer.
    let st = s.doc()?;
    if let Some(layer) = st.doc.symbol_edit.as_ref().map(|e| e.layer)
        && let Some(inner) = st.isolation.filter(|i| *i != layer && st.doc.ancestry(*i).is_some_and(|a| a.contains(&layer)))
    {
        crate::cmd::settle_interaction(s)?;
        let left = add_drawn_live_paint(s, inner, Some(layer))?.unwrap_or(inner);
        let st = s.doc_mut()?;
        crate::cmd::distortcmds::finish_edit_text(st, inner);
        st.choose_isolation(Some(layer));
        st.selection.set([left]);
        st.selections = st.selections.wrapping_add(1);
        st.revision += 1;
        return ok();
    }
    let leave_mode: Option<fn(&mut Session, &Value) -> Result<Value>> = if st.doc.mask_edit.is_some() {
        Some(crate::cmd::maskedit::leave)
    } else if st.doc.pattern_edit.is_some() {
        Some(crate::cmd::patterncmds::pattern_done)
    } else if st.doc.symbol_edit.is_some() {
        Some(crate::cmd::symboledit::leave)
    } else {
        None
    };
    if let Some(leave_mode) = leave_mode {
        if let Some(i) = st.isolation {
            crate::cmd::settle_interaction(s)?;
            add_drawn_live_paint(s, i, None)?;
            crate::cmd::distortcmds::finish_edit_text(s.doc_mut()?, i);
        }
        leave_mode(s, p)?;
        return ok();
    }
    let menu = s.menu.clone();
    let prev = st.isolation;
    // An isolated sublayer goes up to its parent layer, which stays isolated, unless `all` is true or
    // that layer is hidden or locked; anything else leaves isolation mode.
    let up = prev
        .filter(|i| !all && st.doc.node(*i).is_some_and(Node::is_layer))
        .and_then(|i| st.doc.parent_of(i))
        .filter(|parent| st.doc.is_editable(*parent));
    if let Some(i) = prev {
        crate::cmd::settle_interaction(s)?;
        let left = add_drawn_live_paint(s, i, up)?.unwrap_or(i);
        let st = s.doc_mut()?;
        st.isolation = up;
        crate::cmd::distortcmds::finish_edit_text(st, i);
        let target = st.doc.parent_of(left).filter(|p| st.doc.node(*p).is_some_and(|n| n.extras().shaper.is_some())).unwrap_or(left);
        st.selection.set([target]);
        st.selections = st.selections.wrapping_add(1);
        // A guide path isolated while Lock Guides is on isn't selected (#1534).
        crate::deselect_hidden(&menu, &st.doc, &mut st.selection);
        // The art on a locked artboard can't be selected.
        st.protect_locked_artboards(&[], &Default::default(), None);
    }
    let st = s.doc_mut()?;
    st.choose_isolation(st.isolation);
    st.revision += 1;
    ok()
}

#[cfg(test)]
mod tests {
    use super::{Arc, Node, NodeId, Session, group_nodes, json, whole_clips};

    fn clipped_art() -> (Session, NodeId, NodeId, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let mut rect =
            |x| NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let art = rect(10);
        let mask = rect(30);
        let group = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
        // Make puts the mask on top: start with it under the art.
        s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        (s, group, art, mask)
    }

    /// A clipping path that only its place identifies is marked in the clip group that Group makes.
    #[test]
    fn grouping_a_whole_clip_marks_an_unmarked_mask_under_the_art() {
        let (mut s, clip, art, mask) = clipped_art();
        s.edit("Unmark the mask", |d, _| {
            d.node_mut(mask).unwrap().set_clipping_path(false);
            Ok(())
        })
        .unwrap();
        let made = s.edit("Group", |d, _| group_nodes(d, &[mask, art])).unwrap();
        let d = &s.doc().unwrap().doc;
        let path = d.node(made).unwrap().clipping_path().unwrap();
        assert_eq!((path.id, path.is_clipping_path()), (mask, true));
        assert_eq!(d.node(made).unwrap().children().unwrap().last().unwrap().id, art, "the paint order stays");
        assert!(!d.node(clip).unwrap().clips());
    }

    #[test]
    fn a_whole_clip_includes_selected_art_from_a_hidden_group() {
        let (mut s, clip, art, mask) = clipped_art();
        s.edit("Hide a group in the clip", |d, _| {
            let [held, id] = [(); 2].map(|()| d.alloc_id());
            let mut hidden = Node::group(id, vec![Arc::new(Node::group(held, vec![]))]);
            hidden.visible = false;
            d.insert(Some(clip), usize::MAX, hidden)?;
            assert_eq!(whole_clips(d, &[mask, art])[0].members, [mask, art]);
            assert_eq!(whole_clips(d, &[mask, art, held])[0].members, [mask, art, held]);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_clip_is_whole_when_all_art_in_its_subgroup_is_selected() {
        let (mut s, clip, art, mask) = clipped_art();
        s.edit("Add a subgroup in the clip", |d, _| {
            let [group, other] = [(); 2].map(|()| d.alloc_id());
            d.insert(Some(clip), usize::MAX, Node::group(group, vec![Arc::new(Node::group(other, vec![]))]))?;
            d.move_node(art, Some(group), 0)?;
            assert!(whole_clips(d, &[mask, art]).is_empty());
            let whole = whole_clips(d, &[mask, art, other]);
            assert_eq!(whole.len(), 1);
            assert_eq!((whole[0].clip, whole[0].path), (clip, mask));
            assert_eq!(whole[0].members, [mask, art, other]);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_live_paint_group_in_a_clip_counts_as_one_object() {
        let (mut s, clip, art, mask) = clipped_art();
        let id = s.execute("livePaint.make", &json!({"ids": [art.0]})).unwrap()["id"].as_u64().unwrap();
        let live = NodeId(id);
        let d = &s.doc().unwrap().doc;
        let group = d.node(live).unwrap();
        assert_eq!(d.parent_of(live), Some(clip));
        let whole = whole_clips(d, &[mask, live]);
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].clip, clip);
        let mut parts = vec![mask];
        group.walk(&mut |n| {
            if n.id != live {
                parts.push(n.id);
            }
        });
        assert!(parts.len() > 1);
        assert!(whole_clips(d, &parts).is_empty());
    }

    /// A sublayer left out of a clipping layer's members counts once it holds shown art.
    #[test]
    fn an_empty_sublayer_does_not_keep_a_clip_from_being_whole() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let whole = s
            .edit("Clipping layer", |d, _| {
                let layer = d.default_layer();
                let [a, b, sublayer, art] = [(); 4].map(|()| d.alloc_id());
                for id in [a, b] {
                    d.insert(layer, usize::MAX, Node::group(id, vec![]))?;
                }
                d.insert(layer, usize::MAX, Node::layer(sublayer, "Sublayer", vectorcraft_doc::LayerColor::Preset(0)))?;
                layer.and_then(|id| d.node_mut(id)).unwrap().set_clips(true);
                let empty = whole_clips(d, &[a, b]).len();
                d.insert(Some(sublayer), 0, Node::group(art, vec![]))?;
                Ok((empty, whole_clips(d, &[a, b]).len(), whole_clips(d, &[a, b, art]).len()))
            })
            .unwrap();
        assert_eq!(whole, (1, 0, 1));
    }

    #[test]
    fn new_group_honors_index_zero_with_a_marked_mask_first_or_on_top() {
        for compound in [false, true] {
            for on_top in [false, true] {
                let (mut s, group, art, mask) = clipped_art();
                if on_top {
                    s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
                    s.execute("object.arrange.bringToFront", &json!({})).unwrap();
                }
                let before = s.doc().unwrap().doc.node(group).unwrap();
                assert_eq!(before.clipping_path().unwrap().id, mask);
                assert!(before.clipping_path().unwrap().is_clipping_path());
                assert_eq!(before.children().unwrap().last().unwrap().id == mask, on_top);
                let selection = s.doc().unwrap().selection.objects.clone();
                let made = NodeId(
                    s.execute("object.newGroup", &json!({"parent": group.0, "index": 0, "compound": compound})).unwrap()["id"].as_u64().unwrap(),
                );
                let st = s.doc().unwrap();
                let parent = st.doc.node(group).unwrap();
                let expected = if on_top { vec![made, art, mask] } else { vec![made, mask, art] };
                assert_eq!(parent.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), expected);
                assert_eq!(parent.clipping_path().unwrap().id, mask);
                assert_eq!(st.selection.objects, selection);
            }
        }
    }

    #[test]
    fn new_group_under_an_unmarked_mask_marks_the_mask() {
        for compound in [false, true] {
            let (mut s, group, art, mask) = clipped_art();
            // A clip built in code may have a mask that only its place identifies.
            s.edit("Unmark the mask", |d, _| {
                d.node_mut(mask).unwrap().set_clipping_path(false);
                Ok(())
            })
            .unwrap();
            assert!(!s.doc().unwrap().doc.node(group).unwrap().clipping_path().unwrap().is_clipping_path());
            let made =
                NodeId(s.execute("object.newGroup", &json!({"parent": group.0, "index": 0, "compound": compound})).unwrap()["id"].as_u64().unwrap());
            let st = s.doc().unwrap();
            let parent = st.doc.node(group).unwrap();
            assert_eq!(parent.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [made, mask, art]);
            assert_eq!(parent.clipping_path().unwrap().id, mask);
            assert!(parent.clipping_path().unwrap().is_clipping_path());
        }
    }
}
