//! Taking art out of its clipping masks, compound paths and groups.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::PathData;
use vectorcraft_doc::{Document, LiveShape, LockedArtboards, Node, NodeId, NodeKind};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_tools::builder::is_live_paint;

use crate::cleanup::checks::MAX_OBJECTS;

/// The kinds of container a request takes apart.
#[derive(Clone, Copy)]
pub struct Kinds {
    pub groups: bool,
    pub clips: bool,
    pub compounds: bool,
}

/// How an object is taken apart.
enum Container {
    /// A group, with whether it clips.
    Group(bool),
    /// A compound path.
    Compound,
    /// A path with several subpaths.
    Path,
}

impl Kinds {
    /// The kinds taken apart when no options are given.
    pub const ALL: Self = Self { groups: true, clips: true, compounds: true };

    /// Whether a group is taken apart: a clipping group (`clip`) with `clips`, another with `groups`.
    fn takes_group(self, clip: bool) -> bool {
        if clip { self.clips } else { self.groups }
    }

    /// The kind of container to take apart at `n`, if enabled.
    fn container(self, n: &Node) -> Option<Container> {
        match &n.kind {
            NodeKind::Group { clip, .. } if self.takes_group(*clip) => Some(Container::Group(*clip)),
            NodeKind::Compound { .. } if self.compounds => Some(Container::Compound),
            NodeKind::Path { path, clipping: false, guide: false, .. } if self.compounds && path.subpaths.len() > 1 => Some(Container::Path),
            _ => None,
        }
    }
}

/// One run over the objects: what it takes apart and what it found.
pub struct Release<'a> {
    kinds: Kinds,
    /// Locked and hidden objects are taken apart too.
    named: bool,
    /// The artwork on a locked artboard, which stays whole.
    held: &'a HashSet<NodeId>,
    /// Groups, clipping groups and layers, and compound paths released.
    pub counts: [usize; 3],
    /// Objects made from the containers taken apart.
    pub(crate) made: usize,
    /// Each container taken apart and the objects left in its place.
    pub left: HashMap<NodeId, Vec<NodeId>>,
}

/// Whether `n` stays whole whatever is asked: a live object kept as a group or compound path
/// (a compound shape, Live Paint group, graph, dimension, flare, Objects on Path, generated art,
/// Shaper Group, Image Trace object, a clipping path's painted pieces), a path with Live Corners,
/// whose parts would lose their editable corners, one with an opacity mask or live effects
/// on its appearance or fill and stroke rows, or a group with fill or stroke rows of its own.
fn live(n: &Node) -> bool {
    let x = n.extras();
    matches!(&n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. })
        || matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Path { .. }))
        || !n.appearance.effects.is_empty()
        || n.appearance.items.iter().any(|item| !item.effects().is_empty())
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
        || (matches!(&n.kind, NodeKind::Group { .. }) && !n.appearance.items.is_empty())
        || n.is_compound_shape()
        || is_live_paint(n)
}

/// The artwork under `n` is added to `out`.
fn candidates(n: &Node, clips: bool, out: &mut Vec<NodeId>) {
    let candidate = match &n.kind {
        NodeKind::Layer { .. } => false,
        NodeKind::Group { .. } | NodeKind::Compound { .. } => true,
        NodeKind::Path { path, .. } => clips || path.subpaths.len() > 1,
        _ => clips,
    };
    if candidate {
        out.push(n.id);
    }
    if let Some(children) = n.children() {
        children.iter().for_each(|c| candidates(c, clips, out));
    }
}

impl<'a> Release<'a> {
    /// Starts a release with the requested kinds and the artwork held by locked artboards.
    pub fn new(kinds: Kinds, named: bool, held: &'a HashSet<NodeId>) -> Self {
        Self { kinds, named, held, counts: [0; 3], made: 0, left: HashMap::new() }
    }

    pub fn total(&self) -> usize {
        self.counts.iter().sum()
    }

    /// Whether `n` is left as it is: locked or hidden (unless named), on a locked artboard, or live.
    fn keeps(&self, n: &Node) -> bool {
        (!self.named && (n.locked || !n.visible)) || self.held.contains(&n.id) || live(n)
    }

    /// Whether a root is outside the clipping masks and protected containers above it.
    pub fn starts_at(&self, d: &Document, id: NodeId) -> bool {
        !in_clipping_mask(d, id)
            && !d
                .ancestry(id)
                .is_some_and(|chain| chain.iter().take(chain.len().saturating_sub(1)).filter_map(|id| d.node(*id)).any(|n| self.keeps(n)))
    }

    /// Whether releasing from `n` would take apart a container, stopping at the first one.
    pub fn has_container(&self, n: &Node) -> bool {
        let clip = n.clipping_path_index();
        let held = |children: &Vec<Arc<Node>>| children.iter().enumerate().any(|(i, c)| clip != Some(i) && self.has_container(c));
        !self.keeps(n) && (self.kinds.container(n).is_some() || self.releases_layer_mask(n) || n.is_layer() && n.children().is_some_and(held))
    }

    /// `n` with the containers in it released, into `out`; `member` counts what a container left.
    pub fn node(&mut self, d: &mut Document, n: Arc<Node>, member: bool, out: &mut Vec<Arc<Node>>) -> Result<()> {
        if self.keeps(&n) {
            if member {
                self.made(1)?;
            }
            out.push(n);
            return Ok(());
        }
        match self.kinds.container(&n) {
            Some(Container::Group(clip)) => {
                self.counts[usize::from(clip)] += 1;
                self.take_apart(d, n, clip, false, out)
            }
            Some(Container::Compound) => {
                self.counts[2] += 1;
                self.take_apart(d, n, false, true, out)
            }
            Some(Container::Path) => {
                self.counts[2] += 1;
                self.split(d, (*n).clone(), out)
            }
            None if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) => self.keep(d, n, member, out),
            None => {
                if member {
                    self.made(1)?;
                }
                out.push(n);
                Ok(())
            }
        }
    }

    /// Group or compound path `n` replaced by its members, released in turn. Members take on the
    /// container's opacity and text wrap ([`Node::members_with_text_wrap`]), are hidden when it was
    /// hidden and locked when it was locked; a compound path's take its paint; a clipping group's
    /// clipping path becomes a plain path.
    fn take_apart(&mut self, d: &mut Document, n: Arc<Node>, clip: bool, compound: bool, out: &mut Vec<Arc<Node>>) -> Result<()> {
        let mut parts = vec![];
        for c in n.members_with_text_wrap() {
            let mut c = Arc::unwrap_or_clone(c);
            if clip {
                c.set_clipping_path(false);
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
            self.node(d, Arc::new(c), true, &mut parts)?;
        }
        self.left.insert(n.id, parts.iter().map(|p| p.id).collect());
        out.extend(parts);
        Ok(())
    }

    /// Path `n` of several subpaths as one path per subpath with its paint, in the same stacking
    /// order; the first keeps its id.
    fn split(&mut self, d: &mut Document, n: Node, out: &mut Vec<Arc<Node>>) -> Result<()> {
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
            parts.push(Arc::new(c));
        }
        self.made(parts.len())?;
        self.left.insert(n.id, parts.iter().map(|p| p.id).collect());
        out.extend(parts);
        Ok(())
    }

    /// Group or layer `n` kept, with the containers in it released. A layer stops clipping when
    /// clipping groups are released; the clipping path of a group or layer that still clips is
    /// left as it is. Unchanged, `n` itself goes to `out`.
    fn keep(&mut self, d: &mut Document, mut n: Arc<Node>, member: bool, out: &mut Vec<Arc<Node>>) -> Result<()> {
        if member {
            self.made(1)?;
        }
        let before = self.total();
        if self.releases_layer_mask(&n) {
            self.counts[1] += 1;
            let n = Arc::make_mut(&mut n);
            n.set_clips(false);
            if let Some(children) = n.children_mut() {
                for child in children.iter_mut().filter(|c| c.is_clipping_path()) {
                    Arc::make_mut(child).set_clipping_path(false);
                }
            }
        }
        let clip_at = n.clipping_path_index();
        let Some(children) = n.children() else {
            out.push(n);
            return Ok(());
        };
        let mut kept = Vec::with_capacity(children.len());
        for (k, c) in children.iter().enumerate() {
            if clip_at == Some(k) {
                if member {
                    self.made(1)?;
                }
                kept.push(Arc::clone(c));
            } else {
                self.node(d, Arc::clone(c), member, &mut kept)?;
            }
        }
        if self.total() != before {
            let node = Arc::make_mut(&mut n);
            remap_clip_paint(node, &self.left);
            if let Some(ch) = node.children_mut() {
                *ch = kept;
            }
            node.drop_marks_of_other_kinds();
        }
        out.push(n);
        Ok(())
    }

    /// Whether releasing clipping groups also stops this layer from clipping.
    fn releases_layer_mask(&self, n: &Node) -> bool {
        n.clips() && n.is_layer() && self.kinds.clips && !n.children().is_some_and(|children| children.iter().any(|c| self.holds_art(c)))
    }

    /// Whether `n` or a descendant is held by a locked artboard.
    fn holds_art(&self, n: &Node) -> bool {
        self.held.contains(&n.id) || n.children().is_some_and(|children| children.iter().any(|c| self.holds_art(c)))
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
    pub fn replaced(&self, id: NodeId, into: &mut Vec<NodeId>) {
        match self.left.get(&id) {
            Some(ids) => into.extend(ids),
            None => into.push(id),
        }
    }
}

/// Transfer the exclusion of separated clipping paint in `node`, at any depth, to the objects `left` in
/// its place.
pub fn remap_clip_paint(node: &mut Node, left: &HashMap<NodeId, Vec<NodeId>>) {
    let Some(bounds) = node.clip_paint_bounds() else { return };
    if !bounds.paint.iter().any(|id| left.contains_key(id)) {
        return;
    }
    let mut sources = HashSet::new();
    let mut replacements = HashSet::new();
    let mut paint = Vec::new();
    for id in bounds.paint.iter().copied().filter(|id| sources.insert(*id)) {
        let parts = left.get(&id).map_or(std::slice::from_ref(&id), Vec::as_slice);
        paint.extend(parts.iter().copied().filter(|id| replacements.insert(*id)));
    }
    if let Some(bounds) = node.extras_if_any().and_then(|extras| extras.clip_paint_bounds.as_mut()) {
        bounds.paint = paint;
    }
}

/// Whether shown artwork in `n` overlaps a locked artboard: a plain group that is not live
/// ([`live`]) by its shown members, anything else by its own bounds.
fn shows_on(locks: &LockedArtboards<'_>, n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    match (&n.kind, n.children()) {
        (NodeKind::Group { clip: false, .. }, Some(children)) if !live(n) => children.iter().any(|c| shows_on(locks, c)),
        _ => locks.holds(n),
    }
}

/// Whether `id` is in the clipping mask subtree of a clipping group or layer.
pub fn in_clipping_mask(d: &Document, id: NodeId) -> bool {
    d.ancestry(id).is_some_and(|chain| chain.windows(2).any(|pair| d.node(pair[0]).and_then(Node::clipping_path).is_some_and(|c| c.id == pair[1])))
}

/// The artwork on locked artboards that stays whole during this release.
pub fn held_art(d: &Document, roots: &[NodeId], kinds: Kinds) -> HashSet<NodeId> {
    if !roots.is_empty() && d.artboards.iter().any(|a| a.locked) {
        let mut found = vec![];
        for n in roots.iter().filter_map(|id| d.node(*id)) {
            candidates(n, kinds.clips, &mut found);
        }
        let locks = d.locked_artboards();
        let mut held: HashSet<NodeId> = found.iter().copied().filter(|id| locks.holds_id(*id)).collect();
        // A shown clipping group whose clipped artwork overlaps a locked artboard stays whole,
        // wherever its clipping path lies, when clipping groups are released; the clipping groups
        // the targets are in count too.
        let ancestors = roots.iter().filter_map(|id| d.ancestry(*id)).flatten();
        let clip_groups: HashSet<NodeId> = found
            .iter()
            .copied()
            .chain(ancestors)
            .filter(|id| kinds.clips && d.node(*id).is_some_and(|n| matches!(&n.kind, NodeKind::Group { clip: true, .. })))
            .collect();
        // Pattern editing mode's art is on no artboard.
        let pattern_layer = d.pattern_edit.as_ref().map(|e| e.layer);
        for id in clip_groups {
            let shown = d.ancestry(id).is_some_and(|chain| chain.iter().all(|a| Some(*a) != pattern_layer && d.node(*a).is_some_and(|n| n.visible)));
            if shown
                && let Some(n) = d.node(id)
                && n.children()
                    .and_then(|c| vectorcraft_doc::split_clipping_path(c))
                    .is_some_and(|(_, mut clipped)| clipped.any(|c| shows_on(&locks, c)))
            {
                held.insert(id);
            }
        }
        held
    } else {
        HashSet::new()
    }
}
