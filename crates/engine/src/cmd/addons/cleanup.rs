//! Artwork Cleanup (`addon.cleanup.*`), a built-in add-on: Simplify Anchors (Keep Shape), the
//! Document Health Check (check, show and fix the issues it finds), Deep Ungroup, Release All
//! Containers ([`release`]) and Rejoin Path Pieces, and its text tools ([`text`]). Its panel and
//! its submenu, Object › Plug-ins › Artwork Cleanup, are the UI's.

mod checks;
mod release;
#[cfg(test)]
mod tests;
mod text;

pub use release::selection_has_releasable_container;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{PathData, SubPath};
use craft_pathops::addons as po;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{AnchorRef, Document, LockedArtboards, Node, NodeId, NodeKind};
use vectorcraft_render::effects::stroke::trims_inner_lobes;

use self::checks::{Kind, MAX_OBJECTS, Outcome, Scope, set_path};
use super::super::edit::selected_roots;
use super::super::pathops::{with_trim_param, with_trim_warning};
use super::super::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, has_selection, number_or, switch_or, text_param};
use crate::{EngineError, Result, Session};

/// Simplify Anchors' tolerance by default.
const TOLERANCE: f64 = 20.0;
/// Rejoin Path Pieces' gap by default, and the widest (pt).
const GAP: f64 = 0.1;
const MAX_GAP: f64 = 6.0;
/// Most anchors Simplify Anchors takes at once.
const MAX_ANCHORS: usize = 2_000_000;
/// Most rounds of fixes `addon.cleanup.fix` runs.
const FIX_ROUNDS: usize = 3;
/// Most ids a finding lists (its count counts them all).
const MAX_LISTED: usize = 1000;

pub fn specs() -> Vec<CommandSpec> {
    let mut v = vec![
        cmd!(
            "addon.cleanup.simplify",
            "Simplify Anchors (Keep Shape)…",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{tolerance?: 1..100 (20; higher removes more anchors and lets the outline move further from where it was, up to tolerance × 0.02 pt), protectCorners?: bool (false; anchors where the path turns by more than 30° stay), ids?: [id…] (default: the selection)} remove the anchors each path under the objects can do without, refitting the handles beside each so the outline keeps its shape, as one undo step when a path changes; open ends stay; from the selection, locked and hidden paths are left out, and named by `ids`, the paths of the objects, groups and layers it names are taken even when locked or hidden, but not those on a locked artboard; a changed path loses its selected anchors and segments → {ids, before, after} anchor counts",
            has_selection,
            simplify
        ),
        cmd!(
            query "addon.cleanup.check",
            "Health Check",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{scope?: \"selection\"|\"document\" (default: the selection, or the document while nothing is selected), kinds?: [kind…] (default: all: emptyText, strayPoints (paths of one anchor), unpainted, zeroOpacity, duplicateObjects (a path stacked on an identical one, or type on the same type within 1 pt), offArtboard, duplicateAnchors (neighbours within 0.01 pt), tinyHandles (under 0.01 pt), collinearAnchors (corners on a straight run, turning less than sine 0.005), nearPoints (anchors within 0.01 pt of other paths' anchors), nearlyClosed (ends within 0.01 pt), filledOpenPaths (filled, unstroked open paths; not those whose fills Don't Fill Open Paths hides, which leaves the members of a compound shape or of a group or layer with a Pathfinder effect, and a clipping path with a closed subpath), needlessClipGroups (an unpainted clip that clips nothing, hides everything, or is a rectangle round all its art, which keeps the group while a Template Repeater around it places it by name), needlessCompounds (one path or none), needlessGroups (one member or none, nothing of their own), emptyArtboards (the document only)), trimInnerStrokeLobes?: bool (default: the General preference)} find issues without changing anything; locked and hidden objects are left out, and a Repeater's boundary is not counted as an object to remove or unwrap → {scope, total, findings: [{kind, label, count, ids (the objects, at most 1000), artboards (indexes)}], warning?: a stroke outline was too complex to trim}",
            has_doc,
            check
        ),
        cmd!(
            query "addon.cleanup.show",
            "Show Issue",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{kind: kind (see addon.cleanup.check), scope?: \"selection\"|\"document\", trimInnerStrokeLobes?: bool (default: the General preference)} select the objects with that issue → {kind, count, ids, artboards, warning?: a stroke outline was too complex to trim}",
            has_doc,
            show
        ),
        cmd!(
            "addon.cleanup.fix",
            "Fix All Issues",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{scope?: \"selection\"|\"document\", kinds?: [kind…] (default: all; see addon.cleanup.check), trimInnerStrokeLobes?: bool (default: the General preference; the value used joins the journal entry)} fix the issues addon.cleanup.check finds, in up to three rounds while a round still finds some (a fix can leave issues for another kind), as one undo step: what is empty, unpainted, invisible, duplicated or off the artboards goes, anchors merge, snap or go, tiny handles retract, paths close and needless groups, compound paths and clipping groups give way to their contents. A Repeater's boundary is not removed or unwrapped. An error, with nothing fixed, when the fixes would delete the artboard an open Create Font Sheet dialog uses → {scope, total, fixed: {kind: count}, warning?: a stroke outline was too complex to trim}",
            has_doc,
            fix
        ),
        cmd!(
            "addon.cleanup.deepUngroup",
            "Deep Ungroup…",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{includeClipGroups?: bool (false: clipping groups, and the art inside them, stay as they are; true: they are ungrouped too and their clipping paths become plain paths), ids?: [id…] (default: the selection)} ungroup every level of the groups among the objects, as one undo step when a group goes; each object keeps the opacity of the groups it was in, and a shown one takes the text wrap options of the outermost group that has some (in a clipping group, the clipping path does and the art it clipped has none); a group that is the clipping path of a clipping group or layer that stays, or is inside that path, stays whole; from the selection, locked and hidden groups stay whole; named by `ids`, the groups it names and the groups in the groups and layers it names are ungrouped even when locked or hidden (a named layer stays), but not those on a locked artboard, and their objects become hidden or locked when a group was; locked and hidden objects stay locked or hidden and are not selected → {ids (the objects selected: those left, or with no group to take apart the selection as it was), ungrouped (groups)}",
            has_selection,
            deep_ungroup
        ),
        cmd!(
            "addon.cleanup.rejoin",
            "Rejoin Path Pieces…",
            ["Object", "Plug-ins", "Artwork Cleanup"],
            None,
            "{gap?: pt 0..6 (0.1), ids?: [id…] (default: the selection)} weld the open paths under the objects whose ends lie within the gap of each other back into paths: an end joins one other end, the one the path turns least to go on into, pieces may run either way, and a chain whose ends meet closes; each path takes the place and paint of its topmost piece, as one undo step when a path is made; from the selection, locked and hidden paths are left out, and named by `ids`, they are taken, but not those on a locked artboard; only pieces alike in being hidden (by themselves or a group or layer above them) and in being locked join; locked and hidden paths made are not selected → {ids, joined (paths made), removed (pieces merged into them)}",
            has_selection,
            rejoin
        ),
    ];
    v.extend(release::specs());
    v.extend(text::specs());
    v
}

/// Whether a request names its objects with `ids` (present and not null) rather than taking the
/// selection.
fn named(p: &Value) -> bool {
    p.get("ids").is_some_and(|v| !v.is_null())
}

/// Keep the items of `items` whose object (`id`) a command acts on: when `named`, every one not on
/// a locked artboard, locked and hidden ones (and ones in a locked or hidden group or layer)
/// included; else only those that can be edited.
fn retain_targets<T>(d: &Document, items: &mut Vec<T>, named: bool, id: impl Fn(&T) -> NodeId) {
    if named {
        let locks = d.locked_artboards();
        items.retain(|t| !locks.holds_id(id(t)));
    } else {
        let editable = d.editable();
        items.retain(|t| editable(id(t)));
    }
}

/// The paths (not guides) under `roots`, compound path members included, that a command acts on
/// ([`retain_targets`]).
fn paths_under(d: &Document, roots: &[NodeId], named: bool) -> Vec<NodeId> {
    let mut out = vec![];
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { guide: false, .. }) {
                out.push(c.id);
            }
        });
    }
    retain_targets(d, &mut out, named, |id| *id);
    out
}

fn simplify(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.simplify";
    let tolerance = number_or(p, "tolerance", TOLERANCE, C)?;
    if !(1.0..=100.0).contains(&tolerance) {
        return Err(bad(C, "`tolerance` must be from 1 to 100"));
    }
    let protect = switch_or(p, "protectCorners", false, C)?;
    let roots = checked_ids_or_selection(s, p, C)?;
    let st = s.doc()?;
    let d = &st.doc;
    let ids = paths_under(d, &roots, named(p));
    let paths: Vec<(NodeId, &PathData)> = ids.iter().filter_map(|id| Some((*id, d.node(*id)?.path_data()?))).collect();
    let before: usize = paths.iter().map(|(_, p)| p.anchor_count()).sum();
    if before > MAX_ANCHORS {
        return Err(EngineError::Other("Simplify Anchors: the paths have too many anchors to simplify at once".into()));
    }
    let changed: Vec<(NodeId, PathData, Option<AnchorRef>)> = paths
        .iter()
        .filter_map(|(id, path)| {
            let mut key = st.selection.key_anchor.filter(|(k, _)| k == id).map(|(_, r)| r);
            let subs = path
                .subpaths
                .iter()
                .enumerate()
                .map(|(si, sp)| {
                    let (out, origin) = po::keep_shape::simplify_keep_shape_with_origin(sp, tolerance * po::PT_PER_TOLERANCE, protect);
                    if let Some((sub, ai)) = key
                        && sub == si
                    {
                        key = origin.iter().position(|&old| old == ai).map(|i| (si, i));
                    }
                    out
                })
                .collect();
            let np = PathData::new(subs);
            (np != **path).then_some((*id, np, key))
        })
        .collect();
    let removed: usize =
        changed.iter().filter_map(|(id, np, _)| Some(d.node(*id)?.path_data()?.anchor_count().saturating_sub(np.anchor_count()))).sum();
    let after = before.saturating_sub(removed);
    // When no anchor can go, the document and its undo history stay as they are.
    if !changed.is_empty() {
        s.edit("Simplify Anchors (Keep Shape)", |d, sel| {
            for (id, np, key) in changed {
                sel.anchors.remove(&id);
                sel.segments.remove(&id);
                sel.renumber_key_anchor(id, |_| key);
                set_path(d, id, np);
            }
            Ok(())
        })?;
    }
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "before": before, "after": after }))
}

/// The scope a check, show or fix request names (by default the selection, or the document while
/// nothing is selected) and its name.
fn scope_of(s: &Session, p: &Value, cmd: &str) -> Result<(Scope, &'static str)> {
    let roots = selected_roots(s)?;
    match text_param(p, "scope", cmd)? {
        Some("document") => Ok((Scope::Document, "document")),
        None if roots.is_empty() => Ok((Scope::Document, "document")),
        Some("selection") if roots.is_empty() => Err(bad(cmd, "nothing selected")),
        Some("selection") | None => Ok((Scope::Objects(roots), "selection")),
        Some(other) => Err(bad(cmd, format!("`scope` must be \"selection\" or \"document\", not {other:?}"))),
    }
}

/// The kinds a request names (all by default), in the order Fix runs them.
fn kinds_of(p: &Value, cmd: &str) -> Result<Vec<Kind>> {
    let given: Vec<Kind> = match p.get("kinds") {
        None | Some(Value::Null) => return Ok(Kind::ALL.to_vec()),
        Some(Value::Array(a)) => {
            a.iter().map(|v| v.as_str().and_then(Kind::parse).ok_or_else(|| bad(cmd, format!("unknown issue kind {v}")))).collect::<Result<_>>()?
        }
        Some(_) => return Err(bad(cmd, "`kinds` must be a list of issue kinds")),
    };
    Ok(Kind::ALL.into_iter().filter(|k| given.contains(k)).collect())
}

/// Kind `kind`'s fix run on a copy of the active document: what Fix would change.
fn dry_run(s: &Session, kind: Kind, scope: &Scope) -> Result<Outcome> {
    let st = s.doc()?;
    let (mut d, mut sel, mut scope) = ((*st.doc).clone(), st.selection.clone(), scope.clone());
    kind.fix(&mut d, &mut sel, &mut scope)
}

fn finding(kind: Kind, o: &Outcome) -> Value {
    let ids: Vec<u64> = o.ids.iter().take(MAX_LISTED).map(|i| i.0).collect();
    json!({ "kind": kind.id(), "label": kind.label(), "count": o.count, "ids": ids, "artboards": o.artboards })
}

fn check(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.check";
    let trim = switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), C)?;
    let (scope, name) = scope_of(s, p, C)?;
    with_trim_warning(trim, || {
        let mut findings = vec![];
        let mut total = 0;
        for kind in kinds_of(p, C)? {
            let o = dry_run(s, kind, &scope)?;
            if o.count > 0 {
                total += o.count;
                findings.push(finding(kind, &o));
            }
        }
        Ok(json!({ "scope": name, "total": total, "findings": findings }))
    })
}

fn show(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.show";
    let trim = switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), C)?;
    let id = text_param(p, "kind", C)?.ok_or_else(|| bad(C, "missing `kind`"))?;
    let kind = Kind::parse(id).ok_or_else(|| bad(C, format!("unknown issue kind {id:?}")))?;
    let (scope, _) = scope_of(s, p, C)?;
    with_trim_warning(trim, || {
        let o = dry_run(s, kind, &scope)?;
        if o.count == 0 {
            return Err(EngineError::Other("None of these issues are left: check again".into()));
        }
        // Artboards are no objects to select: the selection stays as it is for them.
        let ids = o.ids.clone();
        if !ids.is_empty() {
            s.select(|_, sel| sel.set(ids))?;
        }
        Ok(finding(kind, &o))
    })
}

fn fix(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.fix";
    with_trim_param(s, p, C, |s| fix_with_trim(s, p, C))
}

/// Fix issues using the current trimming setting when evaluating clipping paths.
fn fix_with_trim(s: &mut Session, p: &Value, c: &str) -> Result<Value> {
    let (mut scope, name) = scope_of(s, p, c)?;
    let kinds = kinds_of(p, c)?;
    // Fixed on a copy, kind after kind (what one leaves, the next cleans up), then kept as one step.
    let st = s.doc()?;
    let (mut d, mut sel) = ((*st.doc).clone(), st.selection.clone());
    let mut fixed = Map::new();
    let mut total = 0;
    // A fix can leave issues for a kind that ran before it (groups unwrapped side by side may hold
    // duplicates): the kinds run again, a few rounds at most, until a round finds nothing.
    for _ in 0..FIX_ROUNDS {
        let before = total;
        for &kind in &kinds {
            let o = kind.fix(&mut d, &mut sel, &mut scope)?;
            if o.count > 0 {
                total += o.count;
                let n = fixed.get(kind.id()).and_then(Value::as_u64).unwrap_or(0);
                fixed.insert(kind.id().into(), json!(n + o.count as u64));
            }
        }
        if total == before {
            break;
        }
    }
    // With nothing to fix, the document and its undo history stay as they are.
    if total > 0 {
        if let Some(guard) = &s.artboard_deletion_guard {
            let st = s.doc()?;
            let protected = |doc: &Document| doc.artboards.iter().any(|a| a.id == guard.artboard);
            if (st.uid, st.reverts) == guard.document && protected(&st.doc) && !protected(&d) {
                return Err(EngineError::Other(guard.message.clone()));
            }
        }
        sel.prune(&d);
        s.edit("Fix Issues", |doc, selection| {
            *doc = d;
            *selection = sel;
            Ok(())
        })?;
    }
    Ok(json!({ "scope": name, "total": total, "fixed": fixed }))
}

/// Is `n` a group Deep Ungroup takes apart (a clipping group only with `clips`)?
fn ungroupable(n: &Node, clips: bool) -> bool {
    matches!(n.kind, NodeKind::Group { clip, .. } if clips || !clip)
}

/// `n` with every level of grouping Deep Ungroup takes apart removed, into `out`; `count` counts
/// the groups. Members take on the opacity of the groups they were in and the text wrap of the
/// outermost one that has some ([`Node::members_with_text_wrap`]), are hidden when one of them was
/// hidden and locked when one of them was locked, and a clipping path becomes a plain path. A locked
/// or hidden group stays whole unless `named`. `left` gets the objects left of each group in
/// `listed` that is taken apart.
fn flatten(
    n: Node,
    clips: bool,
    named: bool,
    out: &mut Vec<Node>,
    count: &mut usize,
    listed: &HashSet<NodeId>,
    left: &mut HashMap<NodeId, Vec<NodeId>>,
) {
    if !ungroupable(&n, clips) || (!named && (n.locked || !n.visible)) {
        out.push(n);
        return;
    }
    let clip = n.clips();
    *count += 1;
    let at = out.len();
    for c in n.members_with_text_wrap() {
        let mut c = Arc::unwrap_or_clone(c);
        if clip {
            c.set_clipping_path(false);
        }
        c.opacity *= n.opacity;
        c.visible &= n.visible;
        c.locked |= n.locked;
        flatten(c, clips, named, out, count, listed, left);
    }
    if listed.contains(&n.id) {
        left.insert(n.id, out.iter().skip(at).map(|c| c.id).collect());
    }
}

/// The outermost groups Deep Ungroup takes apart in layer `n`, its sublayers included, in paint
/// order, leaving out those on a locked artboard and those in a clipping path.
fn groups_in_layer(d: &Document, n: &Node, clips: bool, out: &mut Vec<NodeId>) {
    let locks = d.locked_artboards();
    fn visit(d: &Document, n: &Node, clips: bool, locks: &LockedArtboards, out: &mut Vec<NodeId>) {
        for c in n.children().into_iter().flatten() {
            if c.is_layer() {
                visit(d, c, clips, locks, out);
            } else if ungroupable(c, clips) && !locks.holds_id(c.id) && !release::in_clipping_mask(d, c.id) {
                out.push(c.id);
            }
        }
    }
    visit(d, n, clips, &locks, out);
}

fn deep_ungroup(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.deepUngroup";
    let clips = switch_or(p, "includeClipGroups", false, C)?;
    let named = named(p);
    let mut roots = checked_ids_or_selection(s, p, C)?;
    let d = &s.doc()?.doc;
    // From the selection, locked and hidden objects, and those in locked or hidden groups, stay as
    // they are; named, only those on a locked artboard do.
    retain_targets(d, &mut roots, named, |id| *id);
    // A named layer stays: the groups in it, and in its sublayers, are taken apart.
    let mut groups = vec![];
    for id in roots {
        match d.node(id) {
            Some(n) if named && n.is_layer() => {
                let at = groups.len();
                groups_in_layer(d, n, clips, &mut groups);
                if groups.len() == at {
                    groups.push(id);
                }
            }
            _ => groups.push(id),
        }
    }
    // The separated clipping paint that the groups and layers around these keep out of their effect
    // bounds, and the objects left of each group in it.
    let holders = release::clip_paint_holders(d, groups.iter().copied());
    let listed: HashSet<NodeId> =
        holders.iter().filter_map(|id| d.node(*id)?.clip_paint_bounds()).flat_map(|bounds| bounds.paint.iter().copied()).collect();
    let mut left = HashMap::new();
    let (mut items, mut selected, mut count) = (vec![], vec![], 0);
    for id in &groups {
        // The clipping path of a clipping group or layer that stays keeps its groups: without them,
        // its first object alone would clip.
        match d.node(*id).filter(|n| ungroupable(n, clips) && !release::in_clipping_mask(d, n.id)) {
            Some(n) => {
                let mut out = vec![];
                flatten(n.clone(), clips, named, &mut out, &mut count, &listed, &mut left);
                selected.extend(out.iter().map(|n| n.id));
                items.push((*id, out));
            }
            None => selected.push(*id),
        }
    }
    // With no group to take apart, the document, the selection and the undo history stay as they
    // are, and the reply lists the selection.
    if count == 0 {
        selected = s.doc()?.selection.objects.to_vec();
    } else {
        selected = s.edit_keeping_template_sources("Deep Ungroup", &groups, move |d, sel| {
            d.insert_beside(items, true)?;
            for id in holders {
                if let Some(n) = d.node_mut(id) {
                    release::remap_clip_paint(n, &left);
                }
            }
            // Members that are locked or hidden themselves keep that, and are not selected.
            let editable = d.editable();
            selected.retain(|id| editable(*id));
            sel.set(selected.iter().copied());
            Ok(selected)
        })?;
    }
    Ok(json!({ "ids": selected.iter().map(|i| i.0).collect::<Vec<_>>(), "ungrouped": count }))
}

/// One path Rejoin Path Pieces takes: its id, its subpath, and whether it and every group and layer
/// above it are visible, and whether they are all unlocked.
type Piece = (NodeId, SubPath, (bool, bool));

/// The open single-subpath paths under `roots` that Rejoin Path Pieces takes, in paint order
/// (compound path members, clipping paths and guides stay out; [`retain_targets`]).
fn pieces(d: &Document, roots: &[NodeId], named: bool) -> Vec<Piece> {
    fn visit(n: &Node, above: (bool, bool), out: &mut Vec<Piece>) {
        let state = (above.0 && n.visible, above.1 && !n.locked);
        match &n.kind {
            NodeKind::Path { path, guide: false, clipping: false, .. } => {
                if let [sp] = path.subpaths.as_slice()
                    && !sp.closed
                {
                    out.push((n.id, sp.clone(), state));
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| visit(c, state, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    for (id, n) in roots.iter().filter_map(|id| Some((*id, d.node(*id)?))) {
        // The groups and layers above the root, and their state.
        let above = d.ancestry(id).unwrap_or_default();
        let above = above.split_last().map_or(&[][..], |(_, up)| up);
        if above.last().and_then(|i| d.node(*i)).is_some_and(|parent| matches!(parent.kind, NodeKind::Compound { .. })) {
            continue;
        }
        let state = above.iter().filter_map(|i| d.node(*i)).fold((true, true), |(v, u), a| (v && a.visible, u && !a.locked));
        visit(n, state, &mut out);
    }
    retain_targets(d, &mut out, named, |piece| piece.0);
    out
}

fn rejoin(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "addon.cleanup.rejoin";
    let gap = number_or(p, "gap", GAP, C)?;
    if !(0.0..=MAX_GAP).contains(&gap) {
        return Err(bad(C, "`gap` must be from 0 to 6 pt"));
    }
    let roots = checked_ids_or_selection(s, p, C)?;
    let found = pieces(&s.doc()?.doc, &roots, named(p));
    if found.len() > MAX_OBJECTS {
        return Err(EngineError::Other("Rejoin Path Pieces: too many paths to rejoin at once".into()));
    }
    // Only pieces alike in being shown and in being unlocked join, so that a joined path neither
    // shows hidden art nor hides shown art, nor locks or unlocks a piece.
    let (mut kept, mut gone) = (vec![], vec![]);
    for state in [(true, true), (true, false), (false, true), (false, false)] {
        let part: Vec<&Piece> = found.iter().filter(|f| f.2 == state).collect();
        if part.is_empty() {
            continue;
        }
        let subpaths: Vec<SubPath> = part.iter().map(|f| f.1.clone()).collect();
        // Each chain becomes its topmost piece (the last in paint order); the others go.
        for j in po::rejoin(&subpaths, gap) {
            let ids: Vec<NodeId> = j.members.iter().filter_map(|&m| part.get(m).map(|f| f.0)).collect();
            let Some(top) = j.members.iter().max().and_then(|&m| part.get(m).map(|f| f.0)) else { continue };
            gone.extend(ids.into_iter().filter(|id| *id != top));
            kept.push((top, j.path));
        }
    }
    if !kept.is_empty() {
        let ids: Vec<NodeId> = kept.iter().map(|k| k.0).collect();
        s.edit("Rejoin Path Pieces", |d, sel| {
            for (id, sp) in &kept {
                set_path(d, *id, PathData::single(sp.clone()));
            }
            d.remove_many(&gone)?;
            // Locked and hidden paths, and those in locked or hidden groups, are not selected.
            let editable = d.editable();
            sel.set(ids.into_iter().filter(|id| editable(*id)));
            Ok(())
        })?;
    }
    let ids: Vec<u64> = kept.iter().map(|k| k.0.0).collect();
    Ok(json!({ "ids": ids, "joined": kept.len(), "removed": gone.len() }))
}
