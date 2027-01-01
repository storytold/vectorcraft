//! Symbol instances replaced by their art.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use serde_json::json;
use vectorcraft_doc::text::wrap_outline_units;
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, OpacityMask, TextWrap, random_transform};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects;

use crate::expand::reads_own_paint;
use crate::wraps::{note_dropped, pieces_join, runs_inside};

/// The natural size `d` records for symbol `name` (`None` when it records none).
pub fn stored_natural_size(d: &Document, name: &str) -> Option<(f64, f64)> {
    d.unknown.get(SIZES_KEY).and_then(|m| m.get(name)).and_then(|v| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?)))
}

pub fn set_natural_size(d: &mut Document, name: &str, size: Option<(f64, f64)>) {
    let m = d.unknown.entry(SIZES_KEY.to_string()).or_insert_with(|| json!({}));
    if let Some(o) = m.as_object_mut() {
        match size {
            Some((w, h)) => o.insert(name.into(), json!([w, h])),
            None => o.remove(name),
        };
    }
}

/// What the objects around a symbol instance do with its art. [`expanded_instance`] finds the objects around
/// an instance on the layers of the document. This is for an instance in a copy, or in the stored art of a
/// symbol, a pattern, a graph design, a brush or an opacity mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstancePlace {
    /// A 3D effect around the instance builds faces from its art.
    pub solid: bool,
    /// An envelope around the instance bends its art.
    pub enveloped: bool,
}

impl InstancePlace {
    /// The place of object `id` on the layers of `d`.
    pub fn of(d: &Document, id: NodeId) -> Self {
        Self { solid: effects::in_faces(d, id), enveloped: InstanceClip::of(d, id).in_envelope }
    }

    /// The place of the members of `n`, an object for `d` at this place.
    pub fn inside(self, d: &Document, n: &Node) -> Self {
        Self { solid: self.solid || effects::builds_faces(d, n), enveloped: self.enveloped || matches!(n.kind, NodeKind::Envelope { .. }) }
    }

    /// The place of the art of `mask`, the opacity mask of an object at this place. A 3D effect builds no
    /// faces from it, and an envelope bends it when it is linked.
    pub fn in_mask(self, mask: &OpacityMask) -> Self {
        Self { solid: false, enveloped: self.enveloped && mask.linked }
    }
}

/// The art of instance `inst` in document space (fresh ids), which draws as `inst` does: with the
/// instance's own appearance changes, stain and generated color and the effects of its fill and stroke
/// ([`add_row_effects`]), placed through its symbol's 9-slice
/// guides when it has them. The art's bounding boxes turn with the instance's own box, so after
/// Reset Bounding Box they stand as the instance's box does. The instance's opacity mask goes on
/// the art or on a wrapper when the art already has a mask, and so do its attributes. The art or the
/// wrapper has the instance's mode in a compound shape ([`Node::stand_in_for`]). The wrapper carries the instance's
/// compositing, object effects ([`vectorcraft_doc::symbol_overrides::art_effects`]) and box angle, and
/// the text wrap options that the art has in the symbol. An instance draws no fills or strokes of its own,
/// so the wrapper gets none, unless the faces that a 3D effect builds from the instance follow them
/// ([`reads_own_paint`], which takes the solids of `place`).
///
/// An instance that is drawn on a perspective plane, or that has geometry effects of its own that run before
/// those of its fill and stroke, gives the art drawn for it ([`drawn_instance`]).
///
/// Transform effects with Random on in the art get the values they have in `inst`, with Random off
/// ([`random_transform::settle_where`]). Those of `inst` itself keep Random on: they have the same values
/// on an object with the id of `inst`.
pub fn expanded_instance(d: &mut Document, inst: &Node, place: InstancePlace) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return None };
    let shown = with_drawn_row_effects(d, inst, place);
    if is_drawn(&shown) {
        return drawn_instance(d, &shown, place.solid);
    }
    let sym = d.symbols.iter().find(|s| &s.name == symbol)?;
    let own = sym.art.clone();
    let art = vectorcraft_doc::symbol_overrides::instance_art(&own, &shown);
    let mut placed = d.place_symbol_art_for_angle(symbol, &art, *xf, inst.bbox_angle)?;
    let drawn = add_row_effects(d, &shown, &mut placed);
    random_transform::settle_where(&mut placed, &|_| true);
    // The art drawn for type or a live object can hold an id more than once.
    let mut art = if drawn { d.reid_drawn(placed.clone()) } else { d.reid_with_connectors(&placed) };
    if d.symbol_nine_slice(symbol).is_some() {
        // The guides change the distances in a symbol set, so its copy takes the Symbol Set Density of the
        // set in the symbol here. A density under the id of an object on a layer is that object's.
        let mut densities = d.set_densities_of(std::slice::from_ref(&*own));
        densities.retain(|id, _| d.node(*id).is_none());
        d.carry_set_densities(&placed, &art, &densities);
    }
    art.keep_connector_routes();
    let mask = &inst.extras().mask;
    let effects = vectorcraft_doc::symbol_overrides::art_effects(inst);
    if inst.isolate
        || inst.knockout_shape
        || inst.opacity < 1.0
        || inst.blend != vectorcraft_color::BlendMode::Normal
        || !effects.is_empty()
        || (mask.is_some() && art.extras().mask.is_some())
        || (inst.extras().attrs.is_some() && art.extras().attrs.is_some())
    {
        let wrap = art.extras_mut().wrap.take();
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(art)]);
        group.extras_mut().wrap = wrap;
        group.bbox_angle = inst.bbox_angle;
        group.appearance.effects = effects;
        // Only an effect of the instance reads its paint, so an instance that needs it always gets the wrapper.
        if reads_own_paint(d, inst, place.solid) {
            group.appearance.items = inst.appearance.items.clone();
            group.appearance.contents_index = inst.appearance.contents_index;
        }
        group.opacity = inst.opacity;
        group.blend = inst.blend;
        group.isolate = inst.isolate;
        group.knockout = vectorcraft_doc::Knockout::Off;
        group.knockout_shape = inst.knockout_shape;
        group.extras_mut().mask = mask.clone();
        group.stand_in_for(inst);
        d.mark_clipping_replacement(&[inst.id], &mut group);
        return Some(group);
    }
    if let Some(mask) = mask {
        art.extras_mut().mask = Some(mask.clone());
    }
    art.stand_in_for(inst);
    d.mark_clipping_replacement(&[inst.id], &mut art);
    Some(art)
}

/// Does [`expanded_instance`] give the art drawn for `inst` of `d` or for a copy of it at `place`?
pub fn gives_drawn_art(d: &Document, inst: &Node, place: InstancePlace) -> bool {
    matches!(inst.kind, NodeKind::SymbolInstance { .. }) && is_drawn(&with_drawn_row_effects(d, inst, place))
}

/// Is instance `inst` drawn on a perspective plane, or with geometry effects of its own that run before those of
/// its fill and stroke?
fn is_drawn(inst: &Node) -> bool {
    drawn_on_plane(inst) || effects::own_effects_run_before_rows(inst)
}

/// Instance `inst` of `d`, or a copy at `place`, with the effects of its fills and strokes that change what it
/// draws there. A color adjustment is applied to its paint, which can stain the art. An envelope and the
/// faces of a 3D effect take the art of the instance, in the colors of that stain, without the other effects of
/// its fills and strokes.
fn with_drawn_row_effects<'a>(d: &Document, inst: &'a Node, place: InstancePlace) -> Cow<'a, Node> {
    if !has_row_effects(inst) {
        return Cow::Borrowed(inst);
    }
    let mut drawn = effects::with_adjusted_rows(d, inst);
    let taken = |place: InstancePlace| place.solid || place.enveloped;
    if taken(place) || taken(InstancePlace::of(d, inst.id)) || effects::builds_faces(d, inst) {
        drawn.to_mut().appearance.items.iter_mut().for_each(|item| item.effects_mut().clear());
    }
    drawn
}

/// Does a visible fill or stroke of `n` have a visible effect?
fn has_row_effects(n: &Node) -> bool {
    n.appearance.items.iter().any(|item| item.visible() && item.effects().iter().any(|e| e.visible))
}

/// Is instance `inst` drawn on its perspective plane? One with a 3D effect draws the solid of its flat art.
fn drawn_on_plane(inst: &Node) -> bool {
    inst.projection().is_some() && !effects::has_solid(inst) && !effects::has_revolve(inst)
}

thread_local! {
    /// Whether an object went without effects ([`add_row_effects`]) in the running [`noting_row_effects_left_out`].
    static ROW_EFFECTS_LEFT_OUT: Cell<bool> = const { Cell::new(false) };
}

/// Run `run` and report whether art from [`expanded_instance`] kept an object without its instance's fill
/// and stroke effects. This happens when the object shows a placed document or makes too many objects.
pub fn noting_row_effects_left_out<T>(run: impl FnOnce() -> T) -> (T, bool) {
    let outer = ROW_EFFECTS_LEFT_OUT.replace(false);
    let out = run();
    (out, ROW_EFFECTS_LEFT_OUT.replace(outer))
}

/// Give `placed`, the art that instance `inst` of `d` places, the effects that the fill and stroke of
/// `inst` pass on to it, where the objects in it can have them
/// ([`effects::keep_instance_row_effects`]), and note when one goes without them
/// ([`noting_row_effects_left_out`]). → whether an object in it became the art drawn for it.
fn add_row_effects(d: &Document, inst: &Node, placed: &mut Node) -> bool {
    if !effects::passes_row_effects(inst) {
        return false;
    }
    let _paths = effects::TypeOnOnePath::under_ancestors_of(d, inst.id);
    let _marks = crate::intertwine::marks_around(d, inst.id);
    let kept = effects::keep_instance_row_effects(d, inst, placed);
    if kept.replaced {
        effects::settle_raised_copies(placed);
        effects::settle_object_pieces(d, placed, crate::in_clipping_path(d, inst.id));
    }
    note_dropped(kept.wrap_dropped);
    ROW_EFFECTS_LEFT_OUT.set(ROW_EFFECTS_LEFT_OUT.get() || kept.left_out);
    kept.replaced
}

/// The art drawn for instance `inst` ([`crate::instance_group_as_drawn`]), with fresh ids and what belongs
/// to `inst` as an object. The art of an instance in perspective stays attached to its plane. With `solid`,
/// a 3D effect around a copy builds faces from the art.
fn drawn_instance(d: &mut Document, inst: &Node, solid: bool) -> Option<Node> {
    let faces = solid || crate::analysis::shows_faces(d, inst);
    let (mut art, wrap_dropped) = {
        let _paths = effects::TypeOnOnePath::under_ancestors_of(d, inst.id);
        let _marks = crate::intertwine::marks_around(d, inst.id);
        crate::instance_group_as_drawn(d, inst, faces)?
    };
    effects::settle_object_pieces_in(d, &mut art, crate::in_clipping_path(d, inst.id), solid);
    effects::unmark_inlines(&mut art);
    random_transform::settle_where(&mut art, &|_| true);
    let mut art = d.reid_drawn(art);
    art.keep_connector_routes();
    art.extras_mut().perspective = inst.drawn_plane();
    place_drawn_boxes(&mut art, inst);
    art.stand_in_for(inst);
    d.mark_clipping_replacement(&[inst.id], &mut art);
    note_dropped(wrap_dropped);
    Some(art)
}

/// Turn the boxes of `art`, the art drawn for instance `inst`, to the box of `inst`, as
/// [`Document::place_symbol_art_for_angle`] does. An object that the drawing made has an upright box,
/// which stays, and so do the boxes in the art of an instance in perspective.
fn place_drawn_boxes(art: &mut Node, inst: &Node) {
    if inst.projection().is_some() {
        return;
    }
    if let NodeKind::SymbolInstance { xf, .. } = &inst.kind {
        let turn = vectorcraft_doc::orient::placed_turn(inst.bbox_angle, *xf);
        if turn != 0.0 {
            art.turn_non_upright_boxes(turn);
        }
    }
    art.bbox_angle = inst.bbox_angle;
}

/// Give `art`, which [`expanded_instance`] made of `inst`, the text wrap options of `inst`
/// ([`Node::take_text_wrap`]). When the art is a group whose objects share text wrap options, these
/// objects take the instance's instead, unless they are too large together
/// ([`Node::replace_shared_text_wrap`]). Art too large for the instance's options, or art or an object in
/// it with too many pieces to join for them ([`pieces_join`]), keeps those it has in the symbol, and the
/// loss is noted ([`note_dropped`]). When those are the same, art that is too large keeps them without a
/// note, and what has too many pieces has none.
pub fn take_instance_wrap(art: &mut Node, inst: &Node) {
    take_nested_instance_wrap(art, inst, |_| None);
}

/// [`take_instance_wrap`] for `art` with instances that the command expands too. `settled` gives a copy of
/// `art` with those expanded, in which the objects keep their ids and the art of an instance, or each member
/// when they share options, has the options of the instance. The limits go by that copy. Without one they go by `art`.
pub fn take_nested_instance_wrap(art: &mut Node, inst: &Node, settled: impl FnOnce(&Node) -> Option<Node>) {
    let Some(wrap) = inst.extras().wrap else { return };
    let found = art.found_text_wrap();
    let settled = settled(art);
    let settled = settled.as_ref();
    if art.replace_shared_text_wrap_sized(inst, |n| settled.unwrap_or(n).found_wrap_units()) {
        if runs_inside(wrap) && pieces_join(inst) {
            let mut unjoined = HashSet::new();
            settled.unwrap_or(art).walk(&mut |n| {
                if n.extras().wrap.is_some() && !pieces_join(n) {
                    unjoined.insert(n.id);
                }
            });
            restore_unjoined(art, inst, found, &unjoined);
        }
        return;
    }
    let own = art.extras().wrap;
    // Objects that share options keep them only when they are too large for the instance's.
    let members_too_large = own.is_none() && found.is_some();
    let too_large = art.take_text_wrap_sized(inst, |n| wrap_outline_units(settled.unwrap_or(n))) || members_too_large;
    let taken = art.extras().wrap.is_some_and(runs_inside);
    let unjoined = taken && pieces_join(inst) && !pieces_join(settled.unwrap_or(art));
    if unjoined || (own.is_some() && art.extras().wrap.is_none()) {
        art.extras_mut().wrap = own.filter(|_| !unjoined || own != Some(wrap));
    }
    note_dropped(unjoined || (too_large && found != Some(wrap)));
}

/// Give the shown objects in `art` that took the options of `inst` for the ones they shared, `found`, those
/// back when they are among `unjoined`, the objects with too many pieces to join for the new ones, or none
/// when `found` is the same. Notes the loss ([`note_dropped`]).
fn restore_unjoined(art: &mut Node, inst: &Node, found: Option<TextWrap>, unjoined: &HashSet<NodeId>) {
    if art.extras().wrap.is_some() {
        if unjoined.contains(&art.id) {
            art.extras_mut().wrap = found.filter(|_| found != inst.extras().wrap);
            note_dropped(true);
        }
        return;
    }
    let clip = art.clipping_path_index();
    if !matches!(art.kind, NodeKind::Group { .. }) {
        return;
    }
    for (i, c) in art.children_mut().into_iter().flatten().enumerate() {
        if Some(i) != clip && c.visible && c.holds_text_wrap() {
            restore_unjoined(Arc::make_mut(c), inst, found, unjoined);
        }
    }
}

/// The placement estimate for instance `inst` in `d`: its
/// symbol's object count with the art of its opacity masks, or
/// [`vectorcraft_doc::NineSliceMap::most_placed`] when it is placed through 9-slice guides, plus
/// a possible wrapper for instance compositing, effects, attributes or a mask, plus the
/// art of the instance's opacity mask. 0 for any other object.
pub fn expanded_bound(d: &Document, inst: &Node) -> u64 {
    let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return 0 };
    let Some(sym) = d.symbols.iter().find(|s| &s.name == symbol) else { return 0 };
    let extras = inst.extras();
    let dynamic = !extras.symbol_overrides.is_empty();
    let most = match d.symbol_slice_map(symbol, *xf) {
        Some(m) if dynamic || extras.repeater_color.is_some() => m.most_placed(&vectorcraft_doc::symbol_overrides::instance_art(&sym.art, inst), d),
        Some(m) => m.most_placed(&sym.art, d),
        None if dynamic => vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, inst).count_with_masks() as u64,
        None => sym.art.count_with_masks() as u64,
    };
    let mask = inst.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks() as u64);
    most.saturating_add(1).saturating_add(mask)
}

/// The objects that `art`, which [`expanded_instance`] made, holds past `bound`, the estimate for its
/// instance ([`expanded_bound`]). The estimate leaves out the pieces of type and of live objects that
/// become the art drawn for them, and the copies that geometry effects make.
pub fn past_bound(art: &Node, bound: u64) -> u64 {
    (art.count_with_masks() as u64).saturating_sub(bound)
}

/// Does sampled symbol instance `n` stay linked when a Repeat around it expands? It does in perspective and
/// with effects on a fill or stroke ([`needs_live_instance`]).
pub fn sampled_instance_stays_linked(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.extras().repeater_color.is_some() && needs_live_instance(n)
}

/// Is `n` in perspective, or does a fill or stroke of it have effects? Type and live objects in its art can
/// then become the art drawn for them.
pub fn needs_live_instance(n: &Node) -> bool {
    n.projection().is_some() || has_row_effects(n)
}

/// Does expanding a Repeat make art of the copies of symbol instance `n`? Those whose paints are
/// sampled become art; `recolored` says that the Repeat samples them.
pub fn sampling_makes_art(n: &Node, recolored: bool) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && (recolored || n.extras().repeater_color.is_some()) && !needs_live_instance(n)
}

/// Bake sampled symbol paints into editable art at this node. Leave its children to
/// Repeat expansion, which must lay out their live Repeats before baking their sources. With `solid`, a 3D
/// effect around the Repeat builds faces from its copies.
pub fn expand_colored_instance(d: &mut Document, art: &mut Node, solid: bool, left: &mut u64, mut depth: usize) -> Result<usize> {
    let place = InstancePlace { solid, ..InstancePlace::default() };
    while matches!(art.kind, NodeKind::SymbolInstance { .. }) && art.extras().repeater_color.is_some() && !sampled_instance_stays_linked(art) {
        if depth >= vectorcraft_doc::depth::MAX_DEPTH {
            return Err(EngineError::Other(crate::art::TOO_DEEP.into()));
        }
        let refusal = || EngineError::Other("Too many or unresolved sampled symbol pieces to expand".into());
        *left = left.checked_sub(expanded_bound(d, art)).ok_or_else(refusal)?;
        let mut placed = expanded_instance(d, art, place).ok_or_else(refusal)?;
        take_instance_wrap(&mut placed, art);
        placed.visible &= art.visible;
        placed.locked |= art.locked;
        *art = placed;
        depth += 1;
    }
    Ok(depth)
}

/// Symbol instance `id` of `d` replaced by its art ([`expanded_instance`]), which keeps the
/// instance's id, place and text wrap and stays hidden or locked as it was. → whether it was
/// replaced.
pub fn expand_in_place(d: &mut Document, id: NodeId) -> Result<bool> {
    let Some(inst) = d.node(id).cloned() else { return Ok(false) };
    let Some(mut art) = expanded_instance(d, &inst, InstancePlace::default()) else { return Ok(false) };
    let (par, idx, _) = d.position(id).ok_or(EngineError::NoNode(id))?;
    d.take_instance_id(&mut art, id);
    take_instance_wrap(&mut art, &inst);
    art.visible &= inst.visible;
    art.locked |= inst.locked;
    d.remove(id)?;
    d.insert(par, idx, art)?;
    Ok(true)
}

/// Whether [`expand_drawn_instance`] gives the art drawn for `inst` in `d`. It does for an instance
/// on a perspective plane or with fill or stroke effects that it draws where it is.
pub fn expands_as_drawn(d: &Document, inst: &Node) -> bool {
    needs_live_instance(&with_drawn_row_effects(d, inst, InstancePlace::default()))
}

/// Symbol instance `id` of `d` replaced by the art it draws, which keeps the instance's id, place,
/// visibility and lock: editable art ([`expanded_instance`]), or, for an instance on a perspective
/// plane or with effects on its fills and strokes that it is drawn with, the art drawn for it
/// ([`crate::analysis::instance_group_as_drawn`]). The estimate of what it makes
/// ([`expanded_bound`]) comes off `left`, and so do the objects drawn art has past it: the copies of
/// a Repeat and the outlines of type. The copies of raised members in drawn art keep their marks inside
/// a compound shape or a Pathfinder effect ([`crate::intertwine::marks_around`]). With `incomplete`, an
/// instance stays when a geometry effect in the art drawn for it could not be applied in full, which
/// `incomplete` is set for. The connectors in drawn art keep their paths and the attachments whose
/// ports the art has at their ends ([`Document::reid_drawn_with_connectors`]). → whether it was
/// replaced; `None` when it does not fit.
pub fn expand_drawn_instance(d: &mut Document, id: NodeId, left: &mut u64, incomplete: Option<&mut bool>) -> Result<Option<bool>> {
    let Some(inst) = d.node(id).cloned() else { return Ok(Some(false)) };
    let bound = expanded_bound(d, &inst);
    let Some(rest) = left.checked_sub(bound) else { return Ok(None) };
    *left = rest;
    let shown = with_drawn_row_effects(d, &inst, InstancePlace::default());
    if !needs_live_instance(&shown) {
        return expand_in_place(d, id).map(Some);
    }
    let faces = crate::analysis::shows_faces(d, &inst);
    let _marks = crate::intertwine::marks_around(d, id);
    let draw = || crate::instance_group_as_drawn(d, &shown, faces);
    let drawn = if let Some(incomplete) = incomplete {
        let (drawn, failed) = effects::noting_incomplete_effects(draw);
        *incomplete = failed;
        drawn.filter(|_| !failed)
    } else {
        draw()
    };
    let Some((mut art, wrap_dropped)) = drawn else { return Ok(Some(false)) };
    effects::settle_object_pieces(d, &mut art, crate::in_clipping_path(d, id));
    let Some(rest) = left.checked_sub(past_bound(&art, bound)) else { return Ok(None) };
    *left = rest;
    let mut art = d.reid_drawn_with_connectors(art, id);
    place_drawn_boxes(&mut art, &inst);
    art.visible = inst.visible;
    art.locked = inst.locked;
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = art;
    note_dropped(wrap_dropped);
    Ok(Some(true))
}

/// An instance that is a clipping path or in one adds nothing to the clipping region
/// ([`Node::clip_shapes`]). The art that a clip group in a clipping path clips is not in the
/// clipping path, except in an envelope, which bends everything in a clipping path as part of the
/// region ([`vectorcraft_doc::live::Hooks::clipping`]).
#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub struct InstanceClip {
    pub adds_nothing: bool,
    in_envelope: bool,
}

impl InstanceClip {
    /// Whether an envelope around the object bends the art of an instance at this place. The envelope maps
    /// its contents from bounds that have an instance as a square of a fixed size, so the instance becomes
    /// art together with the envelope, and stays an instance before that.
    pub(crate) fn bends_art(self) -> bool {
        self.in_envelope && !self.adds_nothing
    }

    /// The place of object `id` of `d`.
    pub fn of(d: &Document, id: NodeId) -> Self {
        let mut clip = Self::default();
        let Some(path) = d.index_path(id) else { return clip };
        let Some((&layer, rest)) = path.split_first() else { return clip };
        let Some(mut n) = d.layers.get(layer) else { return clip };
        for &index in rest {
            clip = clip.child(n, index);
            let Some(child) = n.children().and_then(|children| children.get(index)) else { return Self::default() };
            n = child;
        }
        clip
    }

    /// The place of child `index` of `n`, which is at this place.
    pub fn child(self, n: &Node, index: usize) -> Self {
        self.member(n, n.clipping_path_index() == Some(index))
    }

    /// The place of a member of `n`, which is at this place: of its clipping path (`is_clip`), or of
    /// another one. For a loop over the members, which looks for the clipping path once.
    pub fn member(self, n: &Node, is_clip: bool) -> Self {
        if matches!(n.kind, NodeKind::Envelope { .. }) {
            Self { in_envelope: true, ..self }
        } else if n.clips() {
            self.clipped_child(is_clip)
        } else {
            self
        }
    }

    /// The place of a member of a clip group at this place: of its clipping path (`is_clip`), or of
    /// the art it clips.
    pub fn clipped_child(self, is_clip: bool) -> Self {
        Self { adds_nothing: is_clip || (self.in_envelope && self.adds_nothing), ..self }
    }
}

/// How many objects the engine's `break_links` and `expand_instances_under` may make at once.
pub const MAX_EXPAND_NODES: usize = 1_000_000;

pub const SIZES_KEY: &str = vectorcraft_doc::SYMBOL_SIZES;
