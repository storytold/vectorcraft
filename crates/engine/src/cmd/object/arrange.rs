use super::align::choice;
use super::{Document, EngineError, Node, NodeId, NodeKind, Result, Session, Value, bad, json, object_param, ok, selected_roots};

pub(super) enum Arrange {
    Front,
    Forward,
    Backward,
    Back,
}

pub(super) fn arrange(s: &mut Session, how: Arrange) -> Result<Value> {
    let mut ids = selected_roots(s)?;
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
            for (k, id) in group.iter().enumerate() {
                let Some((_, idx, _)) = d.position(*id) else { continue };
                // The parent's art, without the ruler guides that stay above it.
                let len = d.children(par).map_or(0, |ch| Node::guide_run_start(ch));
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
    let placed: Vec<(NodeId, Option<NodeId>)> = ids.iter().map(|i| (*i, st.doc.parent_of(*i))).collect();
    let left = crate::cmd::intertwine::groups_of(&st.doc, &ids);
    s.edit("Send to Current Layer", |d, sel| {
        let moved = d.remove_many(&ids)?;
        let ch = d.children_mut(Some(layer))?;
        let at = Node::guide_run_start(ch);
        ch.splice(at..at, moved);
        // Members sent out of an Intertwine group leave it as ordinary art.
        crate::cmd::intertwine::settle_members(d, &placed, &left)?;
        sel.prune(d);
        Ok(())
    })?;
    ok()
}

pub(super) fn group(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    let gid = s.edit("Group", |d, sel| {
        let gid = group_nodes(d, &ids)?;
        sel.set([gid]);
        Ok(gid)
    })?;
    Ok(json!({ "id": gid.0 }))
}

/// `object.newGroup`: an empty group, or with `compound` an empty compound path, in a layer or a
/// group (default: the current layer), on top of its contents or at `index` (0 = bottom; refused
/// in an Image Trace object, whose source image stays at the bottom). The selection stays as it is.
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
    let d = &st.doc;
    let Some(n) = d.node(parent) else { return Err(bad(C, format!("no layer or group {}", parent.0))) };
    if !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) || n.extras().graph.is_some() {
        return Err(bad(C, format!("{} is not a layer or group", parent.0)));
    }
    // A Shaper group rebuilds its contents from the source art it holds first.
    if n.extras().shaper.is_some() {
        return Err(bad(C, format!("{} is a Shaper group, whose contents are made from its source art", parent.0)));
    }
    if !d.is_editable(parent) {
        return Err(bad(C, "the layer or group is hidden or locked"));
    }
    // An Image Trace object keeps its source image first; a group below it would end the tracing.
    if index == 0 && crate::cmd::is_trace_group(n) {
        return Err(bad(C, "index 0 of an Image Trace object is its source image; use index 1 or more"));
    }
    let label = if compound { "Compound Path" } else { "Group" };
    let gid = s.edit(label, |d, _| {
        let gid = d.alloc_id();
        // Only an unmarked legacy mask depends on staying first. An explicitly marked mask
        // keeps clipping wherever it sits, so new art may go below it.
        let legacy_mask = d.node(parent).and_then(Node::clipping_path).is_some_and(|mask| !mask.is_clipping_path());
        let index = if legacy_mask { index.max(1) } else { index };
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

/// Put `ids` (top-level objects, in paint order) in a new group where the front-most one was.
pub(crate) fn group_nodes(d: &mut Document, ids: &[NodeId]) -> Result<NodeId> {
    if ids.is_empty() {
        return Err(EngineError::Other("nothing selected".into()));
    }
    let gid = d.alloc_id();
    let mask = ids.last().and_then(|id| d.parent_of(*id)).and_then(|id| d.node(id)).and_then(Node::clipping_path).map(|n| n.id);
    let wrapped = d.wrap(ids, |children| Node::group(gid, children))?;
    if let Some(mask) = mask.filter(|mask| ids == [*mask]) {
        d.clipping_replacements.push((mask, wrapped));
    }
    Ok(wrapped)
}

pub(super) fn ungroup(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    // With no group selected, the document, the selection and the undo history stay as they are.
    let d = &s.doc()?.doc;
    if !ids.iter().any(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group { .. }))) {
        return ok();
    }
    s.edit("Ungroup", |d, sel| {
        let mut new_sel = vec![];
        let mut ungrouped = vec![];
        for id in &ids {
            let Some(n) = d.node(*id) else { continue };
            let NodeKind::Group { children, clip } = &n.kind else {
                new_sel.push(*id);
                continue;
            };
            let mut out = Vec::with_capacity(children.len());
            for c in children {
                let mut c = (**c).clone();
                // The clipping path keeps its paint (none, unless painted after Make) and loses the
                // mark only a clip holds.
                if *clip {
                    c.set_clipping_path(false);
                }
                // Each member keeps its own opacity; the group's opacity goes with the group.
                new_sel.push(c.id);
                out.push(c);
            }
            ungrouped.push((*id, out));
        }
        d.insert_beside(ungrouped, true)?;
        sel.set(new_sel);
        Ok(())
    })?;
    ok()
}

pub(super) fn lock(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_lock_hide_roots(s)?;
    // With every selected object already locked, the document and its undo history stay as they
    // are, and the objects are deselected.
    let d = &s.doc()?.doc;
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
    // With every selected object already hidden, the document and its undo history stay as they
    // are, and the objects are deselected.
    let d = &s.doc()?.doc;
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

pub(super) fn isolate(s: &mut Session, p: &Value) -> Result<Value> {
    let id = object_param(p, "id", "object.isolate")?
        .or_else(|| s.active().and_then(|d| d.selection.objects.first().copied()))
        .ok_or_else(|| bad("object.isolate", "missing id"))?;
    let guides_locked = s.menu.guides_locked;
    let (isolation, prev) = {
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
        (isolation, st.isolation)
    };
    if let Some(prev) = prev
        && prev != isolation
    {
        crate::cmd::settle_interaction(s)?;
        add_drawn_live_paint(s, prev, Some(isolation))?;
        let st = s.doc_mut()?;
        crate::cmd::distortcmds::finish_edit_text(st, prev);
    }
    let st = s.doc_mut()?;
    st.choose_isolation(Some(isolation));
    st.selection.clear();
    // New art on a locked artboard, now deselected, is protected.
    st.sync_new_art();
    st.revision += 1;
    ok()
}

/// Leaving isolation mode in `isolated` for `next` (None: out of isolation mode) adds the paths drawn
/// in each Live Paint group that is `isolated` or holds it to that group, as `livePaint.merge` does,
/// innermost group first, one undo step per group ([`crate::cmd::buildcmds::merge_drawn_in_isolation`]).
/// A group that `next` is or is inside is skipped, since isolation stays in it. → the outermost group
/// that paths were added to.
fn add_drawn_live_paint(s: &mut Session, isolated: NodeId, next: Option<NodeId>) -> Result<Option<NodeId>> {
    let d = &s.doc()?.doc;
    let stays = next.and_then(|n| d.ancestry(n)).unwrap_or_default();
    let left: Vec<NodeId> = crate::cmd::buildcmds::isolated_live_paints(d, isolated).into_iter().filter(|g| !stays.contains(g)).collect();
    let mut added = None;
    for g in left {
        if crate::cmd::buildcmds::merge_drawn_in_isolation(s, g)? {
            added = Some(g);
        }
    }
    Ok(added)
}

pub(super) fn exit_isolation(s: &mut Session, p: &Value) -> Result<Value> {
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
    use super::{NodeId, Session, json};

    fn clipped_art() -> (Session, NodeId, NodeId, NodeId) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let mut rect =
            |x| NodeId(s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap());
        let art = rect(10);
        let mask = rect(30);
        let group = NodeId(s.execute("object.clippingMask.make", &json!({"ids": [art.0, mask.0]})).unwrap()["id"].as_u64().unwrap());
        // Make keeps the mask on top; start with it first to also cover legacy ordering.
        s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
        s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        (s, group, art, mask)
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
    fn new_group_keeps_an_unmarked_legacy_mask_first() {
        for compound in [false, true] {
            let (mut s, group, art, mask) = clipped_art();
            // Old files and code-built clips may identify their mask only by its position.
            s.edit("Legacy mask fixture", |d, _| {
                d.node_mut(mask).unwrap().set_clipping_path(false);
                Ok(())
            })
            .unwrap();
            assert!(!s.doc().unwrap().doc.node(group).unwrap().clipping_path().unwrap().is_clipping_path());
            let made =
                NodeId(s.execute("object.newGroup", &json!({"parent": group.0, "index": 0, "compound": compound})).unwrap()["id"].as_u64().unwrap());
            let st = s.doc().unwrap();
            let parent = st.doc.node(group).unwrap();
            assert_eq!(parent.children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [mask, made, art]);
            assert_eq!(parent.clipping_path().unwrap().id, mask);
            assert!(!parent.clipping_path().unwrap().is_clipping_path());
        }
    }
}
