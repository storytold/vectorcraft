//! The region a clip group clips to ([`Node::clip_outline`]) with text outlined by the font engine
//! and several shapes united, so the renderer and the SVG and PDF writers clip alike.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;

use craft_geom::{BezPath, FillRule, PathData};
use vectorcraft_doc::color::{BlendMode, Color, Paint};
use vectorcraft_doc::live::MAX_CORNER_REACH;
use vectorcraft_doc::node::{ClipHooks, ClipPaint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, FillLayer, InlineBounds, Node, NodeKind, StrokeLayer};
use vectorcraft_three_d::{spend_boolean_work, spend_union_work};

use crate::warp_pieces::mask_dims;

/// The most combinations that the path operations refuse for one clipping path before the members
/// not combined yet are left out ([`overlap_of`]).
const MAX_REFUSED_OVERLAPS: usize = 12;

thread_local! {
    /// Whether [`overlap_of`] left out a member since [`clips_partly`] cleared this.
    static PARTIAL_OVERLAP: Cell<bool> = const { Cell::new(false) };
}

/// The clipping path `clip` of a clip group as one path and fill rule: compound paths keep their
/// holes, even-odd paths their rule, text clips by its glyph outlines and a group by the union of
/// its members. The live geometry effects of the clipping path (and of the members it clips by)
/// reshape the region, as they reshape what it paints, and so do the geometry effects of a path's
/// fills and strokes: the region is then the union of the paths they give, as an export bakes them.
/// So do the geometry effects in a live object: an envelope with Distort Appearance bends its paths
/// with their effects applied, and the other effects apply to the evaluated art. A compound shape,
/// or a group or layer with a Pathfinder effect, clips by the shapes the operation leaves. The
/// effects that draw other art in place of an object or beside it (Crop Marks, Vector Halftone, the
/// 3D effects and Trap) leave the region as it is ([`clip_draws_art`]). A group made a clipping path
/// by Make Clipping Mask clips by where its visible members overlap ([`Node::clip_area`]). `None`
/// when there is nothing to clip by (the clipped art is then hidden).
pub fn clip_outline(clip: &Node) -> Option<(BezPath, FillRule)> {
    clip_outline_reserving(clip, None)
}

/// Whether an overlap clip, `clip` itself or one in it, leaves out members that are too complex to combine.
pub fn clips_partly(clip: &Node) -> bool {
    if !clip.holds_clip_overlap() && !vectorcraft_doc::live::subtree_has_live(clip) {
        return false;
    }

    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            PARTIAL_OVERLAP.set(self.0);
        }
    }

    let _restore = Restore(PARTIAL_OVERLAP.replace(false));
    let _ = crate::stroke::without_lobe_fallback(|| crate::measuring_effects(|| clip_outline(clip)));
    PARTIAL_OVERLAP.get()
}

/// [`clip_outline`] as a stroke of a group or layer goes along it: around the outside of the letters of
/// clipping type whose contours overlap ([`crate::type_outline`]). Under an effect or a projection it
/// goes along the region, which has those letters where they cover the same area.
pub(crate) fn clip_stroke_outline(clip: &Node) -> Option<(BezPath, FillRule)> {
    let _stroked = crate::TypeOnOnePath::stroked();
    let plain = !crate::has_geometry(&clip.appearance.effects) && !clip.combines_letters() && clip.projection().is_none();
    let NodeKind::Text(t) = &clip.kind else { return clip_outline(clip) };
    if !plain {
        return clip_outline(clip);
    }
    let layout = vectorcraft_text::laid_out(t);
    let mut letters = crate::reshape::outline_of_all(&layout, &[], true).into_stroke();
    letters.apply_affine(t.xf);
    (!letters.elements().is_empty()).then_some((letters, FillRule::NonZero))
}

/// [`clip_outline`] with the live art it generates charged to `reserve`: `None` after a refusal.
pub(crate) fn clip_outline_reserving(clip: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<(BezPath, FillRule)> {
    reshaped_clip_outline_reserving(clip, reserve)
        .unwrap_or_else(|| clip.clip_outline_with(ClipHooks { text: Some(&outline_text), reserve, ..Default::default() }, &unite, &intersect))
}

/// What clipping path `clip` paints ([`Node::clip_paint`]) as far as it shows: a group of a clipping
/// path's pieces without a region to clip to shows no fill, and over the clipped art its Crop Marks alone
/// ([`Node::strokes_over_clip`]).
pub fn shown_clip_paint(clip: &Node) -> ClipPaint {
    let mut paint = clip.clip_paint();
    let pieces = matches!(clip.kind, NodeKind::Group { .. });
    if pieces && (paint.fill.is_some() || paint.stroke.is_some()) && clip_outline(clip).is_none() {
        paint.fill = None;
        paint.stroke = clip.strokes_over_clip(paint.stroke.take(), || false);
    }
    paint
}

/// The clipping region before live geometry effects are applied.
pub fn geometric_clip_outline(clip: &Node) -> Option<(BezPath, FillRule)> {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    clip.clip_outline(Some(&outline_text), &unite, &intersect)
}

/// The clipping outline being drawn or written, with warnings from the baked geometry it uses.
pub fn clip_outline_for_output(clip: &Node) -> Option<(BezPath, FillRule)> {
    fn note(n: &Node) {
        use crate::stroke::{note_baked_compound_lobe_fallback, note_baked_lobe_fallback};

        match &n.kind {
            NodeKind::Compound { .. } => note_baked_compound_lobe_fallback(n),
            NodeKind::Group { clip: true, .. } => n.clipping_path().into_iter().for_each(|child| note(child)),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                for child in children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible) {
                    note(child);
                }
            }
            NodeKind::Path { path, guide, .. } if *guide || path.is_empty() => return,
            NodeKind::RulerGuide { .. } | NodeKind::SymbolInstance { .. } => return,
            _ => {}
        }
        note_baked_lobe_fallback(n);
    }

    let outline = clip_outline(clip)?;
    if !outline.0.elements().is_empty() {
        note(clip);
    }
    Some(outline)
}

/// [`clip_outline`] of a clipping path that a live geometry effect or a Pathfinder operation
/// reshapes, or that clips by an overlap of members ([`Node::holds_clip_overlap`]), which needs
/// booleans to measure; `None` when neither: nothing `clip` clips by has a geometry effect of its
/// own or on a fill or stroke, a Pathfinder effect or a compound shape's area, no live object it
/// clips by can hold one ([`Node::live_clip_has_effects`]), and it does not clip by an overlap. A
/// hidden member of a group or layer does not clip, so its effects are not counted.
pub fn reshaped_clip_outline(clip: &Node) -> Option<Option<(BezPath, FillRule)>> {
    reshaped_clip_outline_reserving(clip, None)
}

/// [`clip_outline`] of a clipping path that holds a geometry effect or a Pathfinder operation, which can
/// move the region away from the path's own shape. `None` for any other clipping path, and when it has no
/// region.
pub fn moved_clip_region(clip: &Node) -> Option<(BezPath, FillRule)> {
    fn moves(n: &Node) -> bool {
        has_clip_geometry(n)
            || if vectorcraft_doc::live::is_live(n) { n.live_clip_has_effects(&has_clip_geometry) } else { clip_members(n).any(|(_, c)| moves(c)) }
    }
    if !moves(clip) {
        return None;
    }
    clip_outline(clip).filter(|(path, _)| !path.elements().is_empty())
}

/// [`reshaped_clip_outline`] with the live art it generates charged to `reserve`: no region after a
/// refusal.
fn reshaped_clip_outline_reserving(clip: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Option<(BezPath, FillRule)>> {
    let applied = clip_effects_applied(clip, true, || true, false, reserve);
    if reserve.is_some_and(|charge| !charge(0)) {
        return Some(None);
    }
    if applied.is_none() && !clip.holds_clip_overlap() && !live_member_has(clip, &|n| n.live_clip_has_effects(&has_clip_geometry)) {
        return None;
    }
    let live_effects = |n: &Node| live_effects_applied(n, reserve);
    let bent_effects = |n: &Node| crate::live::bake_clip_appearance_reserving(n, reserve);
    // The type in a live object keeps its strokes' widths for an Outline Stroke effect.
    let text = crate::reshape::clipping_glyph_region;
    let hooks = ClipHooks { text: Some(&text), live_effects: Some(&live_effects), bent_effects: Some(&bent_effects), reserve };
    Some(applied.as_ref().unwrap_or(clip).clip_outline_with(hooks, &unite, &intersect))
}

/// `n`, the art of a live object, with its geometry effects applied ([`ClipHooks::live_effects`]).
fn live_effects_applied(n: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    clip_effects_applied(n, true, || true, false, reserve)
}

/// Does `found` hold for a live object that `clip` clips by, itself or a member of its groups at
/// any depth ([`clip_members`])?
fn live_member_has(clip: &Node, found: &dyn Fn(&Node) -> bool) -> bool {
    if vectorcraft_doc::live::is_live(clip) { found(clip) } else { clip_members(clip).any(|(_, c)| live_member_has(c, found)) }
}

/// Has `n` a visible geometry effect that reshapes the region it clips to (its own, or one on a
/// fill or stroke of a path or compound path), or a Pathfinder operation?
fn has_clip_geometry(n: &Node) -> bool {
    crate::group::cuts_members(n)
        || crate::has_geometry(&n.appearance.effects)
        || (matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && n.appearance.items.iter().any(|i| crate::has_geometry(crate::bake::item_effects(i))))
}

/// Is `n` type with a visible geometry effect on a fill or stroke of its own? The effect reshapes
/// what that fill or stroke paints and leaves the region the type clips to as it is.
fn type_paint_has_geometry(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.iter().any(|i| crate::has_geometry(crate::bake::item_effects(i)))
}

/// Can effects in the source of live object `n` make its plain art cover something else than the
/// region it clips to ([`Node::live_clip_has_effects`])? The geometry effects of type's fills and
/// strokes count, as they reshape the art and not the region.
fn live_source_has_effects(n: &Node) -> bool {
    n.live_clip_has_effects(&|c| has_clip_geometry(c) || type_paint_has_geometry(c))
}

/// Does `clip` clip by a live object whose source has geometry effects, or a distorted Repeater?
/// Baked in the source, they would change what the live object evaluates: the box an envelope bends,
/// the steps of a blend between keys with different effects, the spacing of a repeat's copies or
/// the glyphs of type whose fill or stroke has the effect.
fn clips_by_live_source_with_effects(clip: &Node) -> bool {
    let found = |c: &Node| matches!(&c.kind, NodeKind::Repeat(r) if r.distorted()) || has_clip_geometry(c) || type_paint_has_geometry(c);
    live_member_has(clip, &|n| n.live_clip_source_has(&found))
}

/// Can [`clip_for_bake`] change `clip`: does it take a geometry effect or a Pathfinder operation, or
/// clip by a live object whose source has one or a distorted Repeater?
pub(crate) fn clip_bakes_geometry(clip: &Node) -> bool {
    clip_takes_geometry(clip, true) || clips_by_live_source_with_effects(clip)
}

/// Whether the clipping region depends on a distorted Repeater, directly or through a live source.
pub(crate) fn clips_by_distorted_repeater(clip: &Node) -> bool {
    use crate::bake::is_distorted_repeater;
    live_member_has(clip, &|c| is_distorted_repeater(c) || c.live_clip_source_has(&is_distorted_repeater))
}

/// Clipping path `clip` of a clip group for an export to bake: [`with_clip_effects_applied`], or a
/// path of the region the canvas clips to, with the attributes and text wrap options of `clip`, when
/// it clips by a live object whose source has geometry effects. When such a clip has no region, it
/// becomes a group of a guide the size of its box, which hides the clipped art as well: its effects,
/// baked in the source, could give it a region. One with text wrap options keeps its members. All
/// evaluation of a clip that depends on a distorted Repeater shares the export's Repeater allowance.
/// `None` when nothing changes it or the allowance refuses the evaluation.
pub(crate) fn clip_for_bake(clip: &Node) -> Option<Node> {
    use crate::bake::{can_charge_repeaters, charged_to_repeaters};
    use vectorcraft_doc::live::generation_refusals;

    let distorted = clips_by_distorted_repeater(clip);
    let bake = || {
        let applied = with_clip_effects_applied(clip);
        let n = applied.as_ref().unwrap_or(clip);
        if !clips_by_live_source_with_effects(n) {
            return applied;
        }
        let before = generation_refusals();
        let mut region = crate::reshape::clip_region_path(n);
        if let Some(region) = &mut region {
            // Writers read the attributes from the clipping path, and type wraps by its options.
            let mut extras = region.extras_mut();
            extras.attrs.clone_from(&clip.extras().attrs);
            extras.wrap = clip.extras().wrap;
        }
        if generation_refusals() != before {
            return applied;
        }
        // An empty clip has nothing for type to wrap around, so one with wrap options keeps its members.
        if region.is_none() && clip.extras().wrap.is_none() {
            // A guide adds nothing to a region, and keeps the box that writers place the clipping
            // path's name and other attributes in.
            let guide = clip.geometric_bounds().map(|b| {
                let mut guide = Node::path(clip.id, craft_geom::shapes::rectangle(b), Appearance::default());
                if let NodeKind::Path { guide, .. } = &mut guide.kind {
                    *guide = true;
                }
                std::sync::Arc::new(guide)
            });
            let mut hiding = clip.clone();
            hiding.appearance = Default::default();
            // These mark the first of the old members as one that is not measured.
            (hiding.extras_mut().shaper, hiding.extras_mut().trace) = (None, None);
            hiding.kind = NodeKind::Group { children: guide.into_iter().collect(), clip: false };
            return Some(hiding);
        }
        region.or(applied)
    };
    if distorted && can_charge_repeaters() { charged_to_repeaters(clip.id, |_| Ok(bake())).ok().flatten() } else { bake() }
}

/// `n`, the clipping path of a clip group, with the live geometry effects of everything it clips by
/// applied, innermost first, and removed: a path or compound path with effects becomes a path of
/// its reshaped geometry that keeps its fills, strokes and other effects (its gradients follow the
/// effects, as an export bakes it), the paths of a compound path and the visible members of a group
/// are reshaped by their own effects before the effects around them, a group's or layer's own
/// effects reshape its members as an export evaluates them, and other objects with effects (type)
/// become a path of their reshaped region. A path or compound path whose fills or strokes have
/// geometry effects becomes a group of one path per fill and stroke, reshaped by the path's effects
/// and then by that fill's or stroke's, as an export bakes it, and one that paints and whose
/// Transform effect scales its strokes or moves its patterns becomes the art that effect makes
/// ([`transform_art_pieces`]); [`clip_outline`] clips by their union, and the group is marked
/// as such pieces ([`vectorcraft_doc::NodeExtras::clip_pieces`]), so a clipping path that paints
/// still paints them ([`Node::clip_paint`]). A compound shape or a group or layer with a Pathfinder
/// effect holds the shapes the operation leaves in place of its members, and a live object with one in
/// it is the group of its art, with the operation applied to that art. `None` when nothing in it has a
/// geometry effect or a Pathfinder operation. Effects on the clip group or around it then reshape the
/// result, after its own.
pub(crate) fn with_clip_effects_applied(n: &Node) -> Option<Node> {
    with_clip_effects_applied_while(n, || true)
}

/// [`with_clip_effects_applied`] that calls `take` before it visits each member of a group, layer
/// or compound path in `n`, at every depth: once `take` returns `false`, that member and the
/// members after it are not visited. The members of a group or layer that are not visited stay as
/// they are, with their effects. A compound path with geometry effects of its own still becomes a
/// path of its reshaped geometry. A path or compound path whose fills or strokes have geometry
/// effects still becomes a group of one path per fill and stroke. In both cases the paths in it
/// that are not visited go into that geometry as they are, and their own effects are not applied. A
/// Pathfinder operation is applied only when every member it takes is visited.
pub(crate) fn with_clip_effects_applied_while(n: &Node, take: fn() -> bool) -> Option<Node> {
    with_clip_effects_applied_reserving(n, take, None)
}

/// [`with_clip_effects_applied_while`] with generated live artwork charged to `reserve`. `None` after a
/// refusal.
pub(crate) fn with_clip_effects_applied_reserving(n: &Node, take: fn() -> bool, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    let mut m = clip_effects_applied(n, true, take, false, reserve)?;
    if matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) && matches!(m.kind, NodeKind::Group { clip: false, .. }) {
        m.extras_mut().clip_pieces = true;
    }
    Some(m)
}

/// The members of `n` that shape the region it clips to, with their places among its children: a
/// group or layer clips by its visible members after its shaper, a compound path by all of its
/// paths, and a nested clip group by its clipping path, shown or hidden ([`Node::clip_shapes`]).
pub fn clip_members(n: &Node) -> impl Iterator<Item = (usize, &std::sync::Arc<Node>)> {
    // The members to take, from index `base` among `n`'s children.
    let (base, members): (usize, &[std::sync::Arc<Node>]) = match &n.kind {
        NodeKind::Group { children, clip: true } => {
            vectorcraft_doc::clipping_path_in(children).map_or((0, &[][..]), |k| (k, children.get(k..=k).unwrap_or_default()))
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => (0, children),
        _ => (0, &[]),
    };
    let all = matches!(n.kind, NodeKind::Compound { .. } | NodeKind::Group { clip: true, .. });
    let skip = usize::from(matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. }) && n.extras().shaper.is_some());
    members.iter().enumerate().skip(skip).map(move |(i, c)| (base + i, c)).filter(move |(_, c)| all || c.visible)
}

/// Has `clip`, the clipping path of a clip group, or anything it clips by an effect of its own or
/// on a fill or stroke, shown or hidden? The art that a nested clip group clips does not count, nor
/// do the hidden members of a group.
pub fn clip_has_effects(clip: &Node) -> bool {
    !clip.appearance.effects.is_empty()
        || clip.appearance.items.iter().any(|i| !i.effects().is_empty())
        || clip_members(clip).any(|(_, c)| clip_has_effects(c))
}

/// `clip`, the clipping path of a clip group, as Expand Appearance leaves one that paints nothing:
/// its geometry effects, and those of what it clips by, are in its shape, and its other effects,
/// which do not change the region, are gone. [`clip_outline`] gives the same region for both. An
/// object that a geometry effect reshapes becomes one path of its region. A compound shape, or a
/// group or layer with a Pathfinder effect, holds the shapes the operation leaves in place of its
/// members; any other group or layer keeps its members unless its own geometry effect reshapes
/// their overlap. An object with other effects only stays what it is. Pieces can share an id.
/// `None` when it has no effects ([`clip_has_effects`]).
pub fn expanded_clip(clip: &Node) -> Option<Node> {
    if !clip_has_effects(clip) {
        return None;
    }
    let mut m = with_clip_effects_applied(clip);
    if m.is_some() && !matches!(clip.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        m = crate::reshape::clip_region_path(clip);
        if let Some(m) = &mut m {
            m.set_clipping_path(clip.is_clipping_path());
        }
    }
    let mut m = m.unwrap_or_else(|| clip.clone());
    strip_clip_effects(&mut m);
    // The callers put it in a document.
    crate::settle_raised_copies(&mut m);
    Some(m)
}

/// Does clipping path `clip` paint anything ([`Node::clip_paint`])?
pub fn clip_paints(clip: &Node) -> bool {
    holds_paint(&clip.clip_paint())
}

/// Does clipping path `clip` paint anything in output that keeps hidden objects
/// ([`Node::clip_paint_kept`])?
pub fn clip_paints_kept(clip: &Node) -> bool {
    holds_paint(&clip.clip_paint_kept(true))
}

fn holds_paint(paint: &vectorcraft_doc::node::ClipPaint) -> bool {
    paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some()
}

/// What the clipping path of clip group or clipping layer `n` paints outside the clip with visible
/// effects on it ([`Node::clip_paint`]): the type path behind clipping type, and the clipping path's
/// strokes. Empty for any other object, when the clipping path is hidden, and for a clipping layer with
/// a Pathfinder effect that replaces its members ([`crate::group::cuts_members`]), which draws the
/// effect's result without its clip.
pub fn clip_paint_effects(n: &Node) -> Vec<Node> {
    fn effected(n: &Node) -> bool {
        let visible = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible);
        visible(&n.appearance.effects)
            || n.appearance.items.iter().any(|i| i.visible() && visible(i.effects()))
            || matches!(&n.kind, NodeKind::Group { children, .. } if children.iter().any(|c| c.visible && effected(c)))
    }
    fn effected_frame(n: &Node) -> bool {
        n.type_path_shape().is_some_and(|p| effected(&p))
            || matches!(&n.kind, NodeKind::Group { children, .. } if children.iter().any(|c| c.visible && effected_frame(c)))
    }
    let clip = n.clipping_path().filter(|c| c.visible && !crate::group::cuts_members(n));
    let Some(clip) = clip.filter(|c| effected(c) || effected_frame(c)) else { return Vec::new() };
    let paint = clip.clip_paint();
    [paint.background, paint.stroke].into_iter().flatten().filter(effected).collect()
}

/// Clipping path `clip`, a path, a compound path or type, without the raster effects that paint only
/// inside the clip: those of its own fills, and those of a path or compound path itself when none of
/// its strokes paint ([`Node::strokes_as_clip`]). Its geometry effects stay, as they reshape the region it
/// clips to. Any other object is unchanged.
pub fn without_clipped_raster(clip: &Node) -> std::borrow::Cow<'_, Node> {
    let raster = |e: &vectorcraft_doc::Effect| !crate::raster_effects(std::slice::from_ref(e)).is_empty();
    let leaf = matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let paints_rows = leaf || matches!(clip.kind, NodeKind::Text(_));
    let fills = paints_rows && clip.appearance.items.iter().any(|i| i.is_fill() && i.effects().iter().any(raster));
    let own = leaf && clip.appearance.effects.iter().any(raster) && !clip.strokes_as_clip();
    if !fills && !own {
        return std::borrow::Cow::Borrowed(clip);
    }
    let mut m = clip.clone();
    if own {
        m.appearance.effects.retain(|e| !raster(e));
    }
    for item in m.appearance.items.iter_mut().filter(|i| i.is_fill()) {
        item.effects_mut().retain(|e| !raster(e));
    }
    std::borrow::Cow::Owned(m)
}

/// Clip group or clipping layer `n` with its clipping path as Expand Appearance leaves it: clipping
/// to the region the canvas clips to, without effects. What the clipping path paints, with its
/// effects, becomes art beside that region for the caller to expand
/// ([`crate::reshape::separate_clip`]): fills behind the clipped art, strokes over it. One without
/// an outline clips to an empty path, so the art it clips stays hidden. `None` when the clipping
/// path neither paints nor has effects, or `n` does not clip. The new pieces can share an id.
pub fn expand_clipping(n: &Node) -> Option<Node> {
    let at = n.clipping_path_index()?;
    let (first, rest) = vectorcraft_doc::split_clipping_path(n.children()?)?;
    let rest: Vec<_> = rest.cloned().collect();
    let clipped_to = |mut clip: Node| {
        if first.is_clipping_path() || matches!(clip.kind, NodeKind::Path { .. }) {
            clip.set_clipping_path(true);
        }
        let mut m = n.clone();
        *m.children_mut()?.get_mut(at)? = std::sync::Arc::new(clip);
        Some(m)
    };
    // The frame of hidden type becomes hidden art, as the fills and strokes of a hidden clipping path do.
    if !clip_paints_kept(first) {
        return clipped_to(expanded_clip(first)?);
    }
    let mut m = crate::reshape::separate_clip(n)?;
    if clip_outline(first).is_some() {
        return Some(m);
    }
    // `m` holds only what is painted outside the clip, and of a group's strokes only the Crop Marks.
    // Type without an outline strokes nothing, and its Crop Marks draw.
    let mut empty = Node::path(first.id, PathData::default(), Appearance::default());
    (empty.name, empty.visible) = (first.name.clone(), first.visible);
    // An empty path is within the outline limit.
    let _ = empty.take_text_wrap(first);
    let background = usize::from(first.clip_paint_kept(true).background.is_some());
    let guides = Node::guide_run_start(&rest);
    let pieces = m.children_mut()?;
    if matches!(first.kind, NodeKind::Text(_)) {
        let marks = first.clip_crop_marks().map(|mut marks| {
            marks.set_clipping_path(false);
            std::sync::Arc::new(marks)
        });
        pieces.splice(background..pieces.len() - (rest.len() - guides), marks);
    }
    if pieces.len() == rest.len() - guides {
        return clipped_to(empty);
    }
    empty.set_clipping_path(true);
    let members = std::iter::once(std::sync::Arc::new(empty)).chain(rest[..guides].iter().cloned()).collect();
    let mut inner = Node::new(n.id, NodeKind::Group { children: members, clip: true });
    // The art it hides stays here, with the group's own fills, strokes and Knockout Group.
    m.appearance.items.clone_from(&n.appearance.items);
    m.appearance.contents_index = n.appearance.contents_index;
    m.knockout = n.knockout;
    crate::reshape::move_clip_appearance(n.extras().clip_wrapper, &mut m, &mut inner);
    m.children_mut()?.insert(background, std::sync::Arc::new(inner));
    Some(m)
}

/// Remove the effects that [`clip_has_effects`] finds.
fn strip_clip_effects(n: &mut Node) {
    n.appearance.effects.clear();
    for i in &mut n.appearance.items {
        i.effects_mut().clear();
    }
    let members: Vec<usize> = clip_members(n).filter(|(_, c)| clip_has_effects(c)).map(|(i, _)| i).collect();
    if let Some(children) = n.children_mut() {
        for i in members {
            strip_clip_effects(std::sync::Arc::make_mut(&mut children[i]));
        }
    }
}

/// Does an export of `n`, the clipping path of a clip group, or of anything it clips by draw art
/// that is not part of the region it clips to: Crop Marks, the dots of a Vector Halftone, the solids
/// of a 3D effect, the pieces a live-effect plug-in paints, the traps of a Trap effect, the shapes a
/// geometry effect gives a fill or stroke of a group or layer or, in a group, of type or an image, or
/// the frame of type in a group? What a live object holds counts as well. An export clips by the
/// region alone then ([`clip_outline`]) and writes what the clipping path paints as art
/// ([`crate::reshape::separate_clip`]).
pub(crate) fn clip_draws_art(n: &Node) -> bool {
    let _frames = vectorcraft_doc::marks::MarkedFramesLeftOut::for_members_of(n);
    let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    if crate::has_crop_marks(n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || crate::has_revolve(n)
        || crate::has_solid(n)
        || paints_through_plugin(n)
        || (container
            && (n.appearance.effects.iter().any(|e| e.visible && e.id == crate::TRAP)
                || n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()))))
    {
        return true;
    }
    let member = |c: &Node| {
        (matches!(c.kind, NodeKind::Text(_) | NodeKind::Image(_)) && crate::has_item_geometry(c))
            || c.type_path_shape().is_some_and(|frame| crate::needs_bake(&frame))
            || clip_draws_art(c)
    };
    if vectorcraft_doc::live::is_live(n) {
        return n.children().is_some_and(|ch| ch.iter().any(|c| member(c)));
    }
    (matches!(n.kind, NodeKind::Image(_)) && crate::has_item_geometry(n)) || clip_members(n).any(|(_, c)| member(c))
}

/// `n`, a compound shape or a group or layer in a clipping path with a visible Pathfinder effect
/// other than Trap ([`crate::group::cuts_members`]), with its members replaced by the shapes the
/// operation leaves, which it clips to the union of. Its other effects, fills and strokes stay. A
/// symbol instance takes no part in the operation, as it adds nothing to a region
/// ([`Node::clip_shapes`]), a placed document takes part as its frame ([`Node::with_placed_frames`]),
/// and type takes part as what it clips by: its glyphs ([`glyph_runs`]), or the shapes its own
/// geometry effects make of its outlines, without its painted frame or the area that the character
/// strokes of stretched type paint. `None` for any other object and when the operation passes its
/// budget, as its members are then drawn, and clipped by, as they are.
fn members_cut(n: &Node) -> Option<Node> {
    if !crate::group::cuts_members(n) {
        return None;
    }
    let mut m = n.clone();
    m.appearance.effects.retain(|e| e.id != crate::TRAP);
    crate::group::drop_shaper_sources(&mut m);
    clear_paint_beside_glyphs(&mut m);
    let compound = m.is_compound_shape();
    clear_reshaped_group_paint(&mut m, compound);
    if let Some(framed) = m.with_placed_frames(Some(&glyph_runs)) {
        m = framed;
    }
    // With underlined type a shape can be past the budget that is within it by its glyphs.
    let refused = crate::group::RefusedScope::with_own_hook();
    let _pending = crate::PendingRowEffects::leave();
    let on_shapes = crate::group::OnShapesOnly::enter();
    let mut shapes = crate::pathfinder_children(None, &m, Some(&glyph_runs))?;
    drop(on_shapes);
    drop(refused);
    crate::group::clear_region_marks(&mut shapes);
    // An operation past its budget gives the members themselves back.
    let members = m.children_mut()?;
    if shapes.len() == members.len() && shapes.iter().zip(members.iter()).all(|(a, b)| std::sync::Arc::ptr_eq(a, b)) {
        return None;
    }
    *members = shapes;
    m.appearance.effects.retain(|e| !crate::is_pathfinder(&e.id));
    let mut extras = m.extras_mut();
    (extras.compound_shape, extras.clip_intersect) = (false, false);
    drop(extras);
    crate::group::combine_measured_pieces(None, &mut m);
    Some(m)
}

/// Type `n` as the shapes of the region it clips to ([`outline_clip_glyphs`]), one path per run in
/// the run's paint: without its painted frame, the strokes that would become paths, its underline and
/// strikethrough bars and the art of its color glyphs, and projected onto its plane when it has one.
/// `None` for any other object.
pub(crate) fn glyph_runs(n: &Node) -> Option<Node> {
    let mut n = n.clone();
    clear_paint_beside_glyphs(&mut n);
    let mut runs = crate::reshape::outline_text_with_frame(&n, false)?;
    if let Some(h) = n.projection() {
        crate::reshape::project_leaves(&mut runs, &h, None);
    }
    Some(runs)
}

/// Clear the paint of type in `n`, at every depth, that its outlines would hold as shapes beside its
/// glyphs: that of its frame, and the character strokes of type whose transform is not a similarity,
/// which become filled paths ([`crate::reshape::paint_type_piece`]). Members without such paint stay
/// shared.
fn clear_paint_beside_glyphs(n: &mut Node) {
    fn strokes_become_paths(t: &vectorcraft_doc::TextObject) -> bool {
        !crate::reshape::is_similarity(t.xf) && t.runs.iter().any(|r| !r.style.stroke.is_none())
    }
    fn has_paint_beside_glyphs(n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.is_some() || strokes_become_paths(t))
            || n.children().is_some_and(|ch| ch.iter().any(|c| has_paint_beside_glyphs(c)))
    }

    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint = None;
        if strokes_become_paths(t) {
            for r in &mut t.runs {
                r.style.stroke = Paint::None;
            }
        }
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut().filter(|c| has_paint_beside_glyphs(c)) {
            clear_paint_beside_glyphs(std::sync::Arc::make_mut(c));
        }
    }
}

/// Is `n` a live object that holds a compound shape, or a group or layer with a Pathfinder effect
/// other than Trap, whose operation the region it clips to takes ([`operated_live_art`])? A placed
/// document clips by its frame, so an operation in its art does not count.
fn holds_operation(n: &Node) -> bool {
    fn holds(n: &Node) -> bool {
        n.children().is_some_and(|ch| ch.iter().any(|c| crate::group::cuts_members(c) || holds(c)))
    }
    vectorcraft_doc::live::is_live(n) && !matches!(n.kind, NodeKind::PlacedDocument(_)) && holds(n)
}

/// Live object `n`, a clipping path or part of one that [holds an operation](holds_operation), as the
/// group of the art it clips by, with the live objects in that art evaluated too and the
/// effects of each on its group, but for its visible Pathfinder effects, which do nothing on a live
/// object ([`vectorcraft_doc::Effect::goes_on_art`]). A placed document in that art is the path of its
/// frame, with its effects ([`Node::placed_frame`]). The operations and effects in the art are left
/// for [`clip_effects_applied`], which flattening reaches with the same art. All the objects made
/// count against one [`vectorcraft_doc::live::MAX_GENERATED`]; a live object past it adds nothing.
fn operated_live_art(n: &Node) -> Node {
    use vectorcraft_doc::intertwine::MarkRaised;
    use vectorcraft_doc::live;

    // What a nested clip group clips stays as it is: only an operation around that group takes it, as
    // the art it draws.
    fn evaluated(n: &Node) -> Node {
        // A placed document clips by its frame, whatever its art.
        if let Some(frame) = n.placed_frame() {
            return frame;
        }
        let mut art = if live::is_live(n) {
            let Some(mut art) = live::expanded_clip_group(n, crate::live::clip_region_hooks(None)) else {
                return Node { visible: n.visible, ..Node::group(n.id, vec![]) };
            };
            // A distorted Repeater's group has its boundary's effects, which run before its own.
            art.appearance.effects.extend(n.appearance.effects_on_art());
            art.set_clipping_path(n.is_clipping_path());
            art.take_shape_mode(n);
            art
        } else {
            n.clone()
        };
        let _marks = crate::has_pathfinder(&art).then(MarkRaised::enter);
        let clip = art.clipping_path_index();
        for (i, c) in art.children_mut().into_iter().flatten().enumerate() {
            let adds = clip.map_or(c.visible, |clip| clip == i);
            if adds && live::subtree_has_live(c) {
                *c = std::sync::Arc::new(evaluated(c));
            }
        }
        art
    }
    live::with_generation_budget(live::MAX_GENERATED, || evaluated(n))
}

/// What `n`, a clipping path or part of one, gives a Pathfinder operation or a compound shape that
/// takes its clip group, where the canvas clips to something else than the plain art of `n`: a live
/// object as [`live_clip_shape`] gives it, and any other object as the group of the path of its region
/// ([`live_clip_region`]) in the paint of its topmost object. `None` when the art of `n` is its region.
/// Live art is charged to `reserve`.
pub(crate) fn clip_operand(n: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    use vectorcraft_doc::live;

    if live::is_live(n) && !matches!(n.kind, NodeKind::PlacedDocument(_)) {
        return live_clip_shape(n, reserve);
    }
    let mut region = live_clip_region_reserving(n, reserve)?;
    region.set_clipping_path(false);
    let top = live::with_generation_budget(live::MAX_GENERATED, || {
        let _marks = vectorcraft_doc::intertwine::MarkRaised::enter();
        topmost_paint(n, region_hooks(None))
    });
    if let Some(top) = top {
        (region.opacity, region.blend) = (top.opacity, top.blend);
        region.appearance.items.clone_from(&top.appearance.items);
    }
    Some(operand_group(n, region, vec![]))
}

/// The hooks that the region of a clipping path is measured with, with live art charged to `reserve`.
fn region_hooks(reserve: Option<&dyn Fn(usize) -> bool>) -> vectorcraft_doc::live::Hooks<'_> {
    vectorcraft_doc::live::Hooks {
        outline: Some(&outline_text),
        clipping: true,
        visible_appearance_only: true,
        without_masks: true,
        reserve,
        ..Default::default()
    }
}

/// `shape`, what clipping path `n` takes part as, in a group in place of `n` with `effects`. The group
/// paints nothing where it clips ([`Node::clip_paint`]).
fn operand_group(n: &Node, shape: Node, effects: Vec<vectorcraft_doc::Effect>) -> Node {
    let mut group = Node { visible: n.visible, ..Node::group(n.id, vec![std::sync::Arc::new(shape)]) };
    group.name.clone_from(&n.name);
    group.appearance.effects = effects;
    group.set_clipping_path(n.is_clipping_path());
    group.take_shape_mode(n);
    group
}

/// Live object `n`, a clipping path or part of one, with visible geometry effects of its own or in its
/// source ([`live_source_has_effects`]), as the group of the one shape it clips to before its own
/// ones, with those effects on the group, so that they reshape that shape as they reshape the region
/// on the canvas ([`clip_outline`]), and its strokes and patterns where they ask for it. Outline Stroke
/// and live-effect plug-ins, which read the strokes of `n`, are applied to the shape with the effects
/// before them. The shape has the fills and strokes of the topmost painted shape of `n`'s art and is as
/// transparent as that shape is drawn. A placed document is left to the caller, which gives it as its
/// frame.
/// The objects made count against [`vectorcraft_doc::live::MAX_GENERATED`] and `reserve`. An object
/// past the first adds nothing, and once `reserve` refuses, the group is empty. `None` for an object
/// that is not live and one without such effects.
pub(crate) fn live_clip_shape(n: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    use vectorcraft_doc::live;

    if !live::is_live(n) || matches!(n.kind, NodeKind::PlacedDocument(_)) {
        return None;
    }
    let sourced = live_source_has_effects(n);
    if !sourced && !crate::has_geometry(&n.appearance.effects) {
        return None;
    }
    // The region takes the operations in the source as on the canvas too.
    let sourced = sourced || holds_operation(n);
    let empty = || Node { visible: n.visible, ..Node::group(n.id, vec![]) };
    let shape = live::with_generation_budget(live::MAX_GENERATED, || {
        // Effects in the source reshape the region as on the canvas. Its art then only gives the paint, and
        // `reserve` is charged for the region alone.
        let reshaped = if sourced {
            let mut source = n.clone();
            source.appearance.effects.clear();
            let before = live::generation_refusals();
            let region = clip_outline_reserving(&source, reserve).filter(|(path, _)| !path.elements().is_empty())?;
            if live::generation_refusals() != before {
                return None;
            }
            Some(region)
        } else {
            None
        };
        let hooks = region_hooks(reserve.filter(|_| !sourced));
        // The topmost shape is that of the stacking order, whatever an Intertwine raises.
        let _marks = vectorcraft_doc::intertwine::MarkRaised::enter();
        let mut art = clip_group_art(n, hooks)?;
        evaluate_clip_members(&mut art, hooks);
        let top = topmost_paint(&art, hooks);
        if reserve.is_some_and(|reserve| !reserve(0)) {
            return None;
        }
        let (region, region_rule) = reshaped.or_else(|| geometric_clip_outline(&art))?;
        let mut shape = Node::path(n.id, PathData::from_bezpath(&region), Appearance::default());
        if let NodeKind::Path { rule, .. } = &mut shape.kind {
            *rule = region_rule;
        }
        (shape.opacity, shape.blend) = (n.opacity, n.blend);
        if let Some(top) = top {
            (shape.opacity, shape.blend) = (top.opacity, top.blend);
            shape.appearance.items.clone_from(&top.appearance.items);
        }
        Some(shape)
    });
    let Some(mut shape) = shape else { return Some(empty()) };
    // As on the canvas, the effects that read strokes read those of `n` and not the ones copied onto the
    // shape, so they are applied here with the effects before them.
    let mut effects = n.appearance.effects.clone();
    crate::raster::pin_list(&mut effects);
    if let Some(last) = effects.iter().rposition(reads_strokes) {
        let after = effects.split_off(last + 1);
        let reshaped = shape.path_data().map(|path| crate::bake::apply(&effects, path, &crate::GeomContext::of(n)));
        if let Some((reshaped, carry)) = reshaped.filter(|(path, _)| path.bounds().is_some()) {
            if effects.iter().any(crate::reshape::reaches_appearance) {
                effects.retain(|e| !reads_strokes(e));
                restyle(&mut shape, effects);
            } else if carry.moves(&shape.appearance) {
                carry.apply(&mut shape.appearance);
            }
            if let NodeKind::Path { path, .. } = &mut shape.kind {
                *path = reshaped;
            }
            effects = after;
        } else {
            // With the strokes of `n`, the effects leave nothing of the shape again.
            shape.appearance.items.clone_from(&n.appearance.items);
            effects.extend(after);
        }
    }
    effects.retain(|e| e.visible && crate::is_geometry(&e.id));
    Some(operand_group(n, shape, effects))
}

/// Is `e` a visible effect whose result depends on the strokes of the object it is on: Outline Stroke, a
/// Warp or Twist measured with them, or a live-effect plug-in?
pub fn reads_strokes(e: &vectorcraft_doc::Effect) -> bool {
    e.visible
        && (e.id == "path.outlineStroke"
            || crate::geometry::measures_strokes(&e.id, &e.params)
            || vectorcraft_plugins::effect::plugin_id(&e.id).is_some())
}

/// Give path `shape` the fills and strokes that the geometry effects among `effects` leave it, with
/// its geometry as it was. A Transform effect that makes copies leaves those of the original as they
/// are.
fn restyle(shape: &mut Node, mut effects: Vec<vectorcraft_doc::Effect>) {
    let copies = |e: &vectorcraft_doc::Effect| e.id == "distort.transform" && vectorcraft_doc::random_transform::copies(&e.params) > 0;
    effects.retain(|e| e.visible && crate::is_geometry(&e.id) && !copies(e));
    let mut around = Node::group(shape.id, vec![std::sync::Arc::new(shape.clone())]);
    around.appearance.effects = effects;
    let art = crate::group::evaluate_container(None, &around);
    if let Some(top) = art.and_then(|art| topmost_paint(&art, Default::default())) {
        shape.appearance.items.clone_from(&top.appearance.items);
    }
}

/// The group of the art that live object `n` clips by ([`vectorcraft_doc::live::expanded_clip_group`]).
/// The type that an envelope maps in a clipping path has no paint in that art, so where type is the
/// topmost object that paints in the envelope, the topmost path of the art is given its fills, strokes,
/// opacity and blend mode.
fn clip_group_art(n: &Node, hooks: vectorcraft_doc::live::Hooks) -> Option<Node> {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    let mut art = vectorcraft_doc::live::expanded_clip_group(n, hooks)?;
    if matches!(n.kind, NodeKind::Envelope { .. })
        && type_on_top(n) == Some(true)
        && let Some(top) = n.children().into_iter().flatten().rev().find_map(|c| topmost_paint(c, hooks))
    {
        // The group of the art has the transparency of the envelope, which `top` is drawn inside.
        art.children_mut().into_iter().flatten().rev().any(|c| paint_topmost(std::sync::Arc::make_mut(c), &top));
    }
    Some(art)
}

/// Give the topmost visible path or compound path with points, or compound shape, in `art` the look of
/// `top`: its fills and strokes, and its opacity and blend mode in place of those of the path and the
/// groups around it. One at 0% opacity, or in a group at 0%, is passed over, as [`type_on_top`] passes
/// it over. Returns whether there is one.
fn paint_topmost(art: &mut Node, top: &Node) -> bool {
    if !art.visible || art.opacity <= 0.0 || art.extras().raised_copy {
        return false;
    }
    let path = matches!(art.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. });
    if path && crate::group::has_no_points(art) {
        return false;
    }
    if path || art.is_compound_shape() {
        art.appearance.items.clone_from(&top.appearance.items);
        (art.opacity, art.blend) = (top.opacity, top.blend);
        return true;
    }
    let painted = art.children_mut().into_iter().flatten().rev().any(|c| paint_topmost(std::sync::Arc::make_mut(c), top));
    if painted {
        (art.opacity, art.blend) = (1.0, vectorcraft_doc::color::BlendMode::Normal);
    }
    painted
}

/// Replace each live object that `art` clips by, at any depth, by the group of its art, evaluated with
/// `hooks`. Their effects are left out, as [`geometric_clip_outline`] leaves them out. A placed document
/// stays, as it clips by its frame. An object past the limits becomes an empty group.
fn evaluate_clip_members(art: &mut Node, hooks: vectorcraft_doc::live::Hooks) {
    use vectorcraft_doc::live;

    let members: Vec<usize> = clip_members(art).filter(|(_, c)| live::subtree_has_live(c)).map(|(i, _)| i).collect();
    let Some(children) = art.children_mut() else { return };
    for i in members {
        let Some(c) = children.get_mut(i) else { continue };
        if matches!(c.kind, NodeKind::PlacedDocument(_)) {
            continue;
        }
        if live::is_live(c) {
            let made = clip_group_art(c, hooks);
            let made = made.unwrap_or_else(|| Node { visible: c.visible, ..Node::group(c.id, vec![]) });
            *c = std::sync::Arc::new(made);
        }
        evaluate_clip_members(std::sync::Arc::make_mut(c), hooks);
    }
}

/// The topmost visible path or compound path in `art` that paints, with its painting fills and strokes
/// alone, their gradients where it has them, and the opacity and blend mode of the groups around it
/// added to its own. Type counts as its outlines, which are as transparent as the type, a live object as
/// the art `hooks` evaluate it to, and a compound shape as the path of its area with its own fills and
/// strokes. An object, a fill or a stroke at 0% opacity shows nothing, so it is passed over. `None` when
/// nothing paints or no more art may be made.
fn topmost_paint(art: &Node, hooks: vectorcraft_doc::live::Hooks) -> Option<Node> {
    use vectorcraft_doc::live;

    if !art.visible || art.opacity <= 0.0 || art.extras().raised_copy {
        return None;
    }
    if let Some(shape) = crate::group::compound_shape_art(None, art, Some(&outline_text)) {
        // One whose members leave no area draws nothing.
        return if shape.path_data().is_some_and(PathData::is_empty) { None } else { topmost_paint(&shape, hooks) };
    }
    let mut top = match &art.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            if !shows_paint(art) {
                return None;
            }
            let mut top = art.clone();
            top.pin_gradients();
            top.appearance.items.retain(shows);
            for i in &mut top.appearance.items {
                i.effects_mut().clear();
            }
            return Some(top);
        }
        NodeKind::Text(_) => topmost_paint(&crate::outline_text(art)?, hooks)?,
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().rev().find_map(|c| topmost_paint(c, hooks))?,
        NodeKind::PlacedDocument(_) => return None,
        _ if live::is_live(art) => return topmost_paint(&clip_group_art(art, hooks)?, hooks),
        _ => return None,
    };
    crate::group::within(&mut top, art);
    Some(top)
}

/// Does path or compound path `n` have points and a fill or stroke that [`shows`]?
fn shows_paint(n: &Node) -> bool {
    !crate::group::has_no_points(n) && n.appearance.items.iter().any(shows)
}

/// Does fill or stroke `item` paint, at more than 0% opacity?
fn shows(item: &vectorcraft_doc::AppearanceItem) -> bool {
    crate::paints(item) && item.opacity() > 0.0
}

/// Is the topmost visible object that paints in `n`, or in what it is made of, type? `None` when
/// nothing in it paints. An object at 0% opacity does not count.
fn type_on_top(n: &Node) -> Option<bool> {
    if !n.visible || n.opacity <= 0.0 {
        return None;
    }
    match &n.kind {
        NodeKind::Text(_) => topmost_paint(n, Default::default()).is_some().then_some(true),
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => shows_paint(n).then_some(false),
        NodeKind::Mesh(_) => Some(false),
        _ => n.children()?.iter().rev().find_map(|c| type_on_top(c)),
    }
}

/// `n`, the clipping path of a clip group, with each live object it clips by at any depth of its
/// groups and layers given as its shape with its geometry effects ([`live_clip_shape`]). The members of
/// a compound shape or a Pathfinder operation stay, as the operation takes the art they draw. `None`
/// when nothing changes.
pub(crate) fn with_live_clip_shapes(n: &Node) -> Option<Node> {
    if !n.visible {
        return None;
    }
    if vectorcraft_doc::live::is_live(n) {
        return live_clip_shape(n, None);
    }
    if crate::group::cuts_members(n) || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let mut out: Option<Node> = None;
    for (i, c) in clip_members(n) {
        if let Some(shape) = with_live_clip_shapes(c)
            && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = std::sync::Arc::new(shape);
        }
    }
    out
}

/// Clear the own fills and strokes of the groups and layers in `n`, at every depth, that a geometry
/// effect of the group or around it reshapes, or that are in a compound shape or a live object: the
/// evaluation gives them shapes beside what the members draw, which are no part of the region an
/// operation clips to. Those of `n` itself and of compound shapes stay, and so do those of the other
/// groups, which add no shapes there ([`crate::group::OnShapesOnly`]). A Divide effect of a group that
/// had a visible fill keeps the pieces that this fill paints, with Remove Unpainted Artwork too.
/// Members without such a group stay shared. `reshaped` says that an object around the members of `n`
/// is one of those.
fn clear_reshaped_group_paint(n: &mut Node, reshaped: bool) {
    fn painted(n: &Node) -> bool {
        !n.is_compound_shape() && crate::group::has_own_paint(n)
    }
    fn has_painted(n: &Node) -> bool {
        painted(n) || n.children().is_some_and(|ch| ch.iter().any(|c| has_painted(c)))
    }

    let Some(ch) = n.children_mut().filter(|ch| ch.iter().any(|c| has_painted(c))) else { return };
    for c in ch.iter_mut().filter(|c| has_painted(c)) {
        let c = std::sync::Arc::make_mut(c);
        let reshaped = reshaped || c.is_compound_shape() || vectorcraft_doc::live::is_live(c) || crate::has_geometry(&c.appearance.effects);
        if reshaped && painted(c) {
            // With a fill of the group, Divide keeps every piece: the same as without the option.
            if crate::group::has_visible_fill(c) {
                for e in c.appearance.effects.iter_mut().filter(|e| e.id == "pathfinder.divide") {
                    if let Some(params) = e.params.as_object_mut() {
                        params.remove("removeUnpainted");
                    }
                }
            }
            c.appearance.items.clear();
            c.appearance.contents_index = None;
        }
        clear_reshaped_group_paint(c, reshaped);
    }
}

/// Does `n`, a clipping path or part of one, or anything it clips by have a visible geometry effect
/// or a Pathfinder operation that [`clip_effects_applied`] applies (with `items` as it takes it)? A
/// guide clips nothing, so its effects do not count.
pub(crate) fn clip_takes_geometry(n: &Node, items: bool) -> bool {
    if matches!(n.kind, NodeKind::Path { guide: true, .. }) {
        return false;
    }
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    crate::group::cuts_members(n)
        || holds_operation(n)
        || crate::has_geometry(&n.appearance.effects)
        || (items
            && (compound || matches!(n.kind, NodeKind::Path { .. }))
            && n.appearance.items.iter().any(|i| crate::has_geometry(crate::bake::item_effects(i))))
        || clip_members(n).any(|(_, c)| clip_takes_geometry(c, items && !compound))
}

/// Live object `n`, a clipping path or part of one, as a path of its region
/// ([`vectorcraft_doc::live::Hooks::clip_region`]) when it has geometry effects of its own or its
/// source has some ([`live_source_has_effects`]). A compound shape, or a group or layer with a
/// Pathfinder effect, that holds such a live object gives a path of its region too, as the operation
/// takes what the live object draws and not its region. The path keeps its id, name and visibility,
/// with the effects in its geometry. `None` too when evaluation refuses to generate some of its art.
pub(crate) fn live_clip_region(n: &Node) -> Option<Node> {
    live_clip_region_reserving(n, None)
}

/// [`live_clip_region`] with generated live artwork charged to `reserve`.
pub(crate) fn live_clip_region_reserving(n: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    use vectorcraft_doc::live::is_live;

    let reshaped = |n: &Node| is_live(n) && (crate::has_geometry(&n.appearance.effects) || live_source_has_effects(n));
    let holds_reshaped = || {
        let mut holds = false;
        n.walk(&mut |c| holds = holds || reshaped(c));
        holds
    };
    if !reshaped(n) && !(crate::group::cuts_members(n) && holds_reshaped()) {
        return None;
    }
    let before = vectorcraft_doc::live::generation_refusals();
    crate::reshape::clip_region_path_reserving(n, reserve)
        .filter(|_| vectorcraft_doc::live::generation_refusals() == before && reserve.is_none_or(|charge| charge(0)))
}

/// Remove the art that clip group `n` clips, which adds neither to the region `n` clips to nor to
/// its bounds. A clipping layer keeps its members: it clips by all the visible ones.
fn keep_clipping_path(n: &mut Node) {
    if let NodeKind::Group { children, clip: true } = &mut n.kind
        && let Some(at) = vectorcraft_doc::clipping_path_in(children)
    {
        children.swap(0, at);
        children.truncate(1);
    }
}

/// `n` expanded by one level with its generated art charged to `reserve`, when it is a live object or
/// a distorted image without fills, strokes and effects of its own. For the `region` that `n` clips
/// to, opacity masks are left out and placed documents give their frames. `None` for any other object.
fn expand_level(n: &Node, region: bool, reserve: &dyn Fn(usize) -> bool) -> Option<Node> {
    use vectorcraft_doc::live::{Hooks, expanded_group_hooks, is_live};

    let expands = is_live(n) || crate::reshape::is_plain_distorted_image(n);
    let hooks =
        Hooks { outline: Some(&crate::reshape::outline_text), clipping: region, without_masks: region, reserve: Some(reserve), ..Default::default() };
    expands.then(|| expanded_group_hooks(n, hooks))
}

/// Charge to `reserve` the art that evaluating `n` without it generates. It expands one level at a
/// time, as a deep expansion under a reserve skips the hidden members. `false` after a refusal.
fn charge_expansion(n: &Node, reserve: &dyn Fn(usize) -> bool) -> bool {
    charge_levels(n, false, reserve)
}

/// Charge to `reserve` the art of the pieces that is made once more to measure the groups of clipping
/// pieces in `n` ([`vectorcraft_doc::NodeExtras::measured_as`]). `false` after a refusal.
fn charge_whole_pieces(n: &Node, reserve: &dyn Fn(usize) -> bool) -> bool {
    n.extras().measured_as.as_ref().is_none_or(|whole| charge_expansion(whole, reserve))
        && n.children().into_iter().flatten().all(|c| charge_whole_pieces(c, reserve))
}

/// [`charge_expansion`], in which a placed document counts as its frame with `frames`.
fn charge_levels(n: &Node, frames: bool, reserve: &dyn Fn(usize) -> bool) -> bool {
    if frames && matches!(n.kind, NodeKind::PlacedDocument(_)) {
        return reserve(1);
    }
    if !reserve(0) {
        return false;
    }
    let art = expand_level(n, false, reserve);
    art.as_ref().unwrap_or(n).children().into_iter().flatten().all(|c| charge_levels(c, frames, reserve)) && reserve(0)
}

/// Charge to `reserve` the art that [`operated_live_art`] generates for `n`, which leaves hidden members
/// and the art behind a nested clipping path as they are. `false` after a refusal.
fn charge_operated(n: &Node, reserve: &dyn Fn(usize) -> bool) -> bool {
    if matches!(n.kind, NodeKind::PlacedDocument(_)) {
        return reserve(1);
    }
    if !reserve(0) {
        return false;
    }
    let art = expand_level(n, false, reserve);
    let art = art.as_ref().unwrap_or(n);
    let clip = art.clipping_path_index();
    let mut added = art.children().into_iter().flatten().enumerate().filter(|(i, c)| clip.map_or(c.visible, |clip| clip == *i));
    added.all(|(_, c)| !vectorcraft_doc::live::subtree_has_live(c) || charge_operated(c, reserve)) && reserve(0)
}

/// Charge to `reserve` the art that the Pathfinder operation or compound shape of `n` generates from
/// its members ([`members_cut`]). The operation leaves out hidden ones, except those of a group with
/// effects, fills or strokes of its own, whose bounds take them in, and the shapes that a Shaper group
/// keeps as its first member. A placed document takes part as its frame. `false` after a refusal.
fn charge_operands(n: &Node, reserve: &dyn Fn(usize) -> bool) -> bool {
    let kept = usize::from(!n.clips() && n.extras().shaper.is_some());
    n.children().into_iter().flatten().skip(kept).filter(|c| c.visible).all(|c| {
        let container = matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        let plain = container && c.appearance.effects.is_empty() && c.appearance.items.is_empty();
        if plain { charge_operands(c, reserve) } else { charge_levels(c, true, reserve) }
    }) && reserve(0)
}

/// Expand the live members of `n`, removing the art behind nested clipping paths before expansion
/// ([`keep_clipping_path`]). Hidden members expand and stay hidden for the group's bounds. A group
/// with a Trap effect, which takes all the art in it, stays as it is once its expansion is charged.
/// The generated art is charged to `reserve`; `None` after a refusal.
fn expand_clip_members(n: &Node, reserve: &dyn Fn(usize) -> bool) -> Option<Node> {
    if !reserve(0) {
        return None;
    }
    if crate::has_pathfinder(n) {
        return charge_expansion(n, reserve).then(|| n.clone());
    }
    let mut art = match expand_level(n, true, reserve) {
        Some(_) if !reserve(0) => return None,
        Some(art) if !vectorcraft_doc::live::charge_generated(art.count()) => return Some(Node::group(n.id, vec![])),
        Some(art) => art,
        None => n.clone(),
    };
    keep_clipping_path(&mut art);
    if let Some(children) = art.children_mut() {
        for child in children {
            *child = std::sync::Arc::new(expand_clip_members(child, reserve)?);
        }
    }
    Some(art)
}

/// [`effects_applied`], where what takes the place of `n`, a clipping path, stays its clip's
/// clipping path ([`Node::is_clipping_path`]): the group of the pieces its fills and strokes draw,
/// or the path its effects make of it, clips as `n` did wherever it lies among the clip's members. The
/// effects of a group of such pieces have the reference box that they have for its fills and strokes
/// ([`Node::with_whole_pieces`]).
fn clip_effects_applied(n: &Node, items: bool, take: fn() -> bool, reshaped: bool, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    let whole = if n.extras().clip_pieces { n.with_whole_pieces() } else { None };
    if let (Some(whole), Some(charge)) = (&whole, reserve)
        && !charge_whole_pieces(whole, charge)
    {
        return None;
    }
    let mut m = effects_applied(whole.as_ref().unwrap_or(n), items, take, reshaped, reserve)?;
    if n.is_clipping_path() && !m.is_clipping_path() {
        m.set_clipping_path(true);
    }
    Some(m)
}

/// [`with_clip_effects_applied_while`]; with `items` unset (the paths of a compound path, which
/// draw with the compound path's fills and strokes), the geometry effects of `n`'s own fills and
/// strokes are left out. A member with a geometry effect ([`clip_takes_geometry`]) that is not
/// visited in an inline graphic makes that graphic incomplete
/// ([`crate::reshape::note_inline_art_left`]), as does a live member that `reshaped` replaces. A live
/// object that [holds an operation](holds_operation) is evaluated once `take` allows one more visit,
/// and stays as it is, with its effects, otherwise. Under
/// the geometry effect of a group or layer around `n` (`reshaped`), live clipping members with source
/// effects become paths of their regions before the container evaluates their art without the clipping
/// hooks. With `reserve`, the live art this generates is charged, that of hidden members included,
/// and a refusal gives `None`: live members without geometry effects then expand before the container
/// evaluates them, and nested clip groups lose the art they clip ([`keep_clipping_path`]).
fn effects_applied(n: &Node, items: bool, take: fn() -> bool, reshaped: bool, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    if reserve.is_some_and(|charge| !charge(0)) {
        return None;
    }
    // The region of a source with effects takes the operations in its art too.
    if reshaped && vectorcraft_doc::live::is_live(n) && live_source_has_effects(n) {
        return live_clip_region_reserving(n, reserve);
    }
    if holds_operation(n) {
        if !take() {
            crate::reshape::note_inline_art_left(|| true);
            return None;
        }
        if reserve.is_some_and(|charge| !charge_operated(n, charge)) {
            return None;
        }
        let art = operated_live_art(n);
        return Some(clip_effects_applied(&art, items, take, reshaped, reserve).unwrap_or(art));
    }
    if let Some(charge) = reserve
        && reshaped
        && vectorcraft_doc::live::is_live(n)
        && !crate::has_geometry(&n.appearance.effects)
    {
        use vectorcraft_doc::live::{MAX_GENERATED, with_generation_budget};
        return with_generation_budget(MAX_GENERATED, || expand_clip_members(n, charge));
    }
    // A Pathfinder operation takes the members with their own effects, before the effects around them.
    // Each member, at every depth, is visited for it, and the shapes it leaves are then visited as members.
    // The operation also takes the visible art that a nested clip group clips.
    if crate::group::cuts_members(n) {
        fn visited(n: &Node, take: fn() -> bool) -> bool {
            let clipped = match &n.kind {
                NodeKind::Group { children, clip: true } => vectorcraft_doc::split_clipping_path(children).map(|(_, clipped)| clipped),
                _ => None,
            };
            clip_members(n).map(|(_, c)| c).chain(clipped.into_iter().flatten().filter(|c| c.visible)).all(|c| take() && visited(c, take))
        }
        if !visited(n, take) {
            crate::reshape::note_inline_art_left(|| true);
        } else {
            if reserve.is_some_and(|charge| !charge_operands(n, charge)) {
                return None;
            }
            if let Some(cut) = members_cut(n) {
                return Some(clip_effects_applied(&cut, items, take, reshaped, reserve).unwrap_or(cut));
            }
        }
    }
    let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    let reshaped = reshaped || (container && !crate::reshape::reshapes_overlap(n) && crate::has_geometry(&n.appearance.effects));
    if let Some(charge) = reserve
        && reshaped
        && crate::has_pathfinder(n)
    {
        // A Trap effect and an operation past its budget keep every member: `n` evaluates as without
        // `reserve`, once charged.
        return charge_expansion(n, charge).then(|| clip_effects_applied(n, items, take, reshaped, None)).flatten();
    }
    let mut m: Option<Node> = None;
    if reshaped && reserve.is_some() && matches!(n.kind, NodeKind::Group { clip: true, .. }) {
        keep_clipping_path(m.insert(n.clone()));
    }
    let source = m.clone();
    let n = source.as_ref().unwrap_or(n);
    if let Some(charge) = reserve
        && reshaped
        && container
    {
        let visited: Vec<usize> = clip_members(n).map(|(i, _)| i).collect();
        let mut unvisited = n.children().into_iter().flatten().enumerate().filter(|(i, _)| visited.binary_search(i).is_err());
        if !unvisited.all(|(_, child)| charge_expansion(child, charge)) {
            return None;
        }
    }
    // The paths of a compound path draw with the compound path's fills and strokes, and stay paths.
    let compound = matches!(n.kind, NodeKind::Compound { .. });
    let mut members = clip_members(n);
    // The effects of a group or layer that reshape its members, below, take the members as drawn for
    // them: an Outline Stroke effect takes the outside of letters and the strokes of paths. Effects
    // that reshape the overlap of the members take it as one path, without the members' strokes.
    let outlined = container.then(|| {
        if crate::reshape::reshapes_overlap(n) {
            crate::reshape::OutlinedMembers::suspend()
        } else {
            crate::reshape::OutlinedMembers::enter(&n.appearance.effects)
        }
    });
    while let Some((i, c)) = members.next() {
        if !take() {
            let takes = |c: &Node| clip_takes_geometry(c, items && !compound) || (reshaped && live_member_has(c, &live_source_has_effects));
            crate::reshape::note_inline_art_left(|| takes(c) || members.any(|(_, c)| takes(c)));
            break;
        }
        if let Some(r) = clip_effects_applied(c, items && !compound, take, reshaped, reserve)
            && let Some(slot) = m.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = std::sync::Arc::new(r);
        }
        if reserve.is_some_and(|charge| !charge(0)) {
            return None;
        }
    }
    drop(outlined);
    if items && let Some(p) = transform_art_pieces(m.as_ref().unwrap_or(n)) {
        return Some(p);
    }
    let items = items
        && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.appearance.items.iter().any(|i| crate::has_geometry(crate::bake::item_effects(i)));
    if items && let Some((g, rule, ctx, mut p)) = crate::bake::leaf_base(m.as_ref().unwrap_or(n)) {
        let children = n
            .appearance
            .items
            .iter()
            .zip(&p.appearance.items)
            .map(|(item, carried)| {
                // A fill or stroke whose Transform effect scales strokes or moves patterns is drawn
                // through its art, as an export bakes such a path ([`crate::reshape`]).
                let mut whole = Node::path(n.id, g.clone(), Appearance { items: vec![carried.clone()], ..Default::default() });
                if let NodeKind::Path { rule: r, .. } = &mut whole.kind {
                    *r = rule;
                }
                if crate::has_transform_art(&whole)
                    && let Some(mut art) = crate::reshape(None, &whole, None)
                {
                    crate::reshape::keep_outlined_stroke(&p.appearance, &mut art);
                    return std::sync::Arc::new(art);
                }
                let (ig, mut it) = crate::bake::apply_item(item, carried, &g, &ctx);
                crate::bake::clear_item_effects(&mut it, ctx.seed);
                let mut piece = Node::path(n.id, ig, Appearance { items: vec![it], ..Default::default() });
                if let NodeKind::Path { rule: r, .. } = &mut piece.kind {
                    *r = rule;
                }
                crate::reshape::keep_outlined_stroke(&p.appearance, &mut piece);
                std::sync::Arc::new(piece)
            })
            .collect();
        // The path's transparency and raster effects stay on the group of its pieces.
        p.appearance.items.clear();
        p.kind = NodeKind::Group { children, clip: false };
        return Some(p);
    }
    if !crate::has_geometry(&n.appearance.effects) {
        return m;
    }
    let cur = m.as_ref().unwrap_or(n);
    // Strokes do not clip: an envelope in it clips by its paths.
    let _paths = crate::reshape::PathShapes::enter();
    // A group's or layer's effects reshape each of its members (a clip group's its clipping
    // path), as an export evaluates them; otherwise they reshape its region, below. A plain group
    // that clips by its members' overlap has its effects reshape that overlap, below, so copies an
    // effect makes of its members are not intersected with each other. The evaluation gives a
    // placed document as its art, so those among the members are given as their frames first, and
    // type without the bars that it does not clip by. What the clipping type of a clip group in it
    // paints would become art beside that clip group, so it is left out.
    if matches!(cur.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !crate::reshape::reshapes_overlap(cur) {
        let letters = crate::without_bars(cur);
        let regions = crate::reshape::clipping_by_type_regions(&letters);
        let framed = regions.with_placed_frames(Some(&crate::reshape::clipping_glyph_region));
        if let Some(e) = crate::group::evaluate_container(None, framed.as_ref().unwrap_or(&regions)) {
            // The crop marks that its copies carry clip nothing.
            return Some(crate::without_carried_marks(&e).into_owned());
        }
    }
    // A path or compound path, as an export bakes it.
    if let Some((g, rule, _, mut p)) = crate::bake::leaf_base(cur) {
        let clipping =
            cur.is_clipping_path() || matches!(&cur.kind, NodeKind::Compound { children, .. } if children.iter().any(|c| c.is_clipping_path()));
        p.kind = Node::path(n.id, g, Appearance::default()).kind;
        if let NodeKind::Path { rule: r, clipping: c, .. } = &mut p.kind {
            (*r, *c) = (rule, clipping);
        }
        return Some(p);
    }
    if let Some(letters) = reshaped_letters(cur, n) {
        return Some(letters);
    }
    // As with painted type, reshape its flat glyphs before projecting the result.
    let outline = |m: &Node| {
        if matches!(cur.kind, NodeKind::Text(_)) { flat_clip_glyphs(m, None) } else { crate::reshape::clipping_glyph_region(m) }
    };
    let live_effects = |n: &Node| live_effects_applied(n, reserve);
    let bent_effects = |n: &Node| crate::live::bake_clip_appearance_reserving(n, reserve);
    let hooks = ClipHooks { text: Some(&outline), live_effects: Some(&live_effects), bent_effects: Some(&bent_effects), reserve };
    let (bp, rule) = cur.clip_outline_with(hooks, &unite, &intersect)?;
    let g = PathData::from_bezpath(&bp);
    let mut p = if let Some(whole) = n.extras().measured_as.as_deref().filter(|_| crate::reshape::reshapes_overlap(cur)) {
        let mut p = region_path(n.id, g, rule);
        reshape_overlap(&mut p, n, whole);
        p
    } else {
        region_path(n.id, crate::bake::apply(&n.appearance.effects, &g, &crate::GeomContext::of(n)).0, rule)
    };
    p.visible = n.visible;
    p.set_clipping_path(n.is_clipping_path());
    if let Some(h) = cur.projection() {
        crate::reshape::project_leaves(&mut p, &h, None);
    }
    let _ = p.take_text_wrap(n);
    Some(p)
}

/// `path` as an object with the id `id` that fills by `rule` and paints nothing.
fn region_path(id: vectorcraft_doc::NodeId, path: PathData, rule: FillRule) -> Node {
    let mut p = Node::path(id, path, Appearance::default());
    if let NodeKind::Path { rule: r, .. } = &mut p.kind {
        *r = rule;
    }
    p
}

/// Apply the geometry effects of `n`, a group that clips by the overlap of its pieces, to `p`, that
/// overlap, with the reference boxes that they have for `whole`, the group with all its pieces. The group
/// of copies that a Transform effect makes of `p` clips by their union.
fn reshape_overlap(p: &mut Node, n: &Node, whole: &Node) {
    p.extras_mut().measured_as = Some(crate::group::measured_members_as_drawn(None, whole));
    // Geometry effects read the group's stroke settings from a temporary hidden stroke.
    if crate::reshape::keeps_strokes(&n.appearance.effects)
        && let Some(stroke) = crate::GeomContext::of(n).stroke
    {
        p.appearance.items.push(crate::reshape::hidden_stroke(stroke));
    }
    crate::reshape::reshape_leaves(p, &crate::reshape::geometry_effects(n), &n.appearance.effects, crate::reshape::ArtOf::MEMBERS, None);
    // It is still there when no effect ran.
    crate::reshape::MeasuredArt::take(p);
    crate::reshape::for_each_leaf(p, &mut |piece| {
        piece.appearance.items.clear();
        piece.appearance.contents_index = None;
    });
}

/// Clipping type `cur`, `n` with the effects of its members applied, as the glyphs it clips by after the
/// geometry effects of `n`. Uneven transforms turn painted strokes into extra paths. `None` for any
/// other object.
fn reshaped_letters(cur: &Node, n: &Node) -> Option<Node> {
    let mut o = crate::reshape::clipping_text_runs(cur)?;
    o.visible = n.visible;
    o.appearance.effects = n.appearance.effects_on_art();
    let e = crate::group::evaluate_container(None, &o)?;
    // The crop marks that its copies carry clip nothing.
    let mut e = crate::without_carried_marks(&e).into_owned();
    if let Some(h) = cur.projection() {
        crate::reshape::project_leaves(&mut e, &h, None);
    }
    let _ = e.take_text_wrap(n);
    Some(e)
}

/// `n`, a painted path or compound path that clips, with geometry effects of its own and a Transform
/// effect, its own or that of a fill or stroke, with Transform Patterns or Scale Strokes & Effects on
/// ([`crate::has_transform_options`]): the path that effect makes ([`transformed_path`]), else a
/// group of the art of its fills and the art of its strokes, each as the canvas draws it
/// ([`Node::clip_paint`], [`crate::reshape`]), with that part's transparency, opacity mask and raster
/// effects, and with the geometry effects of the fills and strokes applied. Each copy is a path of
/// its own, so the region is the union of the copies. The result keeps `n`'s id, name, visibility
/// and mark. `None` for any other object and for one that draws art outside its region
/// ([`clip_draws_art`]).
fn transform_art_pieces(n: &Node) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) || !crate::has_geometry(&n.appearance.effects) {
        return None;
    }
    let mut plain = n.clone();
    plain.set_clipping_path(false);
    if !crate::has_transform_options(&plain) || clip_draws_art(n) || !clip_paints(n) {
        return None;
    }
    if let Some(p) = transformed_path(n, &plain) {
        return Some(p);
    }
    let part = |fill: bool| {
        if !plain.appearance.items.iter().any(|i| i.is_fill() == fill) {
            return None;
        }
        let mut p = if fill { plain.only_fills() } else { plain.only_strokes() };
        // The group has the name, the visibility, the attributes and the slice options.
        (p.name, p.visible, p.locked) = (None, true, false);
        crate::reshape::drop_attributes(&mut p);
        let mut extras = p.extras_mut();
        (extras.trace, extras.wrap) = (None, None);
        drop(extras);
        // The effects below scale a hidden stroke as they do the path's own.
        crate::reshape::keep_outlined_stroke(&plain.appearance, &mut p);
        Some(p)
    };
    let mut children = vec![];
    for (fill, p) in [true, false].into_iter().filter_map(|fill| Some((fill, part(fill)?))) {
        let art = if crate::has_transform_art(&p) { crate::reshape(None, &p, None)? } else { p };
        // The art keeps the other geometry effects of the fills and strokes live.
        let mut art = clip_effects_applied(&art, true, || true, false, None).unwrap_or(art);
        // The effects have taken what they read of the hidden rows, which are no part of the region.
        if fill {
            keep_fill_pieces(&mut art);
        } else {
            drop_hidden_fills(&mut art);
        }
        children.push(std::sync::Arc::new(art));
    }
    let mut group = n.clone();
    // Each part has the transparency, the opacity mask and the effects.
    group.appearance = Appearance { items: vec![], ..Default::default() }.into();
    (group.opacity, group.blend, group.isolate) = (1.0, Default::default(), false);
    group.extras_mut().mask = None;
    group.kind = NodeKind::Group { children, clip: false };
    group.set_clipping_path(n.is_clipping_path());
    Some(group)
}

/// Take the strokes out of the paths and compound paths in `n`, and out of its groups the paths left
/// without a fill. The hidden strokes beside a fill stay while an Outline Stroke effect around the
/// clipping path takes its settings from them ([`crate::reshape::OutlinedMembers`]). Returns whether
/// `n` holds anything else.
fn keep_fill_pieces(n: &mut Node) -> bool {
    match &mut n.kind {
        NodeKind::Group { children, clip: false } => {
            children.retain_mut(|c| keep_fill_pieces(std::sync::Arc::make_mut(c)));
            !children.is_empty()
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let filled = n.appearance.items.iter().any(vectorcraft_doc::AppearanceItem::is_fill);
            if !filled || !crate::reshape::OutlinedMembers::on() {
                n.appearance.items.retain(vectorcraft_doc::AppearanceItem::is_fill);
            }
            filled
        }
        _ => true,
    }
}

/// Take the hidden fills that a live-effect plug-in is given ([`Node::only_strokes`]) out of the paths
/// and compound paths in `n`, and out of its groups the paths that had no other row. Returns whether `n`
/// holds anything else.
fn drop_hidden_fills(n: &mut Node) -> bool {
    match &mut n.kind {
        NodeKind::Group { children, clip: false } => {
            children.retain_mut(|c| drop_hidden_fills(std::sync::Arc::make_mut(c)));
            !children.is_empty()
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let hidden = |i: &vectorcraft_doc::AppearanceItem| i.is_fill() && !i.visible();
            if !n.appearance.items.iter().any(hidden) {
                return true;
            }
            n.appearance.items.retain(|i| !hidden(i));
            !n.appearance.items.is_empty()
        }
        _ => true,
    }
}

/// The path or compound path that `n`'s own geometry effects make of it, with its fills and strokes
/// as those effects leave them and its transparency, opacity mask, attributes and raster effects.
/// `plain` is `n` without the mark of a clipping path. `None` when a fill or stroke has a geometry
/// effect of its own and when the effects make several objects, as copies are.
fn transformed_path(n: &Node, plain: &Node) -> Option<Node> {
    if n.appearance.items.iter().any(|i| crate::has_geometry(crate::bake::item_effects(i))) {
        return None;
    }
    let art = crate::reshape(None, plain, None)?;
    let [only] = art.children()?.as_slice() else { return None };
    if !matches!(only.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return None;
    }
    let mut p = Node::clone(only);
    (p.name, p.visible, p.locked) = (n.name.clone(), n.visible, n.locked);
    (p.opacity, p.blend, p.isolate) = (art.opacity, art.blend, art.isolate);
    (p.knockout, p.knockout_shape) = (n.knockout, n.knockout_shape);
    p.extras_mut().mask = art.extras().mask.clone();
    p.appearance.effects = art.appearance.effects.clone();
    p.set_clipping_path(n.is_clipping_path());
    let _ = p.take_text_wrap(n);
    Some(crate::reshape::with_attributes(p, n))
}

/// Is what `n`, a path or compound path that clips, paints ([`Node::clip_paint`]) drawn from the
/// pieces a live-effect plug-in paints ([`crate::has_painted_effects`])?
fn paints_through_plugin(n: &Node) -> bool {
    let effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects()));
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && effects.into_iter().any(|e| crate::reshape::painted_plugin(e).is_some())
        && {
            let paint = n.clip_paint();
            [&paint.fill, &paint.stroke].into_iter().flatten().any(crate::has_painted_effects)
        }
}

/// The knockout shape of a piece of a mesh-warped image ([`Node::knockout_outline`]) painted opaque
/// in `color`, which the SVG and PDF writers put in their knockout masks: for a clip group, a
/// rectangle clipped by the same clipping path (so a viewer covers the same pixels of its edges as
/// when it clips the piece), else the path of its opacity mask's art, filled. `None` for other
/// objects and for a piece with nothing to clip by.
pub fn knockout_silhouette(n: &Node, color: Color) -> Option<Node> {
    let outline = n.knockout_outline()?;
    let (bp, rule) = clip_outline(outline)?;
    let paint = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
    if n.clips() && n.extras().mask.is_none() {
        let clip = if outline.appearance == Appearance::default() {
            outline.clone()
        } else {
            let mut clip = Node::path(outline.id, PathData::from_bezpath(&bp), Appearance::default());
            if let NodeKind::Path { rule: r, clipping, .. } = &mut clip.kind {
                (*r, *clipping) = (rule, true);
            }
            std::sync::Arc::new(clip)
        };
        let cover = Node::path(n.id, craft_geom::shapes::rectangle(craft_geom::Shape::bounding_box(&bp).inflate(1.0, 1.0)), paint);
        let children = vec![clip, std::sync::Arc::new(cover)];
        return Some(Node::new(n.id, NodeKind::Group { children, clip: true }));
    }
    let mut p = Node::path(n.id, PathData::from_bezpath(&bp), paint);
    if let NodeKind::Path { rule: r, .. } = &mut p.kind {
        *r = rule;
    }
    Some(p)
}

/// The box of the knockout outline of `n`, a piece of a mesh-warped image ([`Node::knockout_outline`]),
/// as its geometry effects reshape it. The piece can knock out more than it paints, such as where its
/// image was moved away. `None` for other objects and for a piece with nothing to clip by.
pub fn knockout_outline_box(n: &Node) -> Option<craft_geom::Rect> {
    let (outline, _) = clip_outline(n.knockout_outline()?)?;
    if outline.elements().is_empty() {
        return None;
    }
    Some(craft_geom::Shape::bounding_box(&outline)).filter(|b| b.is_finite())
}

/// `piece`, a piece of a mesh-warped image that a plain shape masks, as a clip group that draws the
/// same: a PDF knockout group takes the area of a clipping path for the shape of what it clips, and
/// leaves an opacity mask out of it. `None` for other objects and other masks.
pub fn clipped_warp_piece(piece: &Node) -> Option<Node> {
    let mask = piece.extras().mask.as_deref().filter(|m| m.clip && !m.disabled && !m.invert && opaque_warp_mask_art(&m.art))?;
    if !piece.extras().warp_piece || !matches!(piece.kind, NodeKind::Image(_)) {
        return None;
    }
    let NodeKind::Path { path, rule, .. } = &mask.art.kind else { return None };
    let mut clip = Node::path(mask.art.id, path.clone(), Appearance::default());
    if let NodeKind::Path { rule: r, clipping, .. } = &mut clip.kind {
        (*r, *clipping) = (*rule, true);
    }
    let mut image = piece.clone().with_mask(None);
    image.extras_mut().warp_piece = false;
    (image.opacity, image.blend, image.isolate, image.knockout_shape) = (1.0, BlendMode::Normal, false, false);
    let children = vec![std::sync::Arc::new(clip), std::sync::Arc::new(image)];
    let mut group = Node::new(piece.id, NodeKind::Group { children, clip: true });
    (group.opacity, group.blend, group.isolate) = (piece.opacity, piece.blend, piece.isolate);
    (group.knockout, group.knockout_shape) = (piece.knockout, piece.knockout_shape);
    group.extras_mut().warp_piece = true;
    Some(group)
}

/// The alpha grid that pieces of a prepared mesh-warped image draw. The PDF writer uses the
/// opacity mask as the alpha of a CMYK image when the mask is on the image's own pixel grid.
/// The writer resamples the mask with the image.
pub struct PieceAlpha<'a> {
    /// The key of the image as it is shown ([`Document::shown_image`]).
    pub key: &'a str,
    /// The grid's width in pixels.
    pub width: u32,
    /// The grid's height in pixels.
    pub height: u32,
    /// The grid holds `width` × `height` samples, one byte per pixel in rows from the top.
    /// Overlap checks treat missing samples as less than opaque.
    pub alpha: &'a [u8],
}

impl PieceAlpha<'_> {
    /// Whether it fills its pixel grid with opaque pixels only.
    fn opaque(&self) -> bool {
        self.alpha.len() as u64 == u64::from(self.width) * u64::from(self.height) && self.alpha.iter().all(|a| *a == 255)
    }

    /// Whether it lies over the pixels of `im`, the image of piece image node `image`.
    fn over(&self, doc: &Document, image: &Node, im: &vectorcraft_doc::ImageObject) -> bool {
        doc.shown_image(image, im).key == self.key
    }
}

/// Whether any of `pieces`, pieces of a mesh-warped image ([`Node::warp_piece_image`]), paints less
/// than opaque anywhere inside its triangle: it or its image is partly transparent, its opacity mask
/// is not opaque white, a color mask clears some of its colors, a colorize paint draws its light
/// pixels partly transparent, or the pixels of its image (looked up in `doc`) are. Each distinct
/// image is read once. The writers draw the pieces of an opaque image one over another without masks.
pub fn warp_pieces_translucent(doc: &Document, pieces: &[&Node]) -> bool {
    warp_piece_reads(doc, pieces, None).any(|unread| unread.is_none())
}

/// Which warp pieces may show what is below them because their image alpha is unknown or their
/// masks, effects, appearance items, clip group contents or the place of their image can leave their
/// knockout outline partly uncovered. Pass `links` when the output references linked files, whose
/// source alpha is unknown when only a preview is stored. `None` when any piece is translucent: its
/// opacity, its image's opacity or pixels, a color mask, a colorize paint or, for pieces of image
/// `under.key`, a pixel of `under` can show what is below it. Each distinct image is read once. JPEG
/// bytes can establish opacity without decoding. Pass the pieces of the document, not those that
/// [`crate::page_warp_piece`] widens: how far an outline reaches past its image tells whether the
/// image was moved.
pub fn unread_warp_pieces(doc: &Document, pieces: &[&Node], under: Option<&PieceAlpha>, links: bool) -> Option<Vec<bool>> {
    let mut unread: Vec<bool> = warp_piece_reads(doc, pieces, under).collect::<Option<_>>()?;
    for ((unread, piece), whole) in unread.iter_mut().zip(pieces).zip(images_reach_outlines(pieces)) {
        *unread |= (links && linked_warp_preview(doc, piece)) || !whole || !shows_image_plainly(piece);
    }
    Some(unread)
}

/// Whether a piece among `pieces` can show the pieces below it, which it knocks out: one is
/// translucent, or `unread` ([`unread_warp_pieces`]) counts a piece that clips or masks an image. A
/// piece that holds other art, such as an image cut into pieces again, does not count.
pub fn warp_pieces_show_through(pieces: &[&Node], unread: Option<&[bool]>) -> bool {
    unread.is_none_or(|unread| pieces.iter().zip(unread).any(|(piece, unread)| *unread && piece.warp_piece_image().is_some()))
}

/// Whether linked image `im` shows a stand-in for the pixels of its file, whose alpha is then unknown.
pub fn shows_linked_stand_in(doc: &Document, im: &vectorcraft_doc::ImageObject) -> bool {
    im.link.is_some() && doc.image_blob(im).is_some_and(|blob| blob.is_proxy())
}

/// Whether the piece's linked image shows a stand-in for its source pixels.
fn linked_warp_preview(doc: &Document, piece: &Node) -> bool {
    let Some(image) = piece.warp_piece_image() else { return false };
    let NodeKind::Image(im) = &image.kind else { return false };
    shows_linked_stand_in(doc, im)
}

/// Whether the image of each of `pieces`, the pieces of one or more meshes, covers its knockout outline
/// ([`image_reaches_outline`]). The outline of a piece that does not hold the triangle it was cut with
/// ([`vectorcraft_doc::NodeExtras::warp_outline`]) can also reach past the image by the overlap that the
/// mesh was cut with ([`vectorcraft_doc::live::grown_cell_overlap`]). That is the overlap in the middle of
/// those of all such pieces of the same image, when at least two of them share it and the images of two of
/// these meet along a side of their cells. A piece whose image was shrunk has a larger one, and one whose
/// image was moved has none, which counts as the largest. Images that were all shrunk alike share an overlap,
/// and no two of them meet.
fn images_reach_outlines(pieces: &[&Node]) -> Vec<bool> {
    /// The largest ratio of two overlaps that count as the same.
    const SAME: f64 = 1.01;
    /// How far apart two images that meet can be, as a part of their overlap.
    const APART: f64 = 0.01;
    let mut whole: Vec<bool> = pieces.iter().map(|piece| image_reaches_outline(piece)).collect();
    if !whole.contains(&false) {
        return whole;
    }
    // The overlaps of the pieces of each image, each with the place of its piece.
    let mut images: HashMap<&str, Vec<(f64, usize)>> = HashMap::new();
    let mut cells: HashMap<usize, ImageCell> = HashMap::new();
    for (at, piece) in pieces.iter().enumerate().filter(|(_, piece)| piece.extras().warp_outline.is_none()) {
        let Some(NodeKind::Image(im)) = piece.warp_piece_image().map(|image| &image.kind) else { continue };
        let cell = outline_overlap(piece);
        images.entry(im.key.as_str()).or_default().push((cell.as_ref().map_or(f64::INFINITY, |cell| cell.overlap), at));
        cells.extend(cell.map(|cell| (at, cell)));
    }
    for overlaps in images.values_mut() {
        overlaps.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let Some(&(shared, _)) = overlaps.get(overlaps.len().saturating_sub(1) / 2) else { continue };
        let same = |overlap: f64| overlap <= shared * SAME && shared <= overlap * SAME;
        let mut alike: Vec<usize> = overlaps.iter().filter(|(overlap, _)| same(*overlap)).map(|(_, at)| *at).collect();
        alike.sort_unstable();
        if shared.is_finite() && cells_meet(alike.iter().filter_map(|at| cells.get(at)), shared * APART) {
            for &(_, at) in overlaps.iter().take_while(|(overlap, _)| *overlap <= shared * SAME) {
                whole[at] = true;
            }
        }
    }
    whole
}

/// The cell of a piece's image that the outline of the piece was made from.
struct ImageCell {
    /// How far the outline reaches past the cell, in points.
    overlap: f64,
    /// The corners of the cell, each as parts of the width and the height of the image, and where the image
    /// of the piece puts it.
    corners: [(craft_geom::Point, craft_geom::Point); 3],
}

/// The cell of the piece's image that has the same incenter as its outline, and how far the outline reaches
/// past it. `None` without such a cell, and for an outline that an effect reshapes or that is not a triangle.
fn outline_overlap(piece: &Node) -> Option<ImageCell> {
    let image = piece.warp_piece_image().filter(|image| !image.is_distorted_image())?;
    let NodeKind::Image(im) = &image.kind else { return None };
    let outline = piece.knockout_outline().filter(|outline| !has_visible_effects(outline))?;
    let (overlap, corners) = vectorcraft_doc::live::grown_cell(im, straight_triangle(&clip_outline(outline)?.0)?)?;
    let size = craft_geom::Affine::scale_non_uniform(f64::from(im.width), f64::from(im.height));
    Some(ImageCell { overlap, corners: corners.map(|corner| (corner, im.xf * size * corner)) })
}

/// The two corners that a side of a cell joins, each as its place in the image in millionths of the image's size.
type CellSide = [[i64; 2]; 2];

/// Where the image of a piece puts the two ends of a side of its cell.
type SideEnds = [craft_geom::Point; 2];

impl ImageCell {
    /// The three sides of the cell. The ends of each have the order of its corners.
    fn sides(&self) -> [(CellSide, SideEnds); 3] {
        let key = |corner: craft_geom::Point| [corner.x, corner.y].map(|v| (v * 1e6).round() as i64);
        [(0, 1), (1, 2), (2, 0)].map(|(from, to)| {
            let mut side = [self.corners[from], self.corners[to]];
            side.sort_unstable_by_key(|(corner, _)| key(*corner));
            (side.map(|(corner, _)| key(corner)), side.map(|(_, place)| place))
        })
    }
}

/// Sides of cells in squares by the places of both of their ends.
struct PlacedSides {
    /// The width of a square, in points: more than twice as far as two sides that meet are apart.
    width: f64,
    squares: HashMap<(CellSide, [i64; 4]), Vec<SideEnds>>,
}

impl PlacedSides {
    /// For sides that meet when they are at most `apart` points from each other.
    fn new(apart: f64) -> Self {
        /// The least width of a square, in points.
        const LEAST: f64 = 1e-6;
        Self { width: (3.0 * apart).max(LEAST), squares: HashMap::new() }
    }

    /// The square of `ends`, and the step to the next square on the nearer side in each direction.
    fn square(&self, ends: SideEnds) -> ([i64; 4], [i64; 4]) {
        let at = [ends[0].x, ends[0].y, ends[1].x, ends[1].y].map(|v| v / self.width);
        (at.map(|v| v.floor() as i64), at.map(|v| if v - v.floor() < 0.5 { -1 } else { 1 }))
    }

    fn add(&mut self, side: CellSide, ends: SideEnds) {
        self.squares.entry((side, self.square(ends).0)).or_default().push(ends);
    }

    /// The places of `side` in the squares that hold all those that meet `ends`.
    fn near(&self, side: CellSide, ends: SideEnds) -> impl Iterator<Item = &SideEnds> {
        let (own, step) = self.square(ends);
        (0..16_u32).flat_map(move |next| {
            let square = std::array::from_fn(|i| if (next >> i) & 1 == 1 { own[i].saturating_add(step[i]) } else { own[i] });
            self.squares.get(&(side, square)).into_iter().flatten()
        })
    }
}

/// Do two of `cells`, those of pieces of one image, have a side in common that their images put in one place,
/// at most `apart` points from each other? Copies of a mesh have the same sides in other places.
fn cells_meet<'a>(cells: impl Iterator<Item = &'a ImageCell>, apart: f64) -> bool {
    let mut placed = PlacedSides::new(apart);
    for (side, ends) in cells.flat_map(ImageCell::sides).filter(|(_, ends)| ends.iter().all(|end| end.is_finite())) {
        if placed.near(side, ends).any(|other| ends.iter().zip(other).all(|(a, b)| a.distance(*b) <= apart)) {
            return true;
        }
        placed.add(side, ends);
    }
    false
}

/// Whether the object has a visible effect of its own or on a fill or stroke.
fn has_visible_effects(n: &Node) -> bool {
    n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).any(|e| e.visible)
}

/// Returns whether the image covers the knockout outline. An unreshaped triangle counts as covered
/// if it matches the stored cut or passes the half-point allowance in [`inset_triangle`]. A piece
/// without a stored cut can also match a warp cell ([`vectorcraft_doc::live::is_warp_cell`]).
fn image_reaches_outline(piece: &Node) -> bool {
    /// How far a piece reaches past its cell, in points.
    const OVERLAP: f64 = 0.5;
    /// How far past the image rounding can put a corner, in points.
    const OFF: f64 = 1e-3;
    let Some(image) = piece.warp_piece_image() else { return false };
    let NodeKind::Image(im) = &image.kind else { return false };
    let Some(corners) = image.image_corners() else { return false };
    let Some(outline) = piece.knockout_outline() else { return false };
    let Some((region, _)) = clip_outline(outline) else { return true };
    match straight_triangle(&region) {
        Some(triangle) if !has_visible_effects(outline) => {
            let as_cut = !image.is_distorted_image()
                && match vectorcraft_doc::live::cut_outline(piece, im) {
                    Some(cut) => cut_corners_match(im, cut, triangle, OFF),
                    None => piece.extras().warp_outline.is_none() && vectorcraft_doc::live::is_warp_cell(im, triangle),
                };
            as_cut || holds_points(&corners, &inset_triangle(triangle, OVERLAP), OFF)
        }
        _ => holds_points(&corners, &path_points(&region), OFF),
    }
}

/// Returns whether every corner has a nearby corner in the other triangle.
fn cut_corners_match(im: &vectorcraft_doc::ImageObject, cut: [craft_geom::Point; 3], triangle: [craft_geom::Point; 3], off: f64) -> bool {
    let det = im.xf.determinant();
    let inverse = im.xf.inverse();
    if det == 0.0 || !det.is_finite() || !inverse.is_finite() {
        return false;
    }
    // The image-space tolerance accounts for storing the cut in single precision.
    let pixel_off = f64::from(im.width.max(im.height)) * 1e-6;
    let corners_match = |a: [craft_geom::Point; 3], b: [craft_geom::Point; 3]| {
        a.into_iter().all(|p| b.iter().any(|&q| p.distance(q) <= off || (inverse * p).distance(inverse * q) <= pixel_off))
    };
    corners_match(cut, triangle) && corners_match(triangle, cut)
}

/// Whether each of `points` lies in the convex polygon `corners` or at most `reach` past its sides.
fn holds_points(corners: &[craft_geom::Point], points: &[craft_geom::Point], reach: f64) -> bool {
    let area = signed_area(corners);
    let sides = || corners.iter().zip(corners.iter().cycle().skip(1));
    area.abs() > 0.0
        && points.iter().all(|p| {
            sides().all(|(s, e)| {
                let edge = *e - *s;
                area.signum() * edge.cross(*p - *s) >= -reach * edge.hypot()
            })
        })
}

/// The end points and control points of `path`.
fn path_points(path: &BezPath) -> Vec<craft_geom::Point> {
    use craft_geom::PathEl;
    let mut points = vec![];
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => points.push(p),
            PathEl::QuadTo(a, p) => points.extend([a, p]),
            PathEl::CurveTo(a, b, p) => points.extend([a, b, p]),
            PathEl::ClosePath => {}
        }
    }
    points
}

/// Triangle `t` with each side moved inward by `by`, or by less so that it keeps half of its size and
/// no corner moves more than [`MAX_CORNER_REACH`] times `by`.
fn inset_triangle(t: [craft_geom::Point; 3], by: f64) -> [craft_geom::Point; 3] {
    let sides = [t[1].distance(t[2]), t[2].distance(t[0]), t[0].distance(t[1])];
    let perimeter: f64 = sides.iter().sum();
    if perimeter <= 0.0 {
        return t;
    }
    let incenter = t.iter().zip(sides).fold(craft_geom::Vec2::ZERO, |sum, (p, side)| sum + p.to_vec2() * (side / perimeter)).to_point();
    let radius = signed_area(&t).abs() / perimeter;
    let scale = (1.0 - by / radius).max(0.5);
    let scale = if by > 0.0 {
        let farthest = t.iter().map(|p| p.distance(incenter)).fold(0.0, f64::max);
        scale.max(1.0 - MAX_CORNER_REACH * by / farthest)
    } else {
        scale
    };
    t.map(|p| incenter + (p - incenter) * scale)
}

/// Whether the appearance and the clipping path of `piece` paint nothing outside its knockout outline.
pub fn paints_within_knockout_outline(piece: &Node) -> bool {
    let appearance = &piece.appearance;
    if appearance.effects.iter().any(|e| e.visible)
        || appearance.items.iter().any(|i| i.visible() && (!i.paint().is_none() || i.effects().iter().any(|e| e.visible)))
    {
        return false;
    }
    piece.clipping_path().is_none_or(|clip| {
        let paint = clip.clip_paint();
        paint.stroke.is_none() && paint.background.is_none()
    })
}

/// Returns whether `mode` can move from `piece` to its knockout group when all pieces share that mode.
/// The piece must knock out by its outline and paint within it. At an antialiased seam, mixing source
/// colors before blending gives the same result as mixing blended colors when the blend is affine in
/// the source for a fixed backdrop. Multiply, Screen, Exclusion, and Overlay have this property.
/// Overlay selects its formula using the backdrop alone.
pub fn blends_with_its_group(piece: &Node, mode: BlendMode) -> bool {
    matches!(mode, BlendMode::Multiply | BlendMode::Screen | BlendMode::Exclusion | BlendMode::Overlay)
        && piece.knocked_out_outline().is_some()
        && paints_within_knockout_outline(piece)
        && piece.extras().mask.as_deref().is_none_or(|mask| mask.disabled || mask.clip)
}

/// Whether the piece's masks, appearance and children leave its image as it is inside its knockout
/// outline.
fn shows_image_plainly(piece: &Node) -> bool {
    let plain_appearance = |n: &Node| {
        !n.appearance.effects.iter().any(|e| e.visible)
            && !n.appearance.items.iter().any(|i| !i.paint().is_none() || i.effects().iter().any(|e| e.visible))
    };
    if !plain_appearance(piece) || piece.extras().mask.as_deref().is_some_and(|mask| !mask.disabled && !opaque_warp_mask_art(&mask.art)) {
        return false;
    }
    match &piece.kind {
        NodeKind::Image(_) => true,
        NodeKind::Group { children, clip: true } if children.len() == 2 => piece
            .warp_piece_image()
            .is_some_and(|image| image.visible && plain_appearance(image) && image.extras().mask.as_deref().is_none_or(|mask| mask.disabled)),
        _ => false,
    }
}

/// Is `paint` one color that shows as white in 8 bits per channel, in any color model, with or without a
/// swatch? The color of a linked swatch is the one at its tint.
pub fn shows_white(paint: &Paint) -> bool {
    matches!(paint, Paint::Solid { color, .. } if *color == Color::WHITE || color.to_rgb().iter().all(|v| *v >= 254.5 / 255.0))
}

/// Whether the mask art is one straight-sided shape filled with opaque white ([`shows_white`]): a
/// triangle, or the wider shape that [`crate::page_warp_piece`] gives it.
fn opaque_warp_mask_art(art: &Node) -> bool {
    let NodeKind::Path { path, live: None, clipping: false, guide: false, .. } = &art.kind else { return false };
    let [shape] = path.subpaths.as_slice() else { return false };
    let [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)] = art.appearance.items.as_slice() else { return false };
    shape.closed
        && shape.anchors.len() >= 3
        && shape.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p)
        && art.visible
        && art.opacity == 1.0
        && art.blend == BlendMode::Normal
        && art.extras().only_ports()
        && art.appearance.effects.is_empty()
        && shows_white(&fill.paint)
        && *fill == FillLayer::new(fill.paint.clone())
        && *stroke == StrokeLayer::new(Paint::None, 0.0)
}

/// For each piece, `None` means translucent and `Some` says whether the image alpha is unknown.
/// Each distinct image is read once. A JPEG with bytes is opaque without being read.
fn warp_piece_reads<'a>(doc: &'a Document, pieces: &'a [&'a Node], under: Option<&'a PieceAlpha>) -> impl Iterator<Item = Option<bool>> + 'a {
    let under = under.filter(|a| !a.opaque());
    let mut scanned = HashMap::new();
    pieces.iter().map(move |n| {
        let Some(image) = n.warp_piece_image() else { return Some(true) };
        let NodeKind::Image(im) = &image.kind else { return Some(true) };
        let e = image.extras();
        if n.opacity < 1.0 || image.opacity < 1.0 || e.color_mask.is_some() || e.colorize.is_some() || mask_dims(n) {
            return None;
        }
        if under.is_some_and(|a| a.over(doc, image, im)) {
            return None;
        }
        let Some(blob) = doc.image_blob(im) else { return Some(true) };
        *scanned.entry(std::ptr::from_ref(blob)).or_insert_with(|| {
            let jpeg = blob.mime == "image/jpeg" && !blob.bytes.is_empty();
            // Read recognized non-JPEG formats even if the blob is labeled JPEG.
            if jpeg && craft_image_codecs::detect(&blob.bytes).is_none_or(|format| format == craft_image_codecs::Format::Jpeg) {
                return Some(false);
            }
            match blob.known_transparency() {
                Some(true) => None,
                Some(false) => Some(false),
                None => Some(true),
            }
        })
    })
}

/// Which overlaps of the pieces of a mesh-warped image ([`Node::warp_piece_image`]) can show
/// through. Where an upper piece overlaps a lower one only over fully opaque pixels of the image,
/// the writers can omit the soft mask that lightens the upper piece's antialiased edge. The PDF
/// writer also uses opaque overlaps to select a knockout group for pieces that mix.
pub struct WarpSeams {
    pieces: Vec<Option<SeamPiece>>,
    /// The width, height and alpha of each distinct image: `None` for the alpha of an opaque one.
    alphas: Vec<SeamAlpha>,
}

/// A piece of a mesh-warped image whose pixels decide whether its overlaps show through.
struct SeamPiece {
    /// The corners of the convex shape that cuts the piece's image, in document space.
    shape: Vec<craft_geom::Point>,
    /// Maps document space to the pixels of its image as decoded.
    to_pixels: craft_geom::Affine,
    /// The index of its image's alpha in [`WarpSeams::alphas`].
    alpha: usize,
    /// Whether its image lies under the whole outline that the document gives the piece
    /// ([`images_reach_outlines`]).
    whole: bool,
}

/// Holds a piece's outline and image reference before its pixels are read.
struct SeamSource<'a> {
    shape: Vec<craft_geom::Point>,
    image: &'a Node,
    im: &'a vectorcraft_doc::ImageObject,
}

type SeamAlpha = (u32, u32, Option<Vec<u8>>);

/// Reads each image once and tracks the alpha bytes retained for a group.
struct SeamReader<'a> {
    doc: &'a Document,
    under: Option<&'a PieceAlpha<'a>>,
    links: bool,
    /// Controls whether the supplied grid counts against the retained-alpha budget.
    limit_under: bool,
    /// A missing blob key identifies the supplied alpha grid. A missing index marks unavailable alpha.
    images: HashMap<Option<*const vectorcraft_doc::ImageBlob>, Option<usize>>,
    held: usize,
}

impl<'a> SeamReader<'a> {
    fn new(doc: &'a Document, under: Option<&'a PieceAlpha<'a>>, links: bool, limit_under: bool) -> Self {
        Self { doc, under, links, limit_under, images: HashMap::new(), held: 0 }
    }

    /// Finds the outline and image of a piece whose alpha can determine coverage.
    fn source<'n>(&self, node: &'n Node) -> Option<SeamSource<'n>> {
        let image = node.warp_piece_image()?;
        let NodeKind::Image(im) = &image.kind else { return None };
        let e = image.extras();
        if node.opacity < 1.0 || image.opacity < 1.0 || e.color_mask.is_some() || e.colorize.is_some() || mask_dims(node) {
            return None;
        }
        let outline = node.knockout_outline()?;
        let paints_edge = matches!(node.kind, NodeKind::Group { .. }) && clip_paints(outline);
        if paints_edge || !shows_image_plainly(node) || image.is_distorted_image() || (self.links && shows_linked_stand_in(self.doc, im)) {
            return None;
        }
        Some(SeamSource { shape: convex_corners(outline)?, image, im })
    }

    /// Returns the index of the image's alpha grid and caches any failure to read or retain it.
    fn alpha(&mut self, source: &SeamSource<'_>, alphas: &mut Vec<SeamAlpha>) -> Option<usize> {
        let under = self.under.filter(|a| a.over(self.doc, source.image, source.im));
        let blob = if under.is_some() { None } else { Some(self.doc.image_blob(source.im)?) };
        *self.images.entry(blob.map(std::ptr::from_ref)).or_insert_with(|| {
            let (w, h, alpha) = match under {
                Some(a) => (a.width, a.height, a.alpha.to_vec()),
                None => blob?.alpha()?,
            };
            let opaque = alpha.len() as u64 >= u64::from(w) * u64::from(h) && alpha.iter().all(|a| *a == 255);
            let alpha = (!opaque).then_some(alpha);
            if under.is_none() || self.limit_under {
                let more = self.held.saturating_add(alpha.as_ref().map_or(0, Vec::len));
                if more > MAX_SEAM_ALPHA {
                    return None;
                }
                self.held = more;
            }
            let at = alphas.len();
            alphas.push((w, h, alpha));
            Some(at)
        })
    }

    /// Maps a piece into its decoded image's pixel space.
    fn read(&mut self, source: &SeamSource<'_>, whole: bool, alphas: &mut Vec<SeamAlpha>) -> Option<SeamPiece> {
        let alpha = self.alpha(source, alphas)?;
        let &(w, h, _) = alphas.get(alpha)?;
        let im = source.im;
        if im.width == 0 || im.height == 0 || im.xf.determinant().abs() < 1e-12 {
            return None;
        }
        let scale = craft_geom::Affine::scale_non_uniform(f64::from(w) / f64::from(im.width), f64::from(h) / f64::from(im.height));
        Some(SeamPiece { shape: source.shape.clone(), to_pixels: scale * im.xf.inverse(), alpha, whole })
    }
}

/// How far from an overlap, in image pixels, a less than opaque pixel makes the overlap show
/// through: a smoothed image blends each pixel with its neighbors.
const SEAM_MARGIN: f64 = 2.0;

/// Caps the alpha bytes retained for a group. An image that exceeds the budget cannot prove opaque coverage.
const MAX_SEAM_ALPHA: usize = 256 << 20;

impl WarpSeams {
    /// The overlaps of `pieces` (pieces of a mesh-warped image, in paint order), with the pixels of
    /// their images looked up in `doc`. Each distinct image is decoded once. Pass `links` when the
    /// output references linked files: every overlap of a piece whose linked image shows a stand-in
    /// can then show through.
    pub fn new(doc: &Document, pieces: &[&Node], links: bool) -> Self {
        Self::read(doc, pieces, None, links)
    }

    /// Checks overlaps as in [`Self::new`] without links and uses only the supplied alpha grid `under`
    /// for pieces of image `under.key`. All matching pieces share one copy of the grid.
    pub fn under(doc: &Document, pieces: &[&Node], under: Option<&PieceAlpha>) -> Self {
        Self::read(doc, pieces, under, false)
    }

    fn read(doc: &Document, pieces: &[&Node], under: Option<&PieceAlpha>, links: bool) -> Self {
        let mut reader = SeamReader::new(doc, under, links, false);
        let mut alphas = vec![];
        let pieces = pieces
            .iter()
            .zip(images_reach_outlines(pieces))
            .map(|(node, whole)| {
                let source = reader.source(node)?;
                reader.read(&source, whole, &mut alphas)
            })
            .collect();
        WarpSeams { pieces, alphas }
    }

    /// The same overlaps for pieces drawn as `drawn`, one for each piece in the same order: those that
    /// [`crate::page_warp_piece`] widens overlap further.
    pub fn drawn_as(mut self, drawn: &[&Node]) -> Self {
        for (piece, drawn) in self.pieces.iter_mut().zip(drawn) {
            *piece = piece.take().and_then(|piece| Some(SeamPiece { shape: convex_corners(drawn.knockout_outline()?)?, ..piece }));
        }
        self
    }

    /// Whether piece `at` (an index into the pieces) is known to paint only opaque pixels, also when its
    /// image leaves a part of its outline uncovered.
    pub fn paints_opaque(&self, at: usize) -> bool {
        let piece = self.pieces.get(at).and_then(Option::as_ref);
        piece.and_then(|piece| self.alphas.get(piece.alpha)).is_some_and(|(_, _, translucent)| translucent.is_none())
    }

    /// Whether piece `at` (an index into the pieces) is known to cover its whole outline with opaque pixels.
    /// It then shows through over no piece that [`Self::paints_opaque`] holds for.
    pub fn covers_outline(&self, at: usize) -> bool {
        self.paints_opaque(at) && self.pieces.get(at).and_then(Option::as_ref).is_some_and(|piece| piece.whole)
    }

    /// Whether piece `above` (an index into the pieces) drawn over piece `below` can show the
    /// lower piece through where they overlap: either piece or its image is partly transparent, an
    /// opacity mask that is not opaque white, a color mask or a colorize paint changes its alpha, a
    /// pixel of either image within [`SEAM_MARGIN`] of the overlap is less than opaque, or the image of
    /// `above` does not lie under the whole overlap. `true` for a piece that is not a convex,
    /// straight-sided part of an image that can be decoded, and for one with effects, masks or paint of
    /// its own; `false` when the parts do not overlap.
    pub fn shows_through(&self, below: usize, above: usize) -> bool {
        let Some((a, b, overlap)) = self.overlap(below, above) else { return true };
        overlap.len() >= 3 && self.overlap_shows_through(a, b, &overlap)
    }

    /// Whether the pieces share an area covered by both images and no pixels show through there.
    pub fn overlaps_opaquely(&self, below: usize, above: usize) -> bool {
        let Some((a, b, overlap)) = self.overlap(below, above) else { return false };
        let Some((first, rest)) = overlap.split_first() else { return false };
        let has_area = rest.windows(2).any(|edge| (edge[0] - *first).cross(edge[1] - *first).abs() > 0.0);
        has_area && !self.uncovered(a, &overlap) && !self.overlap_shows_through(a, b, &overlap)
    }

    /// The two pieces and their intersection, when both have convex outlines and readable images.
    fn overlap(&self, below: usize, above: usize) -> Option<(&SeamPiece, &SeamPiece, Vec<craft_geom::Point>)> {
        let a = self.pieces.get(below)?.as_ref()?;
        let b = self.pieces.get(above)?.as_ref()?;
        Some((a, b, convex_overlap(&a.shape, &b.shape)))
    }

    /// Whether the upper image leaves the overlap uncovered or either image has translucent pixels nearby.
    fn overlap_shows_through(&self, a: &SeamPiece, b: &SeamPiece, overlap: &[craft_geom::Point]) -> bool {
        self.uncovered(b, overlap) || [a, b].into_iter().any(|p| self.translucent_near(p, overlap))
    }

    /// Whether a part of the convex polygon `overlap` (document space) in piece `p` is outside its image.
    fn uncovered(&self, p: &SeamPiece, overlap: &[craft_geom::Point]) -> bool {
        /// How far past the image, in its pixels, rounding can put a corner.
        const OFF: f64 = 1e-6;
        if p.whole {
            return false;
        }
        let Some((w, h, _)) = self.alphas.get(p.alpha) else { return true };
        let inside = |v: f64, size: u32| (-OFF..=f64::from(size) + OFF).contains(&v);
        overlap.iter().map(|q| p.to_pixels * *q).any(|q| !(inside(q.x, *w) && inside(q.y, *h)))
    }

    /// The corners of piece `p`'s image, in document space.
    fn image_quad(&self, p: &SeamPiece) -> Option<[craft_geom::Point; 4]> {
        let (w, h, _) = self.alphas.get(p.alpha)?;
        let (w, h) = (f64::from(*w), f64::from(*h));
        let to_document = p.to_pixels.inverse();
        Some([(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| to_document * craft_geom::Point::new(x, y)))
    }

    /// Whether the image of piece `below` paints in the outline of piece `above` past the image of that
    /// piece. The outline of a piece at the edge of a mesh reaches past its image, where only a piece of
    /// another image or a moved one paints.
    fn paints_past(&self, a: &SeamPiece, b: &SeamPiece, overlap: &[craft_geom::Point]) -> bool {
        /// How far apart the edges of the images of two neighboring pieces can be, in points.
        const APART: f64 = 0.1;
        let (Some(lower), Some(upper)) = (self.image_quad(a), self.image_quad(b)) else { return true };
        let painted = convex_intersection(overlap, &lower);
        let maps_agree = || {
            let to_document = a.to_pixels.inverse();
            painted.iter().all(|&p| (to_document * (b.to_pixels * p)).distance(p) <= APART)
        };
        let tolerance = if a.alpha == b.alpha && maps_agree() { APART } else { 1e-3 };
        let orientation = signed_area(&upper).signum();
        painted.len() >= 3
            && painted.iter().any(|p| {
                upper.iter().zip(upper.iter().cycle().skip(1)).any(|(s, e)| {
                    let edge = *e - *s;
                    orientation * edge.cross(*p - *s) < -tolerance * edge.hypot()
                })
            })
    }

    /// The rows and columns of the pixels within [`SEAM_MARGIN`] of the box of `poly`, in an image of `w` ×
    /// `h` pixels.
    fn pixels_near(poly: &[craft_geom::Point], w: u32, h: u32) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for q in poly {
            (x0, y0, x1, y1) = (x0.min(q.x), y0.min(q.y), x1.max(q.x), y1.max(q.y));
        }
        let span = |lo: f64, hi: f64, n: u32| {
            let lo = (lo - SEAM_MARGIN).floor().clamp(0.0, f64::from(n)) as u32;
            let hi = (hi + SEAM_MARGIN).ceil().clamp(0.0, f64::from(n)) as u32;
            lo..hi
        };
        (span(y0, y1, h), span(x0, x1, w))
    }

    /// Returns an upper bound on the pixels scanned for the two pieces at the overlap.
    fn scanned_pixels(&self, a: &SeamPiece, b: &SeamPiece, overlap: &[craft_geom::Point]) -> usize {
        let pixels = |p: &SeamPiece| {
            let Some((w, h, Some(_))) = self.alphas.get(p.alpha) else { return 0 };
            let poly: Vec<craft_geom::Point> = overlap.iter().map(|q| p.to_pixels * *q).collect();
            let (rows, columns) = Self::pixels_near(&poly, *w, *h);
            rows.len().saturating_mul(columns.len())
        };
        pixels(a).saturating_add(pixels(b))
    }

    /// Whether a pixel of piece `p`'s image within [`SEAM_MARGIN`] of the convex polygon `overlap`
    /// (document space) is less than opaque.
    fn translucent_near(&self, p: &SeamPiece, overlap: &[craft_geom::Point]) -> bool {
        let Some((w, h, alpha)) = self.alphas.get(p.alpha) else { return true };
        let Some(alpha) = alpha else { return false };
        let poly: Vec<craft_geom::Point> = overlap.iter().map(|q| p.to_pixels * *q).collect();
        let (rows, columns) = Self::pixels_near(&poly, *w, *h);
        let orientation = signed_area(&poly).signum();
        for y in rows {
            for x in columns.clone() {
                let c = craft_geom::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let near = poly.iter().zip(poly.iter().cycle().skip(1)).all(|(s, e)| {
                    let edge = *e - *s;
                    orientation * edge.cross(c - *s) >= -SEAM_MARGIN * edge.hypot()
                });
                let i = y as usize * *w as usize + x as usize;
                if near && alpha.get(i).is_none_or(|a| *a < 255) {
                    return true;
                }
            }
        }
        false
    }
}

/// Which pieces of mesh-warped images cover the pieces below them in a knockout group that also holds
/// other objects. The writers leave such a piece out of the soft mask of the lower piece: along its
/// antialiased edge the mask would take away part of the lower piece that the edge does not cover.
pub struct ElementSeams<'a> {
    /// The group has a reader when it holds at least two pieces.
    state: Option<RefCell<ElementSeamState<'a>>>,
    /// Each element maps to its place among the pieces.
    pieces: Vec<Option<usize>>,
    sources: Vec<ElementSeamSource<'a>>,
    /// The coverage check infers the overlap of pieces without stored cuts from the group's pieces of the
    /// same image.
    whole: OnceCell<Vec<bool>>,
    /// Counts the remaining pair comparisons.
    left: Cell<usize>,
    /// Counts the remaining pixels the comparisons can scan.
    pixels: Cell<usize>,
    resampled: bool,
}

struct ElementSeamState<'a> {
    reader: SeamReader<'a>,
    seams: WarpSeams,
}

struct ElementSeamSource<'a> {
    node: &'a Node,
    source: OnceCell<Option<SeamSource<'a>>>,
}

impl<'a> ElementSeams<'a> {
    /// The most pairs compared for each element, on average.
    const PAIRS_PER_ELEMENT: usize = 512;
    /// The comparisons of a corner with a side ([`overlap_work`]) that count as one more pair.
    const CORNERS_PER_PAIR: usize = 64;
    /// The most pixels looked at for one group.
    const MAX_PIXELS: usize = 256 << 20;

    /// Indexes the pieces among the knockout group's `elements` in paint order. Coverage comparisons
    /// load image alpha on demand. `under` and `links` select the image data as in [`WarpSeams`].
    /// When `resampled` is true, an overlap requires both images to be opaque everywhere.
    pub fn new(doc: &'a Document, elements: &[&'a Node], under: Option<&'a PieceAlpha<'a>>, links: bool, resampled: bool) -> Self {
        let mut sources = vec![];
        let pieces: Vec<Option<usize>> = elements
            .iter()
            .map(|&node| {
                node.knockout_outline()?;
                let at = sources.len();
                sources.push(ElementSeamSource { node, source: OnceCell::new() });
                Some(at)
            })
            .collect();
        let state = (sources.len() > 1).then(|| {
            let seams = WarpSeams { pieces: (0..sources.len()).map(|_| None).collect(), alphas: vec![] };
            RefCell::new(ElementSeamState { reader: SeamReader::new(doc, under, links, true), seams })
        });
        let left = Cell::new(elements.len().saturating_mul(Self::PAIRS_PER_ELEMENT));
        Self { state, pieces, sources, whole: OnceCell::new(), left, pixels: Cell::new(Self::MAX_PIXELS), resampled }
    }

    /// Returns whether the group holds at least two pieces.
    pub fn any(&self) -> bool {
        self.state.is_some()
    }

    /// Returns whether the upper piece needs no mask for the lower piece at their seam.
    /// A comparison that would exceed a budget keeps the mask.
    fn covers(&self, below: usize, above: usize) -> bool {
        let at = |i: usize| self.pieces.get(i).copied().flatten();
        let (Some(state), Some(below), Some(above)) = (&self.state, at(below), at(above)) else { return false };
        let Some(left) = self.left.get().checked_sub(1) else { return false };
        self.left.set(left);
        let mut state = state.borrow_mut();
        let ElementSeamState { reader, seams } = &mut *state;
        let source = |at: usize| {
            let entry = &self.sources[at];
            entry.source.get_or_init(|| reader.source(entry.node)).as_ref()
        };
        let (Some(a), Some(b)) = (source(below), source(above)) else { return false };
        let Some(left) = self.left.get().checked_sub(overlap_work(&a.shape, &b.shape) / Self::CORNERS_PER_PAIR) else { return false };
        self.left.set(left);
        let overlap = convex_overlap(&a.shape, &b.shape);
        if signed_area(&overlap).abs() == 0.0 {
            return true;
        }
        let whole = self.whole.get_or_init(|| images_reach_outlines(&self.sources.iter().map(|entry| entry.node).collect::<Vec<_>>()));
        for (at, source) in [(below, a), (above, b)] {
            if seams.pieces[at].is_none() {
                seams.pieces[at] = reader.read(source, whole[at], &mut seams.alphas);
            }
        }
        let (Some(a), Some(b)) = (&seams.pieces[below], &seams.pieces[above]) else { return false };
        if self.resampled && !(seams.paints_opaque(below) && seams.paints_opaque(above)) {
            return false;
        }
        let Some(pixels) = self.pixels.get().checked_sub(seams.scanned_pixels(a, b, &overlap)) else { return false };
        self.pixels.set(pixels);
        !seams.overlap_shows_through(a, b, &overlap) && !seams.paints_past(a, b, &overlap)
    }

    /// The elements of `above`, in paint order, that the mask of element `below` has to hold: those that
    /// are not opaque pieces over it. A piece that `mixes` with what is below it stays, and so does one
    /// that a held element partly takes away again, which `fades` tells for the piece and that element.
    pub fn masking(&self, below: usize, above: Vec<usize>, mixes: impl Fn(usize) -> bool, fades: impl Fn(usize, usize) -> bool) -> Vec<usize> {
        if !self.any() {
            return above;
        }
        let mut held: Vec<usize> = Vec::with_capacity(above.len());
        for j in above.into_iter().rev() {
            if mixes(j) || !self.covers(below, j) || held.iter().any(|&k| fades(j, k)) {
                held.push(j);
            }
        }
        held.reverse();
        held
    }
}

/// The three corners of the straight-sided triangle `bp` draws.
fn straight_triangle(bp: &BezPath) -> Option<[craft_geom::Point; 3]> {
    let mut points = vec![];
    for el in bp.elements() {
        match el {
            craft_geom::PathEl::MoveTo(p) | craft_geom::PathEl::LineTo(p) if points.is_empty() || points.last() != Some(p) => points.push(*p),
            craft_geom::PathEl::MoveTo(_) | craft_geom::PathEl::LineTo(_) | craft_geom::PathEl::ClosePath => {}
            _ => return None,
        }
    }
    if points.len() == 4 && points.first() == points.last() {
        points.pop();
    }
    let [a, b, c] = points.as_slice() else { return None };
    Some([*a, *b, *c])
}

/// The corners of the one convex, straight-sided shape `outline` draws, in document space.
fn convex_corners(outline: &Node) -> Option<Vec<craft_geom::Point>> {
    let (bp, _) = clip_outline(outline)?;
    let mut points = vec![];
    for el in bp.elements() {
        match el {
            craft_geom::PathEl::MoveTo(p) if points.is_empty() => points.push(*p),
            craft_geom::PathEl::LineTo(p) => points.push(*p),
            craft_geom::PathEl::ClosePath => {}
            _ => return None,
        }
    }
    let area = signed_area(&points).abs();
    let hull = craft_geom::shapes::convex_hull(points);
    // A convex shape fills its hull.
    (hull.len() >= 3 && area > 0.0 && (signed_area(&hull).abs() - area).abs() <= 1e-6 * area).then_some(hull)
}

/// Twice the signed area of polygon `poly`, measured from its first corner: from the origin, the
/// area of a small polygon far away is lost to rounding.
pub(crate) fn signed_area(poly: &[craft_geom::Point]) -> f64 {
    let Some(from) = poly.first() else { return 0.0 };
    poly.iter().zip(poly.iter().cycle().skip(1)).map(|(a, b)| (*a - *from).cross(*b - *from)).sum()
}

/// The intersection of convex polygons `a` and `b`, in whichever order takes less work: the sides of the
/// one with fewer corners cut the other.
fn convex_overlap(a: &[craft_geom::Point], b: &[craft_geom::Point]) -> Vec<craft_geom::Point> {
    if a.len() < b.len() { convex_intersection(b, a) } else { convex_intersection(a, b) }
}

/// The most corners that [`convex_overlap`] of `a` and `b` looks at. Each side that cuts can add a corner to
/// what the next one cuts.
fn overlap_work(a: &[craft_geom::Point], b: &[craft_geom::Point]) -> usize {
    a.len().min(b.len()).saturating_mul(a.len().saturating_add(b.len()))
}

/// The intersection of convex polygons `subject` and `clip`, as a convex polygon (empty when they
/// do not overlap). Takes the corners of `subject`, and those that the cuts add, once for each side of `clip`.
pub(crate) fn convex_intersection(subject: &[craft_geom::Point], clip: &[craft_geom::Point]) -> Vec<craft_geom::Point> {
    let orientation = signed_area(clip).signum();
    if orientation == 0.0 {
        return vec![];
    }
    let mut out = subject.to_vec();
    for (s, e) in clip.iter().zip(clip.iter().cycle().skip(1)) {
        let edge = *e - *s;
        let side = |p: craft_geom::Point| orientation * edge.cross(p - *s);
        let input = std::mem::take(&mut out);
        for (p, q) in input.iter().zip(input.iter().cycle().skip(1)) {
            let (sp, sq) = (side(*p), side(*q));
            if sp >= 0.0 {
                out.push(*p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                out.push(*p + (*q - *p) * (sp / (sp - sq)));
            }
        }
        if out.is_empty() {
            break;
        }
    }
    out
}

fn outline_text(n: &Node) -> Option<Node> {
    outline_clip_glyphs(n, None)
}

/// Text as one path of its glyph outlines, in document space. Inline symbols can affect
/// layout through their bounds. Only the glyph contours supply clipping geometry.
pub fn outline_clip_glyphs(n: &Node, inline_bounds: Option<&InlineBounds>) -> Option<Node> {
    let mut glyphs = flat_clip_glyphs(n, inline_bounds)?;
    if let Some(h) = n.projection() {
        crate::reshape::project_leaves(&mut glyphs, &h, None);
    }
    Some(glyphs)
}

fn flat_clip_glyphs(n: &Node, inline_bounds: Option<&InlineBounds>) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let t = inline_bounds.map_or(std::borrow::Cow::Borrowed(t.as_ref()), |bounds| bounds.resolve(t));
    let layout = vectorcraft_text::laid_out(&t);
    let mut bp = if crate::TypeOnOnePath::is_stroked() {
        crate::reshape::outline_of_all(&layout, &[], true).into_region().into_stroke()
    } else {
        layout.to_bezpath()
    };
    bp.apply_affine(t.xf);
    Some(Node::path(n.id, PathData::from_bezpath(&bp), Appearance::default()))
}

fn unite(shapes: &[(BezPath, FillRule)]) -> BezPath {
    // The fills and the strokes of a clipping path mostly give the same shapes, one after the other.
    let (first, second) = shapes.split_at(shapes.len() / 2);
    let shapes = if first == second { first } else { shapes };
    let paths: Vec<(PathData, FillRule)> = shapes.iter().map(|(bp, r)| (PathData::from_bezpath(bp), *r)).collect();
    let refs: Vec<(&PathData, FillRule)> = paths.iter().map(|(p, r)| (p, *r)).collect();
    let areas: Vec<&PathData> = paths.iter().map(|(p, _)| p).collect();
    let united = spend_union_work(&areas).then(|| craft_pathops::try_unite_all(&refs));
    // Shapes too many to unite, such as a thousand copies, clip as the subpaths of one path. So do
    // those whose union takes more steps than are left for 3D geometry.
    match united {
        Some(Ok(united)) => united.to_bezpath(),
        _ => shapes.iter().flat_map(|(bp, _)| bp.elements().iter().copied()).collect(),
    }
}

/// What every one of `regions` covers, each under its own fill rule, as a path and the rule it is
/// filled by. Empty when finding it takes more steps than are left for 3D geometry. Where the path
/// operations refuse to combine all of `regions`, those that they refuse are left out ([`overlap_of`]).
/// The path is filled non-zero, unless they refuse every one: it is then the first region under its
/// own rule.
pub fn intersect(regions: &[(BezPath, FillRule)]) -> (BezPath, FillRule) {
    let paths: Vec<(PathData, FillRule)> = regions.iter().map(|(bp, r)| (PathData::from_bezpath(bp), *r)).collect();
    let refs: Vec<(&PathData, FillRule)> = paths.iter().map(|(p, r)| (p, *r)).collect();
    let mut refusals = MAX_REFUSED_OVERLAPS;
    match overlap_of(&refs, &mut refusals) {
        Some(overlap) => (overlap.to_bezpath(), FillRule::NonZero),
        None => regions.first().cloned().unwrap_or_default(),
    }
}

/// The overlap of `regions`, filled non-zero. Regions that the path operations refuse to combine are
/// combined by halves. Where they refuse the two halves too, the overlap is that of the first half, and
/// an evaluation that requires whole effects fails ([`crate::try_whole_effects`]). `None` when they
/// refuse each region on its own, and empty once no steps are left for 3D geometry. Each refusal takes
/// one from `refusals`, and regions still to combine once none are left are left out.
fn overlap_of(regions: &[(&PathData, FillRule)], refusals: &mut usize) -> Option<PathData> {
    if *refusals > 0 {
        if !spend_boolean_work(regions.iter().map(|(p, _)| *p)) {
            return Some(PathData::default());
        }
        if let Ok(overlap) = craft_pathops::try_boolean_n(regions, |inside| inside.len() == regions.len()) {
            return Some(overlap);
        }
        *refusals -= 1;
    }
    if regions.len() < 2 || *refusals == 0 {
        PARTIAL_OVERLAP.set(true);
        crate::note_incomplete_effect();
        return None;
    }
    let (first, second) = regions.split_at(regions.len() / 2);
    let (first, second) = match (overlap_of(first, refusals), overlap_of(second, refusals)) {
        (Some(first), Some(second)) => (first, second),
        (first, second) => return first.or(second),
    };
    if *refusals > 0 {
        if !spend_boolean_work([&first, &second]) {
            return Some(PathData::default());
        }
        let both = [(&first, FillRule::NonZero), (&second, FillRule::NonZero)];
        if let Ok(overlap) = craft_pathops::try_boolean_n(&both, |inside| inside.len() == 2) {
            return Some(overlap);
        }
        *refusals -= 1;
    }
    PARTIAL_OVERLAP.set(true);
    crate::note_incomplete_effect();
    Some(first)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};

    use super::*;

    /// The refusal of the two halves counts like that of all the regions, and once none are left the
    /// halves are not tried.
    #[test]
    fn each_refused_overlap_takes_one_from_the_limit() {
        // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges cross.
        let bars = |across: bool| {
            let bar = |i: u32| {
                let at = f64::from(i) * 0.5;
                shapes::rectangle(if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) }).subpaths
            };
            PathData::new((0..1100).flat_map(bar).collect())
        };
        let (across, down) = (bars(true), bars(false));
        let regions = [(&across, FillRule::NonZero), (&down, FillRule::NonZero)];
        for (limit, left, found) in [(3, 1, true), (2, 0, true), (1, 0, false)] {
            let mut refusals = limit;
            let overlap = overlap_of(&regions, &mut refusals);
            assert_eq!((refusals, overlap.is_some()), (left, found), "a limit of {limit}");
        }
    }
}

#[cfg(test)]
mod restyle_tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Effect, NodeId};

    use super::*;

    /// A shape keeps the stroke of the original when a Transform effect with Scale Strokes & Effects on makes
    /// copies, whether the effect holds their number as a number or as text. Without copies, or with only a
    /// part of one, the stroke is scaled.
    #[test]
    fn a_transform_scales_the_stroke_unless_it_makes_copies() {
        let width = |copies: serde_json::Value| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::rgb(0.0, 0.0, 1.0)), 2.0);
            let mut shape = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
            let params = serde_json::json!({"scaleH": 200, "scaleV": 200, "strokes": true, "copies": copies});
            restyle(&mut shape, vec![Effect { id: "distort.transform".into(), params, visible: true }]);
            shape.appearance.stroke().unwrap().width
        };
        for (copies, want) in [(serde_json::json!(1), 2.0), ("1".into(), 2.0), (serde_json::json!(0), 4.0), (serde_json::json!(0.5), 4.0)] {
            let found = width(copies.clone());
            assert!((found - want).abs() < 1e-6, "{copies}: {found}");
        }
    }
}

#[cfg(test)]
mod warp_tests {
    use craft_geom::{Affine, Point, SubPath, Vec2};
    use vectorcraft_doc::{ImageObject, NodeId, live};

    use super::*;

    /// The opacity mask of a piece is white in the color model of its document, with or without a swatch.
    /// Any such mask becomes the clipping path of the piece, and a mask with gray or ink stays a mask.
    #[test]
    fn a_piece_is_clipped_by_a_mask_that_is_white_in_any_color_model() {
        let paper = Paint::Solid { color: Color::cmyk(0.0, 0.0, 0.0, 0.0), swatch: Some("Paper".into()), tint: 0.5 };
        let cases = [
            ("RGB white", Paint::solid(Color::WHITE), true),
            ("CMYK without ink", Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), true),
            ("gray without ink", Paint::solid(Color::gray(0.0)), true),
            ("Lab white", Paint::solid(Color::lab(100.0, 0.0, 0.0)), true),
            ("a white swatch at half its tint", paper, true),
            ("light gray", Paint::solid(Color::gray(0.1)), false),
            ("CMYK yellow", Paint::solid(Color::cmyk(0.0, 0.0, 0.5, 0.0)), false),
        ];
        let triangle = PathData::single(SubPath::polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from), true));
        for (what, paint, clips) in cases {
            let im = ImageObject {
                key: "pic".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let art = Node::path(NodeId(2), triangle.clone(), Appearance::basic(paint, Paint::None, 0.0));
            let mask = Box::new(vectorcraft_doc::OpacityMask::new(art, true));
            let mut piece = Node::new(NodeId(1), NodeKind::Image(Box::new(im))).with_mask(Some(mask));
            piece.extras_mut().warp_piece = true;
            let outline = clipped_warp_piece(&piece).and_then(|group| group.clipping_path()?.path_data().cloned());
            assert_eq!(outline, clips.then(|| triangle.clone()), "{what}");
        }
    }

    /// The half-point allowance covers a small triangle's larger relative overlap, while a shrunken
    /// image leaves more than half a point of the outline uncovered.
    #[test]
    fn warp_outline_coverage_allows_overlap_and_detects_a_shrunken_image() {
        let im =
            ImageObject { key: "pic".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, false);
        let mut piece = (**mesh.children().unwrap().first().unwrap()).clone();
        let cell = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)].map(Point::from);
        let triangle = inset_triangle(cell, -0.5);
        let clip = &mut piece.children_mut().unwrap()[0];
        let clip = std::sync::Arc::make_mut(clip);
        let NodeKind::Path { path, .. } = &mut clip.kind else { panic!("a clipping path") };
        *path = PathData::single(SubPath::polyline(&triangle, true));
        assert!(!live::is_warp_cell(&im, triangle));
        assert!(image_reaches_outline(&piece));

        let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        let sides = [0, 1, 2].map(|i| triangle[(i + 1) % 3].distance(triangle[(i + 2) % 3]));
        let perimeter: f64 = sides.iter().sum();
        let center = triangle.iter().zip(sides).fold(Vec2::ZERO, |sum, (p, side)| sum + p.to_vec2() * (side / perimeter));
        im.xf = Affine::translate(center) * Affine::scale(0.6) * Affine::translate(-center);
        assert!(!image_reaches_outline(&piece));
    }

    #[test]
    fn wide_thin_cut_stops_matching_when_the_image_moves_along_the_short_axis() {
        let xf = Affine::scale_non_uniform(1000.0, 0.1);
        let im = ImageObject { key: "pic".into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, false);
        let mut piece = Node::clone(&mesh.children().unwrap()[0]);
        assert!(image_reaches_outline(&piece));

        // The shift leaves part of the inset triangle outside the image.
        let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        im.xf = Affine::translate((0.0, 0.75)) * im.xf;
        assert!(!image_reaches_outline(&piece));
    }

    #[test]
    fn edited_clip_in_scaled_cut_overhang_is_uncovered() {
        let im =
            ImageObject { key: "pic".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, false);
        let mut piece = Node::clone(&mesh.children().unwrap()[0]);
        piece.transform(Affine::scale(1000.0), true);
        assert!(image_reaches_outline(&piece));

        let image = piece.warp_piece_image().unwrap();
        let NodeKind::Image(im) = &image.kind else { panic!("an image") };
        let cut = live::cut_outline(&piece, im).unwrap();
        let triangle = [(6500.0, -60.0), (6508.0, -60.0), (6500.0, -52.0)].map(Point::from);
        assert!(holds_points(&cut, &triangle, 0.0));
        let clip = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[0]);
        let NodeKind::Path { path, .. } = &mut clip.kind else { panic!("a clipping path") };
        *path = PathData::single(SubPath::polyline(&triangle, true));
        assert!(!image_reaches_outline(&piece));
    }

    /// A thin piece grown by the overlap of a mesh counts as covered, and one whose image was shrunk away
    /// from its ends does not.
    #[test]
    fn warp_outline_coverage_detects_uncovered_ends_of_a_thin_piece() {
        let im =
            ImageObject { key: "pic".into(), width: 100, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, false);
        let mut piece = (**mesh.children().unwrap().first().unwrap()).clone();
        let cell = [(0.0, 0.0), (100.0, 0.0), (100.0, 1.0)].map(Point::from);
        let radius = 100.0 / (101.0 + cell[0].distance(cell[2]));
        let center = Point::new(100.0 - radius, radius);
        // The half-point overlap can move the farthest corner by four points.
        let growth = 1.0 + 4.0 / cell[0].distance(center);
        let triangle = cell.map(|p| center + (p - center) * growth);
        let clip = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[0]);
        let NodeKind::Path { path, .. } = &mut clip.kind else { panic!("a clipping path") };
        *path = PathData::single(SubPath::polyline(&triangle, true));
        assert!(image_reaches_outline(&piece));

        let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        let center = center.to_vec2();
        im.xf = Affine::translate(center) * Affine::scale(0.6) * Affine::translate(-center) * im.xf;
        assert!(!image_reaches_outline(&piece));
    }

    /// The pieces of a distorted image cut into small cells still count as covered when they are scaled
    /// up in proportion, where they reach more than half a point past the image. In the same mesh, a
    /// piece whose image was shrunk or moved does not.
    #[test]
    fn scaled_pieces_of_a_distorted_image_count_as_covered() {
        let im =
            ImageObject { key: "pic".into(), width: 100, height: 100, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(NodeId(1), NodeKind::Image(Box::new(im)));
        n.set_image_corners([(0.0, 0.0), (100.0, 20.0), (100.0, 80.0), (0.0, 100.0)].map(Point::from)).unwrap();
        let art = vectorcraft_doc::image_quad::distorted_art(&n).unwrap();
        for scale in [1.0, 2.0, 10.0] {
            let mut art = art.clone();
            art.transform(Affine::scale(scale), true);
            let mut pieces: Vec<Node> = vectorcraft_doc::image_quad::distorted_pieces(&art).iter().map(|piece| (**piece).clone()).collect();
            assert!(pieces.len() > 8, "{}", pieces.len());
            let mut whole = vec![true; pieces.len()];
            assert_eq!(images_reach_outlines(&pieces.iter().collect::<Vec<_>>()), whole, "scale {scale}");

            // The first two pieces share the cell in a corner of the image.
            let corners = live::warp_piece_corners(&pieces[0]).unwrap();
            let sides = [0, 1, 2].map(|i| corners[(i + 1) % 3].distance(corners[(i + 2) % 3]));
            let perimeter: f64 = sides.iter().sum();
            let center = corners.iter().zip(sides).fold(Vec2::ZERO, |sum, (p, side)| sum + p.to_vec2() * (side / perimeter));
            let shrink = Affine::translate(center) * Affine::scale(0.6) * Affine::translate(-center);
            for (piece, edit) in pieces.iter_mut().zip([shrink, Affine::translate((30.0 * scale, 0.0))]) {
                let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
                let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
                im.xf = edit * im.xf;
            }
            whole[..2].fill(false);
            assert_eq!(images_reach_outlines(&pieces.iter().collect::<Vec<_>>()), whole, "scale {scale}, edited");
            assert_eq!(images_reach_outlines(&[&pieces[0]]), [false], "scale {scale}, single shrunken piece");
        }
    }

    /// Shrinks the image of `piece` by `by` about the incenter of the triangle that clips it.
    fn shrink_image(piece: &mut Node, by: f64) {
        let corners = live::warp_piece_corners(piece).unwrap();
        let sides = [0, 1, 2].map(|i| corners[(i + 1) % 3].distance(corners[(i + 2) % 3]));
        let perimeter: f64 = sides.iter().sum();
        let center = corners.iter().zip(sides).fold(Vec2::ZERO, |sum, (p, side)| sum + p.to_vec2() * (side / perimeter));
        let image = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[1]);
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        im.xf = Affine::translate(center) * Affine::scale(by) * Affine::translate(-center) * im.xf;
    }

    /// The two pieces of image `key`, 400 points along each side, whose triangles reach `overlap` points past
    /// their cells. Each piece holds its triangle.
    fn halves(key: &str, overlap: f64) -> Vec<Node> {
        let xf = Affine::scale(4.0);
        let im = ImageObject { key: key.into(), width: 100, height: 100, xf, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, false);
        let mut pieces: Vec<Node> = mesh.children().unwrap().iter().map(|piece| (**piece).clone()).collect();
        let cells = [[(0.0, 0.0), (400.0, 0.0), (400.0, 400.0)], [(0.0, 0.0), (400.0, 400.0), (0.0, 400.0)]];
        assert_eq!(pieces.len(), cells.len());
        for (piece, cell) in pieces.iter_mut().zip(cells) {
            let triangle = inset_triangle(cell.map(Point::from), -overlap);
            let clip = std::sync::Arc::make_mut(&mut piece.children_mut().unwrap()[0]);
            let NodeKind::Path { path, .. } = &mut clip.kind else { panic!("a clipping path") };
            *path = PathData::single(SubPath::polyline(&triangle, true));
            piece.extras_mut().warp_outline = Some(triangle.map(|p| [(p.x / 400.0) as f32, (p.y / 400.0) as f32]));
        }
        pieces
    }

    /// Pieces that do not hold the triangles they were cut with are compared with the overlap of their own
    /// image, whichever of two images in the group has more pieces. In each image, the one piece whose image
    /// was shrunk does not count as covered.
    #[test]
    fn each_image_has_its_own_shared_overlap() {
        let pieces = |key: &str, overlap: f64, copies: usize| {
            let mut pieces: Vec<Node> = (0..copies).flat_map(|_| halves(key, overlap)).collect();
            for piece in &mut pieces {
                piece.extras_mut().warp_outline = None;
            }
            // The outline of this piece then reaches a little more than two points further past its image.
            shrink_image(&mut pieces[0], 0.98);
            pieces
        };
        for (narrow, wide) in [(2, 4), (4, 2)] {
            let mut group = pieces("narrow", 1.0, narrow);
            let at = group.len();
            group.extend(pieces("wide", 5.0, wide));
            let mut want = vec![true; group.len()];
            (want[0], want[at]) = (false, false);
            assert_eq!(images_reach_outlines(&group.iter().collect::<Vec<_>>()), want, "{narrow} and {wide} copies");
        }
    }

    /// A side of a cell is compared only with the places of that side close to it, also among copies that lie
    /// above one another or turn about one corner. Two cells meet up to the given distance, wherever the squares
    /// that the sides are found by begin.
    #[test]
    fn sides_of_cells_are_compared_with_those_close_to_them() {
        const APART: f64 = 0.05;
        let cell = |xf: Affine| {
            let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)].map(Point::from);
            ImageCell { overlap: 5.0, corners: corners.map(|corner| (corner, xf * (corner.to_vec2() * 100.0).to_point())) }
        };
        let above: Vec<ImageCell> = (0..300).map(|i| cell(Affine::translate((0.0, 200.0 * f64::from(i))))).collect();
        let turned: Vec<ImageCell> = (0..300).map(|i| cell(Affine::rotate(0.02 * f64::from(i)))).collect();
        for (what, cells) in [("above one another", above), ("turned about a corner", turned)] {
            let mut placed = PlacedSides::new(APART);
            let mut compared = 0;
            for (side, ends) in cells.iter().flat_map(ImageCell::sides) {
                compared += placed.near(side, ends).count();
                placed.add(side, ends);
            }
            assert_eq!(compared, 0, "{what}");
            assert!(!cells_meet(cells.iter(), APART), "{what}");
        }
        for start in [-0.15, -0.07, 0.0, 0.01, 0.07, 0.08, 0.14] {
            for (moved, meet) in [(0.0, true), (0.049, true), (-0.049, true), (0.051, false), (-0.051, false)] {
                for along in [Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0)] {
                    let cells = [start, start + moved].map(|by| cell(Affine::translate(along * by)));
                    assert_eq!(cells_meet(cells.iter(), APART), meet, "from {start} by {moved} along {along:?}");
                }
            }
        }
    }

    /// Two pieces with the same overlap whose images were shrunk by the same amount do not count as covered,
    /// with or without the triangles they were cut with. Images that were not shrunk meet along the side that
    /// the pieces share, so those count, also when they were all scaled with their outlines.
    #[test]
    fn equally_shrunken_images_leave_their_outlines_uncovered() {
        let mut pieces = halves("pic", 0.5);
        let whole = |pieces: &[Node]| images_reach_outlines(&pieces.iter().collect::<Vec<_>>());
        assert_eq!(whole(&pieces), [true, true]);
        for piece in &mut pieces {
            shrink_image(piece, 0.6);
        }
        assert_eq!(whole(&pieces), [false, false]);
        for piece in &mut pieces {
            piece.extras_mut().warp_outline = None;
        }
        assert_eq!(whole(&pieces), [false, false]);

        for scale in [1.0, 10.0] {
            let mut pieces = halves("pic", 5.0);
            for piece in &mut pieces {
                piece.extras_mut().warp_outline = None;
                piece.transform(Affine::scale(scale), true);
            }
            assert_eq!(whole(&pieces), [true, true], "scale {scale}");
            let beside = pieces.iter().map(|piece| {
                let mut piece = piece.clone();
                piece.transform(Affine::translate((10_000.0, 0.0)), true);
                piece
            });
            let mixed: Vec<Node> = pieces.iter().cloned().zip(beside).flat_map(|(piece, copy)| [piece, copy]).collect();
            assert_eq!(whole(&mixed), [true; 4], "scale {scale}, the pieces of two copies in turn");
            for piece in &mut pieces {
                shrink_image(piece, 0.98);
            }
            assert_eq!(whole(&pieces), [false, false], "scale {scale}, shrunk");
        }
    }

    /// The pieces of a warped image that were scaled out of proportion count as covered, one by one too,
    /// and one whose image was scaled down a little does not.
    #[test]
    fn unevenly_scaled_warp_pieces_count_as_covered() {
        let im =
            ImageObject { key: "pic".into(), width: 100, height: 100, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mut art = live::mesh_warp_image(&n, &im, &|p| Point::new(p.x * 4.0, p.y * 4.0 + p.x), 2, false, false);
        art.transform(Affine::scale_non_uniform(10.0, 2.0), true);
        let pieces = art.children().unwrap();
        assert_eq!(pieces.len(), 8);
        for (at, piece) in pieces.iter().enumerate() {
            assert_eq!(images_reach_outlines(&[piece]), [true], "piece {at}");
            let mut shrunk = (**piece).clone();
            shrink_image(&mut shrunk, 0.98);
            assert_eq!(images_reach_outlines(&[&shrunk]), [false], "piece {at}, shrunk");
        }
    }

    /// The opaque triangle that masks a piece still counts as opaque after the piece was scaled.
    #[test]
    fn the_mask_of_a_scaled_warp_piece_is_opaque() {
        let im =
            ImageObject { key: "pic".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mut mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, true);
        mesh.transform(Affine::scale(2.0), false);
        for piece in mesh.children().unwrap() {
            let mask = piece.extras().mask.as_deref().unwrap();
            assert!(mask.art.extras().port_frame.is_some());
            assert!(opaque_warp_mask_art(&mask.art));
            assert!(shows_image_plainly(piece));
        }
    }

    /// Checks that the group accepts the supported blend modes for pieces that paint and knock out by their outlines.
    #[test]
    fn blend_modes_that_can_be_on_the_group_of_the_pieces() {
        let im =
            ImageObject { key: "pic".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, true);
        let piece = Node::clone(&mesh.children().unwrap()[0]);
        let allowed: Vec<BlendMode> = BlendMode::ALL.into_iter().filter(|mode| blends_with_its_group(&piece, *mode)).collect();
        assert_eq!(allowed, [BlendMode::Multiply, BlendMode::Screen, BlendMode::Overlay, BlendMode::Exclusion]);
        let mut by_alpha = piece.clone();
        by_alpha.knockout_shape = true;
        let mut unclipped = piece;
        unclipped.extras_mut().mask.as_deref_mut().unwrap().clip = false;
        for (what, piece) in [("by its alpha", by_alpha), ("past its outline", unclipped)] {
            assert!(!blends_with_its_group(&piece, BlendMode::Multiply), "{what}");
        }
    }

    /// A lower piece's mask leaves out an opaque piece over it, but holds it when it mixes with what is
    /// below it or when another held element fades it.
    #[test]
    fn only_pieces_that_show_the_lower_one_stay_in_its_mask() {
        use vectorcraft_doc::ImageBlob;

        let mut d = Document::new(100.0, 100.0);
        let opaque = image::RgbaImage::from_pixel(10, 10, image::Rgba([200, 0, 0, 255]));
        let mut png = std::io::Cursor::new(vec![]);
        opaque.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        d.images.insert("pic".into(), ImageBlob::new("image/png", bytes.clone()));
        d.images.insert("other".into(), ImageBlob::new("image/png", bytes));
        let xf = Affine::scale(10.0);
        let im = ImageObject { key: "pic".into(), width: 10, height: 10, xf, link: None, placement: Default::default(), pixels: None };
        let n = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&n, &im, &|p| p, 1, false, false);
        let square = Node::path(NodeId(2), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
        let [lower, upper] = mesh.children().unwrap().as_slice() else { panic!("two pieces") };
        let seams = ElementSeams::new(&d, &[lower, upper, &square], None, false, false);
        let masking = |mixes: bool, fades: bool| seams.masking(0, vec![1, 2], |j| mixes && j == 1, |_, _| fades);
        assert_eq!(masking(false, false), [2]);
        assert_eq!(masking(true, false), [1, 2]);
        assert_eq!(masking(false, true), [1, 2]);
        // Moved along the edge between them, the lower piece paints where the outline of the upper one
        // reaches past its image.
        let mut moved = Node::clone(lower);
        moved.transform(Affine::translate((-20.0, -20.0)), false);
        let seams = ElementSeams::new(&d, &[&moved, upper, &square], None, false, false);
        assert_eq!(seams.masking(0, vec![1, 2], |_| false, |_, _| false), [1, 2]);
        let mut near = Node::clone(lower);
        near.transform(Affine::translate((-0.05, -0.05)), false);
        assert!(ElementSeams::new(&d, &[&near, upper], None, false, false).covers(0, 1));
        let image = std::sync::Arc::make_mut(&mut near.children_mut().unwrap()[1]);
        let NodeKind::Image(im) = &mut image.kind else { panic!("an image") };
        im.key = "other".into();
        assert!(!ElementSeams::new(&d, &[&near, upper], None, false, false).covers(0, 1));
        // The square is no piece, so what is above it stays in its mask.
        let seams = ElementSeams::new(&d, &[&square, lower, upper], None, false, false);
        assert_eq!(seams.masking(0, vec![1, 2], |_| false, |_, _| false), [1, 2]);
    }

    /// A piece of an image with a transparent pixel away from the overlap covers the lower piece, unless the
    /// image is resampled or the group has no comparisons or pixels left.
    #[test]
    fn resampled_images_must_be_opaque_away_from_the_overlap() {
        let mut doc = Document::new(100.0, 100.0);
        let mut pixels = image::RgbaImage::from_pixel(10, 10, image::Rgba([200, 0, 0, 255]));
        pixels.put_pixel(9, 0, image::Rgba([200, 0, 0, 128]));
        let mut png = std::io::Cursor::new(vec![]);
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        doc.images.insert("pic".into(), vectorcraft_doc::ImageBlob::new("image/png", png.into_inner()));
        let im = ImageObject {
            key: "pic".into(),
            width: 10,
            height: 10,
            xf: Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let node = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
        let mesh = live::mesh_warp_image(&node, &im, &|p| p, 1, false, false);
        let [lower, upper] = mesh.children().unwrap().as_slice() else { panic!("two pieces") };
        assert!(ElementSeams::new(&doc, &[lower, upper], None, false, false).covers(0, 1));
        assert!(!ElementSeams::new(&doc, &[lower, upper], None, false, true).covers(0, 1));

        // Without room for another comparison, or for the pixels it reads, the piece stays in the mask.
        let masking = |pairs: usize, pixels: usize| {
            let seams = ElementSeams::new(&doc, &[lower, upper], None, false, false);
            seams.left.set(pairs);
            seams.pixels.set(pixels);
            seams.masking(0, vec![1], |_| false, |_, _| false)
        };
        assert_eq!(masking(1, ElementSeams::MAX_PIXELS), [0_usize; 0]);
        assert_eq!(masking(0, ElementSeams::MAX_PIXELS), [1]);
        assert_eq!(masking(1, 0), [1]);
    }

    #[test]
    fn element_seams_read_only_images_in_overlapping_pairs() {
        let mut doc = Document::new(100.0, 100.0);
        let opaque = image::RgbaImage::from_pixel(10, 10, image::Rgba([200, 0, 0, 255]));
        let mut png = std::io::Cursor::new(vec![]);
        opaque.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let bytes = png.into_inner();
        let pieces = |doc: &mut Document, key: &str, xf: Affine| {
            doc.images.insert(key.into(), vectorcraft_doc::ImageBlob::new("image/png", bytes.clone()));
            let im = ImageObject { key: key.into(), width: 10, height: 10, xf, link: None, placement: Default::default(), pixels: None };
            let node = Node::new(NodeId(1), NodeKind::Image(Box::new(im.clone())));
            live::mesh_warp_image(&node, &im, &|p| p, 1, false, false)
        };
        let mesh = pieces(&mut doc, "near", Affine::IDENTITY);
        let far = pieces(&mut doc, "far", Affine::translate((50.0, 0.0)));
        let [a, b] = mesh.children().unwrap().as_slice() else { panic!("two pieces") };
        let c = &far.children().unwrap()[0];
        let seams = ElementSeams::new(&doc, &[a, b, c], None, false, false);
        let images_read = || seams.state.as_ref().unwrap().borrow().reader.images.len();
        assert!(seams.any());
        assert_eq!(images_read(), 0);
        assert!(seams.covers(0, 2));
        assert_eq!(images_read(), 0);
        for _ in 0..2 {
            assert!(seams.covers(0, 1));
            assert_eq!(images_read(), 1);
        }

        // Pieces apart from each other cover nothing below them, until comparing their corners costs too much.
        let ring = |x: f64, corners: u32| -> Vec<craft_geom::Point> {
            let angle = |i: u32| std::f64::consts::TAU * f64::from(i) / f64::from(corners);
            (0..corners).map(|i| craft_geom::Point::new(x + angle(i).cos(), angle(i).sin())).collect()
        };
        for (corners, compared) in [(64, true), (200, false), (640, false)] {
            let mut seams = ElementSeams::new(&doc, &[a, b], None, false, false);
            assert!(seams.covers(0, 1));
            for (entry, x) in seams.sources.iter_mut().zip([0.0, 1000.0]) {
                entry.source.get_mut().and_then(Option::as_mut).unwrap().shape = ring(x, corners);
            }
            assert_eq!(seams.covers(0, 1), compared, "{corners} corners");
        }

        // The sides of the triangle cut the ring inside it in either order, and the other way around the
        // corners would add up.
        let (inner, triangle) = (ring(0.0, 100), ring(0.0, 3).iter().map(|p| Affine::scale(4.0) * *p).collect::<Vec<_>>());
        for overlap in [convex_overlap(&inner, &triangle), convex_overlap(&triangle, &inner)] {
            assert_eq!(overlap, inner);
        }
        assert_eq!([overlap_work(&inner, &triangle), overlap_work(&triangle, &inner)], [309, 309]);
    }
}
