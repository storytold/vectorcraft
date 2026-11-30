//! Artwork Cleanup's Release All Containers (`addon.cleanup.releaseAll`): every group, clipping
//! mask and compound path in the selection, the objects named or the whole document, taken apart
//! at every level of nesting as one undo step, so that only the objects they held are left.

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use vectorcraft_doc::{Document, LiveShape, Node, NodeId, NodeKind};
use vectorcraft_geom::PathData;
use vectorcraft_tools::builder::is_live_paint;

use super::checks::{MAX_OBJECTS, Scope};
use super::{named, retain_targets, scope_of};
use crate::cmd::{CommandSpec, bad, checked_ids_or_selection, cmd, has_doc, switch_or};
use crate::{EngineError, Result, Session};

/// The command.
const COMMAND: &str = "addon.cleanup.releaseAll";

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "addon.cleanup.releaseAll",
        "Release All Containers…",
        ["Object", "Plug-ins", "Artwork Cleanup"],
        None,
        "{scope?: \"selection\"|\"document\" (default: the selection, or the document while nothing is selected), ids?: [id…] (the objects, groups and layers to release in, instead of `scope`), groups?: bool (true: groups are ungrouped), clipGroups?: bool (true: clipping groups are ungrouped and layers stop clipping, their clipping paths kept as plain paths), compoundPaths?: bool (true: compound paths, and paths of several subpaths, become one path per subpath); at least one of the three} take apart every container of the kinds asked for, at every level of nesting, as one undo step when one goes; layers stay; each object keeps the opacity of the groups and compound paths it was in, and a compound path's paths take its paint; objects with an opacity mask, compound shapes, Live Paint groups, graphs, dimensions, flares, Objects on Path, generated art, Shaper Groups, Image Trace objects, paths with Live Corners, blends, envelopes and other live objects stay whole, and the clipping path of a clipping group or layer that stays is left as it is, also when it is selected or named itself; from the selection or the document, locked and hidden objects, and objects on a locked artboard, stay whole; named by `ids`, locked and hidden ones are taken apart too (their objects become locked or hidden as they were), but not those on a locked artboard; the selection keeps what it held, each object taken apart replaced by what it left, locked and hidden objects left out → {scope (\"selection\", \"document\" or \"ids\"), ids (the objects selected), groups, clipGroups, compoundPaths (how many of each were released)}",
        has_doc,
        release_all
    )]
}

/// The kinds of container a request takes apart.
#[derive(Clone, Copy)]
struct Kinds {
    groups: bool,
    clips: bool,
    compounds: bool,
}

impl Kinds {
    /// Whether a group is taken apart: a clipping group (`clip`) with `clips`, another with `groups`.
    fn takes_group(self, clip: bool) -> bool {
        if clip { self.clips } else { self.groups }
    }
}

/// One run over the objects: what it takes apart and what it found.
struct Release<'a> {
    kinds: Kinds,
    /// Locked and hidden objects are taken apart too.
    named: bool,
    /// The containers on a locked artboard, which stay whole.
    held: &'a HashSet<NodeId>,
    /// Groups, clipping groups and layers, and compound paths released.
    counts: [usize; 3],
    /// Objects made from the containers taken apart.
    made: usize,
    /// Each container taken apart and the objects left in its place.
    left: HashMap<NodeId, Vec<NodeId>>,
}

/// Whether `n` stays whole whatever is asked: a live object kept as a group or compound path
/// (a compound shape, Live Paint group, graph, dimension, flare, Objects on Path, generated art,
/// Shaper Group, Image Trace object, a clipping path's painted pieces), a path with Live Corners,
/// whose parts would lose their editable corners, or one with an opacity mask, whose contents
/// would lose what it does to them.
fn live(n: &Node) -> bool {
    let x = n.extras();
    matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Path { .. }))
        || x.mask.is_some()
        || x.shaper.is_some()
        || x.trace.is_some()
        || x.graph.is_some()
        || x.dimension.is_some()
        || x.flare.is_some()
        || x.objects_on_path.is_some()
        || x.generated.is_some()
        || x.live_paint_gaps.is_some()
        || x.clip_pieces
        || n.is_compound_shape()
        || is_live_paint(n)
}

/// The containers under `roots` that a run could take apart, into `out`.
fn candidates(n: &Node, out: &mut Vec<NodeId>) {
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
            if !n.is_layer() {
                out.push(n.id);
            }
            children.iter().for_each(|c| candidates(c, out));
        }
        NodeKind::Path { path, .. } if path.subpaths.len() > 1 => out.push(n.id),
        _ => {}
    }
}

impl Release<'_> {
    fn total(&self) -> usize {
        self.counts.iter().sum()
    }

    /// Whether `n` is left as it is: locked or hidden (unless named), on a locked artboard, or live.
    fn keeps(&self, n: &Node) -> bool {
        (!self.named && (n.locked || !n.visible)) || self.held.contains(&n.id) || live(n)
    }

    /// `n` with the containers in it released, into `out`; `member` counts what a container left.
    fn node(&mut self, d: &mut Document, n: Node, member: bool, out: &mut Vec<Node>) -> Result<()> {
        if self.keeps(&n) {
            if member {
                self.made(1)?;
            }
            out.push(n);
            return Ok(());
        }
        match &n.kind {
            NodeKind::Group { clip, .. } if self.kinds.takes_group(*clip) => {
                let clip = *clip;
                self.counts[usize::from(clip)] += 1;
                self.take_apart(d, n, clip, false, out)
            }
            NodeKind::Compound { .. } if self.kinds.compounds => {
                self.counts[2] += 1;
                self.take_apart(d, n, false, true, out)
            }
            NodeKind::Path { path, clipping: false, guide: false, .. } if self.kinds.compounds && path.subpaths.len() > 1 => {
                self.counts[2] += 1;
                self.split(d, n, out)
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => self.keep(d, n, member, out),
            _ => {
                if member {
                    self.made(1)?;
                }
                out.push(n);
                Ok(())
            }
        }
    }

    /// Group or compound path `n` replaced by its members, released in turn. Members take on the
    /// container's opacity, are hidden when it was hidden and locked when it was locked; a
    /// compound path's take its paint; a clipping group's clipping path becomes a plain path.
    fn take_apart(&mut self, d: &mut Document, n: Node, clip: bool, compound: bool, out: &mut Vec<Node>) -> Result<()> {
        let Some(children) = n.children() else { return Ok(()) };
        let mut parts = vec![];
        for (k, c) in children.iter().enumerate() {
            let mut c = (**c).clone();
            if clip
                && k == 0
                && let NodeKind::Path { clipping, .. } = &mut c.kind
            {
                *clipping = false;
            }
            if compound {
                c.appearance = n.appearance.clone();
                if n.extras().pixel_aligned {
                    c.extras_mut().pixel_aligned = true;
                }
            }
            c.opacity *= n.opacity;
            c.visible &= n.visible;
            c.locked |= n.locked;
            self.node(d, c, true, &mut parts)?;
        }
        self.left.insert(n.id, parts.iter().map(|p| p.id).collect());
        out.extend(parts);
        Ok(())
    }

    /// Path `n` of several subpaths as one path per subpath with its paint, in the same stacking
    /// order; the first keeps its id.
    fn split(&mut self, d: &mut Document, n: Node, out: &mut Vec<Node>) -> Result<()> {
        let Some(path) = n.path_data() else { return Ok(()) };
        if self.made.saturating_add(path.subpaths.len()) > MAX_OBJECTS {
            return Err(EngineError::Other("Release All Containers: too many objects to release at once".into()));
        }
        let mut template = n.clone();
        if let NodeKind::Path { path, live, .. } = &mut template.kind {
            (*path, *live) = (PathData::single(Default::default()), None);
        }
        let mut parts = Vec::with_capacity(path.subpaths.len());
        for (k, sp) in path.subpaths.iter().enumerate() {
            let mut c = if k == 0 { template.clone() } else { d.reid(&template) };
            if let NodeKind::Path { path, live, .. } = &mut c.kind {
                (*path, *live) = (PathData::single(sp.clone()), None);
            }
            parts.push(c);
        }
        self.made(parts.len())?;
        self.left.insert(n.id, parts.iter().map(|p| p.id).collect());
        out.extend(parts);
        Ok(())
    }

    /// Group or layer `n` kept, with the containers in it released. A layer stops clipping when
    /// clipping groups are released; the clipping path of a group or layer that still clips is
    /// left as it is. Unchanged, `n` itself goes to `out`.
    fn keep(&mut self, d: &mut Document, mut n: Node, member: bool, out: &mut Vec<Node>) -> Result<()> {
        if member {
            self.made(1)?;
        }
        let before = self.total();
        let mut clips = n.clips();
        if clips && n.is_layer() && self.kinds.clips {
            self.counts[1] += 1;
            n.set_clips(false);
            clips = false;
            if let Some(first) = n.children_mut().and_then(|c| c.first_mut())
                && let NodeKind::Path { clipping, .. } = &mut std::sync::Arc::make_mut(first).kind
            {
                *clipping = false;
            }
        }
        let Some(children) = n.children().cloned() else {
            out.push(n);
            return Ok(());
        };
        let mut kept = Vec::with_capacity(children.len());
        for (k, c) in children.into_iter().enumerate() {
            if clips && k == 0 {
                if member {
                    self.made(1)?;
                }
                kept.push((*c).clone());
            } else {
                self.node(d, (*c).clone(), member, &mut kept)?;
            }
        }
        if self.total() != before
            && let Some(ch) = n.children_mut()
        {
            *ch = kept.into_iter().map(std::sync::Arc::new).collect();
        }
        out.push(n);
        Ok(())
    }

    /// Counts the objects made, refusing a run that makes too many.
    fn made(&mut self, count: usize) -> Result<()> {
        self.made += count;
        if self.made > MAX_OBJECTS {
            return Err(EngineError::Other("Release All Containers: too many objects to release at once".into()));
        }
        Ok(())
    }

    /// `id`, or the objects left in its place when it was taken apart.
    fn replaced(&self, id: NodeId, into: &mut Vec<NodeId>) {
        match self.left.get(&id) {
            Some(ids) => into.extend(ids),
            None => into.push(id),
        }
    }
}

/// Whether `id` is the clipping path of the clipping group or layer it is in.
fn clips_its_parent(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|p| d.node(p)).is_some_and(|p| p.clips() && p.children().and_then(|c| c.first()).is_some_and(|c| c.id == id))
}

fn release_all(s: &mut Session, p: &Value) -> Result<Value> {
    let kinds = Kinds {
        groups: switch_or(p, "groups", true, COMMAND)?,
        clips: switch_or(p, "clipGroups", true, COMMAND)?,
        compounds: switch_or(p, "compoundPaths", true, COMMAND)?,
    };
    if !(kinds.groups || kinds.clips || kinds.compounds) {
        return Err(bad(COMMAND, "`groups`, `clipGroups` and `compoundPaths` are all false: there is nothing to release"));
    }
    let named = named(p);
    if named && p.get("scope").is_some_and(|v| !v.is_null()) {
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
    // The containers on a locked artboard, found while nothing is changed yet.
    let held: HashSet<NodeId> = if d.artboards.iter().any(|a| a.locked) {
        let mut found = vec![];
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            candidates(n, &mut found);
        }
        let locks = d.locked_artboards();
        found.into_iter().filter(|id| locks.holds_id(*id)).collect()
    } else {
        HashSet::new()
    };
    let mut run = Release { kinds, named, held: &held, counts: [0; 3], made: 0, left: HashMap::new() };
    let mut items = vec![];
    for id in roots {
        // A clipping path picked inside the clipping group or layer it clips stays as it is, as it
        // does when that group or layer is released in.
        if clips_its_parent(&d, id) {
            continue;
        }
        let Some(n) = d.node(id).cloned() else { continue };
        let before = run.total();
        let mut out = vec![];
        run.node(&mut d, n, false, &mut out)?;
        if run.total() != before {
            items.push((id, out));
        }
    }
    let [groups, clips, compounds] = run.counts;
    // With nothing to release, the document, the selection and the undo history stay as they are.
    if run.total() == 0 {
        let ids: Vec<u64> = sel.objects.iter().map(|i| i.0).collect();
        return Ok(json!({ "scope": name, "ids": ids, "groups": 0, "clipGroups": 0, "compoundPaths": 0 }));
    }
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
    sel.set(ids.iter().copied());
    sel.prune(&d);
    let ids: Vec<u64> = sel.objects.iter().map(|i| i.0).collect();
    s.edit("Release All Containers", |doc, selection| {
        *doc = d;
        *selection = sel;
        Ok(())
    })?;
    Ok(json!({ "scope": name, "ids": ids, "groups": groups, "clipGroups": clips, "compoundPaths": compounds }))
}
