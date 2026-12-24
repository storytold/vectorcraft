//! Object → Text Wrap: area type flows around the wrap objects stacked above it in the same layer.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{PathData, shapes};

use super::{TextKind, TextObject, WrapShape};
use crate::{Document, Node, NodeId, NodeKind};

#[cfg(test)]
thread_local! {
    /// How many wrap outlines [`each_text`] has made on this thread (for tests).
    pub(super) static OUTLINES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many wrap shapes [`shapes_of`] has copied into text space on this thread (for tests).
    pub(super) static SHAPES_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many roots [`items_of`] has walked on this thread (for tests).
    pub(super) static ROOTS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Outline of a wrap object in document coordinates: its paths, or its bounds for other art.
fn outline(n: &Node, out: &mut PathData) {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => {
            out.subpaths.extend(path.subpaths.iter().filter(|sp| sp.closed || sp.anchors.len() > 2).cloned())
        }
        NodeKind::Compound { children, .. } | NodeKind::Group { children, clip: false } => {
            for c in children.iter().filter(|c| c.visible) {
                outline(c, out);
            }
        }
        // A clip group wraps by the objects in its clipping path that clip.
        NodeKind::Group { children, clip: true } => {
            for c in children.first().into_iter().flat_map(|c| c.clip_objects()) {
                clip_object_outline(c, out);
            }
        }
        _ => {
            if let Some(b) = n.geometric_bounds() {
                out.subpaths.extend(shapes::rectangle(b).subpaths);
            }
        }
    }
}

/// [`outline`] of an object in the clipping path of a clip group. A live object that clips only in
/// part ([`Node::clips_in_part`]) gives the box of what clips.
fn clip_object_outline(n: &Node, out: &mut PathData) {
    if !n.clips_in_part() {
        outline(n, out);
    } else if let Some(b) = n.clip_box(None) {
        out.subpaths.extend(shapes::rectangle(b).subpaths);
    }
}

/// Keep the contours of each group member together, so a member's holes remain holes
/// but overlapping members can be united before measuring the text's line bands. The members
/// of a clip group are the objects in its clipping path that clip.
fn member_outline(n: &Node, out: &mut PathData, ends: &mut Vec<usize>) {
    let push = |out: &mut PathData, ends: &mut Vec<usize>, n: &Node, outline: fn(&Node, &mut PathData)| {
        let start = out.subpaths.len();
        outline(n, out);
        if out.subpaths.len() > start {
            ends.push(out.subpaths.len());
        }
    };
    match &n.kind {
        NodeKind::Group { children, clip: false } => {
            for child in children.iter().filter(|child| child.visible) {
                member_outline(child, out, ends);
            }
        }
        NodeKind::Group { children, clip: true } => {
            for c in children.first().into_iter().flat_map(|c| c.clip_objects()) {
                if matches!(c.kind, NodeKind::Group { .. }) {
                    member_outline(c, out, ends);
                } else {
                    push(out, ends, c, clip_object_outline);
                }
            }
        }
        _ => push(out, ends, n, outline),
    }
}

/// The outline area type wraps around for wrap object `n`, in document coordinates, as
/// [`resolve_wrap`] makes it: a path's subpaths that are closed or have more than two anchors, those
/// of the shown members of a group or compound path, those of the objects in a clip group's clipping
/// path that clip ([`Node::clip_objects`]), and the bounds of other art. Empty when `n` has none.
pub fn wrap_outline(n: &Node) -> PathData {
    let mut pd = PathData::default();
    outline(n, &mut pd);
    pd
}

/// The members of the wrap shape [`resolve_wrap`] makes of wrap object `n`, bottom first, in document
/// coordinates: for a group, the outline of each object in it that has one ([`wrap_outline`]), at any
/// depth, and for a clip group those of the objects in its clipping path that clip. Type keeps out of
/// what any member covers, and a member's own holes stay open. Other objects make one member.
pub fn wrap_members(n: &Node) -> Vec<PathData> {
    let mut path = PathData::default();
    let mut ends = vec![];
    member_outline(n, &mut path, &mut ends);
    let mut subpaths = path.subpaths.into_iter();
    let mut start = 0;
    ends.into_iter()
        .map(|end| {
            let member = subpaths.by_ref().take(end - start).collect();
            start = end;
            PathData::new(member)
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Item<'a> {
    Wrap(&'a Node),
    Text(&'a Node),
}

/// The wrap objects and area text objects under `roots`, bottom first.
fn items_of<'a>(roots: impl IntoIterator<Item = &'a Node>) -> Vec<Item<'a>> {
    let mut items = vec![];
    for root in roots {
        #[cfg(test)]
        ROOTS_WALKED.with(|c| c.set(c.get() + 1));
        collect(root, &mut items);
    }
    items
}

fn collect<'a>(n: &'a Node, out: &mut Vec<Item<'a>>) {
    if !n.visible {
        return;
    }
    if n.extras().wrap.is_some() && !matches!(n.kind, NodeKind::Layer { .. }) {
        out.push(Item::Wrap(n));
        return;
    }
    match &n.kind {
        NodeKind::Text(t) if matches!(t.kind, TextKind::Area { .. }) => out.push(Item::Text(n)),
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            for c in children {
                collect(c, out);
            }
        }
        _ => {}
    }
}

/// The anchors and subpaths [`outline`] would collect for wrap object `n`, counted without copying
/// them.
fn outline_size(n: &Node) -> (usize, usize) {
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => path
            .subpaths
            .iter()
            .filter(|sp| sp.closed || sp.anchors.len() > 2)
            .fold((0usize, 0usize), |(a, s), sp| (a.saturating_add(sp.anchors.len()), s.saturating_add(1))),
        NodeKind::Compound { children, .. } | NodeKind::Group { children, clip: false } => children
            .iter()
            .filter(|c| c.visible)
            .map(|c| outline_size(c))
            .fold((0, 0), |(a, s), (ca, cs)| (a.saturating_add(ca), s.saturating_add(cs))),
        NodeKind::Group { children, clip: true } => children
            .first()
            .into_iter()
            .flat_map(|c| c.clip_objects())
            .map(|c| match c.clips_in_part() {
                // A rectangle of the box of what clips, as in [`clip_object_outline`].
                true => c.clip_box(None).map_or((0, 0), |_| (4, 1)),
                false => outline_size(c),
            })
            .fold((0, 0), |(a, s), (ca, cs)| (a.saturating_add(ca), s.saturating_add(cs))),
        // A rectangle of the object's bounds.
        _ => {
            if n.geometric_bounds().is_some() {
                (4, 1)
            } else {
                (0, 0)
            }
        }
    }
}

/// How much [`resolve_wrap`] would copy into the wrap shapes of every area text object in `doc`:
/// each wrap object's outline (its anchors, group member boundaries, plus one for the shape)
/// once for each area text object below it in its layer.
pub fn wrap_work(doc: &Document) -> usize {
    work(doc, false)
}

/// [`wrap_work`], with one more for each subpath of each outline, empty ones included.
pub fn wrap_copy_units(doc: &Document) -> usize {
    work(doc, true)
}

fn work(doc: &Document, count_subpaths: bool) -> usize {
    doc.layers.iter().map(|layer| stack_work([layer.as_ref()], count_subpaths, false)).fold(0, usize::saturating_add)
}

/// Count the outline allocations and per-frame copies made by [`resolve_symbol_wrap`].
pub fn symbol_wrap_copy_units(art: &Arc<Node>, group: bool) -> usize {
    stack_work(symbol_wrap_roots(art, group).iter().map(Arc::as_ref), true, true)
}

/// Count outline allocations and text-space copies for layers that [`resolve_wrap`] will reflow.
pub fn changed_wrap_copy_units(before: &Document, doc: &Document) -> usize {
    doc.layers
        .iter()
        .enumerate()
        .filter(|(index, layer)| !same_layer(before, *index, layer))
        .map(|(_, layer)| stack_work([layer.as_ref()], true, true))
        .fold(0, usize::saturating_add)
}

fn stack_work<'a>(roots: impl IntoIterator<Item = &'a Node>, count_subpaths: bool, count_outlines: bool) -> usize {
    items_work(&items_of(roots), count_subpaths, count_outlines)
}

fn items_work(items: &[Item<'_>], count_subpaths: bool, count_outlines: bool) -> usize {
    let Some(first_text) = items.iter().position(|item| matches!(item, Item::Text(_))) else { return 0 };
    let mut total = 0usize;
    let mut above = 0usize;
    for item in items[first_text..].iter().rev() {
        match item {
            Item::Wrap(n) => {
                let (anchors, subpaths) = outline_size(n);
                let units = anchors.saturating_add(if count_subpaths { subpaths } else { 0 }).saturating_add(1);
                // A group can store at most one member boundary per subpath.
                let units = units.saturating_add(if matches!(n.kind, NodeKind::Group { .. }) { subpaths } else { 0 });
                if count_outlines {
                    total = total.saturating_add(units);
                }
                if anchors > 0 {
                    above = above.saturating_add(units);
                }
            }
            Item::Text(_) => total = total.saturating_add(above),
        }
    }
    total
}

/// Each area text object of `layer`, from the top down, with the wrap objects above it in the
/// layer whose outlines aren't empty, topmost first, each with the shape its outline makes in
/// document coordinates. Each wrap object's outline is made once.
fn each_text<'a>(roots: impl IntoIterator<Item = &'a Node>, f: impl FnMut(&'a Node, &[(&'a Node, WrapShape)])) {
    each_text_in(&items_of(roots), f);
}

/// [`each_text`] over `items`, as [`items_of`] gives them.
fn each_text_in<'a>(items: &[Item<'a>], mut f: impl FnMut(&'a Node, &[(&'a Node, WrapShape)])) {
    let mut above: Vec<(&Node, WrapShape)> = vec![];
    // A wrap object below every area text object of the layer wraps none of them: its outline is
    // not made.
    let first_text = items.iter().position(|it| matches!(it, Item::Text(_)));
    for (i, it) in items.iter().enumerate().rev() {
        match it {
            Item::Wrap(_) if first_text.is_none_or(|t| i < t) => {}
            Item::Wrap(n) => {
                #[cfg(test)]
                OUTLINES_MADE.with(|c| c.set(c.get() + 1));
                let mut pd = PathData::default();
                let mut member_ends = Vec::new();
                if matches!(n.kind, NodeKind::Group { .. }) {
                    member_outline(n, &mut pd, &mut member_ends);
                    member_ends.pop();
                } else {
                    outline(n, &mut pd);
                }
                if !pd.is_empty() {
                    above.push((n, WrapShape { path: pd, member_ends, wrap: n.extras().wrap.unwrap_or_default() }));
                }
            }
            Item::Text(n) => f(n, &above),
        }
    }
}

/// The wrap shapes of text object `t` (text space) from `above`, the wrap objects above it as
/// [`each_text`] gives them: bottom first.
fn shapes_of(t: &TextObject, above: &[(&Node, WrapShape)]) -> Vec<WrapShape> {
    let inv = t.xf.inverse();
    above
        .iter()
        .rev()
        .map(|(_, s)| {
            #[cfg(test)]
            SHAPES_COPIED.with(|c| c.set(c.get() + 1));
            let mut path = s.path.clone();
            path.transform(inv);
            WrapShape { path, member_ends: s.member_ends.clone(), wrap: s.wrap }
        })
        .collect()
}

/// Each area text object on `doc`'s layers that [`resolve_wrap`] gives wrap shapes, with the wrap
/// objects whose outlines make them, bottom first, and those shapes (text space), as
/// [`resolve_wrap`] works them out. The copying is [`wrap_work`].
pub fn wrap_sources<'a>(doc: &'a Document, mut f: impl FnMut(&'a Node, Vec<&'a Node>, Vec<WrapShape>)) {
    for layer in &doc.layers {
        each_text([layer.as_ref()], |n, above| {
            if let NodeKind::Text(t) = &n.kind
                && !above.is_empty()
            {
                f(n, above.iter().rev().map(|(s, _)| *s).collect(), shapes_of(t, above));
            }
        });
    }
}

/// [`wrap_sources`] without the shapes: each area text object that gets wrap shapes, with the wrap
/// objects whose outlines make them, bottom first. No shape is copied into text space.
pub fn wrap_source_objects<'a>(doc: &'a Document, mut f: impl FnMut(&'a Node, Vec<&'a Node>)) {
    for layer in &doc.layers {
        each_text([layer.as_ref()], |n, above| {
            if matches!(n.kind, NodeKind::Text(_)) && !above.is_empty() {
                f(n, above.iter().rev().map(|(s, _)| *s).collect());
            }
        });
    }
}

fn same_layer(before: &Document, index: usize, layer: &Arc<Node>) -> bool {
    before.layers.get(index).is_some_and(|b| Arc::ptr_eq(b, layer)) || before.layers.iter().any(|b| b.id == layer.id && Arc::ptr_eq(b, layer))
}

/// Whether only artwork unrelated to a stored stack's wrap sources and area frames changed.
pub fn same_wrap_inputs(before: &[Arc<Node>], after: &[Arc<Node>]) -> bool {
    let inputs = |roots: &[Arc<Node>]| {
        let mut items = Vec::new();
        for root in roots {
            collect(root, &mut items);
        }
        items
            .into_iter()
            .map(|item| match item {
                Item::Wrap(node) => (true, std::ptr::from_ref(node)),
                Item::Text(node) => (false, std::ptr::from_ref(node)),
            })
            .collect::<Vec<_>>()
    };
    inputs(before) == inputs(after)
}

/// Resolve the wrap shapes (`TextObject::wrap`, text space) of each area text object from the
/// outlines of the wrap objects above it in its layer. With `before`, the layers it holds unchanged
/// are skipped; without it, every layer is resolved. Returns the area text objects whose shapes
/// changed, whose cached bounds are then out of date.
pub fn resolve_wrap(before: Option<&Document>, doc: &mut Document) -> Vec<NodeId> {
    let mut updates = Vec::new();
    for (index, layer) in doc.layers.iter().enumerate() {
        if !before.is_some_and(|before| same_layer(before, index, layer)) {
            collect_layer_updates(layer, &mut updates);
        }
    }
    apply_wrap_updates(doc, updates)
}

fn collect_layer_updates(layer: &Node, updates: &mut Vec<(NodeId, Vec<WrapShape>)>) {
    collect_item_updates(&items_of([layer]), updates);
}

fn collect_item_updates(items: &[Item<'_>], updates: &mut Vec<(NodeId, Vec<WrapShape>)>) {
    each_text_in(items, |node, above| {
        if let NodeKind::Text(text) = &node.kind {
            let shapes = shapes_of(text, above);
            if shapes != text.wrap {
                updates.push((node.id, shapes));
            }
        }
    });
}

fn apply_wrap_updates(doc: &mut Document, updates: Vec<(NodeId, Vec<WrapShape>)>) -> Vec<NodeId> {
    let mut changed = Vec::with_capacity(updates.len());
    for (id, shapes) in updates {
        if let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind) {
            text.wrap = shapes;
            changed.push(id);
        }
    }
    changed
}

struct ReleasedWrap {
    remaining: usize,
    frames: Vec<(NodeId, Vec<usize>)>,
}

fn same_wrap_source(before: &Node, after: &Node) -> bool {
    if std::ptr::eq(before, after) {
        return true;
    }
    // A path's wrap uses its own contours, independent of its appearance.
    before.id == after.id
        && before.extras().wrap == after.extras().wrap
        && matches!(
            (&before.kind, &after.kind),
            (NodeKind::Path { path: a, guide: false, .. }, NodeKind::Path { path: b, guide: false, .. }) if a == b
        )
}

/// Text content and its measured bounds do not affect the contours stored in text space.
fn same_wrap_frame(old: &Node, current: &Node) -> bool {
    std::ptr::eq(old, current)
        || (old.id == current.id && matches!((&old.kind, &current.kind), (NodeKind::Text(a), NodeKind::Text(b)) if a.xf == b.xf && a.wrap == b.wrap))
}

/// The cached shapes to remove when a full rebuild is too expensive.
/// `current` holds the changed layer's items, as [`items_of`] gives them.
fn released_wrap_frames(old_layer: &Node, current: &[Item<'_>], mut remaining: usize) -> Option<ReleasedWrap> {
    let mut updates = Vec::new();
    let old = items_of([old_layer]);
    let mut current = current.iter().copied().rev().peekable();
    let mut slots = 0;
    let mut removed = Vec::new();
    for item in old.into_iter().rev() {
        match item {
            Item::Wrap(source) => {
                let kept = matches!(current.peek(), Some(Item::Wrap(node)) if same_wrap_source(source, node));
                if kept {
                    current.next();
                }
                if outline_size(source).0 != 0 {
                    if !kept {
                        removed.push(slots);
                    }
                    slots += 1;
                }
            }
            Item::Text(frame) => {
                let Some(Item::Text(current)) = current.next() else { return None };
                if !same_wrap_frame(frame, current) {
                    return None;
                }
                let NodeKind::Text(text) = &frame.kind else { return None };
                if text.wrap.len() != slots {
                    return None;
                }
                if !removed.is_empty() {
                    remaining = remaining.checked_sub(slots)?;
                    // Obtaining the shared text node mutably clones its cached shapes.
                    // The anchors remain shared, but their chunk tables and the subpath lists are copied.
                    for shape in &text.wrap {
                        remaining = remaining.checked_sub(shape.path.subpaths.len())?;
                        remaining = remaining.checked_sub(shape.member_ends.len())?;
                        for subpath in &shape.path.subpaths {
                            remaining = remaining.checked_sub(subpath.anchors.chunk_allocations().count())?;
                        }
                    }
                    updates.push((frame.id, removed.clone()));
                }
            }
        }
    }
    if current.next().is_some() {
        return None;
    }
    Some(ReleasedWrap { remaining, frames: updates })
}

/// Reflow changed layers within one edit's shared work limit. A layer with the same wrap
/// inputs, or with only wrap sources removed, can keep matching cached shapes.
/// The document and work balance are updated only after every affected layer fits.
pub fn resolve_wrap_bounded(before: &Document, doc: &mut Document, work: &mut usize) -> Option<Vec<NodeId>> {
    let mut remaining = *work;
    let mut rebuild = Vec::new();
    let mut releases = Vec::new();
    let mut updates = Vec::new();
    for (index, layer) in doc.layers.iter().enumerate() {
        if same_layer(before, index, layer) {
            continue;
        }
        let items = items_of([layer.as_ref()]);
        // Without area type the layer has no wrap shapes to resolve.
        if !items.iter().any(|item| matches!(item, Item::Text(_))) {
            continue;
        }
        let units = items_work(&items, true, true);
        // No wrap object above area type: the shapes come from these items without a second
        // walk, and the items are not kept.
        if units == 0 {
            collect_item_updates(&items, &mut updates);
            continue;
        }
        let saved = units.checked_sub(1).and_then(|cheaper| {
            let old = before.layers.iter().find(|old| old.id == layer.id)?;
            let allowance = remaining.min(cheaper);
            let release = released_wrap_frames(old, &items, allowance)?;
            Some((allowance - release.remaining, release.frames))
        });
        if let Some((cost, frames)) = saved {
            remaining -= cost;
            releases.extend(frames);
        } else {
            remaining = remaining.checked_sub(units)?;
            rebuild.push(index);
        }
    }
    for index in rebuild {
        collect_layer_updates(&doc.layers[index], &mut updates);
    }
    *work = remaining;
    let mut changed = apply_wrap_updates(doc, updates);
    changed.extend(apply_cached_releases(doc, releases));
    Some(changed)
}

fn apply_cached_releases(doc: &mut Document, frames: Vec<(NodeId, Vec<usize>)>) -> Vec<NodeId> {
    let mut changed = Vec::with_capacity(frames.len());
    for (id, removed) in frames {
        if let Some(NodeKind::Text(text)) = doc.node_mut(id).map(|n| &mut n.kind) {
            // Resolved shapes are stored bottom first; the old stack scan was top first.
            let mut old_slot = text.wrap.len();
            let mut removed = removed.into_iter().rev().peekable();
            text.wrap.retain(|_| {
                old_slot -= 1;
                removed.next_if_eq(&old_slot).is_none()
            });
            changed.push(id);
        }
    }
    changed
}

fn symbol_wrap_roots(art: &Arc<Node>, group: bool) -> &[Arc<Node>] {
    if group { art.children().map_or(&[][..], Vec::as_slice) } else { std::slice::from_ref(art) }
}

/// Resolve Text Wrap in a symbol's own coordinate system. An editing layer for a group
/// holds its members directly, so use those members as the wrap stack in that case.
pub fn resolve_symbol_wrap(art: &Arc<Node>, group: bool, refresh: impl Fn(&mut TextObject)) -> Option<Arc<Node>> {
    fn apply(node: &Arc<Node>, updates: &mut HashMap<NodeId, Vec<WrapShape>>, refresh: &impl Fn(&mut TextObject)) -> Option<Arc<Node>> {
        if let Some(shapes) = updates.remove(&node.id)
            && matches!(node.kind, NodeKind::Text(_))
        {
            let mut copy = (**node).clone();
            if let NodeKind::Text(text) = &mut copy.kind {
                text.wrap = shapes;
                refresh(text);
            }
            return Some(Arc::new(copy));
        }
        let mut copy = None;
        for (i, child) in node.children().into_iter().flatten().enumerate() {
            if updates.is_empty() {
                break;
            }
            if let Some(child) = apply(child, updates, refresh)
                && let Some(children) = copy.get_or_insert_with(|| (**node).clone()).children_mut()
            {
                children[i] = child;
            }
        }
        copy.map(Arc::new)
    }

    let roots = symbol_wrap_roots(art, group);
    let mut updates = HashMap::new();
    each_text(roots.iter().map(Arc::as_ref), |n, above| {
        if let NodeKind::Text(t) = &n.kind {
            let shapes = shapes_of(t, above);
            if shapes != t.wrap {
                updates.insert(n.id, shapes);
            }
        }
    });
    if updates.is_empty() { None } else { apply(art, &mut updates, &refresh) }
}
