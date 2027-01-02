use super::{Appearance, Arc, Document, EngineError, FillRule, Node, NodeId, NodeKind, PathData, Result, Session, Value, json, ok, selected_roots};
use crate::cmd::intertwine::{fit_freed_wraps, joining_with_wraps_fitted};
use crate::cmd::textwrap_results::{warn_dropped, with_dropped};
use craft_geom::SubPath;
pub(in super::super) use vectorcraft_flatten::clipping::{as_clipping_path, is_clipping_path_kind};
use vectorcraft_flatten::clipping::{check_clipping_path, mark_clipping_path, unpaint};

pub(super) fn compound_make(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    let Some(backmost) = ids.first().copied() else { return Err(EngineError::Other("nothing selected".into())) };
    let make = |d: &mut Document| -> Result<NodeId> {
        d.node(backmost).ok_or(EngineError::NoNode(backmost))?;
        let mut units: Vec<Unit> = vec![];
        let mut backmost = None;
        // The compound path is pixel-aligned when any of its paths was, or any compound path whose
        // paths it takes; its paths snap with its stroke, so they do not keep the property themselves.
        let mut aligned = false;
        let to = ids.last().and_then(|id| d.parent_of(*id));
        for id in &ids {
            let n = crate::cmd::textwrap::taken_to(d, *id, to).ok_or(EngineError::NoNode(*id))?;
            if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. }) {
                return Err(EngineError::Other("compound paths can only contain paths".into()));
            }
            n.walk(&mut |c| aligned |= c.extras().pixel_aligned);
            compound_members(&n, true, &mut backmost, &mut units);
        }
        let cid = d.alloc_id();
        // Under the even-odd rule the paths cut holes where they overlap whichever way they run.
        let rule = if !units.is_empty() && units.iter().all(|u| u.rule == FillRule::EvenOdd) { FillRule::EvenOdd } else { FillRule::NonZero };
        let mut c = Node::new(cid, NodeKind::Compound { children: vec![], rule });
        // The compound path takes the paint and the transparency of the backmost object, its opacity
        // mask included. A backmost path gives its mask up: mask art is stored art, and its ids are
        // in the document once.
        let mut mask_from = None;
        if let Some(b) = &backmost {
            c.appearance = b.appearance.clone();
            copy_transparency(&mut c, b);
            mask_from = matches!(b.kind, NodeKind::Path { .. }).then_some(b.id);
        }
        let ch = c.children_mut().ok_or(EngineError::NoNode(cid))?;
        // Paths that overlap run opposite ways, so they cut holes under the non-zero fill rule
        // (#1197), and one apart from the others keeps its direction, and with it the holes in it
        // (#14160). The contours of a compound path turn together, so its own holes (a letter's
        // counters) stay holes; an even-odd one among non-zero ones has holes whichever way they
        // run, so each turns on its own.
        let mut turning: Vec<Vec<&SubPath>> = vec![];
        for unit in units.iter().filter(|_| rule == FillRule::NonZero) {
            let contours = unit.paths.iter().filter_map(|p| p.path_data()).flat_map(|pd| &pd.subpaths);
            match unit.rule {
                FillRule::NonZero => turning.push(contours.collect()),
                FillRule::EvenOdd => turning.extend(contours.map(|sp| vec![sp])),
            }
        }
        let mut reversed = super::directions::reversals(&turning).into_iter();
        for unit in units {
            let together = (unit.rule == FillRule::NonZero).then(|| reversed.next().unwrap_or(false));
            for mut p in unit.paths {
                let pn = Arc::make_mut(&mut p);
                pn.appearance = Appearance::default().into();
                pn.extras_mut().pixel_aligned = false;
                if mask_from == Some(pn.id) {
                    pn.extras_mut().mask = None;
                }
                if let NodeKind::Path { path, live, .. } = &mut pn.kind {
                    *live = None;
                    for sp in &mut path.subpaths {
                        if together.unwrap_or_else(|| reversed.next().unwrap_or(false)) {
                            sp.reverse();
                        }
                    }
                }
                ch.push(p);
            }
        }
        if aligned {
            c.extras_mut().pixel_aligned = true;
            super::pixelgrid::snap_if_aligned(&mut c);
        }
        if let Some(b) = &backmost {
            link_to_style_of(d, &mut c, b);
        }
        super::mark_replacement(d, &ids, &mut c);
        c.gather_text_wrap();
        d.wrap(&ids, |_| c)?;
        Ok(cid)
    };
    let (id, wrap_dropped) = with_dropped(|| {
        s.edit("Make Compound Path", |d, sel| {
            let cid = joining_with_wraps_fitted(d, &ids, make)?;
            sel.set([cid]);
            Ok(cid)
        })
    })?;
    let mut reply = json!({ "id": id.0 });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Paths that Make Compound Path takes together, and the fill rule they were painted with.
struct Unit {
    paths: Vec<Arc<Node>>,
    rule: FillRule,
}

/// The paths in `n` (a path, a compound path, or a group searched in depth) onto `out`, in paint
/// order: each path alone, a compound path's paths together. Into `backmost` goes the backmost
/// path or compound path found so far, whose appearance and transparency are what painted it. A
/// group has no paint of its own to give: a group of outlined type made a compound path that drew
/// nothing. A group's transparency applies to all of its members, so the backmost found in it
/// takes that transparency too (see [`take_group_transparency`]). A shown path has the text wrap
/// options of the outermost object it is in that has some to give it ([`Node::parts_with_text_wrap`]),
/// else its own. `around` tells whether all the objects searched around `n` are shown: type does not
/// wrap around what a hidden object holds, so neither that object nor a plain group in it gives its
/// options. A shown compound path or live object there does, since its options stand in for those of the
/// objects it is made of.
fn compound_members(n: &Node, around: bool, backmost: &mut Option<Node>, out: &mut Vec<Unit>) {
    let shown = around && n.visible;
    let first = out.len();
    let found = backmost.is_some();
    match (&n.kind, n.children()) {
        (NodeKind::Path { rule, .. }, _) => {
            out.push(Unit { paths: vec![Arc::new(n.clone())], rule: *rule });
            backmost.get_or_insert_with(|| n.clone());
            return;
        }
        (NodeKind::Compound { rule, .. }, Some(paths)) if !paths.is_empty() => {
            out.push(Unit { paths: paths.clone(), rule: *rule });
            backmost.get_or_insert_with(|| n.clone());
        }
        (_, children) => {
            children.into_iter().flatten().for_each(|c| compound_members(c, shown, backmost, out));
            if !found && let Some(b) = backmost {
                take_group_transparency(b, n);
            }
        }
    }
    let live = || crate::cmd::textwrap::stands_in_for_children(n) || n.is_compound_shape() || vectorcraft_tools::builder::is_live_paint(n);
    if !shown && !(n.visible && live()) {
        return;
    }
    if n.extras().wrap.is_none() {
        return;
    }
    let taken = &mut out[first..];
    let given = n.parts_with_text_wrap(taken.iter().flat_map(|u| &u.paths).cloned().collect());
    for (p, given) in taken.iter_mut().flat_map(|u| &mut u.paths).zip(given) {
        *p = given;
    }
}

/// Give `member` the transparency of `group`, which holds it: the two opacities multiply, and the
/// group's blend mode, Knockout Group and opacity mask apply where the member has none of its own.
/// Isolate Blending and Knockout Shape are on when either has them on.
fn take_group_transparency(member: &mut Node, group: &Node) {
    member.opacity *= group.opacity;
    if member.blend == Default::default() {
        member.blend = group.blend;
    }
    if member.knockout == Default::default() {
        member.knockout = group.knockout;
    }
    member.isolate |= group.isolate;
    member.knockout_shape |= group.knockout_shape;
    if member.extras().mask.is_none() && group.extras().mask.is_some() {
        member.extras_mut().mask = group.extras().mask.clone();
    }
}

/// Give `to` the object-level transparency of `from` (Transparency panel): its opacity, blend
/// mode, Isolate Blending, Knockout Group, Knockout Shape and opacity mask.
pub(crate) fn copy_transparency(to: &mut Node, from: &Node) {
    (to.opacity, to.blend, to.isolate, to.knockout, to.knockout_shape) = (from.opacity, from.blend, from.isolate, from.knockout, from.knockout_shape);
    to.extras_mut().mask = from.extras().mask.clone();
}

/// Give `path`, a path of `compound`, the look the compound path drew it with: its paint, fill rule,
/// transparency and pixel alignment. The path keeps its own opacity mask when the compound path has
/// none. A gradient without a placement of its own fits the bounds of the path, not those of the
/// compound path, after Release Compound Path as after a move. The path is linked to the compound
/// path's graphic style while it has that style's look, else to none. The art of the compound path's
/// mask keeps its ids.
pub(crate) fn give_compound_look(d: &Document, path: &mut Node, compound: &Node) {
    if let (NodeKind::Compound { rule: compound_rule, .. }, NodeKind::Path { rule, .. }) = (&compound.kind, &mut path.kind) {
        *rule = *compound_rule;
    }
    path.appearance = compound.appearance.clone();
    let own_mask = path.extras().mask.clone();
    copy_transparency(path, compound);
    if compound.extras().mask.is_none() && own_mask.is_some() {
        path.extras_mut().mask = own_mask;
    }
    if compound.extras().pixel_aligned {
        path.extras_mut().pixel_aligned = true;
    }
    link_to_style_of(d, path, compound);
}

/// Link `n` to the graphic style that `from`, whose look it took, is linked to, or to none when `n`
/// does not have that style's look.
fn link_to_style_of(d: &Document, n: &mut Node, from: &Node) {
    n.extras_mut().graphic_style = from.extras().graphic_style;
    let link = crate::cmd::style::linked_style(d, n).map(|g| g.id);
    n.extras_mut().graphic_style = link;
}

/// The look that compound path `id` of `d` gives a path that leaves it ([`give_compound_look`]), as a
/// compound path without paths. The art of its opacity mask is a copy with ids of its own, since the
/// compound path keeps the mask. `None` when `id` is not a compound path.
pub(crate) fn compound_look(d: &mut Document, id: NodeId) -> Option<Node> {
    let n = d.node(id)?;
    let NodeKind::Compound { rule, .. } = &n.kind else { return None };
    let mut look = Node::new(id, NodeKind::Compound { children: vec![], rule: *rule });
    look.appearance = n.appearance.clone();
    copy_transparency(&mut look, n);
    look.extras_mut().pixel_aligned = n.extras().pixel_aligned;
    look.extras_mut().graphic_style = n.extras().graphic_style;
    if let Some(mask) = look.extras_if_any().and_then(|e| e.mask.as_mut()) {
        mask.art = copy_mask_art(d, &mask.art);
    }
    Some(look)
}

/// The most objects that the copies of opacity masks made by one command may hold in all, for the
/// paths that leave compound paths, the parts of released ones and the copies of objects that share a mask.
/// Also the most that the copies [`check_copied_objects`] and [`check_replacement_copies`] count may hold.
const MAX_COPIED_MASK_OBJECTS: usize = 250_000;

#[cfg(test)]
thread_local! {
    /// Tests: how many times [`copy_mask_art`] copied a mask on this thread.
    static MASKS_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A copy of opacity mask art `art` with ids of its own.
fn copy_mask_art(d: &mut Document, art: &Node) -> Arc<Node> {
    #[cfg(test)]
    MASKS_COPIED.with(|c| c.set(c.get() + 1));
    Arc::new(d.reid_stored(art))
}

/// How many objects a copy of `n`'s opacity mask makes, 0 without a mask: all that its art holds, the
/// ruler guides of its layers and the art of the masks in it included.
fn mask_objects(n: &Node) -> usize {
    let mut objects = 0;
    if let Some(m) = n.extras().mask.as_deref() {
        m.art.walk(&mut |c| objects += 1 + mask_objects(c));
    }
    objects
}

/// An error when copies of opacity masks that hold `objects` objects in all are over
/// [`MAX_COPIED_MASK_OBJECTS`].
pub(crate) fn check_mask_objects(objects: usize) -> Result<()> {
    if objects > MAX_COPIED_MASK_OBJECTS {
        return Err(EngineError::Other(format!(
            "the copies of the opacity mask for these objects would hold too many objects (at most {MAX_COPIED_MASK_OBJECTS})"
        )));
    }
    Ok(())
}

/// How many objects the opacity masks that paths leaving `containers` take ([`compound_look`]) hold in
/// all. `containers` has the container of each of the paths, so one appears for every path that leaves
/// it. One that is not a compound path gives no mask.
pub(crate) fn taken_mask_objects(d: &Document, containers: impl IntoIterator<Item = NodeId>) -> usize {
    let mut sizes = std::collections::HashMap::new();
    let size = |id: NodeId| d.node(id).filter(|n| matches!(n.kind, NodeKind::Compound { .. })).map_or(0, mask_objects);
    containers.into_iter().fold(0, |all: usize, id| all.saturating_add(*sizes.entry(id).or_insert_with(|| size(id))))
}

/// An error when the opacity masks that paths leaving `containers` take would hold too many objects in
/// all ([`taken_mask_objects`]).
pub(crate) fn check_mask_copies(d: &Document, containers: impl IntoIterator<Item = NodeId>) -> Result<()> {
    check_mask_objects(taken_mask_objects(d, containers))
}

/// Counts what copies of objects with new ids hold, walking the art of each opacity mask once.
#[derive(Default)]
pub(crate) struct CopyCount {
    /// How many objects a copy of each mask's art makes, by the address of the art.
    sizes: std::collections::HashMap<*const Node, usize>,
    /// How many objects the copies of each mask after the first hold, for all the masks.
    shared: usize,
}

impl CopyCount {
    /// How many objects a copy of `n` makes, the art of its masks included.
    fn count(&mut self, n: &Node) -> usize {
        let mut objects: usize = 0;
        n.walk(&mut |c| {
            objects = objects.saturating_add(1);
            let Some(m) = c.extras().mask.as_deref() else { return };
            let art = Arc::as_ptr(&m.art);
            let size = if let Some(size) = self.sizes.get(&art).copied() {
                self.shared = self.shared.saturating_add(size);
                size
            } else {
                let size = self.count(&m.art);
                self.sizes.insert(art, size);
                size
            };
            objects = objects.saturating_add(size);
        });
        objects
    }

    /// Counts a copy of `art` too, which stays in place while the count goes on. An error when the copies
    /// counted would copy the opacity masks shared in them into too many objects ([`shared_mask_objects`]).
    pub(crate) fn add_shared(&mut self, art: &[Arc<Node>]) -> Result<()> {
        for n in art {
            self.count(n);
        }
        check_mask_objects(self.shared)
    }
}

/// How many more objects a copy of `nodes` with new ids holds because objects in them share the art of
/// an opacity mask: each object that shares it gets a copy of its own, and the copies after the first
/// count. Paths copied out of one compound path share its mask, and so do the pieces of a cut path.
/// The objects in mask art count too. Art of a mask that one object has does not count, whatever its size.
pub(crate) fn shared_mask_objects<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> usize {
    let mut masks = CopyCount::default();
    for n in nodes {
        masks.count(n);
    }
    masks.shared
}

/// An error when `copies` would hold more than [`MAX_COPIED_MASK_OBJECTS`] objects in all, the art of
/// their opacity masks included. Each of `copies` is an object and how many copies of it are made.
pub(crate) fn check_copied_objects<'a>(copies: impl IntoIterator<Item = (&'a Node, usize)>) -> Result<()> {
    let mut masks = CopyCount::default();
    let objects = copies.into_iter().fold(0, |all: usize, (n, times)| all.saturating_add(masks.count(n).saturating_mul(times)));
    check_copy_limit(objects)
}

/// An error when `count` copies of `n` would add more than [`MAX_COPIED_MASK_OBJECTS`] objects: every object
/// of the copies after the first, and in the first the copies of masks that objects in `n` share.
pub(crate) fn check_replacement_copies(n: &Node, count: usize) -> Result<()> {
    if count == 0 {
        return Ok(());
    }
    let mut masks = CopyCount::default();
    let size = masks.count(n);
    check_copy_limit(masks.shared.saturating_add(size.saturating_mul(count - 1)))
}

fn check_copy_limit(objects: usize) -> Result<()> {
    if objects > MAX_COPIED_MASK_OBJECTS {
        return Err(EngineError::Other(format!("the copies would hold too many objects (at most {MAX_COPIED_MASK_OBJECTS})")));
    }
    Ok(())
}

/// An error when a copy of `nodes` with new ids would copy the opacity masks they share into too many
/// objects ([`shared_mask_objects`]).
pub(crate) fn check_shared_masks<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Result<()> {
    check_mask_objects(shared_mask_objects(nodes))
}

/// Whether object `id` is a compound path with an opacity mask, which replaces the mask of a path that
/// leaves it.
pub(crate) fn is_masked_compound(d: &Document, id: NodeId) -> bool {
    d.node(id).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }) && n.extras().mask.is_some())
}

/// [`check_mask_copies`] for the objects `ids` before they move into container `to` (`None`: the top
/// level or a new layer). Paths that stay in a compound path or go into one take no mask. A command
/// checks this before its edit, which ends typing in progress even when it then fails.
pub(crate) fn check_moved_masks(d: &Document, ids: &[NodeId], to: Option<NodeId>) -> Result<()> {
    if to.and_then(|id| d.node(id)).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. })) {
        return Ok(());
    }
    check_mask_copies(d, ids.iter().filter_map(|id| d.parent_of(*id)))
}

/// Take the opacity masks off the compound paths of `d` that hold one of `paths`, in a copy of the
/// document that only tells whether the paths can leave. No mask is copied for them then.
pub(crate) fn drop_masks_around(d: &mut Document, paths: &[NodeId]) {
    let masked = |id: &NodeId| is_masked_compound(d, *id);
    let around: std::collections::BTreeSet<NodeId> = paths.iter().filter_map(|id| d.parent_of(*id)).filter(masked).collect();
    for id in around {
        if let Some(n) = d.node_mut(id) {
            n.extras_mut().mask = None;
        }
    }
}

/// Whether object `id` is a path of a compound path.
pub(crate) fn in_compound(d: &Document, id: NodeId) -> bool {
    d.parent_of(id).and_then(|p| d.node(p)).is_some_and(|p| matches!(p.kind, NodeKind::Compound { .. }))
}

/// Give `id`, a path now in place, the look of container `from` when that is a compound path the path
/// left for a layer or a group ([`give_compound_look`]). [`check_mask_copies`] limits the mask art
/// that many paths take.
pub(crate) fn take_compound_look(d: &mut Document, id: NodeId, from: NodeId) {
    if in_compound(d, id) {
        return;
    }
    let Some(look) = compound_look(d, from) else { return };
    let Some(mut path) = d.node(id).cloned() else { return };
    give_compound_look(d, &mut path, &look);
    if let Some(n) = d.node_mut(id) {
        *n = path;
    }
    // Type in the copied mask art whose layout caches `reid` dropped has them again.
    if look.extras().mask.is_some() {
        crate::cmd::typecmd::refresh_bounds_of(d, &[id]);
    }
}

/// Is `n` a compound path to release: a compound path, or a path of several subpaths (an SVG `d`
/// with several `M`s, a PDF path), which is one in Illustrator too (#1163)?
fn releases(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Compound { .. } => true,
        NodeKind::Path { path, .. } => path.subpaths.len() > 1,
        _ => false,
    }
}

/// How many objects the copies of `n`'s opacity mask hold when Release Compound Path takes `n` apart:
/// each part after the first has one.
fn released_mask_objects(n: &Node) -> usize {
    let parts = match &n.kind {
        NodeKind::Compound { children, .. } => children.len(),
        NodeKind::Path { path, .. } => path.subpaths.len(),
        _ => 0,
    };
    if parts > 1 { mask_objects(n).saturating_mul(parts - 1) } else { 0 }
}

pub(super) fn compound_release(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    // With no compound path selected, the document, the selection and the undo history stay as
    // they are.
    let d = &s.doc()?.doc;
    if !ids.iter().any(|id| d.node(*id).is_some_and(releases)) {
        return ok();
    }
    let copied = ids.iter().filter_map(|id| d.node(*id)).map(released_mask_objects);
    check_mask_objects(copied.fold(0, usize::saturating_add))?;
    let release = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| {
        let before = d.clone();
        let mut out = vec![];
        let mut released = vec![];
        for id in &ids {
            let Some(n) = d.node(*id).cloned().filter(releases) else { continue };
            let mut parts = vec![];
            match &n.kind {
                NodeKind::Compound { children, .. } => {
                    for (k, c) in children.iter().enumerate() {
                        let mut c = (**c).clone();
                        give_compound_look(d, &mut c, &n);
                        // Each path keeps the compound path's opacity mask; after the first, a copy
                        // of its art with ids of its own.
                        if k > 0
                            && let Some(m) = n.extras().mask.as_deref()
                        {
                            let art = copy_mask_art(d, &m.art);
                            if let Some(mask) = c.extras_if_any().and_then(|e| e.mask.as_mut()) {
                                mask.art = art;
                            }
                        }
                        out.push(c.id);
                        parts.push(c);
                    }
                    n.give_text_wrap(&mut parts);
                }
                // Each subpath becomes a path of its own with the path's paint, in the same
                // stacking order; the first keeps the path's id.
                NodeKind::Path { path, .. } => {
                    for (k, sp) in path.subpaths.iter().enumerate() {
                        let mut c = if k == 0 { n.clone() } else { d.reid(&n) };
                        if let NodeKind::Path { path, live, .. } = &mut c.kind {
                            (*path, *live) = (PathData::single(sp.clone()), None);
                        }
                        out.push(c.id);
                        parts.push(c);
                    }
                }
                _ => {}
            }
            if let Some(first) = parts.first() {
                d.clipping_replacements.push((*id, first.id));
            }
            released.push((*id, parts));
        }
        d.insert_beside(released, true)?;
        fit_freed_wraps(&before, d, out.iter().copied())?;
        sel.set(out);
        Ok(())
    };
    let ((), wrap_dropped) = with_dropped(|| s.edit_keeping_template_sources("Release Compound Path", &ids, release))?;
    let mut reply = Value::Null;
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Make `top` (a path, compound path or text object) the clipping path: it loses its paint (it
/// stays unpainted after Release).
pub(in super::super) fn make_clipping_path(d: &mut Document, top: NodeId) -> Result<()> {
    as_clipping_path(d.node_mut(top).ok_or(EngineError::NoNode(top))?)
}

/// Take the clipping path mark ([`Node::is_clipping_path`]) off the objects `ids` but `keep`, which
/// becomes their clip's clipping path.
pub(in super::super) fn unmark_but(d: &mut Document, ids: &[NodeId], keep: NodeId) {
    for id in ids.iter().filter(|id| **id != keep) {
        if let Some(n) = d.node_mut(*id)
            && n.is_clipping_path()
        {
            n.set_clipping_path(false);
        }
    }
}

/// A group mask needs eligible members and at least one visible member.
fn check_clipping_group(g: &Node) -> Result<()> {
    let e = g.extras();
    // The painted frames of a story are a plain group of type.
    let pieces = e.clip_pieces && !g.clips_as_type();
    let special = e.compound_shape || e.shaper.is_some() || e.graph.is_some() || e.generated.is_some() || e.trace.is_some() || pieces;
    let children = match &g.kind {
        NodeKind::Group { children, clip: false } if !special => children,
        _ => {
            return Err(EngineError::Other(
                "the top object must be a path, compound path, text object or plain group to use as a clipping mask".into(),
            ));
        }
    };
    if !children.iter().all(|c| is_clipping_path_kind(c)) {
        return Err(EngineError::Other("a group used as a clipping mask may hold only paths, compound paths and text objects".into()));
    }
    if !children.iter().any(|c| c.visible) {
        return Err(EngineError::Other("a group used as a clipping mask needs a visible path, compound path or text object".into()));
    }
    Ok(())
}

/// Clip to the overlap of the group's visible members, taking away the members' paint. The paint of
/// text frames stays, hidden while the group clips.
fn as_clipping_group(g: &mut Node) {
    for c in g.children_mut().into_iter().flatten() {
        unpaint(Arc::make_mut(c));
    }
    g.extras_mut().clip_intersect = true;
    g.extras_mut().clip_pieces = false;
    g.set_clipping_path(true);
}

/// Stop clip group or clipped layer `id` from clipping and keep its clipping path and paint.
/// Clear the members' clipping path and intersection marks. A painted story used as the clipping
/// path becomes a plain group.
pub(in super::super) fn release_clip(d: &mut Document, id: NodeId) {
    if let Some(parent) = d.parent_of(id).and_then(|parent| d.node_mut(parent))
        && parent.extras().clip_paint_bounds.as_ref().is_some_and(|bounds| bounds.clip == id)
    {
        parent.extras_mut().clip_paint_bounds = None;
    }
    let Some(n) = d.node_mut(id).filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. })) else {
        return;
    };
    let clip_at = n.clipping_path_index();
    n.set_clips(false);
    let children = n.children_mut().into_iter().flatten();
    for (index, child) in children.enumerate() {
        let story_mask = Some(index) == clip_at && child.extras().clip_pieces && child.clips_as_type();
        if !child.is_clipping_path() && !child.extras().clip_intersect && !story_mask {
            continue;
        }
        let child = Arc::make_mut(child);
        child.set_clipping_path(false);
        if child.extras().clip_intersect {
            child.extras_mut().clip_intersect = false;
        }
        if story_mask {
            child.extras_mut().clip_pieces = false;
        }
    }
}

fn clipping_selection(s: &Session) -> Result<(Vec<NodeId>, NodeId)> {
    let ids = selected_roots(s)?;
    let [.., _, top] = ids.as_slice() else { return Err(EngineError::Other("select at least two objects".into())) };
    let top = *top;
    let doc = &s.doc()?.doc;
    let node = doc.node(top).ok_or(EngineError::NoNode(top))?;
    if matches!(node.kind, NodeKind::Group { .. }) {
        check_clipping_group(node)?;
    } else {
        check_clipping_path(node)?;
    }
    Ok((ids, top))
}

/// Whether the selected roots supply both a clipping mask and artwork for it to clip.
pub(super) fn can_make_clip(s: &Session) -> std::result::Result<(), String> {
    clipping_selection(s).map(|_| ()).map_err(|err| err.to_string())
}

pub(super) fn clip_make(s: &mut Session, _: &Value) -> Result<Value> {
    let (ids, top) = clipping_selection(s)?;
    let clip = |d: &mut Document| {
        let n = d.node_mut(top).ok_or(EngineError::NoNode(top))?;
        if matches!(n.kind, NodeKind::Group { .. }) {
            as_clipping_group(n);
        } else {
            mark_clipping_path(n);
        }
        crate::cmd::intertwine::check_joining(d, &ids, "object.clippingMask.make")?;
        unmark_but(d, &ids, top);
        let gid = d.alloc_id();
        crate::cmd::textwrap::wrap_objects(d, &ids, |children| {
            let mut g = Node::new(gid, NodeKind::Group { children, clip: true });
            g.extras_mut().clip_wrapper = true;
            g
        })?;
        Ok(gid)
    };
    let (gid, wrap_dropped) = with_dropped(|| {
        s.edit("Make Clipping Mask", |d, sel| {
            let gid = joining_with_wraps_fitted(d, &ids, clip)?;
            sel.set([gid]);
            Ok(gid)
        })
    })?;
    let mut reply = json!({ "id": gid.0 });
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Whether Release Clipping Mask can act on an outermost selected object.
pub fn selection_has_clipping_release_target(s: &Session) -> bool {
    can_release_clipping_selection(s).is_ok()
}

/// [`selection_has_clipping_release_target`], with the reason when there is none.
pub(crate) fn can_release_clipping_selection(s: &Session) -> std::result::Result<(), String> {
    let ids = selected_roots(s).map_err(|error| error.to_string())?;
    let d = &s.doc().map_err(|error| error.to_string())?.doc;
    if ids.iter().any(|id| releases_clipping_mask(d, *id)) { Ok(()) } else { Err("select a clip group".into()) }
}

fn releases_clipping_mask(d: &Document, id: NodeId) -> bool {
    d.node(id).is_some_and(Node::clips) || stray_clipping_path(d, id)
}

pub(super) fn clip_release(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    // With no clip group and no stray clipping path selected, the document and its undo history
    // stay as they are.
    let d = &s.doc()?.doc;
    if !ids.iter().any(|id| releases_clipping_mask(d, *id)) {
        return ok();
    }
    let release = |d: &mut Document, sel: &mut vectorcraft_doc::Selection| -> Result<()> {
        let before = d.clone();
        let mut taken_apart = vec![];
        for id in &ids {
            if stray_clipping_path(d, *id)
                && let Some(node) = d.node_mut(*id)
            {
                node.set_clipping_path(false);
            }
            let apart = d.node(*id).is_some_and(|n| n.clips() && n.extras().clip_wrapper && !carries_own_look(n));
            let mask_index = d.node(*id).and_then(Node::clipping_path_index);
            release_clip(d, *id);
            if apart && let Some(NodeKind::Group { children, .. }) = d.node(*id).map(|n| &n.kind) {
                // The clipping path goes back over the art it clipped.
                let mut members: Vec<Node> = children.iter().map(|c| (**c).clone()).collect();
                if let Some(index) = mask_index {
                    members[index..].rotate_left(1);
                }
                taken_apart.push((*id, members));
            }
        }
        if taken_apart.is_empty() {
            return fit_freed_wraps(&before, d, ids.iter().copied());
        }
        let left = taken_apart.iter().map(|(id, members)| (*id, members.iter().map(|m| m.id).collect())).collect();
        crate::cmd::addons::keep_clip_paint(d, &ids, &left);
        // The members of the clip groups taken apart are selected in their place.
        let mut new_sel: Vec<NodeId> = ids.iter().copied().filter(|id| !taken_apart.iter().any(|(g, _)| g == id)).collect();
        new_sel.extend(taken_apart.iter().flat_map(|(_, members)| members.iter().map(|m| m.id)));
        d.insert_beside(taken_apart, true)?;
        // A plain group has the outline of all its members, and so does a clipping path that clipped to
        // where its members overlap.
        fit_freed_wraps(&before, d, new_sel.iter().copied())?;
        sel.set(new_sel);
        Ok(())
    };
    let ((), wrap_dropped) = with_dropped(|| s.edit_keeping_template_sources("Release Clipping Mask", &ids, release))?;
    let mut reply = Value::Null;
    warn_dropped(&mut reply, wrap_dropped);
    Ok(reply)
}

/// Does clip group `n` carry something of its own that its members would lose if Release took it
/// apart: it is hidden, or has an opacity, blend mode, isolation, knockout, appearance, or any
/// other setting of its own (an opacity mask, a text wrap, a slice, attributes and the like)?
/// Release then leaves it as a plain group.
fn carries_own_look(n: &Node) -> bool {
    let fresh = Node::new(n.id, NodeKind::Group { children: Vec::new(), clip: true });
    let mut extras = n.extras().clone();
    extras.clip_wrapper = false;
    extras.clip_paint_bounds = None;
    extras.clipping = false;
    !n.visible
        || n.opacity != fresh.opacity
        || n.blend != fresh.blend
        || n.isolate != fresh.isolate
        || n.knockout != fresh.knockout
        || n.knockout_shape != fresh.knockout_shape
        || n.appearance != fresh.appearance
        || extras != *fresh.extras()
}

/// Whether `id` is marked as a clipping path without being its parent's mask.
fn stray_clipping_path(d: &Document, id: NodeId) -> bool {
    let marked = d.node(id).is_some_and(Node::is_clipping_path);
    marked && !d.parent_of(id).and_then(|p| d.node(p)).and_then(Node::clipping_path).is_some_and(|n| n.id == id)
}

/// The nearest clip group and its children at or above `id`.
fn clip_group_children(d: &Document, id: NodeId) -> Option<(NodeId, &[Arc<Node>])> {
    let mut ancestors = std::iter::successors(Some(id), |id| d.position(*id).and_then(|(parent, _, _)| parent));
    ancestors.find_map(|id| match &d.node(id)?.kind {
        NodeKind::Group { children, clip: true } => Some((id, children.as_slice())),
        _ => None,
    })
}

/// Expand each nearest clip group once, in the order the selection first reaches it.
fn clip_edit_candidates<'a>(d: &'a Document, objects: &'a [NodeId], mask: bool) -> impl Iterator<Item = NodeId> + 'a {
    let mut groups = std::collections::HashSet::new();
    objects
        .iter()
        .filter_map(move |id| clip_group_children(d, *id))
        .filter(move |(group, _)| groups.insert(*group))
        .filter_map(move |(_, children)| {
            let (clip, clipped) = vectorcraft_doc::split_clipping_path(children)?;
            Some(if mask { std::slice::from_ref(clip).iter().chain(&[]) } else { clipped })
        })
        .flatten()
        .filter(|n| !n.is_ruler_guide())
        .map(|n| n.id)
}

const NO_CLIP_EDIT_TARGETS: &str = "select a clip group with selectable targets";

/// Checks whether the selection has a selectable clip target.
pub(super) fn can_edit_clip(s: &Session, mask: bool) -> std::result::Result<(), String> {
    let st = s.doc().map_err(|err| err.to_string())?;
    if s.any_selectable_given_id(clip_edit_candidates(&st.doc, &st.selection.objects, mask)) { Ok(()) } else { Err(NO_CLIP_EDIT_TARGETS.into()) }
}

/// Selects the clipping path (`mask`) or clipped contents of the nearest clip group for each selected object.
pub(super) fn clip_edit(s: &mut Session, mask: bool) -> Result<Value> {
    let st = s.doc()?;
    let candidates: Vec<_> = clip_edit_candidates(&st.doc, &st.selection.objects, mask).collect();
    let ids = s.selection_for_given_ids(Some(&candidates)).objects;
    if ids.is_empty() {
        return Err(EngineError::Other(NO_CLIP_EDIT_TARGETS.into()));
    }
    s.select(|_, sel| sel.set(ids.iter().copied()))?;
    Ok(json!({ "count": ids.len() }))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::cmd::clipboard::DOCUMENTS_MADE;
    use crate::cmd::{can_collect_in_new, rows_taken};

    /// A document with a compound path of `paths` paths in its layer, whose opacity mask holds `art`
    /// objects → (session, layer, compound path, paths).
    fn masked_compound(paths: usize, art: usize) -> (Session, NodeId, NodeId, Vec<NodeId>) {
        fn squares(d: &mut Document, count: usize) -> Vec<Arc<Node>> {
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
            (0..count).map(|_| Arc::new(Node::path(d.alloc_id(), square.clone(), Appearance::default()))).collect()
        }

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let (compound, members) = s
            .edit("Compound", |d, _| {
                let children = squares(d, paths);
                let members: Vec<NodeId> = children.iter().map(|c| c.id).collect();
                // The group counts as one of the objects.
                let masks = squares(d, art - 1);
                let group = Node::new(d.alloc_id(), NodeKind::Group { children: masks, clip: false });
                let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children, rule: FillRule::NonZero });
                compound.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
                let id = compound.id;
                d.insert(Some(layer), 0, compound)?;
                Ok((id, members))
            })
            .unwrap();
        MASKS_COPIED.set(0);
        (s, layer, compound, members)
    }

    /// The commands that give every path of `paths`, of compound path `compound` in `layer`, or a copy of
    /// it, an opacity mask of its own outside the compound path.
    fn commands_that_copy_masks(layer: NodeId, compound: NodeId, paths: &[NodeId]) -> [(&'static str, Value); 5] {
        let ids: Vec<u64> = paths.iter().map(|id| id.0).collect();
        let rows: Vec<u64> = ids.iter().copied().chain([layer.0]).collect();
        [
            ("layer.move", json!({"ids": ids, "target": layer.0, "place": "inside"})),
            ("layer.move", json!({"ids": ids, "target": layer.0, "place": "inside", "copy": true})),
            ("layer.collectInNew", json!({"ids": ids})),
            ("layer.merge", json!({"ids": rows})),
            ("object.compoundPath.release", json!({"ids": [compound.0]})),
        ]
    }

    /// Commands whose copies of an opacity mask would hold over 250,000 objects are errors that copy no
    /// mask and leave the document and the undo steps as they were.
    #[test]
    fn copies_of_an_opacity_mask_over_the_limit_are_refused_before_any_is_made() {
        // Release leaves the first path the mask itself, so 251 of the paths take a copy.
        let (mut s, layer, compound, paths) = masked_compound(252, 1000);
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        for (command, p) in commands_that_copy_masks(layer, compound, &paths) {
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains("opacity mask for these objects would hold too many objects (at most 250000)"), "{command}: {error}");
            assert_eq!(MASKS_COPIED.get(), 0, "{command}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
        }

        let d = &s.doc().unwrap().doc;
        assert!(check_mask_copies(d, std::iter::repeat_n(compound, 250)).is_ok(), "250,000 objects are within the limit");
        assert!(check_mask_copies(d, std::iter::repeat_n(compound, 251)).is_err());
        assert!(check_mask_copies(d, std::iter::repeat_n(layer, 300)).is_ok(), "a layer gives no mask");
    }

    /// Commands that move or copy rows out of a compound path, and those that copy objects that share an opacity
    /// mask, are refused over the limit before they end typing in progress: the typing goes on, and it is one undo
    /// step in the end.
    #[test]
    fn a_move_refused_for_its_opacity_masks_leaves_the_typing_in_progress() {
        let refusal = check_mask_objects(usize::MAX).unwrap_err().to_string();
        let (rows, layer, compound, paths) = masked_compound(251, 1000);
        // Release Compound Path selects its objects first, so it is not one of these.
        let of_rows = commands_that_copy_masks(layer, compound, &paths).into_iter().take(4).collect::<Vec<_>>();
        // One path takes one copy, so the mask alone is over the limit.
        let (one, layer, _, paths) = masked_compound(1, MAX_COPIED_MASK_OBJECTS + 1);
        let of_one = vec![("node.move", json!({"id": paths[0].0, "parent": layer.0}))];
        // A path beside the compound path that shares its mask, which copies of both would copy twice.
        let (mut shared, layer, compound, _) = masked_compound(1, MAX_COPIED_MASK_OBJECTS + 1);
        let beside = shared
            .edit("Share", |d, _| {
                let mask = d.node(compound).and_then(|n| n.extras().mask.clone());
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 0.0, 90.0, 40.0));
                let n = Node::path(d.alloc_id(), square, Appearance::default()).with_mask(mask);
                let id = n.id;
                d.insert(Some(layer), 0, n)?;
                Ok(id)
            })
            .unwrap();
        let both = json!([compound.0, beside.0]);
        let of_shared = vec![
            ("layer.duplicate", json!({ "ids": both })),
            ("object.move", json!({"ids": both, "dx": 5, "dy": 0, "copy": true})),
            ("artboard.duplicate", json!({"index": 0})),
        ];
        for (mut s, commands, count) in [(rows, of_rows, 4), (one, of_one, 1), (shared, of_shared, 3)] {
            assert_eq!(commands.len(), count);
            let id = s.execute("text.create", &json!({"x": 10, "y": 80, "text": "a"})).unwrap()["id"].as_u64().unwrap();
            let view = crate::ViewInfo::default();
            s.select_tool("type", view).unwrap();
            s.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
            s.tool_text("b", view).unwrap();
            assert!(s.typing_in_progress());
            let before = s.doc().unwrap().doc.clone();
            let steps = s.doc().unwrap().history.undo.len();
            for (command, p) in commands {
                assert_eq!(s.execute(command, &p).unwrap_err().to_string(), refusal, "{command} {p}");
                assert!(s.typing_in_progress(), "{command} {p}");
                assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command} {p}");
                assert_eq!(s.doc().unwrap().doc, before, "{command} {p}");
            }
            s.tool_text("c", view).unwrap();
            s.keep_typing().unwrap();
            let st = s.doc().unwrap();
            let text = match &st.doc.node(NodeId(id)).unwrap().kind {
                NodeKind::Text(t) => t.plain_text(),
                other => panic!("type is {other:?}"),
            };
            assert_eq!(text, "abc");
            assert_eq!(st.history.undo.len(), steps + 1, "the typing is one step");
        }
    }

    /// A path that stays in its compound path takes no opacity mask, so a mask over the limit does not
    /// stop `node.move` from changing its place there.
    #[test]
    fn a_path_moves_within_a_compound_path_whose_opacity_mask_is_over_the_limit() {
        let (mut s, _, compound, paths) = masked_compound(2, MAX_COPIED_MASK_OBJECTS + 1);
        s.execute("node.move", &json!({"id": paths[0].0, "parent": compound.0, "index": 1})).unwrap();
        let d = &s.doc().unwrap().doc;
        let order: Vec<NodeId> = d.node(compound).unwrap().children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(order, [paths[1], paths[0]]);
        assert_eq!(MASKS_COPIED.get(), 0);
    }

    /// The ruler guides in mask art, and the art of masks in it, count toward the limit.
    #[test]
    fn everything_in_an_opacity_mask_counts_toward_the_limit() {
        let mut d = Document::new(100.0, 100.0);
        let mut masked = |children: Vec<Arc<Node>>| {
            let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: false });
            let mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Arc::new(Node::path(d.alloc_id(), PathData::default(), Appearance::default()).with_mask(mask))
        };
        let guide = Arc::new(Node::new(NodeId(1000), NodeKind::RulerGuide { vertical: true, pos: 5.0, angle: 0.0, artboard: None }));
        let inner = masked(vec![guide]);
        assert_eq!(mask_objects(&inner), 2, "a group and a guide");
        let outer = masked(vec![inner]);
        assert_eq!(mask_objects(&outer), 4, "a group and a path, and the mask of that path");
    }

    /// The same commands under the limit give each path a mask with art of its own.
    #[test]
    fn copies_of_an_opacity_mask_under_the_limit_have_ids_of_their_own() {
        for k in 0..5 {
            let (mut s, layer, compound, paths) = masked_compound(3, 2);
            let art = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().extras().mask.as_ref().unwrap().art.id;
            let mask = art(&s, compound);
            let (command, p) = commands_that_copy_masks(layer, compound, &paths)[k].clone();
            let out = s.execute(command, &p).unwrap();
            let given: Vec<NodeId> = match out["ids"].as_array().filter(|_| p["copy"] == true) {
                Some(ids) => ids.iter().map(|id| NodeId(id.as_u64().unwrap())).collect(),
                None => paths,
            };
            assert_eq!(given.len(), 3, "{command} {k}");
            let masks: BTreeSet<NodeId> = given.iter().map(|id| art(&s, *id)).collect();
            assert_eq!(masks.len(), 3, "{command} {k}");
            let released = command == "object.compoundPath.release";
            assert_eq!(MASKS_COPIED.get(), if released { 2 } else { 3 }, "{command} {k}");
            assert_eq!(masks.contains(&mask), released, "{command} {k}: only Release gives the mask itself to a path");
        }
    }

    /// Finding out whether the Layers panel offers Merge Selected and Collect in New Layer copies no
    /// opacity mask. Neither is offered when the copies would be over the limit.
    #[test]
    fn the_layers_panel_copies_no_opacity_mask_to_enable_its_commands() {
        for (count, art, offered) in [(3, 2, true), (251, 1000, false)] {
            let (s, layer, compound, paths) = masked_compound(count, art);
            let st = s.doc().unwrap();
            let rows: Vec<NodeId> = paths.iter().copied().chain([layer]).collect();
            assert_eq!(rows_taken(&st.doc, &rows).merge, offered, "{count} paths");
            assert_eq!(can_collect_in_new(st, &paths), offered, "{count} paths");
            assert_eq!(MASKS_COPIED.get(), 0, "{count} paths");
            assert!(st.doc.node(compound).unwrap().extras().mask.is_some(), "{count} paths");
        }
    }

    /// Release Compound Path on one path of many subpaths counts the copies of its opacity mask too.
    #[test]
    fn a_path_of_many_subpaths_with_a_large_opacity_mask_is_not_released() {
        let (mut s, _, compound, _) = masked_compound(1, 1000);
        let path = s
            .edit("Path", |d, _| {
                let mask = d.node(compound).and_then(|n| n.extras().mask.clone());
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
                let subpaths = square.subpaths.iter().cycle().take(252).cloned().collect();
                let n = Node::path(d.alloc_id(), PathData::new(subpaths), Appearance::default()).with_mask(mask);
                let id = n.id;
                d.insert(d.parent_of(compound), 0, n)?;
                d.remove(compound)?;
                Ok(id)
            })
            .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let error = s.execute("object.compoundPath.release", &json!({"ids": [path.0]})).unwrap_err().to_string();
        assert!(error.contains("would hold too many objects"), "{error}");
        assert_eq!(s.doc().unwrap().doc, before);
    }

    /// Copy `paths`, some of the paths of a compound path, to the clipboard.
    fn copy_paths(s: &mut Session, paths: &[NodeId]) {
        s.execute("select.set", &json!({"ids": paths.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        assert_eq!(s.clipboard.nodes.len(), paths.len());
    }

    /// Cutting paths that share a mask over the copy limit leaves the document, selection,
    /// undo history and clipboard as they were.
    #[test]
    fn a_cut_of_paths_that_share_a_large_opacity_mask_is_refused() {
        let (mut s, _, compound, paths) = masked_compound(253, 1000);
        copy_paths(&mut s, &[compound]);
        s.execute("select.set", &json!({"ids": &paths[..252]})).unwrap();
        let st = s.doc().unwrap();
        let before = st.doc.clone();
        let selection = st.selection.clone();
        let steps = st.history.undo.len();
        let clip = s.clipboard.clone();

        let error = s.execute("edit.cut", &json!({})).unwrap_err().to_string();
        assert!(error.contains("would hold too many objects (at most 250000)"), "{error}");
        let st = s.doc().unwrap();
        assert_eq!(st.doc, before);
        assert_eq!(st.selection, selection);
        assert_eq!(st.history.undo.len(), steps);
        assert_eq!(s.clipboard, clip);
    }

    /// Make the first object in the opacity mask of `compound` measured type in the default font → the
    /// font's family and style.
    fn put_type_in_mask(d: &mut Document, compound: NodeId) -> (String, String) {
        let style = vectorcraft_doc::CharStyle::default();
        let font = (style.font_family.clone(), style.font_style.clone());
        let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "Mask", style);
        text.cached_bounds = Some(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
        let mask = d.node_mut(compound).unwrap().extras_if_any().and_then(|e| e.mask.as_mut()).unwrap();
        let child = &mut Arc::make_mut(&mut mask.art).children_mut().unwrap()[0];
        *child = Arc::new(Node::new(child.id, NodeKind::Text(Box::new(text))));
        font
    }

    /// The clipboard of `s` is over the limit and its objects share the art of one opacity mask.
    fn assert_shares_one_large_mask(s: &Session) {
        assert!(s.clipboard.check_mask_copies(1).is_err());
        let art = &s.clipboard.nodes[0].extras().mask.as_ref().unwrap().art;
        for node in &s.clipboard.nodes[1..] {
            assert!(Arc::ptr_eq(art, &node.extras().mask.as_ref().unwrap().art));
        }
    }

    /// Copying paths keeps their large opacity mask shared even when it contains text with
    /// an unresolved font.
    #[test]
    fn copied_paths_with_unresolved_fonts_keep_sharing_a_large_opacity_mask() {
        let (mut s, _, compound, paths) = masked_compound(253, 1000);
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let font = put_type_in_mask(d, compound);
        d.unresolved_fonts.insert(font);

        DOCUMENTS_MADE.set(0);
        copy_paths(&mut s, &paths[..252]);
        assert_shares_one_large_mask(&s);
        let document = s.doc().unwrap().uid;
        assert_eq!(s.drag_clip(document, &paths[..252]).unwrap().nodes.len(), 252);
        assert_eq!(DOCUMENTS_MADE.get(), 0);
    }

    /// A change of the fonts counts a clipboard over the limit as measured without copying its opacity
    /// mask, type in the mask or not. The copied type loses its measurements, those of the fonts before.
    #[test]
    fn a_change_of_the_fonts_keeps_a_large_opacity_mask_on_the_clipboard_shared() {
        if !crate::tests::in_own_process("cmd::object::compound::tests::a_change_of_the_fonts_keeps_a_large_opacity_mask_on_the_clipboard_shared") {
            return;
        }
        for with_type in [false, true] {
            let (mut s, _, compound, paths) = masked_compound(253, 1000);
            if with_type {
                put_type_in_mask(Arc::make_mut(&mut s.doc_mut().unwrap().doc), compound);
            }
            let text = s.execute("text.create", &json!({"x": 10, "y": 60, "text": "Word", "size": 12})).unwrap()["id"].as_u64().unwrap();
            let copied: Vec<NodeId> = paths[..252].iter().copied().chain([NodeId(text)]).collect();
            copy_paths(&mut s, &copied);
            let bounds = |s: &Session| {
                let texts = s.clipboard.nodes.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.cached_bounds) } else { None });
                texts.collect::<Vec<_>>()
            };
            assert!(matches!(bounds(&s)[..], [Some(_)]), "setup: the copied type is measured");
            let measured = s.clipboard.type_measured.get();
            DOCUMENTS_MADE.set(0);
            crate::cmd::fonts::fonts_changed();
            s.poll_fonts();
            assert_eq!(DOCUMENTS_MADE.get(), 0, "type: {with_type}");
            assert_ne!(s.clipboard.type_measured.get(), measured, "type: {with_type}");
            assert_eq!(bounds(&s), [None], "type: {with_type}");
            s.clipboard.nodes.retain(|n| !matches!(n.kind, NodeKind::Text(_)));
            assert_shares_one_large_mask(&s);
        }
    }

    /// Copy of paths whose copies of an opacity mask would be over the limit makes no format of them,
    /// and says so. The commands that give one are errors. No document that holds the copies is made.
    #[test]
    fn no_clipboard_format_copies_a_large_shared_opacity_mask() {
        use crate::cmd::clipboard::{AICB, EMF, PDF, PNG, SVG, TEXT};
        let (mut s, _, _, paths) = masked_compound(253, 1000);
        DOCUMENTS_MADE.set(0);
        copy_paths(&mut s, &paths[..252]);
        for command in ["clipboard.exportSvg", "clipboard.exportPng", "clipboard.exportPdf"] {
            let error = s.execute(command, &json!({})).unwrap_err().to_string();
            assert!(error.contains("would hold too many objects (at most 250000)"), "{command}: {error}");
        }
        s.clipboard_metafile = true;
        assert_eq!(s.execute("clipboard.flavours", &json!({})).unwrap()["flavours"], json!([]));
        assert!(s.clipboard_svg_refused());
        let clip = &s.clipboard;
        assert_eq!(clip.svg(), None);
        assert_eq!(clip.quick_svg(), None);
        assert!(clip.svg_with_warnings().is_err());
        assert_eq!(clip.to_private_bounded(usize::MAX), None);
        #[cfg(feature = "craft-objects")]
        assert_eq!(clip.to_objects_bundle(), None);
        for mime in [SVG, PDF, AICB, EMF, PNG, TEXT] {
            assert_eq!(clip.flavour_data(mime, || clip.copy_svg()).data, None, "{mime}");
        }
        let note = clip.mask_note().unwrap();
        assert_eq!(clip.private_or_note(usize::MAX).as_ref(), Err(&note));
        #[cfg(feature = "craft-objects")]
        assert_eq!(clip.objects_bundle_or_note(usize::MAX).as_ref(), Err(&note));
        assert_eq!(clip.copy_note(), Some(note));
        assert_eq!(DOCUMENTS_MADE.get(), 0);

        copy_paths(&mut s, &paths[..3]);
        assert_eq!(s.clipboard.shared_mask_objects, 2000);
        assert_eq!(s.clipboard.mask_note(), None);
        assert!(s.clipboard.svg().is_some());
        assert!(s.clipboard.to_private_bounded(usize::MAX).is_some());
        assert_ne!(DOCUMENTS_MADE.get(), 0);
    }

    /// Add `count` paths that share the opacity mask of the first object in the first layer, as the
    /// pieces of a cut path do → their ids.
    fn add_paths_with_the_first_mask(s: &mut Session, count: usize) -> Vec<u64> {
        s.edit("Paths", |d, _| {
            let layer = d.layers[0].id;
            let mask = d.layers[0].children().unwrap()[0].extras().mask.clone();
            assert!(mask.is_some());
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
            let mut ids = vec![];
            for _ in 0..count {
                let n = Node::path(d.alloc_id(), square.clone(), Appearance::default()).with_mask(mask.clone());
                ids.push(d.insert(Some(layer), usize::MAX, n)?.0);
            }
            Ok(ids)
        })
        .unwrap()
    }

    /// A library graphic keeps a mask for each object, so Add to Library and the save of an edited
    /// graphic are errors over the limit, and the library stays as it was.
    #[test]
    fn a_library_graphic_does_not_copy_a_large_shared_opacity_mask() {
        let (mut s, ..) = masked_compound(1, 1000);
        let ids = add_paths_with_the_first_mask(&mut s, 252);
        DOCUMENTS_MADE.set(0);
        let error = s.execute("library.add", &json!({"kind": "graphic", "ids": ids})).unwrap_err().to_string();
        assert!(error.contains("would hold too many objects (at most 250000)"), "{error}");
        assert_eq!(DOCUMENTS_MADE.get(), 0);
        assert!(s.libraries.current().is_none(), "no library is made for it");

        let added = s.execute("library.add", &json!({"kind": "graphic", "ids": [ids[0]]})).unwrap();
        s.execute("library.editGraphic", &json!({"item": added["id"]})).unwrap();
        // Finding the font of the type in the mask copies no mask either.
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let first = d.layers[0].children().unwrap()[0].id;
        let font = put_type_in_mask(d, first);
        d.unresolved_fonts.insert(font);
        add_paths_with_the_first_mask(&mut s, 251);
        DOCUMENTS_MADE.set(0);
        let error = s.execute("document.save", &json!({})).unwrap_err().to_string();
        assert!(error.contains("would hold too many objects (at most 250000)"), "{error}");
        assert_eq!(DOCUMENTS_MADE.get(), 0);
    }

    /// Run the commands `refused`, which the limit on copies stops: each leaves the document and the undo
    /// steps as they were, and none makes a document of copies.
    fn assert_refused(s: &mut Session, refused: &[(&str, Value)]) {
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        DOCUMENTS_MADE.set(0);
        for (command, p) in refused {
            let error = s.execute(command, p).unwrap_err().to_string();
            assert!(error.contains("would hold too many objects (at most 250000)"), "{command}: {error}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
        }
        assert_eq!(DOCUMENTS_MADE.get(), 0);
    }

    /// Replace with Top Object counts the full size of each copy after the first, including its opacity mask.
    #[test]
    fn replace_with_top_object_is_refused_over_the_copy_limit() {
        // The compound path, its one path and the 1000 objects of its mask, 250 times after the first.
        let (mut s, layer, compound, _) = masked_compound(1, 1000);
        let others: Vec<u64> = s
            .edit("Paths", |d, _| {
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
                let mut ids = vec![];
                for _ in 0..251 {
                    let n = Node::path(d.alloc_id(), square.clone(), Appearance::default());
                    ids.push(d.insert(Some(layer), 0, n)?.0);
                }
                Ok(ids)
            })
            .unwrap();
        let select = |s: &mut Session, others: &[u64]| {
            let ids: Vec<u64> = others.iter().copied().chain([compound.0]).collect();
            s.execute("select.set", &json!({"ids": ids})).unwrap();
        };
        select(&mut s, &others);
        assert_refused(&mut s, &[("addon.arrange.replace", json!({})), ("addon.arrange.replace", json!({"keep": true}))]);

        select(&mut s, &others[..3]);
        let out = s.execute("addon.arrange.replace", &json!({})).unwrap();
        let arts: BTreeSet<NodeId> = mask_arts(&s, &out).into_iter().collect();
        assert_eq!(arts.len(), 3, "each copy has a mask of its own");
    }

    #[test]
    fn replace_with_top_object_combines_the_copy_and_shared_mask_counts() {
        let (mut s, _, compound, _) = masked_compound(1, 1000);
        let paths = add_paths_with_the_first_mask(&mut s, 202);
        s.execute("select.set", &json!({"ids": &paths[1..]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [compound.0, paths[0], group]})).unwrap();

        // The first copy adds 200,000 mask objects and the second contains 201,202 objects.
        assert_refused(&mut s, &[("addon.arrange.replace", json!({}))]);
    }

    /// Release to Layers (Build) counts the copies it adds up in all its layers. Release to Layers
    /// (Sequence) moves the objects, whatever their number.
    #[test]
    fn release_to_layers_build_is_refused_over_the_copy_limit() {
        // 23 objects, each with a mask of 1000 objects, make 253 copies.
        let (mut s, layer, ..) = masked_compound(1, 1000);
        add_paths_with_the_first_mask(&mut s, 22);
        let build = json!({"id": layer.0, "build": true});
        assert_refused(&mut s, &[("layer.releaseToLayers", build), ("layer.releaseToLayersBuild", json!({"id": layer.0}))]);
        let held = |s: &Session| -> Vec<usize> {
            let layers = s.doc().unwrap().doc.node(layer).unwrap().children().unwrap();
            layers.iter().map(|l| l.children().unwrap().len()).collect()
        };
        s.execute("layer.releaseToLayers", &json!({"id": layer.0})).unwrap();
        assert_eq!(held(&s), [1; 23]);

        s.execute("edit.undo", &json!({})).unwrap();
        s.edit("Fewer Paths", |d, _| {
            let ids: Vec<NodeId> = d.node(layer).unwrap().children().unwrap().iter().skip(3).map(|n| n.id).collect();
            d.remove_many(&ids)?;
            Ok(())
        })
        .unwrap();
        s.execute("layer.releaseToLayersBuild", &json!({"id": layer.0})).unwrap();
        let mut built = held(&s);
        built.sort_unstable();
        assert_eq!(built, [1, 2, 3]);
    }

    /// Add pattern `Marks` and symbol `Mark`, the art of each `count` paths that share the opacity mask of
    /// the first object in the first layer, and to that layer a path painted with the pattern and an
    /// instance of the symbol → the ids of these two.
    fn add_definitions_with_the_first_mask(s: &mut Session, count: usize) -> [u64; 2] {
        s.edit("Definitions", |d, _| {
            let layer = d.layers[0].id;
            let mask = d.layers[0].children().unwrap()[0].extras().mask.clone();
            assert!(mask.is_some());
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
            let mut paths = || -> Vec<Arc<Node>> {
                (0..count).map(|_| Arc::new(Node::path(d.alloc_id(), square.clone(), Appearance::default()).with_mask(mask.clone()))).collect()
            };
            let (tile, children) = (paths(), paths());
            let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: false });
            d.patterns.push(vectorcraft_doc::PatternDef::new("Marks", tile));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: false });
            let paint = vectorcraft_doc::pattern::pattern_paint("Marks");
            let painted = Node::path(d.alloc_id(), square, Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0));
            let instance = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY };
            let instance = Node::new(d.alloc_id(), instance);
            Ok([d.insert(Some(layer), usize::MAX, painted)?.0, d.insert(Some(layer), usize::MAX, instance)?.0])
        })
        .unwrap()
    }

    /// Commands that copy the art of a pattern or a symbol, or put it in a library, count the opacity
    /// masks shared in that art.
    #[test]
    fn copies_of_definitions_that_share_a_large_opacity_mask_are_refused() {
        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 252);
        let commands = [
            ("object.pattern.edit", json!({"name": "Marks"})),
            ("pattern.placeArt", json!({"name": "Marks"})),
            ("library.add", json!({"kind": "fillPattern", "swatch": "Marks"})),
            ("symbol.edit", json!({"name": "Mark"})),
            ("symbol.duplicate", json!({"name": "Mark"})),
            ("symbol.saveLibrary", json!({"names": ["Mark"]})),
        ];
        assert_refused(&mut s, &commands);
        assert!(s.libraries.current().is_none(), "no library is made for the pattern");

        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 3);
        s.execute("symbol.duplicate", &json!({"name": "Mark"})).unwrap();
        let copy = s.doc().unwrap().doc.symbols.last().unwrap().art.clone();
        assert_eq!(copy.children().unwrap().len(), 3);
        assert_eq!(shared_mask_objects([&*copy]), 0, "each path of the copy has a mask of its own");
    }

    /// A recolor of an object painted with a pattern makes a new pattern, with a mask for each object of its
    /// tile. Over the limit neither the object nor the patterns change.
    #[test]
    fn a_recolor_of_a_pattern_that_shares_a_large_opacity_mask_is_refused() {
        let painted_with = |count: usize| {
            let (mut s, ..) = masked_compound(1, 1000);
            let [painted, _] = add_definitions_with_the_first_mask(&mut s, count);
            s.edit("Fill", |d, _| {
                let black = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
                for n in d.patterns.iter_mut().find(|p| p.name == "Marks").unwrap().art.iter_mut() {
                    Arc::make_mut(n).appearance = Appearance::basic(black.clone(), vectorcraft_color::Paint::None, 0.0).into();
                }
                Ok(())
            })
            .unwrap();
            (s, json!({"ids": [painted]}))
        };
        let (mut s, ids) = painted_with(252);
        assert_refused(&mut s, &[("edit.colors.invert", ids)]);

        let (mut s, ids) = painted_with(3);
        let had = s.doc().unwrap().doc.patterns.len();
        s.execute("edit.colors.invert", &ids).unwrap();
        let patterns = &s.doc().unwrap().doc.patterns;
        assert_eq!(patterns.len(), had + 1);
        let art = &patterns.last().unwrap().art;
        assert_eq!((art.len(), shared_mask_objects(art.iter().map(|n| &**n))), (3, 0), "each path has a mask of its own");
    }

    /// Save a Copy counts the masks shared by the art on the pattern's editing layer.
    #[test]
    fn a_copy_of_an_edited_pattern_that_shares_a_large_opacity_mask_is_not_saved() {
        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 1);
        s.execute("object.pattern.edit", &json!({"name": "Marks"})).unwrap();
        s.edit("Paths", |d, _| {
            let layer = d.pattern_edit.as_ref().unwrap().layer;
            let mask = d.layers[0].children().unwrap()[0].extras().mask.clone();
            assert!(mask.is_some());
            for _ in 0..252 {
                let n = Node::path(d.alloc_id(), PathData::default(), Appearance::default()).with_mask(mask.clone());
                d.insert(Some(layer), usize::MAX, n)?;
            }
            Ok(())
        })
        .unwrap();
        assert_refused(&mut s, &[("object.pattern.saveCopy", json!({}))]);
    }

    /// A brush library counts the masks shared in the pattern that the art of a brush is painted with.
    #[test]
    fn a_brush_painted_with_a_pattern_that_shares_a_large_opacity_mask_is_not_saved() {
        let (mut s, ..) = masked_compound(1, 1000);
        let [painted, _] = add_definitions_with_the_first_mask(&mut s, 252);
        s.execute("select.set", &json!({"ids": [painted]})).unwrap();
        let name = s.execute("brush.new", &json!({"type": "art"})).unwrap()["name"].clone();
        assert_refused(&mut s, &[("brush.saveLibrary", json!({"names": [name]}))]);
    }

    /// Type painted with a pattern counts the masks shared in the pattern when its look goes into a library
    /// and when its characters are pasted into another document.
    #[test]
    fn type_painted_with_a_pattern_that_shares_a_large_opacity_mask_is_refused() {
        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 252);
        let type_in = |s: &mut Session| s.execute("text.create", &json!({"x": 20, "y": 60, "text": "Marks"})).unwrap()["id"].as_u64().unwrap();
        let id = type_in(&mut s);
        s.edit("Paint", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(NodeId(id)).unwrap().kind else { panic!("not type") };
            for r in &mut t.runs {
                r.style.fill = vectorcraft_doc::pattern::pattern_paint("Marks");
            }
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        assert_refused(&mut s, &[("library.add", json!({"kind": "charStyle"}))]);
        assert!(s.libraries.current().is_none(), "no library is made for the style");

        let copied = crate::cmd::clipboard::Clipboard::of_type(s.doc().unwrap(), NodeId(id), Some(0..usize::MAX)).unwrap();
        s.clipboard = copied;
        assert_eq!(s.clipboard.shared_definition_masks, 251_000);
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let into = type_in(&mut s);
        assert_refused(&mut s, &[("text.paste", json!({"id": into, "start": 0, "end": 0}))]);
    }

    /// Art made into a pattern, a symbol or a brush gets a mask for each object, so it has the same limit.
    #[test]
    fn definitions_of_objects_that_share_a_large_opacity_mask_are_refused() {
        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 1);
        // The pattern commands read the unpainted rectangle at the back as the tile, which is not copied.
        let ids = add_paths_with_the_first_mask(&mut s, 253);
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let commands = [
            ("object.pattern.make", json!({})),
            ("object.pattern.replaceArt", json!({"name": "Marks"})),
            ("symbol.new", json!({})),
            ("symbol.new", json!({"keepArt": true})),
            ("symbol.update", json!({"name": "Mark"})),
            ("symbol.duplicateLinked", json!({})),
            ("brush.new", json!({"type": "art"})),
            ("brush.selectionArt", json!({})),
        ];
        assert_refused(&mut s, &commands);
    }

    /// A copy of an object whose pattern or symbol shares too large an opacity mask pastes back into its
    /// document, which has the pattern and the symbol. Another document would copy the masks, so the paste
    /// there is an error, and other apps get no format of it.
    #[test]
    fn a_copy_that_uses_definitions_with_a_large_shared_opacity_mask_stays_in_its_document() {
        for which in [0, 1] {
            let (mut s, ..) = masked_compound(1, 1000);
            let id = add_definitions_with_the_first_mask(&mut s, 252)[which];
            s.execute("select.set", &json!({"ids": [id]})).unwrap();
            DOCUMENTS_MADE.set(0);
            s.execute("edit.copy", &json!({})).unwrap();
            assert_eq!((s.clipboard.shared_mask_objects, s.clipboard.shared_definition_masks), (0, 251_000), "{which}");
            assert!(s.clipboard.mask_note().is_some(), "{which}");
            assert_eq!(s.clipboard.svg(), None, "{which}");
            assert_eq!(s.clipboard.to_private_bounded(usize::MAX), None, "{which}");
            assert_eq!(DOCUMENTS_MADE.get(), 0, "{which}");

            let definitions = |s: &Session| (s.doc().unwrap().doc.patterns.len(), s.doc().unwrap().doc.symbols.len());
            let had = definitions(&s);
            let out = s.execute("edit.paste", &json!({})).unwrap();
            assert_eq!(out["ids"].as_array().unwrap().len(), 1, "{which}");
            assert_eq!(definitions(&s), had, "{which}: the paste uses the definitions of the document");

            s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
            assert_refused(&mut s, &[("edit.paste", json!({})), ("clipboard.conflicts", json!({})), ("clipboard.profileMismatch", json!({}))]);
        }
    }

    /// A paste counts the masks shared by the objects and those shared in the definitions it adds together:
    /// each half is within the limit here. Back in the document that has the pattern and lost the small
    /// symbol, only the symbol counts.
    #[test]
    fn a_paste_counts_the_masks_of_the_objects_and_of_the_definitions_it_adds() {
        let (mut s, ..) = masked_compound(1, 1000);
        let [painted, _] = add_definitions_with_the_first_mask(&mut s, 200);
        let ids: Vec<u64> = add_paths_with_the_first_mask(&mut s, 100).into_iter().chain([painted]).collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        // The objects have 99 more copies of the one mask, and the pattern has 200.
        assert_eq!((s.clipboard.shared_mask_objects, s.clipboard.shared_definition_masks), (99_000, 200_000));
        let own = s.doc().unwrap();
        assert!(s.clipboard.check_paste_masks(own, 1).is_ok());
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        assert_refused(&mut s, &[("edit.paste", json!({}))]);

        let (mut s, ..) = masked_compound(1, 1000);
        let ids = add_definitions_with_the_first_mask(&mut s, 252);
        s.edit("Small Symbol", |d, _| {
            let art = Node::path(d.alloc_id(), PathData::default(), Appearance::default());
            d.symbols.iter_mut().find(|x| x.name == "Mark").unwrap().art = Arc::new(art);
            Ok(())
        })
        .unwrap();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        let mut st = crate::DocState::new((*s.doc().unwrap().doc).clone(), None);
        st.uid = s.doc().unwrap().uid;
        Arc::make_mut(&mut st.doc).symbols.clear();
        // For no copies of the objects, only the definitions count.
        s.clipboard.check_paste_masks(&st, 0).unwrap();
        Arc::make_mut(&mut st.doc).patterns.clear();
        assert!(s.clipboard.check_paste_masks(&st, 0).is_err());
    }

    /// Another document gets only the definitions that the pasted objects use there, so the masks shared in the
    /// others do not count. A paste that converts the colors copies the art of them all.
    #[test]
    fn a_paste_does_not_count_the_masks_of_definitions_it_leaves_behind() {
        let (mut s, ..) = masked_compound(1, 1000);
        let ids = add_definitions_with_the_first_mask(&mut s, 252);
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        let other = crate::DocState::new(Document::new(200.0, 100.0), None);
        assert!(s.clipboard.check_paste_masks(&other, 1).is_err(), "the objects use the pattern and the symbol");
        let mut unused = s.clipboard.clone();
        unused.nodes.clear();
        unused.check_paste_masks(&other, 1).expect("no object uses them");
        let inks = crate::DocState::new(Document::new_with_mode(200.0, 100.0, vectorcraft_doc::ColorMode::Cmyk), None);
        assert!(unused.check_paste_masks(&inks, 1).is_err(), "the paste converts RGB colors to CMYK");
        unused.source_profiles = Some([vectorcraft_color::cms::DISPLAY_P3.into(), vectorcraft_color::cms::FOGRA51_CMYK.into()]);
        assert!(unused.check_paste_masks(&other, 1).is_err(), "the paste converts the colors");
    }

    /// A paste that puts a pattern back in its document counts the mask that a pasted object and the
    /// pattern's one path share.
    #[test]
    fn a_pattern_put_back_by_a_paste_counts_the_mask_it_shares_with_the_objects() {
        let (mut s, ..) = masked_compound(1, MAX_COPIED_MASK_OBJECTS + 1);
        let [painted, _] = add_definitions_with_the_first_mask(&mut s, 1);
        let path = add_paths_with_the_first_mask(&mut s, 1)[0];
        s.execute("select.set", &json!({"ids": [painted, path]})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        assert_eq!((s.clipboard.shared_mask_objects, s.clipboard.shared_definition_masks), (0, MAX_COPIED_MASK_OBJECTS + 1));
        let mut st = crate::DocState::new((*s.doc().unwrap().doc).clone(), None);
        st.uid = s.doc().unwrap().uid;
        s.clipboard.check_paste_masks(&st, 1).unwrap();
        Arc::make_mut(&mut st.doc).patterns.clear();
        assert!(s.clipboard.check_paste_masks(&st, 1).is_err());
    }

    /// A copy read back from another app's clipboard gives each object a mask of its own, and still counts
    /// the masks that its pattern shared, in another document and in one that lost the pattern.
    #[test]
    fn a_copy_that_was_read_back_counts_the_masks_its_definitions_shared() {
        let (mut s, ..) = masked_compound(1, 10);
        let [painted, _] = add_definitions_with_the_first_mask(&mut s, 3);
        let ids: Vec<u64> = add_paths_with_the_first_mask(&mut s, 3).into_iter().chain([painted]).collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        assert_eq!((s.clipboard.shared_mask_objects, s.clipboard.shared_definition_masks), (20, 30));
        let bytes = s.clipboard.to_private_bounded(usize::MAX).unwrap();
        let mut read = crate::cmd::clipboard::Clipboard::from_private(&bytes).unwrap();
        assert_eq!((read.shared_mask_objects, read.shared_definition_masks), (20, 30));

        // The counts of larger masks.
        (read.shared_mask_objects, read.shared_definition_masks) = (100_000, 100_000);
        let d = (*s.doc().unwrap().doc).clone();
        assert!(read.check_paste_masks(s.doc().unwrap(), 2).is_ok(), "the document has the pattern");
        let mut st = crate::DocState::new(d, None);
        assert!(read.check_paste_masks(&st, 1).is_ok(), "another document");
        assert!(read.check_paste_masks(&st, 2).is_err(), "another document, on two artboards");
        st.uid = s.doc().unwrap().uid;
        Arc::make_mut(&mut st.doc).patterns.clear();
        assert!(read.check_paste_masks(&st, 1).is_ok(), "without the pattern");
        assert!(read.check_paste_masks(&st, 2).is_err(), "without the pattern, on two artboards");
    }

    /// A dynamic symbol whose instances have replacements gets no art whose masks its variants would copy
    /// past the limit.
    #[test]
    fn a_symbol_variant_does_not_copy_a_large_shared_opacity_mask() {
        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 252);
        let error = s
            .edit("Variant", |d, _| {
                let mark = d.symbols.iter_mut().find(|x| x.name == "Mark").unwrap();
                mark.dynamic = true;
                let star = vectorcraft_doc::Symbol { name: "Star".into(), art: mark.art.clone(), dynamic: false };
                d.symbols.push(star);
                let swaps = vec![vectorcraft_doc::SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [1.0, 1.0] }];
                d.set_symbol_variant("Star", Some(&vectorcraft_doc::SymbolVariant { of: "Mark".into(), swaps }));
                crate::cmd::brushsym::derive_variants(d, &mut crate::cmd::textwrap::WrapRefreshBudget::new())
            })
            .unwrap_err()
            .to_string();
        assert_eq!(error, check_mask_objects(usize::MAX).unwrap_err().to_string());
    }

    /// `pattern.addFromDocument` counts the masks shared in the pattern before it converts its colors.
    #[test]
    fn a_pattern_that_shares_a_large_opacity_mask_is_not_added_from_another_document() {
        let (mut s, ..) = masked_compound(1, 1000);
        add_definitions_with_the_first_mask(&mut s, 252);
        let source = s.doc().unwrap().uid;
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        assert_refused(&mut s, &[("pattern.addFromDocument", json!({"sourceDocument": source, "name": "Marks"}))]);
    }

    /// Under the limit, a paste into another document brings the pattern and the symbol.
    #[test]
    fn definitions_with_a_small_shared_opacity_mask_paste_into_another_document() {
        let (mut s, ..) = masked_compound(1, 1000);
        let ids = add_definitions_with_the_first_mask(&mut s, 3);
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        // The pattern and the symbol share the one mask, which six paths have.
        assert_eq!(s.clipboard.shared_definition_masks, 5000);
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("edit.paste", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.pattern("Marks").unwrap().art.len(), 3);
        assert_eq!(d.symbols.iter().find(|x| x.name == "Mark").unwrap().art.children().unwrap().len(), 3);
    }

    /// A change of the fonts measures the type in an opacity mask that objects share once, and they share
    /// the measured mask.
    #[test]
    fn a_change_of_the_fonts_keeps_an_opacity_mask_in_the_document_shared() {
        if !crate::tests::in_own_process("cmd::object::compound::tests::a_change_of_the_fonts_keeps_an_opacity_mask_in_the_document_shared") {
            return;
        }
        let (mut s, _, compound, _) = masked_compound(1, 3);
        put_type_in_mask(Arc::make_mut(&mut s.doc_mut().unwrap().doc), compound);
        add_paths_with_the_first_mask(&mut s, 3);
        let masks = |s: &Session| -> Vec<Arc<Node>> {
            let objects = s.doc().unwrap().doc.layers[0].children().unwrap();
            objects.iter().map(|n| n.extras().mask.as_ref().unwrap().art.clone()).collect()
        };
        let before = masks(&s);
        crate::cmd::fonts::fonts_changed();
        s.poll_fonts();
        let after = masks(&s);
        assert_eq!(after.len(), 4);
        assert_ne!(after[0], before[0], "the type in the mask is measured again");
        for art in &after[1..] {
            assert!(Arc::ptr_eq(art, &after[0]));
        }
    }

    /// The art of the opacity masks of the objects that a command's reply `out` names.
    fn mask_arts(s: &Session, out: &Value) -> Vec<NodeId> {
        let d = &s.doc().unwrap().doc;
        let ids = out["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap()));
        ids.map(|id| d.node(id).unwrap().extras().mask.as_ref().unwrap().art.id).collect()
    }

    /// A paste whose copies of a shared opacity mask would hold over 250,000 objects is an error that
    /// leaves the document, the undo steps and the clipboard as they were. The same paths copied with a
    /// smaller mask paste.
    #[test]
    fn pastes_of_paths_that_share_a_large_opacity_mask_are_refused() {
        let (mut s, _, compound, paths) = masked_compound(253, 1000);
        copy_paths(&mut s, &paths[..252]);
        assert_eq!(s.clipboard.shared_mask_objects, 251_000);
        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        let clip = s.clipboard.clone();
        for command in [
            "edit.paste",
            "edit.pasteInFront",
            "edit.pasteInBack",
            "edit.pasteInPlace",
            "edit.pasteOnAllArtboards",
            "edit.pasteWithoutFormatting",
            "clipboard.conflicts",
            "clipboard.profileMismatch",
        ] {
            let error = s.execute(command, &json!({})).unwrap_err().to_string();
            assert!(error.contains("would hold too many objects (at most 250000)"), "{command}: {error}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
            assert_eq!(s.clipboard, clip, "{command}");
        }

        s.edit("Smaller Mask", |d, _| {
            let art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![], clip: false });
            d.node_mut(compound).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        copy_paths(&mut s, &paths[..252]);
        let out = s.execute("edit.paste", &json!({})).unwrap();
        let arts: BTreeSet<NodeId> = mask_arts(&s, &out).into_iter().collect();
        assert_eq!(arts.len(), 252, "each pasted path has a mask of its own");
    }

    /// A paste on several artboards counts the masks of the copy on each. The same clipboard pastes on
    /// one artboard.
    #[test]
    fn a_paste_counts_the_shared_masks_on_every_artboard() {
        let (mut s, _, compound, paths) = masked_compound(27, 1000);
        s.edit("Artboards", |d, _| {
            let first = d.artboards[0].clone();
            for k in 1..=10 {
                crate::cmd::panelcmds::push_artboard_copy(d, &first, first.rect + craft_geom::Vec2::new(300.0 * f64::from(k), 0.0));
            }
            Ok(())
        })
        .unwrap();
        copy_paths(&mut s, &paths[..26]);
        assert!(s.clipboard.check_mask_copies(10).is_ok(), "250,000 objects are within the limit");
        let before = s.doc().unwrap().doc.clone();
        let boards: Vec<usize> = (0..11).collect();
        for (command, p) in [("edit.pasteOnAllArtboards", json!({})), ("edit.pasteInPlace", json!({"artboards": boards}))] {
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains("would hold too many objects"), "{command}: {error}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
        }

        let out = s.execute("edit.pasteInPlace", &json!({})).unwrap();
        let shared = s.doc().unwrap().doc.node(compound).unwrap().extras().mask.as_ref().unwrap().art.id;
        let arts: BTreeSet<NodeId> = mask_arts(&s, &out).into_iter().collect();
        assert_eq!(arts.len(), 26);
        assert!(!arts.contains(&shared), "the compound path keeps its mask to itself");
    }

    /// Only the copies after the first of a mask that objects share count: a compound path with a large
    /// mask pastes, and objects with masks of their own share none.
    #[test]
    fn a_mask_that_one_object_has_does_not_count_toward_the_limit() {
        let (mut s, _, compound, _) = masked_compound(300, 1000);
        copy_paths(&mut s, &[compound]);
        assert_eq!(s.clipboard.shared_mask_objects, 0);
        let out = s.execute("edit.paste", &json!({})).unwrap();
        let d = &s.doc().unwrap().doc;
        let pasted = d.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
        let copied = d.node(compound).unwrap();
        assert_eq!(shared_mask_objects([copied, pasted]), 0);
        assert_eq!(shared_mask_objects([copied, pasted, copied]), 1000);
    }

    /// Masks that share masks at every level are counted in one walk of each: 64 levels of two objects
    /// each reach the end of the range.
    #[test]
    fn nested_shared_masks_are_counted_without_walking_every_copy() {
        let object = |mask: Option<&Node>| {
            let path = Node::path(NodeId(1), PathData::default(), Appearance::default());
            path.with_mask(mask.map(|art| Box::new(vectorcraft_doc::OpacityMask::new(art.clone(), true))))
        };
        let twice = |n: Node| Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(n.clone()), Arc::new(n)], clip: false });
        let mut art = twice(object(None));
        assert_eq!(shared_mask_objects([&twice(object(Some(&art)))]), 3);
        for _ in 0..64 {
            art = twice(object(Some(&art)));
        }
        assert_eq!(shared_mask_objects([&art]), usize::MAX);
    }

    /// The count made at Copy stays with a clipboard whose colors are converted, which gives each object
    /// a mask of its own.
    #[test]
    fn a_clipboard_with_converted_colors_keeps_the_count_of_its_shared_masks() {
        let (mut s, _, _, paths) = masked_compound(4, 2);
        copy_paths(&mut s, &paths[..3]);
        assert_eq!(s.clipboard.shared_mask_objects, 4);
        assert_eq!(s.clipboard.with_colors(&|c| *c, &|c| *c, false).shared_mask_objects, 4);
    }

    /// Commands that copy objects of the document count the masks these objects share.
    #[test]
    fn copies_of_objects_that_share_a_large_opacity_mask_are_refused() {
        let (mut s, layer, compound, _) = masked_compound(1, 1000);
        let ids: Vec<u64> = s
            .edit("Paths", |d, _| {
                // Cut Artboard leaves the document an artboard.
                let first = d.artboards[0].clone();
                crate::cmd::panelcmds::push_artboard_copy(d, &first, first.rect + craft_geom::Vec2::new(300.0, 0.0));
                let mask = d.node(compound).and_then(|n| n.extras().mask.clone());
                let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 40.0));
                let mut ids = vec![];
                for _ in 0..252 {
                    let n = Node::path(d.alloc_id(), square.clone(), Appearance::default()).with_mask(mask.clone());
                    ids.push(d.insert(Some(layer), usize::MAX, n)?.0);
                }
                Ok(ids)
            })
            .unwrap();
        let d = &s.doc().unwrap().doc;
        let children: Vec<Arc<Node>> = ids[..3].iter().map(|id| Arc::new(d.node(NodeId(*id)).unwrap().clone())).collect();
        let art = Node::new(NodeId(1), NodeKind::Group { children, clip: false });
        let outer = Node::path(NodeId(2), PathData::default(), Appearance::default());
        let outer = outer.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true))));
        assert_eq!(shared_mask_objects([&outer]), 2000, "three paths in the mask art share a mask");

        // A Contour is made of the selection.
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let before = s.doc().unwrap().doc.clone();
        let source = s.doc().unwrap().uid;
        for (command, p) in [
            ("edit.duplicate", json!({"ids": ids})),
            ("object.transform", json!({"ids": ids, "matrix": [1, 0, 0, 1, 5, 0], "copy": true})),
            ("layer.duplicate", json!({"ids": ids})),
            ("layer.move", json!({"ids": ids, "target": layer.0, "place": "inside", "copy": true})),
            ("edit.dropSelection", json!({"ids": ids, "sourceDocument": source, "grab": [0, 0], "at": [5, 0]})),
            ("artboard.duplicate", json!({"index": 0, "art": true})),
            ("artboard.cut", json!({"index": 0, "art": true})),
            ("addon.contour.set", json!({"offset": 5})),
        ] {
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains("would hold too many objects"), "{command}: {error}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
        }
    }

    /// Duplicate Artboards and a move with a copy count the art of all their artboards together. One
    /// artboard whose art is within the limit is copied.
    #[test]
    fn artboard_copies_count_shared_masks_across_all_artboards() {
        let (mut s, layer, compound, _) = masked_compound(1, 1000);
        s.edit("Artboards and Paths", |d, _| {
            let first = d.artboards[0].clone();
            let offset = craft_geom::Vec2::new(300.0, 0.0);
            crate::cmd::panelcmds::push_artboard_copy(d, &first, first.rect + offset);
            let mask = d.node(compound).unwrap().extras().mask.clone();
            d.remove_many(&[compound])?;
            let rect = craft_geom::Rect::new(10.0, 10.0, 40.0, 40.0);
            for rect in [rect, rect + offset] {
                let square = craft_geom::shapes::rectangle(rect);
                for _ in 0..126 {
                    let n = Node::path(d.alloc_id(), square.clone(), Appearance::default()).with_mask(mask.clone());
                    d.insert(Some(layer), usize::MAX, n)?;
                }
            }
            Ok(())
        })
        .unwrap();

        let before = s.doc().unwrap().doc.clone();
        let steps = s.doc().unwrap().history.undo.len();
        for (command, p) in [
            ("artboard.duplicate", json!({"indices": [0, 1], "art": true})),
            ("artboard.move", json!({"indices": [0, 1], "dx": 0, "dy": 150, "moveArt": true, "copy": true})),
        ] {
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains("would hold too many objects"), "{command}: {error}");
            assert_eq!(s.doc().unwrap().doc, before, "{command}");
            assert_eq!(s.doc().unwrap().history.undo.len(), steps, "{command}");
        }

        let out = s.execute("artboard.duplicate", &json!({"index": 0, "art": true})).unwrap();
        assert_eq!(out["indices"].as_array().unwrap().len(), 1);
        assert_eq!(out["ids"].as_array().unwrap().len(), 126);
    }

    /// A row copied out of a compound path takes the compound path's mask, and its own is not copied
    /// first.
    #[test]
    fn a_copied_row_does_not_copy_the_mask_that_the_compound_path_replaces() {
        let (mut s, layer, _, paths) = masked_compound(2, 3);
        s.edit("Own Mask", |d, _| {
            let children = (0..99).map(|_| Arc::new(Node::path(d.alloc_id(), PathData::default(), Appearance::default()))).collect();
            let art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: false });
            d.node_mut(paths[0]).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        let next = s.doc().unwrap().doc.peek_next_id();
        let out = s.execute("layer.move", &json!({"ids": [paths[0].0], "target": layer.0, "place": "inside", "copy": true})).unwrap();
        let d = &s.doc().unwrap().doc;
        let copy = d.node(NodeId(out["ids"][0].as_u64().unwrap())).unwrap();
        assert_eq!(mask_objects(copy), 3, "the mask of the compound path");
        let ids_taken = d.peek_next_id() - next;
        assert!(ids_taken < 100, "{ids_taken} ids: the path's own mask has 100 objects");
        assert_eq!(mask_objects(d.node(paths[0]).unwrap()), 100, "the path in the compound path keeps its mask");
    }

    #[test]
    fn clipping_edit_expands_each_nearest_group_once() {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let mut shape = || Arc::new(Node::path(doc.alloc_id(), PathData::default(), Appearance::default()));
        let (inner_mask, inner_art, outer_mask, outer_art, outside) = (shape(), shape(), shape(), shape(), shape());
        let inner = doc.alloc_id();
        let outer = doc.alloc_id();
        let children = vec![
            outer_mask.clone(),
            Arc::new(Node::new(inner, NodeKind::Group { children: vec![inner_mask.clone(), inner_art.clone()], clip: true })),
            outer_art.clone(),
        ];
        doc.insert(Some(layer), 0, Node::new(outer, NodeKind::Group { children, clip: true })).unwrap();
        doc.insert(Some(layer), 1, (*outside).clone()).unwrap();

        // Revisit the inner group through both its mask and its group ID, with another group in between.
        let picked = [outside.id, inner_art.id, outer_art.id, inner_mask.id, outer, inner];
        assert_eq!(clip_edit_candidates(&doc, &picked, false).collect::<Vec<_>>(), [inner_art.id, inner, outer_art.id]);
        assert_eq!(clip_edit_candidates(&doc, &picked, true).collect::<Vec<_>>(), [inner_mask.id, outer_mask.id]);
        assert!(clip_edit_candidates(&doc, &[outside.id], false).next().is_none());
    }
}
