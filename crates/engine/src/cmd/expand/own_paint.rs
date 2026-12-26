//! Object › Expand and the fills and strokes that groups and layers have of their own. Those paint the
//! shapes of the members ([`effects::member_shapes`]), so replacing a member with other art can change
//! what they paint: a symbol instance adds no shape and its art does, and the shapes of a live object
//! follow the effects of the live objects in it, which those of a group do not.
//!
//! Before each step of Expand, a selected group whose own paint reaches an object that the step
//! replaces gets that paint as art among its members, as the canvas draws it
//! ([`effects::evaluate_container`]). Where it can't be art, the object that the paint reaches stays
//! as it is. So does a live object whose own fills or strokes shape the faces of a 3D effect
//! ([`reader`]); Expand Appearance, a later step, makes art of it with its effects.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::live::{self, MAX_GENERATED, is_live};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind};
use vectorcraft_render::effects;

use super::super::brushsym::{expandable_instances, instances_fit, sampling_makes_art};
use super::super::edit::selected_roots;
use super::super::flatten::in_clipping_path;
use super::super::live::fix_ids;
use super::super::{EngineError, Result, Session};
use super::{Expandable, NOTHING_TO_EXPAND, add_warnings, holds_live_effect, is_clipped_repeater, may_read_own_paint, paints_members, seeded_here};

/// The warning for objects that stay live, and Expand's error when nothing else changes.
pub(super) const LEFT_LIVE: &str = "Expand left some objects live because expanding them would change what a fill or stroke of a group around \
     them, or a 3D effect, draws";

/// Whether a step of Expand replaces an object with other art.
type Replaced<'a> = dyn Fn(&Node) -> bool + 'a;

/// What the groups and layers around an object do to it.
#[derive(Clone, Copy, Default)]
pub(in crate::cmd) struct PaintScope {
    /// The own fills or strokes of one of them paint the shapes of its members, this object's too.
    painted: bool,
    /// As `painted`, or the object is in a compound shape, whose area has its shapes.
    shaped: bool,
    /// An effect of one of them reshapes its members.
    reshaped: bool,
    /// The object is a clipping path or in one, where the own fills and strokes of a group add nothing.
    clipping: bool,
    /// One of them has a 3D effect.
    solid: bool,
}

impl PaintScope {
    /// The scope of object `id` of `d`.
    pub(in crate::cmd) fn of(d: &Document, id: NodeId) -> Self {
        let mut scope = Self::default();
        let Some(path) = d.index_path(id) else { return scope };
        let Some((&layer, rest)) = path.split_first() else { return scope };
        let Some(mut n) = d.layers.get(layer) else { return scope };
        for &index in rest {
            scope = scope.child(n, index);
            let Some(child) = n.children().and_then(|children| children.get(index)) else { return Self::default() };
            n = child;
        }
        scope
    }

    /// The scope of child `index` of `n`, which has this scope.
    pub(in crate::cmd) fn child(self, n: &Node, index: usize) -> Self {
        self.through(n, index, true)
    }

    /// [`Self::child`]. Without `own`, the own fills and strokes of `n` count as none.
    fn through(self, n: &Node, index: usize, own: bool) -> Self {
        // What a clip group or a clipped Repeater holds adds only the clipping region to the shapes.
        let inside = !(n.clips() && index > 0) && !clips_copies(n);
        let compound = n.is_compound_shape();
        // A compound shape draws its area and no fill or stroke of the groups in it.
        let paints = own && !self.clipping && paints_members(n) && self.painted == self.shaped;
        Self {
            painted: inside && !compound && (paints || (n.visible && self.painted)),
            shaped: inside && (paints || (own && compound) || (n.visible && self.shaped)),
            reshaped: self.reshaped || reshapes(n),
            clipping: if n.clips() { index == 0 } else { self.clipping },
            solid: self.solid || three_d(n),
        }
    }
}

/// Is `n` a Repeater that clips its copies to its boundary?
fn clips_copies(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(spec) if is_clipped_repeater(spec))
}

fn three_d(n: &Node) -> bool {
    effects::has_solid(n) || effects::has_revolve(n)
}

/// Has `n` a geometry, 3D or Pathfinder effect? The operation of a compound shape is none.
fn reshapes(n: &Node) -> bool {
    effects::has_geometry(&n.appearance.effects)
        || three_d(n)
        || (!n.is_compound_shape() && effects::has_pathfinder(n))
}

/// Does what is around `n` take its shapes, and would they change when Expand replaces `n`? `scope` is
/// the scope of `n`.
fn reached(n: &Node, scope: PaintScope, replaced: &Replaced<'_>) -> bool {
    if !n.visible || clips_copies(n) {
        return false;
    }
    // A compound shape has the art of the symbol instances in its area before and after.
    let shapes = if matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Repeat(_)) { scope.painted } else { scope.shaped };
    (shapes && replaced(n)) || (scope.shaped && is_live(n) && n.children().into_iter().flatten().any(|c| holds_live_effect(c)))
}

/// Whether an object in `n`, itself included, is [`reached`]. Without `own`, only by what is around `n`.
fn finds(n: &Node, scope: PaintScope, own: bool, replaced: &Replaced<'_>) -> bool {
    if !own && !scope.shaped {
        return false;
    }
    reached(n, scope, replaced)
        || n.children().into_iter().flatten().enumerate().any(|(i, c)| finds(c, scope.through(n, i, own), own, replaced))
}

/// Do the own fills and strokes of `n`, or its area as a compound shape, reach an object ([`reached`])?
/// `clipping`: `n` is a clipping path or in one.
fn reaches(n: &Node, clipping: bool, replaced: &Replaced<'_>) -> bool {
    if (clipping || !paints_members(n)) && !n.is_compound_shape() {
        return false;
    }
    let bare = PaintScope { clipping, ..PaintScope::default() };
    n.children().into_iter().flatten().enumerate().any(|(i, c)| finds(c, bare.child(n, i), false, replaced))
}

/// `n` with its own fills and strokes as art among its members, and a compound shape as its area.
/// `None` under an effect that reshapes the members, with a random Transform effect on a fill or
/// stroke, whose shares follow the id, or when the art would be incomplete.
fn painted_art(d: &Document, n: &Node, scope: PaintScope) -> Option<Node> {
    if scope.reshaped || reshapes(n) || seeded_here(n) {
        return None;
    }
    let refusals = live::generation_refusals();
    let evaluate = || effects::drawing_three_d_members(false, || effects::evaluate_container_with_paint_budget(Some(d), n));
    let art = effects::try_live_outlines(|| effects::try_whole_effects(evaluate)).ok()?.ok()??;
    (live::generation_refusals() == refusals).then_some(art)
}

/// Make art of the paint of each group in `n` that [`reaches`] an object, outer groups first. The keys
/// of a blend stay: its steps are made of their paint. Returns whether `n` changed.
fn paint_reaching(d: &Document, n: &mut Node, scope: PaintScope, replaced: &Replaced<'_>) -> bool {
    let mut changed = false;
    // Art in a group whose paint stays would be painted by it.
    let shaped = n.visible && scope.shaped;
    if !shaped
        && reaches(n, scope.clipping, replaced)
        && let Some(art) = painted_art(d, n, scope)
    {
        *n = art;
        changed = true;
    }
    if matches!(n.kind, NodeKind::Blend { .. }) {
        return changed;
    }
    let (first, rest) = (scope.child(n, 0), scope.child(n, 1));
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let scope = if i == 0 { first } else { rest };
        if finds(c, scope, true, replaced) {
            changed |= paint_reaching(d, Arc::make_mut(c), scope, replaced);
        }
    }
    changed
}

/// Is `n`, a live object with `scope` that Expand turns into a group of its art, one whose own paint can
/// shape the faces that a 3D effect on it or around it builds ([`may_read_own_paint`])? Such an effect
/// builds none from a placed document.
fn reader(n: &Node, scope: PaintScope) -> bool {
    is_replaced_live(n) && !is_placed(n) && (scope.solid || three_d(n)) && may_read_own_paint(n)
}

/// Whether an object in `n`, itself included, is a [`reader`]. `scope` is the scope of `n`.
fn holds_reader(n: &Node, scope: PaintScope) -> bool {
    reader(n, scope) || n.children().into_iter().flatten().enumerate().any(|(i, c)| holds_reader(c, scope.child(n, i)))
}

fn is_replaced_live(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } | NodeKind::PlacedDocument(_))
}

/// Add the objects in `n` that have to stay as they are to `kept`: those [`reached`], and each
/// [`reader`], with the live objects in them.
fn add_kept(n: &Node, scope: PaintScope, replaced: &Replaced<'_>, kept: &mut HashSet<NodeId>) {
    if reader(n, scope) || reached(n, scope, replaced) {
        kept.insert(n.id);
        n.walk(&mut |c| {
            if is_replaced_live(c) {
                kept.insert(c.id);
            }
        });
    }
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        add_kept(c, scope.child(n, i), replaced, kept);
    }
}

/// Give the art that [`paint_reaching`] made in `n` ids and pixels of `d`.
fn adopt(d: &mut Document, n: &mut Node) {
    d.adopt_pixels(n);
    // Generated art has the id 0.
    effects::fresh_ids(d, n, &mut HashSet::from([NodeId(0)]));
}

/// Bound paint preparation without spending the budget that accounts for the finished art.
fn with_paint_budget<T>(limit: usize, run: impl FnOnce() -> T) -> T {
    struct OuterBudget(usize);

    impl Drop for OuterBudget {
        fn drop(&mut self) {
            live::restore_generation(Some(self.0));
        }
    }

    let Some(left) = live::generation_left() else { return live::with_generation_budget(limit, run) };
    let _outer = OuterBudget(left);
    live::restore_generation(None);
    live::with_generation_budget(limit.min(left), run)
}

/// The own fills and strokes of the groups under `roots` of `d` that Object turns into paths because they
/// reach an object that it expands.
pub(super) fn paint_to_art<'d>(d: &'d Document, roots: &[NodeId]) -> Vec<&'d AppearanceItem> {
    fn collect<'n>(n: &'n Node, scope: PaintScope, replaced: &Replaced<'_>, out: &mut Vec<&'n AppearanceItem>) {
        if !(n.visible && scope.shaped) && !scope.reshaped && !reshapes(n) && reaches(n, scope.clipping, replaced) {
            out.extend(n.appearance.items.iter().filter(|i| effects::paints(i)));
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            collect(c, scope.child(n, i), replaced, out);
        }
    }
    /// Adds the symbol instances whose copies a Repeat makes art of. `samples`: in a Repeat, whether one
    /// around `n` samples colors.
    fn add_sampled(n: &Node, samples: Option<bool>, out: &mut HashSet<NodeId>) {
        let samples = match &n.kind {
            NodeKind::Repeat(spec) => Some(samples == Some(true) || spec.samples_colors()),
            _ => samples,
        };
        if samples.is_some_and(|samples| sampling_makes_art(n, samples)) {
            out.insert(n.id);
        }
        for c in n.children().into_iter().flatten() {
            add_sampled(c, samples, out);
        }
    }
    let mut instances: HashSet<NodeId> = expandable_instances(d, roots).into_iter().collect();
    for n in roots.iter().filter_map(|id| d.node(*id)) {
        add_sampled(n, None, &mut instances);
    }
    let replaced = |n: &Node| instances.contains(&n.id) || is_placed(n) || repeats_sampled(n);
    let mut out = vec![];
    for id in roots {
        if let Some(n) = d.node(*id) {
            collect(n, PaintScope::of(d, *id), &replaced, &mut out);
        }
    }
    out
}

/// The objects `roots` of `d` that change when their groups' paint becomes art ([`paint_reaching`]),
/// which makes at most `limit` objects.
fn painted_roots(d: &Document, roots: &[NodeId], limit: usize, replaced: &Replaced<'_>) -> Vec<(NodeId, Node)> {
    with_paint_budget(limit, || {
        let painted = roots.iter().filter_map(|id| {
            let (n, scope) = (d.node(*id)?, PaintScope::of(d, *id));
            if !finds(n, scope, true, replaced) {
                return None;
            }
            let mut n = n.clone();
            paint_reaching(d, &mut n, scope, replaced).then_some((*id, n))
        });
        painted.collect()
    })
}

fn put(d: &mut Document, painted: Vec<(NodeId, Node)>) -> Result<()> {
    for (id, mut n) in painted {
        adopt(d, &mut n);
        effects::settle_object_pieces(d, &mut n, in_clipping_path(d, id));
        *d.node_mut(id).ok_or(EngineError::NoNode(id))? = n;
    }
    Ok(())
}

fn kept_under(d: &Document, roots: &[NodeId], replaced: &Replaced<'_>) -> HashSet<NodeId> {
    let mut kept = HashSet::new();
    for id in roots {
        if let Some(n) = d.node(*id) {
            add_kept(n, PaintScope::of(d, *id), replaced, &mut kept);
        }
    }
    kept
}

pub(super) fn is_placed(n: &Node) -> bool {
    matches!(n.kind, NodeKind::PlacedDocument(_))
}

/// Prepare `roots` of `d`, which hold steps of blends, for replacing the placed documents in them. The
/// objects this adds are taken from `left`, which the steps are. Returns the objects that stay.
pub(super) fn before_placed(d: &mut Document, roots: &[NodeId], left: &mut usize) -> Result<HashSet<NodeId>> {
    let painted = painted_roots(d, roots, *left, &is_placed);
    for (id, n) in &painted {
        let count = d.node(*id).map_or(0, Node::count);
        *left = left.saturating_sub(n.count().saturating_sub(count));
    }
    put(d, painted)?;
    Ok(kept_under(d, roots, &is_placed))
}

/// Prepare `n`, the group that a blend with `scope` became, for expanding the live objects in it.
/// Returns those that stay.
pub(in crate::cmd) fn before_steps(d: &mut Document, n: &mut Node, scope: PaintScope) -> HashSet<NodeId> {
    let none = |_: &Node| false;
    if !holds_reader(n, scope) && !finds(n, scope, true, &none) {
        return HashSet::new();
    }
    fix_ids(d, n);
    // The paint becomes art in the room that the steps leave, which the caller takes from its budget
    // with the art.
    let room = live::generation_left().unwrap_or(MAX_GENERATED).saturating_sub(n.count_with_masks());
    with_paint_budget(room, || before_replacing(d, n, scope, &none))
}

/// Prepare `n`, art with `scope` that a Repeat placed, for expanding the Repeats and the sampled symbol
/// instances in it. The objects this adds are taken from `left`. Returns the objects that stay.
pub(in crate::cmd) fn before_samples(d: &mut Document, n: &mut Node, scope: PaintScope, left: &mut usize) -> HashSet<NodeId> {
    if finds(n, scope, true, &makes_sampled_art) {
        // Check how many nodes the finished art adds before adopting it.
        let mut art = n.clone();
        if with_paint_budget(*left, || paint_reaching(d, &mut art, scope, &makes_sampled_art)) {
            let added = art.count_with_masks().saturating_sub(n.count_with_masks());
            if added <= *left {
                *left -= added;
                adopt(d, &mut art);
                *n = art;
            }
        }
    }
    let mut kept = HashSet::new();
    add_kept(n, scope, &makes_sampled_art, &mut kept);
    kept
}

fn before_replacing(d: &mut Document, n: &mut Node, scope: PaintScope, replaced: &Replaced<'_>) -> HashSet<NodeId> {
    if finds(n, scope, true, replaced) && paint_reaching(d, n, scope, replaced) {
        adopt(d, n);
    }
    let mut kept = HashSet::new();
    add_kept(n, scope, replaced, &mut kept);
    kept
}

/// Does expanding `n`, a copy that a Repeat placed, make art of a symbol instance with sampled colors?
/// Also for a placed document: one that is still live here has to stay, and is found in each copy.
fn makes_sampled_art(n: &Node) -> bool {
    sampling_makes_art(n, false) || is_placed(n) || repeats_sampled(n)
}

/// Is `n` a Repeat whose copies can hold symbol instances with sampled colors, which become art?
fn repeats_sampled(n: &Node) -> bool {
    /// `samples`: a Repeat around `n` samples colors.
    fn makes_art(n: &Node, samples: bool) -> bool {
        let samples = samples || matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors());
        sampling_makes_art(n, samples) || n.children().into_iter().flatten().any(|c| makes_art(c, samples))
    }
    matches!(n.kind, NodeKind::Repeat(_)) && makes_art(n, false)
}

/// What a step of Expand replaces.
#[derive(Clone, Copy)]
pub(super) enum Step<'a> {
    PlacedDocuments,
    /// The symbol instances but those listed.
    Instances(&'a HashSet<NodeId>),
    /// Intertwine groups, blends and Repeats.
    LiveObjects,
}

/// The objects that Object › Expand leaves as they are to keep the look of the art.
pub(super) struct Kept {
    /// Off for Copy, which refuses such objects.
    on: bool,
    /// Those that the next step leaves.
    pub(super) now: HashSet<NodeId>,
    /// Those that any step so far left.
    ever: HashSet<NodeId>,
}

impl Kept {
    pub(super) fn new(on: bool) -> Self {
        Self { on, now: HashSet::new(), ever: HashSet::new() }
    }

    /// Those that the next step leaves; `None` when Expand refuses them.
    pub(super) fn listed(&self) -> Option<&HashSet<NodeId>> {
        self.on.then_some(&self.now)
    }

    /// Note the objects that a step left as they are.
    pub(super) fn note(&mut self, kept: &HashSet<NodeId>) {
        self.ever.extend(kept);
    }

    /// Prepare the selection for `step`: groups whose paint reaches what it replaces get that paint as
    /// art, and [`Self::now`] lists what stays. `e`, what the selection holds, follows.
    pub(super) fn before(&mut self, s: &mut Session, step: Step<'_>, e: &mut Expandable) -> Result<()> {
        if !self.on {
            return Ok(());
        }
        let roots = selected_roots(s)?;
        let d = &s.doc()?.doc;
        let instances: HashSet<NodeId> = match step {
            Step::Instances(others) => expandable_instances(d, &roots).into_iter().filter(|id| !others.contains(id)).collect(),
            _ => HashSet::new(),
        };
        if !instances_fit(d, &instances) {
            // None of them expands, so nothing around them has to change.
            self.now = instances;
            return Ok(());
        }
        let replaced = |n: &Node| match step {
            Step::PlacedDocuments => is_placed(n),
            Step::Instances(_) => instances.contains(&n.id),
            // The placed documents left are those that stay, in copies too.
            Step::LiveObjects => is_placed(n) || repeats_sampled(n),
        };
        let painted = painted_roots(d, &roots, MAX_GENERATED, &replaced);
        if !painted.is_empty() {
            s.edit("Expand", |d, _| put(d, painted))?;
            // The art has strokes and fills to expand.
            let (placed, symbols) = (e.placed, e.symbols);
            *e = Expandable::of(&s.doc()?.doc, &roots);
            (e.placed, e.symbols) = (placed, symbols);
        }
        let d = &s.doc()?.doc;
        self.now = kept_under(d, &roots, &replaced);
        if !self.now.is_empty() {
            e.leave(d, &roots, &self.now);
            self.ever.extend(&self.now);
        }
        Ok(())
    }

    /// Whether a blend of `roots` that expands holds an object that stays, or an Intertwine group. Steps
    /// between a path and a group pair the path with the group's members, and those between a path and an
    /// Intertwine group do not. So the blend becomes its steps before the objects in its keys expand.
    pub(super) fn in_blend_keys(&self, d: &Document, roots: &[NodeId]) -> bool {
        let mut found = false;
        for blend in roots.iter().filter_map(|id| d.node(*id)) {
            blend.walk(&mut |n| {
                if self.on && !found && matches!(n.kind, NodeKind::Blend { .. }) && !self.now.contains(&n.id) {
                    n.walk(&mut |c| found |= self.now.contains(&c.id) || matches!(c.kind, NodeKind::Intertwine { .. }));
                }
            });
        }
        found
    }

    /// The objects in the selection that a step left as they are and that are still live.
    pub(super) fn left(&self, s: &Session) -> Result<Vec<NodeId>> {
        let mut left = vec![];
        if !self.ever.is_empty() {
            let d = &s.doc()?.doc;
            for n in selected_roots(s)?.iter().filter_map(|id| d.node(*id)) {
                n.walk(&mut |c| {
                    if self.ever.contains(&c.id) && (is_replaced_live(c) || matches!(c.kind, NodeKind::SymbolInstance { .. })) {
                        left.push(c.id);
                    }
                });
            }
        }
        Ok(left)
    }
}

/// Expand's `error` when no step changed anything, or why `left` stayed live when that is the reason.
pub(super) fn no_change_error(error: EngineError, left: &[NodeId]) -> EngineError {
    match &error {
        EngineError::Other(message) if !left.is_empty() && message == NOTHING_TO_EXPAND => EngineError::Other(LEFT_LIVE.into()),
        _ => error,
    }
}

/// List `left`, the objects that stayed live, in Expand's `reply`, with the reason.
pub(super) fn report_left(reply: &mut Value, left: &[NodeId]) {
    if left.is_empty() {
        return;
    }
    reply["leftLive"] = json!(left.iter().map(|id| id.0).collect::<Vec<_>>());
    add_warnings(reply, Vec::new(), Some(LEFT_LIVE));
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    #[test]
    fn paint_budget_charges_each_row_for_the_evaluated_blend_shapes() {
        let d = Document::new(100.0, 100.0);
        let paint = Paint::solid(Color::rgb8(0, 0, 0));
        let key = |id, x| {
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::basic(paint.clone(), Paint::None, 0.0)))
        };
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(20), ..BlendSpec::default() });
        let blend = Node::new(NodeId(2), NodeKind::Blend { children: vec![key(3, 0.0), key(4, 50.0)], spec });
        let mut group = Node::group(NodeId(1), vec![Arc::new(blend)]);
        group.appearance = Appearance::basic(paint.clone(), paint, 1.0).into();
        let (added, evaluation_cost) = live::with_generation_budget(1_024, || {
            let art = effects::drawing_three_d_members(false, || effects::evaluate_container(Some(&d), &group)).unwrap();
            (art.count() - group.count(), 1_024 - live::generation_left().unwrap())
        });
        let stored_node_charge = 2 * (group.count() + 1);
        assert!(added > stored_node_charge);
        live::with_generation_budget(evaluation_cost + stored_node_charge, || {
            assert!(painted_art(&d, &group, PaintScope::default()).is_none());
        });
        live::with_generation_budget(evaluation_cost + added, || {
            assert!(painted_art(&d, &group, PaintScope::default()).is_some());
        });
    }

    #[test]
    fn left_live_extends_the_separate_warnings() {
        let mut reply = json!({"warning": "First; Second", "warningDetails": ["First", "Second"]});
        report_left(&mut reply, &[NodeId(7)]);
        assert_eq!(reply["leftLive"], json!([7]));
        assert_eq!(reply["warning"], json!(format!("First; Second; {LEFT_LIVE}")));
        assert_eq!(reply["warningDetails"], json!(["First", "Second", LEFT_LIVE]));

        let mut reply = json!({"warning": "One warning; with punctuation"});
        report_left(&mut reply, &[NodeId(7)]);
        assert_eq!(reply["warningDetails"], json!(["One warning; with punctuation", LEFT_LIVE]));
    }

    #[test]
    fn paint_preparation_leaves_room_to_charge_the_finished_art() {
        live::with_generation_budget(10, || {
            assert!(live::charge_generated(2));
            with_paint_budget(3, || {
                assert!(live::charge_generated(3));
                assert!(!live::charge_generated(1));
            });
            assert!(live::charge_generated(8));
        });
    }
}
