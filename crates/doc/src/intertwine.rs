//! Object › Intertwine: objects that pass over and under each other.
//!
//! An Intertwine group ([`NodeKind::Intertwine`]) keeps its members as they are, in their own
//! stacking order. A member can be drawn over other members in part of the group, at a tier: the
//! area of tier 1 is the member's [`crate::node::NodeExtras::intertwine`], and the areas of tiers 2
//! and up are its [`crate::node::NodeExtras::intertwine_tiers`], in document coordinates. In each
//! place the members are drawn by their tier there (0 outside their areas), and members of one
//! tier in their stacking order, so any order of the members can be set for each overlap area.
//! The group draws (and exports, and is hit) as its live expansion ([`expand`]): the members,
//! then, tier by tier, a copy of each member with an area of that tier clipped to it.
//!
//! The members stay editable, and Release gives them back as they were (the areas let go).
//! Behaviour: <https://helpx.adobe.com/illustrator/using/intertwine-objects.html>.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use craft_geom::hit::fill_contains;
use craft_geom::{Anchor, FillRule, PathData, Point};

use crate::random_transform::BlendRoom;
use crate::{Appearance, AppearanceItem, Node, NodeId, NodeKind, RepeatKind};

// Not carried: one call sets them and reads them, on one thread.
thread_local! {
    /// Are the copies of raised members marked ([`MarkRaised`])?
    static MARK_RAISED: Cell<bool> = const { Cell::new(false) };
    /// Does [`settle_raised_copies`] leave every mark ([`KeepRaised`])?
    static KEEP_RAISED: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, Intertwine groups on this thread expand with their copies of raised members
/// marked ([`crate::NodeExtras::raised_copy`]). A compound shape and a live Pathfinder effect take the
/// members and leave the marked copies out, as the areas that clip them are no shapes of the art. The
/// effect takes from them where each member is raised ([`raised_runs`]). Effects still measure the
/// copies, and art that is drawn after all keeps them.
pub struct MarkRaised(bool);

impl MarkRaised {
    pub fn enter() -> Self {
        Self(MARK_RAISED.replace(true))
    }

    /// Is the art evaluated on this thread made for an object that takes its members as shapes?
    pub fn on() -> bool {
        MARK_RAISED.get()
    }
}

impl Drop for MarkRaised {
    fn drop(&mut self) {
        MARK_RAISED.set(self.0);
    }
}

/// Until it is dropped, [`settle_raised_copies`] on this thread leaves the marks in art as they are.
/// Unlike [`MarkRaised`], it marks no more copies. It is held for the art of a symbol, a pattern or an
/// opacity mask, which can be drawn inside an object that takes its members as shapes.
pub struct KeepRaised(bool);

impl KeepRaised {
    pub fn enter() -> Self {
        Self(KEEP_RAISED.replace(true))
    }
}

impl Drop for KeepRaised {
    fn drop(&mut self) {
        KEEP_RAISED.set(self.0);
    }
}

/// Does something take the members of `n` as shapes: is it a compound shape, or a group or layer with
/// a Pathfinder effect, shown or hidden? The effects of a clip group itself do not count.
pub fn takes_shapes(n: &Node) -> bool {
    n.is_compound_shape()
        || (matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. })
            && n.appearance.effects.iter().any(|e| e.id.starts_with("pathfinder.")))
}

/// `n` without the marked copies of raised members ([`crate::NodeExtras::raised_copy`]) at any depth. A
/// marked copy that is the clipping path of a clip group stays, as it still clips the group.
pub fn without_raised_copies(n: &Node) -> Cow<'_, Node> {
    fn holds(n: &Node) -> bool {
        let clip = n.clipping_path_index();
        n.children().into_iter().flatten().enumerate().any(|(i, c)| (c.extras().raised_copy && Some(i) != clip) || holds(c))
    }
    fn drop_copies(n: &mut Node) {
        let clip = n.clipping_path_index();
        let Some(children) = n.children_mut() else { return };
        let mut index = 0;
        children.retain(|c| {
            index += 1;
            Some(index - 1) == clip || !c.extras().raised_copy
        });
        for c in children.iter_mut().filter(|c| holds(c)) {
            drop_copies(Arc::make_mut(c));
        }
    }
    if !holds(n) {
        return Cow::Borrowed(n);
    }
    let mut n = n.clone();
    drop_copies(&mut n);
    Cow::Owned(n)
}

/// Marked copies of raised objects beside each other, and the objects below them that they pass over.
pub struct RaisedRun {
    /// The places of the objects among the children, from the rearmost one raised here up to the first
    /// copy. Copies of an earlier run can be among them.
    pub members: Range<usize>,
    /// The place of each copy and that of the member it is drawn from, back to front.
    pub copies: Vec<(usize, usize)>,
}

/// The most steps that the calls of [`raised_runs`] with one count take to compare copies with members.
/// Each object looked at is a step, and so are each anchor and each part of a paint, effect or text.
const MAX_COMPARED: usize = 1 << 22;

/// The index of the raised art among the children of `copy`, a marked copy of a raised member
/// ([`crate::NodeExtras::raised_copy`]): beside its clipping path, the area where the member is raised,
/// which is on top of the art in a document and below it in art just made.
pub fn raised_art_index(copy: &Node) -> Option<usize> {
    let area = copy.clipping_path_index();
    (0..copy.children()?.len()).find(|i| Some(*i) != area)
}

/// The shown copies of raised members ([`crate::NodeExtras::raised_copy`]) among `children`, back to
/// front, each with the member below it that draws alike ([`Comparison::draws_alike`]): one with the same
/// effects too when there is one. A copy without such a member is left out: a member can be changed apart
/// from its copy once a document holds both, and an effect can shape the two differently by their ids.
/// The steps taken are added to `compared`. Past [`MAX_COMPARED`], or when a copy without a member could
/// belong to a blend that was too large to compare, it becomes [`usize::MAX`], and neither this call nor a
/// later one with it gives any copies.
pub fn raised_runs(children: &[Arc<Node>], compared: &Cell<usize>) -> Vec<RaisedRun> {
    let mut runs: Vec<RaisedRun> = vec![];
    let mut comparison = Comparison::new(compared);
    let (mut at, mut next) = (0, 0);
    for chunk in children.chunk_by(|a, b| a.extras().raised_copy == b.extras().raised_copy) {
        let start = at;
        at += chunk.len();
        if !chunk.first().is_some_and(|c| c.extras().raised_copy) {
            next = start;
            continue;
        }
        let mut copies = vec![];
        for (k, copy) in chunk.iter().enumerate().filter(|(_, c)| c.visible) {
            let Some(art) = raised_art_index(copy).and_then(|i| copy.children()?.get(i)) else { continue };
            // The copies of one tier are in the order of their members, so the search goes on from the
            // last one found, and then from there to the back.
            let places = (next..start).chain((0..next).rev());
            (comparison.steps_differ, comparison.uncompared) = (false, false);
            // The steps of a blend and those in its copy can differ: by rounding when both are scaled, and
            // in number when there was no room for all of them in the copy. Then its keys tell. Once a
            // blend could not be compared, a looser match could be another member than that blend.
            let passes = [(true, false), (true, true), (false, false), (false, true)];
            let found = passes.into_iter().find_map(|(effects, only_keys)| {
                comparison.only_keys = only_keys;
                let skipped = comparison.uncompared || (only_keys && !comparison.steps_differ);
                if skipped { None } else { comparison.nearest(children, places.clone(), art, effects) }
            });
            if let Some(member) = found {
                copies.push((start + k, member));
                next = member + 1;
            } else if comparison.uncompared {
                // The copy can be that blend's. Without it the others would be raised and that blend not.
                compared.set(usize::MAX);
                return vec![];
            }
        }
        let Some(mut first) = copies.iter().map(|&(_, member)| member).min() else { continue };
        // The copies here also pass over those of the runs before that raise some of the same members.
        for below in runs.iter().rev() {
            if !comparison.takes(1) || first >= below.members.end {
                break;
            }
            first = first.min(below.members.start);
        }
        // Some members would be raised and others not if only a part of the copies were found.
        if !comparison.takes(start - first) {
            return vec![];
        }
        runs.push(RaisedRun { members: first..start, copies });
    }
    if comparison.takes(0) { runs } else { vec![] }
}

/// The work of [`raised_runs`] on the children of one object, counted before it is done.
struct Comparison<'a> {
    /// The steps taken so far, over [`MAX_COMPARED`] once some were refused.
    compared: &'a Cell<usize>,
    /// The members and the objects in them with the values that they take from their random Transform
    /// effects ([`crate::random_transform::settled`]), where that changes them.
    settled: HashMap<*const Node, Option<Arc<Node>>>,
    /// The steps to compare each object without its members ([`comparison_steps`]).
    weights: HashMap<*const Node, usize>,
    /// The groups of keys and steps that blends draw as, for the copies that hold such a group. `None`
    /// where the count of steps or the limit on generated objects refuses one. Kept while the other fields hold places in them.
    grouped: HashMap<*const Node, Option<Arc<Node>>>,
    /// Was a blend refused since this was cleared though the group in the copy has the same objects at
    /// both ends?
    steps_differ: bool,
    /// Was a blend left uncompared since this was cleared, for want of its group ([`Self::grouped`])?
    uncompared: bool,
    /// Are the steps of a blend left out, and only its keys compared?
    only_keys: bool,
    /// Are the objects compared now in the source of a repeat? Copies keep Random there
    /// ([`crate::random_transform::settle_deep`]).
    in_source: bool,
}

impl<'a> Comparison<'a> {
    fn new(compared: &'a Cell<usize>) -> Self {
        Self {
            compared,
            settled: HashMap::new(),
            weights: HashMap::new(),
            grouped: HashMap::new(),
            steps_differ: false,
            uncompared: false,
            only_keys: false,
            in_source: false,
        }
    }
}

impl Comparison<'_> {
    /// Count `steps` more. `false` when they do not fit, and from then on.
    fn takes(&self, steps: usize) -> bool {
        let total = self.compared.get().saturating_add(steps);
        let fits = total <= MAX_COMPARED;
        self.compared.set(if fits { total } else { usize::MAX });
        fits
    }

    /// The first of `places` in `children` with a member that draws like `art`, and has its effects if
    /// `effects` says so.
    fn nearest(&mut self, children: &[Arc<Node>], places: impl Iterator<Item = usize>, art: &Node, effects: bool) -> Option<usize> {
        for i in places {
            if !self.takes(1) {
                return None;
            }
            if children.get(i).is_some_and(|m| !m.extras().raised_copy && self.draws_alike(m, art, effects)) {
                return Some(i);
            }
            // The copy can be that of the blend here as well as that of a member with other effects.
            if self.uncompared && !effects {
                return None;
            }
        }
        None
    }

    /// Do `a`, a member, and `b`, the art of a copy, hold the same shapes with the same paint, opacity,
    /// blend mode and isolated blending, and with the same effects if `effects` says so? Their ids, names
    /// and opacity masks are not compared: a copy holds other ids, and the values that the member takes from
    /// its random Transform effects.
    fn draws_alike(&mut self, a: &Node, b: &Node, effects: bool) -> bool {
        if !self.takes(1) {
            return false;
        }
        if std::ptr::eq(a, b) {
            return true;
        }
        if (a.visible, a.opacity, a.blend, a.isolate) != (b.visible, b.opacity, b.blend, b.isolate)
            || a.appearance.items.len() != b.appearance.items.len()
        {
            return false;
        }
        // The points first: they tell most paths apart at the first anchor.
        if let (NodeKind::Path { path, .. }, NodeKind::Path { path: p, .. }) = (&a.kind, &b.kind)
            && !self.near(path, p)
        {
            return false;
        }
        let steps = self.weight(a).saturating_add(self.weight(b));
        if !self.takes(steps) {
            return false;
        }
        let settled = if self.in_source { None } else { self.settled(a) };
        let a = settled.as_deref().unwrap_or(a);
        if !looks_alike(&a.appearance, &b.appearance, effects) {
            return false;
        }
        let around = self.in_source;
        self.in_source |= matches!(a.kind, NodeKind::Repeat(_));
        let alike = self.holds_alike(a, b, effects);
        self.in_source = around;
        alike
    }

    /// The part of [`Self::draws_alike`] for the kinds of `a` and `b` and the objects in them.
    fn holds_alike(&mut self, a: &Node, b: &Node, effects: bool) -> bool {
        match (&a.kind, &b.kind) {
            // [`Self::draws_alike`] has compared their points.
            (NodeKind::Path { rule, clipping, guide, .. }, NodeKind::Path { rule: r, clipping: c, guide: g, .. }) => {
                (rule, clipping, guide) == (r, c, g)
            }
            // A blend whose keys take random values is copied as the group of its keys and steps.
            (NodeKind::Blend { children: keys, spec }, NodeKind::Group { children: art, clip: false }) => {
                // The group holds the keys where the blend draws them, which a spine can move and turn.
                let placed = spec.spine.is_some() || spec.orientation == crate::live::BlendOrientation::AlignToPath;
                if keys.len() > art.len() {
                    return false;
                }
                let ends = if placed { self.same_ends_elsewhere(keys, art) } else { self.same_ends(keys, art, effects) };
                if !ends {
                    return false;
                }
                // The keys at the ends alone do not tell this blend from another one.
                let Some(group) = self.grouped(a) else {
                    self.uncompared = true;
                    return false;
                };
                let made = group.children().map_or(&[][..], Vec::as_slice);
                if placed && !self.same_ends(made, art, effects) {
                    return false;
                }
                if self.only_keys {
                    // The steps have no ids, and the keys keep theirs.
                    let mut rest = art.iter();
                    return made.iter().filter(|m| m.id != NodeId(0)).all(|key| rest.any(|c| self.draws_alike(key, c, effects)));
                }
                let same = made.len() == art.len() && made.iter().zip(art).all(|(m, c)| self.draws_alike(m, c, effects));
                self.steps_differ |= !same;
                same
            }
            (x, y) => match (a.children(), b.children()) {
                (Some(j), Some(k)) => {
                    let areas = matches!(x, NodeKind::Intertwine { .. });
                    // Only a compound shape combines its shown members by their modes. The area starts with
                    // the rearmost one, whose mode does not count.
                    let combines = a.is_compound_shape();
                    let mut started = false;
                    a.clips() == b.clips()
                        && combines == b.is_compound_shape()
                        && a.extras().clip_intersect == b.extras().clip_intersect
                        && j.len() == k.len()
                        && same_options(x, y, effects)
                        && j.iter().zip(k).all(|(j, k)| {
                            let mode_counts = combines && j.visible && std::mem::replace(&mut started, true);
                            (!mode_counts || j.extras().shape_mode == k.extras().shape_mode)
                                && (!areas || self.raised_alike(j, k))
                                && self.draws_alike(j, k, effects)
                        })
                }
                (None, None) => x == y && a.projection() == b.projection() && placed_alike(a, b),
                _ => false,
            },
        }
    }

    /// Are the first of `keys` and of `art` alike, and the last of both?
    fn same_ends(&mut self, keys: &[Arc<Node>], art: &[Arc<Node>], effects: bool) -> bool {
        let ends = [(keys.first(), art.first()), (keys.last(), art.last())];
        ends.into_iter().all(|(key, end)| key.zip(end).is_some_and(|(k, e)| self.draws_alike(k, e, effects)))
    }

    /// Could the first of `keys` draw like the first of `art` once it is moved and turned, and the last of
    /// `keys` like the last of `art`? This looks at what neither changes: the opacity, the blend mode, the
    /// number of fills and strokes, that a path is one, and how its anchors lie to each other. A live shape
    /// can get other anchors, as its corners are cut again ([`crate::LiveShape::transform`]).
    fn same_ends_elsewhere(&self, keys: &[Arc<Node>], art: &[Arc<Node>]) -> bool {
        let ends = [(keys.first(), art.first()), (keys.last(), art.last())];
        ends.into_iter().all(|(key, end)| {
            key.zip(end).is_some_and(|(k, e)| {
                (k.visible, k.opacity, k.blend, k.isolate) == (e.visible, e.opacity, e.blend, e.isolate)
                    && k.appearance.items.len() == e.appearance.items.len()
                    && match (&k.kind, &e.kind) {
                        (NodeKind::Path { path, live: None, .. }, NodeKind::Path { path: p, .. }) => self.same_elsewhere(path, p),
                        (key, end) => matches!(key, NodeKind::Path { .. }) == matches!(end, NodeKind::Path { .. }),
                    }
            })
        })
    }

    /// Could each subpath of `a` be the one of `b` moved and turned, but for rounding? Its anchors are then as
    /// far from the first one as those of `b` are, and in the same directions from the farthest one as seen
    /// from there. A mirrored subpath has only the distances. Both ends of a distance can be off by as much
    /// as [`Self::near`] takes, also where all the anchors lie on one another.
    fn same_elsewhere(&self, a: &PathData, b: &PathData) -> bool {
        const OFF: f64 = 3e-6;
        let arm = |of: &craft_geom::SubPath, i: usize| of.anchors[i].p - of.anchors[0].p;
        a.subpaths.len() == b.subpaths.len()
            && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
                let count = a.anchors.len();
                let distances = self.takes(1)
                    && a.closed == b.closed
                    && count == b.anchors.len()
                    && (0..count).all(|i| self.takes(1) && (arm(a, i).hypot() - arm(b, i).hypot()).abs() <= OFF);
                if !distances {
                    return false;
                }
                let Some(far) = (0..count).max_by(|i, j| arm(a, *i).hypot().total_cmp(&arm(a, *j).hypot())) else { return true };
                let (x, y) = (arm(a, far), arm(b, far));
                (0..count).all(|i| {
                    let (p, q) = (arm(a, i), arm(b, i));
                    let off = OFF * (x.hypot() + p.hypot() + OFF);
                    self.takes(1) && (x.dot(p) - y.dot(q)).abs() <= off && (x.cross(p) - y.cross(q)).abs() <= off
                })
            })
    }

    /// The group that `blend` draws as ([`crate::live::blend_as_group_to_compare`]).
    fn grouped(&mut self, blend: &Node) -> Option<Arc<Node>> {
        let key = std::ptr::from_ref(blend);
        if let Some(group) = self.grouped.get(&key) {
            return group.clone();
        }
        // Each step is about as large as the objects of the keys are.
        let size = |key: &Node| {
            let (mut objects, mut anchors) = (0usize, 0usize);
            key.walk(&mut |c| {
                objects += 1;
                anchors = anchors.saturating_add(c.own_anchors());
            });
            1 + anchors.div_ceil(objects.max(1))
        };
        let each = blend.children().into_iter().flatten().map(|key| size(key)).max().unwrap_or(1);
        // Half of what is left stays for the comparisons.
        let takes = |objects: usize| {
            let steps = objects.saturating_mul(each);
            steps <= MAX_COMPARED.saturating_sub(self.compared.get()) / 2 && self.takes(steps)
        };
        let group = crate::live::blend_as_group_to_compare(blend, &takes).map(Arc::new);
        self.grouped.insert(key, group.clone());
        group
    }

    /// Are `a` and `b`, members of two Intertwine groups, raised in the same areas?
    fn raised_alike(&mut self, a: &Node, b: &Node) -> bool {
        if !self.takes(a.extras().intertwine_tiers.len().saturating_add(b.extras().intertwine_tiers.len())) {
            return false;
        }
        let (mut x, mut y) = (tier_areas(a), tier_areas(b));
        loop {
            match (x.next(), y.next()) {
                (None, None) => return true,
                (Some((tier, area)), Some((t, p))) if tier == t && self.near(area, p) => {}
                _ => return false,
            }
        }
    }

    /// Are the anchors of `a` and `b` in the same places, but for rounding?
    fn near(&self, a: &PathData, b: &PathData) -> bool {
        let points = |a: &Anchor| [a.p, a.h_in, a.h_out];
        let close = |a: &Anchor, b: &Anchor| points(a).iter().zip(points(b)).all(|(p, q)| p.distance(q) <= 1e-6);
        a.subpaths.len() == b.subpaths.len()
            && a.subpaths.iter().zip(&b.subpaths).all(|(a, b)| {
                self.takes(1)
                    && a.closed == b.closed
                    && a.anchors.len() == b.anchors.len()
                    && a.anchors.iter().zip(&b.anchors).all(|(a, b)| self.takes(1) && close(a, b))
            })
    }

    /// `n` with the values that it takes from its random Transform effects, when that changes it.
    fn settled(&mut self, n: &Node) -> Option<Arc<Node>> {
        self.settled.entry(std::ptr::from_ref(n)).or_insert_with(|| crate::random_transform::settled(n).map(Arc::new)).clone()
    }

    fn weight(&mut self, n: &Node) -> usize {
        *self.weights.entry(std::ptr::from_ref(n)).or_insert_with(|| comparison_steps(n))
    }
}

/// The steps to compare the kind and the paint of `n` with those of another object: one for each part of
/// variable length, and one for each block of the strings of its effects, which can hold whole images. Its
/// members are left out, and so are the anchors of a path, which [`Comparison::near`] counts.
fn comparison_steps(n: &Node) -> usize {
    const BLOCK: usize = 64;
    let anchors = n.path_data().map_or(0, |p| p.subpaths.len().saturating_add(p.anchor_count()));
    let look = &n.appearance;
    let effects = look.effects.iter().chain(look.items.iter().flat_map(|i| i.effects()));
    let strings = effects.map(|e| string_bytes(&e.params)).fold(0, usize::saturating_add);
    let paint = crate::blend::appearance_weight(look).saturating_sub(strings).saturating_add(strings / BLOCK);
    let placed = if is_placed(n) { crate::blend::extras_weight(n.extras()) } else { 0 };
    crate::blend::kind_weight(&n.kind).saturating_sub(anchors).saturating_add(paint).saturating_add(placed)
}

/// Is `n` a symbol instance or an image, which can draw what it places in other colors
/// ([`placed_alike`])?
fn is_placed(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Image(_))
}

/// Do `a` and `b`, two objects that are the same but for their other settings, draw what they place
/// alike: a symbol instance with the same changes to the objects of its art, stroke scale and Repeater
/// color, and an image with the same color given to it and the same colors hidden?
fn placed_alike(a: &Node, b: &Node) -> bool {
    let (x, y) = (a.extras(), b.extras());
    !is_placed(a)
        || (x.symbol_overrides == y.symbol_overrides
            && a.art_stroke_scale() == b.art_stroke_scale()
            && x.repeater_color == y.repeater_color
            && x.colorize == y.colorize
            && (x.colorize_overprint, x.colorize_opaque) == (y.colorize_overprint, y.colorize_opaque)
            && x.color_mask == y.color_mask)
}

/// The bytes of the strings in `v`, without the names of its fields.
fn string_bytes(v: &serde_json::Value) -> usize {
    match v {
        serde_json::Value::Array(a) => a.iter().map(string_bytes).fold(0, usize::saturating_add),
        serde_json::Value::Object(m) => m.values().map(string_bytes).fold(0, usize::saturating_add),
        serde_json::Value::String(s) => s.len(),
        _ => 0,
    }
}

/// Do two objects of kinds `a` and `b`, which hold members, draw members that are the same alike? The
/// stored matches of a blend are left out, as they name its keys by their ids and are worked out from
/// them when they are missing. The effects on the boundary of a Repeater count if `effects` says so.
fn same_options(a: &NodeKind, b: &NodeKind, effects: bool) -> bool {
    match (a, b) {
        (NodeKind::Compound { rule, .. }, NodeKind::Compound { rule: r, .. }) => rule == r,
        (NodeKind::Blend { spec: a, .. }, NodeKind::Blend { spec: b, .. }) => {
            (a.spacing, a.orientation, a.ease, a.color_shift) == (b.spacing, b.orientation, b.ease, b.color_shift)
                && (&a.spine, &a.key_anchors, &a.starts) == (&b.spine, &b.key_anchors, &b.starts)
                && (a.no_spine, a.rings, a.stroke_edges) == (b.no_spine, b.rings, b.stroke_edges)
        }
        (NodeKind::Envelope { kind, fidelity, options, frame, .. }, NodeKind::Envelope { kind: k, fidelity: f, options: o, frame: r, .. }) => {
            kind == k && fidelity == f && options == o && frame == r
        }
        (NodeKind::Repeat(a), NodeKind::Repeat(b)) => {
            let plain = |kind: &RepeatKind| {
                let mut kind = kind.clone();
                if let RepeatKind::Repeater(grid) = &mut kind
                    && let Some(distortion) = grid.boundary_distortion.as_deref_mut()
                {
                    distortion.effects.clear();
                }
                kind
            };
            a.kind == b.kind || (!effects && plain(&a.kind) == plain(&b.kind))
        }
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

/// Do `a` and `b` hold the same fills and strokes, as many of them below the contents, and the same
/// effects if `effects` says so?
fn looks_alike(a: &Appearance, b: &Appearance, effects: bool) -> bool {
    (!effects || a.effects == b.effects)
        && a.items.len() == b.items.len()
        && a.contents_at() == b.contents_at()
        && a.items.iter().zip(&b.items).all(|(x, y)| x == y || (!effects && paints_alike(x, y)))
}

/// Are `a` and `b` the same fill or stroke but for their effects?
fn paints_alike(a: &AppearanceItem, b: &AppearanceItem) -> bool {
    let plain = |item: &AppearanceItem| {
        let mut item = item.clone();
        item.effects_mut().clear();
        item
    };
    plain(a) == plain(b)
}

/// Make evaluated art `n` art of a document. The copies of raised members keep their marks
/// ([`crate::NodeExtras::raised_copy`]) in an object that `takes_shapes` says takes its members as
/// shapes, which adds no shapes for them each time it is evaluated, as for the copies of a live Intertwine.
/// They keep them everywhere in `n` while [`MarkRaised`] asks for marks, since `n` is then made for such
/// an object around it. Other objects only draw the copies, which lose their marks and are clip groups
/// like others in a document. Opacity masks are settled as art of their own. While [`KeepRaised`] is
/// held, all marks stay.
pub fn settle_raised_copies(n: &mut Node, takes_shapes: fn(&Node) -> bool) {
    fn marked(n: &Node) -> bool {
        n.extras().raised_copy || n.extras().mask.as_deref().is_some_and(|m| marked(&m.art)) || n.children().into_iter().flatten().any(|c| marked(c))
    }
    fn settle(n: &mut Node, takes_shapes: fn(&Node) -> bool, taken: bool) {
        if !taken && n.extras().raised_copy {
            n.extras_mut().raised_copy = false;
        }
        if n.extras().mask.as_deref().is_some_and(|m| marked(&m.art))
            && let Some(mask) = n.extras_mut().mask.as_mut()
        {
            settle(Arc::make_mut(&mut mask.art), takes_shapes, false);
        }
        let taken = taken || takes_shapes(n);
        for c in n.children_mut().into_iter().flatten().filter(|c| marked(c)) {
            settle(Arc::make_mut(c), takes_shapes, taken);
        }
    }
    if !KEEP_RAISED.get() && marked(n) {
        settle(n, takes_shapes, MarkRaised::on());
    }
}

/// The areas where `n` is drawn over other members of its Intertwine group, each with its tier
/// (1 and up); empty ones are left out.
pub fn tier_areas(n: &Node) -> impl Iterator<Item = (usize, &PathData)> {
    let e = n.extras();
    e.intertwine
        .as_deref()
        .map(|a| (1, a))
        .into_iter()
        .chain(e.intertwine_tiers.iter().enumerate().map(|(k, a)| (k + 2, a)))
        .filter(|(_, a)| !a.is_empty())
}

/// The tier `n` is drawn at at `p`: the highest tier whose area holds `p` (0: none does).
pub fn tier_at(n: &Node, p: Point) -> usize {
    tier_areas(n).filter(|(_, a)| fill_contains(&a.to_bezpath(), FillRule::NonZero, p)).map(|(t, _)| t).max().unwrap_or(0)
}

/// The members of an Intertwine group evaluated as plain art: the members (ids kept), then, for
/// each tier from 1 up, each member with an area of that tier, as a clip group of that area
/// around a copy of it (ids 0: generated art). A copy draws what its member draws: a Transform effect
/// with Random on, whose shares of its values follow from the object's id, holds the values that the
/// member takes ([`crate::random_transform`]). A blend of keys with such effects that does not fit the
/// limit on generated objects or a placement limit stays a blend in the copy, where its keys take the
/// shares of id 0.
pub fn expand(children: &[Arc<Node>]) -> Vec<Node> {
    expand_budgeted(children, None)
}

/// [`expand`], with the objects of the blends in the copies that become groups of their keys and steps
/// ([`crate::random_transform`]) taken by `charge`. A blend it refuses stays a blend. What `charge` took
/// for a blend that stays one is not given back.
pub fn expand_charging_blends(children: &[Arc<Node>], charge: &dyn Fn(usize) -> bool) -> Vec<Node> {
    expand_with(children, None, Some(BlendRoom { charge, give_back: &|_| {}, hidden: false }))
}

/// [`expand`] with the ids of each member and of the objects in it kept in its raised copies too, so
/// a click on raised art finds the member it is drawn from. The clip groups and their areas have
/// id 0.
pub fn expand_keeping_ids(children: &[Arc<Node>]) -> Vec<Node> {
    expand_with(children, None, None)
}

/// Reserve each original member and each tier copy before building the expanded art.
pub(crate) fn expand_budgeted(children: &[Arc<Node>], reserve: Option<&dyn Fn(usize) -> bool>) -> Vec<Node> {
    // What the evaluation running here has left once it takes the group with its raised copies.
    let room = || {
        let made = children.iter().fold(1usize, |total, child| {
            let raised = if child.visible { tier_areas(child).count() } else { 0 };
            let count = child.count();
            total.saturating_add(count).saturating_add(raised.saturating_mul(count.saturating_add(2)))
        });
        crate::live::generation_left().unwrap_or_else(crate::live::max_generated).saturating_sub(made)
    };
    let left: Cell<Option<usize>> = Cell::new(None);
    // `reserve` cannot give objects back: what it took for a blend that stays a blend pays for the next.
    let paid = Cell::new(0usize);
    let charge = |count: usize| {
        let Some(rest) = left.get().unwrap_or_else(room).checked_sub(count) else { return false };
        // A placement limit that is asked for more than it has left refuses all the art.
        if count > crate::live::placement_left() {
            return false;
        }
        let prepaid = paid.get().min(count);
        if !reserve.is_none_or(|charge| charge(count - prepaid)) {
            return false;
        }
        paid.set(paid.get() - prepaid);
        left.set(Some(rest));
        true
    };
    let give_back = |count: usize| {
        left.set(left.get().map(|rest| rest.saturating_add(count)));
        paid.set(paid.get().saturating_add(count));
    };
    expand_with(children, reserve, Some(BlendRoom { charge: &charge, give_back: &give_back, hidden: false }))
}

/// [`expand_budgeted`], whose raised copies have id 0 with `blends`, which takes the objects of the
/// blends that become groups in them, and keep their ids without it.
fn expand_with(children: &[Arc<Node>], reserve: Option<&dyn Fn(usize) -> bool>, blends: Option<BlendRoom>) -> Vec<Node> {
    let mut over = Vec::new();
    for (i, child) in children.iter().enumerate() {
        let count = reserve.map_or(0, |_| child.count_with_masks());
        if !reserve.is_none_or(|charge| charge(count)) {
            return vec![];
        }
        if child.visible {
            for (tier, area) in tier_areas(child) {
                if !reserve.is_none_or(|charge| charge(2 + count)) {
                    return vec![];
                }
                over.push((tier, i, area));
            }
        }
    }
    let mut out: Vec<Node> = children.iter().map(|c| plain(c)).collect();
    over.sort_by_key(|(t, i, _)| (*t, *i));
    for (_, i, area) in over {
        let Some(c) = children.get(i) else { continue };
        let mut clip = Node::new(NodeId(0), NodeKind::Path { path: area.clone(), rule: FillRule::NonZero, live: None, clipping: true, guide: false });
        clip.appearance = crate::Appearance::default().into();
        let mut copy = plain(c);
        if let Some(room) = blends {
            crate::random_transform::settle_deep(&mut copy, room);
            zero_ids(&mut copy);
        }
        let mut raised = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(copy)], clip: true });
        if MARK_RAISED.get() {
            raised.extras_mut().raised_copy = true;
        }
        out.push(raised);
    }
    out
}

/// Reserve the members, raised copies and their clips before expanding, with the anchors of each
/// area that clips where the placement budget counts them.
pub(crate) fn expand_bounded(
    children: &[Arc<Node>],
    reserve: impl FnOnce(usize) -> bool,
    budget: Option<&dyn Fn(usize) -> bool>,
) -> Option<Vec<Node>> {
    let cost = children.iter().fold(0usize, |total, child| {
        let areas = area_anchors(child);
        // The expansion's members and copies do not keep the child's own areas.
        let member = crate::live::placement_size(child).saturating_sub(areas);
        let (raised, clips) = if child.visible { (tier_areas(child).count(), areas) } else { (0, 0) };
        total.saturating_add(member).saturating_add(raised.saturating_mul(member.saturating_add(2))).saturating_add(clips)
    });
    reserve(cost).then(|| expand_budgeted(children, budget))
}

/// The anchors of the Intertwine areas of `n`, where the placement budget counts anchors (0 otherwise).
pub(crate) fn area_anchors(n: &Node) -> usize {
    if !crate::live::placement_counts_anchors() {
        return 0;
    }
    tier_areas(n).fold(0, |total, (_, area)| total.saturating_add(area.anchor_count()))
}

/// `n` without its Intertwine areas (the expansion is plain art).
fn plain(n: &Node) -> Node {
    let mut n = n.clone();
    if n.extras().intertwine.is_some() || !n.extras().intertwine_tiers.is_empty() {
        let mut e = n.extras_mut();
        e.intertwine = None;
        e.intertwine_tiers = Vec::new();
    }
    n
}

fn zero_ids(n: &mut Node) {
    n.resolve_blend_matches();
    n.id = NodeId(0);
    for c in n.children_mut().into_iter().flatten() {
        zero_ids(Arc::make_mut(c));
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};

    use super::*;

    fn square(id: u64, x: f64) -> Arc<Node> {
        Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), crate::Appearance::default()))
    }

    /// Two anchors on one another, or apart by less than a turn rounds them, are the same subpath elsewhere:
    /// so short an arm has no direction to compare. A subpath of another length is not.
    #[test]
    fn a_subpath_of_no_length_is_the_same_elsewhere() {
        let line = |x: f64| PathData::single(craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(x, 0.0)], false));
        let steps = Cell::new(0);
        let comparison = Comparison::new(&steps);
        for (a, b, same) in [(0.0, 1e-9, true), (1e-9, 0.0, true), (0.0, 0.0, true), (0.0, 1.0, false)] {
            assert_eq!(comparison.same_elsewhere(&line(a), &line(b)), same, "{a} and {b}");
        }
    }

    /// A marked copy that is the clipping path stays also where it is not the first member, and the
    /// first member goes when it is a copy.
    #[test]
    fn dropping_raised_copies_keeps_the_marked_clipping_path() {
        let copy = |id, clips| {
            let mut n = (*square(id, 0.0)).clone();
            n.extras_mut().raised_copy = true;
            n.set_clipping_path(clips);
            Arc::new(n)
        };
        let mut group = Node::group(NodeId(9), vec![copy(1, false), square(2, 5.0), copy(3, true)]);
        if let NodeKind::Group { clip, .. } = &mut group.kind {
            *clip = true;
        }
        let left = without_raised_copies(&group);
        let ids: Vec<_> = left.children().unwrap().iter().map(|n| n.id).collect();
        assert_eq!(ids, [NodeId(2), NodeId(3)]);
    }

    #[test]
    fn members_without_areas_expand_to_themselves() {
        let kids = vec![square(1, 0.0), square(2, 5.0)];
        let out = expand(&kids);
        assert_eq!(out.len(), 2);
        assert_eq!(out.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(1), NodeId(2)]);
    }

    #[test]
    fn review_intertwine_placement_reserves_raised_copies_and_clips() {
        let mut raised = (*square(1, 0.0)).clone();
        raised.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let mut hidden = raised.clone();
        hidden.visible = false;
        let children = vec![Arc::new(raised), Arc::new(hidden), square(3, 5.0)];
        let expected = expand(&children);
        let cost = expected.iter().map(Node::count_with_masks).sum::<usize>();
        let placed = expand_bounded(&children, |required| required <= cost, None).unwrap();
        assert_eq!(placed, expected);
        assert!(expand_bounded(&children, |required| required < cost, None).is_none());
    }

    #[test]
    fn a_member_with_an_area_is_drawn_again_clipped_to_it_on_top() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let out = expand(&kids);
        assert_eq!(out.len(), 3, "both members, then the raised copy");
        assert!(out.iter().all(|n| n.extras().intertwine.is_none()), "the expansion is plain art");
        let NodeKind::Group { children, clip: true } = &out[2].kind else { panic!("a clip group: {:?}", out[2].kind) };
        assert!(matches!(children[0].kind, NodeKind::Path { clipping: true, .. }));
        assert_eq!(children[1].path_data(), kids[0].path_data());
        assert_eq!((out[2].id, children[1].id), (NodeId(0), NodeId(0)), "generated art has no ids of its own");
    }

    /// The copy of a raised member is marked while marks are asked for, also by an outer guard when an
    /// inner one is dropped.
    #[test]
    fn raised_copies_are_marked_while_asked() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let marks = || expand(&kids).iter().map(|n| n.extras().raised_copy).collect::<Vec<_>>();
        assert_eq!(marks(), [false, false, false]);
        {
            let _outer = MarkRaised::enter();
            {
                let _inner = MarkRaised::enter();
                assert_eq!(marks(), [false, false, true]);
            }
            assert_eq!(marks(), [false, false, true]);
        }
        assert_eq!(marks(), [false, false, false]);
    }

    /// Marked copies can be taken out of art. In art of a document they stay, marked in an object that
    /// takes shapes and without their marks elsewhere and in opacity masks.
    #[test]
    fn marked_copies_keep_their_marks_where_shapes_are_taken() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let marked = || {
            let _marks = MarkRaised::enter();
            Node::group(NodeId(3), expand(&[Arc::new(a.clone()), square(2, 5.0)]).into_iter().map(Arc::new).collect())
        };
        let mut n = Node::group(NodeId(4), vec![Arc::new(marked()), square(5, 20.0)]);
        n.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(marked(), true)));
        let count = |n: &Node| {
            let (mut objects, mut marks) = (0, 0);
            crate::swatches::walk_with_masks(n, &mut |c| {
                objects += 1;
                marks += usize::from(c.extras().raised_copy);
            });
            (objects, marks)
        };
        // The group, its square, and in it and in the mask a group of two squares and the clip group
        // of a path and a copy.
        assert_eq!(count(&n), (14, 2));
        // The mask is not part of the art that shapes are taken from.
        assert_eq!(count(&without_raised_copies(&n)), (11, 1));
        // The clip group in an object that takes shapes keeps its mark, at any depth. The one in the
        // mask of that object loses it.
        let mut taken = n.clone();
        settle_raised_copies(&mut taken, |n| n.id == NodeId(4));
        assert_eq!(count(&taken), (14, 1));
        assert!(matches!(without_raised_copies(&taken), Cow::Owned(_)), "the mark left is in the group");
        // So does art made for such an object around it.
        let mut made = n.clone();
        {
            let _marks = MarkRaised::enter();
            settle_raised_copies(&mut made, |_| false);
        }
        assert_eq!(made, taken);
        // Art of a symbol, a pattern or a mask keeps every mark.
        {
            let _keep = KeepRaised::enter();
            settle_raised_copies(&mut n, |_| false);
        }
        assert_eq!(count(&n), (14, 2));
        settle_raised_copies(&mut n, |_| false);
        assert_eq!(count(&n), (14, 0));
        assert!(matches!(without_raised_copies(&n), Cow::Borrowed(_)));
    }

    /// A marked copy that is the clipping path of a clip group stays, so the group still clips by it. One
    /// that the group clips goes.
    #[test]
    fn a_marked_copy_that_clips_a_group_is_not_taken_out() {
        let marked = |id: u64| {
            let mut copy = Node::group(NodeId(id), vec![square(id + 1, 0.0), square(id + 2, 5.0)]);
            if let NodeKind::Group { clip, .. } = &mut copy.kind {
                *clip = true;
            }
            copy.extras_mut().raised_copy = true;
            Arc::new(copy)
        };
        let clipped = |rest: Vec<Arc<Node>>| {
            let children = std::iter::once(marked(10)).chain(rest).collect();
            Node::group(NodeId(1), vec![Arc::new(Node::new(NodeId(2), NodeKind::Group { children, clip: true }))])
        };
        assert!(matches!(without_raised_copies(&clipped(vec![square(3, 0.0)])), Cow::Borrowed(_)));
        assert_eq!(*without_raised_copies(&clipped(vec![marked(20), square(3, 0.0)])), clipped(vec![square(3, 0.0)]));
    }

    /// The expansion that keeps ids is the plain one, with the raised copy under its member's id.
    #[test]
    fn a_raised_copy_can_keep_its_members_id() {
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        let kids = vec![Arc::new(a), square(2, 5.0)];
        let mut out = expand_keeping_ids(&kids);
        assert_eq!(out.iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(1), NodeId(2), NodeId(0)]);
        assert_eq!(out[2].children().unwrap().iter().map(|n| n.id).collect::<Vec<_>>(), [NodeId(0), NodeId(1)], "the area, then the copy");
        zero_ids(&mut out[2]);
        assert_eq!(out, expand(&kids));
    }

    /// `n` with a Transform effect that moves it up to 30 pt to the right at random.
    fn moved(n: &Node) -> Arc<Node> {
        let mut n = n.clone();
        n.appearance.effects =
            vec![crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30, "random": true}), visible: true }];
        Arc::new(n)
    }

    /// The move of the effect of `n`, which is fixed.
    fn fixed_move(n: &Node) -> f64 {
        let p = &n.appearance.effects[0].params;
        assert_eq!(p["random"], serde_json::json!(false));
        p["moveH"].as_f64().unwrap()
    }

    fn raise(mut n: Node) -> Arc<Node> {
        n.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0))));
        Arc::new(n)
    }

    /// The copy of the first of `out`, two members with one raised copy.
    fn raised_copy(out: &[Node]) -> &Node {
        assert_eq!(out.len(), 3);
        &out[2].children().unwrap()[1]
    }

    /// A raised copy, and what it holds at any depth, takes the random moves of the objects it is
    /// copied from, by their ids. The members keep Random.
    #[test]
    fn a_raised_copy_takes_the_random_moves_of_its_member() {
        use crate::random_transform::share;

        let inner = Node::new(NodeId(5), NodeKind::Intertwine { children: vec![moved(&square(6, 0.0)), square(7, 5.0)] });
        let member = moved(&Node::group(NodeId(4), vec![moved(&square(1, 0.0)), Arc::new(inner)]));
        let out = expand(&[raise(Node::clone(&member)), square(2, 5.0)]);
        assert_eq!(out[0].appearance, member.appearance, "the member keeps Random");
        let copy = raised_copy(&out);
        let path: &Node = &copy.children().unwrap()[0];
        let nested: &Node = &copy.children().unwrap()[1].children().unwrap()[0];
        for (n, id) in [(copy, 4), (path, 1), (nested, 6)] {
            assert_eq!(n.id, NodeId(0));
            assert!((fixed_move(n) - 30.0 * share(id, 2)).abs() < 1e-9, "of object {id}");
        }
    }

    /// In a raised copy, a blend whose keys move at random is the group of its keys, with their own
    /// moves, and of its steps, with those of generated art. It stays a blend when its objects are
    /// refused, and one without Random stays a blend.
    #[test]
    fn a_raised_blend_takes_the_random_moves_of_its_keys_and_steps() {
        use crate::random_transform::share;

        let blend = |a: Arc<Node>, b: Arc<Node>| {
            let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
            [raise(Node::new(NodeId(4), NodeKind::Blend { children: vec![a, b], spec: Box::new(spec) })), square(3, 5.0)]
        };
        let random = blend(moved(&square(1, 0.0)), moved(&square(2, 40.0)));
        let out = expand(&random);
        let copy = raised_copy(&out);
        assert!(matches!(copy.kind, NodeKind::Group { clip: false, .. }));
        let moves: Vec<f64> = copy.children().unwrap().iter().map(|n| fixed_move(n)).collect();
        let want = [share(1, 2), share(0, 2), share(2, 2)];
        assert_eq!(moves.len(), want.len());
        assert!(moves.iter().zip(want).all(|(m, share)| (m - 30.0 * share).abs() < 1e-9), "{moves:?}");
        let made = Cell::new(0);
        let count = |n: usize| {
            made.set(made.get() + n);
            true
        };
        assert_eq!((expand_charging_blends(&random, &count), made.get()), (out, 3));
        let refused = expand_charging_blends(&random, &|_| false);
        assert!(matches!(raised_copy(&refused).kind, NodeKind::Blend { .. }));
        // The group, its two members and the copy in its clip group are 10 objects, and the blend adds 3.
        for (limit, grouped) in [(12, false), (13, true)] {
            let out = crate::live::with_generation_budget(limit, || expand(&random));
            assert_eq!(matches!(raised_copy(&out).kind, NodeKind::Group { .. }), grouped, "with room for {limit} objects");
        }
        let mut hidden = Node::clone(&random[0]);
        hidden.extras_mut().intertwine = None;
        hidden.visible = false;
        let group = [raise(Node::group(NodeId(9), vec![Arc::new(hidden)])), square(3, 5.0)];
        made.set(0);
        let out = expand_charging_blends(&group, &count);
        assert!(matches!(raised_copy(&out).children().unwrap()[0].kind, NodeKind::Blend { .. }));
        assert_eq!(made.get(), 0, "a hidden blend makes nothing");
        let plain = expand(&blend(square(1, 0.0), square(2, 40.0)));
        assert!(matches!(raised_copy(&plain).kind, NodeKind::Blend { .. }));
    }

    /// A random blend that does not fit takes nothing from the room of the next one: neither from the
    /// generation limit, nor from the objects its caller reserves, nor from a placement limit.
    #[test]
    fn a_refused_random_blend_leaves_its_room_to_the_next() {
        let blend = |id: u64, steps: u32| {
            let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(steps), ..Default::default() };
            let keys = vec![moved(&square(id + 1, 0.0)), moved(&square(id + 2, 40.0))];
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(spec) }))
        };
        let children = [raise(Node::group(NodeId(9), vec![blend(10, 10), blend(20, 1)])), square(3, 5.0)];
        let grouped =
            |out: &[Node]| raised_copy(out).children().unwrap().iter().map(|n| matches!(n.kind, NodeKind::Group { .. })).collect::<Vec<_>>();
        // The group, its two members and the copy in its clip group are 18 objects. The first blend asks
        // for its 2 keys and then for 10 steps, and the second for 3 objects in all.
        for (limit, second) in [(20, false), (21, true)] {
            let out = crate::live::with_generation_budget(limit, || expand(&children));
            assert_eq!(grouped(&out), [false, second], "with room for {limit} objects");
        }
        let reserved = Cell::new(0);
        let reserve = |count: usize| {
            reserved.set(reserved.get() + count);
            true
        };
        let out = crate::live::with_generation_budget(21, || expand_budgeted(&children, Some(&reserve)));
        assert_eq!((grouped(&out), reserved.get()), (vec![false, true], 20), "the members, the copy and the second blend");
        // A placement limit takes the second blend alone. One without room for it keeps the art.
        for (limit, second, rest) in [(100, true, 97), (2, false, 2)] {
            let mut left = limit;
            let placed = crate::live::with_placement_work(&mut left, || (crate::live::with_generation_budget(21, || expand(&children)), 0));
            assert_eq!((grouped(&placed.unwrap().0), left), (vec![false, second], rest), "with {limit} objects to place");
        }
    }

    #[test]
    fn a_refused_tier_is_charged_before_any_art_is_copied() {
        let mut child = (*square(1, 0.0)).clone();
        child.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        child.extras_mut().mask = Some(Box::new(crate::OpacityMask::new((*square(2, 0.0)).clone(), true)));
        let mask = child.extras().mask.as_ref().unwrap().art.clone();
        let children = [Arc::new(child)];
        let ordinary = expand(&children);
        let exact = ordinary.iter().map(Node::count_with_masks).sum::<usize>();
        for budget in [exact, exact - 1] {
            let left = std::cell::Cell::new(budget);
            let original_refs = Arc::strong_count(&mask);
            let charge = |cost| {
                assert_eq!(Arc::strong_count(&mask), original_refs, "the mask has not been copied");
                left.get().checked_sub(cost).is_some_and(|n| {
                    left.set(n);
                    true
                })
            };
            let art = expand_budgeted(&children, Some(&charge));
            if budget == exact {
                assert_eq!(art, ordinary);
                assert_eq!(left.get(), 0);
            } else {
                assert!(art.is_empty());
            }
        }
    }

    #[test]
    fn copies_are_drawn_tier_by_tier() {
        let over = || shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0));
        // The lower member at tier 2, the upper one at tier 1: the lower one ends on top.
        let mut a = (*square(1, 0.0)).clone();
        a.extras_mut().intertwine_tiers = vec![over()];
        let mut b = (*square(2, 5.0)).clone();
        b.extras_mut().intertwine = Some(Box::new(over()));
        let kids = vec![Arc::new(a), Arc::new(b)];
        assert_eq!((tier_at(&kids[0], Point::new(7.0, 5.0)), tier_at(&kids[1], Point::new(7.0, 5.0))), (2, 1));
        assert_eq!(tier_at(&kids[0], Point::new(2.0, 5.0)), 0);
        let out = expand(&kids);
        assert_eq!(out.len(), 4, "both members, then the copy of tier 1, then the one of tier 2");
        assert!(out.iter().all(|n| n.extras().intertwine.is_none() && n.extras().intertwine_tiers.is_empty()), "the expansion is plain art");
        let copied = |n: &Node| match &n.kind {
            NodeKind::Group { children, clip: true } => children[1].path_data().cloned(),
            k => panic!("a clip group: {k:?}"),
        };
        assert_eq!(copied(&out[2]).as_ref(), kids[1].path_data());
        assert_eq!(copied(&out[3]).as_ref(), kids[0].path_data());
    }

    /// The marked copies are found among the members they are drawn from, also beside other objects and
    /// after a rename, a new id and a rounding error. A copy that is hidden, or whose member has other
    /// paint or points since, belongs to none of them.
    #[test]
    fn copies_are_matched_to_the_members_they_draw() {
        let raised = |n: Arc<Node>| {
            let mut n = Arc::unwrap_or_clone(n);
            n.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
            Arc::new(n)
        };
        let art = {
            let _marks = MarkRaised::enter();
            expand(&[square(1, 0.0), raised(square(2, 5.0)), raised(square(3, 8.0))])
        };
        assert_eq!(art.len(), 5, "three members and two copies");
        let mut list: Vec<Arc<Node>> = [vec![(*square(9, 40.0)).clone()], art].concat().into_iter().map(Arc::new).collect();
        list.push(square(10, 50.0));
        let runs = |list: &[Arc<Node>]| raised_runs(list, &Cell::new(0)).into_iter().map(|r| (r.members, r.copies)).collect::<Vec<_>>();
        let all = [(2..4, vec![(4, 2), (5, 3)])];
        assert_eq!(runs(&list), all);
        // The same once a document holds the copies, with the areas on top.
        let mut held = list.clone();
        held.iter_mut().for_each(|n| Arc::make_mut(n).put_clipping_paths(crate::ClippingPathAt::Top));
        assert_eq!((raised_art_index(&list[4]), raised_art_index(&held[4])), (Some(1), Some(0)));
        assert_eq!(runs(&held), all);
        let changed = |change: &dyn Fn(&mut Node)| {
            let mut list = list.clone();
            change(Arc::make_mut(&mut list[2]));
            runs(&list)
        };
        assert_eq!(changed(&|n| (n.id, n.name) = (NodeId(77), Some("Renamed".into()))), all);
        assert_eq!(changed(&|n| n.path_data_mut().unwrap().subpaths[0].anchors[0].p.x += 1e-9), all);
        let one = [(3..4, vec![(5, 3)])];
        assert_eq!(changed(&|n| n.path_data_mut().unwrap().subpaths[0].anchors[0].p.x += 1.0), one);
        assert_eq!(changed(&|n| n.opacity = 0.5), one);
        assert_eq!(changed(&|n| n.appearance.items.push(AppearanceItem::Fill(crate::FillLayer::new(crate::color::Paint::None)))), one);
        // An object moved between the copies is below the second one only.
        let mut between = list.clone();
        between.insert(5, square(11, 60.0));
        assert_eq!(runs(&between), [(2..4, vec![(4, 2)]), (2..6, vec![(6, 3)])]);
        Arc::make_mut(&mut list[4]).visible = false;
        assert_eq!(runs(&list), one);
    }

    /// Of two members with the same path and paint, a copy belongs to the one that has its effects too,
    /// whose random move it holds as a fixed one. The copy of a blend of keys that move at random, a
    /// group, belongs to the blend.
    #[test]
    fn a_copy_belongs_to_the_member_with_its_effects() {
        let found = |members: &[Arc<Node>]| copies_among(&marked_art(members), &Cell::new(0));
        let plain = || square(1, 0.0);
        assert_eq!(found(&[plain(), raise(Node::clone(&moved(&square(2, 0.0)))), square(3, 5.0)]), [(3, 1)]);
        assert_eq!(found(&[moved(&square(1, 0.0)), raise(Node::clone(&square(2, 0.0))), square(3, 5.0)]), [(3, 1)]);
        let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(1), ..Default::default() };
        let keys = vec![moved(&square(1, 0.0)), moved(&square(2, 40.0))];
        let blend = Node::new(NodeId(4), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        assert_eq!(found(&[plain(), raise(blend), square(3, 5.0)]), [(3, 1)]);
        // The values are worked out once for all copies that a member is compared with.
        let used = Cell::new(0);
        let mut comparison = Comparison::new(&used);
        let member = moved(&square(2, 0.0));
        let first = comparison.settled(&member).unwrap();
        assert!(Arc::ptr_eq(&first, &comparison.settled(&member).unwrap()));
    }

    /// A Repeater in the source of a repeat keeps Random in a copy, for the effects on its boundary too.
    /// The copy belongs to the repeat, whose own Repeater takes the values by its id.
    #[test]
    fn a_copy_belongs_to_the_repeat_with_a_random_boundary_in_it() {
        let mut inner = crate::RepeatSpec::repeater(vec![square(1, 0.0)], square(2, 0.0));
        let RepeatKind::Repeater(grid) = &mut inner.kind else { panic!("a Repeater") };
        let effects = moved(&square(3, 0.0)).appearance.effects.clone();
        grid.boundary_distortion = Some(Box::new(crate::repeater::BoundaryDistortion { outline: None, effects }));
        let inner = Arc::new(Node::new(NodeId(4), NodeKind::Repeat(inner)));
        let outer = crate::RepeatSpec::repeater(vec![inner], square(5, 0.0));
        let art = marked_art(&[raise(Node::new(NodeId(6), NodeKind::Repeat(outer))), square(7, 5.0)]);
        assert_eq!(copies_among(&art, &Cell::new(0)), [(2, 0)]);
    }

    /// Of two repeats that differ only in the random move of the path they repeat, a copy belongs to the one
    /// with its settings, which both of them keep as they are.
    #[test]
    fn a_copy_belongs_to_the_repeat_with_its_random_source() {
        let repeat = |id: u64, by: f64| {
            let mut source = Node::clone(&moved(&square(id + 1, 0.0)));
            source.appearance.effects[0].params["moveH"] = by.into();
            Node::new(NodeId(id), NodeKind::Repeat(crate::RepeatSpec::repeater(vec![Arc::new(source)], square(id + 2, 0.0))))
        };
        let art = marked_art(&[Arc::new(repeat(10, 10.0)), raise(repeat(20, 30.0)), square(3, 5.0)]);
        assert_eq!(copies_among(&art, &Cell::new(0)), [(3, 1)]);
    }

    /// The copy of a blend whose spine turns its last key belongs to that blend, and not to one below it
    /// that keeps the direction of its keys. A last key whose round corners are cut again as it is turned,
    /// because a file stored a scale with it, belongs to that blend too.
    #[test]
    fn a_copy_belongs_to_the_blend_whose_spine_turns_its_keys() {
        use crate::live::{BlendOrientation, BlendSpacing, BlendSpec};
        let round = crate::LiveShape::Rectangle {
            w: 10.0,
            h: 10.0,
            radii: [3.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: craft_geom::Affine::new([2.0, 0.0, 0.0, 1.0, 40.0, 0.0]),
        };
        let blend = |id: u64, orientation: BlendOrientation, live: bool| {
            let bent = [Point::new(5.0, 5.0), Point::new(25.0, -35.0), Point::new(45.0, 5.0)];
            let spine = PathData::single(craft_geom::SubPath::polyline(&bent, false));
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), orientation, spine: Some(spine), key_anchors: vec![0, 2], ..Default::default() };
            let mut last = Node::clone(&square(id + 2, 40.0));
            if live {
                last = Node::path(last.id, round.to_path(), crate::Appearance::default());
                if let NodeKind::Path { live, .. } = &mut last.kind {
                    *live = Some(Box::new(round.clone()));
                }
            }
            let keys = vec![moved(&square(id + 1, 0.0)), Arc::new(last)];
            Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(spec) })
        };
        for live in [false, true] {
            let turned = raise(blend(20, BlendOrientation::AlignToPath, live));
            let members = [Arc::new(blend(10, BlendOrientation::AlignToPage, live)), turned, square(3, 5.0)];
            let art = marked_art(&members);
            let last = |n: &Node| n.children().unwrap().last().unwrap().path_data().unwrap().subpaths[0].clone();
            let (key, copied) = (last(&members[1]), last(&art[3].children().unwrap()[1]));
            assert!(copied.anchors[0].p.distance(key.anchors[0].p) > 1.0, "the copy holds the turned key");
            let width = |of: &craft_geom::SubPath| of.anchors[0].p.distance(of.anchors[1].p);
            assert_eq!((width(&copied) - width(&key)).abs() > 0.1, live, "the corners are cut again");
            assert_eq!(copies_among(&art, &Cell::new(0)), [(3, 1)], "live shape: {live}");
        }
    }

    /// A member whose effect holds an image as text has room for its copy.
    #[test]
    fn a_copy_belongs_to_a_member_whose_effect_holds_an_image() {
        let mut glass = Node::clone(&square(1, 0.0));
        let params = serde_json::json!({"textureImage": "A".repeat(MAX_COMPARED)});
        glass.appearance.effects = vec![crate::Effect { id: "distort.glass".into(), params, visible: true }];
        let used = Cell::new(0);
        assert_eq!(copies_among(&marked_art(&[raise(glass), square(2, 5.0)]), &used), [(2, 0)]);
        assert!(used.get() > MAX_COMPARED / 64, "{} steps count the text", used.get());
    }

    /// The expansion of `members` with their copies marked.
    fn marked_art(members: &[Arc<Node>]) -> Vec<Arc<Node>> {
        let _marks = MarkRaised::enter();
        expand(members).into_iter().map(Arc::new).collect()
    }

    /// The copies that [`raised_runs`] finds in `art`, each with its member.
    fn copies_among(art: &[Arc<Node>], compared: &Cell<usize>) -> Vec<(usize, usize)> {
        raised_runs(art, compared).into_iter().flat_map(|r| r.copies).collect()
    }

    /// The copy of a live object belongs to no member once the options of that object, or the areas raised
    /// inside it, are changed apart from the copy.
    #[test]
    fn a_copy_belongs_to_no_member_with_other_options() {
        use crate::live::{BlendSpacing, BlendSpec, EnvelopeKind, WARP_NET};
        type Change = fn(&mut Node);
        let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: WARP_NET };
        let envelope = NodeKind::Envelope {
            content: vec![square(1, 0.0)],
            kind: Box::new(warp),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(craft_geom::Affine::IDENTITY),
        };
        let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
        let blend = NodeKind::Blend { children: vec![square(1, 0.0), square(2, 40.0)], spec: Box::new(spec) };
        let nested = NodeKind::Intertwine { children: vec![raise(Node::clone(&square(1, 0.0))), square(2, 5.0)] };
        let cases: [(&str, NodeKind, Change); 3] = [
            ("an envelope", envelope, |n| {
                if let NodeKind::Envelope { kind, .. } = &mut n.kind
                    && let EnvelopeKind::Warp { bend, .. } = &mut **kind
                {
                    *bend = 30.0;
                }
            }),
            ("a blend", blend, |n| {
                if let NodeKind::Blend { spec, .. } = &mut n.kind {
                    spec.spacing = BlendSpacing::Steps(2);
                }
            }),
            ("an Intertwine", nested, |n| {
                let area = shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 80.0));
                Arc::make_mut(&mut n.children_mut().unwrap()[0]).extras_mut().intertwine = Some(Box::new(area));
            }),
        ];
        for (what, kind, change) in cases {
            let mut art = marked_art(&[raise(Node::new(NodeId(9), kind)), square(3, 5.0)]);
            assert_eq!(copies_among(&art, &Cell::new(0)), [(2, 0)], "{what}");
            change(Arc::make_mut(&mut art[0]));
            assert!(copies_among(&art, &Cell::new(0)).is_empty(), "{what}, changed");
        }
    }

    /// A blend of three squares, `steps` steps between each two. The middle one is at `middle` and moves at
    /// random, so a raised copy is the group of the keys and steps.
    fn blend(id: u64, middle: f64, steps: u32) -> Node {
        let spec = crate::live::BlendSpec { spacing: crate::live::BlendSpacing::Steps(steps), ..Default::default() };
        let keys = vec![square(id + 1, 0.0), moved(&square(id + 2, middle)), square(id + 3, 40.0)];
        Node::new(NodeId(id), NodeKind::Blend { children: keys, spec: Box::new(spec) })
    }

    /// `n` with a Transform effect that moves it by a fixed distance.
    fn shifted(mut n: Node) -> Node {
        n.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 7}), visible: true });
        n
    }

    /// A blend with a key that moves at random is copied as the group of its keys and steps. The copy
    /// belongs to the blend that draws all of them, and not to one below it that has only the same first
    /// and last key. Values of the steps that differ by rounding do not matter.
    #[test]
    fn a_copy_belongs_to_the_blend_with_all_its_keys_and_steps() {
        for (what, below) in [("another key", blend(10, 15.0, 2)), ("another number of steps", blend(10, 20.0, 1))] {
            let mut art = marked_art(&[Arc::new(below), raise(blend(20, 20.0, 2)), square(3, 5.0)]);
            let drawn = art[3].children().unwrap()[1].children().map_or(0, Vec::len);
            assert_eq!(drawn, 7, "three keys and two steps between each two of them");
            assert_eq!(copies_among(&art, &Cell::new(0)), [(3, 1)], "{what} below");
            // Its member is gone. The keys tell where the steps do not.
            art.remove(1);
            let alone: &[(usize, usize)] = if what == "another key" { &[] } else { &[(2, 0)] };
            assert_eq!(copies_among(&art, &Cell::new(0)), alone, "{what} alone");
        }
        let mut art = marked_art(&[raise(blend(20, 20.0, 2)), square(3, 5.0)]);
        let group = Arc::make_mut(&mut Arc::make_mut(&mut art[2]).children_mut().unwrap()[1]);
        Arc::make_mut(&mut group.children_mut().unwrap()[1]).opacity -= f32::EPSILON;
        assert_eq!(copies_among(&art, &Cell::new(0)), [(2, 0)], "a step whose opacity is rounded");
        let group = Arc::make_mut(&mut Arc::make_mut(&mut art[2]).children_mut().unwrap()[1]);
        group.children_mut().unwrap().remove(1);
        assert_eq!(copies_among(&art, &Cell::new(0)), [(2, 0)], "a copy without room for a step");
    }

    /// With too few steps left to compare all of a blend, its copy belongs to no member, and never to a
    /// blend below it with the same first and last key. The count then tells that copies were refused.
    #[test]
    fn a_copy_of_a_blend_too_large_to_compare_belongs_to_no_other_blend() {
        for (what, below) in [("another key", blend(10, 15.0, 2)), ("fewer steps", blend(10, 20.0, 1)), ("more steps", blend(10, 20.0, 9))] {
            let art = marked_art(&[Arc::new(below), raise(blend(20, 20.0, 2)), square(3, 5.0)]);
            for left in 0..2000 {
                let compared = Cell::new(MAX_COMPARED - left);
                let found = copies_among(&art, &compared);
                let expected: &[(usize, usize)] = if compared.get() == usize::MAX { &[] } else { &[(3, 1)] };
                assert_eq!(found, expected, "{what} below, {left} steps left");
            }
            assert_eq!(copies_among(&art, &Cell::new(MAX_COMPARED)), [], "{what} below, no steps left");
            assert_eq!(copies_among(&art, &Cell::new(MAX_COMPARED - 100_000)), [(3, 1)], "{what} below, enough steps left");
        }
    }

    /// The copy of a blend that is too large to compare refuses the copies of the other members too, so
    /// that none of them is raised over that blend. It is not taken for the copy of a blend or a group that
    /// differs from it in an effect alone.
    #[test]
    fn a_blend_too_large_to_compare_refuses_the_copies_of_all_members() {
        // The random part of no move is none, so blends with other ids draw the same.
        let unmoved = |mut n: Node| {
            Arc::make_mut(&mut n.children_mut().unwrap()[1]).appearance.effects[0].params["moveH"] = serde_json::json!(0);
            n
        };
        let beside_a_square = marked_art(&[raise(blend(10, 20.0, 1000)), raise(Node::clone(&square(20, 3.0))), square(30, 5.0)]);
        let beside_a_blend = marked_art(&[raise(shifted(unmoved(blend(10, 20.0, 2)))), raise(unmoved(blend(20, 20.0, 2))), square(30, 5.0)]);
        assert!(matches!(beside_a_blend[4].children().unwrap()[1].kind, NodeKind::Group { .. }), "the copy holds the keys and steps");
        // The blend has another effect than its copy, and so has a group of the same objects above it.
        let mut beside_a_group = marked_art(&[raise(blend(10, 20.0, 2)), square(30, 5.0)]);
        let group = shifted(Node::clone(&beside_a_group[2].children().unwrap()[1]));
        let changed = shifted(Node::clone(&beside_a_group[0]));
        beside_a_group.splice(..1, [Arc::new(changed), Arc::new(group)]);
        let both = [(3, 0), (4, 1)];
        let cases = [
            ("a square", &beside_a_square, &both[..]),
            ("a blend with an effect", &beside_a_blend, &both[..]),
            ("a group", &beside_a_group, &both[..1]),
        ];
        for (what, art, all) in cases {
            assert_eq!(copies_among(art, &Cell::new(0)), all, "beside {what}");
            for left in 0..2000 {
                let compared = Cell::new(MAX_COMPARED - left);
                let found = copies_among(art, &compared);
                let expected = if compared.get() == usize::MAX { &all[..0] } else { all };
                assert_eq!(found, expected, "beside {what}, {left} steps left");
            }
        }
        let compared = Cell::new(MAX_COMPARED - 2000);
        assert_eq!(copies_among(&beside_a_square, &compared), []);
        assert_eq!(compared.get(), usize::MAX, "the caller is told");
    }

    /// A blend along a path that is too large to compare does not keep the copy of a group from its member,
    /// which has other effects by now, when the ends of the group have another size or opacity than those of
    /// the blend, are mirrored, or are groups where those are paths or the other way around. The blend's own
    /// effects do not matter. With the same ends in another place the copy could be that of the blend.
    #[test]
    fn a_blend_too_large_to_compare_leaves_a_group_its_copy() {
        // A width below 0 mirrors the square.
        let end = |id: u64, x: f64, (width, opacity, grouped): (f64, f32, bool)| {
            let placed = craft_geom::Affine::translate((x, 0.0)) * craft_geom::Affine::scale_non_uniform(width / 10.0, 1.0);
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)).transformed(placed);
            let mut n = Node::path(NodeId(id), square, crate::Appearance::default());
            n.opacity = opacity;
            Arc::new(if grouped { Node::group(NodeId(id + 10), vec![Arc::new(n)]) } else { n })
        };
        let plain = (10.0, 1.0, false);
        for (what, key, member, refused) in [
            ("size", plain, (20.0, 1.0, false), false),
            ("side", plain, (-10.0, 1.0, false), false),
            ("opacity", plain, (10.0, 0.5, false), false),
            ("kind", plain, (10.0, 1.0, true), false),
            ("kind of key", (10.0, 1.0, true), plain, false),
            ("place", plain, plain, true),
        ] {
            let mut large = shifted(blend(50, 20.0, 1000));
            if let NodeKind::Blend { children, spec } = &mut large.kind {
                spec.orientation = crate::live::BlendOrientation::AlignToPath;
                *children = vec![end(51, 0.0, key), end(52, 40.0, key)];
            }
            let group = Node::group(NodeId(20), vec![end(21, 3.0, member), end(22, 60.0, member)]);
            let mut art = marked_art(&[Arc::new(large), raise(group), square(30, 5.0)]);
            art[1] = Arc::new(shifted(Node::clone(&art[1])));
            assert_eq!(copies_among(&art, &Cell::new(0)), [(3, 1)], "another {what}, enough steps left");
            let compared = Cell::new(MAX_COMPARED - 2000);
            let expected: &[(usize, usize)] = if refused { &[] } else { &[(3, 1)] };
            assert_eq!(copies_among(&art, &compared), expected, "another {what}");
            assert_eq!(compared.get() == usize::MAX, refused, "another {what}");
        }
    }

    /// The copy of a symbol instance belongs to the member with its own changes to the symbol's art, and
    /// not to a plain instance below it. The copy of a group belongs to the one with as many fills below
    /// its contents.
    #[test]
    fn a_copy_belongs_to_the_member_with_its_settings() {
        use vectorcraft_color::{Color, Paint};
        type Change = fn(&mut Node);
        let blue = || Paint::solid(Color::rgb(0.0, 0.0, 1.0));
        let instance = |id: u64| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        let filled = |id: u64| {
            let mut n = Node::group(NodeId(id), vec![square(id + 1, 0.0)]);
            n.appearance.items = vec![AppearanceItem::Fill(crate::FillLayer::new(blue()))];
            n
        };
        let recolor: Change = |n| {
            let fill = Some(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { fill, ..Default::default() }];
        };
        let multiplied = |id: u64| {
            let mut child = Node::clone(&square(id + 1, 0.0));
            child.blend = vectorcraft_color::BlendMode::Multiply;
            Node::group(NodeId(id), vec![Arc::new(child)])
        };
        let cases: [(&str, [Node; 2], Change); 6] = [
            ("isolated blending", [multiplied(10), multiplied(20)], |n| n.isolate = true),
            ("a perspective", [instance(10), instance(20)], |n| {
                let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.01, 0.0, 1.0]);
                n.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment { projection, ..Default::default() }));
            }),
            ("a recolored object", [instance(10), instance(20)], recolor),
            ("a stroke scale", [instance(10), instance(20)], |n| n.extras_mut().art_stroke_scale = Some(2.0)),
            ("a Repeater color", [instance(10), instance(20)], |n| {
                n.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
            }),
            ("a fill below the contents", [filled(10), filled(20)], |n| n.appearance.set_contents_at(1)),
        ];
        for (what, [below, mut member], change) in cases {
            change(&mut member);
            let art = marked_art(&[Arc::new(below), raise(member), square(3, 5.0)]);
            assert_eq!(copies_among(&art, &Cell::new(0)), [(3, 1)], "{what}");
        }
    }

    /// The copy of a compound shape belongs to the member that combines the same paths by the same modes,
    /// and not to one below it with another area. The mode of its rearmost member does not count, nor do the
    /// modes of the members of a plain group.
    #[test]
    fn a_copy_belongs_to_the_compound_shape_with_its_modes() {
        use crate::ShapeMode::{self, Add, Subtract};
        let shape = |id: u64, compound: bool, mode: ShapeMode| {
            let mut front = Node::clone(&square(id + 1, 5.0));
            front.extras_mut().shape_mode = mode;
            let mut n = Node::group(NodeId(id), vec![square(id + 2, 0.0), Arc::new(front)]);
            n.extras_mut().compound_shape = compound;
            n
        };
        for (what, below) in [("a union", shape(10, true, Add)), ("a plain group", shape(10, false, Subtract))] {
            let art = marked_art(&[Arc::new(below), raise(shape(20, true, Subtract)), square(3, 5.0)]);
            assert_eq!(copies_among(&art, &Cell::new(0)), [(3, 1)], "{what} below the subtraction");
        }
        for (what, compound, changed) in [("the rearmost member", true, 0), ("a member of a plain group", false, 1)] {
            let mut art = marked_art(&[raise(shape(20, compound, Subtract)), square(3, 5.0)]);
            let member = &mut Arc::make_mut(&mut art[0]).children_mut().unwrap()[changed];
            Arc::make_mut(member).extras_mut().shape_mode = ShapeMode::Intersect;
            assert_eq!(copies_among(&art, &Cell::new(0)), [(2, 0)], "{what} in another mode");
        }
    }

    /// Members that differ only in their last anchor are told apart by every anchor before it, and each of
    /// those counts. Past the limit no copy is found, also in the lists looked at next with that count.
    #[test]
    fn comparing_copies_with_large_members_counts_their_anchors() {
        const MEMBERS: usize = 100;
        const ANCHORS: usize = 100;
        let member = |id: usize| {
            let last = Point::new(0.0, 10.0 + id as f64);
            let points = (1..ANCHORS).map(|i| Point::new(i as f64, 0.0)).chain([last]);
            let path = PathData { subpaths: vec![craft_geom::SubPath { anchors: points.map(Anchor::corner).collect(), closed: true }] };
            Node::path(NodeId(id as u64 + 1), path, crate::Appearance::default())
        };
        let art = |copies: usize| {
            let mut members: Vec<Node> = (0..MEMBERS).map(member).collect();
            members[0].extras_mut().intertwine_tiers = vec![shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)); copies];
            marked_art(&members.into_iter().map(Arc::new).collect::<Vec<_>>())
        };
        // The first copy finds the rearmost member at once. The others look at all the members above it first.
        let least = |copies: usize| (copies - 1) * (MEMBERS - 1) * ANCHORS;
        let used = Cell::new(0);
        assert_eq!(copies_among(&art(10), &used), (0..10).map(|k| (MEMBERS + k, 0)).collect::<Vec<_>>());
        assert!((least(10)..2 * least(10)).contains(&used.get()), "{} steps, at least {}", used.get(), least(10));
        assert!(least(500) > MAX_COMPARED && 500 * MEMBERS < MAX_COMPARED / 4);
        assert!(copies_among(&art(500), &used).is_empty());
        let small = marked_art(&[raise(Node::clone(&square(1, 0.0))), square(2, 5.0)]);
        assert!(copies_among(&small, &used).is_empty(), "nothing is left of the count");
        assert_eq!(copies_among(&small, &Cell::new(0)), [(2, 0)]);
    }

    #[test]
    fn a_hidden_member_is_not_drawn_over_the_others() {
        let mut a = (*square(1, 0.0)).clone();
        a.visible = false;
        a.extras_mut().intertwine = Some(Box::new(shapes::rectangle(Rect::new(5.0, 0.0, 10.0, 10.0))));
        assert_eq!(expand(&[Arc::new(a), square(2, 5.0)]).len(), 2);
    }
}
