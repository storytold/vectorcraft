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

use vectorcraft_doc::live::{self, is_live};
use vectorcraft_doc::pattern::{RepeatKind, RepeatSpec};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeId, NodeKind};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects;

use crate::analysis::in_clipping_path;
use crate::envelope::fix_ids;
use crate::expand::{may_read_own_paint, seeded_here};
use crate::symbols::sampling_makes_art;

/// Whether a step of Expand replaces an object with other art.
pub type Replaced<'a> = dyn Fn(&Node) -> bool + 'a;

/// What the groups and layers around an object do to it.
#[derive(Clone, Copy, Default)]
pub struct PaintScope {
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
    /// One of them is hidden.
    hidden: bool,
}

impl PaintScope {
    /// The scope of object `id` of `d`.
    pub fn of(d: &Document, id: NodeId) -> Self {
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
    pub fn child(self, n: &Node, index: usize) -> Self {
        self.member(n, n.clipping_path_index() == Some(index))
    }

    /// The scope of a member of `n`, which has this scope: of its clipping path (`is_clip`), or of
    /// another one. For a loop over the members, which looks for the clipping path once.
    pub fn member(self, n: &Node, is_clip: bool) -> Self {
        self.through(n, is_clip, true)
    }

    /// [`Self::member`]. Without `own`, the own fills and strokes of `n` count as none.
    fn through(self, n: &Node, is_clip: bool, own: bool) -> Self {
        // What a clip group or a clipped Repeater holds adds only the clipping region to the shapes.
        let inside = !(n.clips() && !is_clip) && !clips_copies(n);
        let compound = n.is_compound_shape();
        // A compound shape draws its area and no fill or stroke of the groups in it.
        let paints = own && !self.clipping && paints_members(n) && self.painted == self.shaped;
        Self {
            painted: inside && !compound && (paints || (n.visible && self.painted)),
            shaped: inside && (paints || (own && compound) || (n.visible && self.shaped)),
            reshaped: self.reshaped || reshapes(n),
            clipping: if n.clips() { is_clip } else { self.clipping },
            solid: self.solid || three_d(n),
            hidden: self.hidden || !n.visible,
        }
    }

    /// Is `n`, which has this scope, visible with all that is around it?
    pub fn shows(self, n: &Node) -> bool {
        n.visible && !self.hidden
    }

    /// Can an effect of `n`, a live object with this scope, read the own fills or strokes of `n`
    /// ([`may_read_own_paint`])? Only in the faces that a 3D effect on `n` or around it builds.
    pub(crate) fn reads_own_paint(self, n: &Node) -> bool {
        (self.solid || three_d(n)) && may_read_own_paint(n)
    }
}

/// Is `n` a group or layer whose own fills or strokes paint its members? Those of other objects, such
/// as a Repeat, do not.
pub fn paints_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.items.iter().any(effects::paints)
}

/// Is `spec` a Repeater that clips its copies to its boundary?
pub fn is_clipped_repeater(spec: &RepeatSpec) -> bool {
    matches!(&spec.kind, RepeatKind::Repeater(grid) if grid.clipped)
}

/// Is `n` a Repeater that clips its copies to its boundary?
fn clips_copies(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(spec) if is_clipped_repeater(spec))
}

/// Has a live object that `n` shows, itself included, a visible geometry or 3D effect? The other effects
/// leave the shapes that a group around the object paints as they are: raster effects, color adjustments
/// and those that add art, and Pathfinder effects, which a live object does not draw.
pub fn holds_live_effect(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    let shapes = |e: &vectorcraft_doc::Effect| e.visible && (effects::is_geometry(&e.id) || effects::is_three_d(&e.id));
    (is_live(n) && n.appearance.effects.iter().any(shapes)) || n.children().into_iter().flatten().any(|c| holds_live_effect(c))
}

fn three_d(n: &Node) -> bool {
    effects::has_solid(n) || effects::has_revolve(n)
}

/// Has `n` a geometry, 3D or Pathfinder effect? The operation of a compound shape is none.
fn reshapes(n: &Node) -> bool {
    effects::has_geometry(&n.appearance.effects) || three_d(n) || (!n.is_compound_shape() && effects::has_pathfinder(n))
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
    let clip_at = n.clipping_path_index();
    let mut members = n.children().into_iter().flatten().enumerate();
    reached(n, scope, replaced) || members.any(|(i, c)| finds(c, scope.through(n, clip_at == Some(i), own), own, replaced))
}

/// Do the own fills and strokes of `n`, or its area as a compound shape, reach an object ([`reached`])?
/// `clipping`: `n` is a clipping path or in one.
fn reaches(n: &Node, clipping: bool, replaced: &Replaced<'_>) -> bool {
    if (clipping || !paints_members(n)) && !n.is_compound_shape() {
        return false;
    }
    let bare = PaintScope { clipping, ..PaintScope::default() };
    let clip_at = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| finds(c, bare.member(n, clip_at == Some(i)), false, replaced))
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
    let clip_at = n.clipping_path_index();
    let (clip, rest) = (scope.member(n, true), scope.member(n, false));
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let scope = if clip_at == Some(i) { clip } else { rest };
        if finds(c, scope, true, replaced) {
            changed |= paint_reaching(d, Arc::make_mut(c), scope, replaced);
        }
    }
    changed
}

/// Is `n`, a live object with `scope` that Expand turns into a group of its art, one whose own paint can
/// shape the faces that a 3D effect on it or around it builds ([`PaintScope::reads_own_paint`])? Such an
/// effect builds none from a placed document.
fn reader(n: &Node, scope: PaintScope) -> bool {
    is_replaced_live(n) && !is_placed(n) && scope.reads_own_paint(n)
}

/// Whether an object in `n`, itself included, is a [`reader`]. `scope` is the scope of `n`.
fn holds_reader(n: &Node, scope: PaintScope) -> bool {
    let clip_at = n.clipping_path_index();
    reader(n, scope) || n.children().into_iter().flatten().enumerate().any(|(i, c)| holds_reader(c, scope.member(n, clip_at == Some(i))))
}

/// Is `n` a blend, a Repeat, an Intertwine group or a placed document, which Expand turns into a group?
pub fn is_replaced_live(n: &Node) -> bool {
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
    let clip_at = n.clipping_path_index();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        add_kept(c, scope.member(n, clip_at == Some(i)), replaced, kept);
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

/// Adds to `out` the own fills and strokes of the groups in `n`, itself included, that Expand turns into
/// paths because they reach an object that `replaced` picks. `scope` is the scope of `n`.
pub fn collect_reaching_paint<'n>(n: &'n Node, scope: PaintScope, replaced: &Replaced<'_>, out: &mut Vec<&'n AppearanceItem>) {
    if !(n.visible && scope.shaped) && !scope.reshaped && !reshapes(n) && reaches(n, scope.clipping, replaced) {
        out.extend(n.appearance.items.iter().filter(|i| effects::paints(i)));
    }
    let clip_at = n.clipping_path_index();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        collect_reaching_paint(c, scope.member(n, clip_at == Some(i)), replaced, out);
    }
}

/// The objects `roots` of `d` that change when their groups' paint becomes art ([`paint_reaching`]),
/// which makes at most `limit` objects.
pub fn painted_roots(d: &Document, roots: &[NodeId], limit: usize, replaced: &Replaced<'_>) -> Vec<(NodeId, Node)> {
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

/// Put `painted`, the objects that [`painted_roots`] changed, in their places in `d`.
pub fn put_painted(d: &mut Document, painted: Vec<(NodeId, Node)>) -> Result<()> {
    for (id, mut n) in painted {
        adopt(d, &mut n);
        effects::settle_object_pieces(d, &mut n, in_clipping_path(d, id));
        *d.node_mut(id).ok_or(EngineError::NoNode(id))? = n;
    }
    Ok(())
}

/// The objects under `roots` of `d` that have to stay as they are when a step replaces what `replaced`
/// picks.
pub fn kept_under(d: &Document, roots: &[NodeId], replaced: &Replaced<'_>) -> HashSet<NodeId> {
    let mut kept = HashSet::new();
    for id in roots {
        if let Some(n) = d.node(*id) {
            add_kept(n, PaintScope::of(d, *id), replaced, &mut kept);
        }
    }
    kept
}

pub fn is_placed(n: &Node) -> bool {
    matches!(n.kind, NodeKind::PlacedDocument(_))
}

/// Prepare `roots` of `d`, which hold steps of blends, for replacing the placed documents in them. The
/// objects this adds are taken from `left`, which the steps are. Returns the objects that stay.
pub fn before_placed(d: &mut Document, roots: &[NodeId], left: &mut usize) -> Result<HashSet<NodeId>> {
    let painted = painted_roots(d, roots, *left, &is_placed);
    for (id, n) in &painted {
        let count = d.node(*id).map_or(0, Node::count);
        *left = left.saturating_sub(n.count().saturating_sub(count));
    }
    put_painted(d, painted)?;
    Ok(kept_under(d, roots, &is_placed))
}

/// Prepare `n`, the group that a blend with `scope` became, for expanding the live objects in it.
/// Returns those that stay.
pub fn before_steps(d: &mut Document, n: &mut Node, scope: PaintScope) -> HashSet<NodeId> {
    let none = |_: &Node| false;
    if !holds_reader(n, scope) && !finds(n, scope, true, &none) {
        return HashSet::new();
    }
    fix_ids(d, n);
    // The paint becomes art in the room that the steps leave, which the caller takes from its budget
    // with the art.
    let room = live::generation_left().unwrap_or_else(live::max_generated).saturating_sub(n.count_with_masks());
    with_paint_budget(room, || before_replacing(d, n, scope, &none))
}

/// Prepare `n`, art with `scope` that a Repeat placed, for expanding the Repeats and the sampled symbol
/// instances in it. The objects this adds are taken from `left`. Returns the objects that stay.
pub fn before_samples(d: &mut Document, n: &mut Node, scope: PaintScope, left: &mut usize) -> HashSet<NodeId> {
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
pub fn repeats_sampled(n: &Node) -> bool {
    /// `samples`: a Repeat around `n` samples colors.
    fn makes_art(n: &Node, samples: bool) -> bool {
        let samples = samples || matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors());
        sampling_makes_art(n, samples) || n.children().into_iter().flatten().any(|c| makes_art(c, samples))
    }
    matches!(n.kind, NodeKind::Repeat(_)) && makes_art(n, false)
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
