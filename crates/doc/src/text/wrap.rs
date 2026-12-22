//! Object → Text Wrap: area type flows around the wrap objects stacked above it in the same layer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft_geom::{FillRule, PathData, Rect, shapes, union_opt};

use super::{TextKind, TextObject, WrapShape};
use crate::{Document, Node, NodeId, NodeKind};

#[cfg(test)]
thread_local! {
    /// How many overlaps [`overlap`] has measured on this thread (for tests).
    pub(super) static OVERLAPS_MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many wrap outlines [`each_text`] has made on this thread (for tests).
    pub(super) static OUTLINES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many wrap shapes [`shapes_of`] has copied into text space on this thread (for tests).
    pub(super) static SHAPES_COPIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many roots [`items_of`] has walked on this thread (for tests).
    pub(super) static ROOTS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The clipping path of a clip group with `children` when it clips to where its visible members
/// overlap ([`crate::NodeExtras::clip_intersect`]). A nested clip group is asked for its own
/// clipping path.
fn overlapping(children: &[Arc<Node>]) -> Option<&Arc<Node>> {
    children.first().filter(|clip| matches!(clip.kind, NodeKind::Group { clip: false, .. }) && clip.extras().clip_intersect)
}

/// The most anchors the members of a clipping path hold together for [`overlap_area`] to intersect
/// them. The pairs of segments that can cross grow with the square of their number, so with this
/// limit the work on all the clip groups of a document grows with its anchors.
pub(super) const MAX_OVERLAP_ANCHORS: usize = 4096;

/// The box of an object that clips and how many anchors its shape has, measured without copying the
/// shape: those of a path or of every path of a compound path, and the four corners of the frame or
/// bounds of any other object.
fn overlap_measure(n: &Node) -> (Option<Rect>, usize) {
    match &n.kind {
        NodeKind::Path { path, .. } => (path.bounds(), path.anchor_count()),
        NodeKind::Compound { children, .. } => children
            .iter()
            .filter_map(|c| c.path_data())
            .fold((None, 0usize), |(bounds, anchors), path| (union_opt(bounds, path.bounds()), anchors.saturating_add(path.anchor_count()))),
        _ => (n.geometric_bounds(), 4),
    }
}

/// The area that every visible member of `clip` covers, in document coordinates, as contours that
/// do not cross. A member covers the union of the objects in it that clip: a path or compound path
/// by its shape, an image or placed document by its frame and any other object by its geometric
/// bounds. Live effects are left out, as they are for a wrap object that is a path. The area is
/// empty when no member is visible or the members share none, as the clip group then hides its art.
/// It is the box that the members' boxes share when the members are too complex to intersect
/// ([`MAX_OVERLAP_ANCHORS`]), for Invert Wrap too.
fn overlap_area(clip: &Node) -> PathData {
    let mut shared: Option<Rect> = None;
    let mut anchors = 0usize;
    // The objects of each member that clip.
    let mut sources = vec![];
    for member in clip.children().into_iter().flatten().filter(|c| c.visible) {
        let objects = member.clip_sources().unwrap_or_else(|| if member.has_clip_shapes() { vec![member] } else { vec![] });
        let mut bounds = None;
        for n in &objects {
            let (b, a) = overlap_measure(n);
            bounds = union_opt(bounds, b);
            anchors = anchors.saturating_add(a);
        }
        let Some(b) = bounds.map(|b| shared.map_or(b, |s| s.intersect(b))).filter(|b| b.width() > 0.0 && b.height() > 0.0) else {
            return PathData::default();
        };
        shared = Some(b);
        sources.push(objects);
    }
    let Some(shared) = shared else { return PathData::default() };
    if anchors > MAX_OVERLAP_ANCHORS {
        return shapes::rectangle(shared);
    }
    // The shapes of every member, each with the place of its member, member by member.
    let (mut filled, mut owners): (Vec<(PathData, FillRule)>, Vec<usize>) = (vec![], vec![]);
    let members = sources.len();
    for (member, objects) in sources.into_iter().enumerate() {
        for n in objects {
            let own = match &n.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::PlacedDocument(_) => {
                    n.clip_shapes(None).iter().map(|(path, rule)| (PathData::from_bezpath(path), *rule)).collect()
                }
                _ => n.geometric_bounds().map(|b| (shapes::rectangle(b), FillRule::NonZero)).into_iter().collect::<Vec<_>>(),
            };
            owners.resize(owners.len() + own.len(), member);
            filled.extend(own);
        }
    }
    let paths: Vec<_> = filled.iter().map(|(path, rule)| (path, *rule)).collect();
    // The places of a member's shapes are next to one another, and the shapes a point is inside
    // are listed in ascending order.
    let covered = |inside: &[usize]| inside.chunk_by(|a, b| owners.get(*a) == owners.get(*b)).count() == members;
    craft_pathops::try_boolean_n(&paths, covered).unwrap_or_else(|_| shapes::rectangle(shared))
}

/// The [`overlap_area`] of a clipping path. While the weak pointer is held, nothing else can be at
/// the object's address, and the object can't be changed in place (`Arc::get_mut` refuses it and
/// `Arc::make_mut` moves it), so a changed clipping path no longer matches.
struct KeptOverlap {
    clip: Weak<Node>,
    /// What the bounds of envelopes that hold type depend on outside the clipping path.
    inputs: Option<u64>,
    area: Rc<PathData>,
}

/// The most overlaps [`overlap`] keeps on one thread, and the most anchors they add up to.
const OVERLAPS_KEPT: usize = 256;
const OVERLAP_ANCHORS_KEPT: usize = 1 << 20;

thread_local! {
    /// The overlaps [`overlap`] keeps, the latest first.
    static OVERLAPS: RefCell<Vec<KeptOverlap>> = const { RefCell::new(Vec::new()) };
}

/// The [`overlap_area`] of `clip`. Every edit of a layer counts and outlines its wrap objects again,
/// so the area is kept until `clip` changes.
fn overlap(clip: &Arc<Node>) -> Rc<PathData> {
    let inputs = crate::live::type_ink_inputs();
    let kept = OVERLAPS.with_borrow_mut(|kept| {
        let i = kept.iter().position(|e| e.inputs == inputs && std::ptr::eq(e.clip.as_ptr(), Arc::as_ptr(clip)))?;
        kept.get_mut(..=i)?.rotate_right(1);
        kept.first().map(|e| e.area.clone())
    });
    if let Some(area) = kept {
        return area;
    }
    #[cfg(test)]
    OVERLAPS_MEASURED.with(|c| c.set(c.get() + 1));
    let area = Rc::new(overlap_area(clip));
    if area.anchor_count() <= OVERLAP_ANCHORS_KEPT {
        OVERLAPS.with_borrow_mut(|kept| {
            kept.insert(0, KeptOverlap { clip: Arc::downgrade(clip), inputs, area: area.clone() });
            kept.truncate(OVERLAPS_KEPT);
            let mut anchors = 0usize;
            kept.retain(|e| {
                anchors = anchors.saturating_add(e.area.anchor_count());
                anchors <= OVERLAP_ANCHORS_KEPT && e.clip.strong_count() > 0
            });
        });
    }
    area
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
        // A clip group wraps by the objects in its clipping path that clip, or by the area where the
        // members of its clipping path overlap when it clips to that.
        NodeKind::Group { children, clip: true } => match overlapping(children) {
            Some(clip) => out.subpaths.extend(overlap(clip).subpaths.iter().cloned()),
            None => {
                for c in children.first().into_iter().flat_map(|c| c.clip_objects()) {
                    outline(c, out);
                }
            }
        },
        _ => {
            if let Some(b) = n.geometric_bounds() {
                out.subpaths.extend(shapes::rectangle(b).subpaths);
            }
        }
    }
}

/// Keep the contours of each group member together, so a member's holes remain holes
/// but overlapping members can be united before measuring the text's line bands. The members
/// of a clip group are the objects in its clipping path that clip. The area where they overlap is
/// one member when it clips to that.
fn member_outline(n: &Node, out: &mut PathData, ends: &mut Vec<usize>) {
    match &n.kind {
        NodeKind::Group { children, clip: false } => {
            for child in children.iter().filter(|child| child.visible) {
                member_outline(child, out, ends);
            }
        }
        NodeKind::Group { children, clip: true } if overlapping(children).is_none() => {
            for c in children.first().into_iter().flat_map(|c| c.clip_objects()) {
                member_outline(c, out, ends);
            }
        }
        _ => {
            let start = out.subpaths.len();
            outline(n, out);
            if out.subpaths.len() > start {
                ends.push(out.subpaths.len());
            }
        }
    }
}

/// The outline area type wraps around for wrap object `n`, in document coordinates, as
/// [`resolve_wrap`] makes it: a path's subpaths that are closed or have more than two anchors, those
/// of the shown members of a group or compound path, those of the objects in a clip group's clipping
/// path that clip ([`Node::clip_objects`]), the area where the members of that clipping path overlap
/// when it clips to that ([`Node::clips_by_overlap`]), and the bounds of other art. Empty when `n`
/// has none.
pub fn wrap_outline(n: &Node) -> PathData {
    let mut pd = PathData::default();
    outline(n, &mut pd);
    pd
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
        NodeKind::Group { children, clip: true } => match overlapping(children) {
            Some(clip) => {
                let area = overlap(clip);
                (area.anchor_count(), area.subpaths.len())
            }
            None => children
                .first()
                .into_iter()
                .flat_map(|c| c.clip_objects())
                .map(|c| outline_size(c))
                .fold((0, 0), |(a, s), (ca, cs)| (a.saturating_add(ca), s.saturating_add(cs))),
        },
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

/// Whether any of the wrap objects in `ids` has area type below it in its layer, regardless of its outline.
pub fn has_area_type_below(doc: &Document, ids: &[NodeId]) -> bool {
    doc.layers.iter().any(|layer| {
        let mut text_below = false;
        for item in items_of([layer.as_ref()]) {
            match item {
                Item::Text(_) => text_below = true,
                Item::Wrap(n) if text_below && ids.contains(&n.id) => return true,
                _ => {}
            }
        }
        false
    })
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
