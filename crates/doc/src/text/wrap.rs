//! Object → Text Wrap: area type flows around the wrap objects stacked above it in the same layer. A
//! group with wrap options is one wrap object for the type below it. Type in the group flows around the
//! wrap objects above it in the group and above the group.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft_geom::{FillRule, PathData, Rect, shapes, union_opt};

use super::{TextKind, TextObject, WrapShape};
use crate::hit::LIVE_KEPT_SIZE;
use crate::node::ClipArea;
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

/// The clipping path of a clip group with `children` when it, or a group in it, clips to where its
/// visible members overlap ([`Node::holds_clip_overlap`]). A nested clip group is asked for its own
/// clipping path.
fn overlapping(children: &[Arc<Node>]) -> Option<&Arc<Node>> {
    let (clip, _) = crate::split_clipping_path(children)?;
    (!matches!(clip.kind, NodeKind::Group { clip: true, .. }) && clip.holds_clip_overlap()).then_some(clip)
}

/// What text wraps around in a clipping path ([`clip_items`]).
enum ClipItem<'a> {
    /// A plain group that clips to where its visible members overlap
    /// ([`crate::NodeExtras::clip_intersect`]).
    Overlap(&'a Arc<Node>),
    /// Another object that clips ([`Node::clip_objects`]).
    Object(&'a Arc<Node>),
}

/// The objects that text wraps around for a clip group with the clipping path `clip`: those in it that
/// clip, with each group that clips to where its members overlap as one.
fn clip_items(clip: &Arc<Node>) -> Vec<ClipItem<'_>> {
    fn push<'a>(n: &'a Arc<Node>, out: &mut Vec<ClipItem<'a>>) {
        if matches!(n.kind, NodeKind::Group { clip: true, .. }) || !n.holds_clip_overlap() {
            out.extend(n.clip_objects().into_iter().map(ClipItem::Object));
        } else if n.clips_by_overlap() {
            out.push(ClipItem::Overlap(n));
        } else {
            n.clip_members().for_each(|c| push(c, out));
        }
    }
    let mut out = vec![];
    push(clip, &mut out);
    out
}

/// The most wrap work ([`wrap_copy_units`], [`wrap_work`]) that one document, or one edit of it, is
/// resolved with. A count past it is refused whatever its size, so counting stops measuring overlaps
/// there.
pub const MAX_WRAP_WORK: usize = 2_000_000;

/// The most [`wrap_outline_units`] of art that takes the text wrap options of the object it replaces
/// ([`Node::take_text_wrap`]). Each area type object below copies the outline, so this leaves
/// [`MAX_WRAP_WORK`] room for more than 90 of them. It is a limit of VectorCraft's own.
pub const MAX_TAKEN_WRAP: usize = 20_000;

/// The most anchors the members of a clipping path hold together for [`overlap_area`] to intersect
/// them, and the most anchors that the area where they overlap can have.
pub(super) const MAX_OVERLAP_ANCHORS: usize = 4096;

/// The most [`overlap_work`] that goes into the clip groups and clipping paths of one stack of wrap
/// objects, such as a layer. It is less than [`MAX_WRAP_WORK`], so overlaps alone never refuse an
/// edit of one layer.
pub(super) const MAX_OVERLAP_WORK: usize = 300_000;

/// The most objects and anchors that the live objects which clip only in part ([`Node::clips_in_part`])
/// hold and make when they are evaluated for one stack of wrap objects. One such object holds and
/// makes [`LIVE_KEPT_SIZE`] each at most, so the first one always has room. This is a limit of its own
/// and no part of the wrap work, so it never refuses a document or an edit.
const MAX_EVALUATION_WORK: usize = 2 * LIVE_KEPT_SIZE;

/// The [`overlap_work`] of any overlap, however simple its members are.
const OVERLAP_BASE_WORK: usize = 64;

/// The wrap work of finding where members with `anchors` anchors together overlap. The pairs of
/// segments that can cross grow with the square of the anchors.
pub(super) fn overlap_work(anchors: usize) -> usize {
    (anchors.saturating_mul(anchors) / 64).saturating_add(anchors).saturating_add(OVERLAP_BASE_WORK)
}

/// The box of an object that clips and how many anchors its shape has, measured without copying the
/// shape: those of a path or of every path of a compound path, and the four corners of the frame or
/// box ([`OverlapBudget::clip_object_box`]) of any other object.
fn overlap_measure(n: &Node, budget: &mut OverlapBudget) -> (Option<Rect>, usize) {
    match &n.kind {
        NodeKind::Path { path, .. } => (path.bounds(), path.anchor_count()),
        NodeKind::Compound { children, .. } => children
            .iter()
            .filter_map(|c| c.path_data())
            .fold((None, 0usize), |(bounds, anchors), path| (union_opt(bounds, path.bounds()), anchors.saturating_add(path.anchor_count()))),
        _ => (budget.clip_object_box(n), 4),
    }
}

/// What the objects in a clipping path that clip cover together.
struct OverlapMembers<'a> {
    /// The box round it, measured by the boxes of the objects: what the boxes of the members of an
    /// overlap share.
    shared: Rect,
    /// The anchors of all the objects together.
    anchors: usize,
    /// The objects that clip, with their boxes ([`overlap_measure`]).
    area: ClipArea<Vec<(&'a Node, Rect)>>,
}

/// The objects by which `clip` clips, with the members of each overlap in it. A member that clips to
/// nothing by the boxes of its objects is left out beside others. Returns `None` when nothing is left:
/// `clip` has no object that clips, or it clips to an overlap without visible members or with members
/// whose boxes share no area.
fn overlap_members<'a>(clip: &'a Node, budget: &mut OverlapBudget) -> Option<OverlapMembers<'a>> {
    match &clip.kind {
        NodeKind::Group { clip: true, .. } => overlap_members(clip.clipping_path()?, budget),
        NodeKind::Group { .. } | NodeKind::Layer { .. } if clip.clips_by_overlap() => {
            let mut shared: Option<Rect> = None;
            let (mut anchors, mut areas) = (0usize, vec![]);
            for member in clip.clip_members() {
                let own = overlap_members(member, budget)?;
                let both = shared.map_or(own.shared, |s| s.intersect(own.shared));
                shared = Some(both).filter(|b| b.width() > 0.0 && b.height() > 0.0);
                shared?;
                anchors = anchors.saturating_add(own.anchors);
                areas.push(own.area);
            }
            shared.map(|shared| OverlapMembers { shared, anchors, area: ClipArea::Overlap(areas) })
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let members: Vec<_> = clip.clip_members().filter_map(|c| overlap_members(c, budget)).collect();
            let shared = members.iter().map(|m| m.shared).reduce(|a, b| a.union(b))?;
            let anchors = members.iter().fold(0usize, |all, m| all.saturating_add(m.anchors));
            Some(OverlapMembers { shared, anchors, area: ClipArea::union_of(members.into_iter().map(|m| m.area)) })
        }
        _ if clip.has_clip_shapes() => {
            let (bounds, anchors) = overlap_measure(clip, budget);
            bounds.map(|shared| OverlapMembers { shared, anchors, area: ClipArea::Shapes(vec![(clip, shared)]) })
        }
        _ => None,
    }
}

/// The area that `members` cover, in document coordinates, as contours that do not cross: the overlap of
/// the members of each group that clips to that, and the union of the others. A path or compound path
/// counts by its shape, an image or placed document by its frame and any other object by its box
/// ([`OverlapBudget::clip_object_box`]). Live effects are left out, as they are for a wrap object that
/// is a path. It is the box that the members' boxes share when they can't be intersected or the area
/// has more than [`MAX_OVERLAP_ANCHORS`] anchors.
fn overlap_area(members: OverlapMembers<'_>) -> PathData {
    let OverlapMembers { shared, area, .. } = members;
    let mut filled: Vec<(PathData, FillRule)> = vec![];
    // The places in `filled` of the shapes that count together, which are next to one another.
    let places = area.map(&mut |objects| {
        let from = filled.len();
        for (n, bounds) in objects {
            match &n.kind {
                NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::PlacedDocument(_) => {
                    filled.extend(n.clip_shapes(None).iter().map(|(path, rule)| (PathData::from_bezpath(path), *rule)))
                }
                _ => filled.push((shapes::rectangle(bounds), FillRule::NonZero)),
            }
        }
        from..filled.len()
    });
    let paths: Vec<_> = filled.iter().map(|(path, rule)| (path, *rule)).collect();
    // The shapes a point is inside are listed in ascending order.
    let covered = |inside: &[usize]| {
        places.holds(&|own| {
            let first = inside.partition_point(|place| *place < own.start);
            inside.get(first).is_some_and(|place| *place < own.end)
        })
    };
    match craft_pathops::try_boolean_n(&paths, covered) {
        Ok(area) if area.anchor_count() <= MAX_OVERLAP_ANCHORS => area,
        _ => shapes::rectangle(shared),
    }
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

impl KeptOverlap {
    /// Never more than the wrap work counted for the overlap and for copying its outline once, so
    /// the overlaps of any one document within [`MAX_WRAP_WORK`] are kept together.
    fn size(&self) -> usize {
        self.area.anchor_count().saturating_add(OVERLAP_BASE_WORK)
    }
}

/// The overlaps kept on one thread, by the address of their clipping path. Their sizes add up to at
/// most [`MAX_WRAP_WORK`]: one that does not fit takes the place of all of them.
#[derive(Default)]
struct KeptOverlaps {
    by_clip: HashMap<*const Node, KeptOverlap>,
    size: usize,
    /// How many overlaps are kept when those of clipping paths that are gone are next dropped.
    sweep_at: usize,
}

impl KeptOverlaps {
    fn get(&self, clip: &Arc<Node>, inputs: Option<u64>) -> Option<Rc<PathData>> {
        self.by_clip.get(&Arc::as_ptr(clip)).filter(|e| e.inputs == inputs).map(|e| e.area.clone())
    }

    fn insert(&mut self, clip: &Arc<Node>, inputs: Option<u64>, area: Rc<PathData>) {
        let new = KeptOverlap { clip: Arc::downgrade(clip), inputs, area };
        let size = new.size();
        if self.by_clip.len() >= self.sweep_at || self.size.saturating_add(size) > MAX_WRAP_WORK {
            self.by_clip.retain(|_, e| e.clip.strong_count() > 0);
            self.size = self.by_clip.values().map(KeptOverlap::size).sum();
            self.sweep_at = (2 * self.by_clip.len()).max(256);
        }
        if self.size.saturating_add(size) > MAX_WRAP_WORK {
            self.by_clip.clear();
            self.size = 0;
        }
        let replaced = self.by_clip.insert(Arc::as_ptr(clip), new).map_or(0, |old| old.size());
        self.size = self.size.saturating_add(size).saturating_sub(replaced);
    }
}

thread_local! {
    /// The overlaps [`OverlapBudget::area`] has measured.
    static OVERLAPS: RefCell<KeptOverlaps> = RefCell::default();
}

/// The [`MAX_OVERLAP_WORK`] of one stack of wrap objects. Each overlap is charged by the anchors of
/// its members, whether its area is kept or not, so equal stacks always get equal outlines. The
/// passes that count and outline a stack go through its wrap objects in the same order.
struct OverlapBudget {
    left: usize,
    /// The [`overlap_work`] charged so far.
    spent: usize,
    /// What is left of [`MAX_EVALUATION_WORK`]. It is charged for kept evaluations too.
    evaluations_left: usize,
    /// An overlap or a live object that the whole budget has room for did not fit in what was left of
    /// it.
    exceeded: bool,
    /// The count is past [`MAX_WRAP_WORK`]: [`Self::size`] measures no more overlaps, and
    /// [`Self::clip_object_box`] evaluates no more live objects.
    stopped: bool,
    /// Overlaps are charged and not measured: [`Self::area`] gives the box that the members' boxes
    /// share. Live objects are not evaluated and count by their whole boxes, so an overlap can be
    /// charged here that has no area.
    charge_only: bool,
    /// What [`Self::area`] gave for each clipping path, by its address. An object in a wrap group is
    /// outlined for the type of that group and again in the outline of the group, and charged once.
    areas: HashMap<*const Node, Rc<PathData>>,
    /// What [`Self::clip_object_box`] gave for each live object that clips only in part, likewise.
    boxes: HashMap<*const Node, Option<Rect>>,
}

impl OverlapBudget {
    fn new() -> Self {
        Self {
            left: MAX_OVERLAP_WORK,
            spent: 0,
            evaluations_left: MAX_EVALUATION_WORK,
            exceeded: false,
            stopped: false,
            charge_only: false,
            areas: HashMap::new(),
            boxes: HashMap::new(),
        }
    }

    /// Charge no more than `most` in all, with what is charged already.
    fn limit(&mut self, most: usize) {
        self.left = self.left.min(most.saturating_sub(self.spent));
    }

    /// The box that an object in a clipping path counts by when its shape is not used: its geometric
    /// bounds, or the box of what clips for a live object that clips only in part
    /// ([`Node::clips_in_part`]). Such an object counts by its geometric bounds too when it is too
    /// large to evaluate or has no room in what is left of [`MAX_EVALUATION_WORK`]. What an evaluation
    /// makes shows only after it, so one that turns out to have no room takes all that is left.
    fn clip_object_box(&mut self, n: &Node) -> Option<Rect> {
        if self.stopped || self.charge_only || !n.clips_in_part() {
            return n.geometric_bounds();
        }
        if let Some(bounds) = self.boxes.get(&std::ptr::from_ref(n)) {
            return *bounds;
        }
        let bounds = self.evaluated_box(n);
        self.boxes.insert(n, bounds);
        bounds
    }

    /// [`Self::clip_object_box`] of a live object that clips only in part, charged.
    fn evaluated_box(&mut self, n: &Node) -> Option<Rect> {
        // Too large: it is not evaluated.
        let Some(own) = n.clip_evaluation_size() else { return n.geometric_bounds() };
        if own > self.evaluations_left {
            self.exceeded = true;
            return n.geometric_bounds();
        }
        let shapes = n.evaluated_clip();
        // An evaluation that gives nothing can have made as much as its limit.
        let work = own.saturating_add(shapes.as_ref().map_or(LIVE_KEPT_SIZE, |shapes| shapes.made.min(LIVE_KEPT_SIZE)));
        let Some(left) = self.evaluations_left.checked_sub(work) else {
            self.exceeded = true;
            self.evaluations_left = 0;
            return n.geometric_bounds();
        };
        self.evaluations_left = left;
        shapes.map_or_else(|| n.geometric_bounds(), |shapes| shapes.bounds)
    }

    /// The area text wraps around for a clip group with the clipping path `clip`, or for `clip` with
    /// options of its own, which clips to where its members overlap: that overlap
    /// ([`overlap_area`]), empty when they share no area. It is the box that the members' boxes share
    /// when they have more than [`MAX_OVERLAP_ANCHORS`] anchors together or what is left of the
    /// budget has no room for them. Invert Wrap gets that box too, since an empty area would leave no
    /// room for its text.
    fn area(&mut self, clip: &Arc<Node>) -> Rc<PathData> {
        if let Some(area) = self.areas.get(&Arc::as_ptr(clip)) {
            return area.clone();
        }
        let area = self.charged_area(clip);
        self.areas.insert(Arc::as_ptr(clip), area.clone());
        area
    }

    /// [`Self::area`] of a clipping path that this budget has not met, charged.
    fn charged_area(&mut self, clip: &Arc<Node>) -> Rc<PathData> {
        let Some(members) = overlap_members(clip, self) else { return Rc::default() };
        if members.anchors > MAX_OVERLAP_ANCHORS {
            return Rc::new(shapes::rectangle(members.shared));
        }
        let work = overlap_work(members.anchors);
        let Some(left) = self.left.checked_sub(work) else {
            self.exceeded = true;
            return Rc::new(shapes::rectangle(members.shared));
        };
        self.left = left;
        self.spent += work;
        if self.charge_only {
            return Rc::new(shapes::rectangle(members.shared));
        }
        let inputs = crate::live::type_ink_inputs();
        if let Some(area) = OVERLAPS.with_borrow(|kept| kept.get(clip, inputs)) {
            return area;
        }
        #[cfg(test)]
        OVERLAPS_MEASURED.with(|c| c.set(c.get() + 1));
        let area = Rc::new(overlap_area(members));
        OVERLAPS.with_borrow_mut(|kept| kept.insert(clip, inputs, area.clone()));
        area
    }

    /// The anchors and subpaths of [`Self::area`], and the most it can have once the count has
    /// stopped.
    fn size(&mut self, clip: &Arc<Node>) -> (usize, usize) {
        if self.stopped {
            return (MAX_OVERLAP_ANCHORS, MAX_OVERLAP_ANCHORS);
        }
        let area = self.area(clip);
        (area.anchor_count(), area.subpaths.len())
    }
}

/// Is `n` a group that wraps by its members? The drawn steps of a blend that waits to become live
/// wrap by the bounds of that blend ([`crate::NodeExtras::blend_box`]), unless they are all guides.
fn wraps_by_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. }) && (n.extras().blend_box.is_none() || n.holds_only_guides())
}

/// Outline of a wrap object in document coordinates: its paths, or its bounds for other art. Guides
/// and live objects that hold only guides have none.
fn outline(n: &Node, budget: &mut OverlapBudget, out: &mut PathData) {
    match &n.kind {
        NodeKind::Group { .. } if !wraps_by_members(n) => {
            out.subpaths.extend(n.extras().blend_box.into_iter().flat_map(|b| shapes::rectangle(b).subpaths))
        }
        NodeKind::Path { path, guide: false, .. } => {
            out.subpaths.extend(path.subpaths.iter().filter(|sp| sp.closed || sp.anchors.len() > 2).cloned())
        }
        NodeKind::Compound { children, .. } | NodeKind::Group { children, clip: false } => {
            for c in children.iter().filter(|c| c.visible) {
                outline(c, budget, out);
            }
        }
        // A clip group wraps by the objects in its clipping path that clip, and by the area where the
        // members of its clipping path, or of a group in it, overlap when it clips to that.
        NodeKind::Group { clip: true, .. } => {
            for item in n.clipping_path().into_iter().flat_map(clip_items) {
                match item {
                    ClipItem::Overlap(clip) => out.subpaths.extend(budget.area(clip).subpaths.iter().cloned()),
                    ClipItem::Object(c) => clip_object_outline(c, budget, out),
                }
            }
        }
        // A guide is no artwork and keeps no text away.
        _ if n.holds_only_guides() => {}
        _ => {
            if let Some(b) = n.geometric_bounds() {
                out.subpaths.extend(shapes::rectangle(b).subpaths);
            }
        }
    }
}

/// [`outline`] of an object in the clipping path of a clip group. A live object that clips only in
/// part ([`Node::clips_in_part`]) gives the box of what clips ([`OverlapBudget::clip_object_box`]).
fn clip_object_outline(n: &Node, budget: &mut OverlapBudget, out: &mut PathData) {
    if !n.clips_in_part() {
        outline(n, budget, out);
    } else if let Some(b) = budget.clip_object_box(n) {
        out.subpaths.extend(shapes::rectangle(b).subpaths);
    }
}

/// Keep the contours of each group member together, so a member's holes remain holes
/// but overlapping members can be united before measuring the text's line bands. The members
/// of a clip group are the objects in its clipping path that clip. The area where they overlap is
/// one member when it clips to that.
fn member_outline(n: &Node, budget: &mut OverlapBudget, out: &mut PathData, ends: &mut Vec<usize>) {
    match &n.kind {
        NodeKind::Group { children, clip: false } if wraps_by_members(n) => {
            for child in children.iter().filter(|child| child.visible) {
                member_outline(child, budget, out, ends);
            }
        }
        NodeKind::Group { clip: true, .. } if wraps_by_members(n) => {
            if let Some(clip) = n.clipping_path() {
                clip_member_outline(clip, budget, out, ends);
            }
        }
        _ => {
            outline(n, budget, out);
            end_member(out, ends);
        }
    }
}

/// End a member of `out` after its last subpath, unless it has none past the member before.
fn end_member(out: &PathData, ends: &mut Vec<usize>) {
    let end = out.subpaths.len();
    if end > ends.last().copied().unwrap_or(0) {
        ends.push(end);
    }
}

/// [`member_outline`] of a clip group with the clipping path `clip`.
fn clip_member_outline(clip: &Arc<Node>, budget: &mut OverlapBudget, out: &mut PathData, ends: &mut Vec<usize>) {
    for item in clip_items(clip) {
        match item {
            ClipItem::Overlap(clip) => out.subpaths.extend(budget.area(clip).subpaths.iter().cloned()),
            ClipItem::Object(c) if matches!(c.kind, NodeKind::Group { .. }) => member_outline(c, budget, out, ends),
            ClipItem::Object(c) => clip_object_outline(c, budget, out),
        }
        end_member(out, ends);
    }
}

/// The outline area type wraps around for wrap object `n`, in document coordinates, as
/// [`resolve_wrap`] makes it: a path's subpaths that are closed or have more than two anchors, those
/// of the shown members of a group or compound path, those of the objects in a clip group's clipping
/// path that clip ([`Node::clip_objects`]), the area where the members of that clipping path overlap
/// when it clips to that ([`Node::clips_by_overlap`]), and the bounds of other art. Empty when `n`
/// has none. In a layer with more overlaps than [`resolve_wrap`] measures, a clip group can wrap by a
/// simpler box than the overlap given here. A group that is itself a clipping path is outlined by
/// [`clipping_wrap_members`].
pub fn wrap_outline(n: &Node) -> PathData {
    let mut pd = PathData::default();
    outline(n, &mut OverlapBudget::new(), &mut pd);
    pd
}

/// The members of the wrap shape [`resolve_wrap`] makes of wrap object `n`, bottom first, in document
/// coordinates: for a group, the outline of each object in it that has one ([`wrap_outline`]), at any
/// depth, and for a clip group those of the objects in its clipping path that clip, or one member of
/// the area where they overlap when it clips to that. Type keeps out of what any member covers, and a
/// member's own holes stay open. Other objects make one member. The members of a group that is itself
/// a clipping path are given by [`clipping_wrap_members`].
pub fn wrap_members(n: &Node) -> Vec<PathData> {
    members_of(|budget, path, ends| member_outline(n, budget, path, ends))
}

/// The members that `collect` adds to an empty outline, each a path of its own.
fn members_of(collect: impl FnOnce(&mut OverlapBudget, &mut PathData, &mut Vec<usize>)) -> Vec<PathData> {
    let mut path = PathData::default();
    let mut ends = vec![];
    collect(&mut OverlapBudget::new(), &mut path, &mut ends);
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

/// [`wrap_members`] for `clip` as the clipping path of a clip group or clipped layer: one member, the
/// area where its members overlap, when it is a plain group that clips to that
/// ([`Node::clips_by_overlap`]), and one for each group in it that does. As with [`wrap_outline`],
/// it can wrap by a simpler box in a layer with more overlaps than [`resolve_wrap`] measures.
pub fn clipping_wrap_members(clip: &Arc<Node>) -> Vec<PathData> {
    if !matches!(clip.kind, NodeKind::Group { clip: true, .. }) && clip.clips_by_overlap() {
        return vec![OverlapBudget::new().area(clip).as_ref().clone()];
    }
    members_of(|budget, path, ends| match overlapping(std::slice::from_ref(clip)) {
        Some(clip) => clip_member_outline(clip, budget, path, ends),
        None => member_outline(clip, budget, path, ends),
    })
}

/// A wrap object where it stands in the document.
#[derive(Clone, Copy)]
struct Source<'a> {
    node: &'a Node,
    /// The object again when it is the clipping path of the clip group or clipped layer that holds
    /// it and it, or a group in it, clips to where its members overlap ([`overlapping`]). Text wraps
    /// around that area. The same group in another place wraps by the outlines of its members.
    overlap: Option<&'a Arc<Node>>,
    /// How many of the items after this one are in the object: the area type in a group with wrap
    /// options, and the wrap objects there that are above any of it. Type below the group flows
    /// around the group as one object, and only type in the group flows around those.
    holds: usize,
}

impl Source<'_> {
    /// The outline in document coordinates and where its members end but the last
    /// ([`WrapShape::member_ends`]).
    fn outline(self, budget: &mut OverlapBudget) -> (PathData, Vec<usize>) {
        let (mut pd, mut member_ends) = (PathData::default(), vec![]);
        if let Some(clip) = self.overlap {
            clip_member_outline(clip, budget, &mut pd, &mut member_ends);
            member_ends.pop();
        } else if wraps_by_members(self.node) {
            member_outline(self.node, budget, &mut pd, &mut member_ends);
            member_ends.pop();
        } else {
            outline(self.node, budget, &mut pd);
        }
        (pd, member_ends)
    }

    /// The anchors and subpaths of [`Self::outline`], as [`outline_size`] counts them.
    fn size(self, budget: &mut OverlapBudget) -> (usize, usize) {
        match self.overlap {
            Some(clip) => clip_outline_size(clip, budget),
            None => outline_size(self.node, budget),
        }
    }
}

#[derive(Clone, Copy)]
enum Item<'a> {
    Wrap(Source<'a>),
    Text(&'a Node),
}

/// The wrap objects and area text objects that show under `roots`, bottom first.
fn items_of<'a>(roots: impl IntoIterator<Item = &'a Node>) -> Vec<Item<'a>> {
    items_where(roots, &|n| n.visible)
}

/// [`items_of`] for the objects that `counts` accepts, whether they show or not.
fn items_where<'a>(roots: impl IntoIterator<Item = &'a Node>, counts: &impl Fn(&Node) -> bool) -> Vec<Item<'a>> {
    let mut items = vec![];
    for root in roots {
        #[cfg(test)]
        ROOTS_WALKED.with(|c| c.set(c.get() + 1));
        collect(root, None, counts, &mut items);
    }
    items
}

/// `overlap` is `n` as [`Source::overlap`] holds it. A group with wrap options comes before the area
/// type in it and the wrap objects above that type ([`Source::holds`]).
/// An object that `counts` rejects is left out with what it holds.
fn collect<'a>(n: &'a Node, overlap: Option<&'a Arc<Node>>, counts: &impl Fn(&Node) -> bool, out: &mut Vec<Item<'a>>) {
    if !counts(n) {
        return;
    }
    let wraps = n.extras().wrap.is_some() && !matches!(n.kind, NodeKind::Layer { .. });
    let at = out.len();
    if wraps {
        out.push(Item::Wrap(Source { node: n, overlap, holds: 0 }));
    }
    match &n.kind {
        NodeKind::Text(t) if !wraps && matches!(t.kind, TextKind::Area { .. }) => out.push(Item::Text(n)),
        NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => {
            let clip_at = n.clipping_path_index();
            let overlap = overlapping(children).filter(|_| *clip);
            for (i, c) in children.iter().enumerate() {
                collect(c, overlap.filter(|_| Some(i) == clip_at), counts, out);
            }
        }
        _ => {}
    }
    if wraps {
        // Wrap objects below all the area type of the group wrap none of it.
        let inside = at + 1;
        let first_text = out[inside..].iter().position(|item| matches!(item, Item::Text(_)));
        out.drain(inside..first_text.map_or(out.len(), |first| inside + first));
        let held = out.len() - inside;
        if let Some(Item::Wrap(source)) = out.get_mut(at) {
            source.holds = held;
        }
    }
}

/// The anchors and subpaths [`outline`] would collect for wrap object `n`, counted without copying
/// them.
fn outline_size(n: &Node, budget: &mut OverlapBudget) -> (usize, usize) {
    match &n.kind {
        NodeKind::Group { .. } if !wraps_by_members(n) => (4, 1),
        NodeKind::Path { path, guide: false, .. } => path
            .subpaths
            .iter()
            .filter(|sp| sp.closed || sp.anchors.len() > 2)
            .fold((0usize, 0usize), |(a, s), sp| (a.saturating_add(sp.anchors.len()), s.saturating_add(1))),
        NodeKind::Compound { children, .. } | NodeKind::Group { children, clip: false } => children
            .iter()
            .filter(|c| c.visible)
            .map(|c| outline_size(c, budget))
            .fold((0, 0), |(a, s), (ca, cs)| (a.saturating_add(ca), s.saturating_add(cs))),
        NodeKind::Group { clip: true, .. } => n.clipping_path().map_or((0, 0), |clip| clip_outline_size(clip, budget)),
        _ if n.holds_only_guides() => (0, 0),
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

/// [`outline_size`] of a clip group with the clipping path `clip`.
fn clip_outline_size(clip: &Arc<Node>, budget: &mut OverlapBudget) -> (usize, usize) {
    clip_items(clip)
        .into_iter()
        .map(|item| match item {
            ClipItem::Overlap(clip) => budget.size(clip),
            // A rectangle of the box of what clips, as in [`clip_object_outline`].
            ClipItem::Object(c) if c.clips_in_part() => budget.clip_object_box(c).map_or((0, 0), |_| (4, 1)),
            ClipItem::Object(c) => outline_size(c, budget),
        })
        .fold((0, 0), |(a, s), (ca, cs)| (a.saturating_add(ca), s.saturating_add(cs)))
}

/// The anchors and subpaths of the outline type wraps around when `n` is a wrap object
/// ([`wrap_outline`]), counted without making it.
pub fn wrap_outline_units(n: &Node) -> usize {
    outline_units_together([n])
}

/// How many clipping paths that clip to where their members overlap ([`overlapping`]) object `n` has
/// where it is in `doc`: itself, when it is the clipping path of a clip group or clipped layer and wraps
/// by other outlines once it is not ([`overlaps_as_clip`]), and those of the clip groups in it. Type
/// wraps around that area in place of the members, which [`wrap_outline_units`] counts for `n` itself.
pub fn overlap_masks_in(doc: &Document, n: &Node) -> usize {
    let clips = || doc.parent_of(n.id).and_then(|parent| doc.node(parent)?.clipping_path()).is_some_and(|clip| clip.id == n.id);
    let mut found = usize::from(overlaps_as_clip(n) && clips());
    n.walk(&mut |c| {
        if let NodeKind::Group { children, clip: true } = &c.kind {
            found += usize::from(overlapping(children).is_some());
        }
    });
    found
}

/// Whether `n`, or a group in it, clips to where its members overlap only while `n` is a clipping path. A
/// clip group in it keeps its own clipping path when `n` is released.
fn overlaps_as_clip(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Group { clip: true, .. }) && (n.clips_by_overlap() || n.clip_members().any(|c| overlaps_as_clip(c)))
}

/// [`wrap_outline_units`] of `objects` (bottom first) together. One budget goes to the overlaps of all
/// their clipping paths from the top down, as for the wrap objects of a layer ([`each_text_in`]).
pub(crate) fn outline_units_together<'a>(objects: impl IntoIterator<Item = &'a Node>) -> usize {
    let objects: Vec<&Node> = objects.into_iter().collect();
    let mut budget = OverlapBudget::new();
    objects.into_iter().rev().fold(0, |all: usize, n| {
        let (anchors, subpaths) = outline_size(n, &mut budget);
        all.saturating_add(anchors).saturating_add(subpaths)
    })
}

/// How much [`resolve_wrap`] would copy into the wrap shapes of every area text object in `doc`:
/// each wrap object's outline (its anchors, group member boundaries, plus one for the shape)
/// once for each area text object below it in its layer. The work of finding where the members of a
/// clipping path overlap counts once for each clip group or clipping path that wraps by that. Past
/// [`MAX_WRAP_WORK`] no more overlaps are measured, and each counts as the largest there can be.
pub fn wrap_work(doc: &Document) -> usize {
    work(doc, false)
}

/// [`wrap_work`], with one more for each subpath of each outline, empty ones included.
pub fn wrap_copy_units(doc: &Document) -> usize {
    work(doc, true)
}

fn work(doc: &Document, count_subpaths: bool) -> usize {
    doc.layers.iter().fold(0, |done, layer| done.saturating_add(stack_work([layer.as_ref()], count_subpaths, false, done)))
}

/// Count the outline allocations and per-frame copies made by [`resolve_symbol_wrap`].
pub fn symbol_wrap_copy_units(art: &Arc<Node>, group: bool) -> usize {
    stack_work(symbol_wrap_roots(art, group).iter().map(Arc::as_ref), true, true, 0)
}

/// Count outline allocations and text-space copies for layers that [`resolve_wrap`] will reflow.
pub fn changed_wrap_copy_units(before: &Document, doc: &Document) -> usize {
    doc.layers
        .iter()
        .enumerate()
        .filter(|(index, layer)| !same_layer(before, *index, layer))
        .fold(0, |done, (_, layer)| done.saturating_add(stack_work([layer.as_ref()], true, true, done)))
}

fn stack_work<'a>(roots: impl IntoIterator<Item = &'a Node>, count_subpaths: bool, count_outlines: bool, done: usize) -> usize {
    items_work(&items_of(roots), count_subpaths, count_outlines, done)
}

/// The wrap work of one stack. `done` is what is already counted toward [`MAX_WRAP_WORK`]: once the
/// two are past it together, no more overlaps are measured.
fn items_work(items: &[Item<'_>], count_subpaths: bool, count_outlines: bool, done: usize) -> usize {
    let Some(first_text) = items.iter().position(|item| matches!(item, Item::Text(_))) else { return 0 };
    let mut budget = OverlapBudget::new();
    let mut total = 0usize;
    let mut above = 0usize;
    // The place and the units of each wrap object counted in `above`, topmost first.
    let mut placed: Vec<(usize, usize)> = vec![];
    for (i, item) in items[first_text..].iter().enumerate().rev() {
        match item {
            Item::Wrap(source) => {
                while let Some((_, units)) = placed.pop_if(|(place, _)| *place <= i + source.holds) {
                    above = above.saturating_sub(units);
                }
                // The shapes above are still to be copied into at least one area text object.
                budget.stopped = [total, above, budget.spent].into_iter().fold(done, usize::saturating_add) > MAX_WRAP_WORK;
                let (anchors, subpaths) = source.size(&mut budget);
                let units = anchors.saturating_add(if count_subpaths { subpaths } else { 0 }).saturating_add(1);
                // A group can store at most one member boundary per subpath.
                let units = units.saturating_add(if wraps_by_members(source.node) { subpaths } else { 0 });
                if count_outlines {
                    total = total.saturating_add(units);
                }
                if anchors > 0 {
                    above = above.saturating_add(units);
                    placed.push((i, units));
                }
            }
            Item::Text(_) => total = total.saturating_add(above),
        }
    }
    total.saturating_add(budget.spent)
}

/// Each area text object of `layer`, from the top down, with the wrap objects above it in the
/// layer whose outlines aren't empty, topmost first, each with the shape its outline makes in
/// document coordinates. The objects in a group with wrap options are above the type in that group
/// alone. Each wrap object's outline is made once.
fn each_text<'a>(roots: impl IntoIterator<Item = &'a Node>, f: impl FnMut(&'a Node, &[(&'a Node, WrapShape)])) {
    each_text_in(&items_of(roots), f);
}

/// [`each_text`] over `items`, as [`items_of`] gives them.
fn each_text_in<'a>(items: &[Item<'a>], mut f: impl FnMut(&'a Node, &[(&'a Node, WrapShape)])) {
    let mut above: Vec<(&Node, WrapShape)> = vec![];
    // The place in `items` of each object in `above`.
    let mut places: Vec<usize> = vec![];
    let mut budget = OverlapBudget::new();
    // A wrap object below every area text object of the layer wraps none of them: its outline is
    // not made.
    let first_text = items.iter().position(|it| matches!(it, Item::Text(_)));
    for (i, it) in items.iter().enumerate().rev() {
        match it {
            Item::Wrap(_) if first_text.is_none_or(|t| i < t) => {}
            Item::Wrap(source) => {
                while places.pop_if(|place| *place <= i + source.holds).is_some() {
                    above.pop();
                }
                #[cfg(test)]
                OUTLINES_MADE.with(|c| c.set(c.get() + 1));
                let (path, member_ends) = source.outline(&mut budget);
                if !path.is_empty() {
                    let n = source.node;
                    above.push((n, WrapShape { path, member_ends, wrap: n.extras().wrap.unwrap_or_default() }));
                    places.push(i);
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
        stack_sources([layer.as_ref()], &mut f);
    }
}

/// [`wrap_sources`] for the art of a symbol, as [`resolve_symbol_wrap`] wraps it. The copying is
/// [`symbol_wrap_copy_units`].
pub fn symbol_wrap_sources<'a>(art: &'a Arc<Node>, group: bool, mut f: impl FnMut(&'a Node, Vec<&'a Node>, Vec<WrapShape>)) {
    stack_sources(symbol_wrap_roots(art, group).iter().map(Arc::as_ref), &mut f);
}

fn stack_sources<'a>(roots: impl IntoIterator<Item = &'a Node>, f: &mut impl FnMut(&'a Node, Vec<&'a Node>, Vec<WrapShape>)) {
    each_text(roots, |n, above| {
        if let NodeKind::Text(t) = &n.kind
            && !above.is_empty()
        {
            f(n, above.iter().rev().map(|(s, _)| *s).collect(), shapes_of(t, above));
        }
    });
}

/// [`wrap_sources`] without the shapes, for the layers that hold a wrap object in `ids`: each area
/// text object that gets wrap shapes, with the wrap objects whose outlines make them, bottom first.
/// No shape is copied into text space.
pub fn wrap_source_objects<'a>(doc: &'a Document, ids: &[NodeId], mut f: impl FnMut(&'a Node, Vec<&'a Node>)) {
    for layer in &doc.layers {
        let items = items_of([layer.as_ref()]);
        if !items.iter().any(|item| matches!(item, Item::Wrap(source) if ids.contains(&source.node.id))) {
            continue;
        }
        each_text_in(&items, |n, above| {
            if matches!(n.kind, NodeKind::Text(_)) && !above.is_empty() {
                f(n, above.iter().rev().map(|(s, _)| *s).collect());
            }
        });
    }
}

/// The IDs of wrap objects with area type below them in their layer, or in the innermost group with wrap options that
/// holds them, regardless of their outlines.
pub fn wrap_ids_with_area_type_below(doc: &Document) -> impl Iterator<Item = NodeId> + '_ {
    doc.layers.iter().flat_map(|layer| ids_above_area_type(items_of([layer.as_ref()])))
}

/// The IDs that [`wrap_ids_with_area_type_below`] gives when every object shows: hidden wrap objects, hidden area type
/// and what is in hidden groups and layers count too. The objects `left_out` and what they hold don't count.
pub fn wrap_ids_with_any_area_type_below<'a>(doc: &'a Document, left_out: &'a HashSet<NodeId>) -> impl Iterator<Item = NodeId> + 'a {
    doc.layers.iter().flat_map(|layer| ids_above_area_type(items_where([layer.as_ref()], &|n| !left_out.contains(&n.id))))
}

/// The IDs of the wrap objects after the first area type in `items`.
fn ids_above_area_type(items: Vec<Item<'_>>) -> impl Iterator<Item = NodeId> {
    items.into_iter().skip_while(|item| !matches!(item, Item::Text(_))).filter_map(|item| match item {
        Item::Wrap(source) => Some(source.node.id),
        Item::Text(_) => None,
    })
}

/// The area text objects on `doc`'s layers that [`resolve_wrap`] gives wrap shapes. No shape is copied
/// into text space.
pub fn wrapped_area_type(doc: &Document) -> HashSet<NodeId> {
    let mut wrapped = HashSet::new();
    for layer in &doc.layers {
        each_text([layer.as_ref()], |n, above| {
            if !above.is_empty() {
                wrapped.insert(n.id);
            }
        });
    }
    wrapped
}

/// Whether any of the wrap objects in `ids` has area type below it in its layer, or in the innermost group with wrap
/// options that holds it, regardless of its outline.
pub fn has_area_type_below(doc: &Document, ids: &[NodeId]) -> bool {
    wrap_ids_with_area_type_below(doc).any(|id| ids.contains(&id))
}

fn same_layer(before: &Document, index: usize, layer: &Arc<Node>) -> bool {
    before.layers.get(index).is_some_and(|b| Arc::ptr_eq(b, layer)) || before.layers.iter().any(|b| b.id == layer.id && Arc::ptr_eq(b, layer))
}

/// Whether only artwork unrelated to a stored stack's wrap sources and area frames changed.
pub fn same_wrap_inputs(before: &[Arc<Node>], after: &[Arc<Node>]) -> bool {
    let inputs = |roots: &[Arc<Node>]| {
        let mut items = Vec::new();
        for root in roots {
            collect(root, None, &|n| n.visible, &mut items);
        }
        items
            .into_iter()
            .map(|item| match item {
                Item::Wrap(source) => (true, source.overlap.is_some(), std::ptr::from_ref(source.node)),
                Item::Text(node) => (false, false, std::ptr::from_ref(node)),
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

fn same_wrap_source(before: Source<'_>, after: Source<'_>) -> bool {
    if before.overlap.is_some() != after.overlap.is_some() {
        return false;
    }
    let (before, after) = (before.node, after.node);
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

/// `items` from the lowest area text object up. The wrap objects below it wrap no text.
fn from_first_text<'a, 'b>(items: &'b [Item<'a>]) -> &'b [Item<'a>] {
    items.iter().position(|item| matches!(item, Item::Text(_))).map_or(&[], |first| &items[first..])
}

/// Whether `current` is `old` with only wrap objects removed, and `remaining` has room for the work
/// of the overlaps of `old`. No overlap is measured.
/// Also false when the old layer had more overlaps than its [`OverlapBudget`]: with a wrap object
/// gone, the budget can have room for the overlap of one that stays. And false when a removed one is
/// a group with area type in it: the type below then flows around the wrap objects of the group.
fn only_releases(old: &[Item<'_>], current: &[Item<'_>], remaining: usize) -> bool {
    let mut current = current.iter().rev().peekable();
    let mut budget = OverlapBudget { charge_only: true, ..OverlapBudget::new() };
    for item in old.iter().rev() {
        match item {
            Item::Wrap(source) => {
                let kept = current.next_if(|item| matches!(item, Item::Wrap(now) if same_wrap_source(*source, *now))).is_some();
                if !kept && source.holds > 0 {
                    return false;
                }
                source.size(&mut budget);
                if budget.exceeded || budget.spent > remaining {
                    return false;
                }
            }
            Item::Text(frame) => {
                if !matches!(current.next(), Some(Item::Text(node)) if same_wrap_frame(frame, node)) {
                    return false;
                }
            }
        }
    }
    current.next().is_none()
}

/// The cached shapes to remove when a full rebuild is too expensive.
/// `current` holds the changed layer's items, as [`items_of`] gives them. `measured` is set to the
/// work of measuring the overlaps of the removed wrap objects, also when this gives None. Those of
/// the wrap objects that stay are part of the work of `current`.
/// None when this takes more work than `remaining`, and when the layer has more changes than
/// [`only_releases`] allows.
fn released_wrap_frames(old_layer: &Node, current: &[Item<'_>], mut remaining: usize, measured: &mut usize) -> Option<ReleasedWrap> {
    let mut updates = Vec::new();
    let old = items_of([old_layer]);
    let (old, current) = (from_first_text(&old), from_first_text(current));
    if !only_releases(old, current, remaining) {
        return None;
    }
    let mut current = current.iter().rev().peekable();
    // The place in `old` of the wrap object of each shape that type here holds, topmost first.
    let mut slots: Vec<usize> = Vec::new();
    let mut removed = Vec::new();
    let mut budget = OverlapBudget::new();
    for (i, item) in old.iter().enumerate().rev() {
        match item {
            Item::Wrap(source) => {
                // A group with area type in it stays as it is ([`only_releases`]), so none of these
                // is in `removed`.
                while slots.pop_if(|place| *place <= i + source.holds).is_some() {}
                let kept = current.next_if(|item| matches!(item, Item::Wrap(now) if same_wrap_source(*source, *now))).is_some();
                // An overlap that costs more than what the copies above left ends the attempt, so it is
                // not measured.
                budget.limit(remaining);
                let spent = budget.spent;
                let anchors = source.size(&mut budget).0;
                if !kept {
                    *measured += budget.spent - spent;
                }
                if budget.exceeded {
                    return None;
                }
                if anchors != 0 {
                    if !kept {
                        removed.push(slots.len());
                    }
                    slots.push(i);
                }
            }
            Item::Text(frame) => {
                current.next();
                let NodeKind::Text(text) = &frame.kind else { return None };
                if text.wrap.len() != slots.len() {
                    return None;
                }
                if !removed.is_empty() {
                    remaining = remaining.checked_sub(slots.len())?;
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
    Some(ReleasedWrap { remaining: remaining.checked_sub(budget.spent)?, frames: updates })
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
        let units = items_work(&items, true, true, MAX_WRAP_WORK.saturating_sub(remaining));
        // No wrap object above area type: the shapes come from these items without a second
        // walk, and the items are not kept.
        if units == 0 {
            collect_item_updates(&items, &mut updates);
            continue;
        }
        let mut measured = 0;
        let saved = units.checked_sub(1).and_then(|cheaper| {
            let old = before.layers.iter().find(|old| old.id == layer.id)?;
            let allowance = remaining.min(cheaper);
            let release = released_wrap_frames(old, &items, allowance, &mut measured)?;
            Some((allowance - release.remaining, release.frames))
        });
        if let Some((cost, frames)) = saved {
            remaining -= cost;
            releases.extend(frames);
        } else {
            // The overlaps measured for a release that failed never refuse this layer. They leave less
            // for the next ones, as the limit is for the whole edit's work.
            remaining = remaining.checked_sub(units)?.saturating_sub(measured);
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
    resolve_symbol_wrap_with_context(art, group, |text, _| refresh(text))
}

/// Resolve stored wrap shapes and tell `refresh` whether the type is inside a group with wrap options.
pub fn resolve_symbol_wrap_with_context(art: &Arc<Node>, group: bool, mut refresh: impl FnMut(&mut TextObject, bool)) -> Option<Arc<Node>> {
    fn apply(
        node: &Arc<Node>,
        updates: &mut HashMap<NodeId, Vec<WrapShape>>,
        skip_root: bool,
        grouped: bool,
        refresh: &mut impl FnMut(&mut TextObject, bool),
    ) -> Option<Arc<Node>> {
        if let Some(shapes) = updates.remove(&node.id)
            && matches!(node.kind, NodeKind::Text(_))
        {
            let mut copy = (**node).clone();
            if let NodeKind::Text(text) = &mut copy.kind {
                text.wrap = shapes;
                refresh(text, grouped);
            }
            return Some(Arc::new(copy));
        }
        let grouped = grouped || (!skip_root && matches!(node.kind, NodeKind::Group { .. }) && node.extras().wrap.is_some());
        let mut copy = None;
        for (i, child) in node.children().into_iter().flatten().enumerate() {
            if updates.is_empty() {
                break;
            }
            if let Some(child) = apply(child, updates, false, grouped, refresh)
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
    if updates.is_empty() { None } else { apply(art, &mut updates, group, false, &mut refresh) }
}
