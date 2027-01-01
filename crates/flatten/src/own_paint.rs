//! Object › Expand and the fills and strokes that groups and layers have of their own. Those paint the
//! shapes of the members ([`effects::member_shapes`]), so replacing a member with other art can change
//! what they paint: a symbol instance adds no shape and its art does, and the shapes of a live object
//! follow the effects of the live objects in it, which those of a group do not.
//!
//! Before each step of Expand, a selected group whose own paint reaches an object that the step
//! replaces gets that paint as art among its members, as the canvas draws it
//! ([`effects::evaluate_container`]). Where it can't be art, the object that the paint reaches stays
//! as it is. So does a live object whose own fills or strokes shape the faces of a 3D effect
//! ([`reader`]); Expand Appearance, a later step, makes art of it with its effects when that 3D effect
//! expands too.
//!
//! The commands that replace chosen objects (Break Link, Outline Stroke, Blend and Repeat › Expand,
//! Flatten Transparency) prepare the groups around those objects in the same way ([`before_targets`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_doc::live::{self, is_live};
use vectorcraft_doc::pattern::{RepeatKind, RepeatSpec};
use vectorcraft_doc::{AppearanceItem, ChangedMasks, Document, Effect, Node, NodeId, NodeKind};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects;

use crate::analysis::in_clipping_path;
use crate::envelope::fix_ids;
use crate::expand::{may_read_own_paint, seeded_here};
use crate::symbols::{InstanceClip, sampling_makes_art};

/// Whether a command, or a step of Expand, replaces an object with other art.
pub type Replaced<'a> = dyn Fn(&Node) -> bool + 'a;

/// What a command, or a step of Expand, does to the objects in a group.
#[derive(Clone, Copy)]
struct Change<'a> {
    replaced: &'a Replaced<'a>,
    /// Whether the live objects in the group become groups too, as Expand makes them. Otherwise only the
    /// objects that `replaced` picks change, and only the own paint around them matters.
    all_live: bool,
    /// Whether the objects in the Repeats change too.
    in_repeats: bool,
    /// Objects that stay as they are, whatever `replaced` picks.
    stays: Option<&'a HashSet<NodeId>>,
}

impl<'a> Change<'a> {
    fn expand(replaced: &'a Replaced<'a>) -> Self {
        Self { replaced, all_live: true, in_repeats: true, stays: None }
    }

    fn only(replaced: &'a Replaced<'a>) -> Self {
        Self { replaced, all_live: false, in_repeats: true, stays: None }
    }

    /// This change without the objects in `stays`.
    fn leaving(self, stays: &'a HashSet<NodeId>) -> Self {
        Self { stays: Some(stays), ..self }
    }

    /// Whether the members of `n` stay as they are.
    fn passes_over(self, n: &Node) -> bool {
        !self.in_repeats && matches!(n.kind, NodeKind::Repeat(_))
    }
}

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

    /// Whether the own fills or strokes of a group or layer around the object paint its shapes.
    pub fn is_painted(self) -> bool {
        self.painted
    }

    /// Whether the object is drawn with the shape that it has, and not clipped by: no effect around it
    /// reshapes it or builds a solid of it.
    pub(crate) fn keeps_shapes(self) -> bool {
        !(self.reshaped || self.solid || self.clipping)
    }

    /// Whether a group, layer or compound shape around the object takes its shapes.
    pub(crate) fn takes_shapes(self) -> bool {
        self.painted || self.shaped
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
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && n.appearance.items.iter().any(effects::draws)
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

pub(crate) fn three_d(n: &Node) -> bool {
    effects::has_solid(n) || effects::has_revolve(n)
}

/// Has `n` a geometry, 3D or Pathfinder effect? The operation of a compound shape is none.
pub(crate) fn reshapes(n: &Node) -> bool {
    effects::has_geometry(&n.appearance.effects) || three_d(n) || (!n.is_compound_shape() && effects::has_pathfinder(n))
}

/// Does live object `n` hold a live object whose effects shape what `n` draws, but not what the group that
/// takes its place draws?
fn loses_effects(n: &Node) -> bool {
    is_live(n) && n.children().into_iter().flatten().any(|c| holds_live_effect(c))
}

/// Do the shapes that a group around `n`, a symbol instance or a live object, paints change when `n` becomes
/// art?
fn changes_shapes(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_)) || samples_outside_repeats(n) || loses_effects(n)
}

/// [`changes_shapes`] for object `id` of `d`. The instances in the copies of a Repeat in an envelope stay
/// linked, so only the effects in such a Repeat count.
pub fn changes_shapes_in(d: &Document, id: NodeId) -> bool {
    let bent = |n: &Node| matches!(n.kind, NodeKind::Repeat(_)) && InstanceClip::of(d, id).bends_art();
    d.node(id).is_some_and(|n| if bent(n) { loses_effects(n) } else { changes_shapes(n) })
}

/// The symbol instances in `n`, which is at `clip`, that stay linked when `n` expands, because an envelope
/// bends them ([`InstanceClip::bends_art`]). With `expands` the envelopes in `n` expand as well, and what they
/// hold becomes art with them.
pub fn linked_in_envelopes(n: &Node, clip: InstanceClip, expands: bool) -> HashSet<NodeId> {
    fn add(n: &Node, clip: InstanceClip, expands: bool, linked: &mut HashSet<NodeId>) {
        if expands && matches!(n.kind, NodeKind::Envelope { .. }) {
            return;
        }
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) && clip.bends_art() {
            linked.insert(n.id);
        }
        let clip_at = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            add(c, clip.member(n, clip_at == Some(i)), expands, linked);
        }
    }
    let mut linked = HashSet::new();
    add(n, clip, expands, &mut linked);
    linked
}

/// Do the outlines of type `n` add shapes to what a group around it paints, beside its letters, which it
/// paints before and after? The outlines have a path for the paint of the type's frame or path, paths of the
/// areas of the character strokes that an uneven transform stretches, and the art of color glyphs.
pub fn outlines_add_shapes(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    let layout = || vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    n.type_path_shape().is_some()
        || (!effects::is_similarity(t.xf) && effects::has_stroked_letters(t))
        || layout().glyphs.iter().any(|g| g.colour.is_some())
}

/// Does expanding this Repeat make art of sampled symbols outside its nested Repeats? Those in an envelope
/// stay linked.
fn samples_outside_repeats(n: &Node) -> bool {
    fn makes_art(n: &Node, samples: bool) -> bool {
        !matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Envelope { .. })
            && (sampling_makes_art(n, samples) || n.children().into_iter().flatten().any(|c| makes_art(c, samples)))
    }
    matches!(&n.kind, NodeKind::Repeat(spec) if spec.source.iter().any(|c| makes_art(c, spec.samples_colors())))
}

/// Does what is around `n` take its shapes, and would they change with `change`? `scope` is the scope of
/// `n`.
fn reached(n: &Node, scope: PaintScope, change: Change<'_>) -> bool {
    if !n.visible || clips_copies(n) || change.stays.is_some_and(|stays| stays.contains(&n.id)) {
        return false;
    }
    if !change.all_live {
        return scope.painted && (change.replaced)(n);
    }
    // A compound shape has the art of the symbol instances in its area before and after.
    let shapes = if matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Repeat(_)) { scope.painted } else { scope.shaped };
    (shapes && (change.replaced)(n)) || (scope.shaped && loses_effects(n))
}

/// Whether an object in `n`, itself included, is [`reached`]. Without `own`, only by what is around `n`.
fn finds(n: &Node, scope: PaintScope, own: bool, change: Change<'_>) -> bool {
    if !own && !scope.shaped {
        return false;
    }
    let clip_at = n.clipping_path_index();
    let mut members = n.children().into_iter().flatten().enumerate();
    reached(n, scope, change) || (!change.passes_over(n) && members.any(|(i, c)| finds(c, scope.through(n, clip_at == Some(i), own), own, change)))
}

/// Do the own fills and strokes of `n`, or its area as a compound shape, reach an object ([`reached`])?
/// `clipping`: `n` is a clipping path or in one.
fn reaches(n: &Node, clipping: bool, change: Change<'_>) -> bool {
    if (clipping || !paints_members(n)) && !n.is_compound_shape() {
        return false;
    }
    let bare = PaintScope { clipping, ..PaintScope::default() };
    let clip_at = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| finds(c, bare.member(n, clip_at == Some(i)), false, change))
}

/// Does the app make the members of `n` again from its settings or original shapes, as it does those of a
/// graph or a Shaper group? They would replace the paint among them.
fn makes_members(n: &Node) -> bool {
    n.extras().graph.is_some() || n.extras().generated.is_some() || n.extras().shaper.is_some()
}

/// `n` with its own fills and strokes as art among its members, and a compound shape as its area. Its
/// hidden effects stay on it. `None` under an effect that reshapes the members, with a random Transform
/// effect on a fill or stroke, whose shares follow the id, or when the art would be incomplete.
fn painted_art(d: &Document, n: &Node, scope: PaintScope) -> Option<Node> {
    if stays_live(n, scope) {
        return None;
    }
    let refusals = live::generation_refusals();
    let evaluate = || effects::drawing_three_d_members(false, || effects::evaluate_container_with_paint_budget(Some(d), n));
    let mut art = effects::try_live_outlines(|| effects::try_whole_effects(evaluate)).ok()?.ok()??;
    if live::generation_refusals() != refusals {
        return None;
    }
    // The evaluated art has none of the geometry and Pathfinder effects of `n`, and those left are hidden.
    let stays = |e: &&Effect| !e.visible || !(effects::is_geometry(&e.id) || effects::is_pathfinder(&e.id));
    if n.appearance.effects.iter().any(|e| !e.visible) {
        art.appearance.effects = n.appearance.effects.iter().filter(stays).cloned().collect();
    }
    Some(art)
}

/// Make art of the paint of each group in `n` that [`reaches`] an object, outer groups first. The keys
/// of a blend stay: its steps are made of their paint. Returns whether `n` changed.
fn paint_reaching(d: &Document, n: &mut Node, scope: PaintScope, change: Change<'_>) -> bool {
    let mut changed = false;
    // Art in a group whose paint stays would be painted by it.
    let shaped = n.visible && scope.shaped;
    if !shaped
        && (change.all_live || !makes_members(n))
        && reaches(n, scope.clipping, change)
        && let Some(art) = painted_art(d, n, scope)
    {
        *n = art;
        changed = true;
    }
    if matches!(n.kind, NodeKind::Blend { .. }) || change.passes_over(n) {
        return changed;
    }
    let clip_at = n.clipping_path_index();
    let (clip, rest) = (scope.member(n, true), scope.member(n, false));
    // A stroke that becomes a path counts in the box an envelope maps from.
    let source = live::envelope_source(n);
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        let scope = if clip_at == Some(i) { clip } else { rest };
        if finds(c, scope, true, change) {
            changed |= paint_reaching(d, Arc::make_mut(c), scope, change);
        }
    }
    live::keep_envelope_source(n, source);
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

/// Add the objects in `n` that have to stay as they are to `kept`: those [`reached`], and for Expand each
/// [`reader`] too, with the live objects in them.
fn add_kept(n: &Node, scope: PaintScope, change: Change<'_>, kept: &mut HashSet<NodeId>) {
    add_kept_once(n, scope, false, change, kept);
}

/// [`add_kept`]. With `painted`, the own fills and strokes that [`paint_reaching`] makes art of count as none.
fn add_kept_once(n: &Node, scope: PaintScope, painted: bool, change: Change<'_>, kept: &mut HashSet<NodeId>) {
    if reached(n, scope, change) || (change.all_live && reader(n, scope)) {
        kept.insert(n.id);
        n.walk(&mut |c| {
            if change.all_live && is_replaced_live(c) {
                kept.insert(c.id);
            }
        });
    }
    if change.passes_over(n) {
        return;
    }
    let can_be_art = (change.all_live || !makes_members(n)) && !(n.visible && scope.shaped) && !stays_live(n, scope);
    let becomes_art = painted && can_be_art && reaches(n, scope.clipping, change);
    let clip_at = n.clipping_path_index();
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        add_kept_once(c, scope.through(n, clip_at == Some(i), !becomes_art), painted, change, kept);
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
    fn collect<'n>(n: &'n Node, scope: PaintScope, change: Change<'_>, out: &mut Vec<&'n AppearanceItem>) {
        if !(n.visible && scope.shaped) && !stays_live(n, scope) && reaches(n, scope.clipping, change) {
            out.extend(n.appearance.items.iter().filter(|i| effects::paints(i)));
        }
        let clip_at = n.clipping_path_index();
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            collect(c, scope.member(n, clip_at == Some(i)), change, out);
        }
    }
    let change = Change::expand(replaced);
    let mut stays = HashSet::new();
    add_painted_over(n, scope, change, &mut stays);
    leave_out_keys(n, change, &mut stays);
    collect(n, scope, change.leaving(&stays), out);
}

/// Can the own fills and strokes of `n`, a group with `scope`, not become art among its members, whatever they
/// are ([`painted_art`])?
fn stays_live(n: &Node, scope: PaintScope) -> bool {
    scope.reshaped || reshapes(n) || seeded_here(n)
}

/// Add the objects that the paint which [`stays_live`] on the groups in `n` reaches to `stays`.
fn add_painted_over(n: &Node, scope: PaintScope, change: Change<'_>, stays: &mut HashSet<NodeId>) {
    let clip_at = n.clipping_path_index();
    let paint_stays = stays_live(n, scope) && reaches(n, scope.clipping, change);
    let bare = PaintScope { clipping: scope.clipping, ..PaintScope::default() };
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        let is_clip = clip_at == Some(i);
        if paint_stays {
            add_kept(c, bare.member(n, is_clip), change, stays);
        }
        add_painted_over(c, scope.member(n, is_clip), change, stays);
    }
}

/// The objects `roots` of `d` that change when their groups' paint becomes art ([`paint_reaching`]),
/// which makes at most `limit` objects. The paint that reaches only objects that stay
/// ([`kept_under`]) stays too.
pub fn painted_roots(d: &Document, roots: &[NodeId], limit: usize, replaced: &Replaced<'_>) -> Vec<(NodeId, Node)> {
    roots_leaving(d, (roots, roots), limit, Change::expand(replaced))
}

/// [`roots_with_painted`] for the first of the two lists, without the paint that reaches only objects that
/// stay as they are. The second list has the objects to look for those in.
fn roots_leaving(d: &Document, (roots, around): (&[NodeId], &[NodeId]), limit: usize, change: Change<'_>) -> Vec<(NodeId, Node)> {
    let painted = roots_with_painted(d, roots, limit, change);
    if painted.is_empty() {
        return painted;
    }
    let stays = kept_with(d, around, &painted, change);
    if stays.is_empty() { painted } else { roots_with_painted(d, roots, limit, change.leaving(&stays)) }
}

/// `n` with the paint of the groups in it as art ([`paint_reaching`]), at most `limit` objects, without the
/// paint that reaches only objects that stay. `None` when no paint becomes art.
fn art_leaving(d: &Document, n: &Node, scope: PaintScope, change: Change<'_>, limit: usize) -> Option<Node> {
    fn paint(d: &Document, n: &Node, scope: PaintScope, change: Change<'_>, limit: usize) -> Option<Node> {
        if !finds(n, scope, true, change) {
            return None;
        }
        let mut art = n.clone();
        with_paint_budget(limit, || paint_reaching(d, &mut art, scope, change)).then_some(art)
    }
    let art = paint(d, n, scope, change, limit)?;
    let mut stays = HashSet::new();
    add_staying(&art, scope, change, &mut stays);
    if stays.is_empty() { Some(art) } else { paint(d, n, scope, change.leaving(&stays), limit) }
}

fn roots_with_painted(d: &Document, roots: &[NodeId], limit: usize, change: Change<'_>) -> Vec<(NodeId, Node)> {
    with_paint_budget(limit, || {
        let painted = roots.iter().filter_map(|id| {
            let (n, scope) = (d.node(*id)?, PaintScope::of(d, *id));
            if !finds(n, scope, true, change) {
                return None;
            }
            let mut n = n.clone();
            paint_reaching(d, &mut n, scope, change).then_some((*id, n))
        });
        painted.collect()
    })
}

/// The outermost group or layer with own fills or strokes around the object at `path` of `d`, and whether it
/// is in a blend, whose keys keep their paint.
fn outer_painted(d: &Document, path: &[usize]) -> Option<(NodeId, bool)> {
    let (&layer, rest) = path.split_first()?;
    let (mut n, mut blended) = (d.layers.get(layer)?, false);
    for &index in rest {
        if paints_members(n) {
            return Some((n.id, blended));
        }
        blended |= matches!(n.kind, NodeKind::Blend { .. });
        n = n.children()?.get(index)?;
    }
    None
}

/// The warning of a command that replaces objects also where the own paint of a group around them can't
/// become paths ([`before_targets`]).
pub const PAINTED_OVER: &str =
    "A fill or stroke of a group around replaced objects can't become paths, so it paints the new shapes too and the art can look different";

/// The editing layer of a dynamic symbol whose instances have appearance changes. The groups on it keep
/// their own paint ([`before_targets`]).
pub fn edited_layer_with_overrides(d: &Document) -> Option<NodeId> {
    let edit = d.symbol_edit.as_ref()?;
    if !d.symbols.iter().any(|s| s.name == edit.symbol && s.dynamic) {
        return None;
    }
    let names = d.symbol_family(&edit.symbol);
    let has_override = |root: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            found |= matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains(symbol))
                && n.extras().symbol_overrides.iter().any(|change| !change.is_empty());
        });
        found
    };
    (d.art_roots().any(|root| has_override(root))
        || (d.unknown.contains_key(vectorcraft_brush::DOC_KEY)
            && vectorcraft_brush::library(d).iter().flat_map(vectorcraft_brush::Brush::art).any(has_override)))
    .then_some(edit.layer)
}

/// Prepare `d` for a command that replaces the objects `ids` on its layers with art of other shapes: each group
/// or layer whose own fills and strokes reach one of them gets that paint as art among its members, at most
/// `limit` objects in all. Returns those of `ids` that would still change what the paint around them draws.
pub fn before_targets(d: &mut Document, ids: &[NodeId], mut limit: usize) -> Result<HashSet<NodeId>> {
    before_targets_with_budget(d, ids, &mut limit)
}

/// [`before_targets`] with the objects added by paint taken from `left`.
pub fn before_targets_with_budget(d: &mut Document, ids: &[NodeId], left: &mut usize) -> Result<HashSet<NodeId>> {
    prepare_targets(d, ids, left, false)
}

/// [`before_targets`] for a command that leaves the objects returned as they are. The paint that reaches only
/// those stays too.
pub fn before_leaving(d: &mut Document, ids: &[NodeId], mut limit: usize) -> Result<HashSet<NodeId>> {
    prepare_targets(d, ids, &mut limit, true)
}

/// The objects that have to stay in `roots` of `d` once those in `painted` are put in their places.
fn kept_with(d: &Document, roots: &[NodeId], painted: &[(NodeId, Node)], change: Change<'_>) -> HashSet<NodeId> {
    let painted: HashMap<NodeId, &Node> = painted.iter().map(|(id, n)| (*id, n)).collect();
    let mut kept = HashSet::new();
    for id in roots {
        if let Some(n) = painted.get(id).copied().or_else(|| d.node(*id)) {
            add_staying(n, PaintScope::of(d, *id), change, &mut kept);
        }
    }
    kept
}

/// [`add_kept`] without the objects in the keys of a blend that expands: its steps take the places of those
/// and are prepared by themselves ([`before_steps`]).
fn add_staying(n: &Node, scope: PaintScope, change: Change<'_>, kept: &mut HashSet<NodeId>) {
    add_kept(n, scope, change, kept);
    leave_out_keys(n, change, kept);
}

/// Take the objects in the keys of the blends in `n` that expand out of `kept`.
fn leave_out_keys(n: &Node, change: Change<'_>, kept: &mut HashSet<NodeId>) {
    if !change.all_live || kept.is_empty() {
        return;
    }
    n.walk(&mut |blend| {
        if matches!(blend.kind, NodeKind::Blend { .. }) && !kept.contains(&blend.id) {
            blend.walk(&mut |c| {
                kept.remove(&c.id);
            });
        }
    });
}

/// [`before_targets_with_budget`], and with `leaves` [`before_leaving`].
fn prepare_targets(d: &mut Document, ids: &[NodeId], left: &mut usize, leaves: bool) -> Result<HashSet<NodeId>> {
    let paths = d.index_paths(ids.iter().copied());
    let (mut around, mut to_paint, mut seen) = (vec![], vec![], HashSet::new());
    for (id, blended) in ids.iter().filter_map(|id| outer_painted(d, paths.get(id)?)) {
        if seen.insert(id) {
            around.push(id);
            if !blended {
                to_paint.push(id);
            }
        }
    }
    if around.is_empty() {
        return Ok(HashSet::new());
    }
    // Groups on this layer keep their paint available for instance overrides.
    if let Some(layer) = edited_layer_with_overrides(d) {
        to_paint.retain(|id| !d.ancestry(*id).is_some_and(|a| a.contains(&layer)));
    }
    let targets: HashSet<NodeId> = ids.iter().copied().collect();
    let replaced = |n: &Node| targets.contains(&n.id);
    let change = Change::only(&replaced);
    let painted = if leaves { roots_leaving(d, (&to_paint, &around), *left, change) } else { roots_with_painted(d, &to_paint, *left, change) };
    let counts: Vec<_> = painted.iter().map(|(id, _)| (*id, d.node(*id).map_or(0, Node::count_with_masks))).collect();
    put_painted(d, painted)?;
    for (id, before) in counts {
        let after = d.node(id).map_or(0, Node::count_with_masks);
        *left = left.saturating_sub(after.saturating_sub(before));
    }
    Ok(kept_with(d, &around, &[], change))
}

/// [`before_targets`] for the objects that `replaced` picks in `n`, a root of stored art, such as that of a
/// symbol. Paint conversion makes at most `limit` objects. Without `convert` the paint in `n` stays.
/// Returns whether a group still paints one of the objects that `replaced` picks.
pub fn before_stored(d: &mut Document, n: &mut Node, replaced: &Replaced<'_>, convert: bool, limit: usize) -> bool {
    let (scope, change) = (PaintScope::default(), Change::only(replaced));
    if convert {
        return with_paint_budget(limit, || !before_replacing(d, n, scope, change).is_empty());
    }
    finds(n, scope, true, change)
}

/// Does `n` hold one of `targets`, in opacity masks too?
fn holds_any(n: &Node, targets: &HashSet<NodeId>) -> bool {
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |c| found |= targets.contains(&c.id));
    found
}

/// [`before_stored`] for `targets` in `n` and in the art of each opacity mask in it. Objects that share a mask go
/// on sharing it: `masks` has the masks looked at so far, all with the same `convert`.
fn before_stored_in(d: &mut Document, n: &mut Node, targets: &HashSet<NodeId>, convert: bool, limit: usize, masks: &mut ChangedMasks) -> bool {
    fn in_masks(d: &mut Document, n: &mut Node, targets: &HashSet<NodeId>, convert: bool, limit: usize, masks: &mut ChangedMasks) -> bool {
        let mut over = false;
        if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
            && let Some(art) = masks.changed(&mask.art, |art, masks| {
                if !holds_any(art, targets) {
                    return None;
                }
                let mut art = Node::clone(art);
                over = before_stored_in(d, &mut art, targets, convert, limit, masks);
                convert.then(|| Arc::new(art))
            })
        {
            mask.art = art;
        }
        for c in n.children_mut().into_iter().flatten().filter(|c| holds_any(c, targets)) {
            over |= in_masks(d, Arc::make_mut(c), targets, convert, limit, masks);
        }
        over
    }
    let over = before_stored(d, n, &|c| targets.contains(&c.id), convert, limit);
    in_masks(d, n, targets, convert, limit, masks) || over
}

/// [`before_targets`] for those of the objects `ids` that are in stored art or in opacity masks. The paint in
/// a dynamic symbol stays, as its instances and variants refer to the objects in it. Returns whether a group
/// still paints one of the objects.
pub fn before_stored_targets(d: &mut Document, ids: &[NodeId], limit: usize) -> bool {
    let targets: HashSet<NodeId> = ids.iter().copied().filter(|id| d.node(*id).is_none()).collect();
    if targets.is_empty() {
        return false;
    }
    let symbols = d.layers.len();
    let holding: Vec<(usize, Arc<Node>)> = d.art_roots().cloned().enumerate().filter(|(_, root)| holds_any(root, &targets)).collect();
    let mut over = false;
    let (mut converted, mut left) = (ChangedMasks::default(), ChangedMasks::default());
    for (i, mut root) in holding {
        let symbol = i.checked_sub(symbols).and_then(|i| d.symbols.get(i));
        let convert = symbol.is_none_or(|sym| !sym.dynamic);
        let masks = if convert { &mut converted } else { &mut left };
        over |= before_stored_in(d, Arc::make_mut(&mut root), &targets, convert, limit, masks);
        if let Some(place) = d.art_roots_mut().nth(i) {
            *place = root;
        }
    }
    over
}

/// Put `painted`, the objects that [`painted_roots`] changed, in their places in `d`.
pub fn put_painted(d: &mut Document, painted: Vec<(NodeId, Node)>) -> Result<()> {
    let ids: Vec<NodeId> = painted.iter().map(|(id, _)| *id).collect();
    d.keep_envelope_sources(&ids, |d| -> Result<()> {
        for (id, mut n) in painted {
            adopt(d, &mut n);
            effects::settle_object_pieces(d, &mut n, in_clipping_path(d, id));
            *d.node_mut(id).ok_or(EngineError::NoNode(id))? = n;
        }
        Ok(())
    })
}

/// The objects under `roots` of `d` that have to stay as they are when a step replaces what `replaced`
/// picks.
pub fn kept_under(d: &Document, roots: &[NodeId], replaced: &Replaced<'_>) -> HashSet<NodeId> {
    let mut kept = HashSet::new();
    for id in roots {
        if let Some(n) = d.node(*id) {
            add_kept(n, PaintScope::of(d, *id), Change::expand(replaced), &mut kept);
        }
    }
    kept
}

/// [`kept_under`] once the paint of the groups in `roots` that can become art is art ([`painted_roots`]),
/// found without making that art. Paint that makes too many objects or incomplete art stays too, and what it
/// reaches is not found here.
pub fn kept_beside_art(d: &Document, roots: &[NodeId], replaced: &Replaced<'_>) -> HashSet<NodeId> {
    let mut kept = HashSet::new();
    for id in roots {
        if let Some(n) = d.node(*id) {
            add_kept_once(n, PaintScope::of(d, *id), true, Change::expand(replaced), &mut kept);
        }
    }
    kept
}

/// Those of the objects `ids` that [`before_leaving`] returns, found without making the art of any paint. Paint
/// that makes too many objects or incomplete art stays too, and what it reaches is not found here. The keys of a
/// blend count as members of a group, which its steps become in Expand.
pub fn left_beside_art(d: &Document, ids: &[NodeId]) -> HashSet<NodeId> {
    let paths = d.index_paths(ids.iter().copied());
    let around: HashSet<NodeId> = ids.iter().filter_map(|id| outer_painted(d, paths.get(id)?)).map(|(id, _)| id).collect();
    let mut kept = HashSet::new();
    if around.is_empty() {
        return kept;
    }
    let edited = edited_layer_with_overrides(d);
    let targets: HashSet<NodeId> = ids.iter().copied().collect();
    let replaced = |n: &Node| targets.contains(&n.id);
    for n in around.iter().filter_map(|id| d.node(*id)) {
        let paint_stays = edited.is_some_and(|layer| d.ancestry(n.id).is_some_and(|a| a.contains(&layer)));
        add_kept_once(n, PaintScope::of(d, n.id), !paint_stays, Change::only(&replaced), &mut kept);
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
    let change = Change::expand(&none);
    if !holds_reader(n, scope) && !finds(n, scope, true, change) {
        return HashSet::new();
    }
    fix_ids(d, n);
    // The paint becomes art in the room that the steps leave, which the caller takes from its budget
    // with the art.
    let room = live::generation_left().unwrap_or_else(live::max_generated).saturating_sub(n.count_with_masks());
    if let Some(art) = art_leaving(d, n, scope, change, room) {
        *n = art;
        adopt(d, n);
    }
    let mut kept = HashSet::new();
    add_kept(n, scope, change, &mut kept);
    kept
}

/// Prepare `n`, art with `scope` that a Repeat placed, for expanding the sampled symbol instances in it, and
/// with `nested` the Repeats too. Without it what is in a Repeat stays as it is. The instances in `linked` stay
/// linked ([`linked_in_envelopes`]). The objects this adds are taken from `left`. Returns the objects that stay.
pub fn before_samples(
    d: &mut Document,
    n: &mut Node,
    scope: PaintScope,
    nested: bool,
    linked: &HashSet<NodeId>,
    left: &mut usize,
) -> HashSet<NodeId> {
    let sampled = |n: &Node| sampling_makes_art(n, false) && !linked.contains(&n.id);
    // A placed document that is still live here has to stay, and is found in each copy.
    let makes_art = |n: &Node| sampled(n) || is_placed(n) || repeats_sampled_but(n, linked);
    let change = if nested { Change::expand(&makes_art) } else { Change { in_repeats: false, ..Change::only(&sampled) } };
    if let Some(mut art) = art_leaving(d, n, scope, change, *left) {
        // Check how many nodes the finished art adds before adopting it.
        let added = art.count_with_masks().saturating_sub(n.count_with_masks());
        if added <= *left {
            *left -= added;
            adopt(d, &mut art);
            *n = art;
        }
    }
    let mut kept = HashSet::new();
    add_kept(n, scope, change, &mut kept);
    kept
}

fn before_replacing(d: &mut Document, n: &mut Node, scope: PaintScope, change: Change<'_>) -> HashSet<NodeId> {
    if finds(n, scope, true, change) && paint_reaching(d, n, scope, change) {
        adopt(d, n);
    }
    let mut kept = HashSet::new();
    add_kept(n, scope, change, &mut kept);
    kept
}

/// Is `n` a Repeat whose copies can hold symbol instances with sampled colors, which become art?
pub fn repeats_sampled(n: &Node) -> bool {
    repeats_sampled_but(n, &HashSet::new())
}

/// [`repeats_sampled`] without counting the instances in `linked`.
pub fn repeats_sampled_but(n: &Node, linked: &HashSet<NodeId>) -> bool {
    /// `samples`: a Repeat around `n` samples colors.
    fn makes_art(n: &Node, samples: bool, linked: &HashSet<NodeId>) -> bool {
        let samples = samples || matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors());
        (sampling_makes_art(n, samples) && !linked.contains(&n.id)) || n.children().into_iter().flatten().any(|c| makes_art(c, samples, linked))
    }
    matches!(n.kind, NodeKind::Repeat(_)) && makes_art(n, false, linked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::Appearance;
    use vectorcraft_doc::live::{BlendSpacing, BlendSpec};

    #[test]
    fn expanding_a_repeat_leaves_sampled_symbols_in_nested_repeats_live() {
        let mut symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        symbol.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
        let symbol = Arc::new(symbol);
        let nested = Node::new(NodeId(2), NodeKind::Repeat(RepeatSpec::radial(vec![symbol.clone()], 2, None)));
        let outer = |source| Node::new(NodeId(1), NodeKind::Repeat(RepeatSpec::radial(source, 2, None)));
        let repeat = outer(vec![Arc::new(nested)]);
        assert!(repeats_sampled(&repeat));
        assert!(!changes_shapes(&repeat));
        assert!(changes_shapes(&outer(vec![symbol])));
    }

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

    /// Without room for the paths of the group's stroke, the stroke stays and the instance is returned.
    #[test]
    fn paint_past_the_object_limit_stays_with_the_object_it_reaches() {
        let paint = Paint::solid(Color::rgb8(0, 0, 0));
        let square = Node::path(NodeId(11), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let dot = Node::new(NodeId(12), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        let mut group = Node::group(NodeId(10), vec![Arc::new(square), Arc::new(dot)]);
        group.appearance = Appearance::basic(Paint::None, paint, 1.0).into();
        for (limit, kept) in [(0, vec![NodeId(12)]), (1_024, vec![])] {
            let mut d = Document::new(100.0, 100.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group.clone()).unwrap();
            d.fix_next_id();
            let stays: Vec<NodeId> = before_targets(&mut d, &[NodeId(12)], limit).unwrap().into_iter().collect();
            assert_eq!(stays, kept, "limit {limit}");
            assert_eq!(d.node(NodeId(10)).unwrap().appearance.stroke().is_some(), limit == 0, "limit {limit}: the group's stroke");
        }
    }

    /// A group with a stroke of its own that holds a square and `member`.
    fn painted(id: u64, member: Node) -> Node {
        let paint = Paint::solid(Color::rgb8(0, 0, 0));
        let square =
            Node::path(NodeId(id + 1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let mut group = Node::group(NodeId(id), vec![Arc::new(square), Arc::new(member)]);
        group.appearance = Appearance::basic(Paint::None, paint, 1.0).into();
        group
    }

    fn offset() -> Effect {
        Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true }
    }

    /// An object that stays because the paint of the group next to it does leaves the paint of the groups
    /// further out alone. An object that this paint reaches too makes art of it.
    #[test]
    fn expand_leaves_the_paint_that_reaches_only_objects_that_stay() {
        let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        let replaced = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. });
        for (beside, changed) in [(None, vec![]), (Some(instance(40)), vec![NodeId(10)])] {
            let mut inner = painted(20, instance(30));
            inner.appearance.effects.push(offset());
            let mut outer = painted(10, inner);
            outer.children_mut().unwrap().extend(beside.map(Arc::new));
            let mut paint = vec![];
            collect_reaching_paint(&outer, PaintScope::default(), &replaced, &mut paint);
            assert_eq!(paint.len(), changed.len(), "the strokes that Expand reports");
            let mut d = Document::new(100.0, 100.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, outer).unwrap();
            d.fix_next_id();
            assert_eq!(kept_beside_art(&d, &[NodeId(10)], &replaced), HashSet::from([NodeId(30)]), "found before the paint becomes art");
            let roots = painted_roots(&d, &[NodeId(10)], 1_024, &replaced);
            assert_eq!(roots.iter().map(|(id, _)| *id).collect::<Vec<_>>(), changed);
            put_painted(&mut d, roots).unwrap();
            assert_eq!(kept_under(&d, &[NodeId(10)], &replaced), HashSet::from([NodeId(30)]));
        }
    }

    /// A compound shape draws its area, so the stroke of a group around the shape does not reach the instance in it.
    #[test]
    fn an_instance_stays_only_where_paint_that_stays_reaches_it() {
        let instance = || Node::new(NodeId(30), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        let replaced = |n: &Node| matches!(n.kind, NodeKind::SymbolInstance { .. });
        let mut shape = Node::group(NodeId(20), vec![Arc::new(instance())]);
        shape.extras_mut().compound_shape = true;
        let cases = [
            ("a stroke that becomes art", painted(10, instance()), false, vec![]),
            ("a stroke that stays", painted(10, instance()), true, vec![NodeId(30)]),
            ("a compound shape in the group", painted(10, shape), true, vec![]),
        ];
        for (what, mut group, reshaped, kept) in cases {
            group.appearance.effects.extend(reshaped.then(offset));
            let mut d = Document::new(100.0, 100.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            d.fix_next_id();
            let found: Vec<NodeId> = kept_beside_art(&d, &[NodeId(10)], &replaced).into_iter().collect();
            assert_eq!(found, kept, "{what}");
        }
    }

    /// [`left_beside_art`] finds the objects that [`before_leaving`] returns, and the document stays as it is.
    #[test]
    fn the_objects_left_are_found_without_making_art_of_paint() {
        let member = || {
            let paint = Paint::solid(Color::rgb8(0, 0, 0));
            Node::path(NodeId(30), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::basic(paint.clone(), paint, 2.0))
        };
        let mut hidden = member();
        hidden.visible = false;
        let mut inner = painted(20, member());
        inner.appearance.effects.push(offset());
        let cases = [
            ("a stroke that becomes art", painted(10, member()), false, vec![]),
            ("a stroke that stays", painted(10, member()), true, vec![NodeId(30)]),
            ("a hidden member", painted(10, hidden), true, vec![]),
            ("a stroke that stays, in a group with another", painted(10, inner), false, vec![NodeId(30)]),
        ];
        for (what, mut group, reshaped, left) in cases {
            group.appearance.effects.extend(reshaped.then(offset));
            let mut d = Document::new(100.0, 100.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            d.fix_next_id();
            let found: Vec<NodeId> = left_beside_art(&d, &[NodeId(30)]).into_iter().collect();
            assert_eq!(found, left, "{what}");
            let returned: Vec<NodeId> = before_leaving(&mut d, &[NodeId(30)], 1_024).unwrap().into_iter().collect();
            assert_eq!(returned, left, "{what}: the command");
        }
    }

    /// The stroke of a group in an opacity mask that two objects share becomes art once, and the objects go on sharing
    /// the mask.
    #[test]
    fn paint_in_a_shared_opacity_mask_becomes_art_for_both_objects() {
        let instance = Node::new(NodeId(30), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: craft_geom::Affine::IDENTITY });
        let mask = vectorcraft_doc::OpacityMask::new(painted(20, instance), true);
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        for id in [11, 12] {
            let object = Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())));
            d.insert(Some(layer), 0, object).unwrap();
        }
        d.raise_next_id(100);
        assert!(!before_stored_targets(&mut d, &[NodeId(30)], 1_024), "no paint is left over the instance");
        let [one, two] = [11, 12].map(|id| &d.node(NodeId(id)).unwrap().extras().mask.as_ref().unwrap().art);
        assert!(one.appearance.stroke().is_none(), "the stroke of the group is art");
        assert!(Arc::ptr_eq(one, two), "the objects share the mask");
    }

    /// The search for an object goes through an opacity mask once when many objects share it: 40 masks inside each
    /// other, each on two objects, would take 2^40 visits otherwise.
    #[test]
    fn finds_objects_in_deeply_shared_opacity_masks() {
        let bottom = NodeId(10);
        let mut art = Node::group(bottom, vec![]);
        for id in (11..131).step_by(3) {
            let mask = vectorcraft_doc::OpacityMask::new(art, true);
            let children = [id + 1, id + 2].map(|id| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone())))));
            art = Node::group(NodeId(id), children.into());
        }
        assert!(!holds_any(&art, &HashSet::from([NodeId(9)])));
        assert!(holds_any(&art, &HashSet::from([bottom])));
    }

    /// The same for the art of a blend's steps and of a Repeat's copies.
    #[test]
    fn steps_and_copies_keep_the_paint_that_reaches_only_objects_that_stay() {
        let square = |id| {
            let paint = Paint::solid(Color::rgb8(0, 0, 0));
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0)))
        };
        // The effect of the live object inside shapes what the one around it draws.
        let mut nested = Node::new(NodeId(31), NodeKind::Intertwine { children: vec![square(32), square(33)] });
        nested.appearance.effects.push(offset());
        let live = Node::new(NodeId(30), NodeKind::Intertwine { children: vec![Arc::new(nested), square(34)] });
        let mut inner = painted(20, live);
        inner.appearance.effects.push(offset());
        let mut d = Document::new(100.0, 100.0);
        d.raise_next_id(100);
        let outer = painted(10, inner);
        let (mut steps, mut copy) = (outer.clone(), outer.clone());
        let kept = [
            before_steps(&mut d, &mut steps, PaintScope::default()),
            before_samples(&mut d, &mut copy, PaintScope::default(), true, &HashSet::new(), &mut 1_024),
        ];
        for (n, kept) in [steps, copy].iter().zip(kept) {
            assert_eq!(n.appearance.items, outer.appearance.items, "the outer group keeps its stroke");
            assert_eq!(kept.len(), 2, "the two live objects stay: {kept:?}");
        }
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
