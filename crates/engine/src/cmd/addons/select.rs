//! Selection Tools (`addon.select.*`), a built-in add-on: Select by Artboards selects the objects
//! overlapping, fully inside or fully outside one or more chosen artboards (#5525), and Select by
//! Link Status selects the images and placed documents whose file is linked, embedded, missing or
//! modified (#5526), saying which ones it had to leave out and why. Edit Points Only narrows the
//! selection to the anchor points selected in it, dropping selected segments and objects without
//! anchor points. Its submenu (Object › Plug-ins › Selection Tools), the Links panel's menu items
//! and the dialogs are the UI's.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashSet};

use craft_geom::{PathData, Point};
use serde_json::{Value, json};
use vectorcraft_doc::{AnchorRef, LockedArtboards, Node, NodeId, NodeKind};

use super::super::links::{Status, statuses};
use super::super::panelcmds::listed_artboards;
use super::super::select::{is_selectable, on_artboard, selectable};
use super::super::{CommandSpec, bad, checked_ids_param, cmd, has_doc, switch_or, text_param};
use crate::{DocState, Result, Session};

/// How Select by Artboards relates an object to the chosen artboards (`relation`).
pub const RELATIONS: [&str; 3] = ["overlap", "inside", "outside"];

/// The link statuses Select by Link Status takes (`status`): a file found unchanged, pixels kept
/// in the document, a file not found, a file changed since it was read.
pub const LINK_STATUSES: [&str; 4] = ["linked", "embedded", "missing", "modified"];

/// The add-on's commands: Select by Artboards and Select by Link Status.
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "addon.select.byArtboards",
            "Select by Artboards",
            ["Object", "Plug-ins", "Selection Tools"],
            None,
            "{artboards: [index…] (0-based whole numbers, at least one), relation?: \"overlap\" (default: on at least one of them, as select.allOnArtboard takes it: the bounds overlap the artboard or the centre is on it) | \"inside\" (the bounds lie wholly within one of them, edges included) | \"outside\" (on none of them)} select those objects among the ones Select All takes (in isolation mode, the isolated container's); hidden and locked objects, objects on hidden, locked or template layers and art held by a locked artboard are left out. Bounds are geometric, a symbol instance's measured by its art → {count}",
            has_doc,
            by_artboards
        ),
        cmd!(
            "addon.select.byLinkStatus",
            "Select by Link Status",
            ["Object", "Plug-ins", "Selection Tools"],
            None,
            "{status: \"linked\" (its file found unchanged) | \"embedded\" | \"missing\" | \"modified\" (its file changed since it was read) | [several of them] (at least one), ids?: [object ids] (pick only among these; default: every image and placed document in the layers), add?: false (add to the selection instead of replacing it), zoom?: false (then zoom to the selection: the desktop app runs addon.arrange.zoomSelection when something was selected; elsewhere the result's zoom flag asks the caller to)} select the image objects and placed documents whose link has that status, as links.list reports it. Those that are hidden or locked, inside a hidden or locked object or layer, on a template layer, on a locked artboard while nothing is isolated, or outside the isolated group or layer are left out and listed with the reason. Only the selection changes, not the document → {count (how many it selected), selected: [ids] (in stacking order, bottom first), skipped: [{id, reason: hidden|locked|template|isolation}], zoom?: true}",
            has_doc,
            by_link_status
        ),
        cmd!(
            "addon.select.editPointsOnly",
            "Edit Points Only",
            ["Object", "Plug-ins", "Selection Tools"],
            None,
            "{segmentEnds?: false (true: the points at the ends of each selected segment stay selected, as anchor points; any non-boolean value, including null, is an error)} narrow the selection to paths and their selected anchor points: a path with selected anchor points keeps them; a path with selected segments drops the segments and keeps its other selected anchor points, and the points at the segments' ends leave the selection unless segmentEnds is true; a path selected whole stays selected whole and still receives object transforms, including stroke and effect scaling when enabled; a group or compound path selected whole gives way to the paths inside it, each selected whole unless it has an explicit anchor pick, leaving out hidden and locked ones, a Shaper Group's original shapes and, while guides are locked, paths made into guides; explicit anchor picks take precedence regardless of selection order; type, images, symbols, meshes and other objects without anchor points, and ruler guides, leave the selection. With nothing selected, or no anchor point left to keep, it is an error that leaves the selection as it was. The command does not add an undo step. In the desktop dialog, a successful preview or OK clears only that dialog's preview error if it is still the current status message → {changed (false when the selection already held only anchor points), count (the paths left selected), points (the anchor points selected on them)}",
            has_doc,
            edit_points_only
        ),
    ]
}

/// `addon.select.byArtboards`: select the objects Select All takes that overlap, lie inside or lie
/// outside the chosen artboards.
fn by_artboards(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.select.byArtboards";
    let relation = text_param(p, "relation", C)?.unwrap_or("overlap");
    if !RELATIONS.contains(&relation) {
        return Err(bad(C, "`relation` must be overlap, inside or outside"));
    }
    let listed = p.get("artboards").ok_or_else(|| bad(C, "missing `artboards`"))?;
    if listed.as_array().is_some_and(Vec::is_empty) {
        return Err(bad(C, "choose at least one artboard"));
    }
    let st = s.doc()?;
    let rects: Vec<_> =
        listed_artboards(&st.doc, listed, "artboards", C)?.into_iter().filter_map(|i| st.doc.artboards.get(i)).map(|a| a.rect).collect();
    let symbols = st.doc.symbol_boxes();
    let ids: Vec<NodeId> = selectable(&st.doc, st.isolation)
        .into_iter()
        .filter(|id| {
            let Some(n) = st.doc.node(*id) else { return false };
            match relation {
                "inside" => n.geometric_bounds_with(&symbols).is_some_and(|b| {
                    rects.iter().any(|r| {
                        vectorcraft_doc::artboard_holds(*r, Point::new(b.x0, b.y0)) && vectorcraft_doc::artboard_holds(*r, Point::new(b.x1, b.y1))
                    })
                }),
                "outside" => !rects.iter().any(|r| on_artboard(n, &symbols, *r)),
                _ => rects.iter().any(|r| on_artboard(n, &symbols, *r)),
            }
        })
        .collect();
    s.select(|_, sel| sel.set(ids))?;
    Ok(json!({ "count": s.doc()?.selection.objects.len() }))
}

/// The link statuses `p` asks for (`status`: one, or a list of them), each once.
fn link_statuses(p: &Value, cmd: &str) -> Result<Vec<&'static str>> {
    let given: Vec<&Value> = match p.get("status") {
        None | Some(Value::Null) => return Err(bad(cmd, "missing `status`: linked, embedded, missing or modified")),
        Some(Value::Array(v)) => v.iter().collect(),
        Some(v) => vec![v],
    };
    let mut out = vec![];
    for v in given {
        let s = v.as_str().ok_or_else(|| bad(cmd, "`status` must be linked, embedded, missing or modified, or a list of them"))?;
        let known =
            LINK_STATUSES.iter().find(|k| **k == s).ok_or_else(|| bad(cmd, format!("status `{s}`: linked, embedded, missing or modified")))?;
        if !out.contains(known) {
            out.push(*known);
        }
    }
    if out.is_empty() {
        return Err(bad(cmd, "choose at least one status"));
    }
    Ok(out)
}

/// The link status of every image object and placed document in the layers of `st`, as
/// `links.list` reports it (`ok` named `linked`), in stacking order (bottom first). Each file is
/// looked at once.
pub(crate) fn link_status_of_objects(st: &DocState) -> Vec<(NodeId, &'static str)> {
    let linked = statuses(st);
    let mut out = vec![];
    st.doc.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_) | NodeKind::PlacedDocument(_)) {
            let status = match linked.get(&n.id).map(|(s, ..)| *s) {
                Some(Status::Ok) => "linked",
                Some(Status::Modified) => "modified",
                Some(Status::Missing) => "missing",
                None => "embedded",
            };
            out.push((n.id, status));
        }
    });
    out
}

/// Why object `id` of `st` can't be selected now ([`is_selectable`]): it is outside the isolated
/// group or layer, on a template layer, hidden (or inside something hidden), or locked (or inside
/// something locked, or on a locked artboard); `None` when it can be. `locks` is the document's
/// [`vectorcraft_doc::Document::locked_artboards`].
fn skip_reason(st: &DocState, locks: &LockedArtboards, id: NodeId) -> Option<&'static str> {
    let d = &st.doc;
    if is_selectable(d, st.isolation, locks, id) {
        return None;
    }
    let ancestry = d.ancestry(id).unwrap_or_default();
    // Outside the isolated container, or the isolated container itself (its art is what's taken).
    if let Some(c) = st.isolation.and_then(|i| d.node(i))
        && ancestry.iter().position(|i| *i == c.id).is_none_or(|at| at + 1 == ancestry.len() && c.is_container())
    {
        return Some("isolation");
    }
    let held: Vec<&Node> = ancestry.iter().filter_map(|i| d.node(*i)).collect();
    Some(if held.iter().any(|n| n.is_template()) {
        "template"
    } else if held.iter().any(|n| !n.visible) {
        "hidden"
    } else {
        // A locked object, group or layer, or the locked artboard that holds it.
        "locked"
    })
}

/// `addon.select.byLinkStatus`: select the images and placed documents whose link has one of the
/// statuses asked for (among `ids` when given), replacing the selection or adding to it, and list
/// those left out with the reason ([`skip_reason`]).
fn by_link_status(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.select.byLinkStatus";
    let wanted = link_statuses(p, C)?;
    let add = switch_or(p, "add", false, C)?;
    let zoom = switch_or(p, "zoom", false, C)?;
    let only: Option<BTreeSet<NodeId>> = match p.get("ids") {
        None | Some(Value::Null) => None,
        Some(_) => Some(checked_ids_param(s, p, "ids", C)?.into_iter().collect()),
    };
    let st = s.doc()?;
    let locks = st.doc.locked_artboards();
    let (mut picked, mut skipped) = (vec![], vec![]);
    for (id, status) in link_status_of_objects(st) {
        if !wanted.contains(&status) || only.as_ref().is_some_and(|o| !o.contains(&id)) {
            continue;
        }
        match skip_reason(st, &locks, id) {
            None => picked.push(id),
            Some(reason) => skipped.push(json!({ "id": id.0, "reason": reason })),
        }
    }
    s.select(|_, sel| {
        if add {
            sel.add_all(picked.iter().copied());
        } else {
            sel.set(picked.iter().copied());
        }
    })?;
    let mut out = json!({ "count": picked.len(), "selected": picked.iter().map(|id| id.0).collect::<Vec<_>>(), "skipped": skipped });
    if zoom {
        out["zoom"] = json!(true);
    }
    Ok(out)
}

/// The anchor points of `path` that `refs` names, leaving out references to points it does not have.
fn on_path(path: &PathData, refs: &BTreeSet<AnchorRef>) -> BTreeSet<AnchorRef> {
    refs.iter().copied().filter(|&(si, ai)| path.subpaths.get(si).is_some_and(|sp| ai < sp.anchors.len())).collect()
}

/// The points at the ends of the segments `segments` of `path`.
fn segment_ends(path: &PathData, segments: &BTreeSet<AnchorRef>) -> BTreeSet<AnchorRef> {
    let mut ends = BTreeSet::new();
    for &(si, seg) in segments {
        if let Some(sp) = path.subpaths.get(si) {
            ends.extend([(si, seg), (si, (seg + 1) % sp.anchors.len().max(1))]);
        }
    }
    ends
}

/// Visits paths with anchors inside `n` in depth-first order until `visit` returns true.
/// Skips hidden and locked branches, a Shaper Group's original shapes, and locked guide paths.
fn any_path_inside(n: &Node, guides_locked: bool, visit: &mut impl FnMut(&Node) -> bool) -> bool {
    let originals = usize::from(n.extras().shaper.is_some());
    n.children().into_iter().flatten().skip(originals).filter(|c| c.visible && !c.locked).any(|c| match &c.kind {
        NodeKind::Path { path, guide, .. } => !(*guide && guides_locked) && path.anchors().next().is_some() && visit(c),
        NodeKind::Group { .. } | NodeKind::Compound { .. } => any_path_inside(c, guides_locked, visit),
        _ => false,
    })
}

/// Selected nodes whose ancestry is visible and unlocked, in selection order.
fn editable_point_selection(st: &DocState) -> impl Iterator<Item = &Node> {
    st.selection.objects.iter().filter_map(|&id| {
        let node = st.doc.node(id)?;
        let ancestors = st.doc.ancestry(id)?;
        ancestors.iter().all(|&id| st.doc.node(id).is_some_and(|n| n.visible && !n.locked)).then_some(node)
    })
}

/// Whether Edit Points Only has a path with anchors to act on in the selection.
pub fn selection_has_edit_points_target(s: &Session) -> bool {
    s.active().is_some_and(|st| {
        editable_point_selection(st).any(|n| match &n.kind {
            NodeKind::Path { path, .. } => path.anchors().next().is_some(),
            NodeKind::Group { .. } | NodeKind::Compound { .. } => any_path_inside(n, s.menu.guides_locked, &mut |_| true),
            _ => false,
        })
    })
}

/// `addon.select.editPointsOnly`: narrow the selection to the anchor points selected in it.
fn edit_points_only(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.select.editPointsOnly";
    let keep_ends = match p.get("segmentEnds") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| bad(C, "`segmentEnds` must be true or false"))?,
    };
    let guides_locked = s.menu.guides_locked;
    let st = s.doc()?;
    let sel = &st.selection;
    if sel.objects.is_empty() {
        return Err(bad(C, "select anchor points or segments first"));
    }
    // Each path once, in selection order, with its points kept: `None` for all of them.
    let mut seen = HashSet::new();
    let explicit: HashSet<NodeId> = sel.objects.iter().copied().filter(|id| sel.anchors.contains_key(id)).collect();
    let mut kept: Vec<(NodeId, usize, Option<BTreeSet<AnchorRef>>)> = vec![];
    for n in editable_point_selection(st) {
        let id = n.id;
        match &n.kind {
            NodeKind::Path { path, .. } => {
                let Some(refs) = sel.anchors.get(&id) else {
                    let count = path.anchors().count();
                    if count > 0 && seen.insert(id) {
                        kept.push((id, count, None));
                    }
                    continue;
                };
                let mut picked = on_path(path, refs);
                if let Some(segments) = sel.segments.get(&id)
                    && !keep_ends
                {
                    let ends = segment_ends(path, segments);
                    picked.retain(|r| !ends.contains(r));
                }
                if !picked.is_empty() && seen.insert(id) {
                    kept.push((id, picked.len(), Some(picked)));
                }
            }
            NodeKind::Group { .. } | NodeKind::Compound { .. } => {
                any_path_inside(n, guides_locked, &mut |c| {
                    if !explicit.contains(&c.id) && seen.insert(c.id) {
                        kept.push((c.id, c.path_data().map_or(0, |path| path.anchors().count()), None));
                    }
                    false
                });
            }
            _ => {}
        }
    }
    let points: usize = kept.iter().map(|(_, n, _)| n).sum();
    let objects: Vec<NodeId> = kept.iter().map(|(id, ..)| *id).collect();
    let anchors: BTreeMap<NodeId, BTreeSet<AnchorRef>> = kept.into_iter().filter_map(|(id, _, set)| Some((id, set?))).collect();
    if objects.is_empty() {
        return Err(bad(C, "no anchor points are selected"));
    }
    // A targeted layer or group that is not one of the paths would still take the next change.
    let targets_other = sel.target.is_some_and(|target| !objects.contains(&target));
    let changed = objects != sel.objects || anchors != sel.anchors || !sel.segments.is_empty() || !sel.guides.is_empty() || targets_other;
    let count = objects.len();
    if changed {
        s.select(|_, sel| {
            let (key, key_anchor) = (sel.key.filter(|k| objects.contains(k)), sel.key_anchor);
            sel.set(objects);
            sel.anchors = anchors;
            sel.key = key;
            sel.key_anchor = key_anchor;
        })?;
    }
    Ok(json!({ "changed": changed, "count": count, "points": points }))
}
