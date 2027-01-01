//! Live objects (blends, envelopes, gradient meshes, repeats) evaluated alike for the renderer and
//! every exporter, with what the pure evaluation in [`vectorcraft_doc::live`] can't do itself
//! ([`Hooks`]): type inside an envelope distorts as its glyph outlines, run by run
//! ([`outline_text`]); symbol instances as their symbol's art; with Distort Appearance strokes and
//! geometry effects bend with the art ([`bake_appearance`], and [`bake_container_appearance`] for
//! groups and for the art of type, symbol instances, live objects and placed documents), except
//! type's strokes, which paint along its bent outlines at their own weight
//! ([`bake_type_appearance`], #6644); with Distort Pattern Fills the pattern tiles do; the effects in
//! a placed document's art follow its placement.

use std::cell::{Cell, OnceCell};
use std::sync::Arc;

use craft_geom::{Affine, Rect, Vec2};
use vectorcraft_doc::image_quad::{Density, max_stretch};
use vectorcraft_doc::live::{self, Hooks, Outliner, TileArt};
use vectorcraft_doc::placed_document::{FileArt, SourceArt, largest_baked_use, rebase_materialized_art};
use vectorcraft_doc::{Document, Node, NodeKind, Scaling};

use crate::bake::bake_appearance_for_effects;
use crate::reshape::separate_type_paint;
use crate::stroke::{note_lobe_fallback, with_lobe_fallback, without_lobe_fallback};
use crate::{bake_appearance, bake_container_appearance, bake_type_appearance, outline_text, paint_groups};

/// Most objects that baking the appearance of one group may generate, the art of the live objects in
/// it included, before that art is charged to the limit of the caller, such as print's.
const MAX_ROW_GROUP_WORK: usize = 200_000;

/// The text outliner live evaluation uses: type as its glyph outlines, one path per run in the
/// run's paint ([`outline_text`]).
pub fn text_outliner() -> Outliner<'static> {
    Some(&outline_text)
}

/// Type outlined, or a symbol instance as its painted symbol art (from `doc`) placed by the instance,
/// through the symbol's 9-slice guides when it has them ([`Document::place_symbol_art`], `None`
/// past its object limit). As an [`OutlineHook`](crate::OutlineHook), it gives compound shapes and
/// Pathfinder operations the symbol instances among their members. The group around the art takes
/// the instance's box angle, and the art's boxes turn with it, as Break Link turns them.
pub fn outline_object(doc: Option<&Document>, n: &Node) -> Option<Node> {
    outline_object_within(doc, n, None)
}

/// [`outline_object`], with `None` for an instance whose art `fits` turns down. Before the art is
/// placed, it gets the objects of the symbol's art, and then the most that 9-slice guides can make of
/// them.
pub(crate) fn outline_object_within(doc: Option<&Document>, n: &Node, fits: Option<&dyn Fn(u64) -> bool>) -> Option<Node> {
    outline_placed(doc, n, true, fits)
}

/// [`outline_object_within`], which clips the cells of 9-slice guides or, without `clip_slices`,
/// places each object once by them ([`Document::place_symbol_art_unclipped`]).
pub(crate) fn outline_placed(doc: Option<&Document>, n: &Node, clip_slices: bool, fits: Option<&dyn Fn(u64) -> bool>) -> Option<Node> {
    match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            let doc = doc?;
            let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
            let counted = OnceCell::new();
            let source_count = || *counted.get_or_init(|| sym.art.count_with_masks());
            let shown = || vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
            // Art that `fits` turns down is not placed, so it takes no placement work. The instance's
            // own colors can change how many pieces the guides make.
            let fitting = match fits {
                Some(fits) => {
                    if !live::reserve_placement_work(|| 0) || !fits(source_count() as u64) {
                        return None;
                    }
                    let art = shown();
                    if let Some(map) = doc.symbol_slice_map(symbol, *xf)
                        && !fits(if clip_slices { map.most_placed(&art, doc) } else { map.most_placed_unclipped(&art, doc) })
                    {
                        return None;
                    }
                    Some(art)
                }
                None => None,
            };
            let charges = live::PlacementCharges::now();
            if !live::reserve_placement_work(|| source_count().saturating_add(1)) {
                return None;
            }
            let art = fitting.unwrap_or_else(shown);
            let reserve = |most: u64| {
                fits.is_none_or(|fits| fits(most)) && live::reserve_placement_work(|| most.saturating_sub(source_count() as u64) as usize)
            };
            let placed = if clip_slices || doc.symbol_slice_map(symbol, *xf).is_none() {
                doc.place_symbol_art_reserving_for_angle(symbol, &art, *xf, n.bbox_angle, reserve)
            } else {
                doc.place_symbol_art_unclipped_reserving(symbol, &art, *xf, reserve)
            };
            // Art past the most that the guides may make, or that `fits` turns down now, is not placed either.
            let Some(mut art) = placed else {
                charges.take_back_unrefused();
                return None;
            };
            // The instance draws the definition's root even when the definition is hidden.
            art.visible = true;
            let mut out = Node::group(n.id, vec![Arc::new(art)]);
            out.bbox_angle = n.bbox_angle;
            Some(out)
        }
        _ => outline_text(n),
    }
}

/// Bake the geometry effects of a clipping member, marked as a clipping path or not, while keeping
/// a path's paints and clipping geometry. A group or layer keeps its members, and type becomes the
/// glyph outlines its effects reshape, both without paint, as they clip without effects. An image,
/// gradient mesh or placed document with geometry effects becomes one path of its reshaped region. The
/// shapes that an image's own fills and strokes paint ([`crate::has_item_geometry`]) are not part of that
/// region, and a clipping path does not paint them ([`Node::clip_paint`]).
pub fn bake_clip_appearance(n: &Node) -> Option<Node> {
    bake_clip_appearance_reserving(n, None)
}

/// [`bake_clip_appearance`] with the art it generates, such as the patches of a gradient mesh, charged
/// to `reserve`. `None` after a refusal.
pub(crate) fn bake_clip_appearance_reserving(n: &Node, reserve: Option<&dyn Fn(usize) -> bool>) -> Option<Node> {
    let bakes = matches!(
        n.kind,
        NodeKind::Path { guide: false, .. }
            | NodeKind::Compound { .. }
            | NodeKind::Group { .. }
            | NodeKind::Layer { .. }
            | NodeKind::Text(_)
            | NodeKind::Image(_)
            | NodeKind::Mesh(_)
            | NodeKind::PlacedDocument(_)
    );
    if !bakes {
        return None;
    }
    let mut art = crate::clip::with_clip_effects_applied_reserving(n, || true, reserve)?;
    // A group that is a clipping path paints nothing ([`Node::clip_paint`]). Type in it can have
    // strokes, whose widths an Outline Stroke effect has taken.
    if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Text(_)) {
        crate::reshape::for_each_leaf(&mut art, &mut |glyphs| {
            glyphs.appearance.items.clear();
            glyphs.appearance.contents_index = None;
        });
    }
    Some(art)
}

/// The hooks that evaluate a live object in a clipping path for the region it clips to: type as its
/// glyphs alone in the paint of its characters, without its painted frame, no opacity masks and, with
/// Distort Appearance, geometry effects that bend with the art. `symbols` lists the document's symbols.
pub fn clip_region_hooks(symbols: Option<&Document>) -> Hooks<'_> {
    Hooks {
        outline: text_outliner(),
        outline_clip: Some(&crate::clip::glyph_runs),
        appearance: Some(&bake_clip_appearance),
        clip_appearance: Some(&bake_clip_appearance),
        symbols,
        clipping: true,
        visible_appearance_only: true,
        without_masks: true,
        takes_shapes: Some(crate::holds_pathfinder),
        ..Default::default()
    }
}

/// The tiles that pattern swatch `name` of `doc`, placed by `xf`, lays over `region` for an envelope
/// to bend. `art` evaluates the tile's art where the pattern stores it, which cuts the symbols in it
/// at the size they have there. Their art keeps its own origin ([`Mounted`]), as the fill that places
/// the tile is rebased already. Everything in a tile then scales with the pattern, as the canvas
/// draws it. `reserve` is charged for the objects of the tiles before they are made.
pub(crate) fn warp_tiles(
    doc: Option<&Document>,
    name: &str,
    xf: Affine,
    region: Rect,
    art: TileArt,
    reserve: impl Fn(usize) -> bool,
) -> Option<Vec<Node>> {
    let scaling = Scaling { strokes: true, effects: Some(crate::scale_effect), symbol_art_strokes: true, patterns: true, ..Default::default() };
    let art = |n: &Node| {
        let _origin = Mounted::enter(Vec2::ZERO);
        crate::geometry::with_outlines_placed(xf, || art(n))
    };
    doc?.pattern(name)?.instances_in_for_warp_reserving(xf, region, scaling, &art, reserve)
}

/// [`outline_object`], with the art of a symbol instance rebased to `origin`. Its 9-slice cells are
/// clipped only for a writer that clips ([`crate::bake::clips_slices`]).
fn outline_rebased(doc: Option<&Document>, n: &Node, origin: Vec2) -> Option<Node> {
    let mut placed = outline_placed(doc, n, crate::bake::clips_slices(), None)?;
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        rebase_materialized_art(&mut placed, origin);
    }
    Some(placed)
}

/// [`outline_object`] for a live member of a group or layer being baked, with the art of a symbol
/// instance rebased to the origin in force ([`Mounted`]). In a group or layer that takes the shapes
/// of its members ([`crate::reshape::PathShapes`]), that art is marked for the group's own fills and
/// strokes ([`vectorcraft_doc::NodeExtras::symbol_art`]).
pub(crate) fn outline_showing(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut art = outline_rebased(doc, n, ORIGIN.get())?;
    if crate::reshape::PathShapes::on() && matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        art.extras_mut().symbol_art = true;
    }
    Some(art)
}

thread_local! {
    /// The origin that the art of symbol instances is rebased to while the appearance of a group or
    /// layer is baked ([`Mounted`]).
    static ORIGIN: std::cell::Cell<Vec2> = const { std::cell::Cell::new(Vec2::ZERO) };
}

/// Until it is dropped, the live members of a group or layer being baked rebase the art of symbol
/// instances to the origin given to [`Self::enter`]. It holds the origin that applied before.
pub(crate) struct Mounted(Vec2);

impl Mounted {
    pub(crate) fn enter(origin: Vec2) -> Self {
        Self(ORIGIN.replace(origin))
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        ORIGIN.set(self.0);
    }
}

/// Does `n` have a 3D effect of its own? Type and symbol instances with one draw the solid of their
/// flat art, without their perspective.
pub(crate) fn makes_solid(n: &Node) -> bool {
    crate::has_solid(n) || crate::has_revolve(n)
}

/// Type `n` with a 3D effect on a fill or stroke of its own, as the one path that the effect builds from
/// outside an envelope ([`crate::solids::type_as_path`]), painted by the type's own fills and strokes. A
/// Pathfinder effect of the type then combines what all of them draw. `None` for other objects and for type
/// that draws its characters ([`draws_item_solids`]).
pub(crate) fn type_with_item_solid(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if draws_item_solids(doc, n) { crate::solids::type_as_path(n) } else { None }
}

/// Is `n` type with a 3D effect on a fill or stroke of its own and none on the type itself, which its own
/// fills and strokes alone paint, without the paint of its characters and frame? Not type whose 3D effect
/// builds nothing before the bend, which draws as its outlines, nor what clipping type paints, nor type
/// whose shapes something takes ([`crate::reshape::PathShapes`]), which builds no faces from them.
pub fn draws_item_solids(doc: Option<&Document>, n: &Node) -> bool {
    let three_d = |fx: &[vectorcraft_doc::Effect]| fx.iter().any(|e| e.visible && crate::is_three_d(&e.id));
    let on_item = matches!(n.kind, NodeKind::Text(_)) && n.appearance.items.iter().any(|i| crate::paints(i) && three_d(i.effects()));
    on_item
        && !three_d(&n.appearance.effects)
        && !n.extras().clip_type_paint
        && !crate::reshape::PathShapes::on()
        && crate::bake::bends_with_three_d_art(doc, n)
}

/// `n`, the group that the pieces of one object's fills and strokes make, with the object's own geometry
/// effects run on it. The 3D effects of the fills and strokes run after those, as on the page.
fn piece_group_effects(doc: Option<&Document>, n: &Node) -> Option<Node> {
    crate::group::keeping_three_d_members(|| crate::group::evaluate_container(doc, n))
}

/// Run `f` with the hooks live evaluation needs; symbols and patterns come from `doc` (without a
/// document, symbol instances and pattern tiles stay as they are). While an export bakes a clipping
/// path, the art gives the region the canvas clips to: type as its glyphs alone, with the width of
/// its strokes for an Outline Stroke effect ([`crate::reshape::clipping_glyph_region`]), strokes and
/// pattern fills left as paint, placed documents as their frames, and symbol instances, which add
/// nothing to it, as they are. The patterns and unlinked masks of the instances' art are rebased to
/// `origin` ([`rebase_materialized_art`]).
fn with_hooks<R>(doc: Option<&Document>, origin: Vec2, f: impl FnOnce(Hooks) -> R) -> R {
    with_hooks_for(doc, origin, false, f)
}

/// [`with_hooks`], with [`Hooks::visible_appearance_only`] set to `visible_only`.
fn with_hooks_for<R>(doc: Option<&Document>, origin: Vec2, visible_only: bool, f: impl FnOnce(Hooks) -> R) -> R {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    // Is the art of a pattern's tile being evaluated? The fill that places the tile is rebased already.
    let in_tile = Cell::new(false);
    let here = || if in_tile.get() { Vec2::ZERO } else { origin };
    let outline = |n: &Node| {
        if let Some(whole) = type_with_item_solid(doc, n) {
            return Some(whole);
        }
        let mut art = outline_rebased(doc, n, here())?;
        // The effects of what an instance in perspective shows run on the flat art, before its plane.
        if n.projection().is_some() && matches!(n.kind, NodeKind::SymbolInstance { .. }) && crate::group::holds_undrawn(&art) {
            crate::group::instance_members_as_drawn(doc, n, &mut art);
        }
        crate::marks::mark_bent_instance(n, &mut art);
        Some(art)
    };
    let tiles = |name: &str, xf: Affine, region: Rect, art: TileArt| {
        let art = |n: &Node| {
            let outer = in_tile.replace(true);
            let art = art(n);
            in_tile.set(outer);
            art
        };
        warp_tiles(doc, name, xf, region, &art, |_| true)
    };
    let container = |n: &Node| {
        let _origin = Mounted::enter(here());
        bake_container_appearance(doc, n, visible_only)
    };
    let appearance = |n: &Node| bake_appearance(doc, n).or_else(|| container(n));
    let type_appearance = |n: &Node| bake_type_appearance(doc, n).or_else(|| container(n));
    let placed_art = |file: &FileArt<'_>| crate::placed::live_art(doc, file);
    let item_pieces = |n: &Node| crate::reshape::item_pieces(doc, n);
    let piece_group_effects = |n: &Node| piece_group_effects(doc, n);
    let hooks = Hooks {
        outline: Some(&outline),
        outline_clip: Some(&crate::reshape::clipping_text_region),
        appearance: Some(&appearance),
        type_appearance: Some(&type_appearance),
        clip_appearance: Some(&bake_clip_appearance),
        clip_region: Some(&crate::clip::live_clip_region),
        visible_appearance_only: visible_only,
        separate_clip: Some(&separate_type_paint),
        separate_clip_paint: Some(&crate::reshape::separate_clip),
        item_pieces: Some(&item_pieces),
        piece_group_effects: Some(&piece_group_effects),
        on_plane: Some(&|n, clipping| !clipping && makes_solid(n)),
        pattern: Some(&tiles),
        symbols: doc,
        placed_art: Some(&placed_art),
        takes_shapes: Some(crate::holds_pathfinder),
        ..Default::default()
    };
    if !crate::bake::baking_clipping_path() {
        return f(hooks);
    }
    // The envelope draws the region of type in perspective on its plane, so it gets the flat one.
    let region = |n: &Node| {
        if n.projection().is_none() {
            return crate::reshape::clipping_glyph_region(n);
        }
        let mut flat = n.clone();
        flat.extras_mut().perspective = None;
        crate::reshape::clipping_glyph_region(&flat)
    };
    f(Hooks { outline_clip: Some(&region), ..hooks.in_clipping_path(true) })
}

thread_local! {
    /// The objects that evaluating the regions of live clipping paths under a reserve left out of the
    /// art on this thread ([`left_out`]).
    static LEFT_OUT: Cell<usize> = const { Cell::new(0) };
}

/// The number of objects that [`with_distort_hooks`] has left out of the art on this thread for the
/// regions of live clipping paths: those charged to its `reserve` that only made a region, and the
/// clipping paths that the regions replaced. A caller that charges what the finished art adds over
/// its source and over what it has reserved adds the difference between two calls, so that these
/// objects do not offset other new ones.
pub(crate) fn left_out() -> usize {
    LEFT_OUT.get()
}

/// Run `f` with the hooks for what an envelope bends with its art, when effects are then applied to
/// that art: strokes, geometry effects, those of groups and layers with their own fills and strokes
/// ([`bake_container_appearance`]), and pattern tiles, as [`with_hooks`] gives them, except that
/// a stroke with a gradient along or across it stays a stroke ([`bake_appearance_for_effects`]).
/// What a clipping path paints is taken out of it first, so its region keeps its shape. `doc` gives
/// the patterns and the swatches that live-effect plug-ins name (without one, pattern fills stay as
/// they are).
///
/// Nothing is baked once `reserve` refuses, nor for art whose shapes something else takes
/// ([`crate::reshape::PathShapes`]), except the region of a live clipping path
/// ([`Hooks::clip_region`]), whose art and path are charged to `reserve`. For a Pathfinder operation
/// or a compound shape that takes the clip group, that region has the paint of the art it stands for
/// ([`crate::clip::clip_operand`]). When the caller requires
/// complete outlines ([`crate::try_live_outlines`]), a stroke too complex to outline in art that does
/// not draw stays a stroke and is not reported ([`crate::HiddenArt`]). While strokes are marked for
/// the effects of a symbol instance's fill and stroke, pattern fills stay as they are, so that each
/// takes those effects as one fill.
pub(crate) fn with_distort_hooks<R>(doc: Option<&Document>, reserve: Option<&dyn Fn(usize) -> bool>, f: impl FnOnce(Hooks) -> R) -> R {
    // Envelopes map type from its glyphs here too, without an engine session.
    vectorcraft_text::register_envelope_ink();
    let open = || !crate::reshape::PathShapes::on() && reserve.is_none_or(|reserve| reserve(0));
    let bake = |bake: &dyn Fn() -> Option<Node>| open().then(|| crate::HiddenArt::bake(bake)).flatten();
    let container = |n: &Node| {
        let visible_only = crate::requires_complete_outlines();
        let Some(reserve) = reserve else { return bake_container_appearance(doc, n, visible_only) };
        let mut left = MAX_ROW_GROUP_WORK;
        match live::with_placement_work(&mut left, || (bake_container_appearance(doc, n, visible_only), 0)) {
            Some((art, _)) => art,
            None => {
                // The caller refuses the whole evaluation, as it does art past its own limit.
                reserve(usize::MAX);
                None
            }
        }
    };
    let appearance = |n: &Node| bake(&|| bake_appearance_for_effects(doc, n).or_else(|| container(n)));
    let type_appearance = |n: &Node| bake(&|| bake_type_appearance(doc, n).or_else(|| container(n)));
    let clip_appearance = |n: &Node| bake(&|| bake_clip_appearance(n));
    let separate_clip_paint = |n: &Node| bake(&|| crate::reshape::separate_clip(n));
    // An operation around the clip group takes the region with the paint of the art it stands for.
    let region_of = |n: &Node, reserve: Option<&dyn Fn(usize) -> bool>| {
        let taken = vectorcraft_doc::intertwine::MarkRaised::on();
        crate::HiddenArt::bake(|| if taken { crate::clip::clip_operand(n, reserve) } else { crate::clip::live_clip_region_reserving(n, reserve) })
    };
    let clip_region = |n: &Node| {
        let Some(reserve) = reserve else { return region_of(n, None) };
        let made = Cell::new(0_usize);
        let charge = |nodes: usize| {
            let accepted = reserve(nodes);
            made.set(made.get().saturating_add(if accepted { nodes } else { 0 }));
            accepted
        };
        let region = reserve(0).then(|| region_of(n, Some(&charge))).flatten();
        let region = region.filter(|region| reserve(region.count_with_masks()));
        let replaced = if region.is_some() { n.count_with_masks() } else { 0 };
        LEFT_OUT.set(LEFT_OUT.get().wrapping_add(made.get()).wrapping_add(replaced));
        region
    };
    let tiles = |name: &str, xf: Affine, region: Rect, art: TileArt| {
        if !open() {
            return None;
        }
        warp_tiles(doc, name, xf, region, art, |_| true)
    };
    f(Hooks {
        appearance: Some(&appearance),
        type_appearance: Some(&type_appearance),
        clip_appearance: Some(&clip_appearance),
        clip_region: Some(&clip_region),
        separate_clip_paint: Some(&separate_clip_paint),
        item_pieces: Some(&|n| crate::reshape::item_pieces(doc, n)),
        piece_group_effects: Some(&|n| bake(&|| piece_group_effects(doc, n))),
        on_plane: Some(&|n, clipping| !clipping && makes_solid(n)),
        pattern: if crate::reshape::marks_strokes() { None } else { Some(&tiles) },
        takes_shapes: Some(crate::holds_pathfinder),
        enter_hidden: Some(&|| Box::new(crate::HiddenArt::enter())),
        ..Default::default()
    })
}

fn with_drawing_hooks<R>(doc: Option<&Document>, f: impl FnOnce(Hooks) -> R) -> R {
    with_hooks_for(doc, Vec2::ZERO, crate::requires_complete_outlines(), f)
}

/// How many expansions kept a retry with less baked art ([`files_that_fit`]).
#[derive(Clone, Copy)]
pub(crate) struct UnbakedFiles {
    /// [`files_shown_unbaked`].
    all: u64,
    /// [`files_shown_undistorted`].
    undistorted: u64,
}

thread_local! {
    /// The expansions on this thread so far.
    static UNBAKED: Cell<UnbakedFiles> = const { Cell::new(UnbakedFiles { all: 0, undistorted: 0 }) };
}

/// Counts expansions on this thread that kept a retry with less baked art.
/// Writers compare the count before and after expanding.
pub fn files_shown_unbaked() -> u64 {
    UNBAKED.get().all
}

/// Counts those of [`files_shown_unbaked`] that show a distorted Repeater without its boundary's effects
/// ([`crate::REPEATER_UNDISTORTED`]) where none would show that way with all the baked art. The others count
/// as art left out ([`crate::art_left_out`]), and so do those that lose other effects of files with it.
pub fn files_shown_undistorted() -> u64 {
    UNBAKED.get().undistorted
}

/// Both counts of this thread ([`files_shown_unbaked`], [`files_shown_undistorted`]).
pub(crate) fn unbaked_files() -> UnbakedFiles {
    UNBAKED.get()
}

/// Put both counts back to what [`unbaked_files`] gave. The art left out is counted elsewhere and stays.
pub(crate) fn set_unbaked_files(files: UnbakedFiles) {
    UNBAKED.set(files);
}

/// What art expanded from a live object shows without the effects that baking applies ([`shown_unbaked`]).
#[derive(Clone, Copy, Default)]
pub(crate) struct ShownUnbaked {
    /// A distorted Repeater that its boundary's effects do not reach.
    repeater: bool,
    /// A placed file with other effects in it.
    file: bool,
}

/// What the art expanded from `n` shows without its effects, with the baked art of placed files that shows now
/// ([`SourceArt`]).
pub(crate) fn shown_unbaked(doc: Option<&Document>, n: &Node) -> ShownUnbaked {
    let shows = |sought: fn(&Document, &Node, crate::WrittenArt) -> bool| doc.is_some_and(|d| sought(d, n, crate::WrittenArt::default()));
    ShownUnbaked { repeater: shows(crate::bake::holds_distorted_repeater), file: shows(crate::bake::shows_unbaked_file) }
}

/// Count a kept retry, which shows less of what baking made of placed files. `source`: its limit, which ends
/// here. `shown`: what shows without its effects, which is asked with that limit and without it.
fn note_unbaked_files(source: Option<SourceArt>, shown: impl Fn() -> ShownUnbaked) {
    let by_retry = shown();
    drop(source);
    // Some of it can show that way without the limit too.
    let without_retry = shown();
    let repeater = by_retry.repeater && !without_retry.repeater;
    let file = by_retry.file && !without_retry.file;
    let UnbakedFiles { all, undistorted } = UNBAKED.get();
    UNBAKED.set(UnbakedFiles { all: all + 1, undistorted: undistorted + u64::from(repeater) });
    if file || !repeater {
        crate::bake::count_left_out_art();
    }
}

/// The result of `attempt`. When it fails, what it spent of the limits around it, and the warnings it
/// gave, are taken back.
pub(crate) fn undoing<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let before = UNBAKED.get();
    let spent = crate::bake::Spent::now();
    let inlines = crate::reshape::inline_counts();
    let ((result, incomplete), fallback) = without_lobe_fallback(|| {
        with_lobe_fallback(|| {
            crate::trial_effects(|| {
                crate::geometry::dropping_failed_outlines(|| crate::group::undoing_failed_member_work(|| live::undoing_failed_work(attempt)))
            })
        })
    });
    if result.is_err() {
        UNBAKED.set(before);
        spent.put_back();
        crate::reshape::set_inline_counts(inlines);
    } else {
        if incomplete {
            crate::note_incomplete_effect();
        }
        if fallback {
            note_lobe_fallback();
        }
    }
    result
}

/// Maximum retries with lower baked limits before trying all source art if baked art is still in use.
pub(crate) const MAX_BAKED_LIMITS: usize = 8;

/// Expand as is, then try lower limits by dropping the largest baked art used each time.
/// Stop lowering the limit when no baked art was used. If the last limit still used baked art,
/// try all source art. Keep the first result that fits and leaves nothing out, or the first result if
/// it used no baked art. Otherwise prefer results that fit, then those that leave out fewer objects
/// ([`live::counting_left_out`]), then the earliest attempt. Expand again with the winning limit.
/// Only the kept result spends the budget and reports warnings. With nothing left in the budget at
/// the start, expand only once. `shown` ([`shown_unbaked`]) is asked with and without a kept retry's
/// limit to choose its warnings.
pub(crate) fn files_that_fit<T>(shown: impl Fn() -> ShownUnbaked, expand: impl Fn() -> T, fits: impl Fn(&T) -> bool) -> T {
    if live::generation_left() == Some(0) {
        return expand();
    }
    let mut limit = None;
    let mut best = ((true, u64::MAX), None);
    for i in 0..=MAX_BAKED_LIMITS + 1 {
        let source = if i > MAX_BAKED_LIMITS { Some(SourceArt::show()) } else { limit.map(SourceArt::past) };
        let attempt = undoing(|| {
            let ((art, largest), left_out) = live::counting_left_out(|| largest_baked_use(&expand));
            let score = (!fits(&art), left_out);
            if score == (false, 0) || (i == 0 && largest.is_none()) { Ok(art) } else { Err((largest, score)) }
        });
        match attempt {
            Ok(art) => {
                if i != 0 {
                    note_unbaked_files(source, &shown);
                }
                return art;
            }
            Err((largest, score)) => {
                if score < best.0 {
                    best = (score, limit);
                }
                let Some(most) = largest else { break };
                limit = Some(if i == MAX_BAKED_LIMITS { 0 } else { most - 1 });
            }
        }
    }
    let (_, best_limit) = best;
    let source = best_limit.map(SourceArt::past);
    let art = expand();
    if best_limit.is_some() {
        note_unbaked_files(source, &shown);
    }
    art
}

/// One level of evaluation of live object `n` ([`live::expand_live_hooks`]).
pub fn expand_live(doc: Option<&Document>, n: &Node) -> Vec<Node> {
    files_that_fit(|| shown_unbaked(doc, n), || with_hooks(doc, Vec2::ZERO, |h| live::expand_live_hooks(n, h)), |_| true)
}

/// [`expand_live`] for a writer that takes at most `most` objects of the art, with how many it has.
/// Try less baked art when needed, starting with the largest files. Prefer results within `most`,
/// then those that leave out fewer objects, then the earliest attempt.
pub fn expand_live_counted(doc: &Document, n: &Node, most: u64) -> (Vec<Node>, u64) {
    let expand = || {
        let art = with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_live_hooks(n, h));
        let count = art.iter().map(|c| c.count() as u64).sum::<u64>();
        (art, count)
    };
    files_that_fit(|| shown_unbaked(Some(doc), n), expand, |(_, count)| *count <= most)
}

/// [`expand_live_for_drawing`] making at most `left` objects, opacity masks included, which it takes
/// from `left`. `None` when they do not fit there or in a placement limit already running
/// ([`live::with_inner_placement_work`]). A placed document whose file isn't read stays in the art
/// an envelope bends ([`Hooks::keep_unread`]), for the caller to refuse.
pub(crate) fn expand_live_charged(doc: Option<&Document>, n: &Node, left: &mut usize) -> Option<Vec<Node>> {
    let made = live::with_inner_placement_work(left, || {
        let art = with_drawing_hooks(doc, |h| live::expand_live_hooks(n, Hooks { keep_unread: true, ..h }));
        let used = art.iter().map(Node::count_with_masks).sum();
        (art, used)
    });
    made.map(|(art, _)| art)
}

/// One level of live evaluation for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_for_drawing(doc: Option<&Document>, n: &Node) -> Vec<Node> {
    with_drawing_hooks(doc, |h| live::expand_live_hooks(n, h))
}

/// [`expand_live_for_drawing`] without a document, asking `take` before the geometry effects of an
/// object are worked out to bend with it, in `n` and in the live objects `n` holds. `take` also gets
/// whether the object is a clipping path or part of one, whose effects all shape its region, those of
/// fills and strokes that don't paint included. For a clip group, it is asked about its clipping path
/// when what that paints is taken out. The effects of an object that `take` refuses are not worked
/// out: they stay on it.
pub(crate) fn expand_live_taking(n: &Node, take: &dyn Fn(&Node, bool) -> bool) -> Vec<Node> {
    with_drawing_hooks(None, |h| {
        // The hooks give nothing for other objects, whose effects stay on their bent art.
        let bakes = |n: &Node| {
            matches!(
                n.kind,
                NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_)
            ) || crate::has_solid(n)
                || crate::has_revolve(n)
                || crate::bake::bakes_container(None, n)
        };
        let clips =
            |n: &Node| matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Image(_) | NodeKind::Mesh(_));
        let taken = |n: &Node| !bakes(n) || take(n, false);
        let appearance = |n: &Node| h.appearance.filter(|_| taken(n)).and_then(|hook| hook(n));
        let type_appearance = |n: &Node| h.type_appearance.filter(|_| taken(n)).and_then(|hook| hook(n));
        let clip_appearance = |n: &Node| h.clip_appearance.filter(|_| !clips(n) || take(n, true)).and_then(|hook| hook(n));
        let separate_clip_paint =
            |n: &Node| h.separate_clip_paint.filter(|_| n.clipping_path().is_none_or(|c| take(c, true))).and_then(|hook| hook(n));
        let hooks = Hooks {
            appearance: Some(&appearance),
            type_appearance: Some(&type_appearance),
            clip_appearance: Some(&clip_appearance),
            separate_clip_paint: Some(&separate_clip_paint),
            ..h
        };
        live::expand_live_hooks(n, hooks)
    })
}

/// Live object `n` evaluated into a plain group ([`live::expanded_group_hooks`]): Expand.
pub fn expanded_live_group(doc: Option<&Document>, n: &Node) -> Node {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_hooks(n, h))
}

/// [`expanded_live_group`] of an envelope that supplies a clipping region ([`Node::clip_shapes`]).
/// Symbol instances add nothing to it: they stay instances, undistorted, and no effect turns their
/// art into art of its own. The graphics that effects map onto other objects are drawn as elsewhere.
/// Type is outlined without the shapes of its painted frame and strokes. With `frame_placed`, the art
/// of each placed document is clipped to its bent frame, by which it clips; without it (an envelope
/// that a clip group clips, in an envelope that supplies a region), that art and type are given as elsewhere.
/// Linked opacity masks do not supply the region, so their art bends as in any other envelope.
pub fn expanded_clipping_live_group(doc: &Document, n: &Node, frame_placed: bool) -> Node {
    fn rename_instances(n: &mut Node, rename: &impl Fn(&mut String)) {
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            rename(symbol);
        }
        for c in n.children_mut().into_iter().flatten() {
            rename_instances(Arc::make_mut(c), rename);
        }
    }
    /// Starts the name an instance has while a 3D effect around it is baked, before a number that
    /// no symbol has after it. An effect that would build from the instance then gives no art.
    const KEPT: &str = "\0kept instance ";
    let number = |s: &vectorcraft_doc::Symbol| s.name.strip_prefix(KEPT)?.split(':').next()?.parse::<usize>().ok();
    let used: std::collections::HashSet<usize> = doc.symbols.iter().filter_map(number).collect();
    let free = (0..=used.len()).find(|i| !used.contains(i)).unwrap_or_default();
    let prefix = format!("{KEPT}{free}:");
    let appearance = |n: &Node| {
        // The shapes an image's own fills and strokes paint would add to the region its frame gives.
        if matches!(n.kind, NodeKind::Image(_)) && crate::has_item_geometry(n) {
            return bake_clip_appearance(n);
        }
        let mut instances = false;
        // Only 3D effects draw the art of the instances in their object.
        if crate::has_solid(n) || crate::has_revolve(n) {
            n.walk(&mut |c| instances |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
        }
        if !instances {
            return bake_appearance(Some(doc), n);
        }
        let mut kept = n.clone();
        rename_instances(&mut kept, &|symbol| symbol.insert_str(0, &prefix));
        let mut art = bake_appearance(Some(doc), &kept)?;
        rename_instances(&mut art, &|symbol| {
            if let Some(name) = symbol.strip_prefix(&prefix) {
                *symbol = name.to_owned();
            }
        });
        Some(art)
    };
    with_hooks(Some(doc), Vec2::ZERO, |h| {
        let clipping = h.in_clipping_path(true);
        let hooks = Hooks { appearance: Some(&appearance), pattern: h.pattern, frame_placed, clipped_art: !frame_placed, ..clipping };
        live::expanded_group_hooks(n, hooks)
    })
}

/// Expand for placement, charging generated copies and image pieces before allocating them.
pub fn expanded_live_group_bounded(doc: Option<&Document>, n: &Node, limit: usize) -> Option<(Node, usize)> {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_bounded(n, h, limit))
}

/// Expand for placement and debit generation work even if the expansion is refused.
pub fn expanded_live_group_charged(doc: Option<&Document>, n: &Node, left: &mut usize) -> Option<(Node, usize)> {
    with_hooks(doc, Vec2::ZERO, |h| live::expanded_group_charged(n, h, left))
}

/// [`expanded_live_group_charged`] of art drawn `scale` times its size: the distorted images in it are
/// cut as finely as [`expand_live_deep_placed`] cuts them, or as in art of its own size when the finer
/// pieces do not fit `left`, which is then debited for that art only.
pub(crate) fn expanded_live_group_scaled_charged(doc: &Document, n: &Node, scale: f64, left: &mut usize) -> Option<(Node, usize)> {
    let expand = |density: Density, left: &mut usize| {
        with_hooks(Some(doc), Vec2::ZERO, |h| live::expanded_group_charged(n, Hooks { density: Some(density), ..h }, left))
    };
    let density = Density::page_at(scale);
    let before = *left;
    let art = expand(density, left);
    if art.is_some() || density.tolerance >= Density::PAGE.tolerance {
        return art;
    }
    *left = before;
    expand(Density::PAGE, left)
}

/// [`expanded_live_group_charged`] for a writer that puts the group in the place of `n`, with the fills and
/// strokes of the groups in it painted ([`paint_groups_charged`]). Where the baked art of placed files does
/// not fit in `left`, or makes a group that the writer can't take (`takes`), they show less of it
/// ([`files_shown_unbaked`]), and only the art that is returned comes off `left`. `None` when no art will do,
/// with the work of one expansion debited and no warning counted.
pub fn painted_live_group_charged(doc: &Document, n: &Node, left: &mut usize, takes: impl Fn(&Node) -> bool) -> Option<Node> {
    let most = *left;
    let expand = || {
        let mut left = most;
        let painted = expanded_live_group_charged(Some(doc), n, &mut left)
            .and_then(|(mut group, _)| paint_groups_charged(doc, &mut group, &mut left).then_some(group))
            .filter(&takes);
        (painted, left)
    };
    let made = undoing(|| {
        let (group, rest) = files_that_fit(|| shown_unbaked(Some(doc), n), expand, |(group, _)| group.is_some());
        *left = rest;
        group.ok_or(())
    });
    made.ok()
}

/// [`expanded_live_group_charged`] with `appearance` in place of [`bake_appearance`] and
/// [`bake_container_appearance`] for the paths, groups and layers that an envelope with Distort
/// Appearance bends, retaining hidden members without expanding their art.
pub fn expanded_live_group_charged_with(
    doc: Option<&Document>,
    n: &Node,
    appearance: &dyn Fn(&Node) -> Option<Node>,
    left: &mut usize,
) -> Option<(Node, usize)> {
    with_hooks_for(doc, Vec2::ZERO, true, |h| {
        let hooks = Hooks { appearance: Some(appearance), ..h };
        live::expanded_group_charged(n, hooks, left)
    })
}

/// Evaluate a live object for drawing into a plain group.
pub fn expanded_live_group_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expanded_group_hooks(n, h))
}

/// `n` with every live object in it replaced by its evaluated art ([`live::expand_deep_hooks`]):
/// what the exporters write for live objects. Where the baked art of placed files does not fit in the
/// budget, they show their own art ([`files_shown_unbaked`]), as in [`expand_live_deep_placed`] and
/// [`expand_live_deep_mounted`].
pub fn expand_live_deep(doc: Option<&Document>, n: &Node) -> Node {
    files_that_fit(|| shown_unbaked(doc, n), || with_hooks(doc, Vec2::ZERO, |h| live::expand_deep_hooks(n, h)), |_| true)
}

/// The art of [`expand_live_deep`] for a writer that looks at it and does not write it, so making it
/// gives no warnings. Its objects and anchors come off `left`, copies and the objects of placed files
/// before they are made. `None` when they do not fit.
pub fn expand_live_deep_to_check(doc: &Document, n: &Node, left: &mut usize) -> Option<Node> {
    expand_apart(doc, n, left, false, |expand| files_that_fit(|| shown_unbaked(Some(doc), n), expand, |_| true))
}

/// [`expand_live_deep_to_check`] for a caller that measures the art: `None` also where it is not complete, as
/// when placed files fit only with less of their baked art.
pub(crate) fn expand_live_deep_to_measure(doc: &Document, n: &Node, left: &mut usize) -> Option<Node> {
    expand_apart(doc, n, left, true, |expand| expand())
}

/// What `make` gives with the expansion of `n`, as [`expand_live_deep_to_check`] tells. With `complete`, `None`
/// also where a limit left art out.
fn expand_apart(doc: &Document, n: &Node, left: &mut usize, complete: bool, make: impl FnOnce(&dyn Fn() -> Node) -> Node) -> Option<Node> {
    let most = *left;
    let expand = || {
        // The limit counts the art of a placed file once it is made, so what a hook is asked for has
        // the same room of its own. A request past it refuses all the art.
        let room = Cell::new(most);
        let reserve = |count: usize| {
            let rest = room.get().checked_sub(count);
            room.set(rest.unwrap_or(0));
            live::fits_placement_work(if rest.is_some() { 0 } else { usize::MAX })
        };
        with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_deep_hooks(n, Hooks { reserve: Some(&reserve), ..h }))
    };
    let mut art = None;
    // An attempt that fails takes back the warnings it gave, and the refusals that tell whether its art is
    // complete, so those are looked at before.
    let _: Result<(), ()> = undoing(|| {
        let refusals = live::generation_refusals();
        art = live::with_placement_size(left, || make(&expand));
        if complete && live::generation_refusals() != refusals {
            art = None;
        }
        Err(())
    });
    art
}

/// [`expand_live_deep`] for a writer that draws the art under `placed` (in an instance or a
/// pattern's tile that scales it): the distorted images in it are cut as finely on the page as
/// ones placed directly.
pub fn expand_live_deep_placed(doc: &Document, n: &Node, placed: Affine) -> Node {
    for_page(doc, n, placed, 1, |density| with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_deep_hooks(n, Hooks { density, ..h })))
}

/// The warning of a writer whose live art kept the fills and strokes of a group unpainted
/// ([`expand_painted`]).
pub const GROUP_PAINT_LEFT_OUT: &str = "fills and strokes of groups in live artwork exceeded the live expansion limit";

/// The art that `expand` makes of a live object in `doc`, for a writer that does not write the fills
/// and strokes that a group has of its own: they are art among the group's members
/// ([`paint_groups`]), as the canvas draws them on the steps of a blend. The expansion and that paint
/// share one budget ([`live::MAX_GENERATED`]). `false` when it has no room for the paint of some
/// group, which then keeps its fills and strokes as they are.
pub fn expand_painted(doc: &Document, expand: impl FnOnce() -> Node) -> (Node, bool) {
    live::with_generation_budget(live::MAX_GENERATED, || {
        let mut art = expand();
        let painted = paint_groups(Some(doc), &mut art);
        (art, painted)
    })
}

/// [`paint_groups`] on `art`, one level of evaluated live art, within the `left` objects that live art
/// may still make and any active generation budget. Both budgets pay for the paint and the
/// evaluation of live members' shapes, including work charged on refusal. On refusal, returns
/// `false` and leaves `art` unchanged.
pub fn paint_groups_charged(doc: &Document, art: &mut Node, left: &mut usize) -> bool {
    paint_groups_charged_where(doc, art, left, |_| true)
}

/// Like [`paint_groups_charged`], skipping subtrees rejected by `visit`.
pub fn paint_groups_charged_where(doc: &Document, art: &mut Node, left: &mut usize, visit: fn(&Node) -> bool) -> bool {
    let mut painted = art.clone();
    let whole = live::with_inner_generation_budget(left, || {
        let refusals = live::generation_refusals();
        crate::group::paint_groups_where(Some(doc), &mut painted, visit) && live::generation_refusals() == refusals
    });
    if whole {
        *art = painted;
    }
    whole
}

/// [`expand_live_deep_placed`], with the groups that hold the copies of distorted Repeaters marked
/// ([`vectorcraft_doc::NodeExtras::repeater_copies`]).
pub(crate) fn expand_live_deep_marked(doc: &Document, n: &Node, placed: Affine) -> Node {
    for_page(doc, n, placed, 1, |density| {
        with_hooks(Some(doc), Vec2::ZERO, |h| live::expand_deep_hooks(n, Hooks { mark_repeater_copies: true, density, ..h }))
    })
}

/// The art `expand` makes of `n`, shown by `doc`, with images cut as finely as art drawn on the page under
/// `placed` needs.
/// When that many pieces do not fit the budget of an evaluation, which then leaves art out, or the art
/// takes more than one part in `share` of what is left of a budget the caller set, the images are cut
/// as in art of its own size instead. Only the returned art spends the budget and contributes to
/// [`live::generation_refusals`]. Placed files show their own art where their baked art does not
/// fit ([`files_that_fit`]).
fn for_page(doc: &Document, n: &Node, placed: Affine, share: usize, expand: impl Fn(Option<Density>) -> Node) -> Node {
    files_that_fit(|| shown_unbaked(Some(doc), n), || cut_for_page(placed, share, &expand), |_| true)
}

/// [`for_page`] with the placed files as they are shown now.
fn cut_for_page(placed: Affine, share: usize, expand: impl Fn(Option<Density>) -> Node) -> Node {
    let density = Density::page_at(max_stretch(placed));
    if density.tolerance >= Density::PAGE.tolerance {
        return expand(Some(density));
    }
    undoing(|| {
        let (before, all) = (live::generation_refusals(), live::generation_left().unwrap_or(0));
        let art = expand(Some(density));
        let refused = live::generation_refusals();
        let after = live::generation_left().unwrap_or(0);
        if refused == before && after >= all - all / share { Ok(art) } else { Err(()) }
    })
    .unwrap_or_else(|()| expand(Some(Density::PAGE)))
}

/// Recursively evaluate live objects for drawing, checking only drawn appearance when outlines must be complete.
pub fn expand_live_deep_for_drawing(doc: Option<&Document>, n: &Node) -> Node {
    with_drawing_hooks(doc, |h| live::expand_deep_hooks(n, h))
}

/// [`expand_live_deep`] for a live member of a group or layer being baked, leaving the objects that
/// do not draw as they are with `visible_only` ([`Hooks::visible_appearance_only`]). A stroke with a
/// gradient along or across it stays a stroke on the bent path, which the effects of the group or
/// layer reshape, and so does one at 0% opacity ([`bake_appearance_for_effects`]). One too complex
/// to outline in art that does not draw is not reported ([`crate::HiddenArt`]). A visible live
/// object inside `n` with effects of its own becomes the art it draws with them
/// ([`crate::reshape::bent_member_art`], which `nodes` limits). In a group or layer that takes the
/// shapes of its members ([`crate::reshape::PathShapes`]), strokes stay strokes on the bent paths.
pub(crate) fn expand_live_deep_showing(doc: Option<&Document>, n: &Node, visible_only: bool, nodes: &crate::reshape::SymbolNodes) -> Node {
    let open = || !crate::reshape::PathShapes::on();
    let bake = |bake: &dyn Fn() -> Option<Node>| open().then(|| crate::HiddenArt::bake(bake)).flatten();
    let container = |n: &Node| bake_container_appearance(doc, n, visible_only);
    let appearance = |n: &Node| bake(&|| bake_appearance_for_effects(doc, n).or_else(|| container(n)));
    let type_appearance = |n: &Node| bake(&|| bake_type_appearance(doc, n).or_else(|| container(n)));
    let clip_appearance = |n: &Node| bake(&|| bake_clip_appearance(n));
    let clip_region = |n: &Node| crate::HiddenArt::bake(|| crate::clip::live_clip_region(n));
    let separate_clip_paint = |n: &Node| bake(&|| crate::reshape::separate_clip(n));
    let origin = ORIGIN.get();
    let outline = |n: &Node| type_with_item_solid(doc, n).or_else(|| outline_showing(doc, n));
    let live_member = |m: &Node, _: usize| {
        let has_effects = m.appearance.effects.iter().any(|e| e.visible);
        has_effects.then(|| crate::reshape::bent_member_art(doc, m, visible_only, nodes)).flatten()
    };
    with_hooks_for(doc, origin, visible_only, |h| {
        let tiles = |name: &str, xf: Affine, region: Rect, art: TileArt| h.pattern.filter(|_| open()).and_then(|tiles| tiles(name, xf, region, art));
        let hooks = Hooks {
            outline: Some(&outline),
            appearance: Some(&appearance),
            type_appearance: Some(&type_appearance),
            clip_appearance: Some(&clip_appearance),
            clip_region: Some(&clip_region),
            separate_clip_paint: Some(&separate_clip_paint),
            pattern: Some(&tiles),
            live_member: Some(&live_member),
            enter_member: Some(&crate::reshape::enter_shown_member),
            enter_hidden: Some(&|| Box::new(crate::HiddenArt::enter())),
            ..h
        };
        live::expand_deep_hooks(n, hooks)
    })
}

/// Evaluate live objects for a writer that draws mounted placements rebased to `origin`, under
/// `placed` as [`expand_live_deep_placed`] does. Images cut finely leave three quarters of the budget
/// around the caller, which the writer charges for the mounted placements when it draws them.
pub fn expand_live_deep_mounted(doc: &Document, n: &Node, origin: Vec2, placed: Affine) -> Node {
    for_page(doc, n, placed, 4, |density| with_hooks(Some(doc), origin, |h| live::expand_deep_mounted_hooks(n, Hooks { density, ..h })))
}

/// [`expand_live_deep_mounted`] for blend object `n` whose steps knock each other out: its group
/// has [`vectorcraft_doc::Knockout::On`] where that shows, and each live object in the steps is one
/// element ([`Hooks::in_knockout`]).
pub fn expand_knockout_blend_mounted(doc: &Document, n: &Node, origin: Vec2, placed: Affine) -> Node {
    for_page(doc, n, placed, 4, |density| {
        with_hooks(Some(doc), origin, |h| live::expand_deep_mounted_hooks(n, Hooks { in_knockout: Some(true), density, ..h }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Homography, Point, shapes};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{Appearance, CharStyle, ImageObject, NodeId, OpacityMask, PatternDef, PerspectiveAttachment, Symbol, TextKind, TextObject};

    /// `n` bent by an arc envelope whose contents span the same box whatever `n` is.
    fn bent(doc: &Document, n: Node, options: EnvelopeOptions) -> Node {
        (*expanded_live_group(Some(doc), &enveloped(n, options)).children().unwrap()[1]).clone()
    }

    /// The envelope of [`bent`]: a frame, then `n`.
    fn enveloped(n: Node, options: EnvelopeOptions) -> Node {
        let frame = shapes::rectangle(Rect::new(-20.0, -20.0, 60.0, 60.0));
        let frame = Node::path(NodeId(900), frame, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        Node::new(
            NodeId(901),
            NodeKind::Envelope {
                content: vec![Arc::new(frame), Arc::new(n)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 40.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options,
                fidelity: 50.0,
                editing: false,
            },
        )
    }

    /// Symbol art that is turned down once its objects are reserved gives them back.
    #[test]
    fn symbol_art_turned_down_after_its_reservation_takes_no_placement_work() {
        let mut doc = Document::new(100.0, 100.0);
        let art = square(1, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
        doc.set_symbol_nine_slice("S", Some(Default::default()));
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::scale(4.0) });
        for turned_down in [false, true] {
            // The first two questions come before the reservation, the third one after it.
            let asked = Cell::new(0);
            let fits = |_: u64| {
                asked.set(asked.get() + 1);
                !turned_down || asked.get() < 3
            };
            let mut left = 1_000;
            let made = live::with_placement_work(&mut left, || (outline_object_within(Some(&doc), &instance, Some(&fits)).is_some(), 0));
            assert_eq!((made, asked.get()), (Some((!turned_down, 0)), 3));
            assert_eq!(left == 1_000, turned_down, "{left} left");
        }
    }

    /// Area type "H" with a red fill, a black stroke and a yellow frame.
    fn painted_type() -> Node {
        let solid = |r, g, b| Paint::solid(Color::rgb(r, g, b));
        let mut text = TextObject::point(Point::ZERO, "H", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(2.0, 2.0, 38.0, 38.0)) };
        let style = &mut text.runs[0].style;
        style.fill = solid(1.0, 0.0, 0.0);
        (style.stroke, style.stroke_width) = (solid(0.0, 0.0, 0.0), 1.0);
        text.type_path_paint = Some(Box::new(Appearance::basic(solid(1.0, 1.0, 0.0), Paint::None, 0.0)));
        Node::new(NodeId(10), NodeKind::Text(Box::new(text)))
    }

    fn unpainted(mut text: Node) -> Node {
        crate::reshape::clear_clipping_text_paint(&mut text);
        text
    }

    fn square(id: u64, look: Appearance) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(5.0, 5.0, 30.0, 30.0)), look)
    }

    /// `clip` clipping a black square that covers it.
    fn clipping(clip: Node) -> Node {
        let shown = Node::path(
            NodeId(20),
            shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        Node::new(NodeId(21), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown)], clip: true })
    }

    fn paths(n: &Node) -> Vec<craft_geom::PathData> {
        let mut out = vec![];
        n.walk(&mut |c| {
            if let NodeKind::Path { path, .. } = &c.kind {
                out.push(path.clone());
            }
        });
        out
    }

    /// Whether any object in `n` has a pattern fill, and whether any has a stroke that paints.
    fn unbent_paint(n: &Node) -> (bool, bool) {
        let (mut pattern, mut stroke) = (false, false);
        n.walk(&mut |c| {
            for item in &c.appearance.items {
                pattern |= matches!(item.paint(), Paint::Pattern { .. });
                stroke |= matches!(item, vectorcraft_doc::AppearanceItem::Stroke(s) if !s.paint.is_none());
            }
        });
        (pattern, stroke)
    }

    fn doc_with_tiles() -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let art =
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut pattern = PatternDef::new("Tiles", vec![Arc::new(art)]);
        pattern.tile = Rect::new(0.0, 0.0, 5.0, 5.0);
        doc.patterns.push(pattern);
        doc
    }

    /// While an export bakes a clipping path, art in an envelope gives the shapes the canvas clips
    /// to: a path without its bent stroke and pattern tiles, and type without its frame or the
    /// outlines of strokes placed unevenly. Its linked opacity mask bends as anywhere else.
    #[test]
    fn envelopes_in_an_exported_clipping_path_give_the_region_of_the_canvas() {
        let doc = doc_with_tiles();
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::BLACK), 4.0);
        let mut path = square(10, look.clone());
        path.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(11, look), false)));
        let mut uneven = painted_type();
        if let NodeKind::Text(t) = &mut uneven.kind {
            t.xf = Affine::scale_non_uniform(1.0, 0.5);
        }
        let glyphs = |n: &Node| crate::clip::outline_clip_glyphs(n, None);
        let baked = |n: &Node| crate::bake::with_clipping_path(true, || bent(&doc, n.clone(), options));
        for (case, n) in [("path", &path), ("type", &painted_type()), ("uneven type", &uneven)] {
            let drawn = bent(&doc, n.clone(), options);
            let canvas = live::expand_deep(&enveloped(n.clone(), options), Some(&glyphs));
            let want = paths(&canvas.children().unwrap()[1]);
            assert!(!want.is_empty() && want != paths(&drawn), "{case}: the art draws more than it clips to");
            assert_eq!(paths(&baked(n)), want, "{case}");
        }
        // An envelope in a group evaluated for the group's effects gives the same region.
        let group = Node::group(NodeId(902), vec![Arc::new(enveloped(path.clone(), options))]);
        let member = |clipping| {
            let art = crate::bake::with_clipping_path(clipping, || crate::reshape::evaluated(Some(&doc), &group));
            paths(&art.children().unwrap()[0].children().unwrap()[1])
        };
        let canvas = paths(&live::expand_deep(&enveloped(path.clone(), options), Some(&glyphs)).children().unwrap()[1]);
        assert_ne!(member(false), canvas, "the group's envelope draws more than it clips to");
        assert_eq!(member(true), canvas, "an envelope in a group");
        // Type that clips in the mask, unpainted and underlined, clips by the same region there.
        let mut underlined = unpainted(painted_type());
        if let NodeKind::Text(t) = &mut underlined.kind {
            t.runs[0].style.underline = true;
        }
        let mut clip_mask = path.clone();
        clip_mask.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(clipping(underlined), false)));
        let mask = |n: &Node| paths(&n.extras().mask.as_ref().unwrap().art);
        for (case, n) in [("painted art", &path), ("a clip group", &clip_mask)] {
            assert_eq!(mask(&baked(n)), mask(&bent(&doc, n.clone(), options)), "{case} in the mask bends as anywhere else");
        }
    }

    /// An envelope in a placed document in the art of an opacity mask bends its stroke and its
    /// instance as painted art, also while an export bakes the clipping path that holds the mask.
    #[test]
    fn placed_documents_in_the_mask_of_an_exported_clipping_path_keep_their_paint() {
        let look = || Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 4.0);
        let mut file = Document::new(100.0, 100.0);
        file.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(square(30, look())) });
        let instance = Node::new(NodeId(31), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        let members = Node::group(NodeId(32), vec![Arc::new(square(33, look())), Arc::new(instance)]);
        let envelope = enveloped(members, EnvelopeOptions { distort_appearance: true, ..Default::default() });
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/mask-in-clipping-path.vectorcraft"),
            key: "mask-in-clipping-path".into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let read = (file, Node::group(NodeId(0), vec![Arc::new(envelope)]), Rect::new(0.0, 0.0, 100.0, 100.0));
        vectorcraft_doc::placed_document::prime(&placed, Default::default(), read);
        let mask = Node::group(NodeId(34), vec![Arc::new(Node::new(NodeId(35), NodeKind::PlacedDocument(Box::new(placed))))]);
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert("mask-in-clipping-path".into(), vectorcraft_doc::ImageBlob::new("application/json", vec![]));
        let art = |clipping| paths(&crate::bake::with_clipping_path(clipping, || crate::reshape::outlined_mask_art(Some(&doc), &mask, None)));
        assert!(art(false).len() > 3, "the envelope's frame, and a fill and a stroke outline for each square");
        assert_eq!(art(true), art(false));
    }

    /// The plane of [`on_plane`]: a point at x is drawn at x / (1 + x / 100), and its y shrinks alike.
    const PLANE: Homography = Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.01, 0.0, 1.0]]);

    fn on_plane(mut n: Node) -> Node {
        n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(PLANE.to_array()), ..Default::default() }));
        n
    }

    /// `art` with its paths, images and gradients drawn on [`PLANE`].
    fn projected(mut art: Node) -> Node {
        crate::reshape::project_leaves(&mut art, &PLANE, None);
        art
    }

    fn instance(id: u64, symbol: &str) -> Node {
        Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    /// [`doc_with_tiles`] with the symbol "Mark": a square with a pattern fill and a red stroke.
    fn doc_with_mark() -> Document {
        let mut doc = doc_with_tiles();
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0);
        let mark = Node::group(NodeId(30), vec![Arc::new(square(31, look))]);
        doc.symbols.push(Symbol { name: "Mark".into(), dynamic: false, art: Arc::new(mark) });
        doc
    }

    fn boxes(n: &Node) -> Vec<Rect> {
        paths(n).iter().filter_map(craft_geom::PathData::bounds).collect()
    }

    fn close(a: Rect, b: Rect) -> bool {
        (a.x0 - b.x0).abs() < 0.05 && (a.y0 - b.y0).abs() < 0.05 && (a.x1 - b.x1).abs() < 0.05 && (a.y1 - b.y1).abs() < 0.05
    }

    /// Asserts that `got` and `want` draw paths in the same places.
    fn assert_drawn_alike(got: &Node, want: &Node, what: &str) {
        let (got, want) = (boxes(got), boxes(want));
        assert!(!want.is_empty(), "{what}: nothing drawn");
        assert_eq!(got.len(), want.len(), "{what}");
        for (a, b) in got.into_iter().zip(want) {
            assert!(close(a, b), "{what}: {a:?}, not {b:?}");
        }
    }

    /// The far side of what `n` draws, which [`PLANE`] moves most.
    fn far_side(n: &Node) -> f64 {
        boxes(n).iter().map(|b| b.x1).fold(f64::MIN, f64::max)
    }

    /// `n` bent by a mesh envelope over the box of [`bent`] whose corners all move.
    fn bent_by_mesh(doc: &Document, n: Node, options: EnvelopeOptions) -> Node {
        let mut envelope = enveloped(n, options);
        if let NodeKind::Envelope { kind, .. } = &mut envelope.kind {
            let points = vec![Point::new(-30.0, -10.0), Point::new(80.0, -40.0), Point::new(-10.0, 70.0), Point::new(65.0, 90.0)];
            **kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] };
        }
        (*expanded_live_group(Some(doc), &envelope).children().unwrap()[1]).clone()
    }

    /// A warp and a mesh envelope bend a symbol instance and type in perspective as they bend their
    /// art drawn on the plane first, also with Distort Appearance and Distort Pattern Fills for an
    /// instance. Without a perspective they bend the art as it is.
    #[test]
    fn envelopes_bend_a_symbol_instance_and_type_as_their_plane_draws_them() {
        let doc = doc_with_mark();
        let plain = EnvelopeOptions { distort_appearance: false, distort_pattern_fills: false, ..Default::default() };
        let all = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let mark = || instance(10, "Mark");
        type Bend = fn(&Document, Node, EnvelopeOptions) -> Node;
        let envelopes: [(&str, Bend); 2] = [("warp", bent), ("mesh", bent_by_mesh)];
        for (what, n, options) in [("instance", mark(), plain), ("instance, all options", mark(), all), ("type", painted_type(), plain)] {
            let flat = outline_object(Some(&doc), &on_plane(n.clone())).unwrap();
            for (envelope, bend) in envelopes {
                let what = format!("{what}, {envelope}");
                let want = bend(&doc, projected(flat.clone()), options);
                assert_drawn_alike(&bend(&doc, on_plane(n.clone()), options), &want, &what);
                assert!(far_side(&bend(&doc, flat.clone(), options)) - far_side(&want) > 0.2, "{what}: the plane moves the art");
                let art = outline_object(Some(&doc), &n).unwrap();
                assert_drawn_alike(&bend(&doc, n.clone(), options), &bend(&doc, art, options), &format!("{what}, no perspective"));
            }
        }
    }

    /// The planes of an instance in perspective in the symbol of another one apply one after the
    /// other, and an envelope inside an envelope bends what the plane draws.
    #[test]
    fn envelopes_bend_nested_symbols_and_envelopes_as_their_planes_draw_them() {
        let mut doc = doc_with_mark();
        let options = EnvelopeOptions { distort_appearance: false, distort_pattern_fills: false, ..Default::default() };
        let held = Node::group(NodeId(40), vec![Arc::new(on_plane(instance(41, "Mark")))]);
        doc.symbols.push(Symbol { name: "Outer".into(), dynamic: false, art: Arc::new(held) });
        let once = projected(outline_object(Some(&doc), &instance(41, "Mark")).unwrap());
        for (what, member, art) in [
            ("in a symbol", instance(10, "Outer"), once.clone()),
            ("in a symbol on a plane", on_plane(instance(10, "Outer")), projected(once.clone())),
            ("in an envelope", enveloped(on_plane(instance(10, "Mark")), options), enveloped(once, options)),
        ] {
            assert_drawn_alike(&bent(&doc, member, options), &bent(&doc, art, options), what);
        }
    }

    /// Type in perspective clips to its glyphs drawn on the plane and then bent, as a clipping path in
    /// an envelope and in an envelope that is a clipping path itself.
    #[test]
    fn type_in_perspective_in_an_envelope_clips_where_its_plane_draws_it() {
        let doc = Document::new(100.0, 100.0);
        let text = on_plane(unpainted(painted_type()));
        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            let want = bent(&doc, projected(crate::clipping_text_runs(&text).unwrap()), options).geometric_bounds().unwrap();
            let art = bent(&doc, clipping(text.clone()), options);
            assert!(art.clips(), "{art:?}");
            let region = art.children().unwrap()[0].geometric_bounds().unwrap();
            assert!(close(region, want), "{region:?}, not {want:?}");
            // An export evaluates the clipping path apart from its clip group.
            let baked = crate::bake::with_clipping_path(true, || bent(&doc, text.clone(), options)).geometric_bounds().unwrap();
            assert!(close(baked, want), "exported: {baked:?}, not {want:?}");
        }

        // An envelope of the type alone, which bends it from the box the plane draws it in.
        let mut alone = enveloped(text, EnvelopeOptions::default());
        if let NodeKind::Envelope { content, .. } = &mut alone.kind {
            content.remove(0);
        }
        let drawn = expanded_live_group(Some(&doc), &alone).geometric_bounds().unwrap();
        let (region, _) = crate::clip_outline(&alone).unwrap();
        let region = craft_geom::PathData::from_bezpath(&region).bounds().unwrap();
        assert!(close(region, drawn), "{region:?}, not {drawn:?}");
    }

    /// The opacity mask of an instance in perspective is on the page, and the envelope bends it there.
    /// A linked mask inside the instance's symbol is on the plane with the art it masks.
    #[test]
    fn envelopes_bend_the_masks_in_a_symbol_on_the_plane_and_the_instances_own_mask_on_the_page() {
        let mut doc = Document::new(100.0, 100.0);
        let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let masked = |mut n: Node| {
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(square(50, black()), true)));
            n
        };
        let art = Node::group(NodeId(30), vec![Arc::new(masked(square(31, black())))]);
        doc.symbols.push(Symbol { name: "Masked".into(), dynamic: false, art: Arc::new(art) });
        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            let page = bent(&doc, square(10, black()), options).geometric_bounds().unwrap();
            let plane = bent(&doc, projected(Node::group(NodeId(9), vec![Arc::new(square(10, black()))])), options).geometric_bounds().unwrap();
            assert!(page.x1 - plane.x1 > 0.5, "{page:?} {plane:?}");
            let mut masks = vec![];
            bent(&doc, masked(on_plane(instance(10, "Masked"))), options).walk(&mut |n| {
                masks.extend(n.extras().mask.as_ref().and_then(|m| m.art.geometric_bounds()));
            });
            let [own, inner] = masks[..] else { panic!("the instance's mask and the one in its symbol: {masks:?}") };
            assert!(close(own, page), "{own:?}, not {page:?}");
            assert!(close(inner, plane), "{inner:?}, not {plane:?}");
        }
    }

    /// A document with one symbol for each name and art of `symbols`.
    fn doc_with_symbols(symbols: Vec<(&str, Node)>) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        for (name, art) in symbols {
            doc.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(art) });
        }
        doc
    }

    /// A grid repeat that shows `n` once.
    fn one_cell(n: Node) -> Node {
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        Node::new(NodeId(60), NodeKind::Repeat(grid))
    }

    /// A gradient that the art of an instance in perspective fits to its box fits the box of what the
    /// envelope makes of it, at the angle of the plane, also in an envelope in the envelope and after a
    /// geometry effect, which runs before the plane. One placed in the art stays where the plane draws it.
    #[test]
    fn envelopes_move_the_fitted_gradients_of_an_instance_in_perspective_with_its_art() {
        use vectorcraft_doc::color::{Gradient, GradientGeom, GradientKind, GradientPaint};
        /// The angle of the gradients in the flat art. The plane keeps vertical lines vertical, and so
        /// the angle of a linear gradient across them.
        const ANGLE: f64 = 30.0;
        fn gradient(n: &Node) -> (GradientPaint, Rect) {
            let mut found = None;
            n.walk(&mut |c| {
                if let Paint::Gradient(g) = c.appearance.fill_paint() {
                    found = Some((*g, c.geometric_bounds().unwrap()));
                }
            });
            found.expect("a gradient fill")
        }
        /// Fits the placed gradients under `n` to the boxes of its paths, at their own angles.
        fn fit(n: &mut Node) {
            for item in &mut n.appearance.items {
                if let vectorcraft_doc::AppearanceItem::Fill(f) = item
                    && let Paint::Gradient(g) = &mut f.paint
                {
                    let angle = g.geom.take().expect("a placed gradient").angle_deg();
                    assert!(angle.abs() > 1.0 && (angle.abs() - ANGLE).abs() > 1.0, "the plane turns the gradient: {angle}");
                    g.angle = angle;
                }
            }
            n.children_mut().into_iter().flatten().for_each(|c| fit(Arc::make_mut(c)));
        }
        let near = |a: GradientGeom, b: GradientGeom| (a.start - b.start).hypot() < 0.05 && (a.end - b.end).hypot() < 0.05;
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        for kind in [GradientKind::Linear, GradientKind::Radial] {
            for (placed, offset) in [(false, false), (false, true), (true, false), (true, true)] {
                let fill = GradientPaint { angle: ANGLE, ..GradientPaint::new(Gradient { kind, ..Gradient::default() }) };
                let mut marked = square(31, Appearance::basic(Paint::Gradient(Box::new(fill)), Paint::None, 0.0));
                if placed {
                    marked.pin_gradients();
                }
                if offset {
                    let params = serde_json::json!({"offset": 5});
                    marked.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
                }
                let doc = doc_with_symbols(vec![("Shaded", Node::group(NodeId(30), vec![Arc::new(marked)]))]);
                let mut flat = outline_object(Some(&doc), &instance(10, "Shaded")).unwrap();
                crate::group::members_as_drawn(Some(&doc), &mut flat);
                let mut art = projected(flat);
                if !placed {
                    fit(&mut art);
                }
                for nested in [false, true] {
                    let what = format!("{kind:?}, placed: {placed}, with an effect: {offset}, nested: {nested}");
                    let bend = |n: Node| gradient(&bent_by_mesh(&doc, if nested { enveloped(n, options) } else { n }, options));
                    let ((got, on), (want, to)) = (bend(on_plane(instance(10, "Shaded"))), bend(art.clone()));
                    assert!(close(on, to), "{what}: {on:?}, not {to:?}");
                    assert_eq!(got.is_placed(), want.is_placed(), "{what}: {got:?}, not {want:?}");
                    let place = |g: &GradientPaint| {
                        let mut pinned = g.clone();
                        pinned.pin(to);
                        pinned.geom.expect("a pinned gradient")
                    };
                    let (got, want) = (place(&got), place(&want));
                    assert!(near(got, want), "{what}: {got:?}, not {want:?}");
                }
            }
        }
    }

    /// A gradient mesh in the symbol of an instance in perspective is on the plane with the rest of
    /// its art, on its own, in an envelope, and in a repeat in an envelope.
    #[test]
    fn a_gradient_mesh_in_a_symbol_in_perspective_is_drawn_on_the_plane() {
        use vectorcraft_doc::live::GradientMesh;
        let surface = |u: f64, v: f64| Point::new(5.0 + 25.0 * u, 5.0 + 25.0 * v);
        let mesh = || GradientMesh::from_surface(1, 1, &surface, &|_, _| Color::BLACK);
        let mut meshed = Node::new(NodeId(31), NodeKind::Mesh(mesh()));
        let shown = || square(50, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        meshed.extras_mut().mask = Some(Box::new(OpacityMask::new(shown(), true)));
        // A linked mask goes with the mesh, in a group and when the mesh is all the art there is.
        let masked = projected(shown()).geometric_bounds().unwrap();
        let art = Node::group(NodeId(30), vec![Arc::new(meshed.clone())]);
        let drawn = projected(art.clone());
        for (what, drawn) in [("in a group", &*drawn.children().unwrap()[0]), ("alone", &projected(meshed))] {
            let mask = drawn.extras().mask.as_ref().and_then(|m| m.art.geometric_bounds()).unwrap();
            assert!(close(mask, masked), "{what}: {mask:?}, not {masked:?}");
        }
        let NodeKind::Mesh(got) = &drawn.children().unwrap()[0].kind else { panic!("a mesh: {drawn:?}") };
        assert_eq!((got.points.len(), mesh().points.len()), (4, 4));
        for (got, flat) in got.points.iter().zip(&mesh().points) {
            let want = PLANE.apply(flat.p).unwrap();
            assert!((got.p - want).hypot() < 1e-9, "{:?}, not {want:?}", got.p);
        }

        let repeated = |n: Node| Node::group(NodeId(40), vec![Arc::new(one_cell(n))]);
        let doc = doc_with_symbols(vec![
            ("Meshed", art.clone()),
            ("On the plane", repeated(on_plane(instance(42, "Meshed")))),
            ("Drawn", repeated(drawn.clone())),
            ("Flat", repeated(art.clone())),
        ]);
        let options = EnvelopeOptions { distort_appearance: false, ..Default::default() };
        let cases = [
            ("in an envelope", on_plane(instance(10, "Meshed")), drawn, art),
            ("in a repeat", instance(10, "On the plane"), instance(10, "Drawn"), instance(10, "Flat")),
        ];
        for (what, got, want, flat) in cases {
            let [got, want, flat] = [got, want, flat].map(|n| bent(&doc, n, options).geometric_bounds().unwrap());
            assert!(flat.x1 - want.x1 > 0.2, "{what}: the plane moves the art: {flat:?} {want:?}");
            assert!(close(got, want), "{what}: {got:?}, not {want:?}");
        }
    }

    /// A 3D effect on a group in the symbol of an instance in perspective makes its solid from what the
    /// plane draws of the group, as it does on the page, and the envelope bends the solid.
    #[test]
    fn envelopes_bend_the_solid_that_a_symbol_in_perspective_makes_on_the_page() {
        let symbol = |inner: Node| {
            let mut group = Node::group(NodeId(40), vec![Arc::new(inner)]);
            group.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
            Node::group(NodeId(41), vec![Arc::new(group)])
        };
        let art = || square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        for (what, inner) in [("a path", art()), ("a repeat", one_cell(art()))] {
            let doc = doc_with_symbols(vec![("Solid", symbol(inner.clone()))]);
            // Any live object is made flat, and then the plane has what it draws.
            let made = crate::reshape::evaluated(Some(&doc), &Node::group(NodeId(33), vec![Arc::new(inner)]));
            let want = bent(&doc, projected(symbol(made.clone())), options);
            assert_drawn_alike(&bent(&doc, on_plane(instance(10, "Solid")), options), &want, what);
            assert!((far_side(&bent(&doc, symbol(made), options)) - far_side(&want)).abs() > 0.2, "{what}: the plane moves the art");
        }
    }

    /// A 3D effect on a group or a symbol instance in a symbol makes its solid from what the plane of
    /// an instance in it draws, and the envelope bends the solid.
    #[test]
    fn envelopes_bend_the_solid_of_a_group_with_an_instance_in_perspective() {
        let solid = |mut n: Node| {
            n.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
            Node::group(NodeId(41), vec![Arc::new(n)])
        };
        let group = |member: Node| Node::group(NodeId(40), vec![Arc::new(member)]);
        let art = group(square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let doc = doc_with_symbols(vec![
            ("Mark", art.clone()),
            ("Held on the plane", group(on_plane(instance(42, "Mark")))),
            ("Held drawn", group(projected(art.clone()))),
            ("Held flat", group(art.clone())),
            ("Group on the plane", solid(group(on_plane(instance(42, "Mark"))))),
            ("Group drawn", solid(group(projected(art.clone())))),
            ("Group flat", solid(group(art))),
            ("Instance on the plane", solid(instance(43, "Held on the plane"))),
            ("Instance drawn", solid(instance(43, "Held drawn"))),
            ("Instance flat", solid(instance(43, "Held flat"))),
        ]);
        for on in ["Group", "Instance"] {
            // Outside an envelope the solid is made of what the plane draws too.
            let [got, want, flat] = ["on the plane", "drawn", "flat"].map(|art| {
                let symbol = doc.symbol(&format!("{on} {art}")).unwrap();
                crate::solid_art_drawn_in(Some(&doc), &symbol.art.children().unwrap()[0]).unwrap()
            });
            assert_drawn_alike(&got, &want, &format!("{on}, on the page"));
            assert!((far_side(&flat) - far_side(&want)).abs() > 0.2, "{on}, on the page: the plane moves the art");
            for distort_appearance in [false, true] {
                let options = EnvelopeOptions { distort_appearance, ..Default::default() };
                let [got, want, flat] = ["on the plane", "drawn", "flat"].map(|art| bent(&doc, instance(10, &format!("{on} {art}")), options));
                let what = format!("{on}, distort appearance: {distort_appearance}");
                assert_drawn_alike(&got, &want, &what);
                assert!((far_side(&flat) - far_side(&want)).abs() > 0.2, "{what}: the plane moves the art");
            }
        }
    }

    /// The nodes with a 3D effect under `art`.
    fn solids(art: &Node) -> Vec<Node> {
        let mut out = vec![];
        art.walk(&mut |n| out.extend(makes_solid(n).then(|| n.clone())));
        out
    }

    /// An instance with a 3D effect in the symbol of an instance in perspective makes its solid from what
    /// the plane draws, as a group with that effect does, on the page and in print artwork. Its geometry
    /// effects listed before the 3D effect run on its flat art, and a perspective of its own does nothing.
    #[test]
    fn a_plane_draws_the_art_of_an_instance_in_it_that_makes_a_solid() {
        use vectorcraft_doc::Effect;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let extrude = || effect(crate::EXTRUDE, serde_json::json!({"depth": 10}));
        let offset = || effect("path.offsetPath", serde_json::json!({"offset": 4}));
        let with = |mut n: Node, effects: Vec<Effect>| {
            n.appearance.effects.extend(effects);
            n
        };
        let held = |n: Node| Node::group(NodeId(41), vec![Arc::new(n)]);
        let mark = held(square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let grouped =
            |own: Vec<Effect>, rest: Vec<Effect>| held(with(Node::group(NodeId(42), vec![Arc::new(with(instance(43, "Mark"), own))]), rest));
        let solid = || with(instance(42, "Mark"), vec![extrude()]);
        for (what, got, want) in [
            ("plain", held(solid()), grouped(vec![], vec![extrude()])),
            ("in perspective", held(on_plane(solid())), grouped(vec![], vec![extrude()])),
            ("offset first", held(with(instance(42, "Mark"), vec![offset(), extrude()])), grouped(vec![offset()], vec![extrude()])),
            ("offset last", held(with(solid(), vec![offset()])), grouped(vec![], vec![extrude(), offset()])),
        ] {
            let doc = doc_with_symbols(vec![("Mark", mark.clone()), ("Got", got.clone()), ("Want", want)]);
            let built = |art: &Node| {
                let found = solids(art);
                let [solid] = found.as_slice() else { panic!("{what}: one object with a 3D effect: {found:?}") };
                let art = crate::solid_art_drawn_in(Some(&doc), solid).unwrap();
                crate::group::evaluate_container(Some(&doc), &art).unwrap_or(art)
            };
            let page = |name: &str| {
                let art = &doc.symbol(name).unwrap().art;
                built(&crate::reshape(Some(&doc), &on_plane(instance(10, name)), Some(&**art)).unwrap())
            };
            let made = Cell::new(0);
            let reserve = |nodes: usize| {
                made.set(made.get() + nodes);
                true
            };
            let mut print = got.clone();
            assert!(crate::reshape::project_leaves_reserving(&mut print, &PLANE, Some(&doc), &reserve));
            assert_eq!(made.get(), 1, "{what}: print is charged for the group with the 3D effect");

            let want = page("Want");
            assert_drawn_alike(&page("Got"), &want, what);
            assert_drawn_alike(&built(&print), &want, &format!("{what}, in print"));
            assert!((far_side(&built(&got)) - far_side(&want)).abs() > 0.2, "{what}: the plane moves the art");
        }
    }

    /// The geometry effects before the 3D effect that builds the solid stay on the instance, and the group
    /// around it has the other effects but Pathfinder. An instance whose 3D effect is hidden goes through
    /// both planes and gets no group.
    #[test]
    fn a_plane_splits_the_effects_of_an_instance_at_the_3d_effect_that_builds_its_solid() {
        let with = |effects: &[(&str, bool)]| {
            let mut n = on_plane(instance(42, "Mark"));
            for (id, visible) in effects {
                n.appearance.effects.push(vectorcraft_doc::Effect { id: (*id).into(), params: serde_json::json!({}), visible: *visible });
            }
            let mut art = Node::group(NodeId(40), vec![Arc::new(n)]);
            assert!(crate::reshape::project_leaves_reserving(&mut art, &PLANE, None, &|_| true));
            Arc::clone(&art.children().unwrap()[0])
        };
        let ids = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        let offset = "path.offsetPath";
        // Revolve builds the solid of an object that also has Extrude & Bevel, which then draws nothing.
        let group = with(&[(crate::EXTRUDE, true), (offset, true), ("pathfinder.add", true), (crate::REVOLVE, true), ("distort.zigZag", true)]);
        assert_eq!(ids(&group), [crate::REVOLVE, "distort.zigZag"]);
        let [flat] = group.children().expect("a group").as_slice() else { panic!("one instance") };
        assert_eq!(ids(flat), [offset]);

        let hidden = with(&[(crate::EXTRUDE, false)]);
        assert!(matches!(hidden.kind, NodeKind::SymbolInstance { .. }));
        // Each plane takes a point at x to x / (1 + x / 100): 50 goes to 100 / 3 and then to 25.
        let through = hidden.projection().unwrap().apply(Point::new(50.0, 0.0)).unwrap();
        assert!((through.x - 25.0).abs() < 1e-9, "{through:?}");
    }

    /// When the print limit has no room for the group of an instance with a 3D effect, that instance and
    /// the ones after it stay as they are.
    #[test]
    fn a_refused_group_for_a_solid_on_a_plane_ends_the_projection() {
        let mut solid = instance(42, "Mark");
        solid.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
        let members = [solid, instance(43, "Mark")].map(Arc::new).to_vec();
        let mut art = Node::group(NodeId(40), members.clone());
        assert!(!crate::reshape::project_leaves_reserving(&mut art, &PLANE, None, &|nodes| nodes == 0));
        assert_eq!(art.children().unwrap(), &members);
    }

    /// The group that a plane makes for an instance with a 3D effect has the instance's transparency and
    /// opacity mask, which the plane draws once, also when the instance is itself in mask artwork.
    #[test]
    fn a_plane_draws_the_mask_of_an_instance_that_makes_a_solid_once() {
        let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let doc = doc_with_symbols(vec![("Mark", Node::group(NodeId(30), vec![Arc::new(square(31, look()))]))]);
        let mut solid = instance(42, "Mark");
        solid.name = Some("Solid".into());
        solid.opacity = 0.5;
        solid.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
        solid.extras_mut().mask = Some(Box::new(OpacityMask::new(square(32, look()), true)));
        let mut masked = square(33, look());
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(solid.clone(), true)));
        let mut placed = instance(43, "Mark");
        placed.extras_mut().mask = Some(Box::new(OpacityMask::new(solid.clone(), true)));
        let mut unlinked = solid.clone();
        unlinked.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..OpacityMask::new(square(34, look()), true) }));
        let mask_of = |n: &Node| Arc::clone(&n.extras().mask.as_ref().unwrap().art);

        let mut art = Node::group(NodeId(40), [solid, masked, placed, unlinked].map(Arc::new).to_vec());
        assert!(crate::reshape::project_leaves_reserving(&mut art, &PLANE, Some(&doc), &|_| true));
        let [drawn, masked, placed, unlinked] = art.children().unwrap().as_slice() else { panic!("four objects") };
        assert!(unlinked.children().is_some(), "a group");
        assert_eq!(mask_of(unlinked).geometric_bounds().unwrap().x1, 30.0, "an unlinked mask stays");
        for (what, group) in [("in the art", Arc::clone(drawn)), ("in a path's mask", mask_of(masked)), ("in an instance's mask", mask_of(placed))] {
            assert_eq!((group.name.as_deref(), group.opacity), (Some("Solid"), 0.5), "{what}");
            let [flat] = group.children().expect("a group").as_slice() else { panic!("{what}: one instance") };
            assert_eq!(flat.opacity, 1.0, "{what}");
            assert!(flat.extras().mask.is_none() && flat.appearance.effects.is_empty(), "{what}: {flat:?}");
            assert_eq!(flat.projection().map(|h| h.to_array()), Some(PLANE.to_array()), "{what}");
            // The right side of the square is at 30, and the plane takes it to 30 / 1.3.
            let right = mask_of(&group).geometric_bounds().unwrap().x1;
            assert!((right - 30.0 / 1.3).abs() < 0.05, "{what}: {right}");
        }
    }

    /// The live objects in the symbol of an instance in perspective are drawn on its plane, also in a group
    /// with a 3D effect, which stays on the group. An envelope there bends the art of the instances in it,
    /// and the geometry effects of a live object run before the plane takes it.
    #[test]
    fn a_plane_takes_the_live_objects_in_the_symbol_of_an_instance() {
        let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let held = |n: Node| Node::group(NodeId(40), vec![Arc::new(n)]);
        let with = |mut n: Node, id: &str, params| {
            n.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
            n
        };
        let doc = doc_with_symbols(vec![("Mark", held(square(31, look())))]);
        let blend = || {
            let mut far = square(33, look());
            far.transform(Affine::translate((60.0, 0.0)), false);
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
            Node::new(NodeId(32), NodeKind::Blend { children: vec![Arc::new(square(31, look())), Arc::new(far)], spec: Box::new(spec) })
        };
        let extruded = |n: Node| with(held(n), crate::EXTRUDE, serde_json::json!({"depth": 10}));
        let offset = |n: Node| with(n, "path.offsetPath", serde_json::json!({"offset": 4}));
        let options = EnvelopeOptions { distort_appearance: false, distort_pattern_fills: false, ..Default::default() };
        let evaluated = |n: &Node| expand_live_deep(Some(&doc), n);
        let grown = crate::group::evaluate_container(None, &offset(held(square(31, look())))).unwrap();
        for (what, art, flat) in [
            ("a repeat", held(one_cell(square(31, look()))), None),
            ("a blend", held(blend()), None),
            ("in a group with a 3D effect", held(extruded(blend())), None),
            ("an envelope of an instance", held(enveloped(instance(42, "Mark"), options)), None),
            ("a repeat with an effect", held(offset(one_cell(square(31, look())))), Some(grown)),
        ] {
            let got = crate::reshape(Some(&doc), &on_plane(instance(10, "Art")), Some(&art)).unwrap();
            assert!(!live::subtree_has_live(&got), "{what}: a live object is left");
            let flat = flat.unwrap_or_else(|| evaluated(&art));
            let want = projected(flat.clone());
            assert_drawn_alike(&got, &want, what);
            assert!(far_side(&flat) - far_side(&want) > 0.2, "{what}: the plane moves the art");
            assert_eq!(solids(&got).len(), solids(&art).len(), "{what}: the 3D effects");
        }
    }

    /// Each copy of a projected symbol draws the repeat and carries its own shadow.
    #[test]
    fn a_plane_takes_repeats_in_symbol_copies_with_shadows() {
        let mark = square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let art = Node::group(NodeId(40), vec![Arc::new(one_cell(mark))]);
        let doc = doc_with_symbols(vec![("Art", art.clone())]);
        let mut placed = instance(10, "Art");
        placed.appearance.effects.extend([
            vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true },
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 35, "copies": 1}), visible: true },
        ]);
        let draw = |n: &Node| crate::reshape(Some(&doc), n, Some(&art)).unwrap();
        let flat = draw(&placed);
        let drawn = draw(&on_plane(placed));
        assert!(!live::subtree_has_live(&drawn), "every copy draws its repeat");
        let copies = drawn.children().unwrap();
        let flat_copies = flat.children().unwrap();
        assert!(copies.len() > 1);
        assert_eq!(copies.len(), flat_copies.len());
        for (copy, sibling) in copies.iter().zip(flat_copies) {
            assert!(copy.appearance.effects.iter().any(|e| e.visible && e.id == "stylize.dropShadow"));
            assert!(far_side(copy) < far_side(sibling), "the plane moves each copy");
        }
        assert_drawn_alike(&drawn, &projected(flat), "copies on the plane");
    }

    /// A live object that clips in the symbol of an instance in perspective clips on the plane. A hidden one,
    /// and one that the budget for live art refuses, stay live.
    #[test]
    fn a_plane_takes_live_clipping_paths_and_leaves_hidden_and_refused_live_objects() {
        let cell = || one_cell(square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let draw = |art: &Node| crate::reshape(None, &on_plane(instance(10, "Art")), Some(art)).unwrap();

        let clip = draw(&Node::group(NodeId(40), vec![Arc::new(clipping(cell()))]));
        assert!(!live::subtree_has_live(&clip));
        let mut region = None;
        clip.walk(&mut |n| region = region.or_else(|| n.clipping_path().and_then(|path| path.geometric_bounds())));
        // The right side of the square is at 30, and the plane takes it to 30 / 1.3.
        let region = region.expect("a clipping path");
        assert!((region.x1 - 30.0 / 1.3).abs() < 0.05, "{region:?}");

        let mut hidden = cell();
        hidden.visible = false;
        assert!(live::subtree_has_live(&draw(&Node::group(NodeId(40), vec![Arc::new(hidden.clone())]))));

        let shown_path = square(32, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let clip_group = Node::group(NodeId(41), vec![Arc::new(hidden), Arc::new(shown_path)]);
        let art = Node::group(NodeId(40), vec![Arc::new(clipping(clip_group))]);
        live::with_generation_budget(0, || {
            let refusals = live::generation_refusals();
            let drawn = draw(&art);
            assert!(live::subtree_has_live(&drawn), "the hidden repeat stays live inside the clipping path");
            assert_eq!(live::generation_refusals(), refusals, "the hidden repeat uses no generation budget");
        });

        let shown = Node::group(NodeId(40), vec![Arc::new(cell())]);
        assert!(!live::subtree_has_live(&draw(&shown)));
        assert!(live::subtree_has_live(&live::with_generation_budget(0, || draw(&shown))));
    }

    /// The plane takes the shown art that a nested clip group clips, also when that group is a clipping path,
    /// as a geometry effect of the instance does, so that it is on the plane once the clip is released. A
    /// hidden repeat there stays live and takes no budget.
    #[test]
    fn a_plane_takes_the_shown_repeats_that_a_nested_clip_group_clips() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let draw = |member| {
            let art = Node::group(NodeId(40), vec![Arc::new(member)]);
            crate::reshape(None, &on_plane(instance(10, "Art")), Some(&art)).unwrap()
        };
        let repeat = one_cell(square(31, look.clone()));
        let make_clip = |repeat| {
            let children = vec![Arc::new(square(32, look.clone())), Arc::new(repeat)];
            Node::new(NodeId(41), NodeKind::Group { children, clip: true })
        };
        assert!(!live::subtree_has_live(&draw(make_clip(repeat.clone()))), "the visible repeat draws outside a clipping path");
        for visible in [true, false] {
            let mut repeat = repeat.clone();
            repeat.visible = visible;
            let art = clipping(make_clip(repeat));
            assert_eq!(live::subtree_has_live(&draw(art.clone())), !visible, "the clipped repeat, visible: {visible}");
            live::with_generation_budget(0, || {
                let refusals = live::generation_refusals();
                draw(art);
                assert_eq!(live::generation_refusals() == refusals, !visible, "the budget of the clipped repeat, visible: {visible}");
            });
        }
    }

    /// An incomplete flat effect stays for the flattener to handle.
    #[test]
    fn flat_art_keeps_effects_that_exceed_the_geometry_limit() {
        let doc = Document::new(100.0, 100.0);
        let mut placed = on_plane(instance(10, "Art"));
        placed.appearance.effects.push(vectorcraft_doc::Effect {
            id: "path.offsetPath".into(),
            params: serde_json::json!({"offset": 5}),
            visible: true,
        });
        let mark = square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let original = Node::group(NodeId(40), vec![Arc::new(mark)]);
        let mut full = original.clone();
        let left = crate::reshape::run_effects_on_flat_art(&doc, &placed, &mut full, &|_| true, false).unwrap();
        assert!(left.is_empty() && far_side(&full) > far_side(&original));

        let mut limited = original.clone();
        let run = || crate::reshape::run_effects_on_flat_art(&doc, &placed, &mut limited, &|_| true, false);
        let left = vectorcraft_three_d::within_geometry_work(0, run);
        assert_eq!(left.as_deref(), Some(placed.appearance.effects.as_slice()));
        assert!(limited == original);
    }

    /// Type and a symbol instance in perspective with a 3D effect of their own draw the solid of their flat
    /// art on the page, and an envelope bends that.
    #[test]
    fn envelopes_bend_the_flat_solid_of_type_and_of_an_instance_with_a_3d_effect() {
        let art = square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let doc = doc_with_symbols(vec![("Mark", Node::group(NodeId(30), vec![Arc::new(art)]))]);
        let extruded = |mut n: Node| {
            n.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
            n
        };
        // Type in perspective does not draw its frame ([`Node::type_path_shape`]).
        let mut unframed = painted_type();
        if let NodeKind::Text(t) = &mut unframed.kind {
            t.type_path_paint = None;
        }
        for (what, n) in [("instance", extruded(instance(10, "Mark"))), ("type", extruded(unframed))] {
            let page = |n: &Node| crate::solid_art_drawn_in(Some(&doc), n).unwrap();
            assert_drawn_alike(&page(&on_plane(n.clone())), &page(&n), &format!("{what}, on the page"));
            for distort_appearance in [false, true] {
                let options = EnvelopeOptions { distort_appearance, ..Default::default() };
                let what = format!("{what}, distort appearance: {distort_appearance}");
                assert_drawn_alike(&bent(&doc, on_plane(n.clone()), options), &bent(&doc, n.clone(), options), &what);
            }
        }
    }

    /// The effects of an object run on the pieces of its fills and strokes before their 3D effects, which
    /// the pieces keep. A group's own effects reshape the solids of its members instead.
    #[test]
    fn the_effects_of_an_object_run_on_its_pieces_before_their_3d_effects() {
        let mut piece = square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        piece.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
        let mut pieces = Node::group(NodeId(40), vec![Arc::new(piece)]);
        let params = serde_json::json!({"offset": 10});
        pieces.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        let doc = Document::new(100.0, 100.0);
        let keeps_solids = |art: Option<Node>| {
            let mut any = false;
            art.expect("the effects reshape the art").walk(&mut |c| any |= makes_solid(c));
            any
        };
        assert!(keeps_solids(piece_group_effects(Some(&doc), &pieces)));
        assert!(!keeps_solids(crate::group::evaluate_container(Some(&doc), &pieces)));
    }

    /// The geometry effects of an instance in perspective run on its flat art before a 3D effect of the
    /// group around it makes a solid, on the page and in an envelope.
    #[test]
    fn the_solid_of_a_group_has_the_effects_of_an_instance_in_perspective_on_its_plane() {
        let group = |member: Node| Node::group(NodeId(40), vec![Arc::new(member)]);
        let solid = |member: Node| {
            let mut n = group(member);
            n.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &serde_json::json!({})).unwrap());
            Node::group(NodeId(41), vec![Arc::new(n)])
        };
        let offset = |mut n: Node| {
            let params = serde_json::json!({"offset": 10});
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
            n
        };
        let art = group(square(31, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        let grown = crate::group::evaluate_container(None, &offset(art.clone())).unwrap();
        let doc = doc_with_symbols(vec![
            ("Mark", art.clone()),
            ("Instance", solid(on_plane(offset(instance(42, "Mark"))))),
            ("Effect first", solid(projected(grown))),
            ("Plane first", solid(offset(projected(art)))),
        ]);
        let page = |symbol: &str| {
            let art = &doc.symbol(symbol).unwrap().art;
            crate::solid_art_drawn_in(Some(&doc), &art.children().unwrap()[0]).unwrap()
        };
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let enveloped = |symbol: &str| bent(&doc, instance(10, symbol), options);
        type Place<'a> = (&'a str, &'a dyn Fn(&str) -> Node);
        let places: [Place; 2] = [("on the page", &page), ("in an envelope", &enveloped)];
        for (what, drawn) in places {
            let want = drawn("Effect first");
            assert_drawn_alike(&drawn("Instance"), &want, what);
            assert!((far_side(&drawn("Plane first")) - far_side(&want)).abs() > 0.2, "{what}: the order shows");
        }
    }

    /// The Transform effect of a fill that scales strokes and effects moves the fill on the plane of its
    /// instance, before the envelope bends it, as it does without an envelope.
    #[test]
    fn envelopes_bend_the_fills_that_transform_effects_move_on_the_plane() {
        // A stroke without a paint would be a path of its own beside the fill that moves.
        let black = || {
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            look.items.retain(crate::paints);
            look
        };
        let mut moving = black();
        let params = serde_json::json!({"moveH": 20, "strokes": true});
        moving.items[0].effects_mut().push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        let moved = Node::path(NodeId(31), shapes::rectangle(Rect::new(25.0, 5.0, 50.0, 30.0)), black());
        let group = |n: Node| Node::group(NodeId(30), vec![Arc::new(n)]);
        let doc = doc_with_symbols(vec![
            ("Effect", group(square(31, moving))),
            ("Moved", group(moved)),
            ("Outer effect", group(instance(32, "Effect"))),
            ("Outer moved", group(instance(32, "Moved"))),
        ]);
        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            let drawn = |symbol: &str| bent(&doc, on_plane(instance(10, symbol)), options);
            for (effect, moved) in [("Effect", "Moved"), ("Outer effect", "Outer moved")] {
                assert_drawn_alike(&drawn(effect), &drawn(moved), &format!("{effect}, distort appearance: {distort_appearance}"));
            }
        }

        // Distort Appearance bends what the object's own effect makes of the moved fill on the page too.
        let offset = |mut n: Node| {
            let params = serde_json::json!({"offset": 5});
            n.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
            group(n)
        };
        let art = |symbol: &str| (**doc.symbol(symbol).unwrap().art.children().unwrap().first().unwrap()).clone();
        let offsets = doc_with_symbols(vec![("Effect", offset(art("Effect"))), ("Moved", offset(art("Moved")))]);
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let drawn = |symbol: &str| bent(&offsets, on_plane(instance(10, symbol)), options);
        assert_drawn_alike(&drawn("Effect"), &drawn("Moved"), "with an effect of the object");
    }

    /// A Pathfinder effect of a path does not combine its fills in an envelope either, when the
    /// Transform effect of one makes them objects on the plane of an instance.
    #[test]
    fn envelopes_keep_the_fills_of_a_path_apart_that_its_pathfinder_effect_leaves_alone() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let still = look.items[0].clone();
        look.items[0].effects_mut().push(effect("distort.transform", serde_json::json!({"moveH": 10, "strokes": true})));
        look.items.push(still);
        let plain = square(31, look);
        let mut united = plain.clone();
        united.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        let group = |n: Node| Node::group(NodeId(30), vec![Arc::new(n)]);
        let doc = doc_with_symbols(vec![("Plain", group(plain)), ("United", group(united))]);
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let drawn = |symbol: &str| bent(&doc, on_plane(instance(10, symbol)), options);
        assert!(boxes(&drawn("Plain")).len() > 1, "the fills are objects of their own");
        assert_drawn_alike(&drawn("United"), &drawn("Plain"), "with a Pathfinder effect of the path");
    }

    /// The pieces of [`envelopes_keep_the_fills_of_a_path_apart_that_its_pathfinder_effect_leaves_alone`]
    /// stay apart in flat art drawn on a plane, and the Pathfinder effect of a path with a 3D effect on
    /// a fill goes on the piece with it, whose faces it combines.
    #[test]
    fn the_pieces_of_a_path_on_a_plane_keep_its_pathfinder_effect_for_faces_only() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let extrude = || effect("threeD.extrude", serde_json::json!({"depth": 10}));
        let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let still = look.items[0].clone();
        look.items[0].effects_mut().push(effect("distort.transform", serde_json::json!({"moveH": 10, "strokes": true})));
        look.items.push(still);
        look.effects.push(effect("pathfinder.add", serde_json::json!({})));
        let united = square(31, look);
        let combines = |n: &Node| n.appearance.effects.iter().any(|e| crate::is_pathfinder(&e.id));

        let mut flat = Node::group(NodeId(30), vec![Arc::new(united.clone())]);
        assert!(crate::reshape::draw_instance_on_plane(None, &mut flat, PLANE, &crate::reshape::SymbolNodes::default(), false));
        assert!(boxes(&flat).len() > 1, "the fills are objects of their own");
        flat.walk(&mut |n| assert!(!crate::group::has_pathfinder(n), "{n:?}"));

        let mut face = united;
        face.appearance.items[1].effects_mut().push(extrude());
        let pieces = crate::reshape::item_pieces(None, &face).unwrap();
        assert!(!combines(&pieces), "the flat pieces stay apart");
        let mut solids = 0;
        pieces.walk(&mut |n| {
            assert_eq!(combines(n), crate::has_solid(n), "{n:?}");
            solids += usize::from(crate::has_solid(n));
        });
        assert_eq!(solids, 1);
    }

    /// A path with a 3D effect, whose fill a Transform effect makes an object on the plane of an
    /// instance, bends as the path moved there does: its geometry effects run before and after the
    /// solid as listed, and its Pathfinder effect stays for the faces.
    #[test]
    fn envelopes_build_the_solid_of_a_path_on_a_plane_between_its_geometry_effects() {
        let effect = |id: &str, params| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let offset = effect("path.offsetPath", serde_json::json!({"offset": 4}));
        let extrude = effect("threeD.extrude", serde_json::json!({"depth": 10}));
        for (what, own) in [("offset first", [offset.clone(), extrude.clone()]), ("offset last", [extrude, offset])] {
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            look.effects.extend(own);
            look.effects.push(effect("pathfinder.add", serde_json::json!({})));
            let moved = Node::path(NodeId(31), shapes::rectangle(Rect::new(15.0, 5.0, 40.0, 30.0)), look.clone());
            look.items[0].effects_mut().push(effect("distort.transform", serde_json::json!({"moveH": 10, "strokes": true})));
            let group = |n: Node| Node::group(NodeId(30), vec![Arc::new(n)]);
            let doc = doc_with_symbols(vec![("Moved", group(moved)), ("Pieces", group(square(31, look)))]);
            let drawn = |symbol: &str| bent(&doc, on_plane(instance(10, symbol)), options);
            let (pieces, whole) = (drawn("Pieces"), drawn("Moved"));
            assert_drawn_alike(&pieces, &whole, what);
            let mut combining = 0;
            pieces.walk(&mut |n| combining += usize::from(n.appearance.effects.iter().any(|e| crate::is_pathfinder(&e.id))));
            assert!(combining > 0, "{what}: {pieces:?}");
        }
    }

    /// The Offset Path of a group in the symbol of an instance in perspective runs before the plane draws the
    /// group in an envelope: the 25 pt square grows to 35 pt first.
    #[test]
    fn envelopes_bend_the_effect_of_a_group_as_the_plane_draws_it() {
        let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut grown = Node::group(NodeId(30), vec![Arc::new(square(31, look()))]);
        let params = serde_json::json!({"offset": 5});
        grown.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        let doc = doc_with_symbols(vec![("Grown", Node::group(NodeId(29), vec![Arc::new(grown)]))]);
        let whole = Node::path(NodeId(31), shapes::rectangle(Rect::new(0.0, 0.0, 35.0, 35.0)), look());
        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            let want = bent(&doc, projected(Node::group(NodeId(30), vec![Arc::new(whole.clone())])), options);
            let got = bent(&doc, on_plane(instance(10, "Grown")), options);
            assert_drawn_alike(&got, &want, &format!("distort appearance: {distort_appearance}"));
        }
    }

    /// The geometry effect of a painted clipping path in the symbol of an instance in perspective
    /// reshapes its region and its stroke alike, both before the plane draws the path.
    #[test]
    fn envelopes_clip_on_the_plane_where_the_stroke_of_the_clipping_path_is() {
        let mut clip = square(31, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0));
        let params = serde_json::json!({"offset": 5});
        clip.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        let doc = doc_with_symbols(vec![("Clipped", clipping(clip))]);
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let mut flat = outline_object(Some(&doc), &instance(10, "Clipped")).unwrap();
        crate::group::members_as_drawn(Some(&doc), &mut flat);
        let want = bent(&doc, projected(flat), options);
        let mut regions = 0;
        want.walk(&mut |n| regions += usize::from(n.clips()));
        assert_eq!(regions, 1, "the stroke is apart from the clip group: {want:?}");
        assert_drawn_alike(&bent(&doc, on_plane(instance(10, "Clipped")), options), &want, "the region, the art and the stroke");
    }

    #[test]
    fn envelopes_bend_the_pattern_fill_and_stroke_of_a_clipping_path() {
        let doc = doc_with_tiles();
        let tiles = || vectorcraft_doc::pattern::pattern_paint("Tiles");
        let line = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(tiles(), line(), 4.0);
        let mut fill_only = look.clone();
        fill_only.items.truncate(1);
        let fill = paths(&bent(&doc, square(10, fill_only), options));
        let stroke = paths(&bent(&doc, square(10, Appearance::basic(Paint::None, line(), 4.0)), options));
        let region = bent(&doc, square(10, Appearance::default()), options).geometric_bounds().unwrap();
        assert!(fill.len() > 2 && !stroke.is_empty());

        let mut marked = square(10, look.clone());
        marked.set_clipping_path(true);
        // The pieces that geometry effects on a clipping path's fill and stroke leave.
        let piece = |item: usize| {
            let mut one = look.clone();
            one.items = vec![look.items[item].clone()];
            Arc::new(square(10, one))
        };
        let mut pieces = Node::group(NodeId(10), vec![piece(0), piece(1)]);
        pieces.extras_mut().clip_pieces = true;
        let mut layer = Node::layer(NodeId(22), "Clipping layer", vectorcraft_doc::LayerColor::Preset(0));
        *layer.children_mut().unwrap() = clipping(square(10, look.clone())).children().unwrap().clone();
        layer.set_clips(true);
        for source in [clipping(square(10, look.clone())), clipping(marked), clipping(pieces), layer] {
            let art = bent(&doc, source, options);
            assert!(!art.clips(), "the stroke paints outside the clip");
            let [inner, over] = art.children().unwrap().as_slice() else { panic!("the clip group and the stroke: {art:?}") };
            let [clip, behind, _shown] = inner.children().unwrap().as_slice() else { panic!("the region, the tiles and the art: {inner:?}") };
            assert!(inner.clips() && clip.is_clipping_path() && !crate::clip_paints(clip));
            let clipped = clip.geometric_bounds().unwrap();
            assert!((clipped.x0 - region.x0).abs() < 0.01 && (clipped.y1 - region.y1).abs() < 0.01, "{clipped:?} {region:?}");
            assert_eq!(paths(behind), fill, "the tiles bend as those of a path that does not clip");
            assert_eq!(paths(over), stroke, "the stroke bends as that of a path that does not clip");
        }

        let mut compound = Node::new(
            NodeId(11),
            NodeKind::Compound { children: vec![Arc::new(square(10, Appearance::default()))], rule: craft_geom::FillRule::EvenOdd },
        );
        compound.appearance = look.clone().into();
        assert_eq!(unbent_paint(&bent(&doc, clipping(compound), options)), (false, false));

        // The tiles follow Distort Pattern Fills alone, and without Distort Appearance nothing is taken apart.
        let art = bent(&doc, clipping(square(10, look.clone())), EnvelopeOptions { distort_pattern_fills: false, ..options });
        assert_eq!(unbent_paint(&art), (true, false));
        let art = bent(&doc, clipping(square(10, look.clone())), EnvelopeOptions { distort_appearance: false, ..options });
        assert!(art.clips() && unbent_paint(&art) == (true, true));
    }

    #[test]
    fn envelopes_take_only_drawn_paint_out_of_a_clipping_path() {
        let doc = doc_with_tiles();
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::BLACK), 4.0);
        let mut hidden = square(10, look.clone());
        hidden.visible = false;
        // The clipping path of `group` is still one path that holds its fill and stroke as they are.
        let holds_its_paint = |group: &Node, paint| {
            assert!(group.clips() && group.children().unwrap().len() == 2, "nothing is taken out: {group:?}");
            let clip = &group.children().unwrap()[0];
            assert!(matches!(clip.kind, NodeKind::Path { .. }), "{clip:?}");
            assert_eq!(unbent_paint(clip), paint);
        };
        // A hidden clipping path paints nothing.
        holds_its_paint(&bent(&doc, clipping(hidden), options), (true, true));

        // A clip group that is a clipping path itself gives only its region.
        let nested = bent(&doc, clipping(clipping(square(10, look))), options);
        assert!(nested.clips());
        holds_its_paint(&nested.children().unwrap()[0], (true, true));

        // Distort Appearance does not outline a brushed stroke, so it stays on the clipping path.
        let mut brushed = square(10, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0));
        brushed.appearance.stroke_mut().unwrap().brush = Some("Test brush".into());
        holds_its_paint(&bent(&doc, clipping(brushed.clone()), options), (false, true));

        // A pattern fill that bends takes the brushed stroke out too: it stays a stroke with its brush, over the clip group.
        brushed.appearance = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::BLACK), 4.0).into();
        brushed.appearance.stroke_mut().unwrap().brush = Some("Test brush".into());
        let group = bent(&doc, clipping(brushed), options);
        let [clipped, stroke] = group.children().unwrap().as_slice() else { panic!("a clip group and its stroke: {group:?}") };
        assert!(!group.clips() && clipped.clips(), "{group:?}");
        assert!(matches!(stroke.kind, NodeKind::Path { .. }), "{stroke:?}");
        assert_eq!(stroke.appearance.stroke().unwrap().brush.as_deref(), Some("Test brush"));
    }

    /// An Outline Stroke effect on a clipping path or its fill outlines the path's own stroke, 8 pt
    /// wide here, also when that stroke is taken out to bend.
    #[test]
    fn envelopes_outline_the_stroke_of_a_clipping_path_in_its_fill() {
        let doc = Document::new(100.0, 100.0);
        let options = EnvelopeOptions { distort_appearance: true, ..Default::default() };
        let outline = vectorcraft_doc::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true };
        let plain = square(10, Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 8.0));
        let mut on_fill = plain.clone();
        on_fill.appearance.items[0].effects_mut().push(outline.clone());
        let mut on_path = plain;
        on_path.appearance.effects.push(outline);
        for (what, clip) in [("the fill", on_fill), ("the path", on_path)] {
            let art = bent(&doc, clipping(clip), options);
            let [inner, _stroke] = art.children().unwrap().as_slice() else { panic!("{what}: the clip group and the stroke: {art:?}") };
            let [region, fill, _shown] = inner.children().unwrap().as_slice() else { panic!("{what}: the region, the fill and the art: {inner:?}") };
            let (region, fill) = (region.geometric_bounds().unwrap(), fill.geometric_bounds().unwrap());
            assert!((region.width() - fill.width()).abs() < 1.0, "{what}: the fill reaches the edge of its region: {fill:?} {region:?}");
        }
    }

    /// An envelope around a clip group whose clipping path, `clip`, has an opacity mask that holds
    /// another such clip group, `depth` clip groups in all.
    fn nested_through_masks(clip: &Node, depth: usize) -> Node {
        let art = square(40, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        let mask = |art| Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        let nested = (0..depth).fold(art, |art, _| clipping(clip.clone().with_mask(mask(art))));
        enveloped(nested, EnvelopeOptions { distort_appearance: true, ..Default::default() })
    }

    /// The copies of a mask that taking apart `clip` makes count as generated objects, so masks
    /// nested in masks are refused before all of their copies are mapped.
    fn assert_nested_masks_are_charged(clip: &Node, expand: &dyn Fn(&Node) -> Node) {
        let within = |limit, envelope: &Node| {
            live::with_generation_budget(limit, || {
                let refusals = live::generation_refusals();
                (expand(envelope), live::generation_refusals() - refusals)
            })
        };
        let one = nested_through_masks(clip, 1);
        let (art, refusals) = within(200, &one);
        assert_eq!((art.children().unwrap().len(), refusals), (2, 0));
        assert_eq!(art, expand(&one), "a mask within the budget maps as without one");

        // Each level at least doubles the copies of the levels inside it.
        let deep = nested_through_masks(clip, 6);
        assert!(deep.count_with_masks() < 30);
        let (art, refusals) = within(200, &deep);
        assert!(refusals > 0 && art.children().unwrap().is_empty(), "the copies do not fit: {refusals}");
    }

    #[test]
    fn envelopes_charge_the_masks_of_separated_clipping_paths() {
        let doc = Document::new(100.0, 100.0);
        let clip = square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0));
        assert_nested_masks_are_charged(&clip, &|n| expanded_live_group(Some(&doc), n));
        // The placement budget pays for each copy once, when it is mapped.
        let one = nested_through_masks(&clip, 1);
        let (art, _) = expanded_live_group_bounded(Some(&doc), &one, 200).unwrap();
        assert_eq!(art, expanded_live_group(Some(&doc), &one));
    }

    /// An enabled opacity mask draws its root also when that is hidden, so the root's stroke and
    /// pattern fill bend as those of a visible root, for a caller that evaluates only drawn appearance too.
    #[test]
    fn envelopes_bend_the_hidden_root_of_an_opacity_mask() {
        let doc = doc_with_tiles();
        let options = EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tiles"), Paint::solid(Color::WHITE), 4.0);
        let bake = |n: &Node| bake_appearance(Some(&doc), n);
        let bent_mask = |visible: bool| {
            let mask = vectorcraft_doc::OpacityMask::new(Node { visible, ..square(40, look.clone()) }, true);
            let masked = square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)).with_mask(Some(Box::new(mask)));
            let (art, _) = expanded_live_group_charged_with(Some(&doc), &enveloped(masked, options), &bake, &mut 10_000).unwrap();
            (*art.children().unwrap()[1].extras().mask.as_ref().unwrap().art).clone()
        };
        let (shown, hidden) = (bent_mask(true), bent_mask(false));
        assert_eq!(unbent_paint(&shown), (false, false));
        assert!(shown.visible && !hidden.visible, "the root stays hidden");
        assert_eq!(Node { visible: true, ..hidden }, shown);
    }

    /// Live art in an opacity mask that makes more objects than live evaluation takes stays as it is,
    /// and [`crate::draw_mask_art`] tells the caller.
    #[test]
    fn live_art_refused_in_an_opacity_mask_is_reported() {
        let mut doc = Document::new(100.0, 100.0);
        let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        doc.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(square(50, black())), dynamic: false });
        let clip = square(10, Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 4.0));
        for (depth, fits) in [(1, true), (6, false)] {
            let mut envelope = nested_through_masks(&clip, depth);
            let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope: {envelope:?}") };
            content.push(Arc::new(Node::new(NodeId(60), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY })));
            let mut masked = square(70, black()).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(envelope, false))));

            let drawn = live::with_generation_budget(200, || crate::draw_mask_art(&doc, &mut masked, &mut 10_000, false, &|_| true));

            assert_eq!(drawn, fits, "{depth} clip groups");
            assert_eq!(live::is_live(&masked.extras().mask.as_ref().unwrap().art), !fits, "{depth} clip groups");
        }
    }

    /// In art drawn ten times its size, the pieces of a distorted image overlap by as much on the
    /// page as those of an image placed directly, so by a tenth of it in the art, and an image in
    /// a group does too.
    #[test]
    fn a_distorted_image_in_enlarged_art_is_cut_for_the_page() {
        let image = ImageObject {
            key: "photo".into(),
            width: 100,
            height: 100,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        let corners = [(40.0, 0.0), (60.0, 0.0), (100.0, 100.0), (0.0, 100.0)].map(|(x, y)| craft_geom::Point::new(x, y));
        image.set_image_corners(corners).unwrap();
        let group = Node::group(NodeId(2), vec![Arc::new(image.clone())]);
        let doc = Document::new(100.0, 100.0);
        // How far the clips of the pieces reach past the image's top edge, at y = 0.
        let past = |n: &Node, placed: Affine| {
            let mut top = 0.0_f64;
            expand_live_deep_placed(&doc, n, placed).walk(&mut |c| {
                if matches!(c.kind, NodeKind::Path { clipping: true, .. }) {
                    top = top.min(c.geometric_bounds().unwrap().y0);
                }
            });
            -top
        };
        for n in [&image, &group] {
            let (page, enlarged) = (past(n, Affine::IDENTITY), past(n, Affine::scale(10.0)));
            assert!(page > 0.3 && enlarged > 0.0 && enlarged < page / 5.0, "{page} pt, and {enlarged} pt in the art");
        }
    }

    /// Images whose pieces do not all fit an evaluation at the size on the page are cut as in art
    /// of its own size, which leaves no more art out.
    #[test]
    fn art_too_fine_for_one_evaluation_is_cut_coarser() {
        // Art of one object for each cut whose evaluation leaves art out, and of two for the others.
        let expanded = |scale: f64, refused: &dyn Fn(Density) -> bool| {
            let before = live::generation_refusals();
            let cut = |density: Option<Density>| {
                let density = density.unwrap();
                let partial = refused(density);
                if partial {
                    live::with_generation_budget(0, || assert!(!live::charge_generated(1)));
                }
                let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, density.min_cell)), Appearance::default());
                Node::group(NodeId(2), (0..if partial { 1 } else { 2 }).map(|_| Arc::new(square.clone())).collect())
            };
            let art = cut_for_page(Affine::scale(scale), 1, cut);
            let children = art.children().unwrap();
            assert_eq!(live::generation_refusals() == before, children.len() == 2, "only art that is left out counts, at {scale}");
            (children.len(), children[0].geometric_bounds().unwrap().height())
        };
        let fine = |d: Density| d.tolerance < Density::PAGE.tolerance;
        assert_eq!(expanded(4.0, &|_| false), (2, 0.5), "cut for the page");
        assert_eq!(expanded(4.0, &fine), (2, 2.0), "cut as in art of its own size");
        assert_eq!(expanded(4.0, &|_| true), (1, 2.0), "no cut fits");
        assert_eq!(expanded(1.0, &|_| true), (1, 2.0), "no finer cut to give up");
    }

    #[test]
    fn only_the_coarse_refusal_reaches_the_caller() {
        let before = live::generation_refusals();
        let (doc, shown) = (Document::new(1.0, 1.0), Node::group(NodeId(0), vec![]));
        let (art, fallback) = with_lobe_fallback(|| {
            live::with_generation_budget(1, || {
                for_page(&doc, &shown, Affine::scale(4.0), 1, |density| {
                    assert!(!live::charge_generated(2));
                    let id = if density.unwrap().tolerance < Density::PAGE.tolerance {
                        note_lobe_fallback();
                        1
                    } else {
                        2
                    };
                    Node::group(NodeId(id), vec![])
                })
            })
        });
        assert_eq!(art.id, NodeId(2));
        assert_eq!(live::generation_refusals().wrapping_sub(before), 1);
        assert!(!fallback);
    }

    /// The coarser cut has all of the budget around it that the finer one started with, as in a PDF,
    /// which evaluates live art inside a budget of its own.
    #[test]
    fn the_coarser_cut_fits_the_budget_the_finer_one_used_up() {
        live::with_generation_budget(10, || {
            let made = |pieces: usize| {
                let cut = |density: Option<Density>| {
                    let pieces = if density.unwrap().tolerance < Density::PAGE.tolerance { 20 } else { pieces };
                    let kept = if live::charge_generated(pieces) { pieces } else { 1 };
                    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
                    Node::group(NodeId(2), (0..kept).map(|_| Arc::new(square.clone())).collect())
                };
                cut_for_page(Affine::scale(4.0), 1, cut).children().unwrap().len()
            };
            assert_eq!((made(6), live::generation_left()), (6, Some(4)));
            assert_eq!((made(5), live::generation_left()), (1, Some(0)), "neither cut fits what is left");
        });
    }

    /// A finer cut that takes more than its share of the budget around it makes way for the coarser
    /// one, so that what is charged after it has room.
    #[test]
    fn the_finer_cut_takes_no_more_than_its_share_of_the_budget() {
        for (share, fine, pieces) in [(1, 20, 20), (4, 5, 5), (4, 6, 2)] {
            live::with_generation_budget(20, || {
                let cut = |density: Option<Density>| {
                    let pieces = if density.unwrap().tolerance < Density::PAGE.tolerance { fine } else { 2 };
                    assert!(live::charge_generated(pieces));
                    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::default());
                    Node::group(NodeId(2), (0..pieces).map(|_| Arc::new(square.clone())).collect())
                };
                let art = cut_for_page(Affine::scale(4.0), share, cut);
                assert_eq!((art.children().unwrap().len(), live::generation_left()), (pieces, Some(20 - pieces)), "{fine} pieces of 1/{share}");
            });
        }
    }

    /// An envelope of an instance draws its symbol's art whatever the visibility of the art's
    /// root, as the canvas draws the instance, and a hidden object inside the art stays out.
    #[test]
    fn an_envelope_draws_symbol_art_whose_root_is_hidden() {
        fn drawn(n: &Node) -> usize {
            if !n.visible {
                return 0;
            }
            n.children().map_or(1, |ch| ch.iter().map(|c| drawn(c)).sum())
        }
        let square = |id: u64, x: f64, visible: bool| {
            let fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
            let look = Appearance::basic(fill, vectorcraft_doc::color::Paint::None, 0.0);
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), look);
            n.visible = visible;
            Arc::new(n)
        };
        let doc = |root_visible: bool| {
            let mut root = Node::group(NodeId(1), vec![square(2, 0.0, true), square(3, 20.0, false)]);
            root.visible = root_visible;
            let mut doc = Document::new(100.0, 100.0);
            doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(root) });
            doc
        };
        let instance = Arc::new(Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY }));
        let warp = |content| {
            Node::new(
                NodeId(5),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions::default(),
                    fidelity: 0.0,
                    editing: false,
                },
            )
        };
        let (hidden, visible) = (doc(false), doc(true));
        assert_eq!(outline_object(Some(&hidden), &instance).map(|n| drawn(&n)), Some(1));
        // The square beside the instance gives the envelope its box.
        let (alone, both) = (warp(vec![square(6, 40.0, true)]), warp(vec![square(6, 40.0, true), instance.clone()]));
        let art = expand_live_deep(Some(&hidden), &both);
        assert!(drawn(&art) > drawn(&expand_live_deep(Some(&hidden), &alone)), "{art:?}");
        assert_eq!(art, expand_live_deep(Some(&visible), &both));
        // A hidden instance stays hidden, whatever the visibility of the art's root.
        let mut off = Node::clone(&instance);
        off.visible = false;
        let off = warp(vec![square(6, 40.0, true), Arc::new(off)]);
        for doc in [&hidden, &visible] {
            let art = expand_live_deep(Some(doc), &off);
            assert_eq!(drawn(&art), drawn(&expand_live_deep(Some(doc), &alone)), "{art:?}");
        }
    }

    /// With Distort Pattern Fills, a pattern fill that needs too many tiles stays a pattern fill of
    /// the bent shape, as without the option. One whose tiles fit bends as its tiles.
    #[test]
    fn an_envelope_keeps_a_pattern_fill_that_needs_too_many_tiles() {
        let square = |id: u64, size: f64, fill: Paint| {
            let look = Appearance::basic(fill, Paint::None, 0.0);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), look))
        };
        let mut doc = Document::new(100.0, 100.0);
        doc.patterns.push(PatternDef::new("Tiles", vec![square(1, 10.0, Paint::solid(Color::BLACK))]));
        // The bent paths that each kind of fill gives.
        let bent = |scale: f64, distort_pattern_fills: bool| {
            let tiled = Paint::Pattern { pattern: "Tiles".into(), xf: Affine::scale(scale) };
            let envelope = Node::new(
                NodeId(3),
                NodeKind::Envelope {
                    content: vec![square(2, 100.0, tiled)],
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills, ..Default::default() },
                    fidelity: 0.0,
                    editing: false,
                },
            );
            let (mut patterned, mut solid) = (vec![], 0);
            expand_live_deep(Some(&doc), &envelope).walk(&mut |n| match n.appearance.fill_paint() {
                Paint::Pattern { .. } => patterned.push(n.path_data().cloned()),
                Paint::Solid { .. } => solid += 1,
                _ => {}
            });
            (patterned, solid)
        };
        let (patterned, solid) = bent(1e-3, true);
        assert_eq!((patterned.len(), solid), (1, 0));
        assert_eq!(patterned, bent(1e-3, false).0);
        let (patterned, solid) = bent(1.0, true);
        assert!(patterned.is_empty() && solid > 0, "{patterned:?}, {solid}");
    }

    use vectorcraft_doc::{AppearanceItem, Dash, StrokeLayer};

    /// A document whose pattern "Tiles" has a 10 by 10 pt tile of `art`.
    fn tiled_doc(art: Node) -> Document {
        let mut doc = Document::new(100.0, 100.0);
        let mut pattern = PatternDef::new("Tiles", vec![Arc::new(art)]);
        pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(pattern);
        doc
    }

    /// A 40 by 40 pt square that "Tiles" placed by `xf` fills, in an envelope that keeps its shape,
    /// with Distort Appearance and Distort Pattern Fills.
    fn enveloped_tiles(xf: Affine) -> Node {
        let look = Appearance::basic(Paint::Pattern { pattern: "Tiles".into(), xf }, Paint::None, 0.0);
        let square = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        Node::new(
            NodeId(3),
            NodeKind::Envelope {
                content: vec![Arc::new(square)],
                kind: Box::new(EnvelopeKind::Mesh { rows: 1, cols: 1, points, handles: vec![] }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
                fidelity: 0.0,
                editing: false,
            },
        )
    }

    /// A 6 by 0 pt line with a 1 pt stroke that `change` changes.
    fn stroked_line(change: impl FnOnce(&mut StrokeLayer)) -> Node {
        let line = shapes::line(craft_geom::Point::new(2.0, 5.0), craft_geom::Point::new(8.0, 5.0));
        let mut n = Node::path(NodeId(1), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        change(n.appearance.stroke_mut().unwrap());
        n
    }

    /// The shapes with a solid fill in `n`, and the widths of the strokes left in it.
    fn painted(n: &Node) -> (Vec<Node>, Vec<f64>) {
        let (mut filled, mut widths) = (vec![], vec![]);
        n.walk(&mut |n| {
            for item in &n.appearance.items {
                match item {
                    AppearanceItem::Fill(f) if matches!(f.paint, Paint::Solid { .. }) => filled.push(n.clone()),
                    AppearanceItem::Stroke(s) if !matches!(s.paint, Paint::None) => widths.push(s.width),
                    _ => {}
                }
            }
        });
        (filled, widths)
    }

    /// The strokes in a pattern's tile that an envelope bends are as wide as the pattern's placement
    /// draws them, their dashes as long, and a stretched tile stretches them.
    #[test]
    fn an_envelope_scales_the_strokes_in_a_pattern_with_the_pattern() {
        let dashes = |st: &mut StrokeLayer| st.dash = Some(Dash { pattern: vec![2.0, 2.0], offset: 0.0, align_corners: false });
        for (xf, line, parts, size) in [
            (Affine::IDENTITY, stroked_line(|_| {}), 1, (6.0, 1.0)),
            (Affine::scale(4.0), stroked_line(|_| {}), 1, (24.0, 4.0)),
            (Affine::scale(4.0), stroked_line(dashes), 2, (24.0, 4.0)),
            (Affine::scale_non_uniform(4.0, 1.0), stroked_line(|_| {}), 1, (24.0, 1.0)),
            (Affine::scale_non_uniform(2.0, 4.0), stroked_line(|_| {}), 1, (12.0, 4.0)),
        ] {
            let (outlines, strokes) = painted(&expand_live_deep(Some(&tiled_doc(line)), &enveloped_tiles(xf)));
            assert!(!outlines.is_empty() && strokes.is_empty(), "{xf:?}: {} outlines, {strokes:?}", outlines.len());
            for outline in outlines {
                let b = outline.geometric_bounds().unwrap();
                assert!((b.width() - size.0).abs() < 0.01 && (b.height() - size.1).abs() < 0.01, "{xf:?}: {b:?}, not {size:?}");
                assert_eq!(outline.path_data().unwrap().subpaths.len(), parts, "{xf:?}");
            }
        }
    }

    /// The outline of a stroke in a much enlarged tile is as close to the stroke as on the page.
    #[test]
    fn an_envelope_outlines_the_strokes_of_an_enlarged_pattern_for_the_page() {
        let circle = shapes::ellipse(Rect::new(0.02, 0.02, 0.06, 0.06));
        let mut art = Node::path(NodeId(1), circle, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01));
        // A width profile, so that the outline is one of its own.
        art.appearance.stroke_mut().unwrap().profile = Some(vectorcraft_doc::WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        let mut doc = tiled_doc(art);
        doc.patterns[0].tile = Rect::new(0.0, 0.0, 0.08, 0.08);
        let (outlines, _) = painted(&expand_live_deep(Some(&doc), &enveloped_tiles(Affine::scale(500.0))));
        assert!(!outlines.is_empty());
        for outline in outlines {
            let middle = outline.geometric_bounds().unwrap().center();
            for anchor in outline.path_data().unwrap().subpaths.iter().flat_map(|s| &s.anchors) {
                let r = anchor.p.distance(middle);
                assert!((r - 7.5).abs().min((r - 12.5).abs()) < 0.1, "{r} pt from the middle");
            }
        }
    }

    /// The mesh of a gradient across a stroke in a much enlarged tile reaches past the stroke by as
    /// little as on the page.
    #[test]
    fn an_envelope_cuts_the_stroke_gradients_of_an_enlarged_pattern_for_the_page() {
        let circle = shapes::ellipse(Rect::new(0.02, 0.02, 0.06, 0.06));
        let ramp = Paint::Gradient(Box::new(vectorcraft_doc::color::GradientPaint::new(vectorcraft_doc::color::Gradient::default())));
        let mut art = Node::path(NodeId(1), circle, Appearance::basic(Paint::None, ramp, 0.01));
        art.appearance.stroke_mut().unwrap().gradient_mode = vectorcraft_doc::StrokeGradientMode::Across;
        let mut doc = tiled_doc(art);
        doc.patterns[0].tile = Rect::new(0.0, 0.0, 0.08, 0.08);
        // The deep expansion draws the mesh as pieces of one color each.
        let (pieces, strokes) = painted(&expand_live_deep(Some(&doc), &enveloped_tiles(Affine::scale(500.0))));
        assert!(pieces.len() > 100 && strokes.is_empty(), "{} pieces, {strokes:?}", pieces.len());
        for piece in pieces {
            for anchor in piece.path_data().unwrap().subpaths.iter().flat_map(|s| &s.anchors) {
                // The stroke is from 7.5 to 12.5 pt from the middle.
                let r = anchor.p.distance(craft_geom::Point::new(20.0, 20.0));
                assert!((5.0..15.0).contains(&r), "{r} pt from the middle");
            }
        }
    }

    /// Bending the evaluated tiles does not go on into the symbols nested past the depth at which
    /// evaluating them stopped.
    #[test]
    fn an_envelope_expands_the_symbols_in_a_pattern_to_one_depth() {
        let depth = live::MAX_HOOK_DEPTH as usize;
        // Each symbol shows a square and an instance of the next one.
        let art = |next: usize| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let square = Node::path(NodeId(5), shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0)), look);
            let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: format!("S{next}"), xf: Affine::IDENTITY });
            Node::group(NodeId(6), vec![Arc::new(square), Arc::new(instance)])
        };
        let mut doc = tiled_doc(art(0));
        for i in 0..3 * depth {
            doc.symbols.push(Symbol { name: format!("S{i}"), dynamic: false, art: Arc::new(art(i + 1)) });
        }
        // One tile of this size reaches the square.
        doc.patterns[0].tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        let art = expand_live_deep(Some(&doc), &enveloped_tiles(Affine::scale(4.0)));
        let (squares, _) = painted(&art);
        assert!(squares.len() > 1 && squares.len() <= depth + 1, "{} squares", squares.len());
        let mut left = 0;
        art.walk(&mut |n| left += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(left, 1, "the instance past the depth stays");
    }

    /// A brushed stroke and the strokes of type stay strokes, as wide as the pattern's placement draws
    /// them. In a stretched tile, type's strokes are outlines, which stretch.
    #[test]
    fn an_envelope_scales_the_strokes_it_keeps_in_a_pattern() {
        let brushed = stroked_line(|st| st.brush = Some("Pen".into()));
        let style = vectorcraft_doc::CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(1.0, 9.0), "A", style);
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let strokes = |art: &Node, xf| painted(&expand_live_deep(Some(&tiled_doc(art.clone())), &enveloped_tiles(xf))).1;
        for art in [&brushed, &text] {
            let widths = strokes(art, Affine::scale(4.0));
            assert!(!widths.is_empty() && widths.iter().all(|w| (w - 4.0).abs() < 1e-6), "{widths:?}");
        }
        assert_eq!(strokes(&text, Affine::scale_non_uniform(4.0, 2.0)), Vec::<f64>::new());
    }

    /// The round corners of a live rectangle in a stretched tile stretch with it.
    #[test]
    fn an_envelope_stretches_the_corners_in_a_pattern() {
        let live = vectorcraft_doc::LiveShape::Rectangle {
            w: 8.0,
            h: 8.0,
            radii: [2.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((1.0, 1.0)),
        };
        let mut art = Node::path(NodeId(1), live.to_path(), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let NodeKind::Path { live: shape, .. } = &mut art.kind else { panic!("a path") };
        *shape = Some(Box::new(live));
        let (rects, _) = painted(&expand_live_deep(Some(&tiled_doc(art)), &enveloped_tiles(Affine::scale_non_uniform(4.0, 2.0))));
        assert!(!rects.is_empty());
        for rect in rects {
            let b = rect.geometric_bounds().unwrap();
            let top = rect.path_data().unwrap().subpaths.iter().flat_map(|s| &s.anchors).filter(|a| (a.p.y - b.y0).abs() < 1e-3);
            let start = top.map(|a| a.p.x - b.x0).fold(f64::INFINITY, f64::min);
            assert!((start - 8.0).abs() < 0.1, "the top edge starts {start} pt from the left");
        }
    }

    /// A pattern in a pattern's tile, painted directly or by a symbol's art, is placed with the tile,
    /// also for a writer of a mounted placement, whose fills are rebased already.
    #[test]
    fn an_envelope_places_the_patterns_in_a_pattern_with_the_pattern() {
        let look = Appearance::basic(Paint::Pattern { pattern: "Inner".into(), xf: Affine::translate((1.0, 0.0)) }, Paint::None, 0.0);
        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(2.0, 2.0, 8.0, 8.0)), look);
        let instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        // The symbol's art is placed with the tile also where an effect of the group around it draws it.
        let mut offset = Node::group(NodeId(5), vec![Arc::new(instance.clone())]);
        let params = serde_json::json!({"offset": 1});
        offset.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
        for art in [square.clone(), instance, offset] {
            let mut doc = tiled_doc(art);
            // One tile of this size reaches the square, also with the instance in it.
            doc.patterns[0].tile = Rect::new(0.0, 0.0, 20.0, 20.0);
            doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(square.clone()) });
            doc.patterns.push(PatternDef::new("Inner", vec![Arc::new(stroked_line(|_| {}))]));
            for origin in [Vec2::ZERO, Vec2::new(100.0, 0.0)] {
                let mut placed = vec![];
                expand_live_deep_mounted(&doc, &enveloped_tiles(Affine::scale(4.0)), origin, Affine::IDENTITY).walk(&mut |n| {
                    if let Paint::Pattern { xf, .. } = n.appearance.fill_paint() {
                        placed.push(xf.as_coeffs());
                    }
                });
                let with_tile = |xf: &[f64; 6]| *xf == [4.0, 0.0, 0.0, 4.0, 4.0, 0.0];
                assert!(!placed.is_empty() && placed.iter().all(with_tile), "rebased by {origin:?}: {placed:?}");
            }
        }
    }

    /// The strokes in an unlinked opacity mask in a pattern's tile scale with the pattern too.
    #[test]
    fn an_envelope_scales_the_strokes_in_the_masks_of_a_pattern() {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(5), shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), look);
        for linked in [false, true] {
            let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(stroked_line(|_| {}), true) };
            art.extras_mut().mask = Some(Box::new(mask));
            let (masked, _) = painted(&expand_live_deep(Some(&tiled_doc(art.clone())), &enveloped_tiles(Affine::scale_non_uniform(4.0, 2.0))));
            assert!(!masked.is_empty());
            for n in masked {
                let (outlines, strokes) = painted(&n.extras().mask.as_ref().unwrap().art);
                assert!(outlines.len() == 1 && strokes.is_empty(), "linked: {linked}, {} outlines, {strokes:?}", outlines.len());
                let b = outlines[0].geometric_bounds().unwrap();
                assert!((b.width() - 24.0).abs() < 0.01 && (b.height() - 2.0).abs() < 0.01, "linked: {linked}, {b:?}");
            }
        }
    }

    /// An unlinked opacity mask in a pattern's tile bends with the tile, as a linked one does.
    #[test]
    fn an_envelope_bends_the_masks_of_a_pattern_with_its_tiles() {
        let square = || {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            Node::path(NodeId(5), shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), look)
        };
        for linked in [false, true] {
            let mut art = square();
            let mask = vectorcraft_doc::OpacityMask { linked, ..vectorcraft_doc::OpacityMask::new(square(), true) };
            art.extras_mut().mask = Some(Box::new(mask));
            let mut envelope = enveloped_tiles(Affine::IDENTITY);
            let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
            let EnvelopeKind::Mesh { points, .. } = &mut **kind else { panic!("a mesh") };
            points.iter_mut().for_each(|p| p.x += 100.0);
            let (masked, _) = painted(&expand_live_deep(Some(&tiled_doc(art)), &envelope));
            assert!(!masked.is_empty(), "linked: {linked}");
            for n in masked {
                let (art, mask) = (n.geometric_bounds().unwrap(), n.extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap());
                assert!(art.x0 > 90.0, "linked: {linked}, {art:?}");
                assert!((art.x0 - mask.x0).abs() < 0.01 && (art.y1 - mask.y1).abs() < 0.01, "linked: {linked}, {art:?} {mask:?}");
            }
        }
    }

    /// The strokes of type that is outlines already, in the mask of the object a pattern fills, bend as
    /// the strokes of other art do: only type in the pattern keeps its strokes.
    #[test]
    fn an_envelope_outlines_the_mask_strokes_of_an_object_that_a_pattern_fills() {
        let mut outlines = Node::group(NodeId(5), vec![Arc::new(stroked_line(|_| {}))]);
        outlines.extras_mut().type_outlines = true;
        let mut envelope = enveloped_tiles(Affine::IDENTITY);
        let NodeKind::Envelope { content, .. } = &mut envelope.kind else { panic!("an envelope") };
        let mask = vectorcraft_doc::OpacityMask { linked: true, ..vectorcraft_doc::OpacityMask::new(outlines, true) };
        Arc::make_mut(&mut content[0]).extras_mut().mask = Some(Box::new(mask));
        let mut masks = vec![];
        expand_live_deep(Some(&tiled_doc(stroked_line(|_| {}))), &envelope).walk(&mut |n| {
            if let Some(mask) = &n.extras().mask {
                let (outlines, strokes) = painted(&mask.art);
                masks.push((outlines.len(), strokes));
            }
        });
        assert_eq!(masks, [(1, vec![])]);
    }

    /// In an envelope that supplies a clipping region, a 3D effect on a group keeps the graphic it
    /// maps beside a hidden instance, and a linked opacity mask bends as elsewhere, an instance with
    /// a 3D effect in it included. A visible instance stays an instance.
    #[test]
    fn a_clipping_envelope_keeps_mapped_graphics_and_mask_art() {
        let square = |id: u64, x: f64, size: f64| {
            let fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
            let look = Appearance::basic(fill, vectorcraft_doc::color::Paint::None, 0.0);
            Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + size, size)), look)
        };
        let mut doc = Document::new(400.0, 400.0);
        doc.symbols.push(Symbol { name: "S".into(), dynamic: false, art: Arc::new(square(1, 0.0, 10.0)) });
        let instance = || Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let extrude = |graphics: serde_json::Value| {
            let params = serde_json::json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "shade": false, "graphics": graphics});
            crate::new_effect(crate::EXTRUDE, &params).unwrap()
        };
        let warp = |content: Node| {
            let kind = NodeKind::Envelope {
                content: vec![Arc::new(content)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
                fidelity: 0.0,
                editing: false,
            };
            Node::new(NodeId(3), kind)
        };
        let group = |visible: bool, graphics: serde_json::Value| {
            let mut member = instance();
            member.visible = visible;
            let mut group = Node::group(NodeId(4), vec![Arc::new(square(5, 0.0, 100.0)), Arc::new(member)]);
            group.appearance.effects.push(extrude(graphics));
            warp(group)
        };
        let mark = || serde_json::json!([{"symbol": "S"}]);
        let expand = |doc: &Document, n: &Node| expanded_clipping_live_group(doc, n, true);
        let mapped = expand(&doc, &group(false, mark()));
        assert!(mapped.count() > expand(&doc, &group(false, serde_json::json!([]))).count(), "{mapped:?}");
        assert_eq!(mapped, expanded_live_group(Some(&doc), &group(false, mark())));

        let kept = |doc: &Document| {
            let mut kept = vec![];
            expand(doc, &group(true, mark())).walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    kept.push(symbol.clone());
                }
            });
            kept
        };
        assert_eq!(kept(&doc), ["S"]);
        // Symbols named like the instances' temporary names are not built in their place.
        let mut named = doc.clone();
        for name in ["\0kept instance 0:S", "\0kept instance 1:S"] {
            named.symbols.push(Symbol { name: name.into(), dynamic: false, art: Arc::new(square(1, 0.0, 10.0)) });
        }
        assert_eq!(kept(&named), ["S"]);

        // The extrusion of a group with a visible instance stays live. It is no part of the region,
        // turned to the side either, so the envelope and its expansion clip alike.
        let turned = serde_json::json!({"rotationX": 0.0, "rotationY": 60.0, "rotationZ": 0.0, "shade": false});
        let mut group = Node::group(NodeId(4), vec![Arc::new(square(5, 0.0, 100.0)), Arc::new(instance())]);
        group.appearance.effects.push(crate::new_effect(crate::EXTRUDE, &turned).unwrap());
        let source = warp(group);
        let expanded = expand(&doc, &source);
        assert!(crate::has_solid(&expanded.children().unwrap()[0]), "{expanded:?}");
        let [before, after] = [&source, &expanded].map(|clip| {
            use craft_geom::Shape;
            crate::clip_outline(clip).unwrap().0.bounding_box()
        });
        let sides = [(before.x0, after.x0), (before.y0, after.y0), (before.x1, after.x1), (before.y1, after.y1)];
        assert!(sides.iter().all(|(a, b)| (a - b).abs() < 0.01), "{before:?} became {after:?}");

        let mut solid = instance();
        solid.appearance.effects.push(extrude(serde_json::json!([])));
        let mut masked = square(6, 0.0, 100.0);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(solid, true)));
        let masked = warp(masked);
        assert_eq!(expand(&doc, &masked), expanded_live_group(Some(&doc), &masked));
    }

    /// In an envelope that supplies a clipping region, type that a clip group clips keeps its painted
    /// frame, and type that supplies the region gives only its glyphs.
    #[test]
    fn a_clipping_envelope_keeps_the_frame_of_clipped_type() {
        let doc = Document::new(100.0, 100.0);
        let options = EnvelopeOptions::default();
        let clip = square(20, Appearance::default());
        let group = Node::new(NodeId(21), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(painted_type())], clip: true });
        let type_paths = |source: &Node, clipping: bool| {
            let art = if clipping { expanded_clipping_live_group(&doc, source, true) } else { expanded_live_group(Some(&doc), source) };
            let n = &art.children().unwrap()[1];
            paths(if n.clips() { &n.children().unwrap()[1] } else { n })
        };
        let clipped = enveloped(group, options);
        let elsewhere = type_paths(&clipped, false);
        assert_eq!(type_paths(&clipped, true), elsewhere, "the clipped type");
        let region = enveloped(painted_type(), options);
        assert!(type_paths(&region, true).len() < elsewhere.len(), "the type that supplies the region");
    }

    #[test]
    fn envelopes_charge_the_masks_of_separated_clipping_type() {
        let doc = Document::new(100.0, 100.0);
        let clip = painted_type();
        assert_nested_masks_are_charged(&clip, &|n| expanded_live_group(Some(&doc), n));
        // The evaluation for effects on an envelope takes the paint apart too.
        assert_nested_masks_are_charged(&clip, &|n| crate::reshape::evaluated(Some(&doc), n));
        let one = nested_through_masks(&clip, 1);
        let (art, _) = expanded_live_group_bounded(Some(&doc), &one, 1000).unwrap();
        assert_eq!(art, expanded_live_group(Some(&doc), &one));
    }

    #[test]
    fn envelopes_keep_what_clipping_type_paints() {
        let doc = Document::new(100.0, 100.0);
        let mut moved = painted_type();
        moved.appearance.effects.push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 6.0}), visible: true });
        for text in [painted_type(), moved] {
            for distort_appearance in [false, true] {
                let options = EnvelopeOptions { distort_appearance, ..Default::default() };
                let paint = text.clip_paint();
                let [frame, fill, stroke] = [paint.background, paint.fill, paint.stroke].map(|part| bent(&doc, part.unwrap(), options));
                let region = crate::clip_outline(&bent(&doc, unpainted(text.clone()), options)).unwrap();

                let art = bent(&doc, clipping(text.clone()), options);
                assert!(!art.clips(), "the frame and the stroke paint outside the clip");
                let [behind, inner, over] = art.children().unwrap().as_slice() else { panic!("the frame, the clip group and the stroke: {art:?}") };
                let [clip, filled, _shown] = inner.children().unwrap().as_slice() else { panic!("the letters, their fill and the art: {inner:?}") };
                assert!(inner.clips() && !crate::clip_paints(clip));
                assert_eq!(crate::clip_outline(clip).unwrap(), region, "the letters clip without the frame");
                assert_eq!(paths(filled), paths(clip), "the fill covers what the letters clip to");
                assert_eq!(filled.appearance.effects, clip.appearance.effects);
                assert_eq!((paths(behind), paths(filled), paths(over)), (paths(&frame), paths(&fill), paths(&stroke)));
                assert!(unbent_paint(over).1, "the stroke paints along the bent letters");

                // The art that an effect on the envelope reshapes has the same paint.
                let evaluated = crate::reshape::evaluated(Some(&doc), &enveloped(clipping(text.clone()), options));
                let art = &evaluated.children().unwrap()[1];
                assert!(!art.clips() && art.children().unwrap().len() == 3, "{art:?}");
            }
        }
    }

    /// An Outline Stroke effect without a width on clipping type gives the region of its characters'
    /// strokes, 4 pt wide here, also when the envelope takes the paint of the type apart. The fill of
    /// the characters covers that region.
    #[test]
    fn envelopes_keep_the_stroke_that_outline_stroke_takes_on_clipping_type() {
        use craft_geom::Shape;

        let doc = Document::new(100.0, 100.0);
        let mut text = painted_type();
        if let NodeKind::Text(t) = &mut text.kind {
            t.runs[0].style.stroke_width = 4.0;
        }
        text.appearance.effects.push(crate::Effect { id: "path.outlineStroke".into(), params: serde_json::json!({}), visible: true });
        // The effect of a fill reshapes what the fill paints and leaves the region as it is.
        let mut filled = text.clone();
        let mut fill = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).items.remove(0);
        fill.effects_mut().push(crate::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 30.0}), visible: true });
        filled.appearance.items.push(fill);
        let bounds = |clip: &Node| crate::clip_outline(clip).unwrap().0.bounding_box();
        for distort_appearance in [false, true] {
            let options = EnvelopeOptions { distort_appearance, ..Default::default() };
            // In a nested clipping path nothing is taken apart, and without strokes the effect takes 1 pt.
            let nested = bounds(&bent(&doc, clipping(clipping(text.clone())), options).children().unwrap()[0]);
            let narrow = bounds(&bent(&doc, unpainted(text.clone()), options));
            assert!(nested.width() > narrow.width() + 2.0, "{nested:?} {narrow:?}");
            // While an export bakes the clipping path that holds the envelope, the region is the same.
            let exported = crate::bake::with_clipping_path(true, || bent(&doc, text.clone(), options));
            exported.walk(&mut |n| assert!(!n.appearance.items.iter().any(crate::paints), "the exported region paints nothing: {n:?}"));
            let exported = bounds(&exported);
            assert!((exported.x0 - nested.x0).abs() < 0.01 && (exported.x1 - nested.x1).abs() < 0.01, "exported {exported:?}, want {nested:?}");
            assert!((exported.y0 - nested.y0).abs() < 0.01 && (exported.y1 - nested.y1).abs() < 0.01, "exported {exported:?}, want {nested:?}");

            for (what, text) in [("the characters' paint", &text), ("a fill of the type", &filled)] {
                let what = format!("{what}, Distort Appearance {distort_appearance}");
                let source = enveloped(clipping(text.clone()), options);
                for art in [expanded_live_group(Some(&doc), &source), crate::reshape::evaluated(Some(&doc), &source)] {
                    let art = &art.children().unwrap()[1];
                    let [_behind, inner, over] = art.children().unwrap().as_slice() else {
                        panic!("{what}: the frame, the clip group and the stroke: {art:?}")
                    };
                    let [clip, fill, _shown] = inner.children().unwrap().as_slice() else {
                        panic!("{what}: the region, the fill and the art: {inner:?}")
                    };
                    let region = bounds(clip);
                    fill.walk(&mut |n| {
                        let mut strokes = n.appearance.items.iter().filter(|i| !i.is_fill());
                        assert!(!strokes.any(crate::paints), "{what}: the fill paints no stroke: {n:?}");
                    });
                    if text.appearance.items.is_empty() {
                        let fill = bounds(fill);
                        assert!((fill.x0 - region.x0).abs() < 0.01 && (fill.x1 - region.x1).abs() < 0.01, "{what}: {fill:?}, want {region:?}");
                        assert!((fill.y0 - region.y0).abs() < 0.01 && (fill.y1 - region.y1).abs() < 0.01, "{what}: {fill:?}, want {region:?}");
                    }
                    assert!((region.x0 - nested.x0).abs() < 0.01 && (region.x1 - nested.x1).abs() < 0.01, "{what}: {region:?}, want {nested:?}");
                    assert!((region.y0 - nested.y0).abs() < 0.01 && (region.y1 - nested.y1).abs() < 0.01, "{what}: {region:?}, want {nested:?}");
                    assert!(inner.clips() && !crate::clip_paints(clip), "{what}: the region paints nothing: {clip:?}");
                    clip.walk(&mut |n| assert!(!n.appearance.items.iter().any(crate::paints), "{what}: a stroke for a command to outline: {n:?}"));
                    let mut painted = false;
                    over.walk(&mut |n| painted |= n.appearance.items.iter().any(crate::paints));
                    assert!(painted, "{what}: the stroke paints over the clip group: {over:?}");
                }
            }
        }
    }

    #[test]
    fn envelopes_give_type_in_a_nested_or_hidden_clipping_path_as_its_letters() {
        let doc = Document::new(100.0, 100.0);
        let options = EnvelopeOptions::default();
        // The strokes of type scaled unevenly are outlined to shapes of their own.
        let mut uneven = painted_type();
        if let NodeKind::Text(t) = &mut uneven.kind {
            t.xf = Affine::scale_non_uniform(1.0, 1.5);
        }
        for text in [painted_type(), uneven] {
            let region = crate::clip_outline(&bent(&doc, unpainted(text.clone()), options)).unwrap();
            let mut hidden = text.clone();
            hidden.visible = false;
            for clip in [clipping(text.clone()), Node::group(NodeId(30), vec![Arc::new(text)]), hidden] {
                let source = enveloped(clipping(clip), options);
                for art in [expanded_live_group(Some(&doc), &source), crate::reshape::evaluated(Some(&doc), &source)] {
                    let art = &art.children().unwrap()[1];
                    assert!(art.clips() && art.children().unwrap().len() == 2, "nothing is taken out: {art:?}");
                    let clipped = crate::clip_outline(&art.children().unwrap()[0]).unwrap();
                    assert_eq!(clipped, region, "the frame and the strokes are no part of the region");
                }
            }
        }
    }

    /// Three steps between a clipping group and a path: the first is the clipping group with the path's
    /// fill as its own, made as art in the same budget as the steps. With room for one object less, the
    /// steps are made and that group keeps its fill.
    #[test]
    fn expanded_art_and_the_paint_of_its_groups_share_one_budget() {
        use vectorcraft_doc::live::{generation_left, with_generation_budget};
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let doc = Document::new(200.0, 40.0);
        let square = |id, x: f64, fill| {
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(fill, Paint::None, 0.0)))
        };
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut window = Node::group(NodeId(1), vec![square(2, 10.0, Paint::None), square(3, 10.0, red)]);
        window.set_clips(true);
        let last = square(4, 150.0, Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let blend = Node::new(NodeId(5), NodeKind::Blend { children: vec![Arc::new(window), last], spec });
        // Whether all the paint is art, the first step's members, whether it keeps paint, and the room left.
        let expand = |room: usize| {
            with_generation_budget(room, || {
                let (art, painted) = expand_painted(&doc, || expand_live_deep(Some(&doc), &blend));
                let children = art.children().unwrap();
                assert_eq!(children.len(), 5, "two keys and three steps in room for {room}");
                (painted, children[1].children().unwrap().len(), crate::has_plain_group_paint(&children[1]), generation_left().unwrap())
            })
        };
        let (painted, members, kept, left) = expand(1000);
        assert_eq!((painted, members, kept), (true, 3, false), "the clipping path, the member and the fill");
        let spent = 1000 - left;
        assert_eq!(expand(spent), (true, 3, false, 0));
        let (painted, members, kept, _) = expand(spent - 1);
        assert_eq!((painted, members, kept), (false, 2, true));
    }

    /// A group's fill paints each of its live blend's five shapes. Both budgets pay for this work.
    #[test]
    fn the_paint_of_a_group_counts_each_shape_of_a_live_member() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let doc = Document::new(200.0, 40.0);
        let square = |id, x: f64| {
            let fill = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(fill, Paint::None, 0.0)))
        };
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![square(1, 10.0), square(2, 150.0)], spec });
        let mut group = Node::group(NodeId(4), vec![Arc::new(blend)]);
        group.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        let before = group.count_with_masks();
        let paint = |room: usize| {
            let (mut art, mut left) = (group.clone(), room);
            let painted = paint_groups_charged(&doc, &mut art, &mut left);
            (painted, art.count_with_masks() - before, left)
        };
        let (painted, made, left) = paint(1000);
        assert_eq!((painted, made), (true, 6), "five paths in a group");
        let spent = 1000 - left;
        assert!(spent >= made, "{spent} spent");
        assert_eq!(paint(spent), (true, 6, 0));
        assert_eq!(paint(spent - 1), (false, 0, 0));

        for (outer, local) in [(1000, 0), (1000, spent - 1), (1000, spent), (spent, 1000), (spent - 1, 1000)] {
            let limit = outer.min(local);
            let (whole, made, rest) = paint(limit);
            let charged = limit - rest;
            live::with_generation_budget(outer, || {
                assert_eq!(paint(local), (whole, made, local - charged), "local {local}, outer {outer}");
                assert_eq!(live::generation_left(), Some(outer - charged));
            });
        }
    }

    #[test]
    fn review_refused_warp_charges_symbol_art() {
        assert_refused_warp_charges_art(false);
    }

    #[test]
    fn review_refused_warp_charges_pattern_art() {
        assert_refused_warp_charges_art(true);
    }

    fn assert_refused_warp_charges_art(use_pattern: bool) {
        let mut doc = Document::new(100.0, 100.0);
        let shape = || {
            Node::path(
                NodeId(1),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(
                    vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK),
                    vectorcraft_doc::color::Paint::None,
                    0.0,
                ),
            )
        };
        let art = Arc::new(Node::group(NodeId(2), (0..12).map(|_| Arc::new(shape())).collect()));
        doc.symbols.push(Symbol { name: "Source".into(), dynamic: true, art: art.clone() });
        let mut pattern = PatternDef::new("Tiles", vec![art]);
        pattern.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(pattern);
        let mut symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Source".into(), xf: Affine::IDENTITY });
        symbol.extras_mut().repeater_color = Some(Box::new(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK)));
        let mut patterned = shape();
        patterned.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tiles"));
        let image = Node::new(
            NodeId(4),
            NodeKind::Image(Box::new(ImageObject {
                key: "fixture".into(),
                width: 10,
                height: 10,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        let warp = |content| {
            Node::new(
                NodeId(5),
                NodeKind::Envelope {
                    content,
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                    frame: Box::new(Affine::IDENTITY),
                    options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
                    fidelity: 0.0,
                    editing: false,
                },
            )
        };
        let (_, image_cost) = expanded_live_group_bounded(Some(&doc), &warp(vec![Arc::new(image.clone())]), 1000).unwrap();
        let node = Arc::new(if use_pattern { patterned } else { symbol });
        // Supply a geometric frame even when the symbol instance has no bounds of its own.
        let mark = Arc::new(shape());
        let (_, art_cost) = expanded_live_group_bounded(Some(&doc), &warp(vec![mark.clone(), node.clone()]), 1000).unwrap();
        let mut left = image_cost - 2;
        let start = left;
        assert!(left >= art_cost && left < image_cost);
        assert!(expanded_live_group_charged(Some(&doc), &warp(vec![mark.clone(), node.clone(), Arc::new(image)]), &mut left).is_none());
        assert!(start - left >= art_cost - 1, "the earlier warp hook's discarded art spent generation capacity");
        let mut insufficient = art_cost / 2;
        assert!(expanded_live_group_charged(Some(&doc), &warp(vec![mark, node]), &mut insufficient).is_none(), "the outlined art cannot fit");
        assert!(insufficient > 0, "refusing the hook before cloning leaves capacity for another branch");
    }
}
