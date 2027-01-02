//! Baking live geometry effects for export.
//!
//! SVG, PDF and the clipboard have no notion of Illustrator's live effects, so exporters receive a
//! copy of the document in which every geometry effect — object level, per fill/stroke and
//! Effect → Pathfinder, and those on type, images, symbol instances and live objects (through their
//! outlines, [`reshape`]) — is evaluated exactly like the renderer does, and so are the own fills,
//! strokes and geometry effects of groups and layers ([`evaluate_container`]). Raster effects
//! (shadows, glows, blur) stay on the objects for the exporter to translate (e.g. SVG filters).
//! Colour adjustments recolour the objects ([`crate::adjust_in_document`]; recoloured embedded images
//! become images of their own), and those of a group or layer the art that its geometry and Pathfinder
//! effects make ([`adjusts_evaluated_art`]). A blend with a key that baking changes is evaluated into its steps
//! before the keys are baked, since the canvas applies the effects to each step ([`bake_blend_steps`]).
//!
//! Type that Transform effects on it, or on its group or layer, only move and copy stays type in
//! each place when its characters are in solid colors and the copies do not overlap ([`moved_type`]
//! and [`container_keeping_type`] list the other conditions). The renderer still draws its outlines.
//!
//! Object → Expand Appearance goes further ([`expand_leaf`]): every fill and stroke becomes an
//! object of its own, a stroke a path stroked by it alone (brushed strokes their brush art, made by
//! the caller).

mod brush_art;
mod copies;
pub(crate) mod gradient_meshes;
mod graphics;
mod left_clips;
mod made;
pub use brush_art::{BrushArtBaker, UNMEASURED_REACH, draws_live_brush_art};
pub use copies::{BakedCopies, bake_copies_again, with_copied_anchor_limit, written_anchors};
pub(crate) use copies::{Mark as CopiesMark, Spent};
pub use gradient_meshes::finding_gradient_meshes;
pub use graphics::{inline_placement_key, inline_symbols, reserved_symbol_names, with_own_inline_symbols};
pub use left_clips::{
    ClipRoom, HiddenClips, MeasuredClips, OpenedClip, clip_copies, clip_copies_pass_limit, clip_region, clip_without_copies, clips_by_copies,
    drawn_clip, layers_with_open_clips, measured_layers_without_clip_copies, measured_without_clip_copies, open_copied_clips,
    sized_clip_copies_pass_limit,
};

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use craft_geom::{Affine, FillRule, PathData, Rect, Vec2};
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::depth::{DrawnHeights, MAX_DEPTH, MAX_DRAWN_DEPTH};
use vectorcraft_doc::live::{MAX_HOOK_DEPTH, hidden_member_states, shows_hidden_members};
use vectorcraft_doc::marks::MarkedFramesLeftOut;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::placed_document::SourceArt;
use vectorcraft_doc::symbol_overrides;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Knockout, Node, NodeId, NodeKind, PlacedDocument, StrokeLayer};

use crate::adjust::{adjusts_evaluated_art, has_inline_graphics, moves_placed_instances, with_adjustments_of};
use crate::distort::{transform_move, transform_offsets};
use crate::group::{has_own_paint, makes_piece, paints, paints_when_shown};
use crate::member_images::{placing_images, without_places};
use crate::reshape::{
    as_art, clip_region_path, clipping_text_outline, dressed, geometry_effects, glyph_outlines, keep_stroke_link, move_clip_appearance,
    outline_nested_text_in, paint_type_clip, reshape_leaves_carrying,
};
use crate::stroke::TooComplex;
use crate::{
    GeomContext, apply_geometry_carrying, crop_marks_art, evaluate_container, has_adjustment, has_crop_marks, has_geometry, has_instance_row_raster,
    has_item_geometry, has_pathfinder, is_pathfinder, merged_params, needs_outline, reshape,
};

pub(crate) fn item_effects(item: &AppearanceItem) -> &[vectorcraft_doc::Effect] {
    match item {
        AppearanceItem::Fill(f) => &f.effects,
        AppearanceItem::Stroke(s) => &s.effects,
    }
}

/// Leave `item`, a fill or stroke of the object `seed` names whose geometry effects are applied, its
/// other effects ([`crate::without_geometry`]).
pub(crate) fn clear_item_effects(item: &mut AppearanceItem, seed: u64) {
    match item {
        AppearanceItem::Fill(f) => f.effects = crate::raster::without_geometry(&f.effects, seed),
        AppearanceItem::Stroke(s) => s.effects = crate::raster::without_geometry(&s.effects, seed),
    }
}

/// Does anything in `n`'s subtree need baking?
pub fn needs_bake(n: &Node) -> bool {
    let _frames = MarkedFramesLeftOut::for_members_of(n);
    needs_own_bake(n) || n.children().is_some_and(|ch| ch.iter().any(|c| needs_bake(c)))
}

/// Does anything in `n`'s subtree need baking for more than its color adjustments, which leave the
/// shape as it is?
pub fn needs_reshaping(n: &Node) -> bool {
    let _frames = MarkedFramesLeftOut::for_members_of(n);
    needs_own_reshaping(n)
        || n.type_path_shape().is_some_and(|shape| needs_reshaping(&shape))
        || n.children().is_some_and(|ch| ch.iter().any(|c| needs_reshaping(c)))
}

/// Is `bakes` true of the art of an enabled opacity mask of `n`, of an object in it or of one in the art of
/// such a mask? Only masks that move and bend with their objects count ([`MaskScope::moves`]), where `outer` is
/// the scope around `n`. Objects can share a mask: the art of those in `seen` was looked into before.
fn moving_masks_bake(n: &Node, bakes: fn(&Node) -> bool, outer: MaskScope, seen: &mut HashSet<*const Node>) -> bool {
    let scope = outer.at(n);
    let mask = n.extras().mask.as_ref().filter(|m| scope.moves(m) && !m.disabled && seen.insert(Arc::as_ptr(&m.art)));
    mask.is_some_and(|m| bakes(&m.art) || moving_masks_bake(&m.art, bakes, scope.mask_art(), seen))
        || n.children().into_iter().flatten().any(|c| moving_masks_bake(c, bakes, scope, seen))
}

/// Does `n` itself need baking, whatever its members need?
fn needs_own_bake(n: &Node) -> bool {
    has_adjustment(n) || needs_own_reshaping(n) || n.type_path_shape().is_some_and(|shape| needs_bake(&shape))
}

/// Does `n` itself need baking for more than color adjustments, whatever its members and the frame
/// of its type need?
fn needs_own_reshaping(n: &Node) -> bool {
    crate::has_revolve(n)
        || crate::has_solid(n)
        || has_crop_marks(n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || has_pathfinder(n)
        || n.combines_letters()
        || has_own_paint(n)
        || has_geometry(&n.appearance.effects)
        || is_distorted_repeater(n)
        || n.projection().is_some()
        || n.appearance.items.iter().any(|i| has_geometry(item_effects(i)))
        || has_instance_row_raster(n)
        || bends_file_effects(n)
}

/// Is `n` an envelope that bends the paths in it before their effects apply, as Distort Appearance is off?
fn bends_before_effects(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Envelope { options, .. } if !options.distort_appearance)
}

/// Is `n`, in a document that is baking, an envelope that bends the art of a placed file before the effects
/// in that art apply? It needs the art of the file as it is, which the baked art of the file is not. The
/// files in the opacity masks that bend with the contents count in an export that writes masks.
fn bends_file_effects(n: &Node) -> bool {
    let masks = EFFECT_FILES.with_borrow(|files| files.as_ref().map(|files| files.masks));
    let Some(masks) = masks.filter(|_| bends_before_effects(n)) else { return false };
    let shows = |c: &Node| shows_effect_file(c) || used_contents_bake(c, shows_effect_file);
    let mut seen = HashSet::new();
    used_contents(n).any(|c| shows(c) || (masks && moving_masks_bake(c, shows, MaskScope::default(), &mut seen)))
}

/// The outline of `n` and its fill rule: that of a path, or those of the paths of a compound path together. `None` for
/// a guide and for other kinds of objects.
pub(crate) fn geometry(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, guide: false, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
        }
        _ => None,
    }
}

/// `path` with the geometry effects of `effects` applied, and how gradients follow them
/// ([`crate::Carry`]).
pub(crate) fn apply(effects: &[vectorcraft_doc::Effect], path: &PathData, ctx: &GeomContext) -> (PathData, crate::Carry) {
    if !has_geometry(effects) || path.is_empty() {
        return (path.clone(), crate::Carry::default());
    }
    let b = path.bounds().unwrap_or_default();
    apply_geometry_carrying(effects, path, b, ctx)
}

/// The geometry `g` with the own effects of `item` (one of the fills and strokes `ctx` is the
/// context of) applied, and `carried` (`item` as the object's effects left it) with its gradient
/// moved along with them and the Transform effects the geometry pass left out hidden
/// ([`crate::Carry::hide_skipped`]).
pub(crate) fn apply_item(item: &AppearanceItem, carried: &AppearanceItem, g: &PathData, ctx: &GeomContext) -> (PathData, AppearanceItem) {
    let (ig, carry) = apply(item_effects(item), g, &ctx.item(item));
    let mut ap = Appearance { items: vec![carried.clone()], ..Default::default() };
    if carry.moves(&ap) {
        carry.apply(&mut ap);
    }
    let mut out = ap.items.pop().unwrap_or_else(|| carried.clone());
    carry.hide_skipped(out.effects_mut());
    (ig, out)
}

/// A path node of `kind`'s flavour (compound when the result has several subpaths).
fn path_kind(d: &mut Document, path: PathData, rule: FillRule) -> NodeKind {
    if path.subpaths.len() > 1 {
        let children = path.subpaths.into_iter().map(|sp| Arc::new(Node::path(d.alloc_id(), PathData::single(sp), Appearance::default()))).collect();
        NodeKind::Compound { children, rule }
    } else {
        NodeKind::Path { path, rule, live: None, clipping: false, guide: false }
    }
}

thread_local! {
    /// How many symbol instances deep [`bake_node`] is baking, through the art of instances whose
    /// effects reshape it.
    static INSTANCE_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// The objects of symbol art that [`bake_document`] has baked for instances inside the art of
    /// other instances, counted against [`crate::SYMBOL_ART_MAX_NODES`].
    static NESTED_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The objects in the baked art of the instances inside the art of other instances that
    /// [`bake_node`] baked for one export and then left as they are, counted with
    /// [`NESTED_NODES`] against [`crate::SYMBOL_ART_MAX_NODES`] before more art is baked. Given
    /// back only with an attempt that is discarded and made again ([`restore_nested`]).
    static NESTED_DROPPED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// Whether the art that [`crate::group::members_as_drawn`] makes of instances inside the art of
    /// others counts in [`NESTED_NODES`]: while an export bakes, outside [`uncounted`].
    static COUNTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// While [`bake_document_placing_symbols`] bakes: the symbols whose instances become their
    /// placed art ([`placed_symbol_art`]).
    static PLACING: std::cell::RefCell<Option<Rc<Placing>>> = const { std::cell::RefCell::new(None) };
    /// How deep the document's symbols and patterns draw, computed on the first depth check of
    /// each bake.
    static DRAWN_HEIGHTS: std::cell::RefCell<OnceCell<DrawnHeights>> = const { std::cell::RefCell::new(OnceCell::new()) };
    /// The objects in the baked art of the instances that [`bake_node`] has replaced by their
    /// placed art for one export ([`placed_symbol_art`]), counted against [`Placing::most_nodes`].
    static PLACED_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The objects in the baked art of the instances that [`bake_node`] baked for one export and
    /// then left as they are ([`placed_fits`] refused the art), counted with [`PLACED_NODES`]
    /// against [`Placing::most_nodes`] before more art is baked. Given back only with an attempt that
    /// is discarded ([`copies::counted`], [`bake_blend_steps`]).
    static DROPPED_NODES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many times on this thread so far the art of a symbol instance did not fit in
    /// [`Placing::most_nodes`] or [`crate::SYMBOL_ART_MAX_NODES`], or would draw too deep
    /// ([`placed_fits`]), which leaves the instance as it is, or the steps of a blend would
    /// ([`bake_blend_steps`]). The same art baked elsewhere can have them baked ([`baked_mask_art`]).
    static LEFT_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How deep the object [`bake_node`] is baking sits in the tree it returns: a top-level layer
    /// is 1 deep.
    static LEVEL: std::cell::Cell<usize> = const { std::cell::Cell::new(1) };
    /// Whether [`bake_node`] is baking inside an object the export does not write ([`unwritten`]),
    /// where no instance is placed.
    static UNWRITTEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the objects looked at are members of a blend, whose steps can show the hidden ones
    /// ([`unwritten`]).
    static IN_BLEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a whole document is baking for export.
    static FOR_EXPORT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`bake_node`] is baking the clipping path of a clip group or clipping layer, where
    /// symbol instances add nothing to the region ([`Node::clip_shapes`]) and stay as they are, and
    /// live objects supply a region and stay live ([`bake_live_contents`]).
    static CLIPPING_PATH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the clipping path that [`CLIPPING_PATH`] tells of also paints ([`Node::paints_as_clip`]) in
    /// a clip group that draws: the writers draw the inline graphics of its type with that paint.
    static PAINTED_CLIP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Inside [`keeping_failed_outlines`]: a live object with a stroke too complex to outline
    /// completely stays live.
    static KEEP_FAILED_OUTLINES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`bake_blend_steps`] has made the steps of a blend in the bake that [`copies::counted`] runs.
    static STEPS_BAKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether [`bake_blend_steps`] refuses every blend it would make the steps of, because the copies in
    /// the object that is baked don't fit with those steps ([`copies::counted`]).
    static KEYS_ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Inside [`keeping_spot_blends`]: blends between different spot colors stay live.
    static KEEP_SPOT_BLENDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// While the outermost [`bake_document`] or [`bake_art`] runs: the objects that the distorted
    /// Repeaters and the blends ([`bake_blend_steps`]) it bakes and the envelopes and Repeats it expands
    /// ([`bake_live_contents`]), with the live objects in their copies and steps and in nested bakes, may
    /// still generate ([`charged_to_repeaters`],
    /// [`with_repeaters_charged`]), out of [`vectorcraft_doc::live::MAX_GENERATED`].
    static REPEATER_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// What the same objects may still generate in the art of the opacity masks that an export leaves out,
    /// all of them together. `None` outside a bake and while such art is baked ([`UnwrittenMask`]).
    static UNWRITTEN_MASKS_LEFT: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    /// Whether an [`UnwrittenMask`] is held.
    static IN_UNWRITTEN_MASK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The steps group's id and how many more baked member objects it can hold. Cleared on overflow.
    static STEP_ROOM: std::cell::Cell<Option<(NodeId, usize)>> = const { std::cell::Cell::new(None) };
    /// How many objects the hidden Repeaters that [`charged_to_repeaters`] does not take from
    /// [`REPEATER_LEFT`] have generated in the bake that started it: at most
    /// [`vectorcraft_doc::live::MAX_GENERATED`].
    static HIDDEN_REPEATERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Remaining refund for discarded blend attempts in this bake, including generation work and
    /// baked symbol objects. The refund allowance is shared across attempts, including copy retries.
    static DISCARDED_STEPS_LEFT: std::cell::Cell<usize> = const { std::cell::Cell::new(vectorcraft_doc::live::MAX_GENERATED) };
    /// Whether [`charged_to_repeaters`] is baking a distorted Repeater or a live object, and the distorted
    /// Repeaters and live objects in its copies or steps are charged with it, or
    /// [`with_repeaters_charged`] is evaluating an object, which charges every distorted Repeater in it.
    static IN_REPEATER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The id of the outer distorted Repeater or blend whose copies or steps are being baked.
    static REPEATER_SOURCE: std::cell::Cell<NodeId> = const { std::cell::Cell::new(NodeId(0)) };
    /// Whether the art of the next object's own 3D effect is the shaded faces in Render Settings ›
    /// Rendered too ([`bake_isolated_document`]). [`bake_object`] takes it, and passes it on to the
    /// members whose 3D art the effects around the object reshape
    /// ([`crate::group::reshapes_three_d_members`]).
    static FACES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many groups and layers [`bake_around_repeaters`] has baked without effects of their own
    /// on this thread so far ([`group_effects_left_out`]).
    static GROUP_EFFECTS_LOST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many objects have kept their effects live on this thread so far with no distorted Repeater in
    /// them for a writer to find ([`group_effects_kept`]).
    static GROUP_EFFECTS_KEPT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The symbols with distorted Repeaters that the running bake has looked for. `None` outside a bake.
    static REACHED: std::cell::RefCell<Option<ReachedRepeaters>> = const { std::cell::RefCell::new(None) };
    /// The symbol instances and live objects left as they are on this thread so far ([`art_left_out`]).
    static ART_LOST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The blends that did not fit in [`bake_blend_steps`] on this thread so far
    /// ([`blend_steps_left_out`]).
    static BLEND_STEPS_LOST: std::cell::RefCell<LostBlends> = const { std::cell::RefCell::new(LostBlends { count: 0, latest: VecDeque::new() }) };
    /// Whether the art that [`bake_object`] is baking shows.
    static SHOWS: std::cell::Cell<Shows> = const { std::cell::Cell::new(Shows::Visible) };
    /// Where the object that [`bake_object`] bakes next is.
    static PLACE: std::cell::Cell<Place> = const { std::cell::Cell::new(Place::Outside) };
}

/// The most ids that [`LostBlends`] holds.
const MAX_LOST_BLENDS: usize = 1 << 16;

/// How many blends were baked key by key, and the ids of the last [`MAX_LOST_BLENDS`] of them.
#[derive(Clone, Default)]
struct LostBlends {
    count: u64,
    latest: VecDeque<NodeId>,
}

/// What the bakes on this thread have left out so far, as [`group_effects_left_out`], [`art_left_out`]
/// and [`blends_left_out_since`] count it, for [`crate::carry`].
#[derive(Clone)]
pub(crate) struct LeftOutCounts {
    group_effects: u64,
    group_effects_kept: u64,
    art: u64,
    blends: LostBlends,
}

/// This thread's [`LeftOutCounts`].
pub(crate) fn left_out_counts() -> LeftOutCounts {
    LeftOutCounts {
        group_effects: GROUP_EFFECTS_LOST.get(),
        group_effects_kept: GROUP_EFFECTS_KEPT.get(),
        art: ART_LOST.get(),
        blends: BLEND_STEPS_LOST.with_borrow(|lost| lost.clone()),
    }
}

/// Puts `counts` on this thread.
pub(crate) fn set_left_out_counts(counts: &LeftOutCounts) {
    GROUP_EFFECTS_LOST.set(counts.group_effects);
    GROUP_EFFECTS_KEPT.set(counts.group_effects_kept);
    ART_LOST.set(counts.art);
    BLEND_STEPS_LOST.replace(counts.blends.clone());
}

/// Keeps losses from a blend attempt separate so discarded steps cannot evict earlier reports.
struct BlendLosses {
    before: LostBlends,
    keep: bool,
}

impl BlendLosses {
    fn start() -> Self {
        Self { before: BLEND_STEPS_LOST.with_borrow_mut(std::mem::take), keep: false }
    }
}

impl Drop for BlendLosses {
    fn drop(&mut self) {
        let mut before = std::mem::take(&mut self.before);
        BLEND_STEPS_LOST.with_borrow_mut(|lost| {
            if self.keep {
                let count = before.count + lost.count;
                if lost.count > lost.latest.len() as u64 {
                    before.latest.clear();
                }
                lost.latest.drain(..).for_each(|id| before.add(id));
                before.count = count;
            }
            *lost = before;
        });
    }
}

impl LostBlends {
    fn add(&mut self, id: NodeId) {
        self.count += 1;
        if self.latest.len() == MAX_LOST_BLENDS {
            self.latest.pop_front();
        }
        self.latest.push_back(id);
    }

    /// The place in [`Self::latest`] of the first blend added since the count was `before`, `None`
    /// when it is no longer held.
    fn first_since(&self, before: u64) -> Option<usize> {
        self.latest.len().checked_sub(usize::try_from(self.count.saturating_sub(before)).ok()?)
    }

    /// The held blends added since the count was `before`.
    fn since(&self, before: u64) -> Vec<NodeId> {
        self.latest.range(self.first_since(before).unwrap_or(0)..).copied().collect()
    }

    /// Put the count back to `before`.
    fn forget_since(&mut self, before: u64) {
        self.latest.truncate(self.first_since(before).unwrap_or(0));
        self.count = self.count.min(before);
    }
}

/// Whether a blend's steps can show an object that is hidden or at 0% opacity, as in
/// [`holds_distorted_repeater`] and [`shown_instances`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The object is not in a blend.
    Outside,
    /// The object is a key of a blend that draws, one of two or more, or in a group that is one.
    InBlend,
    /// The object is in another object that a blend's steps can show, such as an envelope that is a
    /// key. The steps show it when it is itself neither hidden nor at 0% opacity.
    InKey,
    /// The object is in one that draws nothing ([`undrawn`]), so no blend in it draws either.
    Undrawn,
}

/// Sets [`PLACE`] until it is dropped. Holds the place around.
struct AtPlace(Place);

impl AtPlace {
    fn at(place: Place) -> Self {
        Self(PLACE.with(|c| c.replace(place)))
    }

    /// The place of the members of object `n`.
    fn enter(n: &Node) -> Self {
        let around = PLACE.with(std::cell::Cell::get);
        Self::at(match around {
            Place::Undrawn => Place::Undrawn,
            Place::InBlend if shows_hidden_members(n, true) => Place::InBlend,
            Place::InBlend => Place::InKey,
            _ if undrawn(n) => Place::Undrawn,
            _ if shows_hidden_members(n, false) => Place::InBlend,
            _ => around,
        })
    }

    /// The place of the art of `n`'s opacity mask. A blend's steps do not show what is hidden there.
    fn enter_mask(n: &Node) -> Self {
        let around = Self::enter(n);
        if Self::in_blend() {
            PLACE.with(|c| c.set(Place::Outside));
        }
        around
    }

    /// Whether a blend's steps can show the object that was entered last, also when it is hidden or
    /// at 0% opacity, or that object is a blend that draws.
    fn in_blend() -> bool {
        PLACE.with(|c| matches!(c.get(), Place::InBlend | Place::InKey))
    }
}

impl Drop for AtPlace {
    fn drop(&mut self) {
        PLACE.with(|c| c.set(self.0));
    }
}

/// Clears [`UNWRITTEN`] until it is dropped.
struct Written(bool);

impl Written {
    fn enter() -> Self {
        Self(UNWRITTEN.with(|c| c.replace(false)))
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        UNWRITTEN.with(|c| c.set(self.0));
    }
}

/// Sets [`FOR_EXPORT`] until it is dropped.
struct ForExport(bool);

impl ForExport {
    fn enter() -> Self {
        Self(FOR_EXPORT.with(|c| c.replace(true)))
    }
}

impl Drop for ForExport {
    fn drop(&mut self) {
        FOR_EXPORT.with(|c| c.set(self.0));
    }
}

pub(crate) fn baking_for_export() -> bool {
    FOR_EXPORT.with(std::cell::Cell::get)
}

/// Whether art shows, for the counts of [`group_effects_left_out`] and [`blend_steps_left_out`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Shows {
    /// Neither the art nor an object around it is hidden.
    Visible,
    /// The art is in a shown blend, whose steps can show members that are hidden.
    InBlend,
    /// The art or an object around it is hidden.
    Hidden,
}

/// Sets [`SHOWS`] for object `n` until it is dropped.
struct Showing(Shows);

impl Showing {
    fn enter(n: &Node) -> Self {
        let around = SHOWS.with(std::cell::Cell::get);
        let now = match around {
            Shows::Visible if !n.visible => Shows::Hidden,
            Shows::Visible if shows_hidden_members(n, false) => Shows::InBlend,
            _ => around,
        };
        SHOWS.with(|c| c.set(now));
        Self(around)
    }
}

impl Drop for Showing {
    fn drop(&mut self) {
        SHOWS.with(|c| c.set(self.0));
    }
}

type FlagKey = std::thread::LocalKey<std::cell::Cell<bool>>;
type CountKey = std::thread::LocalKey<std::cell::Cell<u64>>;

/// Sets one of the flags above until it is dropped.
struct Flag {
    key: &'static FlagKey,
    before: bool,
}

impl Flag {
    fn set(key: &'static FlagKey, to: bool) -> Self {
        Self { key, before: key.with(|c| c.replace(to)) }
    }
}

impl Drop for Flag {
    fn drop(&mut self) {
        self.key.with(|c| c.set(self.before));
    }
}

/// Starts the generation allowances for the outermost bake on this thread and resets them when it ends.
struct RepeaterBudget(bool);

impl RepeaterBudget {
    fn enter() -> Self {
        let outermost = REPEATER_LEFT.with(|c| c.get().is_none());
        if outermost {
            let limit = vectorcraft_doc::live::max_generated();
            REPEATER_LEFT.with(|c| c.set(Some(limit)));
            UNWRITTEN_MASKS_LEFT.set(Some(limit));
            DISCARDED_STEPS_LEFT.set(limit);
        }
        Self(outermost)
    }
}

impl Drop for RepeaterBudget {
    fn drop(&mut self) {
        if self.0 {
            REPEATER_LEFT.with(|c| c.set(None));
            UNWRITTEN_MASKS_LEFT.set(None);
            HIDDEN_REPEATERS.with(|c| c.set(0));
            DISCARDED_STEPS_LEFT.set(vectorcraft_doc::live::MAX_GENERATED);
            made::Counts::default().put_back();
        }
    }
}

/// `f` run with [`IN_BLEND`] set to `inside`.
fn with_blend<T>(inside: bool, f: impl FnOnce() -> T) -> T {
    struct Before(bool);
    impl Drop for Before {
        fn drop(&mut self) {
            IN_BLEND.with(|c| c.set(self.0));
        }
    }
    let _before = Before(IN_BLEND.with(|c| c.replace(inside)));
    f()
}

/// `f` run for the members of `n`: inside a blend when `n` is one with steps, which can show hidden
/// members, or is in one.
fn for_members<T>(n: &Node, f: impl FnOnce() -> T) -> T {
    with_blend(IN_BLEND.with(std::cell::Cell::get) || shows_hidden_members(n, false), f)
}

/// Sets [`IN_REPEATER`] until it is dropped, and scopes the source id and step room for generated art.
/// The mask art kept for the Repeater before it is forgotten: one that did not fit was baked without
/// its live objects, and so was that art.
struct InRepeater(NodeId);

impl InRepeater {
    fn enter(source: NodeId) -> Self {
        IN_REPEATER.with(|c| c.set(true));
        PLACING.with(|p| {
            if let Some(p) = p.borrow().as_ref() {
                p.masks.borrow_mut().retain(|key, _| !key.in_repeater);
                p.graphics.borrow_mut().retain(|key, _| !key.at.in_repeater);
            }
        });
        Self(REPEATER_SOURCE.replace(source))
    }
}

impl Drop for InRepeater {
    fn drop(&mut self) {
        IN_REPEATER.with(|c| c.set(false));
        REPEATER_SOURCE.set(self.0);
        STEP_ROOM.set(None);
    }
}

/// Whether `n` is a Repeater that applies its boundary's effects to its copies.
pub(crate) fn is_distorted_repeater(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
}

/// The boundary that expansion keeps as an unpainted clip path when there are copies.
fn clipping_boundary(r: &vectorcraft_doc::RepeatSpec) -> Option<&Node> {
    r.boundary().filter(|_| matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.clipped)).map(Arc::as_ref)
}

/// Export warning when a writer expands a distorted Repeater that baking left live
/// ([`holds_distorted_repeater`]).
pub const REPEATER_UNDISTORTED: &str = "a distorted Repeater was written without its boundary's distortion and any geometry effects or color \
     adjustments of its own; geometry and Pathfinder effects of the groups, layers, symbol instances and live objects around it can be \
     missing too, and a compound shape around it can be written as a group of its objects";

/// Warning when baking left out the geometry and Pathfinder effects of a group or layer around a
/// distorted Repeater ([`group_effects_left_out`]) and no writer finds that Repeater live, as when
/// flattening has drawn it.
pub const GROUP_EFFECTS_LEFT_OUT: &str = "geometry and Pathfinder effects of a group or layer can be missing, and a compound shape can be a group \
     of its objects, because the distorted Repeaters in it generate too many objects";

/// Warning when baking falls back to blending the baked keys ([`blend_steps_left_out`]).
pub const BLEND_STEPS_LEFT_OUT: &str =
    "the steps of a blend can differ from the canvas, because the document generates too many objects or nests its artwork too deeply";

/// How many groups and layers this thread has baked so far without geometry or Pathfinder effects of
/// their own, or as a plain group in the case of a compound shape, because the distorted Repeaters in
/// them did not fit in what one export may generate. An export compares the count before and after
/// it bakes ([`GROUP_EFFECTS_LEFT_OUT`]). Hidden ones are not counted, and neither is one without a
/// fill or stroke of its own, which keeps its effects. A group or layer that
/// [`drawn_container_before_raster`] refuses is counted too: the images of its members miss its effects.
pub fn group_effects_left_out() -> u64 {
    GROUP_EFFECTS_LOST.with(std::cell::Cell::get)
}

/// How many objects baking has left with their geometry or Pathfinder effects still live on this thread
/// so far, because distorted Repeaters in the art of symbol instances in them did not fit in what one
/// export may generate. The instances stay as they are, so [`holds_distorted_repeater`] finds no Repeater
/// in the object. A writer that writes the object without those effects compares the count before and
/// after it bakes ([`GROUP_EFFECTS_LEFT_OUT`]). One that draws it with them needs no warning. Hidden
/// objects are not counted.
pub fn group_effects_kept() -> u64 {
    GROUP_EFFECTS_KEPT.get()
}

/// Warning when baking left objects as they are because what the effects in them make did not fit
/// ([`art_left_out`]). A writer then draws their art within its own limits.
pub const ART_LEFT_OUT: &str = "geometry effects and copies can be missing from some objects, because the effects in them make too many objects";

/// How many objects, symbol instances and live objects included, this thread has left with effects
/// unbaked so far because their baked art did not fit in what one export may generate. An export
/// compares the count before and after it bakes ([`ART_LEFT_OUT`]). Hidden ones and those that it leaves
/// out are not counted. A distorted Repeater and a blend that is blended from its baked keys have warnings of their
/// own ([`REPEATER_UNDISTORTED`], [`BLEND_STEPS_LEFT_OUT`]).
pub fn art_left_out() -> u64 {
    ART_LOST.get()
}

/// How many blends with a key that baking changes this thread has baked key by key because
/// generating their steps would exceed the object limit, the depth limit or the limit on the anchors of
/// copies ([`with_copied_anchor_limit`]). An export compares the count
/// before and after it bakes ([`BLEND_STEPS_LEFT_OUT`]). Hidden ones are not counted.
pub fn blend_steps_left_out() -> u64 {
    BLEND_STEPS_LOST.with_borrow(|lost| lost.count)
}

/// The source ids for the blends that [`blend_steps_left_out`] has counted since it was `before`,
/// each once. A blend without an id uses the enclosing distorted Repeater or blend's id, or zero
/// if there is no such id. `None` when there are too many to hold.
pub fn blends_left_out_since(before: u64) -> Option<HashSet<NodeId>> {
    BLEND_STEPS_LOST.with_borrow(|lost| lost.first_since(before).map(|_| lost.since(before).into_iter().collect()))
}

/// The parts of evaluated art that a writer writes besides its shown objects
/// ([`holds_distorted_repeater`]). By default it writes all but hidden objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WrittenArt {
    /// Hidden objects.
    pub hidden: bool,
    /// Objects at 0% opacity.
    pub clear: bool,
    /// The art of opacity masks.
    pub masks: bool,
    /// The live objects in the art of another one. A writer that expands a level at a time leaves
    /// them live, so it comes to them itself.
    pub nested: bool,
}

impl Default for WrittenArt {
    fn default() -> Self {
        Self { hidden: false, clear: true, masks: true, nested: true }
    }
}

/// Whether a writer that expands `n`, a live object, expands a distorted Repeater with it, whose
/// copies it makes without the boundary's effects. Baking leaves one live when its copies do not fit
/// in what the distorted Repeaters of the export may generate, those in the art of placed documents
/// included ([`PlacedFiles`]). `doc` holds that art. A Repeater that makes no copies does not
/// count, and neither does one in its source.
///
/// Only the art that the expansion uses up counts: `n`, the live objects and placed documents in it,
/// and what an envelope bends into its own art, which also takes in symbols, opacity masks that are
/// linked, in a graph's copy of a design or in a tile ([`MaskScope`]) and, with Distort Pattern Fills, the tiles
/// of fills and of strokes that it outlines (not brushed ones or those of type, except the
/// characters' in type scaled unevenly or sheared). The symbols, masks and tiles that the expansion
/// leaves in the art do not: the writer comes to each of them itself, bakes or places it or leaves it
/// out within its own limits, and looks through the live objects in it then.
///
/// Members that are hidden or at 0% opacity count when the writer writes them (`written`), and in a
/// blend whose steps can show them ([`shows_hidden_members`]). Of another Repeater's boundary only the
/// opacity mask counts, when the boundary clips the copies.
pub fn holds_distorted_repeater(doc: &Document, n: &Node, written: WrittenArt) -> bool {
    holds_repeater(doc, n, false, written)
}

/// [`holds_distorted_repeater`]. `in_blend`: `n` is in a blend, whose steps can show it when it is
/// hidden or at 0% opacity.
fn holds_repeater(doc: &Document, n: &Node, in_blend: bool, written: WrittenArt) -> bool {
    expansion_shows(doc, n, in_blend, written, Sought::Repeaters)
}

/// Whether a writer that expands `n`, a live object, expands a placed file with it that has no baked art now
/// and holds effects for baking to apply besides those of distorted Repeaters ([`has_other_effects`]). The
/// same art counts as for [`holds_distorted_repeater`]. `false` while an export bakes, which then applies
/// those effects to the art that it gets.
pub(crate) fn shows_unbaked_file(doc: &Document, n: &Node, written: WrittenArt) -> bool {
    !COUNTING.get() && expansion_shows(doc, n, false, written, Sought::UnbakedFiles)
}

/// Does `n`, art that names the symbols of `doc`, show effects for baking to apply besides those of distorted
/// Repeaters, in the art of its symbols too? Each symbol in `seen` was looked into before.
fn has_other_effects<'a>(doc: &'a Document, n: &'a Node, seen: &mut HashSet<&'a str>) -> bool {
    // The boundary of a Repeater is none of the art that it repeats.
    let members = if let NodeKind::Repeat(r) = &n.kind { r.repeated() } else { n.children().map_or(&[][..], Vec::as_slice) };
    (!is_distorted_repeater(n) && needs_own_bake(n))
        || n.extras().mask.as_ref().is_some_and(|m| !m.disabled && has_other_effects(doc, &m.art, seen))
        || members.iter().any(|c| c.visible && !c.is_template() && has_other_effects(doc, c, seen))
        || shown_symbols(n).any(|name| {
            let symbol = doc.symbols.iter().find(|s| s.name == name).filter(|_| seen.insert(name));
            symbol.is_some_and(|s| has_other_effects(doc, &s.art, seen))
        })
}

/// What [`expansion_shows`] looks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sought {
    /// A distorted Repeater ([`holds_distorted_repeater`]).
    Repeaters,
    /// A placed file without the art that baking made of it ([`shows_unbaked_file`]).
    UnbakedFiles,
}

/// Whether a writer that expands `n`, a live object, expands `sought` with it, as [`holds_distorted_repeater`]
/// tells. `in_blend`: as for [`holds_repeater`].
fn expansion_shows(doc: &Document, n: &Node, in_blend: bool, written: WrittenArt, sought: Sought) -> bool {
    /// The placed document whose art is looked through, and what it was read as.
    type Within<'a> = Option<(&'a PlacedDocument, &'a Document)>;
    /// What the envelopes around an object take into their art. Outside an envelope, nothing.
    #[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
    struct Bent {
        /// How many symbols, live objects and patterns deep in one another.
        depth: u32,
        /// How many patterns deep in one another: one for each envelope that bends tiles.
        tiles: u32,
        /// What places the object, which decides whether an envelope takes the strokes of characters
        /// in as fills, and whether a Repeat makes copies.
        scale: Scale,
        /// The object is in a pattern's tile that is placed unevenly or sheared, or in more than one
        /// way, after its art is evaluated.
        stretched: bool,
        /// Which opacity masks the envelopes take in.
        masks: MaskScope,
    }
    /// How the transforms around an object, put together, scale it.
    #[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
    enum Scale {
        /// Alike in every direction.
        #[default]
        Even,
        /// Unevenly or sheared: the bits of the linear part of the transform, which the object's own
        /// can undo.
        Uneven([u64; 4]),
        /// Counted as uneven whatever the object's own transform is.
        Varied,
    }
    impl Bent {
        /// The most envelopes in one another that are told apart.
        const ENVELOPES: u32 = 8;

        /// Whether an envelope takes the object in.
        fn bends(self) -> bool {
            self.depth > 0 || self.tiles > 0
        }

        /// Placed by `xf` too.
        fn placed(self, xf: Affine) -> Self {
            let around = match self.scale {
                Scale::Even => Affine::IDENTITY,
                Scale::Uneven(bits) => {
                    let [a, b, c, d] = bits.map(f64::from_bits);
                    Affine::new([a, b, c, d, 0.0, 0.0])
                }
                Scale::Varied => return self,
            };
            let all = around * xf;
            let [a, b, c, d, ..] = all.as_coeffs();
            let scale = if crate::reshape::is_similarity(all) { Scale::Even } else { Scale::Uneven([a, b, c, d].map(f64::to_bits)) };
            Self { scale, ..self }
        }

        /// In art that transforms of its own place too: what scales it unevenly then counts whatever
        /// the transforms in it are.
        fn settled(self) -> Self {
            if self.scale == Scale::Even { self } else { self.varied() }
        }

        /// In art that can be scaled unevenly or sheared in more than one way.
        fn varied(self) -> Self {
            Self { scale: Scale::Varied, ..self }
        }

        /// In the tile of a pattern that `xf` places. An envelope evaluates the art, with all its
        /// opacity masks, where the pattern stores it.
        fn in_tile(self, xf: Affine) -> Self {
            let stretched = self.stretched || self.settled().placed(xf).scale != Scale::Even;
            Self { stretched, scale: Scale::Even, masks: MaskScope::TILE, ..self }
        }

        /// In a symbol, live object or pattern that the envelopes take in.
        fn deeper(self) -> Self {
            Self { depth: self.depth.saturating_sub(1), ..self }
        }

        /// Whether Repeat `n` makes any copies as it is placed: scaled unevenly or sheared, a source
        /// with no width or height can get a size, and the Repeat then has something to lay out.
        fn makes_copies(self, n: &Node, doc: &Document) -> bool {
            let copies = |n: &Node| matches!(&n.kind, NodeKind::Repeat(r) if r.instances(Some(doc)) > 0);
            let copies_placed = |[a, b, c, d]: [f64; 4]| {
                let mut placed = n.clone();
                placed.transform(Affine::new([a, b, c, d, 0.0, 0.0]), true);
                copies(&placed)
            };
            match self.scale {
                Scale::Even => copies(n),
                Scale::Uneven(bits) => copies_placed(bits.map(f64::from_bits)),
                // How it is placed is not known: a shear along both axes stands for it.
                Scale::Varied => copies(n) || copies_placed([1.0, 0.25, 0.5, 1.0]),
            }
        }

        /// In one more envelope, which bends `tiles` or not. The envelopes around it take in what it
        /// leaves.
        fn in_envelope(self, tiles: bool) -> Self {
            Self {
                depth: (self.deeper().depth + MAX_HOOK_DEPTH).min(Self::ENVELOPES * MAX_HOOK_DEPTH),
                tiles: (self.tiles + u32::from(tiles)).min(Self::ENVELOPES),
                masks: if self.bends() { self.masks } else { MaskScope::default() },
                ..self
            }
        }
    }
    struct Walk<'a> {
        doc: &'a Document,
        written: WrittenArt,
        sought: Sought,
        /// The keys of the placed documents whose art was looked through already, and in which envelopes.
        files: HashSet<(String, Bent)>,
        /// The symbols and patterns whose art was, each with the key of the placed document it is in,
        /// and a symbol's with the changes of the instance to its paints.
        symbols: HashSet<(Option<String>, String, String, Bent)>,
        patterns: HashSet<(Option<String>, String, Bent)>,
    }
    impl Walk<'_> {
        /// The most symbols and placed documents looked through with their transforms told apart.
        const TRANSFORMS: usize = 256;

        /// `bent`, placed by `xf` too.
        fn placed(&self, bent: Bent, xf: Affine) -> Bent {
            let placed = bent.placed(xf);
            if self.symbols.len() + self.files.len() < Self::TRANSFORMS { placed } else { placed.settled() }
        }

        /// Whether the walk looks for a placed file that shows `art`, which baking has not changed.
        fn seeks_file(&self, art: &Node, within: Within) -> bool {
            let names = within.map_or(self.doc, |(_, read)| read);
            self.sought == Sought::UnbakedFiles && has_other_effects(names, art, &mut HashSet::new())
        }

        /// The art of the symbol named `name` as instance `n` paints it.
        fn symbol(&mut self, name: &str, n: &Node, bent: Bent, within: Within) -> bool {
            let doc = within.map_or(self.doc, |(_, read)| read);
            let extras = n.extras();
            let changed = format!("{:?}{}", extras.symbol_overrides, extras.repeater_color.is_some());
            // The parts between 9-slice guides are each scaled by their own factors.
            let bent = if doc.symbol_nine_slice(name).is_some() { bent.varied() } else { bent };
            bent.depth > 0
                && self.symbols.insert((within.map(|(p, _)| p.key.clone()), name.to_owned(), changed, bent))
                && doc
                    .symbols
                    .iter()
                    .find(|s| s.name == name)
                    .is_some_and(|s| self.holds(&symbol_overrides::instance_art(&s.art, n), false, bent.deeper(), within))
        }

        /// The tiles of the pattern named `name`, placed by `xf`.
        fn pattern(&mut self, name: &str, xf: Affine, bent: Bent, within: Within) -> bool {
            let bent = bent.in_tile(xf);
            let doc = within.map_or(self.doc, |(_, read)| read);
            let inner = Bent { tiles: bent.tiles.saturating_sub(1), ..bent.deeper() };
            self.patterns.insert((within.map(|(p, _)| p.key.clone()), name.to_owned(), bent))
                && doc.pattern(name).is_some_and(|p| {
                    p.art.iter().any(|art| (art.visible || self.written.hidden) && !art.is_template() && self.holds(art, false, inner, within))
                })
        }

        /// `shown`: `n` is in a blend, whose steps can show members that are hidden or at 0% opacity.
        fn holds(&mut self, n: &Node, shown: bool, bent: Bent, within: Within) -> bool {
            if !(shown || self.written.clear || n.opacity > 0.0) {
                return false;
            }
            let bent = Bent { masks: bent.masks.at(n), ..bent };
            let doc = within.map_or(self.doc, |(_, read)| read);
            // A Repeat that makes no copies draws nothing of its source either.
            if matches!(n.kind, NodeKind::Repeat(_)) && !bent.makes_copies(n, doc) {
                return false;
            }
            let distorted = self.sought == Sought::Repeaters && is_distorted_repeater(n);
            // Only an envelope evaluates the live objects in it as it is expanded itself.
            if !self.written.nested && !bent.bends() && !matches!(n.kind, NodeKind::Envelope { .. }) {
                return distorted;
            }
            let of_kind = match &n.kind {
                NodeKind::PlacedDocument(p) => {
                    let p = within.map_or_else(|| (**p).clone(), |(outer, _)| p.within(outer, Some(self.doc)));
                    p.art_read(Some(self.doc)).0.is_some_and(|read| {
                        let bent = p.art_xf(read.frame).map_or(bent, |xf| self.placed(bent, xf));
                        let baked = self.doc.baked_placed_art(&p.key);
                        // Art made for the document, by baking too, names the resources that it holds.
                        let (art, within) = match baked.or_else(|| read.replaced_art()) {
                            Some(art) => (&**art, None),
                            None => (&*read.art, Some((&p, &*read.doc))),
                        };
                        self.files.insert((p.key.clone(), bent))
                            && ((baked.is_none() && self.seeks_file(art, within)) || self.holds(art, false, bent, within))
                    })
                }
                NodeKind::SymbolInstance { symbol, xf } => self.symbol(symbol, n, self.placed(bent, *xf), within),
                _ => distorted,
            };
            let blend = shows_hidden_members(n, shown);
            let hidden = blend || self.written.hidden;
            let inner = match &n.kind {
                NodeKind::Envelope { options, .. } => bent.in_envelope(options.patterns()).settled(),
                NodeKind::Repeat(r) if r.shears_copies() => bent.deeper().varied(),
                NodeKind::Repeat(_) => bent.deeper().settled(),
                // The steps between two transforms can be sheared, whatever the keys are.
                NodeKind::Blend { .. } => bent.deeper().varied(),
                NodeKind::Intertwine { .. } => bent.deeper().settled(),
                _ => bent,
            };
            let (runs, type_path) = match &n.kind {
                NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
                _ => (&[][..], &[][..]),
            };
            let rows = n.appearance.items.iter().chain(type_path);
            let is_text = matches!(n.kind, NodeKind::Text(_));
            let stays_a_stroke = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if is_text || s.brush.is_some());
            // Type scaled unevenly or sheared has its characters' strokes as fills of their outlines.
            let filled_strokes = matches!(&n.kind, NodeKind::Text(t) if bent.stretched || bent.placed(t.xf).scale != Scale::Even);
            let characters =
                runs.iter().flat_map(|r| [Some(&r.style.fill), (filled_strokes && r.style.stroke_width > 0.0).then_some(&r.style.stroke)]).flatten();
            // A Repeater's copies leave its boundary out, and a clipped one's clip path is unpainted.
            let (members, clip) = match &n.kind {
                NodeKind::Repeat(r) => {
                    // The paints of the copies matter only where their patterns are bent. A Template draws
                    // no copy of a source that shares no name with an area.
                    let names = within.map_or(self.doc, |(_, read)| read);
                    let repeated = if bent.tiles > 0 { r.repeated_as_painted() } else { r.drawn_art(Some(names)) };
                    let clip = clipping_boundary(r).filter(|c| (c.visible || self.written.hidden) && (c.opacity > 0.0 || self.written.clear));
                    (repeated, clip)
                }
                _ => (Cow::Borrowed(n.children().map_or(&[][..], Vec::as_slice)), None),
            };
            let mut masks = std::iter::once(n).chain(clip).filter_map(|n| n.extras().mask.as_ref()).filter(|m| bent.masks.moves(m) && !m.disabled);
            let in_mask = Bent { masks: bent.masks.mask_art(), ..bent };
            of_kind
                || members.iter().any(|c| (c.visible || hidden) && !c.is_template() && self.holds(c, blend, inner, within))
                || (bent.depth > 0
                    && bent.tiles > 0
                    && rows
                        .filter(|i| paints(i) && i.opacity() > 0.0 && !stays_a_stroke(i))
                        .map(AppearanceItem::paint)
                        .chain(characters)
                        .any(|paint| matches!(paint, Paint::Pattern { pattern, xf } if self.pattern(pattern, *xf, bent, within))))
                || (bent.bends() && self.written.masks && masks.any(|m| self.holds(&m.art, false, in_mask, within)))
        }
    }
    let walk = &mut Walk { doc, written, sought, files: HashSet::new(), symbols: HashSet::new(), patterns: HashSet::new() };
    walk.holds(n, in_blend, Bent::default(), None)
}

/// What `expand` makes of live object `n` for a writer, and whether distorted Repeaters lose their
/// boundary's effects in it: those that baking left live ([`holds_distorted_repeater`]), and those of
/// placed files whose baked art did not fit ([`crate::files_shown_undistorted`]).
pub fn expand_finding_undistorted<T>(doc: &Document, n: &Node, written: WrittenArt, expand: impl FnOnce() -> T) -> (T, bool) {
    let live = holds_distorted_repeater(doc, n, written);
    let before = crate::live::files_shown_undistorted();
    let art = expand();
    (art, live || crate::live::files_shown_undistorted() != before)
}

/// Where the copies of distorted Repeaters are in the expanded art of a live object
/// ([`expand_with_undistorted_copies`]), for a writer that can leave part of the art out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndistortedCopies {
    /// There are none.
    None,
    /// In its groups that [`is_undistorted_group`] tells.
    Groups,
    /// Anywhere in the art: the object is a distorted Repeater.
    All,
}

/// Live object `n` expanded for a writer that draws it under `placed`
/// ([`crate::expand_live_deep_placed`]), and where that art has the copies of distorted Repeaters.
/// The copies that the expansion had no room for are not in it.
pub fn expand_with_undistorted_copies(doc: &Document, n: &Node, written: WrittenArt, placed: Affine) -> (Node, UndistortedCopies) {
    fn in_groups(n: &Node, written: WrittenArt) -> bool {
        (written.hidden || n.visible)
            && (written.clear || n.opacity > 0.0)
            && (is_undistorted_group(n)
                || n.children().is_some_and(|c| c.iter().any(|c| in_groups(c, written)))
                || (written.masks && n.extras().mask.as_ref().is_some_and(|m| in_groups(&symbol_overrides::root_shown(&m.art), written))))
    }
    let art = crate::live::expand_live_deep_marked(doc, n, placed);
    let copies = if is_undistorted_group(&art) {
        UndistortedCopies::All
    } else if art.children().is_some_and(|c| c.iter().any(|c| in_groups(c, written))) {
        UndistortedCopies::Groups
    } else {
        UndistortedCopies::None
    };
    (art, copies)
}

/// Whether `n`, in the art of [`expand_with_undistorted_copies`], is the group of a distorted
/// Repeater's copies, which still carries the boundary's effects.
pub fn is_undistorted_group(n: &Node) -> bool {
    n.extras().repeater_copies && matches!(n.kind, NodeKind::Group { .. })
}

/// Runs `f` with the distorted Repeaters and expanded live objects of each bake in it sharing at
/// most `limit` generated objects, for tests of what a writer does with the ones that do not fit.
#[doc(hidden)]
pub fn with_repeater_allowance<T>(limit: usize, f: impl FnOnce() -> T) -> T {
    within_allowance(limit, f).0
}

/// [`with_repeater_allowance`], with what is left of `limit`. The art of symbol instances and other
/// objects have limits of their own in `f` ([`made`]).
fn within_allowance<T>(limit: usize, f: impl FnOnce() -> T) -> (T, usize) {
    /// Restores the surrounding Repeater allowance and the counts of added objects.
    struct Outer(Option<usize>, made::Counts);
    impl Drop for Outer {
        fn drop(&mut self) {
            REPEATER_LEFT.with(|c| c.set(self.0));
            self.1.put_back();
        }
    }
    // Dropped last: the outermost budget clears the counts when it ends.
    let _outer = Outer(REPEATER_LEFT.with(|c| c.get()), made::Counts::now());
    let _budget = RepeaterBudget::enter();
    REPEATER_LEFT.with(|c| c.set(Some(limit)));
    made::Counts::default().put_back();
    let out = f();
    (out, REPEATER_LEFT.with(|c| c.get()).unwrap_or_default())
}

/// Distorted Repeater `n` as Expand makes it, baked: its copies in the group that carries the
/// boundary's effects, followed by the Repeater's own ([`take_live_effects`]), with its attributes
/// and slice options, and the knockout between the copies off, as the canvas draws them. Writers
/// expand a Repeater without the boundary's effects. `None` for other objects and inside an object
/// the export leaves out ([`UNWRITTEN`]).
fn bake_distorted_repeater(d: &mut Document, n: &Node) -> Option<Node> {
    if !is_distorted_repeater(n) || UNWRITTEN.with(std::cell::Cell::get) {
        return None;
    }
    let m = expanded_with_look(d, n);
    Some(bake_node(d, &m).unwrap_or(m))
}

/// Live object `n` as Expand makes it, with its own effects after those its group has already
/// ([`take_live_effects`]) and with its attributes, slice options and text wrap options. The canvas
/// knocks out between the steps of a blend alone.
fn expanded_with_look(d: &Document, n: &Node) -> Node {
    let mut m = crate::expanded_live_group_for_drawing(Some(d), n);
    take_live_effects(d, &mut m, n, baking_clipping_path());
    m.extras_mut().attrs = n.extras().attrs.clone();
    m.extras_mut().slice = n.slice_for_art();
    m.extras_mut().wrap = n.extras().wrap;
    if vectorcraft_doc::live::draws_as_one_element(n) || draws_without_knockout(d, n, &m) {
        m.knockout = Knockout::Off;
    }
    m
}

/// Whether the export charges a new expansion to the shared Repeater allowance.
pub(crate) fn can_charge_repeaters() -> bool {
    !IN_REPEATER.with(std::cell::Cell::get) && !UNWRITTEN.with(std::cell::Cell::get)
}

/// Is a distorted Repeater or live object being baked, with what it makes charged to [`REPEATER_LEFT`]?
pub(crate) fn in_repeater() -> bool {
    IN_REPEATER.get()
}

/// Is `n` a compound shape, or does it hold one at any depth?
fn holds_compound_shape(n: &Node) -> bool {
    n.is_compound_shape() || n.children().is_some_and(|ch| ch.iter().any(|c| holds_compound_shape(c)))
}

/// Does baking a key of blend `n` change what the steps made from it are? A step takes the effects,
/// the fills and strokes of a group, the symbol and the shape modes from the keys as they are. What
/// the steps do not show ([`unused_content`]) does not count, and neither does the opacity mask of a
/// key itself, which is in no step. In a clipping path only the compound shapes do: the region is
/// taken with the geometry effects in it ([`bake_clip`]).
fn changes_steps(n: &Node) -> bool {
    let places = || used_contents(n).any(|k| placed_symbol_in(k, false));
    n.children().is_some_and(|keys| keys.iter().any(|k| holds_compound_shape(k)))
        || (!baking_clipping_path() && (used_contents_bake(n, needs_own_bake) || for_members(n, places)))
}

/// Why the steps of a blend that were made are not used.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StepsDropped {
    /// Some are missing for the limit on copied anchors ([`with_copied_anchor_limit`]).
    Copies,
    /// They draw deeper than [`MAX_DRAWN_DEPTH`].
    TooDeep,
    /// A stroke in them is too complex to outline, which a caller reports ([`keeping_failed_outlines`]).
    TooComplex,
}

/// The attempt of [`bake_blend_steps`]: the group of the baked keys and steps of `n` in what takes the
/// place of `n`, and why that is not to be used. `room` is what the baked members may hold together
/// ([`STEP_ROOM`]).
fn bake_expanded_steps(
    d: &mut Document,
    n: &Node,
    (place, faces): (Place, bool),
    room: Option<usize>,
) -> Result<(Option<Node>, Option<StepsDropped>), RepeaterRefused> {
    let mut expanded = expanded_with_look(d, n);
    // This check rejects expansions with missing blend steps.
    if vectorcraft_doc::live::copies_left_out() {
        return Ok((None, Some(StepsDropped::Copies)));
    }
    let steps = expanded.children_mut().map(std::mem::take).unwrap_or_default();
    if steps.is_empty() {
        return Ok((None, None));
    }
    let group = d.alloc_id();
    if let Some(room) = room {
        STEP_ROOM.set(Some((group, room)));
    }
    let steps = vec![Arc::new(Node::group(group, steps))];
    let compound_shapes = n.children().is_some_and(|keys| keys.iter().any(|k| holds_compound_shape(k)));
    let m = if compound_shapes {
        let mut m = n.clone();
        m.kind = NodeKind::Blend { children: steps, spec: Box::default() };
        m
    } else {
        // Plain art, as other live objects with effects in them become ([`bake_live_contents`]).
        expanded.children_mut().into_iter().for_each(|members| members.clone_from(&steps));
        expanded
    };
    // It takes the place of `n`, and draws its hidden members as hidden.
    let _around = AtPlace::at(place);
    FACES.set(faces);
    let mut baked = bake_object(d, &m).unwrap_or(m);
    if room.is_some() && STEP_ROOM.get().is_none() {
        return Err(RepeaterRefused);
    }
    // The group around the steps draws them one level deeper than the keys of `n`.
    let too_deep = !draws_within_depth(d, &baked);
    if too_deep {
        note_left_out();
    }
    own_piece_ids(d, &mut baked);
    Ok((Some(baked), too_deep.then_some(StepsDropped::TooDeep)))
}

/// Take what a discarded attempt outside every other spent, `spent` with the symbol art it placed, from
/// [`DISCARDED_STEPS_LEFT`], and the excess from the allowance it used: `shared` and `hidden` are
/// [`REPEATER_LEFT`] and [`HIDDEN_REPEATERS`] before it.
fn refund_discarded_steps(symbol_objects: usize, shared: Option<usize>, hidden: usize) {
    let shared_spent = shared.unwrap_or_default().saturating_sub(REPEATER_LEFT.get().unwrap_or_default());
    let hidden_spent = HIDDEN_REPEATERS.get().saturating_sub(hidden);
    let spent = shared_spent.saturating_add(hidden_spent).saturating_add(symbol_objects);
    let left = DISCARDED_STEPS_LEFT.get();
    let excess = spent.saturating_sub(left);
    DISCARDED_STEPS_LEFT.set(left.saturating_sub(spent));
    if charges_hidden() {
        HIDDEN_REPEATERS.set(hidden.saturating_add(excess));
    } else {
        REPEATER_LEFT.set(shared.map(|room| room.saturating_sub(excess)));
    }
}

/// Blend `n` with a key that baking changes ([`changes_steps`]) as the group of the baked keys and
/// steps, as the canvas draws them, in a group that takes the place of `n`, or in a blend with that one
/// key when a key holds a compound shape. The objects it generates are charged to [`REPEATER_LEFT`],
/// what the steps make of hidden art included, as the canvas evaluates it too. `Ok(None)` for other
/// objects, a blend whose steps stay as they are or that a caller keeps live
/// ([`keeping_spot_blends`]), a blend at 0% opacity or in an object that is, unless a blend around it
/// can show it, and inside an object the export leaves out ([`UNWRITTEN`]). `Err` when the generation,
/// symbol art, copied anchor or depth limits refuse the attempt, when the copies of the object around it
/// don't fit with its steps ([`KEYS_ALONE`]), or when it has a stroke too complex to outline that a
/// caller reports ([`keeping_failed_outlines`]). An outer attempt stops when its baked members
/// or a nested blend's steps exceed its generation room. The writer then blends the keys baked
/// one by one, and a blend that shows and does not fit is counted ([`blend_steps_left_out`]). A
/// blend in the copies of a distorted Repeater or in a step of another can keep incomplete symbol
/// art if the steps draw within the depth limit. A discarded attempt restores copy room and symbol
/// art counters and removes its new images and loss reports. Inside a distorted Repeater or another
/// blend's steps, baked symbol objects count against the enclosing attempt's placement limit. Outside,
/// generation work and baked symbol objects are refunded up to [`DISCARDED_STEPS_LEFT`], as they are
/// not in the export. Any excess is charged to the generation allowance used by the attempt. The color
/// adjustments of each step apply before those of `n`. `place` and `faces` are `n`'s place and
/// [`FACES`].
#[inline(never)]
fn bake_blend_steps(d: &mut Document, n: &Node, place: Place, faces: bool) -> Result<Option<Node>, RepeaterRefused> {
    let NodeKind::Blend { children: keys, .. } = &n.kind else { return Ok(None) };
    // Clear art draws nothing. A bake that places no symbols cannot tell which hidden art is written.
    let clear = PLACE.with(std::cell::Cell::get) == Place::Undrawn && !charges_hidden();
    if keys.len() < 2 || clear || UNWRITTEN.with(std::cell::Cell::get) || !changes_steps(n) || keeps_spot_blends(d, n) {
        return Ok(None);
    }
    let count_lost = || {
        if SHOWS.with(std::cell::Cell::get) != Shows::Hidden && !vectorcraft_doc::cancel::is_cancelled() {
            let id = if n.id == NodeId(0) { REPEATER_SOURCE.get() } else { n.id };
            BLEND_STEPS_LOST.with_borrow_mut(|lost| lost.add(id));
        }
    };
    if KEYS_ALONE.get() {
        crate::note_incomplete_effect();
        count_lost();
        return Err(RepeaterRefused);
    }
    let images = copies::ImageAdditions::start(d);
    // The mask art of a discarded attempt can use the images that it takes back.
    let _masks = FreshMasks::enter();
    let mut dropped_steps = None;
    let inside = IN_REPEATER.get();
    let mut bake = |room: Option<usize>| {
        // One check covers the live objects in `n` too.
        let keep = Flag::set(&KEEP_FAILED_OUTLINES, false);
        let mut steps = || bake_expanded_steps(d, n, (place, faces), room);
        let attempt = if keep.before { crate::try_live_outlines(steps) } else { Ok(steps()) };
        let (baked, dropped) = attempt.unwrap_or(Ok((None, Some(StepsDropped::TooComplex))))?;
        dropped_steps = dropped;
        Ok(baked)
    };
    let refusals = LEFT_OUT.get();
    let (nested, placed, dropped) = (nested_counts(), PLACED_NODES.get(), DROPPED_NODES.get());
    let copies = vectorcraft_doc::live::CopyRoom::now();
    let (group_effects_lost, group_effects_kept, art_lost) = (GROUP_EFFECTS_LOST.get(), GROUP_EFFECTS_KEPT.get(), ART_LOST.get());
    let mut blend_losses = BlendLosses::start();
    let _budget = (!inside).then(RepeaterBudget::enter);
    let (shared, hidden) = (REPEATER_LEFT.get(), HIDDEN_REPEATERS.get());
    let baked = if inside {
        let outer = STEP_ROOM.get();
        let baked = crate::adjust::sharing_recolored_images(|| bake(outer.map(|(_, room)| room)));
        // The enclosing member pays for the nested objects when the whole member is counted.
        STEP_ROOM.set(outer.filter(|_| STEP_ROOM.get().is_some()));
        baked
    } else {
        crate::adjust::sharing_recolored_images(|| charged_to_repeaters(n.id, |room| bake(Some(room))))
    };
    let refused_symbol_art = LEFT_OUT.get() != refusals;
    if let Ok(baked) = baked
        && dropped_steps.is_none()
        && (inside || !refused_symbol_art)
    {
        if refused_symbol_art {
            count_lost();
        }
        blend_losses.keep = true;
        STEPS_BAKED.set(STEPS_BAKED.get() || baked.is_some());
        return Ok(baked);
    }
    let placed_objects = PLACED_NODES.get().saturating_sub(placed).saturating_add(DROPPED_NODES.get().saturating_sub(dropped));
    let (nested_nodes, nested_dropped) = nested_counts();
    // Placement counts whole baked trees, which can contain the retained nested art. Refused
    // nested art stays out of those trees and counts separately.
    let symbol_objects = placed_objects.max(nested_nodes.saturating_sub(nested.0)).saturating_add(nested_dropped.saturating_sub(nested.1));
    let symbol_objects = usize::try_from(symbol_objects).unwrap_or(usize::MAX);
    if inside {
        vectorcraft_doc::live::reserve_placement_work(|| symbol_objects);
    } else {
        refund_discarded_steps(symbol_objects, shared, hidden);
    }
    restore_nested(nested);
    PLACED_NODES.set(placed);
    DROPPED_NODES.set(dropped);
    copies.put_back();
    images.discard(d);
    GROUP_EFFECTS_LOST.set(group_effects_lost);
    GROUP_EFFECTS_KEPT.set(group_effects_kept);
    ART_LOST.set(art_lost);
    drop(blend_losses);
    crate::note_incomplete_effect();
    if dropped_steps != Some(StepsDropped::TooComplex) {
        count_lost();
    }
    Err(RepeaterRefused)
}

/// The objects placed for symbol instances ([`PLACED_NODES`], [`NESTED_NODES`]) before an object is
/// baked whole.
struct SymbolCounts([u64; 2]);

impl SymbolCounts {
    const COUNTS: [(&'static CountKey, &'static CountKey); 2] = [(&PLACED_NODES, &DROPPED_NODES), (&NESTED_NODES, &NESTED_DROPPED)];

    fn now() -> Self {
        Self(Self::COUNTS.map(|(kept, _)| kept.with(std::cell::Cell::get)))
    }

    /// The symbol art placed since then is dropped with the object it is in.
    fn drop_since(self) {
        for ((kept, dropped), before) in Self::COUNTS.into_iter().zip(self.0) {
            let lost = kept.with(|c| c.replace(before)).saturating_sub(before);
            dropped.with(|c| c.set(c.get().saturating_add(lost)));
        }
    }
}

/// Is this a bake that places no symbols, in an object that is hidden or in a hidden one? What that
/// object may generate is counted apart ([`HIDDEN_REPEATERS`]).
fn charges_hidden() -> bool {
    PLACING.with(|p| p.borrow().is_none()) && PLACE.with(std::cell::Cell::get) == Place::Undrawn && SHOWS.with(std::cell::Cell::get) == Shows::Hidden
}

/// `bake` run for `source`, a distorted Repeater, a blend ([`bake_blend_steps`]) or another live object
/// ([`bake_live_contents`]), with the objects it generates, the live objects in the copies or steps
/// included, charged to [`REPEATER_LEFT`]. `bake` gets what is left there. `Err` when they do not fit.
/// An early refusal from `bake` spends the room it was given. The object then stays live, which fails
/// an evaluation that requires whole effects ([`crate::try_whole_effects`]). In a bake that places no
/// symbols, one that is hidden or in a hidden object takes nothing from what the shown ones may
/// generate ([`HIDDEN_REPEATERS`]).
pub(crate) fn charged_to_repeaters(
    source: NodeId,
    bake: impl FnOnce(usize) -> Result<Option<Node>, RepeaterRefused>,
) -> Result<Option<Node>, RepeaterRefused> {
    let _budget = RepeaterBudget::enter();
    let shared = REPEATER_LEFT.with(std::cell::Cell::get).unwrap_or_default();
    let hidden = charges_hidden();
    let by_hidden = HIDDEN_REPEATERS.with(std::cell::Cell::get);
    let before = if hidden { shared.min(vectorcraft_doc::live::max_generated().saturating_sub(by_hidden)) } else { shared };
    let mut left = before;
    let _inside = InRepeater::enter(source);
    let mut attempt = Ok(None);
    let baked = vectorcraft_doc::live::with_placement_work(&mut left, || {
        attempt = bake(before);
        let used = attempt.as_ref().ok().and_then(Option::as_ref).map_or(0, Node::count_with_masks);
        ((), used)
    });
    if attempt.is_err() {
        left = 0;
    }
    if hidden {
        HIDDEN_REPEATERS.with(|c| c.set(by_hidden + (before - left)));
    } else {
        REPEATER_LEFT.with(|c| c.set(Some(left)));
    }
    let baked = baked.ok_or(RepeaterRefused).and(attempt);
    if baked.is_err() {
        left_clips::note_left();
        crate::note_incomplete_effect();
    }
    baked
}

/// Is member `i` of live object `n`, `c`, one that has no part in what `n` draws? It then stays as it
/// is, as baking it could change the box an envelope or Repeat measures, and takes nothing from the
/// limits. That is what an envelope, a Repeat or a blend without steps holds that draws nothing
/// ([`undrawn`]), and the boundary of a Repeater that is not a path, compound path, type or image,
/// whose own art draws nothing.
fn unused_content(n: &Node, i: usize, c: &Node) -> bool {
    match &n.kind {
        NodeKind::Repeat(r) if r.boundary().is_some() && n.children().is_some_and(|ch| ch.len() == i + 1) => {
            !r.distorted() && !matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_))
        }
        NodeKind::Envelope { .. } | NodeKind::Repeat(_) => undrawn(c),
        // The same inside [`for_members`] of `n` as around it.
        NodeKind::Blend { .. } => !shows_hidden_members(n, IN_BLEND.get()) && undrawn(c),
        _ => false,
    }
}

/// The members of `n` that have a part in what it draws ([`unused_content`]).
fn used_contents(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    n.children().into_iter().flatten().enumerate().filter(|(i, c)| !unused_content(n, *i, c)).map(|(_, c)| c)
}

/// Is `bakes` true of an object in `n`, at any depth, that has a part in what the live objects draw?
fn used_contents_bake(n: &Node, bakes: fn(&Node) -> bool) -> bool {
    for_members(n, || used_contents(n).any(|c| bakes(c) || used_contents_bake(c, bakes)))
}

/// Envelope or Repeat `n` whose contents have something to bake, evaluated from its contents as they
/// are and then baked, as the canvas and Expand draw it. The frame an envelope bends in and the cells
/// of a Repeat come from the paths before their geometry effects, so baking the contents of the live
/// object would change them, as it would the steps of a blend ([`bake_blend_steps`]). The objects it
/// generates are charged to [`REPEATER_LEFT`].
///
/// `None` for other objects, for one whose contents have nothing to bake, at 0% opacity, inside an
/// object the export leaves out ([`UNWRITTEN`]), in a clipping path ([`CLIPPING_PATH`]), around blends
/// that a caller keeps live ([`keeping_spot_blends`]) and when the art does not fit in the allowance;
/// the contents of `n` are then baked and `n` stays live. Color adjustments alone are baked in the contents of an
/// envelope or Repeat, which has the same shape with them, and it stays live. With an instance of a
/// symbol that the export places, it becomes its art whatever the symbol's art has baked: it
/// measures the instance as the symbol's square ([`Node::geometric_bounds`]), not as the placed art.
/// An envelope that bends the art of placed files before the effects in it ([`bends_file_effects`]) takes
/// that art as the files have it. In an export that writes opacity masks, those that follow the contents count
/// too where their effects apply after that: in a Repeat, and in an envelope with Distort Appearance off. The
/// contents that draw nothing in a live object ([`unused_content`]) do not count. `place`: where `n` is.
/// `faces`: the [`FACES`] of `n`.
fn bake_live_contents(d: &mut Document, n: &Node, place: Place, faces: bool) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Envelope { .. } | NodeKind::Repeat(_)) {
        return None;
    }
    let bakes = |c: &Node| needs_own_reshaping(c) || c.type_path_shape().is_some_and(|shape| needs_reshaping(&shape));
    let places = || used_contents(n).any(|c| holds_placed_symbol(c));
    let bends_files = bends_file_effects(n) || used_contents_bake(n, bends_file_effects);
    let moves_masks = || {
        let before_effects = bends_before_effects(n) || matches!(n.kind, NodeKind::Repeat(_));
        let mut seen = HashSet::new();
        before_effects && writes_masks() && used_contents(n).any(|c| moving_masks_bake(c, needs_reshaping, MaskScope::default(), &mut seen))
    };
    // At 0% opacity, `n` or an object around it.
    let clear = PLACE.with(std::cell::Cell::get) == Place::Undrawn && !charges_hidden();
    if clear
        || UNWRITTEN.with(std::cell::Cell::get)
        || baking_clipping_path()
        || !(bends_files || for_members(n, places) || used_contents_bake(n, bakes) || moves_masks())
        || keeps_spot_blends(d, n)
    {
        return None;
    }
    let bake_expanded = |d: &mut Document| {
        let source = bends_files.then(SourceArt::show);
        let m = expanded_with_look(d, n);
        drop(source);
        // The art takes the place of `n`.
        let _around = AtPlace::at(place);
        FACES.set(faces);
        bake_node(d, &m).unwrap_or(m)
    };
    let expanded = |d: &mut Document| {
        // One check covers the live objects in `n` too.
        let keep = Flag::set(&KEEP_FAILED_OUTLINES, false);
        if keep.before { crate::try_live_outlines(|| bake_expanded(d)).ok() } else { Some(bake_expanded(d)) }
    };
    let placed = SymbolCounts::now();
    let symbols = d.symbols.len();
    let mut no_room = false;
    let mut charged = |d: &mut Document| {
        if in_repeater() {
            return expanded(d);
        }
        charged_to_repeaters(n.id, |_| Ok(expanded(d))).unwrap_or_else(|RepeaterRefused| {
            no_room = true;
            None
        })
    };
    let meshes = gradient_meshes::mark();
    let (baked, incomplete) = crate::trial_effects(|| charged(d));
    if baked.is_none() {
        gradient_meshes::drop_since(meshes);
        placed.drop_since();
        graphics::discard_since(d, symbols);
    }
    if baked.is_none() || incomplete {
        crate::note_incomplete_effect();
    }
    if no_room {
        count_left_out_art();
    }
    let mut baked = baked?;
    own_piece_ids(d, &mut baked);
    Some(baked)
}

/// Is `n` a blend whose keys link their paints to different spot colors, or one key to a spot color
/// and the next to none, or does it hold such a blend, in the art of its symbol instances too? The
/// steps between them are mixed colors without a link to a spot color. Registration counts as a
/// spot color, as it prints on the plates of spot colors.
fn blends_spots(d: &Document, n: &Node) -> bool {
    /// The art of the symbols that `n` shows, each symbol once.
    fn symbol_art<'a>(d: &'a Document, n: &Node, seen: &mut HashSet<String>, out: &mut Vec<&'a Node>) {
        let mut names = vec![];
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
                names.push(symbol.clone());
            }
        });
        for name in names {
            if let Some(s) = d.symbols.iter().find(|s| s.name == name).filter(|_| seen.insert(name)) {
                out.push(&s.art);
                symbol_art(d, &s.art, seen, out);
            }
        }
    }
    let mut spots = d.spot_names();
    spots.push(vectorcraft_doc::color::swatch::REGISTRATION.into());
    let links = |key: &Node| {
        let mut art = vec![key];
        symbol_art(d, key, &mut HashSet::new(), &mut art);
        let mut links = vec![];
        for n in art {
            vectorcraft_doc::swatches::map_node_solid_paints(&mut n.clone(), &mut |_, link, _| {
                links.push(link.clone().filter(|l| spots.contains(l)));
                false
            });
        }
        links
    };
    let mut art = vec![n];
    symbol_art(d, n, &mut HashSet::new(), &mut art);
    let mut found = false;
    for n in art {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
            if let NodeKind::Blend { children, .. } = &c.kind {
                found = found
                    || children.windows(2).any(|keys| {
                        let (from, to) = (links(&keys[0]), links(&keys[1]));
                        // Keys with different numbers of paints and no spot color blend no spot color.
                        from != to && from.iter().chain(&to).any(Option::is_some)
                    });
            }
        });
    }
    found
}

/// `evaluate`, which gives the art of `n` with live objects in it expanded, run with the distorted
/// Repeaters it expands charged to [`REPEATER_LEFT`]. `Err` when they do not fit there; `n` is then
/// for [`bake_around_repeaters`], and a writer finds the Repeater in it
/// ([`holds_distorted_repeater`]) unless it is in the art of an instance that stays
/// ([`count_kept_effects`]). Nothing is charged for an `n` that has none, itself or in the art of the
/// instances it shows ([`shows_repeater_symbol`], [`reaches_repeater`]), when `evaluate` gives no
/// art, or for a Repeater that a Pathfinder effect leaves live in that art
/// ([`vectorcraft_doc::live::RepeaterCharges`]): it is charged when the art is baked. Nothing is
/// charged either for what draws nothing ([`undrawn`]), unless a blend's steps can show it
/// ([`Place`]). `n` is the object that [`bake_object`] is baking. `symbol_art`: the art of the symbol
/// of an `n` that is an instance, which is looked through in place of `n`. The steps show nothing in
/// it that is hidden or at 0% opacity there. Placed files whose Repeaters are baked already show their
/// own art where the baked art does not fit ([`crate::files_shown_unbaked`]).
fn with_repeaters_charged(
    d: &Document,
    n: &Node,
    symbol_art: Option<&Node>,
    evaluate: impl Fn() -> Option<Node>,
) -> Result<Option<Node>, RepeaterRefused> {
    // Which hidden objects count is for `undrawn` to tell.
    let written = charged_art(writes_hidden());
    let place = PLACE.with(std::cell::Cell::get);
    let omitted = !AtPlace::in_blend() && (UNWRITTEN.with(|c| c.get()) || place == Place::Undrawn);
    // A hidden `n` that is not left out is a key. A shown one in an envelope that is a key is not,
    // and the blend's steps do not show the hidden objects in it.
    let in_blend = symbol_art.is_none() && (place == Place::InBlend || (place == Place::InKey && (!n.visible || n.opacity <= 0.0)));
    let art = symbol_art.unwrap_or(n);
    if IN_REPEATER.with(|c| c.get()) || omitted {
        return Ok(evaluate());
    }
    let evaluate = || crate::live::files_that_fit(|| crate::live::shown_unbaked(Some(d), art), &evaluate, |_| true);
    if !(holds_repeater(d, art, in_blend, written) || shows_repeater_symbol(art, in_blend) || reaches_repeater(d, art, in_blend)) {
        return Ok(evaluate());
    }
    let _budget = RepeaterBudget::enter();
    let mut left = REPEATER_LEFT.with(std::cell::Cell::get).unwrap_or_default();
    let _inside = InRepeater::enter(NodeId(0));
    let made = vectorcraft_doc::live::with_distorted_repeater_work(&mut left, undrawn, in_blend, evaluate);
    if !matches!(made, Some(None)) {
        REPEATER_LEFT.with(|c| c.set(Some(left)));
    }
    if made.is_none() {
        left_clips::note_left();
    }
    made.ok_or(RepeaterRefused)
}

/// The art in which a distorted Repeater is looked for, to be charged to [`REPEATER_LEFT`]: no
/// objects at 0% opacity or opacity masks, and hidden objects when the export writes some (`hidden`,
/// [`writes_hidden`]).
fn charged_art(hidden: bool) -> WrittenArt {
    WrittenArt { hidden, clear: false, masks: false, nested: true }
}

/// While [`bake_document_placing_symbols`] bakes: does `n` show an instance of a symbol whose art
/// shows a distorted Repeater ([`Placing::repeaters`])? A Pathfinder operation takes that art in.
/// False in other bakes, which leave instances as they are ([`reaches_repeater`]). `in_blend` as in
/// [`shown_instances`].
fn shows_repeater_symbol(n: &Node, in_blend: bool) -> bool {
    PLACING.with(|p| {
        p.borrow().as_ref().is_some_and(|p| {
            let mut shows = false;
            let layers = p.layers.get();
            if let Some((_, repeaters)) = p.repeaters.iter().find(|(written, symbols)| *written == layers && !symbols.is_empty()) {
                shown_instances(n, in_blend, layers, &mut |instance, symbol| shows |= repeaters.shown_by(instance, symbol));
            }
            shows
        })
    })
}

/// In a bake that leaves symbol instances as they are: can `n` show an instance in whose art, or in that
/// of the instances in it at any depth, there is a distorted Repeater that is not hidden? A Pathfinder
/// operation, and an effect around an instance with effects of its own, take that art in. False while
/// [`bake_document_placing_symbols`] bakes ([`shows_repeater_symbol`]). A Repeater at 0% opacity counts,
/// as an instance can give it another opacity, and one in an inline graphic of type that only clips counts
/// for an instance that gives its art a paint. `in_blend` as in [`shown_instances`].
fn reaches_repeater(d: &Document, n: &Node, in_blend: bool) -> bool {
    if PLACING.with(|p| p.borrow().is_some()) {
        return false;
    }
    let layers = WrittenLayers { non_printing: true, ..WrittenLayers::default() };
    let mut names = vec![];
    shown_instances(n, in_blend, layers, &mut |instance, symbol| names.push((symbol.to_owned(), Revealed::by(instance).with_clear())));
    if names.is_empty() {
        return false;
    }
    let holds = |reached: &RepeaterSymbols| names.iter().any(|(name, revealed)| reached.holds(name, *revealed));
    let known = REACHED.with_borrow(|r| r.as_ref().filter(|r| r.is_of(d)).map(|r| holds(&r.symbols)));
    known.unwrap_or_else(|| {
        let symbols = repeater_symbols(d, layers);
        let holds = holds(&symbols);
        REACHED.with_borrow_mut(|r| {
            if let Some(r) = r {
                let source = d.symbols.iter().map(|s| (s.name.clone(), Arc::clone(&s.art))).collect();
                *r = ReachedRepeaters { source, symbols };
            }
        });
        holds
    })
}

/// The symbols that [`reaches_repeater`] looks for, kept while one bake or [`evaluating_before_raster`] runs.
#[derive(Default)]
struct ReachedRepeaters {
    /// The name and art of each symbol of the document they were looked for in. The art is held, so that no
    /// other art takes its address.
    source: Vec<(String, Arc<Node>)>,
    symbols: RepeaterSymbols,
}

impl ReachedRepeaters {
    /// Were they looked for among the symbols that `d` has now?
    fn is_of(&self, d: &Document) -> bool {
        self.source.len() == d.symbols.len()
            && self.source.iter().zip(d.symbols.iter()).all(|((name, art), s)| Arc::ptr_eq(art, &s.art) && *name == s.name)
    }
}

/// Restores what [`REACHED`] held before a bake.
struct ReachedBefore(Option<ReachedRepeaters>);

impl ReachedBefore {
    fn enter() -> Self {
        Self(REACHED.replace(Some(ReachedRepeaters::default())))
    }
}

impl Drop for ReachedBefore {
    fn drop(&mut self) {
        REACHED.set(self.0.take());
    }
}

/// What an instance with overrides can show of its symbol's art that the symbol does not draw.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Revealed {
    /// Objects at 0% opacity, and what is in them.
    clear: bool,
    /// The inline graphics of type in a clipping path that only clips.
    clips: bool,
}

impl Revealed {
    const ALL: Self = Self { clear: true, clips: true };

    /// What `instance` can show: one that changes the opacity of objects in its art shows those at 0%, and
    /// one that gives them a paint can paint type that only clips.
    fn by(instance: &Node) -> Self {
        let clear = instance.extras().symbol_overrides.iter().any(|o| o.opacity.is_some());
        Self { clear, clips: symbol_overrides::gives_paint(instance) }
    }

    /// This and objects at 0% opacity.
    fn with_clear(self) -> Self {
        Self { clear: true, ..self }
    }

    /// This and `other`.
    fn and(self, other: Self) -> Self {
        Self { clear: self.clear || other.clear, clips: self.clips || other.clips }
    }

    /// The place of the symbols for it in [`RepeaterSymbols::with`].
    fn place(self) -> usize {
        usize::from(self.clear) + 2 * usize::from(self.clips)
    }
}

/// The symbols whose art shows a distorted Repeater, directly or through the instances in it
/// ([`repeater_symbols`]).
#[derive(Default)]
struct RepeaterSymbols {
    /// Those for each [`Revealed`], at [`Revealed::place`].
    with: [HashSet<String>; 4],
}

impl RepeaterSymbols {
    fn is_empty(&self) -> bool {
        self.with.iter().all(HashSet::is_empty)
    }

    /// Does the art of `symbol` show a distorted Repeater when `revealed` shows too?
    fn holds(&self, symbol: &str, revealed: Revealed) -> bool {
        self.with.get(revealed.place()).is_some_and(|names| names.contains(symbol))
    }

    /// Can `instance`, which is one of `symbol`, show a distorted Repeater?
    fn shown_by(&self, instance: &Node, symbol: &str) -> bool {
        self.holds(symbol, Revealed::by(instance))
    }
}

/// Calls `found` with `n` and its symbol, when it is an instance, with `n` and each symbol that it shows
/// inline, when it is type, and with those of each instance and type in it that is not at 0% opacity and
/// that an export of `layers` writes, a hidden one included. What the art of those symbols shows is left
/// out, and so are the inline graphics of type in a clipping path that only clips. `in_blend`: `n` is in a
/// blend, whose steps can show members that are hidden or at 0% opacity and paint type that only clips.
fn shown_instances(n: &Node, in_blend: bool, layers: WrittenLayers, found: &mut dyn FnMut(&Node, &str)) {
    instances_in(n, in_blend, Revealed::default(), layers, found);
}

/// [`shown_instances`], and those that `revealed` tells.
fn instances_in(n: &Node, in_blend: bool, revealed: Revealed, layers: WrittenLayers, found: &mut dyn FnMut(&Node, &str)) {
    instances_drawn(n, (in_blend, false), revealed, layers, found);
}

/// [`instances_in`] for `n`, which with `only_clips` is in a clipping path that only clips.
fn instances_drawn(n: &Node, (in_blend, only_clips): (bool, bool), revealed: Revealed, layers: WrittenLayers, found: &mut dyn FnMut(&Node, &str)) {
    if n.opacity <= 0.0 && !in_blend && !revealed.clear {
        return;
    }
    if !only_clips {
        graphics::inline_symbols(n).for_each(|symbol| found(n, symbol));
    }
    let blend = shows_hidden_members(n, in_blend);
    let members = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => return found(n, symbol),
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map_or(&[][..], Vec::as_slice),
    };
    // The steps of a blend can take the paint of the other key's type.
    let clip = if blend || revealed.clips { None } else { n.unpainted_clip_index() };
    for (at, c) in members.iter().enumerate().filter(|(_, c)| blend || !layers.leave_out(c)) {
        instances_drawn(c, (blend, only_clips || clip == Some(at)), revealed, layers, found);
    }
}

/// The objects generated by distorted Repeaters or a blend do not fit in [`REPEATER_LEFT`].
pub(crate) struct RepeaterRefused;

/// Leaves nothing in [`REPEATER_LEFT`] until it is dropped, so that every distorted Repeater in an
/// object with one that does not fit ([`RepeaterRefused`]) stays live.
struct NoRepeaters(Option<usize>);

impl NoRepeaters {
    fn enter() -> Self {
        Self(REPEATER_LEFT.with(|c| c.replace(Some(0))))
    }
}

impl Drop for NoRepeaters {
    fn drop(&mut self) {
        REPEATER_LEFT.with(|c| c.set(self.0));
    }
}

/// `f` run for an object one level deeper ([`LEVEL`]) than the one being baked.
fn one_deeper<T>(f: impl FnOnce() -> T) -> T {
    LEVEL.with(|c| c.set(c.get() + 1));
    let out = f();
    LEVEL.with(|c| c.set(c.get().saturating_sub(1)));
    out
}

/// Whether a clipping path is being baked on this thread ([`CLIPPING_PATH`]).
pub(crate) fn baking_clipping_path() -> bool {
    CLIPPING_PATH.with(|c| c.get())
}

/// `f` run with [`CLIPPING_PATH`] set to `clipping`.
pub(crate) fn with_clipping_path<T>(clipping: bool, f: impl FnOnce() -> T) -> T {
    let around = CLIPPING_PATH.with(|c| c.replace(clipping));
    let out = f();
    CLIPPING_PATH.with(|c| c.set(around));
    out
}

/// `f`, which bakes `clip`, the clipping path of a clip group, run with [`CLIPPING_PATH`] set and with
/// [`PAINTED_CLIP`] for `clip`. In a clipping path, the clip group only clips, and so does `clip`.
fn with_clip_of_group<T>(clip: &Node, f: impl FnOnce() -> T) -> T {
    let paints = !baking_clipping_path() && clip.paints_as_clip();
    let around = PAINTED_CLIP.replace(paints);
    let out = with_clipping_path(true, f);
    PAINTED_CLIP.set(around);
    out
}

/// Is the art being baked in a clipping path that only clips?
fn only_clips() -> bool {
    baking_clipping_path() && !PAINTED_CLIP.get()
}

/// The symbols whose instances [`bake_document_placing_symbols`] replaces by their placed art, and
/// how that art is placed through 9-slice guides.
struct Placing {
    /// The names of the symbols whose art draws something that baking changes, directly or through
    /// the instances of other such symbols in it ([`drawn_symbols`]).
    symbols: HashSet<String>,
    /// The names of the symbols whose art shows a distorted Repeater, directly or through the
    /// instances of other such symbols in it ([`repeater_symbols`]), for each value that
    /// [`Self::layers`] takes.
    repeaters: Vec<(WrittenLayers, RepeaterSymbols)>,
    /// The ids of the objects in the art of the document's symbols ([`own_piece_ids`]).
    symbol_ids: HashSet<NodeId>,
    /// Whether 9-slice cells are clipped ([`Document::place_symbol_art`]) or not
    /// ([`Document::place_symbol_art_unclipped`]).
    clip_slices: bool,
    /// Most objects the baked art of all placed instances may hold together:
    /// [`vectorcraft_doc::MAX_SYMBOL_NODES`] for an export.
    most_nodes: u64,
    /// What the export writes in the top-level layer being baked: which hidden layers and layers that
    /// do not print, and whether the art of masks and tiles.
    layers: std::cell::Cell<WrittenLayers>,
    /// The art of the opacity masks baked so far ([`baked_mask_art`]).
    masks: std::cell::RefCell<HashMap<MaskKey, BakedMask>>,
    /// The symbols made for the inline graphics of type so far ([`graphics::bake_inline_graphics`]).
    graphics: std::cell::RefCell<graphics::Baked>,
    /// Whether each source moves together under inline placement, by address. Keeps the art alive so its address stays unique.
    inline_moves: std::cell::RefCell<HashMap<usize, (Arc<Node>, bool)>>,
    /// Names reserved by symbol definitions, instances, and inline graphics, plus names used for generated symbols.
    symbol_names: std::cell::RefCell<HashSet<String>>,
    /// The objects in the art of each symbol made for an inline graphic, by its name, those of the graphics
    /// in it included.
    graphic_objects: std::cell::RefCell<HashMap<String, u64>>,
    /// Whether the art of each opacity mask looked at so far is baked ([`Placing::bakes_mask`]), by the
    /// address of the art. The art is kept so that its address stays its own.
    live_masks: std::cell::RefCell<HashMap<usize, (Arc<Node>, bool)>>,
    /// Whether the tiles of patterns are being baked. An export that leaves masks out has no art of theirs.
    in_tiles: std::cell::Cell<bool>,
    /// The clip groups in symbols, patterns and masks that are elements of a knockout group
    /// ([`definition_clip_elements`]).
    clip_elements: OnceCell<HashSet<NodeId>>,
}

thread_local! {
    /// Whether [`without_slice_clips`] runs.
    static UNCLIPPED_SLICES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Are the 9-slice cells of symbol instances placed clipped? They are, except while
/// [`bake_document_placing_symbols`] bakes for a writer that does not clip, and while such a writer
/// writes the document ([`without_slice_clips`]).
pub(crate) fn clips_slices() -> bool {
    PLACING.with(|p| p.borrow().as_ref().map_or_else(|| !UNCLIPPED_SLICES.get(), |p| p.clip_slices))
}

/// `f` run for a writer that does not clip: the symbol instances in live art such as an envelope, in
/// placed documents and in the inline graphics of type are placed through their 9-slice guides without
/// clipped cells ([`Document::place_symbol_art_unclipped`]), as the writer places other instances.
pub fn without_slice_clips<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNCLIPPED_SLICES.set(self.0);
        }
    }
    let _restore = Restore(UNCLIPPED_SLICES.replace(true));
    f()
}

/// The art of an opacity mask, and what baking it depends on.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MaskKey {
    /// The address of the art.
    art: usize,
    /// How many symbol instances deep it is baked ([`INSTANCE_DEPTH`]).
    instances: usize,
    /// Whether that is in the copies of a distorted Repeater ([`IN_REPEATER`]).
    in_repeater: bool,
    /// Whether the distorted Repeaters in it stay live ([`NoRepeaters`]).
    no_repeaters: bool,
    /// Whether it is in an object that draws nothing ([`Place::Undrawn`]), where its Repeaters are not
    /// charged.
    undrawn: bool,
    /// Whether the groups in it that lose their effects count ([`group_effects_left_out`]).
    shows: Shows,
    /// What the export writes in the layer it is in ([`Placing::layers`]), which decides whether its
    /// objects count as written or omitted art ([`made::Counts`]).
    layers: Option<WrittenLayers>,
    /// Whether it is in the art of an opacity mask that the export leaves out ([`UnwrittenMask`]), whose
    /// objects count as omitted art.
    unwritten_mask: bool,
}

impl MaskKey {
    /// `art` where it is baked now.
    fn here(art: &Arc<Node>) -> Self {
        Self {
            art: Arc::as_ptr(art) as usize,
            instances: INSTANCE_DEPTH.get(),
            in_repeater: IN_REPEATER.get(),
            no_repeaters: REPEATER_LEFT.get() == Some(0),
            undrawn: PLACE.get() == Place::Undrawn,
            shows: SHOWS.get(),
            layers: PLACING.with(|p| p.borrow().as_ref().map(|p| p.layers.get())),
            unwritten_mask: IN_UNWRITTEN_MASK.get(),
        }
    }
}

/// The art of an opacity mask that [`baked_mask_art`] baked, for the other objects with that mask.
struct BakedMask {
    /// The art before it was baked, kept so that its address stays its own.
    _source: Arc<Node>,
    /// The art baked, `None` when baking leaves it as it is.
    art: Option<Arc<Node>>,
    /// How deep the art was baked ([`LEVEL`]).
    level: usize,
    /// The objects placed for the symbol instances in it ([`PLACED_NODES`]).
    placed: u64,
    /// The objects of the symbol art baked for the instances inside other instances' art
    /// ([`NESTED_NODES`]).
    nested: u64,
    /// What its distorted Repeaters generated ([`REPEATER_LEFT`]).
    generated: usize,
    /// The objects that its effects added.
    made: made::Counts,
    /// The groups in it that lost their effects ([`group_effects_left_out`]).
    effects_lost: u64,
    /// The live objects in it that were left as they are ([`art_left_out`]).
    art_lost: u64,
}

/// Forgets the art of the opacity masks and inline graphics baked so far until it is dropped, for a
/// bake that can be discarded or that leaves copies out: that art is not for the objects after it.
struct FreshMasks(HashMap<MaskKey, BakedMask>, graphics::Baked);

impl FreshMasks {
    fn enter() -> Self {
        let (masks, graphics) = Self::replace(HashMap::new(), graphics::Baked::new());
        Self(masks, graphics)
    }

    fn replace(masks: HashMap<MaskKey, BakedMask>, graphics: graphics::Baked) -> (HashMap<MaskKey, BakedMask>, graphics::Baked) {
        PLACING.with(|p| p.borrow().as_ref().map(|p| (p.masks.replace(masks), p.graphics.replace(graphics)))).unwrap_or_default()
    }
}

impl Drop for FreshMasks {
    fn drop(&mut self) {
        Self::replace(std::mem::take(&mut self.0), std::mem::take(&mut self.1));
    }
}

/// The counts of the limits before art is baked that more objects can use.
struct Before {
    placed: u64,
    nested: u64,
    left_out: u64,
    left: usize,
    effects_lost: u64,
    art_lost: u64,
    made: made::Counts,
}

impl Before {
    fn now() -> Self {
        Self {
            placed: PLACED_NODES.get(),
            nested: NESTED_NODES.get(),
            left_out: LEFT_OUT.get(),
            left: REPEATER_LEFT.get().unwrap_or_default(),
            effects_lost: GROUP_EFFECTS_LOST.get(),
            art_lost: ART_LOST.get(),
            made: made::Counts::now(),
        }
    }

    /// `art`, which baking has made of `source` since, with what it took from the limits. `None` when
    /// something in it was left out, or a limit refused the art around it.
    fn baked(self, source: &Arc<Node>, art: Option<Arc<Node>>) -> Option<BakedMask> {
        (LEFT_OUT.get() == self.left_out && !made::instance_refused()).then(|| BakedMask {
            _source: source.clone(),
            art,
            level: LEVEL.get(),
            placed: PLACED_NODES.get().saturating_sub(self.placed),
            nested: NESTED_NODES.get().saturating_sub(self.nested),
            generated: self.left.saturating_sub(REPEATER_LEFT.get().unwrap_or_default()),
            made: self.made.gained(),
            effects_lost: GROUP_EFFECTS_LOST.get().saturating_sub(self.effects_lost),
            art_lost: ART_LOST.get().saturating_sub(self.art_lost),
        })
    }
}

/// The layers and objects an exporter writes besides the shown, printing ones, and whether it writes
/// the art of masks and tiles ([`bake_document_placing_symbols`]). Template layers are never written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WrittenLayers {
    /// Hidden layers (written turned off, as PDF layers and DXF write them).
    pub hidden: bool,
    /// Layers that do not print.
    pub non_printing: bool,
    /// Hidden objects other than layers (written hidden, as SVG writes them when it keeps hidden
    /// layers).
    pub hidden_objects: bool,
    /// The art of opacity masks, whose live effects are baked then. An export that leaves masks out
    /// does not spend what distorted Repeaters may generate on them, and those in the placed files that
    /// only masks show take what the other art leaves. The symbol instances in masks are placed either
    /// way. Without masks, what they generate counts apart from the other art ([`UnwrittenMask`]).
    pub masks: bool,
    /// The art of pattern tiles, baked then for the patterns that the written art uses.
    pub tiles: bool,
}

impl WrittenLayers {
    /// Does an export of these leave `n` and everything in it out? A template layer, and a hidden
    /// object other than a layer, a hidden layer or a layer that does not print when they do not
    /// include it.
    fn leave_out(self, n: &Node) -> bool {
        match n.kind {
            NodeKind::Layer { template, printable, .. } => template || !(printable || self.non_printing) || !(n.visible || self.hidden),
            _ => !(n.visible || self.hidden_objects),
        }
    }

    /// These and what `other` has.
    fn and_what(self, other: Self) -> Self {
        Self {
            hidden: self.hidden || other.hidden,
            non_printing: self.non_printing || other.non_printing,
            hidden_objects: self.hidden_objects || other.hidden_objects,
            masks: self.masks || other.masks,
            tiles: self.tiles || other.tiles,
        }
    }

    /// Are some hidden layers or other hidden objects among them?
    fn with_hidden(self) -> bool {
        self.hidden || self.hidden_objects
    }
}

/// [`WrittenLayers::leave_out`] of the export for which [`bake_document_placing_symbols`] bakes. `None`
/// outside it.
fn left_out(n: &Node) -> Option<bool> {
    PLACING.with(|p| p.borrow().as_ref().map(|p| p.layers.get().leave_out(n)))
}

/// What the export writes of the top-level layer that baking is in. `None` in a bake that places no symbols.
fn written_layers() -> Option<WrittenLayers> {
    PLACING.with_borrow(|p| p.as_ref().map(|p| p.layers.get()))
}

/// Does the export leave `n` and everything in it out ([`left_out`])? A hidden object in a blend does
/// not count ([`IN_BLEND`]): the export writes the blend's steps, which can show it.
fn unwritten(n: &Node) -> bool {
    left_out(n) == Some(true) && (matches!(n.kind, NodeKind::Layer { .. }) || !IN_BLEND.get())
}

/// Does the export write some hidden layers or other hidden objects ([`WrittenLayers`])? False in a bake
/// that places no symbols.
fn writes_hidden() -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| p.layers.get().with_hidden()))
}

/// Does the export write opacity masks ([`WrittenLayers::masks`])? False in a bake that places no symbols.
fn writes_masks() -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| p.layers.get().masks))
}

/// Does `n` draw nothing outside a blend, so that a bake leaves it and everything in it out of what
/// distorted Repeaters may generate? An object at 0% opacity and what the export does not write
/// ([`left_out`]). A bake that places no symbols does not know what its caller writes, so it leaves
/// out all hidden objects and layers: they take nothing from the shown art.
fn undrawn(n: &Node) -> bool {
    left_out(n).unwrap_or(!n.visible) || n.opacity <= 0.0
}

/// Can `baked`, the baked art of a placed instance, take the instance's place [`LEVEL`] deep,
/// when the art placed for the export so far holds `spent` objects and the art baked for
/// instances left as they are holds `dropped` ([`DROPPED_NODES`])? `Some` with the
/// objects placed then, when its objects (opacity masks' art included) fit with those within
/// [`Placing::most_nodes`] and nothing in it, the symbols and patterns it uses included, draws
/// deeper than [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`].
fn placed_fits(d: &Document, baked: &Node, spent: u64, dropped: u64) -> Option<u64> {
    PLACING.with(|p| {
        let p = p.borrow();
        let p = p.as_ref()?;
        let spent = spent.saturating_add(p.objects_in(baked));
        let fits = draws_within_depth(d, baked) && spent.saturating_add(dropped) <= p.most_nodes;
        if !fits {
            note_left_out();
        }
        fits.then_some(spent)
    })
}

/// May the instances placed for one export hold `total` objects ([`Placing::most_nodes`])?
fn placed_have_room(total: u64) -> bool {
    PLACING.with_borrow(|p| p.as_ref().is_some_and(|p| total <= p.most_nodes))
}

/// Count a symbol instance that stays as it is because the objects of its baked art have no room
/// ([`LEFT_OUT`]), and one that shows for the export's warning too ([`art_left_out`]).
fn count_left_out_instance() {
    note_left_out();
    count_left_out_art();
}

/// Count the object being baked for the export's warning ([`art_left_out`]) when it shows and the export
/// writes it.
pub(crate) fn count_left_out_art() {
    if SHOWS.get() != Shows::Hidden && !UNWRITTEN.get() {
        ART_LOST.set(ART_LOST.get() + 1);
    }
}

/// Checks whether `baked` at [`LEVEL`] fits within [`MAX_DRAWN_DEPTH`], including the art its
/// symbols and patterns draw.
fn draws_within_depth(d: &Document, baked: &Node) -> bool {
    DRAWN_HEIGHTS.with_borrow(|heights| heights.get_or_init(|| DrawnHeights::of(d)).deepest(baked, LEVEL.get()) <= MAX_DRAWN_DEPTH)
}

/// Counts one more instance, or a blend whose steps draw too deep, in [`LEFT_OUT`].
fn note_left_out() {
    left_clips::note_left();
    count_left_out();
}

/// Counts one more omission in [`LEFT_OUT`].
fn count_left_out() {
    LEFT_OUT.set(LEFT_OUT.get().wrapping_add(1));
}

/// The names of the symbols of `d` whose art needs baking ([`needs_bake`], and when the export of
/// `layers` writes masks, in the art of the enabled opacity masks it writes too), and of those whose
/// art holds an instance of one of them at any depth, in the art of enabled opacity masks too.
fn drawn_symbols(d: &Document, layers: WrittenLayers) -> HashSet<String> {
    // Objects can share a mask, also inside one they share: the art of each is looked into once.
    type Seen = HashSet<*const Node>;
    /// `shown`: `n` is drawn also when it is hidden, as the root of a symbol's or mask's art and what
    /// the steps of a blend (`in_blend`) can show are.
    fn live_mask(n: &Node, shown: bool, in_blend: bool, layers: WrittenLayers, seen: &mut Seen) -> bool {
        if !shown && layers.leave_out(n) {
            return false;
        }
        let mask = n.extras().mask.as_ref().filter(|m| !m.disabled && seen.insert(Arc::as_ptr(&m.art)));
        if mask.is_some_and(|m| needs_bake(&m.art) || live_mask(&m.art, true, false, layers, seen)) {
            return true;
        }
        let in_blend = in_blend || shows_hidden_members(n, false);
        n.children().is_some_and(|ch| ch.iter().any(|c| live_mask(c, in_blend, in_blend, layers, seen)))
    }
    fn used(n: &Node, names: &mut Vec<String>, seen: &mut Seen) {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            names.push(symbol.clone());
        }
        names.extend(graphics::inline_symbols(n).map(str::to_owned));
        if let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled && seen.insert(Arc::as_ptr(&m.art))) {
            used(&m.art, names, seen);
        }
        for c in n.children().into_iter().flatten() {
            used(c, names, seen);
        }
    }
    let live = |art: &Node| needs_bake(art) || (layers.masks && live_mask(art, true, false, layers, &mut Seen::new()));
    symbols_drawing(d, live, |art, names| used(art, names, &mut Seen::new()))
}

/// The names of the symbols of `d` whose art shows a distorted Repeater
/// ([`holds_distorted_repeater`]), and of those whose art shows an instance of one of them at any
/// depth. Hidden ones count when an export of `layers` writes them.
fn repeater_symbols(d: &Document, layers: WrittenLayers) -> RepeaterSymbols {
    let mut symbols = RepeaterSymbols::default();
    let [clear, clips] = [Revealed { clear: true, clips: false }, Revealed { clear: false, clips: true }];
    // Each after those that show more than it.
    for revealed in [Revealed::ALL, clear, clips, Revealed::default()] {
        let written = WrittenArt { clear: revealed.clear, ..charged_art(layers.with_hidden()) };
        let shows = |art: &Node| {
            let mut shows = holds_distorted_repeater(d, art, written);
            // The symbols for `revealed` itself are not found yet, so only the instances that show more count.
            if !shows && !symbols.is_empty() {
                let mut found = |instance: &Node, symbol: &str| shows |= symbols.holds(symbol, revealed.and(Revealed::by(instance)));
                instances_in(art, false, revealed, layers, &mut found);
            }
            shows
        };
        let names =
            symbols_drawing(d, shows, |art, names| instances_in(art, false, revealed, layers, &mut |_, symbol| names.push(symbol.to_owned())));
        // The first ones hold all the others.
        if revealed == Revealed::ALL && names.is_empty() {
            break;
        }
        if let Some(place) = symbols.with.get_mut(revealed.place()) {
            *place = names;
        }
    }
    symbols
}

/// The placed files that `layers` of `d` show, a file after those placed in it, each with the
/// deepest level ([`LEVEL`]) at which its art takes the place of a placed document: also in the art of
/// symbols, as their instances and the inline graphics in type show it, and in the art of the brushes that
/// strokes draw with. What an export of `written` does not write is left out, and hidden objects where that is
/// `None` (a bake that places no symbols), except in a blend. Placed documents used as clipping geometry are
/// left out. `clear`: also those at 0% opacity ([`undrawn`]), those of strokes that draw nothing, those among
/// the original shapes of a Shaper group, those in a Repeater that makes no copies, those among the sources of a
/// Template Repeater that no area draws, those only in pattern tiles nested too deep to draw
/// ([`vectorcraft_doc::pattern::MAX_TILE_DEPTH`]), and placements with an empty frame. A place in such a tile
/// counts for the level only of a file without any other place. `masks`: also those in enabled opacity masks,
/// including a clipped Repeater's boundary and the parts a clipping path paints. `tiles`: also those in the
/// tiles of the patterns that the art paints with. `brushes` reads the brushes.
fn shown_files<'a>(
    d: &Document,
    layers: impl IntoIterator<Item = &'a Arc<Node>>,
    written: Option<WrittenLayers>,
    clear: bool,
    masks: bool,
    tiles: bool,
    brushes: &vectorcraft_brush::BrushLookup,
) -> Vec<(String, usize)> {
    /// A symbol, with the paths of the objects in its art that an instance gives an opacity
    /// ([`symbol_overrides::SymbolOverride::path`]), and whether that hides them. Without them where
    /// objects at 0% opacity count too.
    type ShownSymbol = (String, Vec<(Vec<u32>, bool)>);
    /// The key of the placed file that a brush is from, `None` for one of the document, and its name.
    type ShownBrush = (Option<Arc<str>>, String);
    /// The layers, or the art of a symbol, pattern, brush or placed file.
    struct Part {
        /// The key of a placed file.
        file: Option<String>,
        /// Whether the art is that of a pattern's tile.
        tile: bool,
        /// The symbols, patterns, brushes and files that the art shows, as places in [`Files::parts`], with how
        /// many levels below the art's own root theirs starts.
        shows: Vec<(usize, usize)>,
    }
    struct Files<'a> {
        doc: &'a Document,
        written: Option<WrittenLayers>,
        clear: bool,
        masks: bool,
        tiles: bool,
        lookup: &'a vectorcraft_brush::BrushLookup,
        symbol_art: HashMap<&'a str, &'a Arc<Node>>,
        /// The sizes of the inline graphics in type, each symbol measured once.
        inline_bounds: vectorcraft_doc::InlineBounds<'a>,
        /// Where the symbols, patterns, brushes and files found are in `parts`.
        symbols: HashMap<ShownSymbol, usize>,
        patterns: HashMap<String, usize>,
        brushes: HashMap<ShownBrush, usize>,
        files: HashMap<String, usize>,
        parts: Vec<Part>,
        /// The art that is not looked through yet, with the part it is in: `None` for a placed file, whose
        /// art may be a copy that is made when its turn comes. Symbols can show one another in type
        /// however deep, so each part is looked through on its own.
        left: Vec<(usize, Option<Arc<Node>>)>,
    }
    impl Files<'_> {
        /// A new part to be looked through: the art of the placed file `file`, else `art`.
        fn part(&mut self, file: Option<String>, art: Option<Arc<Node>>) -> usize {
            let at = self.parts.len();
            self.parts.push(Part { file, tile: false, shows: vec![] });
            self.left.push((at, art));
            at
        }

        /// The places in `parts`, each after those it shows other than tiles. With `tiles` it is after the tiles
        /// too, unless the art in one of them shows it again.
        fn order(&self, tiles: bool) -> Vec<usize> {
            let (mut order, mut seen) = (vec![], HashSet::new());
            for first in 0..self.parts.len() {
                if !seen.insert(first) {
                    continue;
                }
                // The parts from that one to the one being looked at, with how many of those it shows are done.
                let mut around = vec![(first, 0)];
                while let Some((at, done)) = around.last_mut() {
                    let at = *at;
                    if let Some(&(shown, _)) = self.parts.get(at).and_then(|part| part.shows.get(*done)) {
                        *done += 1;
                        if (tiles || !self.parts[shown].tile) && seen.insert(shown) {
                            around.push((shown, 0));
                        }
                    } else {
                        order.push(at);
                        around.pop();
                    }
                }
            }
            order
        }

        /// How deep the root of each of `parts` starts at its deepest place in no more than `tiles` tiles, one
        /// inside another, or in any number of them. `None` for a part without such a place.
        fn starts(&self, tiles: Option<u32>) -> Vec<Option<usize>> {
            let order = self.order(tiles.is_none());
            let nowhere: Vec<Option<usize>> = vec![None; self.parts.len()];
            let (mut deepest, mut starts) = (nowhere.clone(), nowhere.clone());
            starts[0] = Some(0);
            // The parts in so many tiles, those in fewer first.
            for _ in 0..=tiles.unwrap_or(0) {
                let mut deeper = nowhere.clone();
                // Each part is worked out before those it shows.
                for &at in order.iter().rev() {
                    let Some(start) = starts[at] else { continue };
                    deepest[at] = deepest[at].max(Some(start));
                    for &(shown, below) in &self.parts[at].shows {
                        let places = if tiles.is_some() && self.parts[shown].tile { &mut deeper } else { &mut starts };
                        places[shown] = places[shown].max(Some(start + below));
                    }
                }
                starts = deeper;
            }
            deepest
        }

        fn shows(&mut self, part: usize, shown: usize, below: usize) {
            if let Some(part) = self.parts.get_mut(part) {
                part.shows.push((shown, below));
            }
        }

        /// `part` shows the art of the symbol named `symbol`, as an instance with `overrides` that is
        /// `level` deep in it does.
        fn symbol(&mut self, symbol: &str, overrides: &[symbol_overrides::SymbolOverride], part: usize, level: usize) {
            let hides = overrides.iter().filter(|_| !self.clear).filter_map(|o| Some((o.path.clone(), o.opacity? <= 0.0))).collect();
            let key: ShownSymbol = (symbol.to_owned(), hides);
            let shown = if let Some(&shown) = self.symbols.get(&key) {
                shown
            } else {
                let Some(art) = self.symbol_art.get(symbol) else { return };
                let mut art = symbol_overrides::root_shown(art);
                if !key.1.is_empty() {
                    symbol_overrides::apply(Arc::make_mut(&mut art), overrides);
                }
                let shown = self.part(None, Some(art));
                self.symbols.insert(key, shown);
                shown
            };
            self.shows(part, shown, level);
        }

        /// `part` shows the tiles of the patterns that `n`, `level` deep in it, paints with.
        fn add_tiles(&mut self, n: &Node, in_blend: bool, part: usize, level: usize) {
            if !self.tiles {
                return;
            }
            for paint in drawn_paints(n, in_blend, self.clear) {
                if let Paint::Pattern { pattern, .. } = paint {
                    self.pattern(pattern, part, level);
                }
            }
        }

        fn pattern(&mut self, name: &str, part: usize, level: usize) {
            let shown = if let Some(&shown) = self.patterns.get(name) {
                shown
            } else {
                let Some(pattern) = self.doc.pattern(name) else { return };
                let shown = self.parts.len();
                self.parts.push(Part { file: None, tile: true, shows: vec![] });
                self.left.extend(pattern.art.iter().map(|art| (shown, Some(art.clone()))));
                self.patterns.insert(name.to_owned(), shown);
                shown
            };
            self.shows(part, shown, level);
        }

        /// `part` shows the art of the brushes that the strokes of `n`, `level` deep in it, draw with. The copies
        /// along a stroke are in a group in the place of `n`.
        fn add_brushes(&mut self, n: &Node, in_blend: bool, part: usize, level: usize) {
            // The steps of a blend can show hidden strokes.
            let any = self.clear || in_blend || shows_hidden_members(n, in_blend);
            let draws = |s: &&StrokeLayer| any || s.visible && s.opacity > 0.0 && s.width > 0.0 && !s.paint.is_none();
            for stroke in vectorcraft_doc::placed_document::brushed_strokes(n).filter(draws) {
                let Some(name) = &stroke.brush else { continue };
                let key: ShownBrush = (stroke.brush_placement.clone(), name.clone());
                let shown = if let Some(&shown) = self.brushes.get(&key) {
                    shown
                } else {
                    let Some(brush) = self.lookup.stroke(self.doc, stroke) else { continue };
                    let shown = self.parts.len();
                    self.parts.push(Part { file: None, tile: false, shows: vec![] });
                    // A brush draws its art also when the root of that art is hidden.
                    self.left.extend(brush.art().into_iter().map(|art| (shown, Some(symbol_overrides::root_shown(&Arc::new(art.clone()))))));
                    self.brushes.insert(key, shown);
                    shown
                };
                self.shows(part, shown, level + 1);
            }
        }

        fn leaves_out(&self, n: &Node, in_blend: bool) -> bool {
            let left_out = self.written.map_or(!n.visible, |written| written.leave_out(n));
            (left_out || !self.clear && n.opacity <= 0.0) && !in_blend
                || n.is_template()
                || !self.clear
                    && match &n.kind {
                        NodeKind::PlacedDocument(p) => has_empty_frame(self.doc, p),
                        NodeKind::Repeat(r) => r.instances(Some(self.doc)) == 0,
                        _ => false,
                    }
        }

        fn add_mask(&mut self, n: &Node, part: usize, level: usize) {
            if let Some(mask) = n.extras().mask.as_ref().filter(|m| self.masks && !m.disabled) {
                self.add(&mask.drawn_art(), false, part, level + 1);
            }
        }

        /// Look through the masks, the pattern tiles and the brush art of a painted part and the members of any
        /// group of paint pieces.
        fn add_clip_part(&mut self, n: &Node, part: usize, level: usize) {
            if self.leaves_out(n, false) {
                return;
            }
            self.add_mask(n, part, level);
            self.add_tiles(n, false, part, level);
            self.add_brushes(n, false, part, level);
            if let NodeKind::Group { children, clip: false } = &n.kind {
                for child in children {
                    self.add_clip_part(child, part, level + 1);
                }
            }
        }

        /// Looks through `n`, `level` deep in the art of `part`.
        fn add(&mut self, n: &Node, in_blend: bool, part: usize, level: usize) {
            if self.leaves_out(n, in_blend) {
                return;
            }
            self.add_mask(n, part, level);
            self.add_tiles(n, in_blend, part, level);
            self.add_brushes(n, in_blend, part, level);
            let members: Cow<[Arc<Node>]> = match &n.kind {
                NodeKind::PlacedDocument(p) => {
                    let file = if let Some(&file) = self.files.get(&p.key) {
                        file
                    } else {
                        let file = self.part(Some(p.key.clone()), None);
                        self.files.insert(p.key.clone(), file);
                        file
                    };
                    // The art takes the place of the placed document.
                    return self.shows(part, file, level - 1);
                }
                NodeKind::SymbolInstance { symbol, .. } => return self.symbol(symbol, &n.extras().symbol_overrides, part, level),
                NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => {
                    // The graphics that the layout places, each an instance in the group of the outlined
                    // type. How many of them deep in one another draw depends on the writer.
                    let t = self.inline_bounds.resolve(t);
                    for graphic in vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).inlines {
                        if let Some(art) = t.runs.get(graphic.run).and_then(|r| r.inline.as_ref()) {
                            self.symbol(&art.symbol, &[], part, level + 1);
                        }
                    }
                    return;
                }
                NodeKind::Repeat(r) => {
                    if self.masks
                        && let Some(boundary) = clipping_boundary(r)
                        && !self.leaves_out(boundary, false)
                    {
                        self.add_mask(boundary, part, level + 1);
                    }
                    if self.clear { Cow::Borrowed(r.repeated()) } else { r.drawn_art(Some(self.doc)) }
                }
                _ => Cow::Borrowed(n.children().map_or(&[][..], Vec::as_slice)),
            };
            // A live object draws its members in groups of its own.
            let live = matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
            let inside = level + if live { 3 } else { 1 };
            let blend = shows_hidden_members(n, in_blend);
            let clip_at = n.clipping_path_index();
            if let Some(clip) = clip_at.and_then(|at| members.get(at)) {
                let paint = clip.clip_paint();
                for painted in [paint.background, paint.fill, paint.stroke].iter().flatten() {
                    self.add_clip_part(painted, part, inside);
                }
            }
            // The original shapes that a Shaper group keeps at 0% opacity do not draw, and the steps of a
            // blend do not show them either.
            let undrawn = clip_at.or_else(|| (!self.clear && n.extras().shaper.is_some()).then_some(0));
            for (_, c) in members.iter().enumerate().filter(|(i, _)| Some(*i) != undrawn) {
                self.add(c, blend, part, inside);
            }
        }
    }
    let mut files = Files {
        doc: d,
        written,
        clear,
        masks,
        tiles,
        lookup: brushes,
        symbol_art: HashMap::new(),
        inline_bounds: d.inline_bounds(),
        symbols: HashMap::new(),
        patterns: HashMap::new(),
        brushes: HashMap::new(),
        files: HashMap::new(),
        parts: vec![Part { file: None, tile: false, shows: vec![] }],
        left: vec![],
    };
    // The first of two of one name is the one drawn.
    for s in &d.symbols {
        files.symbol_art.entry(&s.name).or_insert(&s.art);
    }
    // The layers are the first part.
    for l in layers {
        files.add(l, false, 0, 1);
    }
    while let Some((at, art)) = files.left.pop() {
        let art = art.or_else(|| d.placed_file_art(files.parts[at].file.as_ref()?).map(Arc::new));
        match art {
            Some(art) => files.add(&art, false, at, 1),
            // The file has no art, so it is not one to bake.
            None => files.parts[at].file = None,
        }
    }
    let drawn = files.starts(Some(vectorcraft_doc::pattern::MAX_TILE_DEPTH));
    let any = clear.then(|| files.starts(None));
    let start = |at: usize| drawn[at].or_else(|| any.as_ref().and_then(|any| any[at]));
    files.order(true).into_iter().filter_map(|at| Some((files.parts[at].file.clone()?, start(at)? + 1))).collect()
}

/// What [`PlacedFiles::bake`] bakes of the files it gets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FilePass {
    /// Those whose art shows a distorted Repeater.
    Repeaters,
    /// Those with anything to bake. `shown`: the files draw, so one that is left as it is counts for the
    /// export's warning.
    Effects { shown: bool },
}

impl FilePass {
    /// Is a file with the art `art` one to bake?
    fn bakes(self, d: &Document, art: &Node) -> bool {
        match self {
            Self::Repeaters => {
                let written = WrittenArt { hidden: writes_hidden(), masks: false, ..Default::default() };
                holds_repeater(d, art, false, written) || shows_repeater_symbol(art, false)
            }
            Self::Effects { .. } => needs_bake(art) || holds_export_art(art),
        }
    }
}

/// How [`bake_with`] bakes the art of placed files.
#[derive(Clone, Copy)]
struct FileBake {
    /// Whether the export draws opacity masks.
    masks: bool,
    /// Whether the files that show no distorted Repeater are baked too. They are not for a writer that
    /// applies the effects in the art of files itself.
    effects: bool,
}

impl FileBake {
    /// For an export that writes `written`.
    fn of(written: WrittenLayers) -> Self {
        Self { masks: written.masks, effects: true }
    }
}

/// The placed files of a [`Document::with_placed_art`] copy, while an export bakes their art in the
/// coordinates of each file: whatever expands a placed document then places the baked art
/// ([`Document::bake_placed_art`]). Each file is baked once, however often it is placed.
///
/// A file that shows a distorted Repeater is baked before the layers, so that it takes its share of what
/// those may generate before the document's own. The other files with something to bake come after the
/// layers and the tiles of patterns. What is baked around a placed document takes in the file as it is then,
/// with the distances of its effects as the canvas draws them there. Opacity masks in the art of a file are
/// baked with it when the export writes masks, and the tiles of its patterns are baked with those of the
/// document ([`bake_tiles`]).
struct PlacedFiles {
    /// [`FileBake::effects`].
    effects: bool,
    /// The files that draw and are not baked yet, in the order of [`shown_files`], each with the level of its
    /// deepest place outside of the masks and tiles that the export leaves out.
    drawn: Vec<(String, usize)>,
    /// The files only at 0% opacity, in opacity masks or pattern tiles that the export leaves out, among the
    /// original shapes of a Shaper group, in a Repeater that makes no copies, or among the sources that a
    /// Template Repeater does not draw, or only in placements with an empty frame.
    others: Vec<(String, usize)>,
    /// [`PLACED_NODES`] and [`DROPPED_NODES`] for the art of the files, which has a count of its own:
    /// the instances in it take nothing from what those of the document may hold.
    nodes: (u64, u64),
    /// Baked art of this many objects is left out, which a writer could not draw whole: as many as
    /// one evaluation may generate, [`vectorcraft_doc::live::MAX_GENERATED`].
    too_many: usize,
    /// Whether what the Repeaters of art left out took from [`REPEATER_LEFT`] was given back. That is
    /// done once, so that an export does not evaluate it for each of many files.
    gave_back: bool,
}

impl PlacedFiles {
    /// `by_layer`: what the export writes in each layer. Empty in a bake that places no symbols, which
    /// draws pattern tiles when it draws opacity masks.
    fn of(d: &Document, by_layer: &[WrittenLayers], FileBake { masks, effects }: FileBake) -> Self {
        // The symbols of the files are among those of the document.
        let own: &dyn Fn(&Node) -> bool = if effects { &needs_own_bake } else { &is_distorted_repeater };
        let live = |art: &Node| holds(art, own);
        let (mut drawn, mut others) = (vec![], vec![]);
        if d.mounted_files().any(|read| live(read.shown_art())) || d.symbols.iter().any(|s| live(&s.art)) {
            let brushes = vectorcraft_brush::BrushLookup::default();
            let mut keys = HashSet::new();
            if by_layer.is_empty() {
                keys.extend(shown_files(d, &d.layers, None, false, masks, masks, &brushes).into_iter().map(|(key, _)| key));
            }
            let mut looked = HashSet::new();
            for &written in by_layer {
                if looked.insert(written) {
                    let alike = d.layers.iter().zip(by_layer).filter(|(_, other)| **other == written).map(|(layer, _)| layer);
                    let shown = shown_files(d, alike, Some(written), false, masks && written.masks, written.tiles, &brushes);
                    keys.extend(shown.into_iter().map(|(key, _)| key));
                }
            }
            let written = by_layer.iter().copied().reduce(WrittenLayers::and_what);
            let mut files = shown_files(d, &d.layers, written, true, true, true, &brushes);
            // A file has one baked art for all its places, so its level is that of the deepest one. Those in masks and
            // tiles that the export leaves out do not count. It writes objects at 0% opacity, so those do.
            let (in_masks, in_tiles) = written.map_or((masks, masks), |written| (masks && written.masks, written.tiles));
            if !(in_masks && in_tiles) {
                let levels: HashMap<String, usize> = shown_files(d, &d.layers, written, true, in_masks, in_tiles, &brushes).into_iter().collect();
                for (key, level) in &mut files {
                    *level = levels.get(key.as_str()).copied().unwrap_or(*level);
                }
            }
            (drawn, others) = files.into_iter().partition(|(key, _)| keys.contains(key));
        }
        Self { effects, drawn, others, nodes: (0, 0), too_many: vectorcraft_doc::live::max_generated(), gave_back: false }
    }

    /// Bakes the files that draw and show a distorted Repeater, those in opacity masks too: before the
    /// layers, so that what is baked around a placed document, or takes in a mask, takes the baked art in.
    /// Returns whether any art changed. The keys of the files with an effect left incomplete go to
    /// `incomplete`.
    fn bake_drawn(&mut self, d: &mut Document, incomplete: Option<&mut HashSet<String>>) -> bool {
        let files = std::mem::take(&mut self.drawn);
        let (changed, left) = self.bake(d, files, FilePass::Repeaters, incomplete);
        self.drawn = left;
        changed
    }

    /// Bakes the files that [`Self::bake_drawn`] left, after the layers and the tiles of patterns. A file
    /// comes before those placed in it: an effect around one of them takes that file in as it is.
    /// Returns whether any art changed, and notes the files in `incomplete` as [`Self::bake_drawn`] does.
    fn bake_effects(&mut self, d: &mut Document, incomplete: Option<&mut HashSet<String>>) -> bool {
        let files = std::mem::take(&mut self.drawn).into_iter().rev().collect();
        self.effects && self.bake(d, files, FilePass::Effects { shown: true }, incomplete).0
    }

    /// Bakes the other files: last, so that they take only what the art that draws leaves of what
    /// distorted Repeaters may generate.
    fn bake_others(&mut self, d: &mut Document) {
        // An incomplete effect in art that does not draw does not count for the export's warning.
        crate::trial_effects(|| {
            let files = std::mem::take(&mut self.others);
            let (_, left) = self.bake(d, files, FilePass::Repeaters, None);
            if self.effects {
                self.bake(d, left.into_iter().rev().collect(), FilePass::Effects { shown: false }, None);
            }
        });
    }

    /// Bakes those of `files` that `pass` is for. Returns whether any art changed, and the files that it is
    /// not for.
    fn bake(
        &mut self,
        d: &mut Document,
        files: Vec<(String, usize)>,
        pass: FilePass,
        mut incomplete: Option<&mut HashSet<String>>,
    ) -> (bool, Vec<(String, usize)>) {
        let around = (PLACED_NODES.replace(self.nodes.0), DROPPED_NODES.replace(self.nodes.1), LEVEL.get(), nested_counts());
        restore_nested((0, 0));
        let (mut changed, mut others) = (false, vec![]);
        for (key, level) in files {
            let Some(own) = d.placed_file_art(&key) else { continue };
            if !pass.bakes(d, &own) {
                others.push((key, level));
                continue;
            }
            // The ids given to pieces are none of those in the file, by which its objects are told apart
            // in the baked art ([`Document::bake_placed_art`]).
            let mut last = 0;
            vectorcraft_doc::swatches::walk_with_masks(&own, &mut |n| last = last.max(n.id.0));
            d.reserve_ids(last.saturating_add(1));
            let (left, placed) = (REPEATER_LEFT.get(), PLACED_NODES.get());
            let symbols = d.symbols.len();
            LEVEL.set(level);
            // Art whose Repeaters do not fit comes back as it was, and the file then keeps showing its own.
            let mut bake = || crate::drawing_three_d_members(false, || bake_whole(d, &own));
            let baked = if let Some(keys) = incomplete.as_deref_mut() {
                let (baked, failed) = crate::noting_incomplete_effects(bake);
                if failed {
                    keys.insert(key.clone());
                }
                baked
            } else {
                bake()
            };
            let Some(art) = baked.filter(|baked| *baked != own) else {
                graphics::discard_since(d, symbols);
                continue;
            };
            if art.count_with_masks() < self.too_many {
                d.bake_placed_art(&key, art);
                changed = true;
                continue;
            }
            if !std::mem::replace(&mut self.gave_back, true) {
                REPEATER_LEFT.set(left);
            }
            // The art of the instances in it is dropped with it.
            DROPPED_NODES.set(DROPPED_NODES.get().saturating_add(PLACED_NODES.get().saturating_sub(placed)));
            PLACED_NODES.set(placed);
            graphics::discard_since(d, symbols);
            // A writer finds a distorted Repeater that stays live, and no other effects.
            if pass == (FilePass::Effects { shown: true }) {
                if let Some(keys) = incomplete.as_deref_mut() {
                    keys.insert(key);
                } else {
                    leave_out_object(&own);
                }
            }
        }
        self.nodes = (PLACED_NODES.replace(around.0), DROPPED_NODES.replace(around.1));
        LEVEL.set(around.2);
        restore_nested(around.3);
        (changed, others)
    }
}

/// The placed files of a [`Document::with_placed_art`] copy whose art shows effects for baking to apply, and
/// what shows those files. Only an envelope asks for them ([`bends_file_effects`]).
struct EffectFiles {
    /// The keys of the files, and of those that one of them is placed in.
    files: HashSet<String>,
    /// The symbols whose art shows one of the files.
    symbols: HashSet<String>,
    /// [`FileBake::masks`].
    masks: bool,
}

thread_local! {
    /// [`EffectFiles::of`] the document that [`bake_all`] bakes, or that [`BrushArtBaker`] bakes brush art in.
    static EFFECT_FILES: std::cell::RefCell<Option<Arc<EffectFiles>>> = const { std::cell::RefCell::new(None) };
}

/// Puts [`EFFECT_FILES`] back when a bake ends.
struct EffectFilesAround(Option<Arc<EffectFiles>>);

impl Drop for EffectFilesAround {
    fn drop(&mut self) {
        EFFECT_FILES.set(self.0.take());
    }
}

impl EffectFiles {
    /// `None` when there are none, and in a document without an envelope that asks for them. `masks`: whether
    /// the export draws opacity masks. `bakes_masks`: whether the effects in the masks of the files are baked
    /// with them ([`bakes_own_mask`]).
    fn of(d: &Document, masks: bool, bakes_masks: bool) -> Option<Self> {
        d.mounted_files().next()?;
        let asks: &dyn Fn(&Node) -> bool = &bends_before_effects;
        if !(d.any_node(asks) || d.mounted_files().any(|read| holds(read.shown_art(), asks))) {
            return None;
        }
        Self::in_files(d, masks, bakes_masks)
    }

    /// [`Self::of`] for art outside `d` with an envelope that asks for the files: `None` only when there are none.
    fn in_files(d: &Document, masks: bool, bakes_masks: bool) -> Option<Self> {
        d.mounted_files().next()?;
        let art = {
            let _source = SourceArt::show();
            files_art(d)
        };
        let in_masks = |art: &Node| bakes_masks && moving_masks_bake(art, needs_reshaping, MaskScope::default(), &mut HashSet::new());
        let reshapes = |art: &Node| needs_reshaping(art) || in_masks(art);
        // A bake looks through the instances in an envelope of the document itself, and not through those in
        // a file, so the symbols with effects count only there.
        let reshaped = symbols_drawing(d, reshapes, |art, names| {
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| names.extend(shown_symbols(n).map(str::to_owned)));
        });
        let has_effects = |art: &Node| reshapes(art) || holds(art, &|n: &Node| shown_symbols(n).any(|symbol| reshaped.contains(symbol)));
        let files: HashSet<String> = art.iter().filter(|(_, art)| has_effects(art)).map(|(key, _)| key.clone()).collect();
        if files.is_empty() {
            return None;
        }
        let mut found = Self { files, symbols: HashSet::new(), masks };
        loop {
            let shows = |art: &Node| holds(art, &|n: &Node| found.shown_by(n));
            let more = art.iter().filter(|(key, art)| !found.files.contains(*key) && shows(art));
            let files: Vec<String> = more.map(|(key, _)| key.clone()).collect();
            let more = d.symbols.iter().filter(|s| !found.symbols.contains(&s.name) && shows(&s.art));
            let symbols: Vec<String> = more.map(|s| s.name.clone()).collect();
            if files.is_empty() && symbols.is_empty() {
                return Some(found);
            }
            found.files.extend(files);
            found.symbols.extend(symbols);
        }
    }

    /// Makes the files of `d` those of [`EFFECT_FILES`], until what this gives is dropped. `masks` and
    /// `bakes_masks`: as for [`Self::of`].
    fn enter(d: &Document, masks: bool, bakes_masks: bool) -> EffectFilesAround {
        // Those of a bake around this one say nothing about the files of `d`.
        let around = Self::enter_found(None);
        EFFECT_FILES.set(Self::of(d, masks, bakes_masks).map(Arc::new));
        around
    }

    /// Makes `found` the files of [`EFFECT_FILES`], until what this gives is dropped.
    fn enter_found(found: Option<Arc<Self>>) -> EffectFilesAround {
        EffectFilesAround(EFFECT_FILES.replace(found))
    }

    /// The files of [`EFFECT_FILES`].
    fn entered() -> Option<Arc<Self>> {
        EFFECT_FILES.with_borrow(Clone::clone)
    }

    /// Does `n` itself show one of the files?
    fn shown_by(&self, n: &Node) -> bool {
        match &n.kind {
            NodeKind::PlacedDocument(p) => self.files.contains(&p.key),
            _ => shown_symbols(n).any(|symbol| self.symbols.contains(symbol)),
        }
    }
}

/// Does `n` itself show a file of [`EFFECT_FILES`]?
fn shows_effect_file(n: &Node) -> bool {
    EFFECT_FILES.with_borrow(|files| files.as_ref().is_some_and(|files| files.shown_by(n)))
}

/// The names of the symbols that `n` itself shows: of an instance, or inline in type.
fn shown_symbols(n: &Node) -> impl Iterator<Item = &str> {
    let instance = if let NodeKind::SymbolInstance { symbol, .. } = &n.kind { Some(symbol.as_str()) } else { None };
    instance.into_iter().chain(graphics::inline_symbols(n))
}

/// Keys of the placed files whose art an export that writes `written` draws and bakes where there is
/// anything to bake, nested files included. Empty when no file or symbol has anything to bake.
pub fn drawn_files(doc: &Document, written: WrittenLayers) -> HashSet<String> {
    let Cow::Owned(mounted) = doc.with_placed_art() else { return HashSet::new() };
    let by_layer = vec![written; mounted.layers.len()];
    PlacedFiles::of(&mounted, &by_layer, FileBake::of(written)).drawn.into_iter().map(|(key, _)| key).collect()
}

/// The names of the symbols of `d` whose art `own` tells, and of those whose art draws an instance
/// of one of them at any depth. `used` adds the names of the symbols that art has instances of.
fn symbols_drawing(d: &Document, own: impl Fn(&Node) -> bool, used: impl Fn(&Node, &mut Vec<String>)) -> HashSet<String> {
    let mut out: HashSet<String> = d.symbols.iter().filter(|s| own(&s.art)).map(|s| s.name.clone()).collect();
    if out.is_empty() {
        return out;
    }
    let uses: Vec<(&str, Vec<String>)> = d
        .symbols
        .iter()
        .filter(|s| !out.contains(&s.name))
        .map(|s| {
            let mut names = vec![];
            used(&s.art, &mut names);
            (s.name.as_str(), names)
        })
        .collect();
    loop {
        let before = out.len();
        for (name, names) in &uses {
            if !out.contains(*name) && names.iter().any(|x| out.contains(x)) {
                out.insert((*name).to_string());
            }
        }
        if out.len() == before {
            return out;
        }
    }
}

/// Does `n`'s subtree hold what only [`bake_document_placing_symbols`] bakes: an instance of a symbol
/// that it replaces by its placed art, or type that shows one inline, in the art of enabled opacity
/// masks too, or, when the export writes masks, such a mask whose art needs baking? False outside it,
/// and for objects the export does not write ([`unwritten`]).
fn holds_export_art(n: &Node) -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !UNWRITTEN.with(|c| c.get()) && p.bakes_in(n, true)))
}

/// [`holds_export_art`] in the members of `n` and as an instance, its own opacity mask left out (the
/// art of the masks inside `n` is looked into).
fn holds_export_art_in_members(n: &Node) -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !UNWRITTEN.with(|c| c.get()) && p.bakes_in(n, false)))
}

/// Does [`bake_document_placing_symbols`] bake the art of `n`'s own opacity mask? False outside it.
fn bakes_own_mask(n: &Node) -> bool {
    PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !UNWRITTEN.with(|c| c.get()) && !unwritten(n) && p.bakes_mask(n)))
}

/// Does `n`'s subtree hold an instance of a symbol that [`bake_document_placing_symbols`] replaces by
/// its placed art, or type that shows one inline, in the art of its enabled opacity masks too? Masks
/// whose art only needs baking do not count, unlike in [`holds_export_art`]. False outside it, and for
/// objects the export does not write ([`unwritten`]).
fn holds_placed_symbol(n: &Node) -> bool {
    placed_symbol_in(n, true)
}

/// [`holds_placed_symbol`], with the art of `n`'s own opacity mask left out unless `own_mask` (the art
/// of the masks inside `n` is always looked into).
fn placed_symbol_in(n: &Node, own_mask: bool) -> bool {
    PLACING.with(|p| {
        p.borrow().as_ref().is_some_and(|p| !p.symbols.is_empty() && !UNWRITTEN.with(|c| c.get()) && p.places_in(n, own_mask, &mut HashSet::new()))
    })
}

impl Placing {
    /// The objects that baked art `n` takes from [`Self::most_nodes`]: its own, those in the art of its opacity
    /// masks, and those of the symbols made for the inline graphics in it.
    fn objects_in(&self, n: &Node) -> u64 {
        let mut objects = n.count_with_masks() as u64;
        let graphics = self.graphic_objects.borrow();
        if !graphics.is_empty() {
            vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
                let shown = graphics::inline_symbols(c).filter_map(|symbol| graphics.get(symbol));
                objects = shown.fold(objects, |sum, more| sum.saturating_add(*more));
            });
        }
        objects
    }

    /// Is `n` an instance of one of [`Self::symbols`], or type that shows one of them inline?
    fn shows_placed(&self, n: &Node) -> bool {
        matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.contains(symbol))
            || graphics::inline_symbols(n).any(|symbol| self.symbols.contains(symbol))
    }

    /// [`placed_symbol_in`] in a written object. Objects can share a mask: the art of those in
    /// `seen` was looked into before.
    fn places_in(&self, n: &Node, own_mask: bool, seen: &mut HashSet<*const Node>) -> bool {
        if unwritten(n) {
            return false;
        }
        if self.shows_placed(n) {
            return true;
        }
        let mask = n.extras().mask.as_ref().filter(|_| own_mask && self.bakes_mask(n));
        let shown = |m: &vectorcraft_doc::OpacityMask| symbol_overrides::root_shown(&m.art);
        if mask.is_some_and(|m| seen.insert(Arc::as_ptr(&m.art)) && with_blend(false, || self.places_in(&shown(m), true, seen))) {
            return true;
        }
        for_members(n, || used_contents(n).any(|c| self.places_in(c, true, seen)))
    }

    /// [`holds_export_art`] in a written object, with `n`'s own opacity mask left out unless
    /// `own_mask`.
    fn bakes_in(&self, n: &Node, own_mask: bool) -> bool {
        (!self.symbols.is_empty() || self.layers.get().masks)
            && !unwritten(n)
            && (self.shows_placed(n)
                || (own_mask && self.bakes_mask(n))
                || n.children().is_some_and(|ch| for_members(n, || ch.iter().any(|c| self.bakes_in(c, true)))))
    }

    /// Is the art of `n`'s opacity mask baked? A disabled mask and a ruler guide's mask are not. The
    /// root of a mask's art is drawn even when it is hidden, by an export that writes masks. One that
    /// does not bakes none in tiles, so that they take nothing from what distorted Repeaters may
    /// generate.
    fn bakes_mask(&self, n: &Node) -> bool {
        let writes_masks = self.layers.get().masks;
        if self.in_tiles.get() && !writes_masks {
            return false;
        }
        let Some(m) = n.extras().mask.as_ref().filter(|m| !m.disabled && !n.is_ruler_guide()) else { return false };
        let key = Arc::as_ptr(&m.art) as usize;
        if let Some((_, baked)) = self.live_masks.borrow().get(&key) {
            return *baked;
        }
        let art = if writes_masks { symbol_overrides::root_shown(&m.art) } else { m.art.clone() };
        let baked = with_blend(false, || (writes_masks && !unwritten(&art) && needs_bake(&art)) || self.bakes_in(&art, true));
        self.live_masks.borrow_mut().insert(key, (m.art.clone(), baked));
        baked
    }

    /// The art baked for `key` before, for one more object with that mask, with the objects placed
    /// and generated for it counted again: `Some(None)` when baking leaves it as it is. `None` when
    /// it has not been baked, or the counts have no room for it, or it was baked less deep than here
    /// with symbol art placed in it, which could draw too deep here.
    fn mask_again(&self, key: MaskKey) -> Option<Option<Arc<Node>>> {
        let masks = self.masks.borrow();
        let m = masks.get(&key)?;
        self.takes_again(m).then(|| m.art.clone())
    }

    /// Counts the objects placed and generated for `m` once more. `false`, with nothing counted, when it
    /// has to be baked again ([`Self::mask_again`]).
    fn takes_again(&self, m: &BakedMask) -> bool {
        let placed = PLACED_NODES.with(|c| c.get()).saturating_add(m.placed);
        if m.placed > 0 && (m.level < LEVEL.with(|c| c.get()) || placed.saturating_add(DROPPED_NODES.with(|c| c.get())) > self.most_nodes) {
            return false;
        }
        let nested = NESTED_NODES.get().saturating_add(m.nested);
        if m.nested > 0 && !nested_has_room(nested) {
            return false;
        }
        let Some(left) = REPEATER_LEFT.with(|c| c.get()).unwrap_or_default().checked_sub(m.generated) else { return false };
        if !m.made.take_again() {
            return false;
        }
        NESTED_NODES.set(nested);
        GROUP_EFFECTS_LOST.with(|c| c.set(c.get() + m.effects_lost));
        ART_LOST.set(ART_LOST.get() + m.art_lost);
        PLACED_NODES.with(|c| c.set(placed));
        REPEATER_LEFT.with(|c| c.set(c.get().map(|_| left)));
        true
    }
}

/// `art`, the art of an opacity mask, baked (`None` = unchanged). Objects that share a mask, as the
/// parts a clipping path paints do, share the baked art, so writers still tell that they share it
/// ([`vectorcraft_doc::OpacityMask::shared_by`]) and masks nested in one another are not baked for
/// each part again. Art baked with an instance left out for its size or depth is not kept, and neither
/// is art that the limit on the instance or object around it refused ([`made::instance_refused`]) or whose copies
/// count for each object that has the mask ([`copies::counts_alone`]). A hidden root is baked as the
/// shown one that a mask draws, and stays hidden. An effect left incomplete in the art is reported
/// only by an export that writes masks. In one that leaves them out, the art takes nothing from what the
/// other art may generate ([`UnwrittenMask`]), and what does not fit in it leaves the written art as it is
/// ([`made::omitted`]).
fn baked_mask_art(d: &mut Document, art: &Arc<Node>) -> Option<Arc<Node>> {
    let placing = PLACING.with(|p| p.borrow().clone())?;
    let apart = if placing.layers.get().masks { None } else { UnwrittenMask::enter() };
    if apart.is_some() { discarding_losses(|| bake_mask_art(d, art, &placing)) } else { bake_mask_art(d, art, &placing) }
}

/// While held, the live objects in the art of an opacity mask that the export leaves out are charged to
/// [`UNWRITTEN_MASKS_LEFT`] and not to [`REPEATER_LEFT`], and the objects that baking adds to that art count
/// as omitted ([`made::Counts`]). Holds what is left of [`REPEATER_LEFT`].
struct UnwrittenMask(Option<usize>);

impl UnwrittenMask {
    /// `None` in a mask that has entered it already, and in the copies or steps of an object that is charged
    /// whole ([`IN_REPEATER`]).
    fn enter() -> Option<Self> {
        if IN_REPEATER.get() {
            return None;
        }
        let room = UNWRITTEN_MASKS_LEFT.take()?;
        IN_UNWRITTEN_MASK.set(true);
        Some(Self(REPEATER_LEFT.replace(Some(room))))
    }
}

impl Drop for UnwrittenMask {
    fn drop(&mut self) {
        IN_UNWRITTEN_MASK.set(false);
        UNWRITTEN_MASKS_LEFT.set(REPEATER_LEFT.replace(self.0));
    }
}

/// [`baked_mask_art`] in the export that `placing` tells of.
fn bake_mask_art(d: &mut Document, art: &Arc<Node>, placing: &Placing) -> Option<Arc<Node>> {
    let alone = copies::counts_alone(art);
    let key = MaskKey::here(art);
    if !alone && let Some(baked) = placing.mask_again(key) {
        return baked;
    }
    let before = Before::now();
    let shown = symbol_overrides::root_shown(art);
    let mut bake = || with_blend(false, || bake_node(d, &shown));
    let mut refused = false;
    let baked = if placing.layers.get().masks || made::instance_refused() {
        bake()
    } else {
        // An export that leaves masks out loses nothing when an effect in one is incomplete or does not fit.
        crate::geometry::measuring_effects(|| {
            made::omitted(&shown, || {
                let baked = bake();
                refused = made::instance_refused();
                baked
            })
        })
    };
    let baked = baked.map(|baked| Arc::new(Node { visible: art.visible, ..baked }));
    if !alone
        && !refused
        && let Some(kept) = before.baked(art, baked.clone())
    {
        placing.masks.borrow_mut().insert(key, kept);
    }
    baked
}

/// Run `f` for the tiles of patterns ([`Placing::in_tiles`]).
fn baking_tiles<T>(f: impl FnOnce() -> T) -> T {
    let set = |on: bool| PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| p.in_tiles.replace(on)));
    let before = set(true);
    let out = f();
    set(before);
    out
}

/// The patterns of `d` whose tiles [`bake_document_placing_symbols`] bakes, each by its place in the
/// document with how deep its tiles draw and what the export writes in any of the layers that show it: those
/// that the written art uses and whose art needs it, when the export writes tiles. `by_layer`: what the
/// export writes in each layer. The one to bake first is the last: the one whose tiles draw the least deep.
/// `files` is filled the first time it is needed, for calls between which no file is baked.
fn tiles_to_bake(d: &Document, by_layer: &[WrittenLayers], files: &OnceCell<FilesArt>) -> Vec<(usize, usize, WrittenLayers)> {
    let mut found: HashMap<usize, (usize, WrittenLayers)> = HashMap::new();
    let mut looked = HashSet::new();
    for &written in by_layer.iter().filter(|written| written.tiles) {
        if !looked.insert(written) {
            continue;
        }
        enter_written(written);
        let alike = d.layers.iter().zip(by_layer).filter(|(_, other)| **other == written).map(|(layer, _)| layer);
        for (i, level) in tiles_shown(d, alike.collect(), written.masks, files) {
            let (deepest, any) = found.entry(i).or_insert((level, written));
            *deepest = (*deepest).max(level);
            *any = any.and_what(written);
        }
    }
    let mut tiles: Vec<_> = found.into_iter().map(|(i, (level, written))| (i, level, written)).collect();
    tiles.sort_by_key(|&(i, level, _)| std::cmp::Reverse((level, i)));
    tiles
}

/// The patterns of `d` that `layers` show and whose art needs baking, each by its place in the document with
/// how deep its tiles draw. The export writes the same in each of `layers`, which [`Placing::layers`] has.
/// Layers without objects show none, also none that a brush names. `files` as in [`tiles_to_bake`].
fn tiles_shown(d: &Document, mut layers: Vec<&Arc<Node>>, masks: bool, files: &OnceCell<FilesArt>) -> Vec<(usize, usize)> {
    layers.retain(|l| l.children().is_some_and(|objects| !objects.is_empty()));
    if layers.is_empty() {
        return vec![];
    }
    let mut seen = HashSet::new();
    // The first of two patterns of one name is the one drawn.
    let first = d.patterns.iter().enumerate().filter(|(_, p)| seen.insert(p.name.as_str()));
    let live = first.filter(|(_, p)| p.art.iter().any(|n| needs_bake(n) || holds_export_art(n)));
    let live: Vec<(usize, &str)> = baking_tiles(|| live.map(|(i, p)| (i, p.name.as_str())).collect());
    if live.is_empty() {
        return vec![];
    }
    let levels = drawn_levels_in(d, files.get_or_init(|| files_art(d)), layers, masks);
    live.into_iter().filter_map(|(i, name)| Some((i, *levels.get(&(true, name))?))).collect()
}

/// The art of the files placed in a [`Document::with_placed_art`] copy, by key ([`files_art`]).
type FilesArt = HashMap<String, Arc<Node>>;

/// The art that `d` shows for each file placed in it, those placed in one another included. The symbols
/// and patterns that it uses are those of `d`. None for a document whose files are not mounted.
fn files_art(d: &Document) -> FilesArt {
    d.placed_art().into_iter().collect()
}

/// Is the frame that `p` places its file by empty, so that the file draws nothing? False in a document that
/// does not have the file mounted.
fn has_empty_frame(d: &Document, p: &PlacedDocument) -> bool {
    d.mounted_placement(p).is_some_and(|read| p.art_xf(read.frame).is_none())
}

/// How deep the art of the symbols (`false`) and patterns (`true`) of `d` that its written art uses
/// draws, at the deepest use of each, up to [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`]. Tiles nested
/// past [`vectorcraft_doc::pattern::MAX_TILE_DEPTH`] are written as one color and not used. What objects
/// at 0% opacity use is not drawn and does not count, except in a blend. A pattern in a symbol's art
/// counts as used also when its instances replace the paint, and a placed document with a frame that is not
/// empty uses what its art in `files` does, unless it is a clipping path. `masks`: whether the art of
/// enabled opacity masks is written. The art of brushes is stored outside the document's trees, as `brushes`
/// in [`Document::unknown`], where any text can be the name of a symbol or pattern or the key of a placed
/// file: those count as used [`vectorcraft_doc::depth::MAX_DEPTH`] deep. So do those that the brushes of
/// `files` name, which leave out what the names start with in `d` ([`Document::placed_prefix`]).
fn drawn_levels<'a>(d: &'a Document, files: &'a FilesArt, masks: bool) -> HashMap<(bool, &'a str), usize> {
    drawn_levels_in(d, files, d.layers.iter().collect(), masks)
}

/// [`drawn_levels`] of the art that `layers` of `d` use.
fn drawn_levels_in<'a>(d: &'a Document, files: &'a FilesArt, layers: Vec<&'a Arc<Node>>, masks: bool) -> HashMap<(bool, &'a str), usize> {
    use vectorcraft_doc::depth::{MAX_DEPTH, MAX_DRAWN_DEPTH};
    use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
    /// Whether an object is drawn when it is hidden.
    #[derive(Clone, Copy, PartialEq)]
    enum Hidden {
        LeftOut,
        /// The root of a symbol's art and of a mask's is.
        Root,
        /// So is what a blend holds: its steps can show it.
        InBlend,
    }
    /// How deep art draws, and in how many tiles one inside another.
    #[derive(Clone, Copy)]
    struct At {
        level: usize,
        tiles: u32,
    }
    impl At {
        fn deeper(self, by: usize) -> Self {
            Self { level: self.level + by, ..self }
        }

        /// Was the art not in `seen` yet as deep as this, in as few tiles or fewer? Takes it in there
        /// then. Each depth counts: less deep art can draw what the depth limit leaves out of it where it
        /// is deeper.
        fn adds_to<K: Eq + std::hash::Hash>(self, seen: &mut HashMap<K, Vec<Self>>, key: K) -> bool {
            let places = seen.entry(key).or_default();
            if places.iter().any(|at| at.level == self.level && at.tiles <= self.tiles) {
                return false;
            }
            places.push(self);
            true
        }
    }
    // What is left to look at, with where it draws. Art is looked at once for each depth it draws at,
    // and again only in fewer tiles.
    type Left<'a> = Vec<(&'a Node, At, Hidden)>;
    let mut arts: HashMap<(bool, &str), &[Arc<Node>]> = HashMap::new();
    for s in &d.symbols {
        arts.entry((false, s.name.as_str())).or_insert(std::slice::from_ref(&s.art));
    }
    for p in &d.patterns {
        arts.entry((true, p.name.as_str())).or_insert(&p.art);
    }
    let mut stack: Left<'a> = layers.into_iter().map(|l| (&**l, At { level: 1, tiles: 0 }, Hidden::LeftOut)).collect();
    let mut levels: HashMap<(bool, &'a str), Vec<At>> = HashMap::new();
    let mut drawn = |stack: &mut Left<'a>, pattern: bool, name: &'a str, at: At| {
        let at = At { tiles: at.tiles + u32::from(pattern), ..at };
        if at.level > MAX_DRAWN_DEPTH || at.tiles > MAX_TILE_DEPTH {
            return;
        }
        if let Some(art) = arts.get(&(pattern, name))
            && at.adds_to(&mut levels, (pattern, name))
        {
            let hidden = if pattern { Hidden::LeftOut } else { Hidden::Root };
            stack.extend(art.iter().map(|n| (&**n, at, hidden)));
        }
    };
    let brush = At { level: MAX_DEPTH, tiles: 0 };
    let mut placed: HashMap<&'a str, Vec<At>> = HashMap::new();
    let own = d.unknown.get("brushes").map(|brushes| (String::new(), brushes));
    let of_files = d.placed_resource_documents().filter(|(key, _)| files.contains_key(*key));
    let of_files = of_files.filter_map(|(key, file)| Some((d.placed_prefix(key), file.unknown.get("brushes")?)));
    for (prefix, brushes) in own.into_iter().chain(of_files) {
        let texts = texts_in(brushes);
        let named = |name: &str| name.strip_prefix(prefix.as_str()).is_some_and(|name| texts.contains(name));
        arts.keys().filter(|(_, name)| named(name)).for_each(|&(pattern, name)| drawn(&mut stack, pattern, name, brush));
        let shown = files.iter().filter(|(key, _)| named(key) && brush.adds_to(&mut placed, key.as_str()));
        stack.extend(shown.map(|(_, art)| (&**art, brush, Hidden::LeftOut)));
    }
    let mut masked: HashMap<*const Node, Vec<At>> = HashMap::new();
    while let Some((n, at, hidden)) = stack.pop() {
        if n.is_ruler_guide() || (hidden == Hidden::LeftOut && (unwritten(n) || n.opacity <= 0.0)) {
            continue;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            drawn(&mut stack, false, symbol.as_str(), at.deeper(1));
        }
        // The art of a file takes the place of the placed document.
        if let NodeKind::PlacedDocument(p) = &n.kind
            && at.level <= MAX_DRAWN_DEPTH
            && !has_empty_frame(d, p)
            && let Some(art) = files.get(&p.key)
            && at.adds_to(&mut placed, p.key.as_str())
        {
            stack.push((&**art, at, Hidden::LeftOut));
        }
        if let NodeKind::Text(t) = &n.kind {
            t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| drawn(&mut stack, false, i.symbol.as_str(), at.deeper(1)));
        }
        let in_blend = hidden == Hidden::InBlend;
        let members = if shows_hidden_members(n, in_blend) { Hidden::InBlend } else { Hidden::LeftOut };
        for paint in drawn_paints(n, in_blend, false) {
            if let Paint::Pattern { pattern, .. } = paint {
                drawn(&mut stack, true, pattern.as_str(), at.deeper(1));
            }
        }
        // A Repeater's copies leave its boundary out, and a clipped one's clip path is unpainted.
        let (children, clip) = match &n.kind {
            NodeKind::Repeat(r) => {
                let clipped = matches!(&r.kind, vectorcraft_doc::RepeatKind::Repeater(g) if g.clipped);
                (r.repeated(), r.boundary().filter(|_| clipped))
            }
            _ => (n.children().map_or(&[][..], Vec::as_slice), None),
        };
        // A placed file that clips paints nothing.
        let clips_at = n.clipping_path_index();
        let draws = |(i, c): &(usize, &Arc<Node>)| Some(*i) != clips_at || !matches!(c.kind, NodeKind::PlacedDocument(_));
        stack.extend(children.iter().enumerate().filter(draws).map(|(_, c)| (&**c, at.deeper(1), members)));
        // Objects can share a mask, also inside one they share.
        for (n, at) in std::iter::once((n, at.deeper(1))).chain(clip.map(|c| (&**c, at.deeper(2)))) {
            let Some(m) = n.extras().mask.as_ref().filter(|m| masks && !m.disabled) else { continue };
            if at.adds_to(&mut masked, Arc::as_ptr(&m.art)) {
                stack.push((&*m.art, at, Hidden::Root));
            }
        }
    }
    levels.into_iter().filter_map(|(art, places)| Some((art, places.iter().map(|at| at.level).max()?))).collect()
}

/// The texts in `value` at any depth, without the names of its members.
fn texts_in(value: &serde_json::Value) -> HashSet<&str> {
    let (mut texts, mut left) = (HashSet::new(), vec![value]);
    while let Some(value) = left.pop() {
        match value {
            serde_json::Value::String(text) => {
                texts.insert(text.as_str());
            }
            serde_json::Value::Array(values) => left.extend(values),
            serde_json::Value::Object(members) => left.extend(members.values()),
            _ => {}
        }
    }
    texts
}

/// The paints of `n` that draw, including its symbol overrides.
fn drawn_paints(n: &Node, in_blend: bool, all: bool) -> impl Iterator<Item = &Paint> {
    use vectorcraft_doc::swatches::{node_paints, override_paints};

    // Hidden fills and strokes and strokes without a width are not written, except that the steps
    // of a blend can show them. In the order of `node_paints`: the object's own, those of the
    // characters and those of a type path.
    let any = all || in_blend || shows_hidden_members(n, in_blend);
    let (runs, type_path) = match &n.kind {
        NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
        _ => (&[][..], &[][..]),
    };
    let characters = runs.iter().flat_map(|r| [true, r.style.has_stroke()]);
    let written = n.appearance.items.iter().map(paints).chain(characters).chain(type_path.iter().map(paints)).chain(std::iter::repeat(true));
    let own = node_paints(n).zip(written).filter(move |(_, written)| any || *written).map(|(paint, _)| paint);
    own.chain(override_paints(n))
}

/// The names of the patterns that the art of `d` paints with, hidden objects included, by way of the
/// symbols and patterns it uses too, and of the placed files when `d` is a [`Document::with_placed_art`]
/// copy. `masks`: also the art of enabled opacity masks. Any pattern that a brush names counts, and those
/// only in tiles nested past [`vectorcraft_doc::pattern::MAX_TILE_DEPTH`] or in objects at 0% opacity do
/// not.
pub fn drawn_patterns(d: &Document, masks: bool) -> HashSet<String> {
    let files = files_art(d);
    drawn_levels(d, &files, masks).into_keys().filter(|(pattern, _)| *pattern).map(|(_, name)| name.to_owned()).collect()
}

/// The symbols (`false`) and patterns (`true`) that the art of `d` draws, by name, as
/// [`drawn_patterns`] finds the patterns, but without those that only placed files use.
pub fn drawn_definitions(d: &Document, masks: bool) -> HashSet<(bool, String)> {
    drawn_levels(d, &FilesArt::new(), masks).into_keys().map(|(pattern, name)| (pattern, name.to_owned())).collect()
}

/// Symbol instance `n`, while [`bake_document_placing_symbols`] bakes and its symbol is one it
/// places, as the art it draws: the symbol's art with the instance's own appearance changes and
/// its stain ([`vectorcraft_doc::symbol_overrides::instance_art`]), placed by the instance as the exporters
/// place it, in a group with the instance's id, name, visibility, transparency, opacity mask,
/// raster effects, attributes (its URL among them) and slice options. The art is placed before its effects are baked, as the canvas draws it, so an
/// instance that scales its art does not scale what its effects do. `None` for other objects,
/// for instances the export does not write ([`unwritten`], hidden or inside such an object), for
/// instances nested [`vectorcraft_doc::depth::MAX_DEPTH`] deep in such art, and when the art
/// as placed, before its effects are baked, would already take the art placed for the export,
/// with the art baked for instances left as they are ([`DROPPED_NODES`]), past
/// [`Placing::most_nodes`] or what a Repeater or live object around the instance has left; those
/// instances stay as they are. `Some` with the objects in the art
/// as placed, before its effects are baked. [`bake_node`] checks the baked art with
/// [`placed_fits`].
#[inline(never)]
fn placed_symbol_art(d: &Document, n: &Node) -> Option<(Node, u64)> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let (clip, most_nodes) = PLACING.with(|p| p.borrow().as_ref().filter(|p| p.symbols.contains(symbol)).map(|p| (p.clip_slices, p.most_nodes)))?;
    if INSTANCE_DEPTH.with(|c| c.get()) >= vectorcraft_doc::depth::MAX_DEPTH || UNWRITTEN.with(|c| c.get()) || unwritten(n) {
        return None;
    }
    let sym = d.symbols.iter().find(|s| s.name == *symbol)?;
    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
    let most = match d.symbol_slice_map(symbol, *xf) {
        Some(m) if clip => m.most_placed(&art, d),
        Some(m) => m.most_placed_unclipped(&art, d),
        None => art.count_with_masks() as u64,
    };
    if PLACED_NODES.with(|c| c.get()).saturating_add(DROPPED_NODES.with(|c| c.get())).saturating_add(most) > most_nodes {
        count_left_out_instance();
        return None;
    }
    // In a Repeater or live object, each copy of an instance adds its art.
    if !vectorcraft_doc::live::reserve_placement_work(|| usize::try_from(most).unwrap_or(usize::MAX)) {
        return None;
    }
    let placed = if clip { d.place_symbol_art(symbol, &art, *xf) } else { d.place_symbol_art_unclipped(symbol, &art, *xf) }?;
    Some((group_of_placed(n, placed), most))
}

/// Symbol instances whose art draws live effects, when the caller asks for them: the art placed
/// ([`placed_symbol_art`]), then baked. When the baked art passes the export's budget, or would draw
/// too deep where the instance is, or the objects its effects make do not fit ([`made`]), it is dropped
/// with the art placed for the instances inside it, and the instance stays as it is (`None`). While the art bakes, its objects before baking are held in
/// the budget, so the instances inside it are placed only within what is left; art baked and then
/// dropped still counts against the budget for the instances after it. `place`: the place of `n`.
#[inline(never)]
fn bake_placed_symbol_art(d: &mut Document, n: &Node, place: Place) -> Option<Node> {
    let (mut m, most) = placed_symbol_art(d, n)?;
    let spent = PLACED_NODES.with(|c| c.get());
    let symbols = d.symbols.len();
    PLACED_NODES.with(|c| c.set(spent.saturating_add(most)));
    // Art at 0% opacity would bake as art that draws nothing ([`undrawn`]), but a blend's steps can
    // show it when the instance is a key.
    if place == Place::InBlend {
        m.opacity = 1.0;
    }
    let (mut baked, refused) = bake_instance_art(n, m, |m| bake_node(d, m));
    if place == Place::InBlend {
        baked.opacity = n.opacity;
    }
    let dropped = DROPPED_NODES.get();
    if !refused && let Some(now) = placed_fits(d, &baked, spent, dropped) {
        PLACED_NODES.with(|c| c.set(now));
        return Some(baked);
    }
    PLACED_NODES.with(|c| c.set(spent));
    let count = PLACING.with_borrow(|p| p.as_ref().map_or(0, |p| p.objects_in(&baked)));
    if refused {
        crate::note_incomplete_effect();
        count_left_out_instance();
    } else if !placed_have_room(spent.saturating_add(count).saturating_add(dropped)) {
        // [`placed_fits`] has counted the instance in [`LEFT_OUT`], as it does one that draws too deep.
        count_left_out_art();
    }
    DROPPED_NODES.with(|c| c.set(dropped.saturating_add(count)));
    graphics::discard_since(d, symbols);
    None
}

/// `placed`, the art symbol instance `n` places, in a group with `n`'s id, name, visibility,
/// transparency, opacity mask, raster effects, attributes and slice options.
fn group_of_placed(n: &Node, placed: Node) -> Node {
    crate::reshape::with_attributes(dressed(Node::group(n.id, vec![Arc::new(placed)]), n), n)
}

/// Bakes the art of instance `n` and reports whether that art exceeded its allowance. The caller bakes
/// the outermost instance's own mask in the plain-object scope if it still shares its art with `n`.
fn bake_instance_art(n: &Node, mut art: Node, bake: impl FnOnce(&Node) -> Option<Node>) -> (Node, bool) {
    let mut mask = None;
    if INSTANCE_DEPTH.get() == 0
        && let Some(original) = &n.extras().mask
        && let Some(extras) = art.extras_if_any()
        && extras.mask.as_ref().is_some_and(|m| Arc::ptr_eq(&m.art, &original.art))
    {
        mask = extras.mask.take();
    }
    let (baked, refused) = made::in_instance(|| bake(&art));
    let mut baked = baked.unwrap_or(art);
    if let Some(mask) = mask {
        baked.extras_mut().mask = Some(mask);
    }
    (baked, refused)
}

/// During export preparation, track a fallback with the geometry it produced.
fn capture_baked_lobes<T>(bake: impl FnOnce() -> T) -> (T, bool) {
    use crate::stroke::{tracks_baked_lobe_fallbacks, with_lobe_fallback, without_lobe_fallback};

    if tracks_baked_lobe_fallbacks() { without_lobe_fallback(|| with_lobe_fallback(bake)) } else { (bake(), false) }
}

/// `n` with its geometry effects evaluated (`None` = unchanged), and the art of its enabled opacity
/// mask baked one level deeper when [`bake_document_placing_symbols`] bakes that ([`bakes_own_mask`]),
/// so the mask masks with the art its effects and symbol instances draw. The art is
/// baked only while the object baked from `n` still carries `n`'s mask art; art already baked
/// with `n`'s recolored or placed form is not baked again. A ruler guide's mask stays as it is. The
/// instances left in the art of an instance drawn with its own effects
/// ([`vectorcraft_doc::NodeExtras::drawn_instance`]) are baked as instances inside the art of another.
/// In a clipping path, symbol instances stay as they are ([`CLIPPING_PATH`]), except in the art of the
/// masks there. Once a limit has refused art, nothing more is baked for it ([`made::refused`]). An object
/// outside symbols whose effects make more than fits stays as it is ([`bake_within_limit`]).
fn bake_node(d: &mut Document, n: &Node) -> Option<Node> {
    if made::refused() {
        return None;
    }
    let meshes = gradient_meshes::mark();
    let out = if n.extras().drawn_instance { bake_drawn_instance(d, n) } else { copies::counted(d, n, |d| bake_within_limit(d, n)) };
    gradient_meshes::settle(meshes, n, out.is_some());
    out
}

/// [`bake_node`] for the art of an instance drawn with its own effects.
#[inline(never)]
fn bake_drawn_instance(d: &mut Document, n: &Node) -> Option<Node> {
    let symbols = d.symbols.len();
    let (out, refused) = made::in_instance(|| copies::counted(d, n, |d| bake_within_limit(d, n)));
    if refused {
        graphics::discard_since(d, symbols);
        leave_out_object(n);
        return None;
    }
    out
}

/// Counts `n`, which stays as it is because what the effects in it make does not fit, for the export's
/// warning when it is written.
fn leave_out_object(n: &Node) {
    crate::note_incomplete_effect();
    note_left_out();
    if !unwritten(n) {
        let _showing = Showing::enter(n);
        count_left_out_art();
    }
}

/// Do the Transform effects of `n`, or of its fills and strokes, make copies?
fn makes_copies(n: &Node) -> bool {
    use crate::reshape::geometry_makes_copies;
    geometry_makes_copies(&n.appearance.effects) || n.appearance.items.iter().any(|item| geometry_makes_copies(item_effects(item)))
}

/// Checks whether the effects of `n` or any of its descendants make copies. With `drawn_only`, it
/// skips members that draw nothing unless a blend's steps can show them, and symbol instances, whose
/// copies have an allowance of their own.
fn subtree_makes_copies(n: &Node, drawn_only: bool) -> bool {
    fn check(n: &Node, drawn_only: bool, in_blend: bool) -> bool {
        let in_blend = shows_hidden_members(n, in_blend);
        let own = !(drawn_only && matches!(n.kind, NodeKind::SymbolInstance { .. })) && makes_copies(n);
        own || n.children().into_iter().flatten().any(|c| (!drawn_only || in_blend || !undrawn(c)) && check(c, drawn_only, in_blend))
    }
    check(n, drawn_only, IN_BLEND.get())
}

/// Is `n` a group or layer that nothing of its own reshapes, so that only the effects of its members make
/// art of them? Raster effects make none.
fn only_holds_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && !has_own_paint(n)
        && n.projection().is_none()
        && n.appearance.effects.iter().all(|e| !e.visible || crate::is_raster(&e.id))
}

/// Checks whether geometry effects in `n` reshape a mask that contains a distorted Repeater.
/// With `around`, effects outside `n` also count. The search follows symbol instances and
/// includes disabled masks because their art expands too.
fn reshapes_repeater_masks(d: &Document, n: &Node, around: bool) -> bool {
    let mut look = RepeaterMasks { d, masks: HashSet::new(), symbols: HashSet::new(), left: vec![] };
    if look.reshaped_in(n, MaskScope::default(), around) {
        return true;
    }
    while let Some((art, in_mask)) = look.left.pop() {
        let found = match in_mask {
            Some(clips) => look.holds_repeater(art, clips),
            None => look.reshaped_in(art, MaskScope::default(), true),
        };
        if found {
            return true;
        }
    }
    false
}

/// Tracks shared masks and symbols during [`reshapes_repeater_masks`].
struct RepeaterMasks<'a> {
    d: &'a Document,
    masks: HashSet<*const Node>,
    /// Symbol names. For an instance in a reshaped mask, also whether it can paint type that only clips
    /// ([`Revealed::clips`]).
    symbols: HashSet<(String, Option<bool>)>,
    /// Symbol art still to check, with the same.
    left: Vec<(&'a Node, Option<bool>)>,
}

impl<'a> RepeaterMasks<'a> {
    /// Checks masks that effects on or around `n` reshape in the given scope.
    fn reshaped_in(&mut self, n: &Node, outer: MaskScope, around: bool) -> bool {
        let scope = outer.at(n);
        let around = around
            || has_geometry(&n.appearance.effects)
            || n.projection().is_some()
            || n.appearance.items.iter().any(|i| has_geometry(item_effects(i)));
        if around && let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            self.find_symbol(symbol, None);
        }
        let mask = n.extras().mask.as_ref().filter(|m| around && scope.moves(m) && self.masks.insert(Arc::as_ptr(&m.art)));
        let (members, boundary) = match &n.kind {
            NodeKind::Repeat(r) => (r.repeated(), clipping_boundary(r)),
            _ => (n.children().map_or(&[][..], Vec::as_slice), None),
        };
        mask.is_some_and(|m| self.holds_repeater(&m.art, false))
            || members.iter().map(Arc::as_ref).chain(boundary).any(|c| self.reshaped_in(c, scope, around))
    }

    /// Checks mask art for distorted Repeaters and queues the symbols it uses. With `clips`, type in it that
    /// only clips can get a paint.
    fn holds_repeater(&mut self, n: &Node, clips: bool) -> bool {
        let layers = WrittenLayers { hidden: true, non_printing: true, hidden_objects: true, ..WrittenLayers::default() };
        let revealed = Revealed { clear: true, clips };
        instances_in(n, false, revealed, layers, &mut |instance, symbol| self.find_symbol(symbol, Some(Revealed::by(instance).clips)));
        if holds_distorted_repeater(self.d, n, WrittenArt { hidden: true, clear: true, masks: true, nested: true }) {
            return true;
        }
        // The expansion scan follows only the masks taken in by envelopes.
        let mut found = false;
        n.walk_art(&mut |node| {
            found =
                found || node.extras().mask.as_ref().is_some_and(|m| self.masks.insert(Arc::as_ptr(&m.art)) && self.holds_repeater(&m.art, false));
        });
        found
    }

    /// Queues the named symbol's art, `in_mask` as in [`Self::symbols`].
    fn find_symbol(&mut self, name: &str, in_mask: Option<bool>) {
        let d = self.d;
        if self.symbols.insert((name.to_owned(), in_mask))
            && let Some(symbol) = d.symbols.iter().find(|s| s.name == name)
        {
            self.left.push((&symbol.art, in_mask));
        }
    }
}

/// Do the effects of `n` or of anything in it make copies? The art of symbols is not looked at.
pub fn holds_copying_effects(n: &Node) -> bool {
    subtree_makes_copies(n, false)
}

/// About how many objects and path points `n` has once its Transform effects and those of everything in
/// it have made all their copies, counted without making any. A path counts its points once for each fill
/// and stroke. What live objects and symbols make is not counted.
pub fn copied_size(n: &Node) -> usize {
    let copied = |size: usize, effects: &[Effect]| size.saturating_mul(crate::reshape::geometry_copies(effects));
    let points: usize = n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum());
    let rows = n.appearance.items.iter().map(|item| copied(points + 1, item_effects(item))).fold(0, usize::saturating_add);
    let members = n.children().into_iter().flatten().map(|c| copied_size(c)).fold(0, usize::saturating_add);
    copied(rows.max(points + 1).saturating_add(members), &n.appearance.effects)
}

/// Checks whether `n` and everything in it stay as they are when they exceed the plain-object allowance
/// ([`made::in_object`]). A symbol instance uses its own allowance. A group or layer without art of its
/// own to make leaves the decision to each of its members.
fn stays_whole(n: &Node) -> bool {
    match n.kind {
        NodeKind::SymbolInstance { .. } => false,
        NodeKind::Group { .. } | NodeKind::Layer { .. } => needs_own_reshaping(n) || n.clipping_path().is_some_and(|clip| needs_bake(clip)),
        _ => true,
    }
}

/// [`bake_node_inner`] for `n`, within the limit that the objects outside symbols share when it is the
/// outermost one that has it ([`stays_whole`]).
fn bake_within_limit(d: &mut Document, n: &Node) -> Option<Node> {
    if made::starts_object() && stays_whole(n) { bake_limited(d, n) } else { baked_with_lobes(|| bake_node_inner(d, n)) }
}

/// [`bake_within_limit`] for the outermost object that has the limit.
#[inline(never)]
fn bake_limited(d: &mut Document, n: &Node) -> Option<Node> {
    let symbols = d.symbols.len();
    let (out, refused) = made::in_object(|| baked_with_lobes(|| bake_node_inner(d, n)));
    if refused {
        graphics::discard_since(d, symbols);
        leave_out_object(n);
        return None;
    }
    out
}

/// What `bake` makes, marked when an outline in it lost a lobe and the export tracks that
/// ([`mark_baked_lobes`]).
fn baked_with_lobes(bake: impl FnOnce() -> Option<Node>) -> Option<Node> {
    if crate::stroke::tracks_baked_lobe_fallbacks() { baked_tracking_lobes(bake) } else { bake() }
}

/// [`baked_with_lobes`] in an export that tracks the lost lobes. Apart from it, as its frame has room for the
/// object.
#[inline(never)]
fn baked_tracking_lobes(bake: impl FnOnce() -> Option<Node>) -> Option<Node> {
    // A member's fallback belongs to that member, even when its parent also bakes. The object stays out of
    // the pair with it: each function that hands the pair on would keep a copy of the object on the stack.
    let mut baked = None;
    let ((), fallback) = capture_baked_lobes(|| baked = bake());
    if fallback && let Some(art) = &mut baked {
        mark_baked_lobes(art);
    }
    baked
}

/// Marks `art` as baked with a lobe fallback. Apart from [`baked_with_lobes`], as changing the extras of an
/// object takes room for a whole set of them.
#[inline(never)]
fn mark_baked_lobes(art: &mut Node) {
    art.extras_mut().baked_stroke_lobes = true;
}

fn bake_node_inner(d: &mut Document, n: &Node) -> Option<Node> {
    if baking_clipping_path() && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return None;
    }
    let mut out = bake_object(d, n);
    if let Some(out) = &mut out {
        keep_marks(out, n);
    }
    if n.extras().mask.is_some() && bakes_own_mask(n) {
        bake_own_mask(d, n, &mut out);
    }
    out
}

/// Gives `out`, which `n` baked to, what tells that it is a clipping path or intertwined. Apart from
/// [`bake_node_inner`] for the reason of [`mark_baked_lobes`].
#[inline(never)]
fn keep_marks(out: &mut Node, n: &Node) {
    out.set_clipping_path(n.is_clipping_path());
    keep_intertwine_areas(out, n);
}

/// Bakes the art of the opacity mask of `n` in `out`, which `n` baked to (`None` = unchanged), when that
/// still has it.
#[inline(never)]
fn bake_own_mask(d: &mut Document, n: &Node, out: &mut Option<Node>) {
    let Some(mask) = &n.extras().mask else { return };
    let has_it = |out: &Node| out.extras().mask.as_ref().is_some_and(|m| Arc::ptr_eq(&m.art, &mask.art));
    if !out.as_ref().is_none_or(has_it) {
        return;
    }
    let _place = AtPlace::enter_mask(n);
    let Some(art) = with_clipping_path(false, || one_deeper(|| baked_mask_art(d, &mask.art))) else { return };
    if let Some(mask) = out.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|e| e.mask.as_mut()) {
        mask.art = art;
    }
}

/// Type `n` as a group of its painted frame or path and its characters
/// ([`Node::separate_type_path`]), each to be prepared on its own. `None` also when a 3D effect of
/// `n` or of its fills and strokes builds art: the canvas builds that from the frame and the
/// characters together, and the Pathfinder effects of `n` combine its faces. When it builds none, the
/// group leaves those Pathfinder effects out. Type with a 3D effect has its solid built here to find
/// out, apart from the build that draws it and from the room for its copies
/// ([`vectorcraft_doc::live::with_copy_room`]). The Transform effects of type that places no Rasterize image
/// move the art in the image that the group's effects make too.
pub fn separate_type_path(doc: &Document, n: &Node) -> Option<Node> {
    if vectorcraft_doc::live::without_copy_room(|| crate::three_d_bounds_art_in(Some(doc), n)).is_some() {
        return None;
    }
    let mut group = n.separate_type_path()?;
    // A fill or stroke without a paint would make a piece that draws nothing beside those that paint.
    if let Some(frame) = group.children_mut().and_then(|c| c.first_mut())
        && frame.appearance.items.iter().any(paints_when_shown)
        && frame.appearance.items.iter().any(|i| i.paint().is_none())
    {
        Arc::make_mut(frame).appearance.items.retain(|i| !i.paint().is_none());
    }
    if group.extras().object_pieces {
        group.appearance.effects.retain(Effect::goes_on_art);
        group.extras_mut().object_pieces = false;
    }
    if crate::reshape::places_no_image(n) {
        crate::reshape::keep_moving_art(&mut group);
    }
    Some(group)
}

/// Settle the groups of an object's flat pieces in `art` and its opacity masks
/// ([`vectorcraft_doc::NodeExtras::object_pieces`]) for a document, which does not save their mark: a
/// group whose 3D effect builds nothing, or that is in a clipping path, which clips by the flat
/// pieces, loses its visible Pathfinder effects, which would combine those pieces. `clipping` is set
/// for art that is, or is in, a clipping path of the document; the art that a nested clip group
/// clips is in none. Bent type ([`vectorcraft_doc::NodeExtras::bent_type`]) becomes the one object its
/// faces are built from where its own 3D effect builds them, or that of an object around it
/// ([`in_faces`]), in `art` or around the object of `doc` that `art` has the id of. Its outlines stay
/// apart elsewhere. Returns whether bent type became one object: the path in its group then has the
/// group's id, and [`fresh_ids`] gives it one of its own.
pub fn settle_object_pieces(doc: &Document, art: &mut Node, clipping: bool) -> bool {
    settle_object_pieces_in(doc, art, clipping, false)
}

/// [`settle_object_pieces`] of `art` that can be a copy, which `doc` does not hold: `solid` is set
/// when a 3D effect on an object around it builds faces from it ([`builds_faces`]).
pub fn settle_object_pieces_in(doc: &Document, art: &mut Node, clipping: bool, solid: bool) -> bool {
    let bent = holds(art, &is_bent_type);
    // Most art holds none, and keeps the objects it shares.
    if !bent && !holds(art, &is_object_pieces) {
        return false;
    }
    let solid = bent && !clipping && (solid || in_faces(doc, art.id));
    settle(doc, art, clipping, Some(solid))
}

/// [`settle_object_pieces`] of all the art of `d`: its layers, the art of its symbols, patterns and graph
/// designs, and the art mounted on it. The groups that
/// [`Document::placed_as_groups_awaiting_faces`] leaves marked are settled this way.
pub fn settle_document_pieces(d: &mut Document) {
    let from = d.clone();
    let symbols = d.symbols.iter_mut().map(|s| &mut s.art);
    let designs = d.graph_designs.iter_mut().map(|g| &mut g.art);
    let tiles = d.patterns.iter_mut().flat_map(|p| &mut p.art);
    let mounted = d.mounted_art.iter_mut().map(|(art, _)| art);
    for root in d.layers.iter_mut().chain(symbols).chain(designs).chain(tiles).chain(mounted) {
        if holds(root, &is_object_pieces) {
            settle_object_pieces(&from, Arc::make_mut(root), false);
        }
    }
}

/// Is `marked` true of `n`, a member of it or one of their opacity masks?
fn holds(n: &Node, marked: &dyn Fn(&Node) -> bool) -> bool {
    marked(n)
        || n.extras().mask.as_ref().is_some_and(|mask| holds(&mask.art, marked))
        || n.children().into_iter().flatten().any(|child| holds(child, marked))
}

fn is_object_pieces(n: &Node) -> bool {
    n.extras().object_pieces
}

fn is_bent_type(n: &Node) -> bool {
    n.extras().bent_type.is_some()
}

/// Settle `art` ([`settle_object_pieces`]). `bent` tells whether a 3D effect around `art` builds faces
/// from it. With `None`, bent type keeps its marks. Returns whether bent type became one object.
fn settle(doc: &Document, art: &mut Node, clipping: bool, bent: Option<bool>) -> bool {
    let mut one_object = false;
    let asks = art.awaits_faces() || (bent.is_some() && holds(art, &is_bent_type));
    let builds = !clipping && asks && builds_faces(doc, art);
    if art.extras().object_pieces {
        if art.awaits_faces() && !builds {
            art.appearance.effects.retain(Effect::goes_on_art);
        }
        art.extras_mut().object_pieces = false;
    }
    let bent = bent.map(|solid| !clipping && (builds || solid));
    if let Some(solid) = bent
        && is_bent_type(art)
    {
        if solid && let Some(joined) = crate::solids::bent_type::joined(art) {
            *art = joined;
            one_object = true;
        }
        art.extras_mut().bent_type = None;
    }
    if let Some(mask) = art.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        one_object |= settle(doc, Arc::make_mut(&mut mask.art), false, bent.map(|_| false));
    }
    let clip_at = art.clipping_path_index();
    for (index, child) in art.children_mut().into_iter().flatten().enumerate() {
        let clipping = clip_at.map_or(clipping, |at| at == index);
        one_object |= settle(doc, Arc::make_mut(child), clipping, bent.map(|solid| solid && !clipping));
    }
    one_object
}

/// Does a visible 3D effect on `n` itself build faces?
pub fn builds_faces(doc: &Document, n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && crate::is_three_d(&e.id)) && builds_three_d_art(Some(doc), n)
}

/// Does a 3D effect on an object around object `id` of `doc` (a group, a layer, a blend, an envelope
/// or a repeat) build faces from its art?
pub fn in_faces(doc: &Document, id: NodeId) -> bool {
    let Some(around) = doc.ancestry(id) else { return false };
    around.iter().rev().skip(1).filter_map(|id| doc.node(*id)).any(|n| builds_faces(doc, n))
}

/// Adds to `out` the objects in `n`, itself included, that Expand Appearance leaves as they are to
/// keep the faces that a 3D effect around `n` builds from it ([`in_faces`]). The effects of a group,
/// a symbol instance or a live object read its own strokes and fills in the faces, and those of each
/// path it draws in the art ([`reads_other_paint`]). The faces also leave out part of what the art
/// shows ([`shows_more_than_faces`]). With `solids`, for a 3D effect that builds solids
/// ([`crate::is_solid_effect`]), objects that become one object for each of their fills and strokes are
/// listed too ([`splits_solids`]). An object whose expansion makes art of such a member is listed
/// with it. Clipping paths are left out, as are hidden objects unless the steps of a blend can show
/// them. Returns whether `n` is or holds a listed object.
pub fn list_face_readers(doc: &Document, n: &Node, solids: bool, out: &mut HashSet<NodeId>) -> bool {
    let chain = doc.ancestry(n.id).into_iter().flatten().filter_map(|id| doc.node(id));
    let in_blend = hidden_member_states(chain).last().unwrap_or(false);
    let only_shapes = doc.appearance_owner(n).id != n.id;
    (n.visible || in_blend) && list_face_readers_in(doc, n, (solids, MadeArt::Alone, in_blend, only_shapes), out)
}

/// How Expand Appearance makes art of an object that [`list_face_readers`] looks at.
#[derive(Clone, Copy, PartialEq)]
enum MadeArt {
    /// From the object's own appearance, if that expands.
    Alone,
    /// In a group or layer whose geometry effects reshape the outlines of the type in it.
    Reshaped,
    /// In an envelope that becomes art, which makes one shape of its type.
    Bent,
    /// In a symbol instance or another live object that becomes art. Its type becomes outlines.
    Whole,
}

impl MadeArt {
    /// How the members of `n` become art, when `n` does as `self`.
    fn of_members(self, n: &Node) -> Self {
        let shown = n.appearance.effects.iter().any(|e| e.visible && !is_pathfinder(&e.id));
        if matches!(self, Self::Bent | Self::Whole) || (vectorcraft_doc::live::is_live(n) && shown) {
            return if self == Self::Bent || matches!(n.kind, NodeKind::Envelope { .. }) { Self::Bent } else { Self::Whole };
        }
        if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && has_geometry(&n.appearance.effects) { Self::Reshaped } else { self }
    }

    /// Does each path become one object for each of its fills and strokes, whatever its appearance?
    fn splits_paths(self) -> bool {
        matches!(self, Self::Bent | Self::Whole)
    }

    /// Does `n`, if it is type, become outlines with paints of their own? A visible effect or paint of its own
    /// makes outlines of type anywhere. Bent type becomes one object with all its outlines where a 3D
    /// effect builds faces from it ([`settle_object_pieces`]).
    fn outlines_type(self, n: &Node) -> bool {
        let own = || n.appearance.items.iter().any(paints) || n.appearance.effects.iter().any(|e| e.visible && !is_pathfinder(&e.id));
        match self {
            Self::Bent => false,
            Self::Reshaped | Self::Whole => true,
            Self::Alone => own(),
        }
    }
}

/// [`list_face_readers`] of `n`, which becomes art as `made`. `in_blend` is as for [`shows_hidden_members`].
fn list_face_readers_in(
    doc: &Document,
    n: &Node,
    (solids, made, in_blend, only_shapes): (bool, MadeArt, bool, bool),
    out: &mut HashSet<NodeId>,
) -> bool {
    let mut listed =
        shows_more_than_faces(doc, n, solids, made, only_shapes) || places_more_than_faces(doc, n, solids, only_shapes) || reads_other_paint(doc, n);
    if !listed {
        let clip = n.clipping_path_index();
        let within = made.of_members(n);
        // Members of a live object that stays live make no solids of their own.
        let stays = vectorcraft_doc::live::is_live(n) && !within.splits_paths();
        let solids = solids && !stays;
        let only_shapes = only_shapes || vectorcraft_doc::owns_members_appearance(n);
        let in_blend = shows_hidden_members(n, in_blend);
        for (_, c) in n.children().into_iter().flatten().enumerate().filter(|(i, c)| clip != Some(*i) && (c.visible || in_blend)) {
            listed |= list_face_readers_in(doc, c, (solids, within, in_blend, only_shapes), out);
        }
        let joins = vectorcraft_doc::live::is_live(n)
            || n.is_compound_shape()
            || !n.appearance.items.is_empty()
            || n.appearance.effects.iter().any(|e| e.visible);
        if !listed || !joins {
            return listed;
        }
    }
    out.insert(n.id);
    true
}

/// Has `n` fills, strokes or effects of its own that Expand Appearance makes art of, and that the faces
/// of a 3D effect around `n` leave out? Those faces take the geometry effects of `n` itself. They take
/// no other effect of `n`, no effect of its fills and strokes, and no fill or stroke of a group or layer.
/// A 3D effect builds nothing from the image that a raster effect becomes. The own fills and strokes of
/// a live object do not draw, and a compound shape draws one path in its own. The faces draw a brushed
/// stroke as a plain one, and Expand Appearance makes its brush art. `solids` and `made` are as for
/// [`splits_solids`]. With `only_shapes`, an enclosing compound supplies the paint, and type gives it the
/// same shapes as its outlines do.
fn shows_more_than_faces(doc: &Document, n: &Node, solids: bool, made: MadeArt, only_shapes: bool) -> bool {
    if n.is_guide() {
        return false;
    }
    let other = |e: &Effect| e.visible && (crate::is_raster(&e.id) || crate::is_adjustment(&e.id) || crate::is_three_d(&e.id));
    let on_paint = |i: &AppearanceItem| crate::draws_effects(n, i) && i.effects().iter().any(|e| e.visible && !is_pathfinder(&e.id));
    (!n.is_compound_shape() && (has_own_paint(n) || has_pathfinder(n)))
        || n.appearance.effects.iter().any(other)
        || has_crop_marks(n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || (!vectorcraft_doc::live::is_live(n) && n.appearance.items.iter().any(on_paint))
        || (!only_shapes
            && (paints_with_a_brush(n) || (made.outlines_type(n) && paints_type_in_more_than_one_look(n)) || (solids && splits_solids(doc, n, made))))
}

/// Is `n` a path, compound path or compound shape, which draws one path in its own fills and strokes?
fn draws_own_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || n.is_compound_shape()
}

/// Is `n` a path, compound path or compound shape with a brushed stroke that paints? The faces of a 3D
/// effect around it draw that stroke as a plain one.
pub fn paints_with_a_brush(n: &Node) -> bool {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()) && paints(i);
    draws_own_path(n) && n.appearance.items.iter().any(brushed)
}

/// Has `n`, a path, compound path or compound shape of `doc`, more than one fill or stroke that paints?
/// The fills that Don't Fill Open Paths hides do not.
pub fn paints_twice(doc: &Document, n: &Node) -> bool {
    doc.leaf_with_open_fills_hidden(n).appearance.items.iter().filter(|i| paints(i)).nth(1).is_some()
}

/// Does Expand Appearance make a separate object of each of two or more fills and strokes that `n`
/// paints with? Extrude & Bevel and Inflate build a member's solids from its top fill and its strokes, and
/// draw the walls of that fill under its strokes. Revolve builds one surface for each member. Separate objects get
/// a solid each, and their walls go in the order of their depths alone. `made` is how `n` becomes art.
fn splits_solids(doc: &Document, n: &Node, made: MadeArt) -> bool {
    if matches!(n.kind, NodeKind::Text(_)) {
        return made.outlines_type(n) && crate::solids::solid_paints(n).len() > 1;
    }
    // A basic path stays one object, and a compound shape's own paint always becomes art.
    draws_own_path(n) && (made.splits_paths() || n.is_compound_shape() || !n.appearance.is_basic()) && paints_twice(doc, n)
}

/// Would outlining type `n` give the surrounding 3D effect different paints? Its faces use the type's
/// own paints or those of the first painted outline ([`crate::solids::solid_paints`]). The outlines keep
/// each character's paints, with a separate filled path for a stroke under uneven scaling, and have the art of
/// inline graphics and color glyphs. The faces leave out the graphics and the glyphs that are images, and draw other
/// color glyphs in one paint. A painted frame or type path becomes a path of its own, and the faces draw it and the
/// letters in one paint: that of the type, or else that of the frame.
pub fn paints_type_in_more_than_one_look(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    if t.runs.iter().any(|run| run.inline.is_some()) {
        return true;
    }
    let own = n.appearance.items.iter().any(paints);
    let mut looks = t.runs.iter().filter(|run| run.inline.is_none() && !run.text.trim().is_empty()).filter_map(|run| {
        let style = &run.style;
        let stroke = style.has_stroke().then_some((&style.stroke, style.stroke_opacity, style.stroke_width));
        let fill = (!style.fill.is_none()).then_some((&style.fill, style.fill_opacity));
        (stroke.is_some() || fill.is_some()).then_some((fill, stroke))
    });
    let first = looks.next();
    if first.is_some_and(|first| own || looks.any(|look| look != first)) {
        return true;
    }
    // These show whether the characters have a paint or not.
    if n.type_path_shape().is_some_and(|frame| frame.appearance.items.iter().any(paints)) {
        return true;
    }
    if vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.iter().any(|g| g.colour.is_some() || g.image.is_some()) {
        return true;
    }
    let stroked = first.is_some_and(|(_, stroke)| stroke.is_some());
    if !stroked || crate::reshape::is_similarity(t.xf) {
        return false;
    }
    let _marked = crate::reshape::MarkedStrokes::enter();
    let Some(outlined) = crate::outline_text(n) else { return false };
    let mut separate_stroke = false;
    outlined.walk(&mut |c| separate_stroke |= c.path_data().is_some() && c.extras().outlined_text_stroke);
    separate_stroke
}

/// Has `n` a visible effect, with which Expand Appearance makes art of the symbol or the file `n`
/// places, and does an object in that art [`shows_more_than_faces`]? Placed documents count as having one.
/// `solids` and `only_shapes` are as for [`shows_more_than_faces`].
fn places_more_than_faces(doc: &Document, n: &Node, solids: bool, only_shapes: bool) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
        && n.appearance.effects.iter().any(|e| e.visible)
        && draws_with(
            doc,
            n,
            (false, only_shapes),
            &|c, ap, shapes| {
                let own: &Appearance = &c.appearance;
                std::ptr::eq(ap, own) && shows_more_than_faces(doc, c, solids, MadeArt::Whole, shapes)
            },
            0,
            &mut HashMap::new(),
        )
}

/// Has `n`, a group, layer, symbol instance or live object, an effect that reads other strokes or fills
/// in the faces of a 3D effect around it than in its art? Outline Stroke does unless neither `n` nor what
/// it draws has a stroke, when both outline the same default one. A live-effect plug-in gets those strokes
/// and fills, so it can when there are any. A compound shape draws one path in its own fills and strokes.
fn reads_other_paint(doc: &Document, n: &Node) -> bool {
    if n.is_compound_shape() || !(crate::solids::is_container(n) || crate::solids::resolves(n)) {
        return false;
    }
    let effects = &n.appearance.effects;
    let plugin = |e: &Effect| e.visible && vectorcraft_plugins::effect::installed(&e.id).is_some();
    let stroke = |_: &Node, ap: &Appearance, _| ap.stroke().is_some_and(|s| !s.paint.is_none() && s.width > 0.0);
    (crate::reshape::outlines_stroke(effects) && draws_with(doc, n, (false, false), &stroke, 0, &mut HashMap::new()))
        || (effects.iter().any(plugin) && draws_with(doc, n, (false, false), &|_, ap, _| !ap.items.is_empty(), 0, &mut HashMap::new()))
}

/// Does `picked` take `n`, an object it shows or one in the art of a symbol placed in it? `picked` gets
/// each object with its appearance, and type also with that of each run of characters. Guides are
/// skipped. A placed document always counts as taken.
/// `in_blend` is as for [`shows_hidden_members`]. `seen` records the shallowest visit to each symbol,
/// keyed by whether an enclosing compound supplies the paint and by instance when it changes the symbol's art.
fn draws_with(
    doc: &Document,
    n: &Node,
    (in_blend, only_shapes): (bool, bool),
    picked: &dyn Fn(&Node, &Appearance, bool) -> bool,
    symbol_depth: usize,
    seen: &mut HashMap<(String, Option<NodeId>, bool), usize>,
) -> bool {
    if n.is_guide() || (symbol_depth >= MAX_DEPTH && matches!(n.kind, NodeKind::SymbolInstance { .. })) {
        return false;
    }
    if picked(n, &n.appearance, only_shapes) {
        return true;
    }
    match &n.kind {
        NodeKind::Text(t) => t
            .runs
            .iter()
            .any(|run| picked(n, &Appearance::basic(run.style.fill.clone(), run.style.stroke.clone(), run.style.stroke_width), only_shapes)),
        NodeKind::PlacedDocument(_) => true,
        // The members of a compound path draw in its fills and strokes.
        NodeKind::Compound { .. } => false,
        NodeKind::SymbolInstance { symbol, .. } => {
            // An instance with changes to its symbol's art draws other art than the plain ones.
            let changed = !n.extras().symbol_overrides.is_empty();
            let shallowest = seen.entry((symbol.clone(), changed.then_some(n.id), only_shapes)).or_insert(MAX_DEPTH);
            if *shallowest <= symbol_depth {
                return false;
            }
            *shallowest = symbol_depth;
            doc.symbols.iter().find(|s| s.name == *symbol).is_some_and(|s| {
                let art = if changed { Cow::Owned(symbol_overrides::instance_art(&s.art, n)) } else { Cow::Borrowed(&*s.art) };
                draws_with(doc, &art, (false, only_shapes), picked, symbol_depth + 1, seen)
            })
        }
        _ => {
            let hidden = shows_hidden_members(n, in_blend);
            let only_shapes = only_shapes || vectorcraft_doc::owns_members_appearance(n);
            n.children().into_iter().flatten().any(|c| (hidden || c.visible) && draws_with(doc, c, (hidden, only_shapes), picked, symbol_depth, seen))
        }
    }
}

/// Give `art`, the group a document holds in place of `from` (no group or layer), the effects of
/// `from` ([`Node::take_effects_as_group`]), settled ([`settle_object_pieces`]). The visible
/// Pathfinder effects of `from` are among them only where its 3D effect builds faces for them to
/// combine. A 3D effect on the object itself builds those from the members of `art`, one on a fill
/// or stroke from `from`. `clipping` tells whether `art` is, or is in, a clipping path of the
/// document. It is asked only when the answer matters. Bent type keeps its marks: `doc` need not hold
/// an object around `art` whose 3D effect builds faces from it later.
pub fn take_group_effects(doc: &Document, art: &mut Node, from: &Node, clipping: impl FnOnce() -> bool) {
    art.take_effects_as_group(from);
    let combines = !art.appearance.effects.iter().all(Effect::goes_on_art);
    if !combines && !holds(art, &is_object_pieces) {
        return;
    }
    let clipping = clipping();
    if combines && !art.awaits_faces() && (clipping || !builds_three_d_art(Some(doc), from)) {
        art.appearance.effects.retain(Effect::goes_on_art);
    }
    if holds(art, &is_object_pieces) {
        settle(doc, art, clipping, None);
    }
}

/// Give `art`, the art that live object `from` expands to, the effects of `from` as
/// [`take_group_effects`] does. The effects `art` already has, those of a distorted Repeater's
/// boundary, run before them, and the 3D effect builds its faces from what those leave.
pub fn take_live_effects(doc: &Document, art: &mut Node, from: &Node, clipping: bool) {
    let first = std::mem::take(&mut art.appearance.effects);
    art.take_effects_as_group(from);
    art.appearance.effects.splice(0..0, first);
    if holds(art, &is_object_pieces) {
        settle(doc, art, clipping, None);
    }
}

/// Does a visible 3D effect of `n`, or of its fills and strokes, build art? It is measured with the
/// limits it is drawn with. An evaluation around this one is not charged for the art and does not
/// fail for an effect or a stroke outline left incomplete in it, and its room for copies isn't taken
/// by it ([`vectorcraft_doc::live::with_copy_room`]).
pub(crate) fn builds_three_d_art(doc: Option<&Document>, n: &Node) -> bool {
    let refusals = vectorcraft_doc::live::generation_refusals();
    let built = || vectorcraft_doc::live::without_copy_room(|| crate::three_d_bounds_art_in(doc, n)).is_some();
    crate::measuring_effects(|| crate::geometry::with_drawn_outlines(|| vectorcraft_doc::live::without_second_charge(refusals, built)))
}

/// Must `group`, which takes the place of live object `n` and has its effects, have [`Knockout::Off`] to
/// draw as `n` does? The solids of a 3D effect never knock each other out ([`crate::builds_solid`]). A
/// blend whose 3D effect builds nothing from its steps draws them flat, with its own Knockout Group,
/// unless geometry effects reshape it.
pub fn draws_without_knockout(doc: &Document, n: &Node, group: &Node) -> bool {
    crate::builds_solid(n) && (!flat_steps_knock_out(n) || builds_three_d_art(Some(doc), group))
}

/// Do the steps of blend `n` knock each other out where its 3D effect builds nothing from them?
fn flat_steps_knock_out(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. }) && n.knockout != Knockout::Off && !crate::reshape::reshapes_for_drawing(n)
}

/// Does live object `n`, whose 3D effect is to build from its art, draw that art flat with its own
/// Knockout Group ([`draws_without_knockout`])? The live objects in `n` are not asked while `n` is:
/// whether solids are built does not depend on their Knockout Groups, and asking at each level would
/// take twice the time for each blend around.
pub(crate) fn draws_flat_steps(doc: Option<&Document>, n: &Node) -> bool {
    if !flat_steps_knock_out(n) {
        return false;
    }
    let Some(_asked) = Asked::enter() else { return false };
    !builds_three_d_art(doc, n)
}

/// [`builds_three_d_art`] for type `n` that an envelope is to bend. Type in the art of an object that is
/// asked about, such as in a symbol on its faces, is taken to build it, as asking at each level would take
/// twice the time for each object around.
pub(crate) fn bends_with_three_d_art(doc: Option<&Document>, n: &Node) -> bool {
    let Some(_asked) = Asked::enter() else { return true };
    builds_three_d_art(doc, n)
}

thread_local! {
    /// Is an object on this thread asked about ([`Asked`])?
    static ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Held while [`draws_flat_steps`] or [`bends_with_three_d_art`] asks about an object, so that they do
/// not ask about the objects in it.
struct Asked;

impl Asked {
    /// `None` while another is held.
    fn enter() -> Option<Self> {
        if ASKED.replace(true) { None } else { Some(Self) }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        ASKED.set(false);
    }
}

/// Is `n` a blend that has only color adjustments of its own, which it takes on its steps?
fn adjusts_its_steps(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. })
        && has_adjustment(n)
        && !needs_own_reshaping(n)
        && !n.appearance.effects.iter().any(|e| e.visible && is_pathfinder(&e.id))
}

/// Gives `out`, what baking makes of `n`, the areas where `n`, a member of an Intertwine group, is
/// drawn over the other members. They are in document coordinates.
fn keep_intertwine_areas(out: &mut Node, n: &Node) {
    let (area, tiers) = (&n.extras().intertwine, &n.extras().intertwine_tiers);
    if (area.is_some() || !tiers.is_empty()) && (out.extras().intertwine != *area || out.extras().intertwine_tiers != *tiers) {
        let mut e = out.extras_mut();
        (e.intertwine, e.intertwine_tiers) = (area.clone(), tiers.clone());
    }
}

/// `m`, the group of object `n` at `place` and its crop marks ([`crop_marks_art`]), baked.
fn bake_crop_marks(d: &mut Document, n: &Node, mut m: Node, place: Place) -> Node {
    // The export group holds the slice options that describe its link.
    if let Some(slice) = n.slice_for_art()
        && let Some(object) = m.children_mut().and_then(|children| children.first_mut())
    {
        Arc::make_mut(object).extras_mut().slice = None;
        m.extras_mut().slice = Some(slice);
    }
    // The group of the two takes the place of the object.
    let _around = AtPlace::at(place);
    let _members = AtPlace::enter(&m);
    bake_pieces(d, m)
}

/// Does what baking makes count for hidden objects ([`charges_hidden`]) from `n` on?
fn starts_hidden(n: &Node) -> bool {
    if charges_hidden() {
        return false;
    }
    let _showing = Showing::enter(n);
    let _place = AtPlace::enter(n);
    charges_hidden()
}

/// `n` with its geometry effects evaluated (`None` = unchanged); its opacity mask is left to
/// [`bake_node`]. What does not fit in a hidden object leaves the shown art around it as it is made.
fn bake_object(d: &mut Document, n: &Node) -> Option<Node> {
    if starts_hidden(n) { bake_omitted(d, n, bake_shown_or_hidden) } else { bake_shown_or_hidden(d, n) }
}

/// What `bake` makes of `n`, an object that the export omits ([`made::omitted`]).
#[inline(never)]
fn bake_omitted(d: &mut Document, n: &Node, bake: fn(&mut Document, &Node) -> Option<Node>) -> Option<Node> {
    made::omitted(n, || bake(d, n))
}

/// [`bake_object`] for distorted Repeater `n`, charged for what it generates ([`charged_to_repeaters`]).
#[inline(never)]
fn bake_charged(d: &mut Document, n: &Node) -> Option<Node> {
    charged_to_repeaters(n.id, |_| Ok(bake_object(d, n))).ok().flatten()
}

/// [`bake_object`] once a hidden `n` is counted apart. While an object bakes, each object around it keeps the
/// frame of this function and of those down to [`bake_member`] on the stack, up to [`MAX_DRAWN_DEPTH`] times.
/// A frame has room for every [`Node`] that its function names, so what only some objects make is made in
/// functions that are not inlined here.
fn bake_shown_or_hidden(d: &mut Document, n: &Node) -> Option<Node> {
    let faces = FACES.take();
    if crate::group::ends_paths_only(n) {
        return crate::group::taken_from_around(false, || {
            FACES.set(faces);
            bake_object(d, n)
        });
    }
    let _showing = Showing::enter(n);
    // Inside an object the export leaves out, effects are baked but no instance is placed.
    if !UNWRITTEN.with(|c| c.get()) && unwritten(n) {
        UNWRITTEN.with(|c| c.set(true));
        let out = bake_omitted(d, n, bake_node);
        UNWRITTEN.with(|c| c.set(false));
        return out;
    }
    let place = AtPlace::enter(n);
    // A cancelled export leaves the rest of the document as it is: the caller drops the result.
    // A ruler guide draws nothing and stays as it is, last in its layer.
    // An object with nothing to bake but its own mask's art stays as it is here.
    if n.is_ruler_guide() || !(needs_bake(n) || holds_export_art_in_members(n)) || vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    // A distorted Repeater is charged once, whichever of its effects is baked first below.
    let unwritten_repeater = is_distorted_repeater(n) && UNWRITTEN.with(|c| c.get());
    if is_distorted_repeater(n) && can_charge_repeaters() {
        FACES.set(faces);
        return bake_charged(d, n);
    }
    // An instance has the limit on the art of instances.
    if !matches!(n.kind, NodeKind::SymbolInstance { .. }) && makes_copies(n) && made::spent_by_objects() {
        return None;
    }
    let _masks = made::MaskScan::enter(n);
    let own_three_d = crate::has_solid(n) || crate::has_revolve(n);
    // A clipping path clips by the frames of its placed documents, not by their art. An object that
    // only holds members to bake stays as it is, so that a live object is evaluated after them. A
    // blend is evaluated first, since its steps lie between placed documents, not between a baked
    // frame and a placed document. A distorted Repeater that the export leaves out stays live.
    if baking_clipping_path()
        && !unwritten_repeater
        && (needs_own_bake(n) || matches!(n.kind, NodeKind::Blend { .. }))
        && let Some(baked) = bake_placed_frames(d, n, faces)
    {
        return Some(baked);
    }
    // The frame keeps a 3D effect that is only its own past the effects around the type.
    if let Some(baked) = bake_separate_type_path(d, n, faces && own_three_d) {
        return Some(baked);
    }
    let mut blend_steps_refused = false;
    if adjusts_its_steps(n) {
        match bake_blend_steps(d, n, place.0, faces) {
            Ok(Some(baked)) => return Some(baked),
            Ok(None) => {}
            Err(RepeaterRefused) => blend_steps_refused = true,
        }
    }
    // Whether the color adjustments of `n` recolor the art its effects make, rather than `n` itself.
    // Shaded faces that take the place of a rendered image take them as shaded faces do.
    let forced_faces = faces && own_three_d && has_adjustment(n) && !crate::addons::halftone::has_halftone(n);
    let recolors = forced_faces || adjusts_evaluated_art(Some(d), n);
    if let ControlFlow::Break(baked) = bake_generated_art(d, n, place.0, (faces, own_three_d), blend_steps_refused, recolors) {
        return baked;
    }
    // Type, images, symbol instances and live objects: reshaped through their outlines, and so are
    // type whose own fills or strokes have geometry effects and images whose own fills or strokes
    // paint a shape ([`has_item_geometry`]), and symbol instances whose active fill or stroke has a
    // raster effect, which the fills and strokes of their art then carry
    // ([`has_instance_row_raster`]). So is type whose letters a Pathfinder effect combines, and type with
    // such raster effects and inline graphics that its color adjustments recolor. Type that
    // Transform effects only move and copy stays type, moved to each place.
    let through_outlines = || {
        has_geometry(&n.appearance.effects)
            || n.projection().is_some()
            || has_item_geometry(n)
            || has_instance_row_raster(n)
            || n.combines_letters()
            || (recolors && crate::reshape::has_type_row_raster(n))
    };
    if needs_outline(n) && through_outlines() {
        return bake_outlined(d, n, place.0, recolors);
    }
    if let Some(m) = bake_placed_symbol_art(d, n, place.0) {
        return Some(m);
    }
    // A path whose Transform effect copies it with a gradient, or scales its strokes or moves its
    // patterns: each copy an object of its own, so its gradient fits it rather than spanning
    // every copy and its strokes and patterns can differ from the others'.
    if crate::has_transform_art(n) {
        if made::spent() {
            return None;
        }
        if let Some(m) = bake_made(d, n, |d| reshape(Some(d), n, None)) {
            return Some(m);
        }
    }
    bake_evaluated(d, n, place.0, faces, blend_steps_refused, recolors)
}

/// `n`, in a clipping path, with the frames of its placed documents in their place, baked. `None` when it
/// has no placed document.
#[inline(never)]
fn bake_placed_frames(d: &mut Document, n: &Node, faces: bool) -> Option<Node> {
    let framed = n.with_placed_frames(Some(&crate::clip::glyph_runs))?;
    FACES.set(faces);
    Some(bake_object(d, &framed).unwrap_or(framed))
}

/// Type `n` whose frame or path has something to bake, as the group of its parts ([`separate_type_path`]),
/// baked. `None` for any other object.
#[inline(never)]
fn bake_separate_type_path(d: &mut Document, n: &Node, faces: bool) -> Option<Node> {
    if !n.type_path_shape().is_some_and(|shape| needs_bake(&shape)) {
        return None;
    }
    let group = separate_type_path(d, n)?;
    FACES.set(faces);
    let mut baked = bake_node(d, &group).unwrap_or(group);
    // Separation shares the source id; keep it through evaluation for id-seeded effects.
    fresh_ids(d, &mut baked, &mut HashSet::new());
    Some(baked)
}

/// `n` as type moved to each place of its Transform effects ([`moved_type_group`]), or reshaped through its
/// outlines ([`bake_through_outlines`]).
#[inline(never)]
fn bake_outlined(d: &mut Document, n: &Node, place: Place, recolors: bool) -> Option<Node> {
    if let Some(m) = bake_made(d, n, |d| moved_type_group(d, n)) {
        return Some(m);
    }
    let baked = bake_through_outlines(d, n, place, recolors);
    // Without that art, the adjustments recolor the object as it is.
    if baked.is_none() && recolors { copies::adjusted(d, n, None) } else { baked }
}

/// The art that `make` makes to replace `n`, when it fits ([`made::made`]), with its pieces baked.
#[inline(never)]
fn bake_made(d: &mut Document, n: &Node, make: impl FnOnce(&Document) -> Option<Node>) -> Option<Node> {
    let m = made::made(d, n, || make(d))?;
    Some(bake_pieces(d, m))
}

/// [`bake_object`] for `n` with color adjustments that recolor it before its other effects
/// ([`bake_adjustment`]), or with Crop Marks, a Vector Bevel, a Vector Halftone or a 3D effect, whose art takes
/// its place. When `recolors` is set, the adjustments recolor the shaded paths of a Vector Bevel or 3D effect
/// ([`adjusts_evaluated_art`]), or `n` itself when that effect makes none. `place`, `faces` and `steps_refused`
/// are as in [`bake_evaluated`], and `own_three_d` tells whether `n` has a 3D effect of its own. Breaks with
/// what `n` becomes.
#[inline(never)]
fn bake_generated_art(
    d: &mut Document,
    n: &Node,
    place: Place,
    (faces, own_three_d): (bool, bool),
    steps_refused: bool,
    recolors: bool,
) -> ControlFlow<Option<Node>> {
    let recolored_first = |d: &mut Document| match bake_adjustment(d, n, place, (faces, own_three_d), steps_refused) {
        Ok(Some(baked)) => ControlFlow::Break(Some(baked)),
        Err(InstanceArtRefused) => ControlFlow::Break(None),
        Ok(None) => ControlFlow::Continue(()),
    };
    if has_adjustment(n) && !recolors {
        recolored_first(d)?;
    }
    // Crop marks: the object and its marks. The effects around it leave its 3D effect as it is
    // ([`crate::has_paths_only_effects_around`]), so `faces` is not for it, nor for a Vector Halftone.
    if let Some(m) = made::made(d, n, || crop_marks_art(Some(d), n)) {
        return ControlFlow::Break(Some(bake_crop_marks(d, n, m, place)));
    }
    // Vector Bevel or Vector Halftone: the object as generated vector art.
    if let Some(m) = made::made(d, n, || crate::vector_bevel_art(d, n).or_else(|| crate::addons::halftone::halftone_art(d, n))) {
        let m = if recolors { recolored_art(d, n, m) } else { m };
        return ControlFlow::Break(Some(bake_pieces(d, m)));
    }
    let build = if faces { crate::solids::Build::Vector } else { crate::solids::Build::Draw };
    if let Some(m) = made::made(d, n, || crate::rendered::three_d_art(Some(d), n, build)) {
        return ControlFlow::Break(Some(bake_solids(d, n, m, recolors)));
    }
    if recolors && (own_three_d || crate::has_vector_bevel(n)) {
        return recolored_first(d);
    }
    ControlFlow::Continue(())
}

/// `m`, the art that the effects of `n` make of it, recolored by the color adjustments in it and then by
/// those of `n` ([`adjusts_evaluated_art`]).
fn recolored_art(d: &mut Document, n: &Node, m: Node) -> Node {
    let m = with_adjustments_of(n, m);
    crate::adjust::sharing_recolored_images(|| copies::adjusted(d, &m, None)).unwrap_or(m)
}

/// [`bake_object`] for the objects left once the others have their art. Groups and layers: Pathfinder,
/// geometry effects and their own fills and strokes (type that Transform effects only move stays type). The
/// new pieces (results, outlines, copies, the fills' and strokes' art) get ids of their own. When `recolors`
/// is set, their color adjustments recolor those pieces, as on the canvas ([`adjusts_evaluated_art`]), and the
/// members where that art is refused. The instances that the canvas keeps as instances then are baked after
/// that ([`moves_placed_instances`]). `place` and `faces` are those of `n`, and `steps_refused` as in
/// [`bake_adjustment`].
fn bake_evaluated(d: &mut Document, n: &Node, place: Place, faces: bool, steps_refused: bool, recolors: bool) -> Option<Node> {
    // What only some objects have comes in a box: this frame is on the stack for every object around `n`.
    let mut repeaters_refused = false;
    if let Some(m) = bake_own_art(d, n, recolors, &mut repeaters_refused) {
        return Some(*m);
    }
    if recolors && let Some(m) = bake_recolored(d, n, |d, m| bake_unevaluated(d, m, place, (faces, steps_refused), repeaters_refused)) {
        return Some(*m);
    }
    bake_unevaluated(d, n, place, (faces, steps_refused), repeaters_refused)
}

/// The art of its own that `n` has ([`evaluated_art`]), with its pieces baked.
#[inline(never)]
fn bake_own_art(d: &mut Document, n: &Node, recolors: bool, refused: &mut bool) -> Option<Box<Node>> {
    let m = evaluated_art(d, n, recolors, refused)?;
    Some(Box::new(bake_pieces(d, m)))
}

/// `n` recolored by its color adjustments, then baked by `bake`. `None` when they leave it as it is.
#[inline(never)]
fn bake_recolored(d: &mut Document, n: &Node, bake: impl FnOnce(&mut Document, &Node) -> Option<Node>) -> Option<Box<Node>> {
    let m = copies::adjusted(d, n, None)?;
    Some(Box::new(bake(d, &m).unwrap_or(m)))
}

/// The art of its own that `n` has in [`bake_evaluated`], if any, before its pieces are baked. Sets `refused` when
/// the distorted Repeaters in `n` do not fit in that art.
#[inline(never)]
fn evaluated_art(d: &mut Document, n: &Node, recolors: bool, refused: &mut bool) -> Option<Node> {
    let recolored_type = if recolors { with_moved_type_recolored(d, n) } else { None };
    let source = recolored_type.as_ref().unwrap_or(n);
    let placing = recolors && moves_placed_instances(Some(d), n);
    let mut repeaters_refused = false;
    let evaluated = made::made(d, n, || {
        evaluated_container(d, source, placing).unwrap_or_else(|RepeaterRefused| {
            repeaters_refused = true;
            None
        })
    });
    *refused = repeaters_refused;
    let m = evaluated?;
    Some(if recolors { recolored_art(d, n, m) } else { m })
}

/// Group or layer `n`, whose geometry effects are Transform effects that only move, with the color
/// adjustments that type in it has on the object itself applied to that type. [`moved_type`] keeps type
/// without effects as type. `None` when `n` has other effects that make art, and when no type changes.
fn with_moved_type_recolored(d: &mut Document, n: &Node) -> Option<Node> {
    if has_pathfinder(n) || has_own_paint(n) || transform_moves(&geometry_effects(n)).is_none() {
        return None;
    }
    without_type_adjustments(n, &mut |text| copies::adjusted(d, text, None))
}

/// Group or layer `n` without the color adjustments of the type in it that has no other effects and no
/// inline graphics, also in the groups and layers that [`container_keeping_type`] looks into. `recolored`
/// gives that type with them applied, or `None` to leave its colors. Type with inline graphics becomes paths,
/// which its adjustments recolor with the graphics. `None` when `n` holds no such type.
fn without_type_adjustments(n: &Node, recolored: &mut dyn FnMut(&Node) -> Option<Node>) -> Option<Node> {
    let mut m: Option<Node> = None;
    for (i, c) in n.children()?.iter().enumerate() {
        let effects = &c.appearance.effects;
        let only_adjusted = || !effects.is_empty() && effects.iter().all(|e| crate::is_adjustment(&e.id));
        let new = match c.kind {
            NodeKind::Text(_) if only_adjusted() && !has_inline_graphics(c) => {
                let mut text = recolored(c).unwrap_or_else(|| Node::clone(c));
                text.appearance.effects.clear();
                Some(text)
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. }
                if !has_pathfinder(c) && !has_own_paint(c) && !has_geometry(effects) && !crate::exports_three_d(c) =>
            {
                without_type_adjustments(c, recolored)
            }
            _ => None,
        };
        if let Some(new) = new
            && let Some(slot) = m.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = Arc::new(new);
        }
    }
    m
}

/// [`bake_evaluated`] for `n` without art of its own. `repeaters_refused`: the distorted Repeaters in it do
/// not fit in that art.
fn bake_unevaluated(d: &mut Document, n: &Node, place: Place, (faces, steps_refused): (bool, bool), repeaters_refused: bool) -> Option<Node> {
    if repeaters_refused {
        FACES.set(faces && crate::group::reshapes_three_d_members(n));
        return bake_without_repeaters(d, n, place);
    }
    if made::refused() {
        return None;
    }
    if !steps_refused && let Some(m) = bake_live_object(d, n, place, faces) {
        return Some(*m);
    }
    if n.children().is_some() {
        return bake_kept_members(d, n, faces);
    }
    bake_graphics_or_leaf(d, n)
}

/// [`bake_around_repeaters`] for [`bake_unevaluated`], whose frame has no room for the object.
#[inline(never)]
fn bake_without_repeaters(d: &mut Document, n: &Node, place: Place) -> Option<Node> {
    Some(bake_around_repeaters(d, n, place))
}

/// Object `n` without members: type with its inline graphics baked, or the art of [`bake_leaf`].
#[inline(never)]
fn bake_graphics_or_leaf(d: &mut Document, n: &Node) -> Option<Node> {
    graphics::bake_inline_graphics(d, n).or_else(|| bake_leaf(d, n))
}

/// [`bake_members`] for `n`, which stays live when it is a live object. A writer repeats the baked
/// members of a blend or Repeat in the steps and cells it draws. When baking adds objects to them and
/// all of these would pass the limit on what effects may make ([`made`]), `n` stays as it is, with the
/// effects in it live, and is counted for the warning ([`art_left_out`]).
fn bake_kept_members(d: &mut Document, n: &Node, faces: bool) -> Option<Node> {
    // In a box, so that no frame around the members holds the object.
    let m = bake_members(d, n, faces)?;
    if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_)) {
        let drawn = drawn_objects(d, &m);
        if drawn > made::limit() && drawn > drawn_objects(d, n) {
            left_clips::note_left();
            crate::note_incomplete_effect();
            count_left_out_art();
            return None;
        }
    }
    Some(*m)
}

/// How many objects `n` has with its blends and Repeats drawn, and each path of several subpaths counted
/// as the compound path it becomes ([`crate::reshape::compound_members`]). A step of a blend counts as
/// the larger of the keys beside it. The art of enabled opacity masks counts wherever it is drawn, in an
/// export that writes masks. What the export leaves out ([`unwritten`]) counts nothing.
fn drawn_objects(d: &Document, n: &Node) -> usize {
    let drawn = DrawnCount { d, masks: writes_masks(), done: HashMap::new() }.of(n);
    drawn.art.saturating_add(drawn.in_masks).saturating_add(drawn.mask)
}

/// The objects that one draws ([`drawn_objects`]).
#[derive(Clone, Copy)]
struct Drawn {
    /// Those outside opacity masks.
    art: usize,
    /// Those in the masks of its members.
    in_masks: usize,
    /// Those in its own mask, which the steps between it and another key do not have.
    mask: usize,
}

/// Counts for [`drawn_objects`].
struct DrawnCount<'a> {
    d: &'a Document,
    /// Whether the art of masks counts.
    masks: bool,
    /// The counts of the mask art and blends looked into so far, by address: objects can share a mask,
    /// and a blend looks into its keys more than once.
    done: HashMap<*const Node, Drawn>,
}

impl DrawnCount<'_> {
    /// The count of `n`: nothing for what the export leaves out ([`unwritten`]).
    fn of(&mut self, n: &Node) -> Drawn {
        if unwritten(n) { Drawn { art: 0, in_masks: 0, mask: 0 } } else { self.shown(n) }
    }

    /// The count of `n` as an object that the export writes, as it writes the root of a mask.
    fn shown(&mut self, n: &Node) -> Drawn {
        if let Some(done) = self.done.get(&std::ptr::from_ref(n)) {
            return *done;
        }
        let mut mask = 0;
        if let Some(m) = n.extras().mask.as_ref().filter(|m| self.masks && !m.disabled) {
            let art = with_blend(false, || self.shown(&m.art));
            self.done.insert(Arc::as_ptr(&m.art), art);
            mask = art.art.saturating_add(art.in_masks).saturating_add(art.mask);
        }
        let members: Vec<Drawn> = for_members(n, || n.children().into_iter().flatten().map(|c| self.of(c)).collect());
        let mut drawn = Drawn { art: 1 + n.path_data().map_or(0, crate::reshape::compound_members), in_masks: 0, mask };
        for member in &members {
            drawn.art = drawn.art.saturating_add(member.art);
            drawn.in_masks = drawn.in_masks.saturating_add(member.in_masks).saturating_add(member.mask);
        }
        match &n.kind {
            NodeKind::Blend { children, spec } => {
                let steps = vectorcraft_doc::blend::blend_steps(children, spec);
                for ((beside, keys), steps) in members.windows(2).zip(children.windows(2)).zip(steps).filter(|(_, steps)| *steps > 0) {
                    let (from_a, from_b) = for_members(n, || self.masks_in_step(&keys[0], &keys[1]));
                    let sides = [(beside[0].art, from_a), (beside[1].art, from_b)];
                    let (art, masks) = if sides[0].0.saturating_add(from_a) >= sides[1].0.saturating_add(from_b) { sides[0] } else { sides[1] };
                    drawn.art = drawn.art.saturating_add(steps.saturating_mul(art));
                    drawn.in_masks = drawn.in_masks.saturating_add(steps.saturating_mul(masks));
                }
                self.done.insert(std::ptr::from_ref(n), drawn);
            }
            NodeKind::Repeat(spec) => {
                let cells = spec.instances(Some(self.d)).max(1);
                // The cells do not copy a Repeater's boundary, and its masks are not drawn.
                let boundary = spec.boundary().and(members.last());
                let (once, masks) = boundary.map_or((0, 0), |b| (b.art, b.in_masks.saturating_add(b.mask)));
                drawn.art = drawn.art.saturating_sub(once).saturating_mul(cells).saturating_add(once);
                drawn.in_masks = drawn.in_masks.saturating_sub(masks).saturating_mul(cells);
            }
            _ => {}
        }
        drawn
    }

    /// How many objects a step between keys `a` and `b` has in masks where it is nearer to `a`, and where
    /// it is nearer to `b`. The members of keys that pair are made anew without their masks, and so are
    /// paths. Other steps are copies of the nearer key, which lose only its own mask.
    fn masks_in_step(&mut self, a: &Node, b: &Node) -> (usize, usize) {
        let copied = (self.of(a).in_masks, self.of(b).in_masks);
        if copied == (0, 0) || [a, b].iter().all(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })) {
            return (0, 0);
        }
        let Some(pairs) = vectorcraft_doc::blend::member_pairs_of(a, b) else { return copied };
        // A member without a partner grows out of a point, as a copy of itself.
        let pairs = pairs.into_iter().filter_map(|(x, y)| x.or(y).zip(y.or(x)));
        pairs.fold((0, 0), |sum: (usize, usize), (x, y)| {
            let (from_a, from_b) = self.masks_in_step(x, y);
            (sum.0.saturating_add(from_a), sum.1.saturating_add(from_b))
        })
    }
}

/// Looks up a symbol's art with the instance's appearance overrides and fill stain applied.
fn symbol_art_for_bake(d: &Document, n: &Node) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    d.symbols.iter().find(|s| s.name == *symbol).map(|s| symbol_overrides::instance_art(&s.art, n))
}

/// Checks whether instances like this one have already exceeded their allowance.
fn skip_instance_art(instance: bool) -> bool {
    instance && made::instance_allowance_spent()
}

/// Charges the objects that reshaping adds to the symbol's original art.
fn charge_instance_art(art: &Node, symbol: Option<&Node>) -> bool {
    use crate::group::objects_with_copies;
    made::take_for_instance(|| objects_with_copies(art).saturating_sub(symbol.map_or(0, objects_with_copies)))
}

/// Reports a refused instance and restores the nested count if it reserved room.
fn leave_out_instance_art(nested: Option<u64>) {
    if let Some(before) = nested {
        NESTED_NODES.set(before);
    }
    count_left_out_instance();
    crate::note_incomplete_effect();
}

/// The instance's art exceeded its allowance, so the instance stays as it is.
struct InstanceArtRefused;

/// Recolors the object and bakes its effects. A symbol instance's own effects are charged before
/// baking the effects in its recolored art. An instance inside the art of another stays as it is at the
/// depth limit and once the nested art of the export passes [`crate::SYMBOL_ART_MAX_NODES`].
/// `steps_refused`: `n` is a blend whose steps [`bake_blend_steps`] refused.
fn bake_adjustment(
    d: &mut Document,
    n: &Node,
    place: Place,
    (faces, own_three_d): (bool, bool),
    steps_refused: bool,
) -> Result<Option<Node>, InstanceArtRefused> {
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    if skip_instance_art(instance) {
        leave_out_instance_art(None);
        return Err(InstanceArtRefused);
    }
    // Inside the art of another instance, the count from before the art, which counts as it does in
    // [`bake_through_outlines`]. An instance without room costs no copy of its symbol's art.
    let nested = (instance && INSTANCE_DEPTH.get() > 0).then(|| NESTED_NODES.get());
    if let Some(before) = nested {
        let placed = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => d.symbols.iter().find(|s| s.name == *symbol).map_or(0, |s| s.art.count() as u64),
            _ => 0,
        };
        let spent = before.saturating_add(placed);
        let full = spent.saturating_add(NESTED_DROPPED.get()) > crate::SYMBOL_ART_MAX_NODES;
        if full || INSTANCE_DEPTH.get() >= vectorcraft_doc::depth::MAX_DEPTH {
            leave_out_instance_art(None);
            return Err(InstanceArtRefused);
        }
        NESTED_NODES.set(spent);
    }
    let symbol = symbol_art_for_bake(d, n);
    let Some(m) = copies::adjusted(d, n, symbol.clone()) else {
        if let Some(before) = nested {
            NESTED_NODES.set(before);
        }
        return Ok(None);
    };
    if instance && !charge_instance_art(&m, symbol.as_ref()) {
        leave_out_instance_art(nested);
        return Err(InstanceArtRefused);
    }
    if steps_refused {
        // The adjusted keys are baked one by one.
        return Ok(Some(bake_kept_members(d, &m, faces).unwrap_or(m)));
    }
    // The recolored object takes the place of `n`.
    let _around = AtPlace::at(place);
    // Objects of the symbol keep their own 3D effects past the effects around the instance.
    FACES.set(faces && (!instance || own_three_d));
    if !instance {
        return Ok(Some(bake_node(d, &m).unwrap_or(m)));
    }
    let (mut baked, no_room) = bake_instance_art(n, m.clone(), |m| bake_node(d, m));
    if no_room {
        leave_out_instance_art(None);
        // Keep the adjusted colors and leave the effects in the symbol's art live.
        baked = m;
    }
    if nested.is_some() && !instance_art_fits(&baked, nested, false) {
        return Err(InstanceArtRefused);
    }
    own_piece_ids(d, &mut baked);
    Ok(Some(baked))
}

/// Reshapes an object through its outlines and bakes the resulting art, recolored by the color adjustments
/// of `n` when `recolors` is set ([`adjusts_evaluated_art`]).
fn bake_through_outlines(d: &mut Document, n: &Node, place: Place, recolors: bool) -> Option<Node> {
    let symbol = symbol_art_for_bake(d, n);
    // Instances baked inside the art of others stop at the depth limit, or once their art
    // passes the objects one export bakes that way: an instance of a symbol whose art holds
    // instances of itself is kept as it is there. The symbol's art is held in the count while
    // it bakes, so the instances inside it bake only within what is left; the art it bakes to,
    // with what its effects add, then takes its place in the count. When that art does not
    // fit, the instance stays as it is, and the art baked for it, with the art dropped for the
    // instances inside it, still counts against the instances after it.
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let nested = instance && INSTANCE_DEPTH.with(|c| c.get()) > 0;
    let before = NESTED_NODES.with(|c| c.get());
    if nested {
        let count = symbol.as_ref().map_or(0, |a| a.count() as u64);
        let spent = before.saturating_add(count);
        let dropped = NESTED_DROPPED.with(|c| c.get());
        // The same art stops at the depth limit wherever it is baked this deep ([`MaskKey::instances`]).
        if INSTANCE_DEPTH.with(|c| c.get()) >= vectorcraft_doc::depth::MAX_DEPTH {
            return None;
        }
        if spent.saturating_add(dropped) > crate::SYMBOL_ART_MAX_NODES {
            count_left_out_instance();
            return None;
        }
        NESTED_NODES.with(|c| c.set(spent));
    }
    // The Repeaters of an instance are those in its symbol's art. One that a blend's steps can show
    // is baked as written art, also when it is hidden or at 0% opacity.
    let in_blend = instance && (place == Place::InBlend || (place == Place::InKey && n.visible && n.opacity > 0.0));
    let _written = in_blend.then(Written::enter);
    if skip_instance_art(instance) {
        leave_out_instance_art(nested.then_some(before));
        return None;
    }
    // What an instance adds to its symbol's art is charged below ([`charge_instance_art`]).
    let art = || reshape(Some(d), n, symbol.as_ref());
    let evaluate = || if instance { made::placed(n, art) } else { made::made(d, n, art) };
    let source = symbol.as_ref().unwrap_or(n);
    let reshaped = made::within_mask_work(d, source, instance, || with_repeaters_charged(d, n, symbol.as_ref(), evaluate));
    let Some(reshaped) = reshaped else {
        if instance {
            leave_out_instance_art(nested.then_some(before));
        }
        return None;
    };
    let refused = reshaped.is_err();
    if refused && !instance {
        let recolored = if recolors { copies::adjusted(d, n, None) } else { None };
        return Some(bake_around_repeaters(d, recolored.as_ref().unwrap_or(n), place));
    }
    // The art of an instance in perspective, or with effects on its fill or stroke, cannot have them
    // with the Repeaters in it live, so such an instance stays as it is.
    if refused && (n.projection().is_some() || has_item_geometry(n) || has_instance_row_raster(n)) {
        leave_out_instance_art(nested.then_some(before));
        return None;
    }
    // When they do not fit, its art is placed without the instance's own geometry effects, and
    // the Repeaters in it stay live, where a writer finds them. The lost effects fail an
    // evaluation that requires whole ones ([`crate::try_whole_effects`]).
    if refused {
        crate::note_incomplete_effect();
    }
    let _live = refused.then(NoRepeaters::enter);
    let placed = || {
        let (NodeKind::SymbolInstance { symbol: name, xf }, Some(art)) = (&n.kind, &symbol) else { return None };
        let art = if clips_slices() { d.place_symbol_art(name, art, *xf) } else { d.place_symbol_art_unclipped(name, art, *xf) };
        Some(group_of_placed(n, art?))
    };
    let Some(mut m) = reshaped.unwrap_or_else(|_| placed()) else {
        if nested {
            NESTED_NODES.with(|c| c.set(before));
        }
        return None;
    };
    if instance && !refused && !charge_instance_art(&m, symbol.as_ref()) {
        instance_art_fits(&m, nested.then_some(before), true);
        return None;
    }
    if recolors {
        m = recolored_art(d, n, m);
    }
    // Hidden art would bake as art that is left out ([`unwritten`]).
    if in_blend {
        (m.visible, m.opacity) = (true, 1.0);
    }
    // The Repeaters in the opacity mask of refused art can still fit: the caller bakes the mask
    // ([`bake_node_inner`]). A hidden instance keeps its mask as it is, as other hidden objects
    // that are left out do.
    let mut bake = |m: &Node| if refused || (in_blend && !n.visible) { baked_with_lobes(|| bake_object(d, m)) } else { bake_node(d, m) };
    let (mut baked, no_room) = if instance { bake_instance_art(n, m, bake) } else { (bake(&m).unwrap_or(m), false) };
    if in_blend {
        (baked.visible, baked.opacity) = (n.visible, n.opacity);
    }
    if !instance_art_fits(&baked, nested.then_some(before), no_room) {
        return None;
    }
    own_piece_ids(d, &mut baked);
    if refused {
        // As in [`bake_around_repeaters`]: the canvas draws the art with them.
        count_kept_effects(d, &baked, AtPlace::in_blend());
        baked.appearance.effects.clone_from(&n.appearance.effects);
        // The mask art as `n` has it, which the caller knows it by.
        if let Some(mask) = &n.extras().mask {
            baked.extras_mut().mask = Some(mask.clone());
        }
    }
    Some(baked)
}

/// Is there room for `baked`, the art of an object with effects of its own? `nested`, for an instance
/// inside the art of another: [`NESTED_NODES`] before the art, which then counts there. `no_room`: the
/// objects made in the art of an instance did not fit ([`made::in_instance`]). Art without room counts as
/// dropped, and its instance as left out.
fn instance_art_fits(baked: &Node, nested: Option<u64>, no_room: bool) -> bool {
    let mut fits = !no_room;
    if let Some(before) = nested {
        let count = baked.count() as u64;
        let (spent, dropped) = (before.saturating_add(count), NESTED_DROPPED.get());
        fits &= spent.saturating_add(dropped) <= crate::SYMBOL_ART_MAX_NODES;
        NESTED_NODES.set(if fits { spent } else { before });
        if !fits {
            NESTED_DROPPED.set(dropped.saturating_add(count));
        }
    }
    if no_room {
        crate::note_incomplete_effect();
    }
    if !fits {
        count_left_out_instance();
    }
    fits
}

/// Live object `n` baked whole: a distorted Repeater, or a blend, an envelope or a Repeat whose contents
/// have something to bake. `None` for one that stays live, as one that does not fit in
/// [`REPEATER_LEFT`] does.
#[inline(never)]
fn bake_live_object(d: &mut Document, n: &Node, place: Place, faces: bool) -> Option<Box<Node>> {
    if let Some(m) = bake_distorted_repeater(d, n) {
        return Some(Box::new(m));
    }
    if matches!(n.kind, NodeKind::Blend { .. }) {
        return bake_blend_steps(d, n, place, faces).ok().flatten().map(Box::new);
    }
    bake_live_contents(d, n, place, faces).map(Box::new)
}

/// Compound path `n` without the effects that its members carry, which draw nothing: it paints the members'
/// outlines as they are stored ([`Node::stroke_path`]), and a member that an effect makes a group would leave no
/// outline. In a clipping path, whose region some of those effects reshape ([`bake_clip`]), `n` stays as it is.
#[inline(never)]
fn without_member_effects(n: &Node) -> Box<Node> {
    let mut m = boxed_copy(n);
    if baking_clipping_path() {
        return m;
    }
    let carries = |c: &Node| !c.appearance.effects.is_empty() || c.appearance.items.iter().any(|i| !i.effects().is_empty());
    for c in m.children_mut().into_iter().flatten().filter(|c| carries(c)) {
        let appearance = &mut Arc::make_mut(c).appearance;
        appearance.effects.clear();
        for item in &mut appearance.items {
            item.effects_mut().clear();
        }
    }
    m
}

/// [`bake_object`] for `n`, an object with members and without art of its own in their place: `n` with its
/// members baked, or a compound path without their effects ([`without_member_effects`]). Returns `None` if the
/// blend's steps group exceeds [`STEP_ROOM`]. `faces` is the [`FACES`] of `n`. In an envelope, type is baked
/// without a frame that only its Crop Marks draw, as the envelope bends it.
fn bake_members(d: &mut Document, n: &Node, faces: bool) -> Option<Box<Node>> {
    let _frames = MarkedFramesLeftOut::for_members_of(n);
    if matches!(n.kind, NodeKind::Compound { .. }) {
        let reshaped = has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| has_geometry(item_effects(i)));
        return if reshaped { bake_boxed_leaf(d, n) } else { Some(without_member_effects(n)) };
    }
    // Members that give their shaded faces are baked first: what the clipping path paints does not.
    let mut m = boxed_copy(n);
    let clip = n.clipping_path_index();
    if faces && crate::group::reshapes_three_d_members(n) {
        for (_, c) in m.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            FACES.set(true);
            *c = bake_member(d, n, c);
        }
    }
    if n.clips()
        && let Some(m) = bake_clip_art(d, &m)
    {
        return Some(m);
    }
    let ch = m.children().cloned().unwrap_or_default();
    // A clipping path takes the geometry effects in it as the canvas clips by it, those of a
    // compound path's paths before the compound path's own ([`bake_clip`]). The symbol instances in
    // it stay as they are.
    let step_group = STEP_ROOM.get().is_some_and(|(id, _)| n.id == id);
    // A loop, as an iterator's functions would stay on the stack under the members too.
    let mut baked = Vec::with_capacity(ch.len());
    for (i, c) in ch.iter().enumerate() {
        if unused_content(n, i, c) {
            baked.push(c.clone());
            continue;
        }
        let member = if Some(i) == clip { bake_clip_member(d, c) } else { bake_member(d, n, c) };
        let member = if unused_content(n, i, &member) { c.clone() } else { member };
        if step_group {
            if made::refused() {
                // The steps after this one are not made.
                STEP_ROOM.set(None);
            }
            let (id, room) = STEP_ROOM.get()?;
            let room = room.checked_sub(member.count_with_masks());
            STEP_ROOM.set(room.map(|room| (id, room)));
            room?;
        }
        baked.push(member);
    }
    if let Some(ch) = m.children_mut() {
        *ch = baked;
    }
    Some(m)
}

/// A copy of `n` in a box. Apart from [`bake_members`], whose frame needs no room for the object then.
#[inline(never)]
fn boxed_copy(n: &Node) -> Box<Node> {
    Box::new(n.clone())
}

/// [`bake_leaf`] in a box, apart from [`bake_members`] as [`boxed_copy`] is.
#[inline(never)]
fn bake_boxed_leaf(d: &mut Document, n: &Node) -> Option<Box<Node>> {
    bake_leaf(d, n).map(Box::new)
}

/// Member `c` of `n`, baked. Apart from [`bake_members`], whose frame needs no room for the object then.
#[inline(never)]
fn bake_member(d: &mut Document, n: &Node, c: &Arc<Node>) -> Arc<Node> {
    let baked = for_members(n, || one_deeper(|| bake_node(d, c)));
    shared_or(baked, c)
}

/// `baked` as a member, or `c` without it. Apart from [`bake_member`], as the object is copied once more here.
#[inline(never)]
fn shared_or(baked: Option<Node>, c: &Arc<Node>) -> Arc<Node> {
    baked.map_or_else(|| c.clone(), Arc::new)
}

/// Clipping path `c` of a clip group, baked ([`bake_clip`]) and still its clipping path.
#[inline(never)]
fn bake_clip_member(d: &mut Document, c: &Arc<Node>) -> Arc<Node> {
    let baked = with_clip_of_group(c, || baked_with_lobes(|| bake_clip(d, c)));
    let mut baked = baked.map_or_else(|| c.clone(), Arc::new);
    if !baked.is_clipping_path() {
        Arc::make_mut(&mut baked).set_clipping_path(true);
    }
    baked
}

/// Clip group or clipping layer `n` whose clipping path is type to bake, or draws art outside the region it
/// clips to, baked with that type or art apart. `None` for any other object.
#[inline(never)]
fn bake_clip_art(d: &mut Document, n: &Node) -> Option<Box<Node>> {
    if let Some(m) = clip_group_with_type_clip(d, n) {
        return Some(Box::new(m));
    }
    let m = region_and_paint(d, n)?;
    Some(Box::new(bake_pieces(d, m)))
}

/// Group or layer `n` as plain art, with the type that its Transform effects only move kept as type
/// ([`container_keeping_type`], [`evaluate_container`]). Its geometry and Pathfinder effects take the
/// distorted Repeaters in it into that art, so these are charged ([`with_repeaters_charged`]). Fills
/// and strokes of its own alone leave them live: the copies made to measure what those paint
/// ([`crate::group::member_shapes`]) are not charged. With `placing`, the images of the members are
/// placed as on the canvas ([`crate::drawn_container`]).
fn evaluated_container(d: &Document, n: &Node, placing: bool) -> Result<Option<Node>, RepeaterRefused> {
    let evaluated = |evaluate: &dyn Fn() -> Option<Node>| if placing { placing_images(evaluate) } else { evaluate() };
    let keeping_type = || {
        evaluated(&|| {
            // Without type that stays type, [`evaluate_container`] makes the copies again.
            let (art, incomplete) = crate::trial_effects(|| vectorcraft_doc::live::dropping_unused_copies(|| container_keeping_type(d, n)));
            if incomplete && art.is_some() {
                crate::note_incomplete_effect();
            }
            art
        })
    };
    let whole = || evaluated(&|| evaluate_container(Some(d), n));
    let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    if !container || !(has_pathfinder(n) || has_geometry(&n.appearance.effects)) {
        return Ok(keeping_type().or_else(whole));
    }
    if let Some(art) = with_repeaters_charged(d, n, None, keeping_type)? {
        return Ok(Some(art));
    }
    with_repeaters_charged(d, n, None, whole)
}

/// Group or layer `n` of `d`, whose own geometry or Pathfinder effects, fills or strokes draw its members,
/// as [`bake_document`] evaluates it, but with the images that its members' Transform effects move
/// ([`crate::rasterize_stage`]) placed as on the canvas ([`crate::drawn_container`]): the paths they are
/// made of, with those effects still on them. The members keep the ids they have on the canvas, so
/// several can share one. One with Crop Marks is the group of `n` without them and the marks. `None` for
/// any other object ([`draws_members`]) or when the group exceeds a shared generation allowance
/// ([`evaluating_before_raster`]). The export then warns, and the later bake evaluates the group.
pub fn drawn_container_before_raster(d: &Document, n: &Node) -> Option<Node> {
    if !draws_members(n) || vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let _budget = RepeaterBudget::enter();
    let _showing = Showing::enter(n);
    let _place = AtPlace::enter(n);
    let counting = COUNTING.replace(true);
    // The work done for a refused group stays charged, which bounds the work for all of them.
    let evaluate = || {
        if has_crop_marks(n) {
            return crop_marks_art(Some(d), n);
        }
        let evaluated = || match evaluated_container(d, n, true) {
            Ok(art) => art,
            Err(RepeaterRefused) => {
                GROUP_EFFECTS_LOST.with(|c| c.set(c.get() + 1));
                None
            }
        };
        baked_with_lobes(|| crate::drawing_three_d_members(false, evaluated))
    };
    let art = if made::starts_object() {
        let (art, refused) = made::in_object(|| made::made(d, n, evaluate));
        // The later bake can still apply the effects of `n`, but to the images of its members in place of
        // their paths.
        if refused {
            leave_out_object(n);
            None
        } else {
            art
        }
    } else {
        evaluate()
    };
    COUNTING.set(counting);
    art
}

/// Is `n` a group or layer whose own geometry or Pathfinder effects, fills or strokes draw its members,
/// without a 3D effect or Vector Halftone, which make art of another kind of them?
pub fn draws_members(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && (has_pathfinder(n) || has_own_paint(n) || has_geometry(&n.appearance.effects))
        && !(crate::has_solid(n) || crate::has_revolve(n) || crate::addons::halftone::has_halftone(n))
}

/// Run `f`, which evaluates groups and layers of one document with [`drawn_container_before_raster`]
/// before an export bakes it. Their distorted Repeaters, nested symbol art and plain objects share
/// the corresponding allowances for this evaluation. The bake after it has its own.
pub fn evaluating_before_raster<T>(f: impl FnOnce() -> T) -> T {
    let _budget = RepeaterBudget::enter();
    let _reached = ReachedBefore::enter();
    let before = nested_counts();
    restore_nested((0, 0));
    let out = f();
    restore_nested(before);
    out
}

/// The work allowances and accounting that bound staging before raster effects.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct RasterStagingWork {
    repeaters: Option<usize>,
    discarded_steps: usize,
    hidden_repeaters: usize,
    nested: (u64, u64),
    made: made::Counts,
    placed: u64,
}

/// Snapshot the work state before preparing a shared opacity mask.
pub fn raster_staging_work() -> RasterStagingWork {
    RasterStagingWork {
        repeaters: REPEATER_LEFT.get(),
        discarded_steps: DISCARDED_STEPS_LEFT.get(),
        hidden_repeaters: HIDDEN_REPEATERS.get(),
        nested: nested_counts(),
        made: made::Counts::now(),
        placed: PLACED_NODES.get(),
    }
}

/// The group effects and artwork the raster staging pass has reported as left out.
pub fn raster_staging_losses() -> (u64, u64, u64) {
    (GROUP_EFFECTS_LOST.get(), ART_LOST.get(), LEFT_OUT.get())
}

/// Keep export loss reports only when the attempt succeeds.
pub(crate) fn keeping_retained_losses<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let (group_effects, art, refusals) = raster_staging_losses();
    let kept = GROUP_EFFECTS_KEPT.get();
    let (result, clip_loss) = left_clips::noting_left(attempt);
    if result.is_err() {
        GROUP_EFFECTS_LOST.set(group_effects);
        GROUP_EFFECTS_KEPT.set(kept);
        ART_LOST.set(art);
        LEFT_OUT.set(refusals);
    } else if clip_loss {
        left_clips::note_left();
    }
    result
}

/// Attribute the same losses to another use of shared artwork prepared with identical allowances.
pub fn replay_raster_staging_losses((group_effects, art, refusals): (u64, u64, u64)) {
    GROUP_EFFECTS_LOST.set(GROUP_EFFECTS_LOST.get().saturating_add(group_effects));
    ART_LOST.set(ART_LOST.get().saturating_add(art));
    LEFT_OUT.set(LEFT_OUT.get().saturating_add(refusals));
}

/// Group, layer or live object `n`, whose distorted Repeaters do not fit in what the export may
/// generate ([`RepeaterRefused`]), with everything but its own geometry and Pathfinder effects
/// baked. Those Repeaters stay live, also in the art that takes the place of an instance in `n`
/// ([`placed_symbol_art`]). A group's or layer's own fills and strokes become art that
/// paints its members as they are, a compound shape's members too, as when a Pathfinder effect has
/// too much art. An object with no such paint keeps its effects, or stays a compound shape: writers
/// write its members without them, and the canvas draws it with them. One that loses them is counted
/// ([`group_effects_left_out`]), and either fails an evaluation that requires whole effects
/// ([`crate::try_whole_effects`]). `place`: where `n` is.
#[inline(never)]
fn bake_around_repeaters(d: &mut Document, n: &Node, place: Place) -> Node {
    crate::note_incomplete_effect();
    if has_own_paint(n) && SHOWS.with(std::cell::Cell::get) != Shows::Hidden {
        GROUP_EFFECTS_LOST.with(|c| c.set(c.get() + 1));
    }
    let compound_shape = n.is_compound_shape();
    let mut m = n.clone();
    m.appearance.effects.retain(|e| !crate::is_geometry(&e.id) && !is_pathfinder(&e.id));
    if compound_shape {
        m.extras_mut().compound_shape = false;
    }
    let _live = NoRepeaters::enter();
    let in_blend = AtPlace::in_blend();
    let _around = AtPlace::at(place);
    let mut m = bake_object(d, &m).unwrap_or(m);
    if !has_own_paint(n) {
        count_kept_effects(d, &m, in_blend);
        m.appearance.effects.clone_from(&n.appearance.effects);
        if compound_shape {
            m.extras_mut().compound_shape = true;
        }
    }
    m
}

/// Counts `baked`, the art of an object that keeps its geometry and Pathfinder effects live because the
/// distorted Repeaters in it do not fit, when a writer finds none in it: they are in the art of an
/// instance that stays ([`group_effects_kept`]). `in_blend`: the object is in a blend that draws.
fn count_kept_effects(d: &Document, baked: &Node, in_blend: bool) {
    let written = WrittenArt { hidden: writes_hidden(), ..WrittenArt::default() };
    if SHOWS.get() != Shows::Hidden && !UNWRITTEN.get() && !holds_repeater(d, baked, in_blend, written) {
        GROUP_EFFECTS_KEPT.set(GROUP_EFFECTS_KEPT.get() + 1);
    }
}

/// Does `c`, clipping type or a group of it ([`Node::clips_as_type`]), have geometry effects or a
/// perspective: its own, its fills' or strokes', its frame's, or those of shown type in the group?
fn clipping_type_bakes(c: &Node) -> bool {
    has_geometry(&c.appearance.effects)
        || c.projection().is_some()
        || has_item_geometry(c)
        || c.type_path_shape().is_some_and(|frame| needs_bake(&frame))
        || matches!(&c.kind, NodeKind::Group { children, clip: false } if children.iter().any(|c| c.visible && clipping_type_bakes(c)))
}

/// Clip group or clipping layer `n` whose clipping path is type, or a group of it
/// ([`Node::clips_as_type`]), with geometry effects (its own, its
/// fills' or strokes', its frame's, or a perspective), baked as the canvas draws it: the type becomes a
/// clipping path of the region the canvas clips to ([`crate::clip_outline`]). Frame artwork paints
/// once behind that clip. The character fills (with their
/// effects baked) paint behind the clipped art inside the clip, and its strokes paint over it
/// outside the clip, in a group that `n` becomes with its clip group inside ([`Node::clip_paint`]).
/// The other members are baked as usual, with ruler guides kept last outside the glyph clip.
/// In a clipping path, only the glyph region clips, even when it is empty. Otherwise, an empty
/// glyph region keeps only frame artwork and guides. `None` when no baking applies.
fn clip_group_with_type_clip(d: &mut Document, n: &Node) -> Option<Node> {
    let (text, rest) = vectorcraft_doc::split_clipping_path(n.children().filter(|_| n.clips())?)?;
    if !text.clips_as_type() || !clipping_type_bakes(text) {
        return None;
    }
    let clipping = baking_clipping_path();
    let copies = |clip: &Node| {
        let makes = crate::reshape::geometry_makes_copies(&text.appearance.effects);
        clip.path_data().filter(|_| makes).map_or(0, crate::reshape::compound_members)
    };
    let clip = match clip_region_path(text) {
        // The copies of the type are subpaths of the region, as those of a path are ([`bake_clip`]).
        Some(clip) if !made::reserve(copies(&clip)) => return None,
        Some(clip) => clip,
        None if clipping => {
            let mut empty = Node::path(text.id, PathData::default(), Appearance::default());
            empty.set_clipping_path(true);
            (empty.name, empty.visible) = (text.name.clone(), text.visible);
            let _ = empty.take_text_wrap(text);
            empty
        }
        None => {
            let separated = crate::separate_type_clip(n)?;
            let mut baked = bake_node(d, &separated).unwrap_or(separated);
            fresh_ids(d, &mut baked, &mut std::collections::HashSet::new());
            return Some(baked);
        }
    };
    let mut paint = if clipping { Default::default() } else { text.clip_paint_kept(true) };
    if matches!(text.kind, NodeKind::Group { .. }) {
        paint.keep_shared_stroke_links();
    }
    keep_stroke_link(&mut paint.stroke, paint.fill.is_some());
    // The type's fills and strokes as art: baked with the type's id, as the renderer draws them,
    // then given ids of their own.
    let mut seen = std::collections::HashSet::from([n.id, text.id]);
    let mut art = |d: &mut Document, part: Option<Node>| {
        part.map(|p| {
            let mut a = bake_node(d, &p).unwrap_or(p);
            a.set_clipping_path(false);
            fresh_ids(d, &mut a, &mut seen);
            Arc::new(a)
        })
    };
    let background = art(d, paint.background);
    let fill = art(d, paint.fill);
    let stroke = art(d, paint.stroke);
    let mut members: Vec<Arc<Node>> =
        std::iter::once(Arc::new(clip)).chain(fill).chain(rest.map(|c| bake_node(d, c).map(Arc::new).unwrap_or_else(|| c.clone()))).collect();
    let mut m = n.clone();
    if background.is_none() && stroke.is_none() {
        if let Some(ch) = m.children_mut() {
            *ch = members;
        }
        return Some(m);
    }
    // Keep guides at the outer level after frame artwork, the glyph clip and character strokes.
    let guides = members.split_off(Node::guide_run_start(&members));
    let mut inner = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
    move_clip_appearance(n.extras().clip_wrapper, &mut m, &mut inner);
    match &mut m.kind {
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
            *children = background.into_iter().chain(std::iter::once(Arc::new(inner))).chain(stroke).chain(guides).collect();
            *clip = false;
        }
        _ => return None,
    }
    Some(m)
}

/// Clipping path `c` of a clip group, one level below it, baked with the geometry effects in it
/// applied first as the canvas clips by it ([`crate::clip::clip_for_bake`]); the pieces it is then
/// made of get ids of their own. A clip with such effects that depends on a distorted Repeater is
/// charged once for all of this, as the applied clip can still hold the Repeater. Without them each
/// Repeater in it is charged for itself, so one that is refused leaves the others baked. `None` when
/// nothing changes it or the Repeater allowance refuses it.
fn bake_clip(d: &mut Document, c: &Node) -> Option<Node> {
    if !crate::clip::clip_bakes_geometry(c) {
        return one_deeper(|| bake_node(d, c));
    }
    let mut bake = || {
        if made::spent() {
            return None;
        }
        let Some(a) = made::within_work(c, || crate::clip::clip_for_bake(c)) else { return one_deeper(|| bake_node(d, c)) };
        // Its copies are subpaths of one path, which counts as one object after this. What a distorted
        // Repeater in it generates is charged already.
        let added = || crate::group::objects_with_copies(&a).saturating_sub(crate::group::objects_with_copies(c));
        if !(if crate::clip::clips_by_distorted_repeater(c) { made::take(added) } else { made::reserve(added()) }) {
            return None;
        }
        let mut a = one_deeper(|| bake_node(d, &a)).unwrap_or(a);
        fresh_ids(d, &mut a, &mut HashSet::new());
        Some(a)
    };
    let charged = can_charge_repeaters() && crate::clip::clips_by_distorted_repeater(c);
    if charged { charged_to_repeaters(c.id, |_| Ok(bake())).ok().flatten() } else { bake() }
}

/// Clip group or clipping layer `n` whose clipping path draws art that is not part of the region it
/// clips to ([`crate::clip::clip_draws_art`]), with a clipping path of that region alone and what
/// the clipping path paints as art, its effects still live ([`crate::reshape::separate_clip`]).
/// One that paints the copies of a Transform effect as separate objects ([`clip_paints_copies`]) is
/// separated too ([`copies_beside_clip`]). `None` for any other object.
fn region_and_paint(d: &Document, n: &Node) -> Option<Node> {
    if crate::clip::clip_draws_art(n.clipping_path()?) { crate::reshape::separate_clip(n) } else { copies_beside_clip(d, n) }
}

/// Clip group or clipping layer `n`, whose clipping path [`clip_paints_copies`], with a clipping
/// path of the region it clips to and its fills and strokes beside it as art, their effects still
/// live. The clipping path keeps the text wrap options. A group around the fills, or around the
/// strokes when there are no fills, has its name and attributes, so they are written once for all
/// the copies. `None` for any other object and when there is nothing to clip by.
fn copies_beside_clip(d: &Document, n: &Node) -> Option<Node> {
    let (first, rest) = vectorcraft_doc::split_clipping_path(n.children().filter(|_| n.clips())?)?;
    if !clip_paints_copies(first) {
        return None;
    }
    let mut clip = clip_region_path(first)?;
    clip.name = None;
    let mut paint = first.clip_paint();
    keep_stroke_link(&mut paint.stroke, paint.fill.is_some());
    for part in [&mut paint.fill, &mut paint.stroke].into_iter().flatten() {
        part.set_clipping_path(false);
        part.name = None;
    }
    let has_fill = paint.fill.is_some();
    let fill = paint.fill.map(|p| Arc::new(identified(p, first.name.clone())));
    let stroke = paint.stroke.map(|p| Arc::new(identified(p, first.name.clone().filter(|_| !has_fill))));
    let members: Vec<_> = std::iter::once(Arc::new(clip)).chain(fill).chain(rest.cloned()).collect();
    let mut m = n.clone();
    if stroke.is_none() {
        *m.children_mut()? = members;
        return Some(m);
    }
    // In a knockout group the canvas draws a clip group and its clipping path's strokes as one
    // element, whose clipped members knock each other out.
    if m.knockout == Knockout::Neutral && (knocked_out_in(d, n) || knocked_out_in_definition(d, n)) {
        m.knockout = Knockout::On;
    }
    Some(crate::reshape::wrap_clip(n, m, members, None, stroke))
}

/// `part`, or when it has attributes or there is a `name`, a group of `part` that has them instead,
/// with its slice options for replacement art.
fn identified(mut part: Node, name: Option<String>) -> Node {
    if name.is_none() && part.extras().attrs.is_none() {
        return part;
    }
    let attrs = part.extras_mut().attrs.take();
    let slice = if part.slice_for_art().is_some() { part.extras_mut().slice.take() } else { None };
    let mut group = Node::group(part.id, vec![Arc::new(part)]);
    group.name = name;
    group.extras_mut().attrs = attrs;
    group.extras_mut().slice = slice;
    group
}

/// When `knocked_out` is true, preserve how a neutral clip group `n` draws after separation
/// ([`crate::expand_clipping`]): the outer group `apart` keeps the clipping path's strokes and
/// clipped art together as one element, and its inner clip group knocks out its members.
pub fn keep_knockout_element(n: &Node, knocked_out: bool, apart: &mut Node) {
    if n.knockout != Knockout::Neutral || apart.clips() || !knocked_out {
        return;
    }
    apart.knockout = Knockout::Off;
    if let Some(at) = crate::reshape::painted_clip_inner_at(apart)
        && let Some(inner) = apart.children_mut().and_then(|parts| parts.get_mut(at))
    {
        Arc::make_mut(inner).knockout = Knockout::On;
    }
}

/// Do the groups and layers around `n` in `d`, or the page, make it an element of a knockout group?
/// `false` for an object that is not in the layers of `d`.
fn knocked_out_in(d: &Document, n: &Node) -> bool {
    let Some(around) = d.ancestry(n.id) else { return false };
    around.iter().filter(|id| **id != n.id).filter_map(|id| d.node(*id)).fold(d.in_knockout_page(n.id), |on, a| a.knocks_out(on))
}

/// Do the groups around `n` in the art of a symbol, a pattern or an opacity mask of `d` make it an
/// element of a knockout group there? What is around the object that shows that art does not reach
/// into it. `false` for an object in the layers of `d`, and when the art of symbols is not placed.
fn knocked_out_in_definition(d: &Document, n: &Node) -> bool {
    if d.ancestry(n.id).is_some() {
        return false;
    }
    let placing = PLACING.with(|p| p.borrow().clone());
    placing.is_some_and(|p| p.clip_elements.get_or_init(|| definition_clip_elements(d)).contains(&n.id))
}

/// The ids of the clip groups in the art of the symbols, patterns and opacity masks of `d` that are
/// elements of a knockout group there.
fn definition_clip_elements(d: &Document) -> HashSet<NodeId> {
    /// Adds those in `art`, itself such an element when `on` is true. `defined`: `art` is not in a layer.
    fn add(art: &Node, on: bool, defined: bool, out: &mut HashSet<NodeId>, seen_masks: &mut HashSet<*const Node>) {
        if on && defined && art.clips() {
            out.insert(art.id);
        }
        let inside = art.knocks_out(on);
        art.children().into_iter().flatten().for_each(|c| add(c, inside, defined, out, seen_masks));
        if let Some(mask) = art.extras().mask.as_deref().filter(|mask| seen_masks.insert(Arc::as_ptr(&mask.art))) {
            add(&mask.art, false, true, out, seen_masks);
        }
    }
    let mut out = HashSet::new();
    let mut seen_masks = HashSet::new();
    let symbols = d.symbols.iter().map(|s| &s.art);
    let tiles = d.patterns.iter().flat_map(|p| &p.art);
    symbols.chain(tiles).for_each(|art| add(art, false, true, &mut out, &mut seen_masks));
    d.layers.iter().for_each(|layer| add(layer, false, false, &mut out, &mut seen_masks));
    out
}

/// Does the canvas draw the fills or strokes of `clip`, the clipping path of a clip group, through
/// art of separate objects ([`crate::has_transform_art`]), such as the copies of a Transform effect
/// that each fit a gradient? A path marked as a clipping path paints its copies as one path. `false`
/// with Transform Patterns or Scale Strokes & Effects on ([`crate::has_transform_options`]).
fn clip_paints_copies(clip: &Node) -> bool {
    let unmarked = matches!(clip.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. });
    if !unmarked || !crate::clip_has_effects(clip) || crate::has_transform_options(clip) {
        return false;
    }
    let paint = clip.clip_paint();
    [&paint.fill, &paint.stroke].into_iter().flatten().any(crate::has_transform_art)
}

/// `m`, art evaluated from an object, with its children baked and then given ids of their own (the
/// pieces copied from the source keep the source's ids until then). The pieces are baked with the
/// ids the renderer draws them with: Random in a Transform effect takes its seed from the id. When
/// `m` clips by type whose frame needs baking, the glyph region clips and the frame artwork draws
/// beside the clip ([`clip_group_with_type_clip`]). Other clipping paths that draw art outside their
/// region are separated from that art ([`region_and_paint`]). Non-type clipping paths take their
/// geometry effects as the canvas clips by them ([`bake_clip`]). Symbol instances in a clipping path
/// stay as they are. The hidden fills and strokes that were in the art to place its Crop Marks are left
/// out.
#[inline(never)]
fn bake_pieces(d: &mut Document, mut m: Node) -> Node {
    crate::remove_measured_paint(&mut m);
    if m.clips()
        && let Some(baked) = bake_type_clip_pieces(d, &m)
    {
        return baked;
    }
    separate_region(d, &mut m);
    let mut seen = std::collections::HashSet::from([m.id]);
    let clip_at = m.clipping_path_index();
    let clip = clip_at.filter(|_| !m.clipping_path().is_some_and(|c| matches!(c.kind, NodeKind::Text(_))));
    let children = m.children().cloned().unwrap_or_default();
    // A loop, as in [`bake_members`].
    let mut pieces = Vec::with_capacity(children.len());
    for (i, c) in children.into_iter().enumerate() {
        pieces.push(bake_piece(d, c, (Some(i) == clip_at, Some(i) == clip), &mut seen));
    }
    if let Some(ch) = m.children_mut() {
        *ch = pieces;
    }
    m
}

/// Clip group `m`, evaluated art whose clipping path is type with a frame to bake, baked
/// ([`clip_group_with_type_clip`]) and its pieces given ids of their own. `None` for any other object.
#[inline(never)]
fn bake_type_clip_pieces(d: &mut Document, m: &Node) -> Option<Node> {
    if !m.clipping_path().and_then(|clip| clip.type_path_shape()).is_some_and(|frame| needs_bake(&frame)) {
        return None;
    }
    let mut baked = clip_group_with_type_clip(d, m)?;
    let mut seen = std::collections::HashSet::from([baked.id]);
    for c in baked.children_mut().into_iter().flatten() {
        fresh_ids(d, Arc::make_mut(c), &mut seen);
    }
    Some(baked)
}

/// Puts the art that the clipping path of `m` draws outside its region beside that path ([`region_and_paint`]).
#[inline(never)]
fn separate_region(d: &Document, m: &mut Node) {
    if let Some(separated) = region_and_paint(d, m) {
        *m = separated;
    }
}

/// Piece `c` of evaluated art, baked and given an id of its own. `clips`: whether it is the clipping path of
/// that art, and whether [`bake_clip`] bakes it as one, which type does not need.
#[inline(never)]
fn bake_piece(d: &mut Document, c: Arc<Node>, clips: (bool, bool), seen: &mut HashSet<NodeId>) -> Arc<Node> {
    let mut bake = || if clips.1 { bake_clip(d, &c) } else { one_deeper(|| bake_node(d, &c)) };
    let baked = if clips.0 { with_clip_of_group(&c, bake) } else { bake() };
    let mut c = baked.map_or(c, Arc::new);
    let piece = Arc::make_mut(&mut c);
    fresh_ids(d, piece, seen);
    if clips.1 {
        piece.set_clipping_path(true);
    }
    c
}

/// Give `n` and its descendants a new id wherever one was already `seen` (the pieces evaluated art
/// copies from its source keep ids of their own).
pub fn fresh_ids(d: &mut Document, n: &mut Node, seen: &mut std::collections::HashSet<vectorcraft_doc::NodeId>) {
    fresh_ids_with(d, n, seen, None, &mut |_, _| {});
}

type SharedMaskPieces = HashMap<vectorcraft_doc::MaskId, (Weak<Node>, Arc<Node>)>;

thread_local! {
    static SHARED_MASK_PIECES: std::cell::RefCell<Option<SharedMaskPieces>> = const { std::cell::RefCell::new(None) };
}

/// Reuse the identities assigned to one shared mask during final ID repair in a single document.
pub fn preserving_shared_mask_ids<T>(f: impl FnOnce() -> T) -> T {
    struct Previous(Option<SharedMaskPieces>);
    impl Drop for Previous {
        fn drop(&mut self) {
            SHARED_MASK_PIECES.with(|p| p.replace(self.0.take()));
        }
    }
    let _previous = Previous(SHARED_MASK_PIECES.with(|p| p.replace(Some(HashMap::new()))));
    f()
}

/// Give duplicated nodes new IDs and report each reassignment. With `masks`, the nodes in opacity
/// mask art whose IDs it lists get new IDs too. Other mask art keeps its IDs, which seed its random
/// Transform effects, but for the pieces that an object's own effects drew there
/// ([`vectorcraft_doc::NodeExtras::drawn_object`]). A connector stays attached to the duplicate next to
/// it ([`Document::with_connectors_kept`]).
pub fn fresh_ids_with(
    d: &mut Document,
    n: &mut Node,
    seen: &mut std::collections::HashSet<vectorcraft_doc::NodeId>,
    masks: Option<&std::collections::HashSet<vectorcraft_doc::NodeId>>,
    renamed: &mut impl FnMut(vectorcraft_doc::NodeId, vectorcraft_doc::NodeId),
) {
    d.with_connectors_kept(n, |d, n| fresh_ids_in(d, n, seen, &HashSet::new(), masks, false, renamed));
}

/// While [`bake_document_placing_symbols`] bakes, gives the pieces of `art`, baked from an object
/// drawn through its outlines ([`needs_outline`]), ids of their own, so a writer that finds an
/// object's name by its id writes it on `art` alone. `art` keeps the object's id. Art of the
/// document's symbols keeps the ids it has there, which writers tell it by. Other bakes leave the
/// ids as they are: flattening finds the colorized images it keeps by their ids.
fn own_piece_ids(d: &mut Document, art: &mut Node) {
    let Some(placing) = PLACING.with(|p| p.borrow().clone()) else { return };
    // Copies that live objects make all have the id 0.
    let mut seen: HashSet<NodeId> = [NodeId(0)].into_iter().filter(|id| *id != art.id).collect();
    fresh_ids_in(d, art, &mut seen, &placing.symbol_ids, None, false, &mut |_, _| {});
}

/// [`fresh_ids_with`] on `n`, which is mask art when `in_mask` is set. Nodes whose ids are in
/// `kept` keep them unless marked as copies.
fn fresh_ids_in(
    d: &mut Document,
    n: &mut Node,
    seen: &mut std::collections::HashSet<vectorcraft_doc::NodeId>,
    kept: &HashSet<NodeId>,
    masks: Option<&std::collections::HashSet<vectorcraft_doc::NodeId>>,
    in_mask: bool,
    renamed: &mut impl FnMut(vectorcraft_doc::NodeId, vectorcraft_doc::NodeId),
) {
    // Clear the copy mark even when mask IDs are preserved. Marked copies eligible for repair
    // leave their source IDs free for the original subtree, which is visited after them.
    let copied = n.extras_if_any().is_some_and(|extras| std::mem::take(&mut extras.effect_copy));
    if (!in_mask || masks.is_some_and(|ids| ids.contains(&n.id))) && (copied || (!seen.insert(n.id) && !kept.contains(&n.id))) {
        let old = n.id;
        n.id = d.alloc_id();
        seen.insert(n.id);
        renamed(old, n.id);
    }
    // The pieces of a member's own effects have ids of their own from here on, in masks too.
    let own_id = n.id != NodeId(0);
    if let Some(extras) = n.extras_if_any() {
        (extras.drawn_object, extras.drawn_instance) = (false, false);
        if own_id {
            (extras.clip_apart, extras.solid_art) = (false, false);
        }
        if let Some(mask) = extras.mask.as_mut() {
            rename_mask_pieces(d, mask, renamed);
        }
    }
    let clip_paint = n.extras().clip_paint_bounds.is_some();
    let mut child_ids = std::collections::HashMap::new();
    n.remap_blend_child_ids(|n| {
        // A clipping path keeps its id over the art made of its paint, wherever it is among the
        // members: the clip goes on naming it.
        let clip = n.clipping_path_index();
        let count = n.children().map_or(0, Vec::len);
        for i in clip.into_iter().chain((0..count).filter(|i| clip != Some(*i))) {
            let Some(c) = n.children_mut().and_then(|children| children.get_mut(i)) else { continue };
            // A separated paint mark can name a descendant of this child. The ordinary art walk has
            // the same order before and after ID reassignment, even when masks are handled separately.
            let old_ids = clip_paint.then(|| {
                let mut ids = Vec::new();
                c.walk(&mut |child| ids.push(child.id));
                ids
            });
            fresh_ids_in(d, Arc::make_mut(c), seen, kept, masks, in_mask, renamed);
            if let Some(ids) = old_ids {
                let mut old = ids.into_iter();
                c.walk(&mut |child| {
                    if let Some(id) = old.next().filter(|id| *id != child.id) {
                        child_ids.insert(id, child.id);
                    }
                });
            }
        }
    });
    if let Some(bounds) = n.extras_if_any().and_then(|extras| extras.clip_paint_bounds.as_mut()) {
        bounds.rename(&child_ids);
    }
    if masks.is_some()
        && let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut())
    {
        d.with_connectors_kept(Arc::make_mut(&mut mask.art), |d, art| fresh_ids_in(d, art, seen, kept, masks, true, renamed));
    }
}

/// Does `n`, or anything in it or in the masks in it, carry the mark of the art of an object's own
/// effects ([`vectorcraft_doc::NodeExtras::drawn_object`])?
fn holds_drawn_object(n: &Node) -> bool {
    let mut pending = vec![n];
    let mut seen = HashSet::new();
    while let Some(node) = pending.pop() {
        if node.extras().drawn_object {
            return true;
        }
        if let Some(mask) = &node.extras().mask
            && seen.insert(Arc::as_ptr(&mask.art))
        {
            pending.push(&mask.art);
        }
        pending.extend(node.children().into_iter().flatten().map(Arc::as_ref));
    }
    false
}

fn rename_mask_pieces(d: &mut Document, mask: &mut vectorcraft_doc::OpacityMask, renamed: &mut impl FnMut(NodeId, NodeId)) {
    let id = mask.id();
    if let Some(art) = SHARED_MASK_PIECES.with(|p| p.borrow().as_ref()?.get(&id).map(|(_, art)| art.clone())) {
        mask.art = art;
        return;
    }
    if !holds_drawn_object(&mask.art) {
        return;
    }
    let source = (Arc::strong_count(&mask.art) > 1 && SHARED_MASK_PIECES.with(|p| p.borrow().is_some())).then(|| Arc::downgrade(&mask.art));
    own_drawn_piece_ids(d, Arc::make_mut(&mut mask.art), None, renamed);
    if let Some(source) = source {
        SHARED_MASK_PIECES.with(|p| {
            if let Some(shared) = p.borrow_mut().as_mut() {
                shared.insert(id, (source, mask.art.clone()));
            }
        });
    }
}

/// Give the pieces of each object in mask art `n` that its own effects drew
/// ([`vectorcraft_doc::NodeExtras::drawn_object`]) ids of their own, and take the mark off. The
/// object keeps its id. `object` is the id of the one `n` is a piece of. The pieces of a symbol
/// instance ([`vectorcraft_doc::NodeExtras::drawn_instance`]) have the ids of its symbol's art, which
/// other instances share: each piece gets a new one. Reports each new id to `renamed`.
fn own_drawn_piece_ids(d: &mut Document, n: &mut Node, object: Option<NodeId>, renamed: &mut impl FnMut(NodeId, NodeId)) {
    let id = n.id;
    if object == Some(id) {
        n.id = d.alloc_id();
        renamed(id, n.id);
    }
    let mut pieces_of = object;
    let mut instance = false;
    if let Some(extras) = n.extras_if_any() {
        if std::mem::take(&mut extras.drawn_object) {
            pieces_of = Some(id);
        }
        instance = std::mem::take(&mut extras.drawn_instance);
        if let Some(mask) = extras.mask.as_mut() {
            rename_mask_pieces(d, mask, renamed);
        }
    }
    if instance {
        let mut taken = HashSet::new();
        n.walk(&mut |c| {
            taken.insert(c.id);
        });
        for c in n.children_mut().into_iter().flatten() {
            fresh_ids_in(d, Arc::make_mut(c), &mut taken, &HashSet::new(), None, false, renamed);
        }
        return;
    }
    for c in n.children_mut().into_iter().flatten() {
        own_drawn_piece_ids(d, Arc::make_mut(c), pieces_of, renamed);
    }
}

/// Most copies of one type object that stay type, the original included ([`moved_type`]).
const MAX_TYPE_COPIES: usize = 10_000;
/// Most bytes that the copies of one type object that stay type take together in the document's
/// JSON form, the original included ([`moved_type`]): its text, frame or path, wrap shapes and the
/// rest of the object, once per copy.
const MAX_TYPE_COPY_BYTES: usize = 20_000_000;

/// The params of geometry effects `fx` when there are some and they are all Transform effects that
/// only move ([`transform_move`]), in order; `None` otherwise.
fn transform_moves(fx: &[&Effect]) -> Option<Vec<serde_json::Value>> {
    if fx.is_empty() {
        return None;
    }
    fx.iter().map(|e| (e.id == "distort.transform").then(|| merged_params(&e.id, &e.params)).filter(|p| transform_move(p).is_some())).collect()
}

/// Type `n` in each place that Transform effects that only move ([`transform_moves`]) copy its
/// glyph outlines to: `n` moved there, the original's place first, with the copies there is room for
/// ([`vectorcraft_doc::live::EffectCopies`]), each of the anchors of `n`'s frame or path and the size of
/// its text ([`vectorcraft_doc::live::own_anchors`]). `None` for other objects; for type that is
/// hidden, in perspective, has effects, transparency, an opacity mask or fills and strokes of its own
/// (beyond its characters'), has characters painted with a gradient or pattern, underlined or struck
/// through, has character strokes and is scaled or sheared, holds inline graphics or has no glyphs;
/// when the effects would stop copies of its outlines early ([`transform_offsets`]); when the copies
/// would pass [`MAX_TYPE_COPIES`] or [`MAX_TYPE_COPY_BYTES`]; and when the copies overlap: what one
/// copy paints (its character strokes included) reaches into another's box.
fn moved_type(n: &Node, moves: &[serde_json::Value]) -> Option<Vec<Node>> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let flat = |p: &Paint| matches!(p, Paint::None | Paint::Solid { .. });
    let [a, b, c, d, _, _] = t.xf.as_coeffs();
    let rigid = (a * a + b * b - 1.0).abs() < 1e-9 && (c * c + d * d - 1.0).abs() < 1e-9 && (a * c + b * d).abs() < 1e-9;
    let stroked = t.runs.iter().any(|r| r.style.has_stroke());
    if !n.visible
        || (stroked && !rigid)
        || n.projection().is_some()
        || !n.has_default_transparency()
        || !n.appearance.effects.is_empty()
        || n.appearance.items.iter().any(|i| paints(i) || !item_effects(i).is_empty())
        || t.runs.iter().any(|r| r.inline.is_some() || r.style.underline || r.style.strikethrough || !flat(&r.style.fill) || !flat(&r.style.stroke))
    {
        return None;
    }
    let all = glyph_outlines(t);
    let outline = PathData::from_bezpath(&all).transformed(t.xf);
    // A contour of one anchor paints only as the dot of a round or projecting character stroke cap.
    let dots = t
        .runs
        .iter()
        .any(|r| r.style.appearance().painted_strokes().any(|s| matches!(s.cap, vectorcraft_doc::LineCap::Round | vectorcraft_doc::LineCap::Square)));
    let ink = outline.drawn_bounds(dots)?;
    let offsets = transform_offsets(moves, &outline)?;
    if offsets.len() > MAX_TYPE_COPIES {
        return None;
    }
    let size = serde_json::to_vec(n).ok()?.len();
    if size.saturating_mul(offsets.len()) > MAX_TYPE_COPY_BYTES {
        return None;
    }
    let strokes = t.runs.iter().map(|r| r.style.appearance().outset()).fold(0.0, f64::max);
    if !apart(&offsets, ink.inflate(strokes, strokes)) {
        return None;
    }
    let held = vectorcraft_doc::live::own_anchors(n);
    let mut taken = vectorcraft_doc::live::EffectCopies::default();
    Some(
        offsets
            .into_iter()
            .enumerate()
            .take_while(|(copies, _)| *copies == 0 || taken.take(held))
            .map(|(_, o)| {
                let mut c = n.clone();
                c.transform(Affine::translate(o), false);
                c
            })
            .collect(),
    )
}

/// Do the copies of box `b` moved by each of `offsets` stay clear of each other? Copies may touch.
/// False as well when an offset is 10^15 or more times the box's width or height.
pub(crate) fn apart(offsets: &[Vec2], b: Rect) -> bool {
    let (w, h) = (b.width(), b.height());
    if offsets.len() < 2 {
        return true;
    }
    if !(w > 0.0 && h > 0.0 && w.is_finite() && h.is_finite()) {
        return false;
    }
    // Copies closer than `w` across and `h` down lie in the same or a neighboring cell.
    let cell = |o: Vec2| {
        let (x, y) = ((o.x / w).floor(), (o.y / h).floor());
        (x.abs() < 1e15 && y.abs() < 1e15).then_some((x as i64, y as i64))
    };
    let mut cells: HashMap<(i64, i64), Vec2> = HashMap::new();
    for &o in offsets {
        let Some((x, y)) = cell(o) else { return false };
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(p) = cells.get(&(x + dx, y + dy))
                    && (p.x - o.x).abs() < w
                    && (p.y - o.y).abs() < h
                {
                    return false;
                }
            }
        }
        cells.insert((x, y), o);
    }
    true
}

/// Type `n` whose own geometry effects only move it ([`transform_moves`]) as a group of the moved
/// type ([`moved_type`]). The group keeps `n`'s id, name, visibility, transparency, opacity mask,
/// attributes and remaining (raster) effects, and the type in it has none of them. The crop marks that
/// the copies carry go above them ([`crate::marks::marks_apart`]). `None` otherwise, and for type whose
/// copies each carry the raster effects listed before their Transform effect ([`crate::outer_effects`])
/// or marks that the other copies' reach, or whose letters a Pathfinder effect combines, which is baked
/// through its outlines as the canvas draws it.
fn moved_type_group(d: &Document, n: &Node) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Text(_)) || n.combines_letters() {
        return None;
    }
    let moves = transform_moves(&geometry_effects(n))?;
    let marks = match crate::reshape::copied_raster_at(n) {
        Some(t) => crate::marks::marks_apart(d, n, t, || reshape(Some(d), n, None))?,
        None => vec![],
    };
    let mut plain = n.clone();
    plain.visible = true;
    plain.opacity = 1.0;
    plain.blend = Default::default();
    plain.isolate = false;
    plain.knockout_shape = false;
    plain.extras_mut().mask = None;
    crate::reshape::drop_attributes(&mut plain);
    plain.appearance.effects.clear();
    let copies = moved_type(&plain, &moves)?;
    let mut g = Node::group(n.id, copies.into_iter().map(Arc::new).chain(marks).collect());
    g.name = n.name.clone();
    g.visible = n.visible;
    g.opacity = n.opacity;
    g.blend = n.blend;
    g.isolate = n.isolate;
    // One element: its pieces never knock each other out.
    g.knockout = Knockout::Off;
    g.knockout_shape = n.knockout_shape;
    g.extras_mut().mask = n.extras().mask.clone();
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    g.appearance.effects = crate::raster::on_art(&n.appearance.effects, n.id.0);
    g.appearance.effects.retain(|e| e.id != crate::CROP_MARKS);
    Some(crate::reshape::with_attributes(g, n))
}

/// Does `n` hold type, itself included? Type in a placed document is not seen.
pub(crate) fn holds_type(n: &Node) -> bool {
    let mut text = false;
    n.walk(&mut |c| text |= matches!(c.kind, NodeKind::Text(_)));
    text
}

/// Can group or layer `n` hold type that [`container_keeping_type`] keeps as type once the color
/// adjustments of that type are applied?
pub(crate) fn may_keep_moved_type(n: &Node) -> bool {
    if has_pathfinder(n) || has_own_paint(n) || !holds_type(n) {
        return false;
    }
    let plain = without_type_adjustments(n, &mut |_| None);
    transform_moves(&geometry_effects(n)).is_some_and(|moves| may_keep_type(plain.as_ref().unwrap_or(n), &moves))
}

/// Can group or layer `n` hold type that [`container_keeping_type`] keeps as type under `moves`? Not in
/// its clipping path, nor in a member that export bakes to art: a group, layer or blend with a 3D
/// effect, or a group or layer with a Pathfinder or geometry effect or a fill or stroke of its own
/// that paints. Live objects are not evaluated here, so any other that holds type counts, and so does
/// any placed document.
fn may_keep_type(n: &Node, moves: &[serde_json::Value]) -> bool {
    let clip = n.clipping_path_index();
    let mut members = n.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip);
    members.any(|(_, c)| match c.kind {
        NodeKind::Text(_) => moved_type(c, moves).is_some(),
        NodeKind::PlacedDocument(_) => true,
        NodeKind::Blend { .. } if crate::exports_three_d(c) => false,
        _ if vectorcraft_doc::live::is_live(c) => holds_type(c),
        _ if crate::exports_three_d(c) => false,
        _ => !has_pathfinder(c) && !has_own_paint(c) && geometry_effects(c).is_empty() && may_keep_type(c, moves),
    })
}

/// `n`, a group or layer without Pathfinder effects or fills and strokes that paint, whose geometry
/// effects only move its members ([`transform_moves`]), as plain art in which the type it holds
/// stays type: each type object moved, or replaced by a group of its copies ([`moved_type`]) with its
/// attributes.
/// Type in a clipping path, other type that [`moved_type`] doesn't copy, and type inside live
/// objects or inside groups with Pathfinder or geometry effects or fills and strokes that paint, is
/// outlined as [`evaluate_container`] outlines it, and the other members become what it makes of
/// them. A live object that the generation budget refuses stays as it does there
/// ([`crate::group::keeping_refused`]). The crop marks that the copies carry go above them
/// ([`crate::marks::marks_apart`]). `None` when no type stays type, and for a group or layer whose
/// copies each carry the raster effects listed before their Transform effect
/// ([`crate::outer_effects`]) or marks that the other copies' marks or something in it that paints
/// past its marks can reach, and a clip group or clipping layer whose copies carry marks, which are
/// baked as the canvas draws them ([`evaluate_container`]).
fn container_keeping_type(d: &Document, n: &Node) -> Option<Node> {
    fn keep(d: &Document, n: &mut Node, moves: &[serde_json::Value], clipping: bool, kept: &mut bool) {
        if !clipping {
            paint_type_clip(Some(d), n);
        }
        let clip = n.clipping_path_index();
        let Some(ch) = n.children_mut() else { return };
        for (i, c) in ch.iter_mut().enumerate() {
            let clipping = clipping || Some(i) == clip;
            if !matches!(c.kind, NodeKind::Text(_)) {
                if has_pathfinder(c) || has_own_paint(c) || !geometry_effects(c).is_empty() {
                    let _later = crate::reshape::later_effects_of(c);
                    outline_nested_text_in(Some(d), Arc::make_mut(c), clipping, true);
                } else if c.children().is_some() {
                    keep(d, Arc::make_mut(c), moves, clipping, kept);
                }
                continue;
            }
            // Type that isn't copied is outlined as `outline_nested_text_in` outlines it, with a frame
            // that only Crop Marks draw.
            let copies = if clipping { None } else { moved_type(c, moves) };
            let art = match copies {
                Some(mut copies) => {
                    *kept = true;
                    match copies.pop() {
                        Some(only) if copies.is_empty() => Some(only),
                        last => {
                            let copies = copies.into_iter().chain(last).map(|mut copy| {
                                crate::reshape::drop_attributes(&mut copy);
                                Arc::new(copy)
                            });
                            let mut group = Node::group(c.id, copies.collect());
                            // One element: inside a knockout group the copies never knock each other out, and
                            // the group is written with the attributes of the type.
                            group.knockout = Knockout::Off;
                            Some(crate::reshape::with_attributes(group, c))
                        }
                    }
                }
                None if clipping => clipping_text_outline(c),
                None => crate::reshape::marked_frame_art(Some(d), c, true).or_else(|| as_art(Some(d), c, None)),
            };
            if let Some(o) = art {
                *c = Arc::new(o);
            }
        }
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || has_pathfinder(n) || has_own_paint(n) {
        return None;
    }
    let fx = geometry_effects(n);
    let moves = transform_moves(&fx)?;
    // Checked before the 3D art of the members is made: without type that stays type that art would be
    // dropped, and `evaluate_container` would make it again.
    if !holds_type(n) || !may_keep_type(n, &moves) {
        return None;
    }
    let marks = match crate::reshape::copied_container_raster_at(n) {
        Some(_) if n.clips() => return None,
        Some(t) => crate::marks::marks_apart(d, n, t, || evaluate_container(Some(d), n))?,
        None => vec![],
    };
    let moved = |n: &Node| {
        // The members' raster effects then follow the Transform effects of `n` as well.
        let later = crate::raster::LaterGroups::enter(n);
        let _painted = crate::reshape::PaintedType::enter(n);
        // What the live members draw and the other members share one total of placed art.
        let total = crate::group::PlacedTotal::enter();
        let before = nested_counts();
        let mut placed = n.clone();
        if crate::type_paths::groups_paint_first(n) {
            crate::group::paint_groups_of_type(Some(d), &mut placed);
        }
        let keeps_type = crate::reshape::KeepsType::enter();
        crate::member_images::place_type_members(Some(d), &mut placed);
        // Live objects and the type left in `placed` place no images ([`crate::drawn_container`]).
        let mut m = without_places(|| crate::reshape::evaluated(Some(d), &placed));
        drop(keeps_type);
        crate::group::drop_shaper_sources(&mut m);
        let mut kept = false;
        without_places(|| keep(d, &mut m, &moves, false, &mut kept));
        if !kept {
            // [`evaluate_container`] draws the instances in the live objects of `n` again.
            restore_nested(before);
            return None;
        }
        // The members' own effects run first, as on the canvas.
        crate::group::members_as_drawn(Some(d), &mut m);
        drop(total);
        drop(later);
        let members = crate::reshape::ArtOf::MEMBERS;
        reshape_leaves_carrying(&mut m, &fx, &n.appearance.effects, members, Some(d)).hide_skipped(&mut m.appearance.effects);
        m.appearance.effects = crate::raster::without_geometry(&m.appearance.effects, n.id.0);
        m.appearance.effects.retain(|e| !is_pathfinder(&e.id) && e.id != crate::CROP_MARKS);
        m.appearance.items.clear();
        m.appearance.contents_index = None;
        if let Some(ch) = m.children_mut() {
            // Ruler guides stay above everything else.
            let at = Node::guide_run_start(ch);
            ch.splice(at..at, marks.iter().cloned());
        }
        Some(m)
    };
    crate::group::keeping_refused(n, || crate::group::with_three_d_members_drawn(Some(d), n, moved))
}

/// A new path of `n`'s (its geometry `path`, filled under `rule`) painted by `item` alone, with
/// none of `n`'s transparency and without its lock (the group of the pieces keeps the lock).
fn piece(d: &mut Document, n: &Node, path: PathData, rule: FillRule, item: AppearanceItem) -> Node {
    let id = d.alloc_id();
    let kind = path_kind(d, path, rule);
    let mut out = n.clone();
    out.id = id;
    out.name = None;
    out.locked = false;
    out.appearance = Appearance { items: vec![item], ..Default::default() }.into();
    out.opacity = 1.0;
    out.blend = Default::default();
    out.isolate = false;
    out.knockout = Default::default();
    out.knockout_shape = false;
    out.kind = kind;
    let mut extras = out.extras_mut();
    extras.mask = None;
    extras.trace = None;
    extras.wrap = None;
    extras.graph = None;
    drop(extras);
    // The group keeps the URL (one link around the pieces) and the slice options (one slice).
    crate::reshape::drop_attributes(&mut out);
    out
}

/// `n`'s geometry with its object-level geometry effects applied, its fill rule, the context of
/// its effects, and `n` without those effects, its gradients moved along with them, and without its
/// visible Pathfinder effects, so that it can become the group of its pieces
/// ([`crate::raster::on_art`]).
pub(crate) fn leaf_base(n: &Node) -> Option<(PathData, FillRule, GeomContext<'_>, Node)> {
    leaf_base_in(None, n)
}

/// [`leaf_base`] with the document that live-effect plug-ins look swatches and patterns up in.
pub(crate) fn leaf_base_in<'a>(doc: Option<&'a Document>, n: &'a Node) -> Option<(PathData, FillRule, GeomContext<'a>, Node)> {
    let (base, rule) = geometry(n)?;
    let ctx = GeomContext { doc, ..GeomContext::of(n) };
    let mut m = n.clone();
    let (g, carry) = apply(&n.appearance.effects, &base, &ctx);
    if carry.moves(&m.appearance) {
        carry.apply(&mut m.appearance);
    }
    carry.hide_skipped(&mut m.appearance.effects);
    // The raster effects of its fills and strokes follow its Transform effects, as on the canvas.
    crate::raster::follow_items(&mut m);
    m.appearance.effects = crate::raster::on_art(&m.appearance.effects, n.id.0);
    Some((g, rule, ctx.after(&carry), m))
}

fn bake_leaf(d: &mut Document, n: &Node) -> Option<Node> {
    // An instance left as it is comes here too, and does not refuse the art around it.
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || made::spent() {
        return None;
    }
    let (base, object_fallback) = capture_baked_lobes(|| leaf_base(n));
    let (g, rule, ctx, mut m) = base?;
    // The members of a compound path that the effects make are reserved before they are, past those of
    // `n`, whose place they take.
    let mut held = n.children().map_or(0, Vec::len);
    if !n.appearance.items.iter().any(|i| has_geometry(item_effects(i))) {
        if !made::reserve(crate::reshape::compound_members(&g).saturating_sub(held)) {
            return None;
        }
        m.kind = path_kind(d, g, rule);
        if object_fallback {
            m.extras_mut().baked_stroke_lobes = true;
        }
        return Some(m);
    }
    // Per-item geometry: one path per fill/stroke, grouped under the object's transparency and
    // raster effects. Of a path drawn with its open and closed subpaths apart, a row that draws nothing
    // makes no path, which would be one more of the same subpaths.
    let apart = n.appearance.items.iter().any(crate::geometry::paints_part);
    let kept = |i: &AppearanceItem| !apart || makes_piece(i) || (crate::draws_effects(n, i) && !item_effects(i).is_empty());
    let children = n
        .appearance
        .items
        .iter()
        .zip(&m.appearance.items)
        .filter(|(item, _)| kept(item))
        .map(|(item, carried)| {
            let ((ig, mut it), item_fallback) = capture_baked_lobes(|| apply_item(item, carried, &g, &ctx));
            let objects = 1 + crate::reshape::compound_members(&ig);
            if !made::reserve(objects.saturating_sub(held)) {
                return None;
            }
            held = held.saturating_sub(objects);
            clear_item_effects(&mut it, ctx.seed);
            let mut art = piece(d, n, ig, rule, it);
            if object_fallback || item_fallback {
                art.extras_mut().baked_stroke_lobes = true;
            }
            Some(Arc::new(art))
        })
        .collect::<Option<_>>()?;
    m.appearance.items.clear();
    m.kind = NodeKind::Group { children, clip: false };
    Some(m)
}

/// `art`, the solids that the 3D effects of `n` draw, baked. With `recolors`, the color adjustments of `n`
/// recolor them ([`adjusts_evaluated_art`]).
fn bake_solids(d: &mut Document, n: &Node, art: Node, recolors: bool) -> Node {
    let art = evaluate_container(Some(d), &art).unwrap_or(art);
    let art = if recolors { recolored_art(d, n, art) } else { art };
    bake_pieces(d, solids_as_drawn(n, art))
}

/// The baked art of the 3D effect of `n`, when each copy that a Transform effect makes of its solids
/// carries the raster effects listed before that Transform effect ([`crate::finish_solids`]): a group
/// of those copies, each a group with its raster effects, with the effects drawn around all of them.
/// `None` for any other object.
pub fn expand_carrying_solids(d: &mut Document, n: &Node) -> Option<Node> {
    if !crate::solids_may_carry_raster(n) {
        return None;
    }
    let art = crate::revolve::expand_revolve_art_in(Some(d), n).or_else(|| crate::solid_art_drawn_in(Some(d), n))?;
    crate::copies_carry_raster(&art).then(|| bake_solids(d, n, art, false))
}

/// `art`, the solids that the 3D effects of `n` draw, with the Knockout Group the canvas draws them
/// with: the solids of a live object or a symbol instance never knock each other out; those of a
/// group or layer do as its setting says.
fn solids_as_drawn(n: &Node, mut art: Node) -> Node {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) || crate::solids::resolves_live(n) {
        art.knockout = Knockout::Off;
    }
    art
}

/// Turns one brushed stroke of a path (the path after its geometry effects, its fill rule, the
/// stroke without geometry effects) into its brush art for [`expand_leaf`]. `None` when it paints
/// nothing.
pub type StrokeArt<'a> = &'a mut dyn FnMut(&mut Document, &PathData, FillRule, &StrokeLayer) -> Option<Node>;

/// Object → Expand Appearance of a path or compound path `n`: its geometry effects applied, every
/// visible fill becomes a copy of the path painted by that fill alone and every visible stroke a
/// copy stroked by that stroke alone (its weight, caps, joins, dashes, arrowheads, alignment and
/// width profile stay stroke attributes, which Object → Expand or Outline Stroke outline later,
/// #3089), or for a brushed stroke the brush art `stroke_art` makes of it; each with its fill's or
/// stroke's opacity and blend mode placed by [`hoist_transparency`], in paint order, as the members
/// of a group that keeps `n`'s id, name, transparency, opacity mask and remaining raster effects.
/// A single piece without transparency or effects of its own takes `n`'s place itself. Hidden fills,
/// strokes and effects are dropped, and so are Pathfinder effects, which do nothing on a path.
/// `None` for other kinds of objects, and once a placement limit
/// ([`vectorcraft_doc::live::reserve_placement_work`]) refuses a piece: it takes each copy of the path,
/// with its members, before that is made, and the brush art past what making it took.
pub fn expand_leaf(d: &mut Document, n: &Node, stroke_art: StrokeArt) -> Option<Node> {
    let bevel = vectorcraft_doc::live::charging_unreserved(|| crate::vector_bevel_art(d, n), |art| generated_count(n, art.as_ref()))?;
    if let Some(m) = bevel {
        return Some(bake_pieces(d, m));
    }
    expand_leaf_solids(d, n)?.or_else(|| expand_leaf_rows(d, n, stroke_art))
}

/// The generated objects, excluding the existing opacity mask.
fn generated_count(n: &Node, art: Option<&Node>) -> usize {
    art.map_or(0, |art| {
        let mask = n.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks());
        art.count_with_masks().saturating_sub(mask)
    })
}

/// The 3D art of `n`. The outer option is empty if the art exceeds the object budget.
pub fn expand_leaf_solids(d: &mut Document, n: &Node) -> Option<Option<Node>> {
    let solids = || crate::revolve::expand_revolve_art_in(Some(d), n).or_else(|| crate::solid_art_drawn_in(Some(d), n));
    let art = vectorcraft_doc::live::charging_unreserved(solids, |art| generated_count(n, art.as_ref()))?;
    Some(art.map(|m| bake_solids(d, n, m, false)))
}

/// Expand path fills and strokes after any generated art has been tried.
pub fn expand_leaf_rows(d: &mut Document, n: &Node, stroke_art: StrokeArt) -> Option<Node> {
    use vectorcraft_doc::live::{charging_unreserved, reserve_placement_work};

    let count = |art: &Option<Node>| art.as_ref().map_or(0, Node::count_with_masks);
    let (g, rule, ctx, mut m) = leaf_base(n)?;
    // A Pathfinder effect does nothing on a path, but would combine the pieces in their group.
    m.appearance.effects.retain(|e| e.visible && !is_pathfinder(&e.id));
    let mut pieces = vec![];
    // The pieces take the place of the members of `n`.
    let mut held = n.children().map_or(0, Vec::len);
    for (item, carried) in n.appearance.items.iter().zip(&m.appearance.items).filter(|(i, _)| makes_piece(i)) {
        // Without room for one object, no brush makes its art.
        let brushed = matches!(item, AppearanceItem::Stroke(st) if st.brush.is_some());
        if !reserve_placement_work(|| usize::from(brushed)) {
            return None;
        }
        let (ig, mut it) = apply_item(item, carried, &g, &ctx);
        clear_item_effects(&mut it, ctx.seed);
        it.effects_mut().retain(|e| e.visible);
        let p = match &it {
            AppearanceItem::Stroke(st) if brushed => charging_unreserved(|| stroke_art(d, &ig, rule, st), |art| count(art).saturating_sub(1))?,
            _ => {
                let objects = 1 + crate::reshape::compound_members(&ig);
                if !reserve_placement_work(|| objects.saturating_sub(held)) {
                    return None;
                }
                held = held.saturating_sub(objects);
                Some(piece(d, n, ig, rule, it))
            }
        };
        pieces.extend(p.map(hoist_transparency));
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    match pieces.as_slice() {
        [one] if m.appearance.effects.is_empty() && one.has_default_transparency() && one.appearance.effects.is_empty() => {
            m.kind = one.kind.clone();
            m.appearance = one.appearance.clone();
        }
        _ => m.kind = NodeKind::Group { children: pieces.into_iter().map(Arc::new).collect(), clip: false },
    }
    Some(m)
}

/// Does the object that [`expand_leaf`] makes of fill or stroke `item` alone take its blend mode? Not
/// for one drawn as overprinting, with effects that paint without input, or whose raster effects all
/// paint below it. A readable SVG filter on a painted row takes the row's opacity as input, as does a
/// drawn transparent Bitmap Rasterize for its cutoff, so these keep both on the row too.
pub fn hoists_blend(item: &AppearanceItem) -> bool {
    let fx = crate::raster_effects(item.effects());
    let filters = !item.paint().is_none() && fx.iter().any(|f| matches!(f, crate::RasterFx::Pixel(crate::PixelFx::Svg(_))));
    let bitmap =
        |f: &crate::RasterFx| matches!(f, crate::RasterFx::Rasterize(r) if !r.white && r.color_model == vectorcraft_doc::RasterColorModel::Bitmap);
    !item.darkened()
        && !filters
        && !crate::raster::item_paints_without_input(item)
        && (fx.is_empty() || !fx.iter().all(crate::RasterFx::is_below))
        && !crate::raster::drawn_rasterize(&fx).iter().any(bitmap)
}

/// `p` with the opacity and blend mode of its only fill or stroke as its own (the same look, and a
/// basic appearance). They stay on a fill or stroke whose raster effects all paint below it, so
/// its shadows and outer glows can show through its paint. They stay on one drawn as overprinting
/// ([`AppearanceItem::darkened`]) too, whose blend mode a 3D effect leaves out, and on one with effects
/// that paint without input or take the opacity of the row as input ([`hoists_blend`]).
/// The opacity also stays on one with other raster effects than a blur or Feather.
fn hoist_transparency(mut p: Node) -> Node {
    if p.has_default_transparency()
        && let [item] = p.appearance.items.as_mut_slice()
        && hoists_blend(item)
    {
        let fx = crate::raster_effects(item.effects());
        let (opacity, blend) = match item {
            AppearanceItem::Fill(f) => (&mut f.opacity, &mut f.blend),
            AppearanceItem::Stroke(s) => (&mut s.opacity, &mut s.blend),
        };
        // Other effects can paint more than the fill or stroke, such as the white of a Rasterize,
        // which its opacity does not fade.
        if fx.iter().all(|fx| matches!(fx, crate::RasterFx::GaussianBlur { .. } | crate::RasterFx::Feather { .. })) {
            p.opacity = std::mem::replace(opacity, 1.0);
        }
        p.blend = std::mem::take(blend);
    }
    p
}

/// [`expand_leaf`] every path and compound path in `n` (art made for Expand Appearance, such as a
/// group's own fills and strokes or outlined type), in place. A group or layer in it with an
/// appearance of its own ([`crate::has_container_appearance`]) is first made into the art that
/// appearance paints ([`crate::evaluate_container`]). The clipping path of a clip group in it goes
/// on clipping to the region it clips to, with what it paints as art beside it when it has effects
/// or a non-basic appearance, including a brushed stroke ([`crate::expand_clipping`]).
pub fn expand_art(d: &mut Document, n: &mut Node, stroke_art: StrokeArt) {
    if matches!(n.kind, NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. }) {
        if let Some(m) = expand_leaf(d, n, stroke_art) {
            *n = m;
        }
        return;
    }
    if crate::has_container_appearance(n)
        && let Some(m) = crate::drawing_three_d_members(false, || evaluate_container(Some(&*d), n))
    {
        *n = m;
    }
    // Type that clips in this art is outlined, with its paint and its frame beside it, before it
    // gets here ([`crate::reshape::outline_nested_text`]).
    /// Does a path, or one in a plain group, have an appearance that expands?
    fn piece_expands(n: &Node) -> bool {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                !n.appearance.is_basic()
                    || n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && s.visible))
            }
            NodeKind::Group { clip: false, children } => {
                !n.appearance.items.is_empty() || !n.appearance.effects.is_empty() || children.iter().any(|c| piece_expands(c))
            }
            _ => false,
        }
    }
    let expands = |clip: &Node| {
        !matches!(clip.kind, NodeKind::Path { clipping: true, .. })
            && (crate::clip_has_effects(clip)
                || ((matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || clip.extras().clip_pieces)
                    && piece_expands(clip)
                    && crate::clip_paints(clip)))
    };
    if n.clipping_path().is_some_and(|clip| expands(clip))
        && let Some(m) = crate::expand_clipping(n)
    {
        *n = m;
    }
    // What is left of the clipping path paints nothing, or what it paints is in its place.
    let clip = n.clipping_path_index();
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
        expand_art(d, Arc::make_mut(c), stroke_art);
    }
}

/// Envelope Options → Distort Appearance: path or compound path `n` as plain filled art that an
/// envelope bends as a whole: its geometry effects applied, every visible fill a copy of the path
/// painted by that fill and every visible stroke without a brush its filled outline in the
/// stroke's paint, opacity, blend mode and raster effects (a gradient along or across the stroke:
/// its gradient meshes clipped to the outline; a brushed stroke stays a stroke), in paint order, as
/// the members of a group keeping `n`'s id, transparency, opacity mask and raster effects. A path
/// with [`has_transform_art`](crate::has_transform_art) is first made into the art [`reshape`]
/// makes of it, and each copy is baked this way; the swatches and patterns that live-effect plug-ins
/// painting their pieces name are looked up in `doc`. An image or gradient mesh with geometry effects
/// is given as the art [`reshape`] makes of it. `None` when `n` has neither a stroke to
/// outline nor a geometry effect, so bending first changes nothing. Inside an evaluation that
/// requires complete outlines ([`try_live_outlines`](crate::try_live_outlines)), a stroke too
/// complex to outline completely is reported as that evaluation's failure. [`finding_gradient_meshes`] is told
/// of the meshes it makes.
pub fn bake_appearance(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let outline: OutlineStroke = |path, rule, st| Ok(Some(crate::geometry::live_outline_region(path, rule, st)));
    bake_appearance_as(doc, n, Some(outline), &|g, meshes| gradient_meshes::note(doc, n, g, meshes)).ok().flatten()
}

/// [`bake_appearance`] for art that effects then reshape, move or copy: a stroke with a gradient
/// along or across it stays a stroke, as effects do not reshape the gradient meshes that
/// [`bake_appearance`] makes of it, and so does one at 0% opacity, which does not draw.
pub(crate) fn bake_appearance_for_effects(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let outline: OutlineStroke = |path, rule, st| {
        let keep = st.path_gradient().is_some() || st.opacity <= 0.0;
        Ok((!keep).then(|| crate::geometry::live_outline_region(path, rule, st)))
    };
    bake_appearance_as(doc, n, Some(outline), &|_, _| {}).ok().flatten()
}

/// [`bake_appearance`] with an error if a stroke it outlines is too complex to outline completely.
pub fn try_bake_appearance(doc: Option<&Document>, n: &Node) -> Result<Option<Node>, TooComplex> {
    try_bake_appearance_noting_meshes(doc, n, &|_, _| {})
}

/// Bakes the appearance and reports each gradient stroke converted to meshes, including the points it kept.
/// The caller keeps these observations only when it uses the baked art.
pub fn try_bake_appearance_noting_meshes(doc: Option<&Document>, n: &Node, note: &GradientMeshes<'_>) -> Result<Option<Node>, TooComplex> {
    let outline: OutlineStroke = |path, rule, st| crate::geometry::try_live_outline_region(path, rule, st).map(Some);
    crate::try_live_outlines(|| bake_appearance_as(doc, n, Some(outline), note))?
}

/// [`bake_appearance`] for the glyph outlines of type in an envelope with Distort Appearance:
/// geometry effects are applied as it applies them, and fills, gradients and patterns are left as
/// it leaves them, but every stroke stays a stroke on its piece instead of becoming its filled
/// outline. The envelope then bends the piece's path, and the stroke paints along the bent outline
/// at its own weight, as `.ai` files draw the strokes of type in an envelope (#6644). `None` when
/// it has no geometry effect, so bending first changes nothing.
pub fn bake_type_appearance(doc: Option<&Document>, n: &Node) -> Option<Node> {
    bake_appearance_as(doc, n, None, &|_, _| {}).ok().flatten()
}

/// [`bake_appearance`] for group or layer `n` in an envelope with Distort Appearance, such as the
/// group an envelope makes of type, a symbol instance, a live object or a placed document, which has
/// that object's effects: its Pathfinder and geometry effects and its own fills and strokes made
/// into art ([`evaluate_container`]) before the envelope bends it. The strokes of the paths in that
/// art stay strokes, and [`bake_appearance`] then bakes them path by path. `None` for other objects,
/// for a group or layer with none of these, for one with a 3D effect, whose solid [`bake_appearance`]
/// builds with the effects around it in order, and for the group of a distorted Repeater's
/// copies in art marked for a writer that leaves the boundary's effects out
/// ([`expand_with_undistorted_copies`]). Envelopes among the members bend what they bend on their
/// own, and hidden live objects keep the effects of their own
/// ([`crate::reshape::container_members_as_art`]). With `visible_only`, for art that is only drawn,
/// what does not draw is left out of that. The art of flat art marked for a plane
/// ([`vectorcraft_doc::NodeExtras::flat_of`]) is flat and has the mark once, on its root.
pub fn bake_container_appearance(doc: Option<&Document>, n: &Node, visible_only: bool) -> Option<Node> {
    use vectorcraft_doc::live::reserve_placement_work;

    if n.extras().flat_of.is_some() {
        let mut flat = n.clone();
        let plane = flat.extras_mut().flat_of.take();
        let art = bake_container_appearance(doc, &flat, visible_only)?;
        // The evaluated art can carry the marks of the instances in it, so it gets a group of its own.
        let mut root = if art.extras().flat_of.is_some() { Node::group(n.id, vec![Arc::new(art)]) } else { art };
        root.extras_mut().flat_of = plane;
        return Some(root);
    }

    if !bakes_container(doc, n) || !reserve_placement_work(|| 0) {
        return None;
    }
    // The geometry effects of `n` reshape its live members, which are then no live objects that the
    // envelope could bend with what they bend and draw themselves.
    let reshaped = !crate::reshape::geometry_effects(n).is_empty();
    let members = if reshaped { crate::reshape::container_members_as_art(doc, n, visible_only) } else { None };
    let mut art = evaluate_container(doc, members.as_ref().unwrap_or(n)).filter(|_| reserve_placement_work(|| 0))?;
    if members.is_some() {
        crate::reshape::unmark_symbol_art(&mut art);
    }
    Some(art)
}

/// Is `n` a group or layer that [`bake_container_appearance`] makes art of, given `doc`?
pub(crate) fn bakes_container(doc: Option<&Document>, n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && !(is_undistorted_group(n) || crate::has_solid(n) || crate::has_revolve(n) || is_plain_compound_shape(doc, n))
        && (!crate::reshape::geometry_effects(n).is_empty() || has_pathfinder(n) || has_own_paint(n))
}

/// Is `n` a compound shape without effects of its own that paints solid fills only, of members that
/// [`bakes_to_its_shape`] tells? An envelope bends its members, which then combine to the same bent
/// shape, so it stays a compound shape.
fn is_plain_compound_shape(doc: Option<&Document>, n: &Node) -> bool {
    let plain = |i: &AppearanceItem| {
        !crate::paints(i) || matches!(i, AppearanceItem::Fill(f) if f.effects.is_empty() && matches!(f.paint, Paint::Solid { .. }))
    };
    let members = || n.children().into_iter().flatten().all(|c| bakes_to_its_shape(doc, c));
    n.is_compound_shape() && !n.appearance.effects.iter().any(|e| e.visible) && n.appearance.items.iter().all(plain) && members()
}

/// Does `n`, in a compound shape, take part with the same shape once Distort Appearance has baked its
/// appearance? A path does without a stroke or a geometry effect of a fill, which become filled paths, and
/// without a pattern fill, whose tiles take part whole once Distort Pattern Fills makes art of them. So do
/// groups and Intertwine groups of such paths without a Pathfinder effect or such a fill or stroke of their
/// own. None of them does with a 3D effect, whose faces would take part in place of the outlines, nor does
/// a path that draws nothing and has a geometry effect, of which the bake leaves no shape. The copy of a
/// raised member ([`vectorcraft_doc::NodeExtras::raised_copy`]) adds no shapes. The art of other
/// objects can hold strokes, so they do not. A symbol instance has no art without `doc`: the envelope then
/// bends what its outline hook gives.
fn bakes_to_its_shape(doc: Option<&Document>, n: &Node) -> bool {
    let tiled = |i: &AppearanceItem| matches!(i.paint(), Paint::Pattern { .. });
    let plain = |i: &AppearanceItem| !crate::draws(i) || (i.is_fill() && !tiled(i) && !crate::has_geometry(i.effects()));
    let fills_only = || n.appearance.items.iter().all(plain) && !crate::has_solid(n) && !crate::has_revolve(n);
    if !n.visible || n.extras().raised_copy {
        return true;
    }
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let items = &n.appearance.items;
            let reshaped = has_geometry(&n.appearance.effects) || items.iter().any(|i| has_geometry(item_effects(i)));
            fills_only() && (!reshaped || items.iter().any(makes_piece))
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Intertwine { children } => {
            let operates = n.appearance.effects.iter().any(|e| e.visible && crate::is_pathfinder(&e.id));
            !operates && fills_only() && children.iter().all(|c| bakes_to_its_shape(doc, c))
        }
        NodeKind::SymbolInstance { .. } => doc.is_none(),
        _ => false,
    }
}

/// A callback with the input gradient and the meshes baked from its stroke.
type GradientMeshes<'a> = dyn Fn(&vectorcraft_doc::color::Gradient, &[vectorcraft_doc::live::GradientMesh]) + 'a;

/// The filled outline of a stroke along a path, or `None` for a stroke that stays a stroke.
type OutlineStroke = fn(&PathData, FillRule, &StrokeLayer) -> Result<Option<PathData>, TooComplex>;

/// Bake path appearance using `outline` for unbrushed strokes, or preserve the strokes if it is `None`.
/// `Ok(None)` as well when the placement work limit refuses the art, and for a path whose only paint
/// is a stroke that `outline` keeps and that has no geometry effect: it is its own art already. When a
/// limit leaves out flat art that a 3D effect would make a solid of ([`crate::reshape::flat_art_drawn`])
/// and the rest gives no solid, the art without it.
fn bake_appearance_as(
    doc: Option<&Document>,
    n: &Node,
    outline: Option<OutlineStroke>,
    note: &GradientMeshes<'_>,
) -> Result<Option<Node>, TooComplex> {
    use vectorcraft_doc::live::{generation_refusals, reserve_placement_work};

    if !reserve_placement_work(|| 0) {
        return Ok(None);
    }
    let refusals = generation_refusals();
    let flat = (crate::has_revolve(n) || crate::has_solid(n)).then(|| crate::reshape::flat_art_drawn(doc, n)).flatten();
    let left_out = generation_refusals() != refusals;
    let n = flat.as_ref().unwrap_or(n);
    if let Some(m) = crate::revolve_art_drawn_in(doc, n).or_else(|| crate::solid_art_drawn_in(doc, n)) {
        return Ok(Some(solids_as_drawn(n, m)));
    }
    if left_out {
        // Without this the caller would draw the art that the limit refused.
        return Ok(flat);
    }
    if matches!(n.kind, NodeKind::Image(_) | NodeKind::Mesh(_)) {
        let art = crate::reshape::art_to_bend(doc, n);
        return Ok(art.filter(|_| reserve_placement_work(|| 0)));
    }
    if !matches!(n.kind, NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. }) {
        return Ok(None);
    }
    // Outlined strokes are all that a path without a fill draws, unless it is itself a shape of an
    // object or a live-effect plug-in paints its pieces.
    let filled = crate::reshape::paints_a_fill(&n.appearance.items);
    let only_strokes = outline.is_some() && !filled && n.extras().shape_source.is_none() && !crate::reshape::has_painted_effects(n);
    let object = only_strokes.then(crate::reshape::ShapeSources::next_object).flatten();
    // A path whose Transform effect copies it with a gradient, or scales its strokes or moves its
    // patterns: the art Expand Appearance makes of it (each copy an object with its own strokes,
    // patterns and gradients), each piece baked in turn.
    if crate::has_transform_art(n)
        && let Some(mut m) = reshape(doc, n, None)
    {
        if !reserve_placement_work(|| 0) {
            return Ok(None);
        }
        if object.is_some() {
            crate::reshape::mark_source(&mut m, object, false);
        }
        bake_appearance_pieces(doc, &mut m, outline, note)?;
        return Ok(reserve_placement_work(|| 0).then_some(m));
    }
    let outlined = |i: &AppearanceItem| outline.is_some() && paints(i) && matches!(i, AppearanceItem::Stroke(s) if s.brush.is_none());
    let geometric = has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| has_geometry(item_effects(i)));
    if !geometric && !n.appearance.items.iter().any(outlined) {
        return Ok(None);
    }
    if !reserve_placement_work(|| n.appearance.items.iter().filter(|item| makes_piece(item)).count().saturating_add(1)) {
        return Ok(None);
    }
    let Some((g, rule, ctx, mut m)) = leaf_base(n) else { return Ok(None) };
    let piece = |path: PathData, rule: FillRule, item: AppearanceItem| {
        let mut p = Node::path(n.id, path, Appearance { items: vec![item], ..Default::default() });
        if let NodeKind::Path { rule: r, .. } = &mut p.kind {
            *r = rule;
        }
        Arc::new(p)
    };
    // A piece marked with what it is from; `stroke`: it draws only a stroke that is a shape.
    let marked = |mut made: Arc<Node>, stroke: bool| {
        crate::reshape::keep_source(Arc::make_mut(&mut made), Some(n), stroke);
        if object.is_some() {
            crate::reshape::mark_source(Arc::make_mut(&mut made), object, false);
        }
        made
    };
    let mut pieces = vec![];
    for (item, carried) in n.appearance.items.iter().zip(&m.appearance.items).filter(|(i, _)| makes_piece(i)) {
        let (ig, mut it) = apply_item(item, carried, &g, &ctx);
        clear_item_effects(&mut it, ctx.seed);
        let made = match (&it, outline) {
            (AppearanceItem::Stroke(st), Some(outline)) if st.brush.is_none() => {
                let Some(outline) = outline(&ig, rule, st)? else {
                    // A compound path becomes one path, so that its contours are not baked on their own.
                    // A path that is a shape of an object becomes a piece marked as from it.
                    if !geometric && object.is_none() && n.appearance.items.len() == 1 && matches!(n.kind, NodeKind::Path { .. }) {
                        return Ok(None);
                    }
                    // It stays a stroke, so it is a shape apart only next to a fill.
                    pieces.push(marked(piece(ig, rule, it), filled));
                    continue;
                };
                match st.path_gradient() {
                    // A gradient along or across the stroke: its gradient meshes clipped to the outline.
                    Some(g) => match bake_gradient_stroke(n.id, &ig, rule, st, &g.gradient, outline, note) {
                        Some(group) => Arc::new(group),
                        None => return Ok(None),
                    },
                    None => {
                        let effects = st.effects.clone();
                        let fill = FillLayer {
                            source_inks: st.source_inks.clone(),
                            overprint: st.overprint,
                            darkened: st.darkened,
                            opacity: st.opacity,
                            blend: st.blend,
                            effects,
                            ..FillLayer::new(st.paint.stroke_as_fill())
                        };
                        let mut stroke = piece(outline, FillRule::NonZero, AppearanceItem::Fill(fill));
                        if crate::reshape::marks_strokes() {
                            Arc::make_mut(&mut stroke).extras_mut().outlined_text_stroke = true;
                        }
                        stroke
                    }
                }
            }
            _ => {
                let mut made = piece(ig, rule, it);
                crate::reshape::keep_outlined_stroke(&m.appearance, Arc::make_mut(&mut made));
                made
            }
        };
        // A stroke outlined as a filled path draws only that stroke, also when the path has no fill.
        pieces.push(marked(made, outlined(item) || (filled && !item.is_fill())));
    }
    m.appearance.items.clear();
    m.appearance.contents_index = None;
    m.kind = NodeKind::Group { children: pieces, clip: false };
    Ok(Some(m))
}

/// Gradient meshes clipped to the stroke outline, in a group with the stroke's opacity and blend mode. In
/// a knockout group that opacity defines the group's knockout shape, as a stroke's own does. The clip
/// group was reserved as a paint item.
fn bake_gradient_stroke(
    id: vectorcraft_doc::NodeId,
    path: &PathData,
    rule: FillRule,
    stroke: &vectorcraft_doc::StrokeLayer,
    gradient: &vectorcraft_doc::color::Gradient,
    outline: PathData,
    note: &GradientMeshes<'_>,
) -> Option<Node> {
    use vectorcraft_doc::live::reserve_placement_work;

    if !reserve_placement_work(|| 1) {
        return None;
    }
    let mut clip = Node::path(id, outline, Appearance::default());
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let placed = crate::geometry::outlines_placed();
    let meshes = crate::stroke::gradient_meshes_reserving(&path.to_bezpath(), rule, stroke, gradient, placed, || reserve_placement_work(|| 1));
    if !reserve_placement_work(|| 0) {
        return None;
    }
    if stroke.opacity > 0.0 {
        note(gradient, &meshes);
    }
    let meshes = meshes.into_iter().map(|mesh| Node::new(id, NodeKind::Mesh(mesh)));
    let children = std::iter::once(clip).chain(meshes).map(Arc::new).collect();
    let mut group = Node::new(id, NodeKind::Group { children, clip: true });
    (group.opacity, group.blend, group.knockout_shape) = (stroke.opacity, stroke.blend, stroke.opacity < 1.0);
    group.appearance.effects = stroke.effects.clone();
    Some(group)
}

/// [`bake_appearance_as`] every path and compound path in `n` that it changes, in place.
/// On error, members baked before the error stay baked. The caller drops `n`.
fn bake_appearance_pieces(doc: Option<&Document>, n: &mut Node, outline: Option<OutlineStroke>, note: &GradientMeshes<'_>) -> Result<(), TooComplex> {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        if let Some(m) = bake_appearance_as(doc, n, outline, note)? {
            *n = m;
        }
        return Ok(());
    }
    for c in n.children_mut().into_iter().flatten() {
        if !vectorcraft_doc::live::reserve_placement_work(|| 0) {
            break;
        }
        bake_appearance_pieces(doc, Arc::make_mut(c), outline, note)?;
    }
    Ok(())
}

/// A copy of `doc` ready to export: every live geometry effect baked into plain paths, and the
/// resources of its placed documents' art added ([`Document::with_placed_art`]); `None` when
/// there is nothing to do (export it as is).
pub fn bake_document(doc: &Document) -> Option<Document> {
    bake(doc, None)
}

/// Counts an effect that baking leaves incomplete in `doc` or in the symbols and patterns that its art uses
/// ([`crate::incomplete_bakes`]), for a caller that makes images of art that [`bake_document`] does not
/// bake first. The baked art is dropped, and what it left out besides is not counted.
/// Writers that keep opacity masks count their effects in their own bake.
pub fn count_effects_left_incomplete(doc: &Document) {
    let written = WrittenLayers { hidden: true, non_printing: true, hidden_objects: true, masks: false, tiles: true };
    if leaves_effect_incomplete(doc, written) {
        crate::geometry::note_incomplete_bake();
    }
}

/// Whether baking the written art leaves an effect incomplete. The art and loss counts are discarded.
pub fn leaves_effect_incomplete(doc: &Document, written: WrittenLayers) -> bool {
    discarding_losses(|| {
        crate::geometry::probe_incomplete_effects(|| {
            drop(crate::stroke::without_lobe_fallback(|| bake_document_placing_symbols(doc, true, written)));
        })
    })
}

/// How the written clipping copies fit the object limit.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClipLimit {
    /// The written art makes clipping copies.
    pub made: bool,
    /// The written art exceeds the copy limit.
    pub passed: bool,
}

impl ClipLimit {
    fn from_count(count: usize) -> Self {
        Self { made: count > 0, passed: count > made::limit() }
    }
}

/// Incomplete resources and clipping copy limits for the written art.
#[derive(Debug, Default)]
pub struct IncompleteResources {
    /// Keys of drawn placed files with an incomplete effect.
    pub files: HashSet<String>,
    /// Names of drawn patterns with an incomplete effect.
    pub patterns: HashSet<String>,
    /// Repeat instances in clipping paths outside placed files.
    pub clip_repeats: ClipLimit,
    /// Copies in clipping paths of placed files.
    pub file_clips: ClipLimit,
}

/// Probes clipping copy limits, then bakes the drawn files that show distorted Repeaters, the layers, the
/// pattern tiles and the other drawn files, in that order.
/// Returns incomplete resources and clipping limit flags. Discards the baked art and loss counts.
pub fn resources_left_incomplete(doc: &Document, written: WrittenLayers) -> IncompleteResources {
    let mut probe = BakeProbe::default();
    let every: LayersOf = &|_| written;
    let placing = Some((true, vectorcraft_doc::MAX_SYMBOL_NODES, every));
    discarding_losses(|| {
        let _export = ForExport::enter();
        drop(crate::stroke::without_lobe_fallback(|| bake_with(doc, placing, Some(FileBake::of(written)), &[], None, Some(&mut probe))));
    });
    probe.resources
}

/// Whether an effect in the replacement layers stays incomplete after baking the files drawn by
/// the original layers. File and pattern tile failures are tracked separately. The baked art
/// and loss counts are discarded.
pub fn layers_left_incomplete(doc: &Document, layers: Vec<Arc<Node>>, written: WrittenLayers) -> bool {
    let mut probe = BakeProbe { replacement: Some((layers, written)), ..Default::default() };
    let every: LayersOf = &|_| written;
    let placing = Some((true, vectorcraft_doc::MAX_SYMBOL_NODES, every));
    discarding_losses(|| {
        crate::geometry::probe_incomplete_effects(|| {
            let _export = ForExport::enter();
            drop(crate::stroke::without_lobe_fallback(|| bake_with(doc, placing, Some(FileBake::of(written)), &[], None, Some(&mut probe))));
        })
    })
}

/// What `bake` gives, with the counts of the losses in the art it makes put back.
fn discarding_losses<T>(bake: impl FnOnce() -> T) -> T {
    let (group_effects, art, refusals) = raster_staging_losses();
    let kept = GROUP_EFFECTS_KEPT.get();
    let files = crate::live::unbaked_files();
    let incomplete = crate::geometry::incomplete_bake_counts();
    let _blends = BlendLosses::start();
    let out = bake();
    GROUP_EFFECTS_LOST.set(group_effects);
    GROUP_EFFECTS_KEPT.set(kept);
    ART_LOST.set(art);
    LEFT_OUT.set(refusals);
    crate::live::set_unbaked_files(files);
    crate::geometry::restore_incomplete_bake_counts(incomplete);
    out
}

/// [`bake_document`] for a caller that takes the art of the placed documents that stay from their files
/// itself. The distorted Repeaters in those take nothing from what the others may generate.
pub fn bake_document_leaving_files(doc: &Document) -> Option<Document> {
    bake_with(doc, None, None, &[], None, None)
}

/// [`bake_document`] for a writer that leaves opacity masks and pattern tiles out: the distorted Repeaters
/// in the placed files that only those show take what the other art leaves of what they may generate. The
/// art of files that show no distorted Repeater stays as it is, for the writer to apply the effects in it.
/// An effect left incomplete is counted ([`crate::incomplete_bakes`]).
pub fn bake_document_without_masks(doc: &Document) -> Option<Document> {
    let files = FileBake { masks: false, effects: false };
    crate::counting_incomplete_bakes(|| bake_with(doc, None, Some(files), &[], None, None))
}

/// [`bake_document_leaving_files`] for a `doc` whose layers hold objects taken out of the groups and layers around
/// them. `faces` has a value for each object of a layer, in order: whether the effects of those around
/// it reshape its 3D art and leave images as they are ([`crate::has_paths_only_effects_around`]). Its
/// 3D effects in Render Settings › Rendered then give their shaded faces instead of their image.
pub fn bake_isolated_document(doc: &Document, faces: &[bool]) -> Option<Document> {
    bake_with(doc, None, None, faces, None, None)
}

/// Whether each object in the one layer of `doc`, in order, has a geometry effect that
/// [`bake_isolated_document`] could not apply in full. The objects share the limits of one bake, so one
/// whose effects apply in full on its own can count when those before it used them up.
pub fn incomplete_in_isolated_document(doc: &Document, faces: &[bool]) -> Vec<bool> {
    let mut incomplete = vec![];
    crate::noting_incomplete_effects(|| bake_with(doc, None, None, faces, Some(&mut incomplete), None));
    // Nothing is baked in a document without anything to bake.
    incomplete.resize(faces.len(), false);
    incomplete
}

/// Runs `f` with each [`bake_document`] and [`bake_art`] in it leaving a live object live when a
/// stroke in it is too complex to outline completely, for a caller that expands it itself and
/// reports the stroke.
pub fn keeping_failed_outlines<T>(f: impl FnOnce() -> T) -> T {
    let _keep = Flag::set(&KEEP_FAILED_OUTLINES, true);
    f()
}

/// Runs `f` with each [`bake_document`] and [`bake_art`] in it leaving blends between different spot
/// colors, and the live objects they are in, live, for a caller that separates the document: it
/// gives the keys of a blend the grays of each plate, and the steps then blend ink by ink.
pub fn keeping_spot_blends<T>(f: impl FnOnce() -> T) -> T {
    let _keep = Flag::set(&KEEP_SPOT_BLENDS, true);
    f()
}

/// Is `n` a blend between different spot colors, or a live object with one in it, that
/// [`keeping_spot_blends`] leaves live here?
pub fn keeps_spot_blends(d: &Document, n: &Node) -> bool {
    keeps_spot_blends_in_scope() && blends_spots(d, n)
}

/// Whether [`keeping_spot_blends`] is in effect on this thread.
pub fn keeps_spot_blends_in_scope() -> bool {
    KEEP_SPOT_BLENDS.with(std::cell::Cell::get)
}

/// The scopes of a thread that an operation carries to another thread that does part of its work
/// ([`crate::carry`]): the ones its callers set around it, such as [`keeping_spot_blends`], and the limit
/// that a test lowers.
#[derive(Clone, Copy)]
pub(crate) struct Scopes {
    for_export: bool,
    keep_failed_outlines: bool,
    keys_alone: bool,
    keep_spot_blends: bool,
    keep_inline_graphics: bool,
    #[cfg(test)]
    made_limit: usize,
}

/// The scopes of this thread ([`Scopes`]).
pub(crate) fn scopes() -> Scopes {
    Scopes {
        for_export: FOR_EXPORT.get(),
        keep_failed_outlines: KEEP_FAILED_OUTLINES.get(),
        keys_alone: KEYS_ALONE.get(),
        keep_spot_blends: KEEP_SPOT_BLENDS.get(),
        keep_inline_graphics: graphics::keeps_inline_graphics(),
        #[cfg(test)]
        made_limit: made::lower_limit(),
    }
}

/// Puts `scopes` on this thread ([`scopes`]).
pub(crate) fn set_scopes(scopes: Scopes) {
    FOR_EXPORT.set(scopes.for_export);
    KEEP_FAILED_OUTLINES.set(scopes.keep_failed_outlines);
    KEYS_ALONE.set(scopes.keys_alone);
    KEEP_SPOT_BLENDS.set(scopes.keep_spot_blends);
    graphics::set_keeps_inline_graphics(scopes.keep_inline_graphics);
    #[cfg(test)]
    made::set_lower_limit(scopes.made_limit);
}

/// `n`, art drawn in `doc` with the resources `doc` holds already (a placed document's art in a
/// [`Document::with_placed_art`] copy), with its live geometry effects baked into plain paths;
/// `None` when there is nothing to do.
pub fn bake_art(doc: &mut Document, n: &Node) -> Option<Node> {
    if !needs_bake(n) {
        return None;
    }
    let _restore = Restore(
        PLACING.with(|p| p.take()),
        PLACED_NODES.with(|c| c.replace(0)),
        DROPPED_NODES.with(|c| c.replace(0)),
        LEVEL.with(|c| c.replace(1)),
        UNWRITTEN.with(|c| c.replace(false)),
        COUNTING.replace(true),
        CLIPPING_PATH.with(|c| c.replace(false)),
        DRAWN_HEIGHTS.with_borrow_mut(std::mem::take),
    );
    let _repeaters = RepeaterBudget::enter();
    NESTED_NODES.with(|c| c.set(0));
    NESTED_DROPPED.with(|c| c.set(0));
    crate::drawing_three_d_members(false, || bake_whole(doc, n))
}

/// [`bake_node`] for a whole object of a document, whose art keeps no marks of evaluation on the
/// copies of raised members ([`crate::settle_raised_copies`]).
fn bake_whole(d: &mut Document, n: &Node) -> Option<Node> {
    let mut art = bake_node(d, n)?;
    crate::settle_raised_copies(&mut art);
    Some(art)
}

/// What many pieces of art baked one after another ([`bake_art_within`],
/// [`bake_document_leaving_files_within`]) may still make together.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ArtAllowance {
    /// What their distorted Repeaters and expanded live objects may still generate.
    repeaters: usize,
    /// The objects that the effects in them have added so far.
    made: made::Counts,
}

impl ArtAllowance {
    /// An allowance in which nothing is made yet, with room for `repeaters` objects of distorted Repeaters
    /// and expanded live objects.
    pub fn new(repeaters: usize) -> Self {
        Self { repeaters, made: Default::default() }
    }

    /// This allowance with nothing made yet and room for only `objects` objects that effects add, where the
    /// limit on them is higher: as many in shown art, and as many in hidden art.
    pub fn with_added_objects(self, objects: usize) -> Self {
        Self { made: made::Counts::leaving(objects), ..self }
    }

    /// Runs `bake` within what is left, which is then less by what it made.
    fn spend<T>(&mut self, bake: impl FnOnce() -> T) -> T {
        let limit = REPEATER_LEFT.with(|c| c.get()).map_or(self.repeaters, |outer| outer.min(self.repeaters));
        let (baked, rest) = within_allowance(limit, || {
            self.made.put_back();
            let baked = bake();
            self.made = made::Counts::now();
            baked
        });
        self.repeaters = rest;
        baked
    }
}

/// [`bake_art`] for one of many pieces of art that share the limits on what baking makes: `left` is less
/// by what baking made of `n`. A Repeater or object that does not fit stays as it is.
pub fn bake_art_within(doc: &mut Document, n: &Node, left: &mut ArtAllowance) -> Option<Node> {
    left.spend(|| bake_art(doc, n))
}

/// Bakes art for export and drops live copies from its clipping paths after a refusal. An effect left
/// incomplete is counted ([`crate::incomplete_bakes`]).
pub fn bake_art_for_export_within(doc: &mut Document, n: &Node, left: &mut ArtAllowance) -> Option<Node> {
    let (next_id, allowance) = (doc.peek_next_id(), *left);
    let (baked, refused) = crate::counting_incomplete_bakes(|| {
        // A second run gives out the same ids within the same limits.
        doc.take_back_ids(next_id);
        *left = allowance;
        left_clips::noting_left(|| bake_art_within(doc, n, left))
    });
    if refused && let Some(cleaned) = left_clips::drop_art_clip_copies(baked.as_ref().unwrap_or(n), false) {
        return Some(cleaned);
    }
    baked
}

/// [`bake_document_leaving_files`] for one of many documents that share the limits on what baking makes,
/// as [`bake_art_within`] does for art. An effect left incomplete is counted
/// ([`crate::incomplete_bakes`]).
pub fn bake_document_leaving_files_within(doc: &Document, left: &mut ArtAllowance) -> Option<Document> {
    let allowance = *left;
    crate::counting_incomplete_bakes(|| {
        *left = allowance;
        left.spend(|| bake_document_leaving_files(doc))
    })
}

/// [`bake_document`], and every symbol instance whose symbol's art draws something baking changes
/// (live geometry effects, color adjustments and the rest [`needs_bake`] counts, in its own art or
/// in the art of the symbols it places) replaced by that art as the instance places it, baked
/// ([`placed_symbol_art`]), so the art draws as on the canvas wherever the instance is. For
/// exporters that write each instance's art in its place (PDF, print, EPS, DXF, EMF, WMF), and
/// for SVG, which writes the instances of other symbols as one shared definition. `clip_slices`:
/// whether 9-slice cells are clipped ([`Document::place_symbol_art`]) or not
/// ([`Document::place_symbol_art_unclipped`]), as the exporter places other instances. `layers`:
/// the hidden layers, layers that do not print and hidden objects that the exporter writes.
/// Instances the export does not write (template layers, and the hidden objects and layers
/// `layers` leaves out, with what is in them) stay as they are, and so do instances in a clipping
/// path, which add nothing to the region. An inline graphic of type that shows such a symbol shows a new
/// symbol with the art baked at the scale and angle that the type gives it, also in type that paints as a
/// clipping path ([`graphics::bake_inline_graphics`]). The symbols' own art is left as it is. When `layers` tells
/// that the exporter writes the art of opacity masks and pattern tiles, that of the enabled masks and
/// of the patterns that the written art uses is baked too, the tiles after the layers, out of the same
/// allowances. An effect left incomplete is counted ([`crate::incomplete_bakes`]).
pub fn bake_document_placing_symbols(doc: &Document, clip_slices: bool, layers: WrittenLayers) -> Option<Document> {
    crate::counting_incomplete_bakes(|| bake(doc, Some((clip_slices, vectorcraft_doc::MAX_SYMBOL_NODES, layers))))
}

/// [`bake_document_placing_symbols`] for an exporter that does not write the same in every layer:
/// `layers` gives what it writes in each top-level layer. A placed file is baked once with what is written
/// in any layer, and counts as drawing when a layer that shows it has it written.
pub fn bake_document_placing_symbols_by_layer(doc: &Document, clip_slices: bool, layers: &dyn Fn(&Node) -> WrittenLayers) -> Option<Document> {
    let files = FileBake { masks: doc.layers.iter().any(|l| layers(l).masks), effects: true };
    crate::counting_incomplete_bakes(|| bake_with(doc, Some((clip_slices, vectorcraft_doc::MAX_SYMBOL_NODES, layers)), Some(files), &[], None, None))
}

/// Restores what [`bake`] changes in the thread's baking state when it ends.
struct Restore(Option<Rc<Placing>>, u64, u64, usize, bool, bool, bool, OnceCell<DrawnHeights>);

impl Drop for Restore {
    fn drop(&mut self) {
        PLACING.with(|p| *p.borrow_mut() = self.0.take());
        PLACED_NODES.with(|c| c.set(self.1));
        DROPPED_NODES.with(|c| c.set(self.2));
        LEVEL.with(|c| c.set(self.3));
        UNWRITTEN.with(|c| c.set(self.4));
        COUNTING.set(self.5);
        CLIPPING_PATH.with(|c| c.set(self.6));
        DRAWN_HEIGHTS.with_borrow_mut(|heights| *heights = std::mem::take(&mut self.7));
    }
}

/// The count of [`NESTED_NODES`] that the art of a symbol instance starts from, for an instance inside
/// the art of others: `inside` a symbol whose art is being made, or in art that this bakes for one.
/// `None` for other instances and where no export counts them.
pub(crate) fn nested_count(inside: bool) -> Option<u64> {
    (COUNTING.get() && (inside || INSTANCE_DEPTH.get() > 0)).then(|| NESTED_NODES.get())
}

/// Do `total` objects of nested symbol art, with [`NESTED_DROPPED`], keep to
/// [`crate::SYMBOL_ART_MAX_NODES`]? Counted in [`LEFT_OUT`] when they do not.
pub(crate) fn nested_has_room(total: u64) -> bool {
    let fits = total.saturating_add(NESTED_DROPPED.get()) <= crate::SYMBOL_ART_MAX_NODES;
    if !fits {
        note_left_out();
    }
    fits
}

/// Raise [`NESTED_NODES`] to `total`, unless the art made since has passed it already. `false`, with
/// the count as it was, when the total and [`NESTED_DROPPED`] pass [`crate::SYMBOL_ART_MAX_NODES`]; art
/// `made` already then counts as dropped.
pub(crate) fn nested_reaches(total: u64, made: bool) -> bool {
    let (before, dropped) = (NESTED_NODES.get(), NESTED_DROPPED.get());
    let total = total.max(before);
    let fits = nested_has_room(total);
    if fits {
        NESTED_NODES.set(total);
    } else if made {
        NESTED_DROPPED.set(dropped.saturating_add(total - before));
    }
    fits
}

/// The objects of nested symbol art counted so far, in [`NESTED_NODES`] and [`NESTED_DROPPED`], before
/// an attempt that may be discarded and made again.
pub(crate) fn nested_counts() -> (u64, u64) {
    (NESTED_NODES.get(), NESTED_DROPPED.get())
}

/// Go back to the counts [`nested_counts`] gave before an attempt that is discarded.
pub(crate) fn restore_nested((nodes, dropped): (u64, u64)) {
    NESTED_NODES.set(nodes);
    NESTED_DROPPED.set(dropped);
}

/// Run `f` as an export that has counted no nested symbol art does; what `f` gives and the counts
/// after it ([`nested_counts`]).
#[cfg(test)]
pub(crate) fn counting_nested<T>(f: impl FnOnce() -> T) -> (T, (u64, u64)) {
    let (before, counting) = (nested_counts(), COUNTING.replace(true));
    restore_nested((0, 0));
    let out = f();
    let counted = nested_counts();
    restore_nested(before);
    COUNTING.set(counting);
    (out, counted)
}

/// Put [`NESTED_NODES`] back to `count`, which [`nested_count`] gave for an instance whose art is then
/// not made.
pub(crate) fn nested_back_to(count: Option<u64>) {
    if let Some(count) = count {
        NESTED_NODES.set(count);
    }
}

/// Run `f` without counting the art it makes in [`NESTED_NODES`], for art that a limit of its own counts.
pub(crate) fn uncounted<T>(f: impl FnOnce() -> T) -> T {
    let counting = COUNTING.replace(false);
    let out = f();
    COUNTING.set(counting);
    out
}

/// [`bake_document`], or with `placing` [`bake_document_placing_symbols`] with that `clip_slices`,
/// [`Placing::most_nodes`] and [`Placing::layers`].
fn bake(doc: &Document, placing: Option<(bool, u64, WrittenLayers)>) -> Option<Document> {
    let _export = ForExport::enter();
    let Some((clip_slices, most_nodes, layers)) = placing else {
        return bake_with(doc, None, Some(FileBake { masks: true, effects: true }), &[], None, None);
    };
    let every: &dyn Fn(&Node) -> WrittenLayers = &|_| layers;
    bake_with(doc, Some((clip_slices, most_nodes, every)), Some(FileBake::of(layers)), &[], None, None)
}

/// The [`Placing::layers`] of each top-level layer.
type LayersOf<'a> = &'a dyn Fn(&Node) -> WrittenLayers;

#[derive(Default)]
struct BakeProbe {
    resources: IncompleteResources,
    replacement: Option<(Vec<Arc<Node>>, WrittenLayers)>,
}

/// Counts clipping copies in the original layers and drops excess copies from the layers to bake.
fn check_clip_limits(
    placed: &mut Cow<'_, Document>,
    masks: bool,
    enter_layer: &dyn Fn(&Node),
    probe: Option<&mut BakeProbe>,
    replacement: Option<(Vec<Arc<Node>>, WrittenLayers)>,
) -> Option<PlacedFiles> {
    let repeats = left_clips::repeat_clip_limit(placed, masks, enter_layer);
    let (files, resources) = match placed {
        Cow::Owned(d) => left_clips::file_clip_limit(d, masks, enter_layer),
        Cow::Borrowed(_) => (ClipLimit::default(), None),
    };
    if let Some(probe) = probe {
        probe.resources.clip_repeats = repeats;
        probe.resources.file_clips = files;
    }
    let replacing_layers = replacement.is_some();
    let replacement_files = replacement.and_then(|replacement| replace_layers(placed, replacement));
    if let Some(first) = placed.layers.first() {
        enter_layer(first);
    }
    if repeats.passed {
        left_clips::drop_clip_repeats(placed.to_mut());
    }
    if let Some(resources) = resources {
        left_clips::drop_file_clip_copies(placed.to_mut(), &resources);
    }
    if repeats.passed || files.passed {
        if !replacing_layers {
            crate::note_incomplete_effect();
        }
        count_left_out();
        count_left_out_art();
    }
    replacement_files
}

/// Keep the file order and depths from the original layers. Bake only the files they draw.
fn replace_layers(placed: &mut Cow<'_, Document>, (layers, written): (Vec<Arc<Node>>, WrittenLayers)) -> Option<PlacedFiles> {
    let files = if let Cow::Owned(d) = placed {
        let by_layer = vec![written; d.layers.len()];
        let mut files = PlacedFiles::of(d, &by_layer, FileBake::of(written));
        files.others.clear();
        Some(files)
    } else {
        None
    };
    placed.to_mut().layers = layers;
    files
}

/// [`bake`] with the `faces` of [`bake_isolated_document`], and with [`Placing::layers`] by top-level
/// layer. `files`: how the art of the placed files is baked too ([`PlacedFiles`]), `None` to leave it to
/// the caller. `incomplete` gets a value for each object that `faces` has one for
/// ([`incomplete_in_isolated_document`]), and `probe` tracks incomplete files and patterns separately and
/// can supply replacement layers. When a limit leaves art as it is, its clipping paths lose the effects
/// that make copies ([`left_clips::drop_clip_copies`]). With `files` and without `probe`, it measures where
/// the art of files placed in pattern tiles paints past their boxes.
fn bake_with(
    doc: &Document,
    placing: Option<(bool, u64, LayersOf<'_>)>,
    files: Option<FileBake>,
    faces: &[bool],
    incomplete: Option<&mut Vec<bool>>,
    probe: Option<&mut BakeProbe>,
) -> Option<Document> {
    let measure_tiles = files.is_some() && probe.is_none();
    let (baked, left) = left_clips::noting_left(|| bake_all(doc, placing, files, faces, incomplete, probe));
    let mut baked = baked?;
    if left {
        left_clips::drop_clip_copies(&mut baked, placing.is_some());
    }
    if measure_tiles {
        crate::file_reach::measure_tiles(&mut baked);
    }
    Some(baked)
}

/// Collects the symbols to bake for each set of layer export settings. `by_layer`: what the export writes
/// in each layer of `placed`.
fn placing_for(placed: &Document, clip_slices: bool, most_nodes: u64, by_layer: &[WrittenLayers]) -> Placing {
    let mut symbols = HashSet::new();
    // Tracks symbols that show Repeaters, including through placed files.
    let mut repeaters: Vec<(WrittenLayers, RepeaterSymbols)> = vec![];
    for layers in written_together(by_layer) {
        symbols.extend(drawn_symbols(placed, layers));
        repeaters.push((layers, repeater_symbols(placed, layers)));
    }
    let mut symbol_ids = HashSet::new();
    for s in &placed.symbols {
        s.art.walk(&mut |n| {
            symbol_ids.insert(n.id);
        });
    }
    // The placed files are baked before the first layer is entered.
    let layers = std::cell::Cell::new(by_layer.first().copied().unwrap_or_default());
    let (masks, graphics, symbol_names, graphic_objects, live_masks, in_tiles) = Default::default();
    Placing {
        symbols,
        repeaters,
        symbol_ids,
        clip_slices,
        most_nodes,
        layers,
        masks,
        graphics,
        inline_moves: Default::default(),
        symbol_names,
        graphic_objects,
        live_masks,
        in_tiles,
        clip_elements: OnceCell::new(),
    }
}

/// [`bake_with`] with the art that the limits leave as it is.
fn bake_all(
    doc: &Document,
    placing: Option<(bool, u64, LayersOf<'_>)>,
    files: Option<FileBake>,
    faces: &[bool],
    mut incomplete: Option<&mut Vec<bool>>,
    mut probe: Option<&mut BakeProbe>,
) -> Option<Document> {
    let mut placed = doc.with_placed_art();
    // Before the symbols to place are found, as an envelope in one can ask for these.
    let masks = files.is_some_and(|files| files.masks);
    let _files = EffectFiles::enter(&placed, masks, masks && placing.is_some());
    let replacement = probe.as_mut().and_then(|probe| probe.replacement.take());
    let replacing_layers = replacement.is_some();
    let written = placing.map(|(_, _, layers)| layers);
    let (placing, heights, by_layer) = {
        let replaced = replacement.as_ref().map(|(layers, _)| {
            let mut d = placed.as_ref().clone();
            d.layers = layers.clone();
            d
        });
        let art = replaced.as_ref().unwrap_or(&placed);
        let by_layer: Vec<WrittenLayers> = written.map_or_else(Vec::new, |layers| art.layers.iter().map(|l| layers(l)).collect());
        let placing = placing.map(|(clip_slices, most_nodes, _)| placing_for(art, clip_slices, most_nodes, &by_layer));
        // Measure placed art before baking tiles.
        let heights = placing.as_ref().filter(|p| !p.symbols.is_empty()).map_or_else(OnceCell::new, |_| DrawnHeights::of(art).into());
        (placing, heights, by_layer)
    };
    let in_any = by_layer.iter().copied().reduce(WrittenLayers::and_what);
    let enter_layer = |l: &Node| {
        if let Some(written) = written {
            PLACING.with(|p| p.borrow().iter().for_each(|p| p.layers.set(written(l))));
        }
    };
    // A bake inside another one (of art an effect makes) places symbols only when it asks to.
    let _restore = Restore(
        PLACING.with(|p| p.replace(placing.map(Rc::new))),
        PLACED_NODES.with(|c| c.replace(0)),
        DROPPED_NODES.with(|c| c.replace(0)),
        LEVEL.with(|c| c.replace(1)),
        UNWRITTEN.with(|c| c.replace(false)),
        COUNTING.replace(true),
        CLIPPING_PATH.with(|c| c.replace(false)),
        DRAWN_HEIGHTS.replace(heights),
    );
    let _reached = ReachedBefore::enter();
    let _repeaters = RepeaterBudget::enter();
    NESTED_NODES.with(|c| c.set(0));
    NESTED_DROPPED.with(|c| c.set(0));
    // Before anything is baked, as the art of a file is taken in by what is baked around it. A caller that
    // takes the files' art itself draws none from here.
    let replacement_files = if files.is_some() || written.is_some() || replacing_layers {
        check_clip_limits(&mut placed, masks, &enter_layer, probe.as_deref_mut(), replacement)
    } else {
        None
    };
    // A file is baked once for all the layers that show it.
    in_any.into_iter().for_each(enter_written);
    // A regular bake finds its files after the clip checks.
    let mut files = if replacing_layers {
        replacement_files
    } else {
        match &placed {
            Cow::Owned(d) => files.map(|files| PlacedFiles::of(d, &by_layer, files)),
            Cow::Borrowed(_) => None,
        }
    };
    if let (Some(files), Cow::Owned(d)) = (&mut files, &mut placed)
        && files.bake_drawn(d, probe.as_mut().map(|probe| &mut probe.resources.files))
    {
        let written: Vec<WrittenLayers> = PLACING.with_borrow(|p| p.iter().flat_map(|p| p.repeaters.iter().map(|(layers, _)| *layers)).collect());
        let repeaters: Vec<_> = written.into_iter().map(|layers| (layers, repeater_symbols(d, layers))).collect();
        PLACING.with_borrow_mut(|p| {
            if let Some(placing) = p.as_mut().and_then(Rc::get_mut) {
                placing.repeaters = repeaters;
            }
        });
    }
    let to_bake = |l: &Arc<Node>| {
        enter_layer(l);
        needs_bake(l) || holds_export_art(l)
    };
    let tiles_left = || !tiles_to_bake(&placed, &by_layer, &OnceCell::new()).is_empty();
    if !placed.layers.iter().any(to_bake) && !tiles_left() {
        let Cow::Owned(mut d) = placed else { return None };
        bake_after_layers(&mut d, files.as_mut(), &by_layer, probe);
        return Some(d);
    }
    let mut d = placed.into_owned();
    NESTED_NODES.with(|c| c.set(0));
    NESTED_DROPPED.with(|c| c.set(0));
    let layers = d.layers.clone();
    d.layers = crate::drawing_three_d_members(false, || {
        layers
            .iter()
            .map(|layer| {
                enter_layer(layer);
                bake_layer(&mut d, layer, faces, incomplete.as_deref_mut())
            })
            .collect()
    });
    bake_after_layers(&mut d, files.as_mut(), &by_layer, probe);
    Some(d)
}

/// Bakes the rest of `d` once its layers are baked: the tiles of patterns, then the placed files that were
/// left for after the layers, with the tiles that only their baked art uses, and last the files that do
/// not draw. `by_layer`: what the export writes in each layer.
fn bake_after_layers(d: &mut Document, files: Option<&mut PlacedFiles>, by_layer: &[WrittenLayers], mut probe: Option<&mut BakeProbe>) {
    let in_any = by_layer.iter().copied().reduce(WrittenLayers::and_what);
    let mut done = HashSet::new();
    bake_tiles(d, by_layer, &mut done, probe.as_deref_mut().map(|probe| &mut probe.resources.patterns));
    in_any.into_iter().for_each(enter_written);
    let Some(files) = files else { return };
    if files.bake_effects(d, probe.as_deref_mut().map(|probe| &mut probe.resources.files)) {
        bake_tiles(d, by_layer, &mut done, probe.map(|probe| &mut probe.resources.patterns));
        in_any.into_iter().for_each(enter_written);
    }
    files.bake_others(d);
}

/// Bakes the whole layer or tracks faces and incomplete effects for its children.
fn bake_layer(d: &mut Document, layer: &Arc<Node>, faces: &[bool], mut incomplete: Option<&mut Vec<bool>>) -> Arc<Node> {
    if !faces.contains(&true) && incomplete.is_none() {
        return bake_whole(d, layer).map(Arc::new).unwrap_or_else(|| layer.clone());
    }
    let mut layer = layer.clone();
    let whole = Arc::make_mut(&mut layer);
    let mut changed = false;
    for (c, faces) in whole.children_mut().into_iter().flatten().zip(faces) {
        FACES.set(*faces);
        let mut bake = || crate::group::taken_from_around(*faces, || one_deeper(|| bake_node(d, c)));
        let baked = if let Some(incomplete) = incomplete.as_deref_mut() {
            let (baked, failed) = crate::noting_incomplete_effects(bake);
            incomplete.push(failed);
            baked
        } else {
            bake()
        };
        if let Some(baked) = baked {
            *c = Arc::new(baked);
            changed = true;
        }
    }
    if changed {
        crate::settle_raised_copies(whole);
    }
    layer
}

/// Set what the export writes to `written` for the art that is looked at or baked next, which no one layer
/// holds.
fn enter_written(written: WrittenLayers) {
    PLACING.with(|p| p.borrow().iter().for_each(|p| p.layers.set(written)));
}

/// What the export writes in each layer, as `by_layer` gives it, and in any of several of them, each value
/// once.
fn written_together(by_layer: &[WrittenLayers]) -> Vec<WrittenLayers> {
    let (mut all, mut seen) = (Vec::<WrittenLayers>::new(), HashSet::new());
    for &layers in by_layer {
        if seen.contains(&layers) {
            continue;
        }
        let with_others: Vec<_> = all.iter().map(|other| other.and_what(layers)).collect();
        all.extend(std::iter::once(layers).chain(with_others).filter(|written| seen.insert(*written)));
    }
    all
}

/// Bake the tiles of the patterns that the baked layers of `d` use: an effect can add or drop a use of one. Each is
/// baked with what the export writes in any of the layers that show it, which `by_layer` gives for each layer. The
/// names of those with an effect left incomplete go to `incomplete`. Those at the places in `done` were baked
/// before, and those baked here are added to it.
/// The outer ones come first: once baked, they can draw the tiles in them deeper, which counts for
/// the symbol art placed in those.
fn bake_tiles(d: &mut Document, by_layer: &[WrittenLayers], done: &mut HashSet<usize>, mut incomplete: Option<&mut HashSet<String>>) {
    let places = PLACING.with(|p| p.borrow().as_ref().is_some_and(|p| !p.symbols.is_empty()));
    let files = OnceCell::new();
    let mut tiles = tiles_to_bake(d, by_layer, &files);
    while let Some((i, level, written)) = tiles.pop() {
        if !done.insert(i) {
            continue;
        }
        let Some((name, art)) = d.patterns.get(i).map(|p| (p.name.clone(), p.art.clone())) else { continue };
        LEVEL.with(|c| c.set(level));
        enter_written(written);
        let mut bake_tile = |n: &Arc<Node>| bake_node(d, n).map(Arc::new).unwrap_or_else(|| n.clone());
        let mut bake = || -> Vec<Arc<Node>> { baking_tiles(|| crate::drawing_three_d_members(false, || art.iter().map(&mut bake_tile).collect())) };
        let baked = if let Some(names) = incomplete.as_deref_mut() {
            let (baked, failed) = crate::noting_incomplete_effects(bake);
            if failed {
                names.insert(name);
            }
            baked
        } else {
            bake()
        };
        // Only art that draws other tiles can change how deep those draw.
        let again = places
            && art.iter().zip(&baked).any(|(old, new)| !Arc::ptr_eq(old, new) && [old, new].into_iter().any(|n| draws_tiles(n, &mut HashSet::new())));
        if let Some(p) = d.patterns.get_mut(i) {
            p.art = baked;
        }
        if again {
            tiles = tiles_to_bake(d, by_layer, &files);
        }
    }
}

/// Can the art of `n` draw pattern tiles: with a pattern of its own, or as the art of a symbol or placed
/// file? The art of the masks in `seen` was looked into before, as objects can share a mask.
fn draws_tiles(n: &Node, seen: &mut HashSet<*const Node>) -> bool {
    use vectorcraft_doc::swatches::{node_paints, override_paints};
    let own = matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
        || node_paints(n).chain(override_paints(n)).any(|p| matches!(p, Paint::Pattern { .. }));
    if own || n.extras().mask.as_ref().is_some_and(|m| seen.insert(Arc::as_ptr(&m.art)) && draws_tiles(&m.art, seen)) {
        return true;
    }
    n.children().is_some_and(|ch| ch.iter().any(|c| draws_tiles(c, seen)))
}

#[cfg(test)]
mod tests;
