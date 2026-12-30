//! Object-level effects on objects that aren't paths: type, placed images, symbol instances and
//! live objects (blends, envelopes, meshes, repeats, placed documents, Intertwine groups).
//!
//! Geometry effects reach them through outlines: [`outline_art`] turns the object into plain paths
//! (glyph outlines, the evaluated live object, the symbol's art) and [`reshape`] runs each effect
//! over all of them as one piece, with the whole art's bounds as the effect's reference box, so a
//! warp bends a line of type as a whole. An image is clipped by its reshaped frame, and a Warp
//! effect bends its pixels with the frame ([`cut_warped_images`]). Raster effects (shadows, glows, blur,
//! feather) stay on the result for the renderer and exporters. Type without
//! inline graphics whose own fills or strokes have geometry effects is outlined too: each of those
//! effects reshapes the whole outline that its fill or stroke paints. An image's own fills and
//! strokes paint only the shape that a Convert to Shape or Outline Object effect on them gives
//! them ([`image_rows`]): Outline Object follows the outline of the image's opaque area
//! ([`opaque_area`]).

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::convert::Infallible;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, shapes};
use vectorcraft_doc::appearance::MAX_RASTERIZE;
use vectorcraft_doc::intertwine::MarkRaised;
use vectorcraft_doc::live::{DepthOutliner, Hooks, TileArt};
use vectorcraft_doc::marks::MarkedFramesLeftOut;
use vectorcraft_doc::open_fills;
use vectorcraft_doc::overprint::{DiscardWhite, image_rows_overprint};
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::placed_document::FileArt;
use vectorcraft_doc::symbol_overrides::{add_instance_image_marks, count_images_around};
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpec, Document, Effect, ImageMarks, ImageObject, InlineBounds, InlinePlacement, Node, NodeId, NodeKind,
    ObjectAttributes, PerspectiveAttachment, RepeatKind, RepeatSpec, StrokeLayer, SymbolBoxes, TextKind, TextObject,
};
use vectorcraft_three_d::spend_geometry_work;

use crate::solids::placing_work;
use crate::type_combine::{CombinedLetters, combined_letters};
use crate::type_paths::{TypeOnOnePath, TypePaths, effects_take_paths, reads_sibling_rows, takes_member_paths};
use crate::{Budget, GeomContext, OutlineHook, RasterFx, apply_counted, is_geometry, merged_params, painted_run_needs_document, spend_painted_run};

/// Can object-level effects apply to `n` only through [`outline_art`] / an offscreen layer (it is
/// neither a path nor a container)?
pub fn needs_outline(n: &Node) -> bool {
    matches!(
        n.kind,
        NodeKind::Text(_)
            | NodeKind::Image(_)
            | NodeKind::SymbolInstance { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
    )
}

/// Is `n` a path or compound path with a visible Transform effect that makes copies and a gradient
/// in a fill or stroke? Such an object is drawn through its art ([`outline_art`]) so that each copy
/// paints its gradient by itself ([`copy_leaf`]), as a group's copies do.
pub fn has_gradient_copies(n: &Node) -> bool {
    (n.appearance.has_unplaced_gradient() || n.appearance.has_placed_gradient()) && has_transform_copies(n)
}

/// Is `n` a path or compound path with a visible Transform effect that makes copies and fills and
/// strokes that paint the copies differently as one path than as separate objects
/// ([`paints_copies_apart`])? Such an object is drawn through its art ([`outline_art`]), each copy
/// an object of its own below the one before ([`copy_leaf`]), as Expand Appearance makes it
/// (#5920, #6316).
pub(crate) fn has_layered_copies(n: &Node) -> bool {
    has_transform_copies(n) && leaf_geometry(n).is_some_and(|(path, rule)| paints_copies_apart(&n.appearance, &path, rule))
}

/// Do the fills and strokes `a` of `path` with fill rule `rule` paint a Transform effect's copies
/// differently when the copies are one path than when each is an object of its own? They do
/// unless they paint once, in full and in Normal mode, with a stroke without arrowheads or a
/// nonzero fill: then the one path paints what the copies paint together. A fill and a stroke
/// paint each copy's stroke under the fills of the copies above it, a second fill or stroke
/// likewise, the even-odd rule leaves holes where copies overlap, and a partly transparent or
/// blended fill or stroke paints overlapping copies twice (#5920). Arrowheads
/// go on the start and the end of a whole path, so one path of every copy has them on its first and
/// last copy only.
fn paints_copies_apart(a: &Appearance, path: &PathData, rule: FillRule) -> bool {
    let mut painting = a.items.iter().filter(|i| crate::draws(i));
    let (Some(one), None) = (painting.next(), painting.next()) else {
        // None draws (nothing to draw either way), or several do.
        return a.items.iter().any(crate::draws);
    };
    // The path has an end that takes one of the stroke's arrowheads. Brush art is drawn without them.
    let arrows = |s: &StrokeLayer| {
        (s.start_arrow.is_some() || s.end_arrow.is_some())
            && s.brush.is_none()
            && !vectorcraft_doc::arrow::stroke_pieces(&path.to_bezpath(), s).heads.is_empty()
    };
    one.opacity() < 1.0
        || one.blend() != Default::default()
        || match one {
            AppearanceItem::Fill(_) => rule != FillRule::NonZero,
            AppearanceItem::Stroke(s) => arrows(s),
        }
}

/// Is `n` a path or compound path with a visible Transform effect that makes copies? Expand
/// Appearance makes each copy an object of its own ([`expand_outlined`]).
pub fn has_transform_copies(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }) && geometry_makes_copies(&n.appearance.effects)
}

/// Does a visible Transform in `effects` make geometry copies with Transform Objects on?
pub fn geometry_makes_copies(effects: &[Effect]) -> bool {
    copies_made(effects).any(|copies| copies > 0)
}

/// How many times the visible Transforms in `effects` draw a path, the original included.
pub(crate) fn geometry_copies(effects: &[Effect]) -> usize {
    copies_made(effects).fold(1, |all, copies| all.saturating_mul(copies + 1))
}

/// The geometry copies that each visible Transform in `effects` makes with Transform Objects on.
fn copies_made(effects: &[Effect]) -> impl Iterator<Item = usize> + '_ {
    let transforms = effects.iter().filter(|e| e.visible && e.id == "distort.transform");
    transforms.map(|e| crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), 0).1)
}

/// Is `n` a path or compound path with a visible Transform effect whose Transform Patterns or
/// Scale Strokes & Effects is on (#885), its own or one of a fill or stroke that paints
/// ([`item_transform_options`])? Such an effect changes the fills and strokes as well as the
/// geometry, so the object is drawn through its art ([`outline_art`]), each copy an object of its
/// own with its strokes scaled and its patterns moved ([`transform_leaf`], [`transform_items`]).
pub fn has_transform_options(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. })
        && (geometry_effects(n)
            .iter()
            // Both options default to off, so the stored params tell without merging the defaults
            // (this runs for every object drawn).
            .any(|e| e.id == "distort.transform" && crate::distort::TransformOptions::of(&e.params).reach_appearance())
            || n.appearance.items.iter().any(item_transform_options))
}

/// Does `item` draw ([`crate::draws`]) and carry a Transform effect of its own that
/// [`reaches_appearance`]?
fn item_transform_options(item: &AppearanceItem) -> bool {
    crate::draws(item) && item.effects().iter().any(reaches_appearance)
}

/// Is `e` a visible Transform effect whose Transform Patterns or Scale Strokes & Effects is on?
pub(crate) fn reaches_appearance(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform" && crate::distort::TransformOptions::of(&e.params).reach_appearance()
}

/// Is `n` a path or compound path that its Transform effects make into art of separate objects
/// ([`has_gradient_copies`], [`has_layered_copies`], [`has_transform_options`], [`copied_raster_at`],
/// [`has_copied_row_raster`]), or whose live-effect plug-ins paint what they return
/// ([`has_painted_effects`])? It is drawn, baked and expanded through that art ([`reshape`]).
pub fn has_transform_art(n: &Node) -> bool {
    has_gradient_copies(n)
        || has_layered_copies(n)
        || has_transform_options(n)
        || has_painted_effects(n)
        || (matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && copied_raster_at(n).is_some())
        || has_copied_row_raster(n)
}

/// Is `n` a path or compound path with a fill or stroke that paints and whose raster effects are
/// carried by copies: one whose own effects list a Transform effect that makes copies after a
/// raster effect that follows it ([`copied_row_raster_at`]), or one with a raster effect that
/// follows a Transform effect ([`crate::raster::follows`]) on a path whose own Transform effect makes
/// copies ([`has_transform_copies`])? Each copy is then an object of its own carrying that fill's or
/// stroke's raster effects, moved, turned, reflected and scaled with it ([`transform_item_leaf`],
/// [`follow_copies`]).
pub fn has_copied_row_raster(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }) {
        return false;
    }
    // Checked first: this runs for every object drawn.
    if !n.appearance.items.iter().any(follows_row_raster) {
        return false;
    }
    n.appearance.items.iter().any(|i| crate::draws(i) && copied_row_raster_at(i.effects()).is_some()) || has_transform_copies(n)
}

/// Does `item` draw ([`crate::draws`]) and carry a visible raster effect that follows a Transform
/// effect ([`crate::raster::follows`])?
fn follows_row_raster(item: &AppearanceItem) -> bool {
    crate::draws(item) && item.effects().iter().any(|e| e.visible && crate::raster::follows(&e.id))
}

/// Where a fill's or stroke's own effects `fx` split so that each copy of a Transform effect carries
/// the raster effects listed before it: the index of the first visible Transform effect that makes
/// copies (an earlier one that makes copies included) for which a visible raster effect that
/// follows a Transform effect ([`crate::raster::follows`]) is listed before it, every other visible
/// effect before it is a geometry effect or such a raster effect, and no Transform effect before it
/// that makes copies holds those raster effects back ([`crate::raster::held_back`]). `None`
/// otherwise, and when a raster effect is listed after it and before a later Transform effect that
/// makes copies, which would apply to the art that raster effect paints.
fn copied_row_raster_at(fx: &[Effect]) -> Option<usize> {
    let copying =
        |e: &Effect| e.visible && e.id == "distort.transform" && crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), 0).1 > 0;
    // Is a visible raster effect in `rest` listed before its last Transform effect that holds back?
    let raster_held = |rest: &[Effect]| {
        rest.iter().rposition(crate::raster::holds_back).is_some_and(|k| rest[..k].iter().any(|e| e.visible && crate::is_raster(&e.id)))
    };
    (0..fx.len()).find(|&t| {
        let before = &fx[..t];
        copying(&fx[t])
            && !raster_held(&fx[t + 1..])
            && crate::raster::held_back(before) == 0
            && before.iter().any(|e| e.visible && crate::raster::follows(&e.id))
            && before.iter().all(|e| !e.visible || is_geometry(&e.id) || crate::raster::follows(&e.id))
    })
}

/// Where the own effects of `n`, a path, compound path, type, image, symbol instance or live object
/// ([`vectorcraft_doc::live::is_live`]), split so that each copy of a Transform effect carries the
/// raster effects and Crop Marks listed before that effect ([`copied_raster_art`]): the index of the
/// last visible Transform effect that makes copies, when they carry the effects listed before it or
/// the raster effects of a fill or stroke that type or a symbol instance draws them for
/// ([`has_followed_rows`], [`crate::raster::carried_by_copies`]). A color adjustment before it
/// recolors all the copies ([`with_adjustments`]). The Pathfinder effects of a symbol instance or
/// live object do not count, as they do nothing on it, nor do those that combine the letters of type
/// before copying ([`Node::combines_letters`]). `None` otherwise, and for an object with a linked
/// opacity mask, a 3D effect, Vector Halftone, a live-effect plug-in that paints what it returns, a
/// fill or stroke that paints with geometry effects of its own, or a perspective with Crop Marks
/// before the copies: marks go around what is drawn on the plane. So it is for a live object with Crop
/// Marks or with a color adjustment before the copies. Other type and symbol instances in perspective
/// are copied flat, and the copies are then projected onto their plane ([`project_onto_plane`]). The
/// fills and strokes of a path or an image have copies of their own ([`has_copied_row_raster`],
/// [`has_copied_image_rows`]).
pub(crate) fn copied_raster_at(n: &Node) -> Option<usize> {
    let live = vectorcraft_doc::live::is_live(n);
    match n.kind {
        NodeKind::Path { guide: false, clipping: false, .. }
        | NodeKind::Compound { .. }
        | NodeKind::Text(_)
        | NodeKind::Image(_)
        | NodeKind::SymbolInstance { .. } => {}
        _ if live => {}
        _ => return None,
    }
    let effects = &n.appearance.effects;
    // Checked first: this runs for every object drawn.
    if !effects.iter().any(|e| e.visible && e.id == "distort.transform") {
        return None;
    }
    let rows = has_followed_rows(n);
    if !rows && !effects.iter().any(crate::raster::on_copies) {
        return None;
    }
    let t = effects.iter().rposition(|e| {
        e.visible && e.id == "distort.transform" && crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), 0).1 > 0
    })?;
    let before = effects.get(..t)?;
    let combines_letters = n.combines_letters();
    let does_nothing = live || matches!(n.kind, NodeKind::SymbolInstance { .. });
    let unused = |e: &Effect| (combines_letters && !e.goes_on_art()) || e.leaves_members() || (does_nothing && crate::is_pathfinder(&e.id));
    let carried = crate::raster::carried_by_copies(before.iter().filter(|e| !unused(e)), rows);
    let excluded = n.extras().mask.as_ref().is_some_and(|m| m.linked)
        || crate::has_solid(n)
        || crate::has_revolve(n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || has_painted_effects(n)
        || (n.projection().is_some() && before.iter().any(crate::marks::draws_marks))
        || (live && (paints_pieces(effects) || crate::has_crop_marks(n) || before.iter().any(|e| e.visible && crate::is_adjustment(&e.id))))
        || n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()));
    (carried && !excluded).then_some(t)
}

/// Has type or symbol instance `n` a raster effect that follows a Transform effect
/// ([`crate::raster::follows`]) on a fill or stroke it draws the effect for: one of type's own that
/// paints, or an instance's active fill or stroke, which passes it on to the symbol's art
/// ([`add_instance_row_effects`])? An instance whose active fill or stroke also has a geometry
/// effect has none, with or without a paint: that effect reshapes the art of all the copies
/// ([`has_item_geometry`]).
fn has_followed_rows(n: &Node) -> bool {
    let followed = |fx: &[Effect]| fx.iter().any(|e| e.visible && crate::raster::follows(&e.id));
    match n.kind {
        NodeKind::Text(_) => n.appearance.items.iter().any(follows_row_raster),
        NodeKind::SymbolInstance { .. } => {
            !has_item_geometry(n) && (active_fill(n).is_some_and(|f| followed(&f.effects)) || active_stroke(n).is_some_and(|s| followed(&s.effects)))
        }
        _ => false,
    }
}

/// Is `n` an image whose Transform effect makes copies, with a fill or stroke of its own that paints
/// a shape ([`image_rows`]) and carries a raster effect that follows a Transform effect
/// ([`crate::raster::follows`])? Each copy of that shape is then a path of its own carrying those
/// raster effects, moved, turned, reflected and scaled with it ([`follow_copies`]).
fn has_copied_image_rows(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_))
        && n.appearance.items.iter().any(|i| shapes_image(i) && follows_row_raster(i))
        && geometry_makes_copies(&n.appearance.effects)
}

/// Do the copies that a Transform effect of `n` makes each carry raster effects, so that `n` is
/// measured through its art: those of its own effect list or its fills and strokes that split at
/// that Transform effect (a path, compound path, type, image, symbol instance, live object, group or
/// layer, [`outer_effects`]), or those on the shapes that an image's fills and strokes paint
/// ([`has_copied_image_rows`])? For the fills and strokes of a path, see [`has_copied_row_raster`].
pub fn copies_carry_raster(n: &Node) -> bool {
    copied_raster_at(n).or_else(|| copied_container_raster_at(n)).is_some() || has_copied_image_rows(n)
}

/// Where the own effects of `n`, a group or layer, split so that each copy of a Transform effect
/// carries the raster effects and Crop Marks listed before that effect
/// ([`crate::evaluate_container`]), as those of a path split ([`copied_raster_at`]), and the raster
/// effects of its own fills and strokes: the index of the last visible Transform effect that makes
/// copies, when they carry the effects listed before it or the raster effects of a fill or stroke that
/// paints ([`crate::raster::carried_by_copies`]), Pathfinder effects before it passed over. A compound
/// shape's operation and Pathfinder effects combine the members before every other effect, wherever
/// they are listed. `None` otherwise, and for a linked opacity mask, a 3D effect, Vector Halftone, a
/// live-effect plug-in that paints what it returns (its own or on a fill or stroke that paints), a
/// perspective, Crop Marks beside a fill or stroke that paints with geometry effects of its own, or a
/// Shaper group with a fill or stroke of its own that paints and a geometry effect after the copies:
/// that effect works about the shapes the group draws, and the fill or stroke paints its original
/// shapes too. The geometry effects of a fill or stroke of its own run on that fill's or stroke's art
/// in each copy.
pub(crate) fn copied_container_raster_at(n: &Node) -> Option<usize> {
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let effects = &n.appearance.effects;
    // Checked first: this runs for every group and layer drawn.
    if !effects.iter().any(|e| e.visible && e.id == "distort.transform") {
        return None;
    }
    let rows = n.appearance.items.iter().any(follows_row_raster);
    if !rows && !effects.iter().any(crate::raster::on_copies) {
        return None;
    }
    let t = effects.iter().rposition(|e| {
        e.visible && e.id == "distort.transform" && crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), 0).1 > 0
    })?;
    let before = effects.get(..t)?;
    let carried = crate::raster::carried_by_copies(before.iter().filter(|e| !crate::is_pathfinder(&e.id)), rows);
    let later = effects.iter().skip(t + 1).any(|e| e.visible && is_geometry(&e.id));
    // The marks would go around the art of such a fill or stroke before its effects.
    let marks = crate::has_crop_marks(n);
    let excluded = n.extras().mask.as_ref().is_some_and(|m| m.linked)
        || (later && n.extras().shaper.is_some() && crate::group::has_own_paint(n))
        || (marks && n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects())))
        || crate::has_solid(n)
        || crate::has_revolve(n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || effects.iter().any(|e| works_on_art(e) || painted_plugin(e).is_some())
        || n.appearance.items.iter().any(|i| crate::draws(i) && i.effects().iter().any(|e| painted_plugin(e).is_some()))
        || n.projection().is_some();
    (carried && !excluded).then_some(t)
}

/// `outer`, the effects that paint around all the copies of an object, after the color adjustments
/// among `before`, the effects each copy is made with: an adjustment recolors the object once,
/// wherever it is listed, so the copies are left without it.
fn with_adjustments(before: &[Effect], outer: Vec<Effect>) -> Vec<Effect> {
    before.iter().filter(|e| crate::is_adjustment(&e.id)).cloned().chain(outer).collect()
}

/// The params of effect `e` of `list` ([`crate::raster::geometry_params`]) for art `n`, whose
/// reference box `measure` gives; `seed` is the object's. A Transform effect in art that a placement
/// turned or skewed finds its reference point on the box of the art turned back
/// ([`crate::distort::pin_reference`]).
pub(crate) fn params_on(list: &[Effect], e: &Effect, n: &Node, seed: u64, measure: impl FnOnce(&Node) -> Option<Rect>) -> serde_json::Value {
    let mut params = crate::raster::geometry_params(list, e, None, seed);
    crate::distort::pin_reference(&e.id, &mut params, seed, |back| measure(&transformed(n, back)));
    params
}

/// `n` moved by `a` to be measured: its strokes and effects stay as they are.
fn transformed(n: &Node, a: Affine) -> Node {
    let mut n = n.clone();
    n.transform(a, false);
    n
}

/// The most geometry effects listed after a container's copies that [`copied_container_art`] tries
/// one after another when they pass the effect budget together; it leaves out those after them. Each
/// trial runs all those kept so far on every copy.
const MAX_LATER_TRIALS: usize = 8;

/// `piece`, the art that the effects of `n` (a group or layer whose own effects split at `t`,
/// [`copied_container_raster_at`]) before the Transform effect at `t` make of it, with the raster
/// effects among them as its own, copied by that Transform effect: a group with `n`'s id holding
/// the copies, the last copy lowest and the original on top, each copy's own raster effects moved,
/// turned, reflected and scaled with it ([`crate::raster::follow_contents`]), once, whatever Scale
/// Strokes & Effects says. The members' own raster effects in each copy stay as a Transform effect
/// that copies a group leaves them. The geometry effects after `t` then reshape all the copies as
/// one piece, without an effect of whose result the live geometry effects in the copies would make
/// more than the effect budget ([`live_effects_fit`]). The copies stop where [`copy_art`]'s do, each
/// with its raster effects. The art inside `piece` that carries `n`'s id, which is what `n`'s own
/// fills and strokes paint, the copies that an earlier copying Transform effect of `n` made and the
/// art beside the crop marks ([`crate::marks::with_marks`]), has its raster effects moved, turned,
/// reflected and scaled with each copy in the same way ([`follow_carried`]). An SVG filter among the
/// own effects of `piece` or of that art has its user space mapped with each copy ([`map_filters`]).
/// The copies are made about the bounds in `about`, the piece's bounds without crop marks, with the
/// Transform effect's params for the piece ([`params_on`]), and `left` lists the Transform effects
/// left out of the piece
/// ([`crate::Carry::hide_skipped`]); those left out after `t` are added to it. `source` is the group or
/// layer that `piece` was made of, with the effects that made it: `n` after its Pathfinder effects. Returns
/// the art and the raster effects from `t` on, as they ran.
pub(crate) fn copied_container_art(
    doc: Option<&Document>,
    (n, source): (&Node, &Node),
    t: usize,
    piece: Node,
    about: Option<(Rect, serde_json::Value)>,
    left: &mut crate::Carry,
) -> (Node, Vec<Effect>) {
    // The Transform effects from `t` on measure the raster effects before them, listed or stored, as
    // the Transform effects that ran left them.
    let mut ran = n.appearance.effects.clone();
    left.hide_skipped(&mut ran);
    let own = piece.appearance.effects.clone();
    let original = piece.clone();
    let mut art = Node::group(n.id, vec![Arc::new(piece)]);
    let mut max = Budget::EFFECTS.at_least(art_cost(&art));
    // The places of the visible geometry effects after `t`.
    let places: Vec<usize> = ran.iter().enumerate().skip(t + 1).filter(|(_, e)| e.visible && is_geometry(&e.id)).map(|(i, _)| i).collect();
    let later: Vec<&Effect> = places.iter().filter_map(|&i| ran.get(i)).collect();
    if let Some((bounds, params)) = about {
        // The raster effects of the copies then follow the Transform effects after `t`.
        let _later = crate::raster::LaterGroups::enter_listed(&later, n.id.0);
        let (m, copies) = crate::distort::transform_map(bounds, &params, n.id.0);
        let room = copy_room(&art);
        let (made, wrapped) = copy_art(&mut art, m, copies, copy_scaling(crate::distort::TransformOptions::of(&params)), max, &room);
        max = max.at_least(made);
        if wrapped && let Some(children) = art.children_mut() {
            // With the id 0, the effects that made the piece tell what is in it.
            let made_piece = (n.id == NodeId(0)).then_some(source);
            // The original is last, and each copy above it is mapped once more by `m`.
            let step = m.with_translation(craft_geom::Vec2::ZERO);
            let (mut a, mut xf) = (Affine::IDENTITY, Affine::IDENTITY);
            for (k, c) in children.iter_mut().rev().enumerate() {
                // Each copy is the piece in a group of its own: the piece takes its place.
                if let Some([one]) = c.children().map(Vec::as_slice) {
                    *c = one.clone();
                }
                if k > 0 {
                    a *= step;
                    xf *= m;
                    // Scale Strokes & Effects scaled the copy's own effects with it: they follow
                    // its map from their values on the original instead.
                    let copy = Arc::make_mut(c);
                    copy.appearance.effects = own.clone();
                    crate::raster::follow_contents(&mut copy.appearance.effects, a, Affine::IDENTITY, n.id.0);
                    follow_carried(copy, &original, (n.id, made_piece), a);
                    map_filters(copy, &original, (n.id, made_piece), xf);
                }
            }
        }
    }
    let copied = (!later.is_empty()).then(|| art.clone());
    // Run the effects at `places` of `list` on `art`.
    let run = |art: &mut Node, places: &[usize], list: &[Effect]| {
        let fx: Vec<&Effect> = places.iter().filter_map(|&i| list.get(i)).collect();
        // Only art with the id 0 is asked what it is made of.
        let of = if n.id == NodeId(0) { ArtOf::copies(source) } else { ArtOf::MEMBERS };
        reshape_leaves_apart(art, &fx, list, Budget::EFFECTS, (false, false, of), doc)
    };
    let mut carry = run(&mut art, &places, &ran);
    // The fills and strokes of `n` run their geometry effects on what the later effects make of
    // each copy. Past the budget, each later effect is tried on the copies with those before it that
    // fit, all in one run, and the ones that pass the budget are left out. The Transform effects
    // tried after one left out do not measure the raster effects as if it had run.
    if let Some(copied) = copied.filter(|_| !live_effects_fit(&art, max)) {
        crate::note_incomplete_effect();
        art = copied.clone();
        carry = crate::Carry::default();
        let mut kept: Vec<usize> = vec![];
        for (k, &i) in places.iter().enumerate() {
            if k < MAX_LATER_TRIALS {
                kept.push(i);
                let mut tried = copied.clone();
                let took = run(&mut tried, &kept, &ran);
                if live_effects_fit(&tried, max) {
                    (art, carry) = (tried, took);
                    continue;
                }
                kept.pop();
            }
            crate::raster::leave_out(&mut ran, i);
            if let Some(e) = ran.get_mut(i) {
                e.visible = false;
            }
            left.skip(i);
        }
    }
    carry.hide_skipped(&mut ran);
    let effects = crate::raster::without_geometry(ran.get(t..).unwrap_or_default(), n.id.0);
    left.push(carry);
    (art, with_adjustments(n.appearance.effects.get(..t).unwrap_or_default(), effects))
}

/// An object by its id and, for a group or layer with the id 0, that group with the effects that made the
/// art it is looked for in.
type Maker<'a> = (NodeId, Option<&'a Node>);

/// The places of the members of `art` that are art of the object `id` itself and not one of its members:
/// those with its id. The members of `made`, a group or layer with the id 0, can have that id too, so
/// there they are the copies that its Transform effect made, a copy and its crop marks, what its own
/// fills and strokes paint ([`crate::group::is_own_paint_art`]), and its clip group taken apart
/// ([`painted_clip_inner`]).
fn carried_members(art: &Node, (id, made): Maker) -> Vec<usize> {
    let every = made.is_none_or(|made| crate::marks::copy_in_marks(art).is_some() || copied_container_raster_at(made).is_some());
    let inner = if every { None } else { painted_clip_inner_at(art) };
    let carried = |(i, c): &(usize, &Arc<Node>)| c.id == id && (every || inner == Some(*i) || crate::group::is_own_paint_art(c, id));
    art.children().into_iter().flatten().enumerate().filter(carried).map(|(i, _)| i).collect()
}

/// `made` ([`Maker`]) with the effects that made each copy in `art`, when `art` holds the copies of its
/// last copying Transform effect.
fn before_copies(art: &Node, made: Option<&Node>) -> Option<Node> {
    let made = made?;
    let t = copied_container_raster_at(made).filter(|_| crate::marks::copy_in_marks(art).is_none())?;
    let mut before = made.clone();
    before.appearance.effects.truncate(t);
    Some(before)
}

/// Give the members of `copy` that are art of `of` itself ([`carried_members`]: what the own fills and
/// strokes of a group or layer paint, and the copies that an earlier copying Transform effect of it made,
/// [`copied_container_art`]), at every depth below such members, the raster effects of the matching
/// members of `original`, the piece `copy` was made from, and of their fills and strokes, made to follow
/// `a` ([`crate::raster::follow_contents`]). The other effects of the fills and strokes stay as `copy`
/// has them. The members match in order: `copy` has none of the guides of `original`.
fn follow_carried(copy: &mut Node, original: &Node, of: Maker, a: Affine) {
    let places = carried_members(copy, of).into_iter().zip(carried_members(original, of));
    let before = before_copies(original, of.1);
    let (id, inside) = (of.0, before.as_ref().or(of.1));
    let (Some(ch), Some(was)) = (copy.children_mut(), original.children()) else { return };
    for (at, was_at) in places {
        let (Some(c), Some(w)) = (ch.get_mut(at), was.get(was_at)) else { continue };
        let c = Arc::make_mut(c);
        c.appearance.effects = w.appearance.effects.clone();
        crate::raster::follow_contents(&mut c.appearance.effects, a, Affine::IDENTITY, id.0);
        for (item, was) in c.appearance.items.iter_mut().zip(&w.appearance.items) {
            let mut followed = was.effects().to_vec();
            crate::raster::follow_contents(&mut followed, a, Affine::IDENTITY, id.0);
            for (e, f) in item.effects_mut().iter_mut().zip(followed).filter(|(_, f)| crate::raster::follows(&f.id)) {
                *e = f;
            }
        }
        follow_carried(c, w, (id, inside), a);
    }
}

/// Give `copy`, which a copying Transform effect made from `original` by `xf`, the SVG filters that
/// `original` carries as its own effects, their user spaces mapped by `xf`
/// ([`crate::svg_filter::map_user_space`]), and the same to the members of `copy` that are art of `of`
/// itself ([`carried_members`]: the copies that an earlier copying Transform effect made), at every depth
/// below such members. The members match in order, as in [`follow_carried`]. The filters start from their
/// values on `original`, so Scale Strokes & Effects does not scale them a second time.
fn map_filters(copy: &mut Node, original: &Node, of: Maker, xf: Affine) {
    map_own_filters(copy, original, xf);
    let places = carried_members(copy, of).into_iter().zip(carried_members(original, of));
    let before = before_copies(original, of.1);
    let inside = (of.0, before.as_ref().or(of.1));
    let (Some(ch), Some(was)) = (copy.children_mut(), original.children()) else { return };
    for (at, was_at) in places {
        if let (Some(c), Some(w)) = (ch.get_mut(at), was.get(was_at)) {
            map_filters(Arc::make_mut(c), w, inside, xf);
        }
    }
}

/// Give `copy` the SVG filters among the own effects of `original`, their user spaces mapped by `xf`
/// ([`crate::svg_filter::map_user_space`]).
fn map_own_filters(copy: &mut Node, original: &Node, xf: Affine) {
    let is_filter = |e: &Effect| e.id == crate::SVG_FILTER;
    if original.appearance.effects.iter().any(is_filter) {
        for (e, was) in copy.appearance.effects.iter_mut().zip(&original.appearance.effects).filter(|(e, was)| is_filter(e) && is_filter(was)) {
            *e = was.clone();
            crate::svg_filter::map_user_space(e, xf);
        }
    }
}

/// Is `e` a visible live-effect plug-in whose manifest declares `paintOutput`: its id's plug-in id,
/// else `None`.
pub(crate) fn painted_plugin(e: &Effect) -> Option<&str> {
    let id = vectorcraft_plugins::effect::plugin_id(&e.id).filter(|_| e.visible)?;
    vectorcraft_plugins::effect::paints_output(id).then_some(id)
}

/// Is `e` a visible Outline Stroke, Scribble or Convert to Shape with `onArt` on? As one of an
/// object's effects it works on what the object's fills and strokes draw instead of on its path
/// ([`art_pieces`], [`art_shape`]).
pub(crate) fn works_on_art(e: &Effect) -> bool {
    e.visible && crate::takes_on_art(&e.id) && e.params.get("onArt").and_then(serde_json::Value::as_bool) == Some(true)
}

/// Is `n` a path or compound path with a live-effect plug-in that paints what it returns
/// ([`painted_plugin`]), its own or on a fill or stroke that paints, or with an effect of its own that
/// [`works_on_art`]? Each piece the effect returns is then an object of its own with its own paints
/// ([`paint_leaf`], [`art_leaf`], [`transform_item_leaf`]).
pub fn has_painted_effects(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }) && painting_plugin_draws(n)
}

/// [`has_painted_effects`] for the plug-ins on the strokes of `n` alone.
pub fn has_painted_stroke_effect(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. })
        && n.appearance.items.iter().any(|i| !i.is_fill() && crate::paints(i) && paints_pieces(i.effects()))
}

/// Does `n` have a live-effect plug-in that paints what it returns ([`painted_plugin`]), its own or
/// on a fill or stroke that paints, or an effect of its own that [`works_on_art`]? One on a hidden
/// fill or stroke draws nothing.
fn painting_plugin_draws(n: &Node) -> bool {
    n.appearance.effects.iter().any(works_on_art)
        || paints_pieces(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| crate::draws(i) && paints_pieces(i.effects()))
}

/// Does the effect list `fx` have a live-effect plug-in that paints what it returns ([`painted_plugin`])?
pub(crate) fn paints_pieces(fx: &[Effect]) -> bool {
    fx.iter().any(|e| painted_plugin(e).is_some())
}

/// Is `n` type without inline graphics that has a fill or stroke of its own that draws and has a
/// visible geometry effect, an image with a fill or stroke of its own that paints a shape
/// ([`image_rows`]), or a symbol instance whose active fill or stroke has a visible geometry effect
/// ([`active_fill`], [`active_stroke`])? On type, such an effect reshapes the whole outline that its
/// fill or stroke paints ([`outline_text`]). On a symbol
/// instance, it reshapes the fills or strokes of the art it places ([`add_instance_row_effects`]).
pub fn has_item_geometry(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(t) => {
            t.runs.iter().all(|r| r.inline.is_none()) && n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()))
        }
        NodeKind::Image(_) => n.appearance.items.iter().any(shapes_image),
        NodeKind::SymbolInstance { .. } => {
            active_fill(n).is_some_and(|f| crate::has_geometry(&f.effects)) || active_stroke(n).is_some_and(|s| crate::has_geometry(&s.effects))
        }
        _ => false,
    }
}

/// The fill of symbol instance `n` whose effects its art takes: its topmost fill, the one that
/// stains the art, when it is visible and its opacity is above 0. A lower fill's effects do not
/// reach the art.
fn active_fill(n: &Node) -> Option<&vectorcraft_doc::FillLayer> {
    n.appearance.fill().filter(|f| f.visible && f.opacity > 0.0)
}

/// The stroke of symbol instance `n` whose effects its art takes: its topmost stroke, when it is
/// visible and its opacity is above 0.
fn active_stroke(n: &Node) -> Option<&vectorcraft_doc::StrokeLayer> {
    n.appearance.stroke().filter(|s| s.visible && s.opacity > 0.0)
}

/// Is `n` a symbol instance whose active fill or stroke has a visible raster effect (a shadow, glow,
/// blur, feather or other painted effect, [`crate::is_raster`])? Its art takes that effect on each
/// fill or stroke in it that paints ([`add_instance_row_effects`]), and draws it there.
pub fn has_instance_row_raster(n: &Node) -> bool {
    let raster = |fx: &[Effect]| fx.iter().any(|e| e.visible && crate::is_raster(&e.id));
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        && (active_fill(n).is_some_and(|f| raster(&f.effects)) || active_stroke(n).is_some_and(|s| raster(&s.effects)))
}

/// Is `n` type that has a fill or stroke of its own that draws ([`crate::draws`]) and has a visible
/// raster effect (a shadow, glow, blur, feather or other painted effect, [`crate::is_raster`])? Its art
/// carries that fill or stroke, with its effects, on one path of the type's whole outline
/// ([`outline_text`]), below or above the characters, so the effect is drawn as on a path.
pub fn has_type_row_raster(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_))
        && n.appearance.items.iter().any(|i| crate::draws(i) && i.effects().iter().any(|e| e.visible && crate::is_raster(&e.id)))
}

/// The visible geometry and raster effects in `fx`, in order: those a symbol instance's active fill
/// or stroke passes on to its art.
fn row_effects_of(fx: &[Effect]) -> Vec<Effect> {
    fx.iter().filter(|e| is_visible_row_effect(e)).cloned().collect()
}

fn is_visible_row_effect(e: &Effect) -> bool {
    e.visible && (is_geometry(&e.id) || crate::is_raster(&e.id))
}

/// Effects an instance passes on to its artwork's fills and strokes, including outlined type,
/// and the images around the instance that those effects count.
#[derive(Default)]
pub struct InstanceRowEffects {
    symbol: Option<String>,
    fill: Vec<Effect>,
    stroke: Vec<Effect>,
    around: Option<Box<ImageMarks>>,
}

impl InstanceRowEffects {
    /// Add the inherited effects to a piece of art produced during outlining. Without `doc`, no
    /// symbol instance in it takes them.
    pub fn apply_to_art(&self, doc: Option<&Document>, art: &mut Node) {
        apply_rows(art, self, RowTransfer::new(doc, true));
    }
}

thread_local! {
    /// The effects that the type outlined now takes on its characters ([`TypeRows`]).
    static TYPE_ROWS: RefCell<Option<Rc<InstanceRowEffects>>> = const { RefCell::new(None) };
}

/// Until it is dropped, [`TYPE_ROWS`] holds other effects than the ones kept here.
struct TypeRows(Option<Rc<InstanceRowEffects>>);

impl TypeRows {
    /// Give `rows` to the characters, the painted frame and the inline graphics of type that
    /// [`outlined_art`] outlines.
    fn enter(rows: InstanceRowEffects) -> Self {
        Self(TYPE_ROWS.replace(Some(Rc::new(rows))))
    }

    fn suspend() -> Self {
        Self(TYPE_ROWS.take())
    }

    /// The effects in force before this.
    fn effects(&self) -> Rc<InstanceRowEffects> {
        self.0.clone().unwrap_or_default()
    }
}

impl Drop for TypeRows {
    fn drop(&mut self) {
        TYPE_ROWS.set(self.0.take());
    }
}

/// Outline the type in `art`, the art of a symbol instance whose fill and stroke effects `rows` are on
/// the fills and strokes of the objects in it. The characters of that type take these effects as they
/// are outlined, before the type's own geometry effects run. Type that clips takes none, painted or not.
pub(crate) fn outline_type_with_rows(doc: Option<&Document>, art: &mut Node, rows: InstanceRowEffects) {
    let _rows = TypeRows::enter(rows);
    outline_nested_text(doc, art, false);
}

type ReserveArtwork<'a> = &'a dyn Fn(usize) -> bool;
/// Outline at the drawing level relative to the placement root, with the number of those
/// ancestor levels added by slicing and whether the node supplies a clip region.
type PrintOutliner<'a> = &'a dyn Fn(&Node, usize, usize, bool) -> Option<Node>;

/// Row-effect transfers that share symbol reachability across print placements.
pub struct InstanceEffectTransfer<'a> {
    symbols: &'a SymbolBoxes<'a>,
    recursive: RefCell<HashMap<String, HashMap<String, bool>>>,
    /// How many objects print may still make, when the caller tells ([`Self::with_allowance`]).
    left: Option<&'a Cell<usize>>,
}

impl<'a> InstanceEffectTransfer<'a> {
    pub fn new(symbols: &'a SymbolBoxes<'a>) -> Self {
        Self { symbols, recursive: RefCell::new(HashMap::new()), left: None }
    }

    /// With `left`, how many objects print may still make: what the `reserve` given to a transfer takes
    /// from. Effects then stop making copies that print cannot take, before the copies are charged.
    pub fn with_allowance(self, left: &'a Cell<usize>) -> Self {
        Self { left: Some(left), ..self }
    }

    /// Transfer an instance's active effects using the print artwork budget.
    pub fn transfer_instance(
        &self,
        n: &Node,
        art: &mut Node,
        reserve: ReserveArtwork<'_>,
        outline: PrintOutliner<'_>,
        clip_groups: &HashSet<*const Node>,
    ) -> Option<InstanceRowEffects> {
        let mut transfer = self.print_transfer(reserve, outline);
        transfer.clip_groups = Some(clip_groups);
        let transfer = transfer.enter(art);
        add_instance_rows(n, art, transfer)
    }

    /// Transfer the containing instance's effects to its outlined inline artwork.
    pub fn transfer_inline(&self, rows: &InstanceRowEffects, art: &mut Node, reserve: ReserveArtwork<'_>, outline: PrintOutliner<'_>) -> bool {
        apply_rows(art, rows, self.print_transfer(reserve, outline))
    }

    fn print_transfer<'b>(&'b self, reserve: ReserveArtwork<'b>, outline: PrintOutliner<'b>) -> RowTransfer<'b> {
        RowTransfer { print: Some((self, reserve, outline)), ..RowTransfer::new(Some(self.symbols.document()), true) }
    }

    fn places_symbol(&self, from: &str, to: &str, reserve: ReserveArtwork<'_>) -> Option<bool> {
        if let Some(&recursive) = self.recursive.borrow().get(from).and_then(|targets| targets.get(to)) {
            return Some(recursive);
        }
        let recursive = self.scan_dependencies(from, to, reserve)?;
        self.recursive.borrow_mut().entry(from.to_string()).or_default().insert(to.to_string(), recursive);
        Some(recursive)
    }

    fn scan_dependencies(&self, from: &str, to: &str, reserve: ReserveArtwork<'_>) -> Option<bool> {
        use std::ops::ControlFlow::{Break, Continue};

        let mut pending = vec![from];
        let mut seen = HashSet::new();
        while let Some(name) = pending.pop() {
            if !reserve(0) {
                return None;
            }
            if !seen.insert(name) {
                continue;
            }
            let Some(definition) = self.symbols.symbol(name) else { continue };
            if let Break(result) = definition.art.try_walk(&mut |node| {
                if !reserve(0) {
                    return Break(None);
                }
                if let NodeKind::SymbolInstance { symbol, .. } = &node.kind {
                    if symbol == to {
                        return Break(Some(true));
                    }
                    pending.push(symbol);
                }
                Continue(())
            }) {
                return result;
            }
        }
        Some(false)
    }
}

/// `art`, the art symbol instance `n` places, with the visible geometry and raster effects of
/// `n`'s active fill added after the effects of every fill in it that paints, and those of its
/// active stroke after the effects of every stroke in it that paints ([`active_fill`],
/// [`active_stroke`]): a Drop Shadow on the instance's fill shadows each filled shape in the art. A
/// stroke of no weight takes them too when it draws with them ([`takes_row_effects`]).
/// Each fill or stroke keeps its paint, and the others keep their shapes. Live objects in it that are
/// reached are evaluated first (with the symbols of `doc`), so the effects reshape what they draw.
/// A live object that exceeds the generation budget stays live without the instance's row effects.
/// Clip groups' clipping paths, guides and the art of opacity masks keep their shapes. A symbol
/// instance in the art takes the effects on its own active fill or stroke, or on a new fill or
/// stroke without paint when it has none, and passes them on to its own art in turn; an instance
/// of a symbol whose art (in `doc`) holds an instance of `n`'s symbol, at any depth, keeps its
/// appearance, so the effects never pass round a symbol that holds itself. Without `doc`, no
/// instance in the art takes them.
pub fn add_instance_row_effects(doc: Option<&Document>, n: &Node, art: &mut Node) -> InstanceRowEffects {
    add_instance_rows(n, art, RowTransfer::new(doc, true)).unwrap_or_default()
}

/// [`add_instance_row_effects`] for Direct Selection's parts of a symbol instance's art: live
/// objects (blends, envelopes, repeats) are left as they are, without the effects, so that every
/// object keeps its place in the art and the child indices that pick a part still lead to it.
pub fn add_instance_row_effects_to_parts(doc: Option<&Document>, n: &Node, art: &mut Node) {
    add_instance_rows(n, art, RowTransfer::new(doc, false));
}

#[derive(Clone, Copy)]
struct RowTransfer<'a> {
    doc: Option<&'a Document>,
    live: bool,
    print: Option<(&'a InstanceEffectTransfer<'a>, ReserveArtwork<'a>, PrintOutliner<'a>)>,
    level: usize,
    slice_levels: usize,
    clip_groups: Option<&'a HashSet<*const Node>>,
}

impl<'a> RowTransfer<'a> {
    fn new(doc: Option<&'a Document>, live: bool) -> Self {
        Self { doc, live, print: None, level: 0, slice_levels: 0, clip_groups: None }
    }

    fn enter(mut self, n: &Node) -> Self {
        if self.clip_groups.is_some_and(|groups| groups.contains(&std::ptr::from_ref(n))) {
            // The enclosing group and its cell group each add a drawing level.
            self.slice_levels += 2;
        }
        self
    }

    /// The most work that the effects of `n` take in print to make art that fits
    /// ([`effect_work_room`]), with `held` of its objects charged already. `None` without an allowance.
    fn work_room(self, n: &Node, held: usize) -> Option<usize> {
        let left = self.print.and_then(|(cache, ..)| cache.left)?;
        Some(effect_work_room(self.doc, n, left.get().saturating_add(held)))
    }

    /// What `make` makes, refused while it is made once it takes more than `room` ([`Self::work_room`]).
    /// The caller charges what `make` adds. `None` when print refuses it.
    fn within_room<T>(self, room: Option<usize>, make: impl FnOnce() -> T) -> Option<T> {
        let Some(room) = room else { return Some(make()) };
        let made = vectorcraft_doc::live::within_placement_room(room, make);
        if made.is_none()
            && let Some((_, reserve, _)) = self.print
        {
            // Print reports art that a limit leaves out as past its own limit.
            reserve(usize::MAX);
        }
        made
    }
}

/// [`add_instance_row_effects`], evaluating live objects in the art only with `live`.
fn add_instance_rows(n: &Node, art: &mut Node, transfer: RowTransfer<'_>) -> Option<InstanceRowEffects> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return Some(InstanceRowEffects::default()) };
    let fill = active_fill(n).map_or(vec![], |f| row_effects_of(&f.effects));
    let stroke = active_stroke(n).map_or(vec![], |s| row_effects_of(&s.effects));
    if fill.is_empty() && stroke.is_empty() {
        return Some(InstanceRowEffects::default());
    }
    let around = n.extras().image_marks.as_ref().filter(|marks| marks.images > 0).cloned();
    let rows = InstanceRowEffects { symbol: Some(symbol.clone()), fill, stroke, around };
    apply_rows(art, &rows, transfer).then_some(rows)
}

/// Applies the instance's row effects. On the canvas, the live objects in its art share one limit on generated objects.
fn apply_rows(art: &mut Node, rows: &InstanceRowEffects, transfer: RowTransfer<'_>) -> bool {
    let Some(symbol) = rows.symbol.as_deref() else { return true };
    let live = transfer.print.is_none() && transfer.live && vectorcraft_doc::live::subtree_has_live(art);
    sharing_generation(live, || add_row_effects(symbol, art, rows, transfer))
}

/// Whether any type that shapes the region clipping path `n` clips to has a nonempty outline, the
/// source type of its live members included. `None` if the outliner declines type needed for the check.
fn type_reveals_clip(n: &Node, outline: &dyn Fn(&Node) -> Option<Node>) -> Option<bool> {
    if matches!(n.kind, NodeKind::Text(_)) {
        let mut reveals = false;
        outline(n)?.walk(&mut |piece| {
            reveals |= match &piece.kind {
                NodeKind::Group { .. } => false,
                NodeKind::Path { path, .. } => !path.is_empty(),
                _ => true,
            };
        });
        return Some(reveals);
    }
    if vectorcraft_doc::live::is_live(n) {
        for source in n.children().into_iter().flatten() {
            if type_reveals_clip(source, outline)? {
                return Some(true);
            }
        }
        return Some(false);
    }
    for (_, member) in crate::clip::clip_members(n) {
        if type_reveals_clip(member, outline)? {
            return Some(true);
        }
    }
    Some(false)
}

/// `n`, a live object in an instance's art, evaluated so that the instance's fill and stroke effects
/// reach what it draws: the canvas outlines the type in it, and print does through its outliner.
/// Both mark the filled paths that were character strokes, or strokes an envelope with Distort
/// Appearance outlined, so the stroke effects reach those. `None` when print refuses it.
fn evaluate_row_art(n: &Node, transfer: RowTransfer<'_>) -> Option<Node> {
    let _total = live_total(n);
    let Some((_, reserve, outline)) = transfer.print else {
        let _marked = MarkedStrokes::enter();
        let mut art = evaluated(transfer.doc, n);
        outline_nested_text(transfer.doc, &mut art, false);
        return Some(art);
    };
    let refused = Cell::new(false);
    let charge = |nodes| {
        let accepted = !refused.get() && reserve(nodes);
        refused.set(!accepted);
        accepted
    };
    let live_member = |node: &Node, level: usize| {
        let print = transfer.print.map(|(cache, _, outline)| (cache, &charge as ReserveArtwork<'_>, outline));
        row_member_art(node, RowTransfer { print, level: transfer.level + level, ..transfer })
    };
    // The print outliner projects what it outlines, but not the live art it leaves in a symbol
    // instance. Type and instances go to it flat, and the envelope draws all of their art on the plane.
    // The attachment stays, since it hides type's own frame.
    let outline = |node: &Node, level, clipping| {
        let flat = unprojected(node);
        outline(flat.as_ref().unwrap_or(node), transfer.level + level, transfer.slice_levels, clipping)
    };
    // The envelope charges what the split returns, so the split charges only the outlines it checks.
    // It leaves out the contents of a glyph clip that reveals nothing. Other clipping type stays
    // type, so its effects reshape the bent region and the bent paint alike.
    let separate_type_clip = |node: &Node| {
        let first = node.clipping_path()?;
        if type_reveals_clip(first, &|t| outline(t, 0, true))? || first.clip_shapes(None).iter().any(|(path, _)| !path.elements().is_empty()) {
            return separate_clipping_text_paint(node, true);
        }
        let paint = first.clip_paint();
        // Without a region, a group of clipping pieces draws only its Crop Marks over the art.
        let stroke = if matches!(first.kind, NodeKind::Group { .. }) { first.clip_crop_marks() } else { paint.stroke };
        Some(without_clip_region(node.clone(), paint.background.map(Arc::new), stroke.map(Arc::new)))
    };
    // Tiles are copies of the swatch's art, charged before they are made, as placed symbols are. The
    // tiles of a fill are marked, so that they take the instance's effects as one fill. Art whose
    // shapes something else takes keeps its pattern fills.
    let tiles = |name: &str, xf: Affine, region: Rect, art: TileArt| {
        if PathShapes::on() {
            return None;
        }
        crate::live::warp_tiles(transfer.doc, name, xf, region, art, charge)
    };
    // Distort Appearance bakes strokes and geometry effects as ordinary evaluation does. The
    // envelope charges each baked or separated node before it maps it.
    let _marked = MarkedStrokes::enter();
    let art = crate::live::with_distort_hooks(transfer.doc, Some(&charge), |h| {
        let hooks = Hooks {
            live_member: Some(&live_member),
            enter_member: Some(&enter_member),
            outline_at_depth: Some(DepthOutliner::new(&outline)),
            separate_clip: Some(&separate_type_clip),
            pattern: Some(&tiles),
            mark_pattern_tiles: true,
            symbols: transfer.doc,
            reserve: Some(&charge),
            ..h
        };
        vectorcraft_doc::live::expand_deep_hooks(n, hooks)
    });
    (!refused.get()).then_some(art)
}

/// [`live_member_art`] for print, with `n`, a live object inside the art being evaluated, evaluated
/// as [`evaluate_row_art`] does, which charges what it makes. The type that the effects reshape is
/// outlined first ([`outline_printed_type`]). What the effects add is charged once they are applied.
/// The outlines of type mark the filled paths that were character strokes, so the instance's stroke
/// effects reach them, and type that stays type is left for print to outline. A refusal gives an empty
/// group.
fn row_member_art(n: &Node, transfer: RowTransfer<'_>) -> Option<Node> {
    let (_, reserve, _) = transfer.print?;
    if !n.appearance.effects.iter().any(|e| e.visible) {
        return None;
    }
    Some(printed_own_effects(n, transfer, reserve).unwrap_or_else(|| Node::group(n.id, vec![])))
}

/// The art that live object `n` draws in print with its own effects ([`row_member_art`]), charged to
/// `reserve`. `None` when print refuses it.
fn printed_own_effects(n: &Node, transfer: RowTransfer<'_>, reserve: ReserveArtwork<'_>) -> Option<Node> {
    let _total = live_total(n);
    let later = later_effects_of(n);
    // A 3D effect builds the letters alone.
    let _marked_frames = builds_solid(n).then(MarkedFramesLeftOut::enter);
    let mut evaluated = evaluate_row_art(n, transfer)?;
    let _marked = MarkedStrokes::enter();
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    if outlines_own_type(n) && !outline_printed_type(&mut evaluated, transfer, MarkedFrames::Members) {
        return None;
    }
    drop(later);
    let within = (&SymbolNodes::default(), &[] as &[String], Some(reserve));
    let nodes = evaluated.count_with_masks();
    let room = transfer.work_room(n, nodes);
    let made = transfer.within_room(room, || art_with_own_effects(transfer.doc, transfer.doc, n, Some(&evaluated), &outline_text, within))?;
    let Some(art) = made else { return reserve(0).then_some(evaluated) };
    reserve(art.count_with_masks().saturating_sub(nodes)).then_some(art)
}

/// Do the effects of live object `n` reshape its art, so that the type in the art becomes outlines
/// ([`art_with_own_effects`])?
fn outlines_own_type(n: &Node) -> bool {
    builds_solid(n) || (needs_outline(n) && !geometry_effects(n).is_empty()) || matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
}

/// Replace the type in `n`, the evaluated art of a live object at the drawing level of `transfer`, by
/// the outlines that print's outliner makes of it. The outliner checks the drawing depth and charges the
/// outlines and the inline graphics before it makes them. The paint of clipping type, or of a clipping
/// path's pieces that hold type ([`Node::clips_as_type`]), is outlined apart from its region
/// ([`try_separate_type_clip_reserving`]). Clipping type that paints nothing stays for
/// [`outline_nested_text`], as its region holds no inline graphics. The type frames that only Crop
/// Marks draw become art as `frames` says for `n`, by the rule of the canvas
/// ([`MarkedFrames::in_members_of`]). Returns `false` when print refuses the art.
fn outline_printed_type(n: &mut Node, transfer: RowTransfer<'_>, frames: MarkedFrames) -> bool {
    let Some((_, reserve, _)) = transfer.print else { return true };
    if !reserve(0) {
        return false;
    }
    // Hidden contours still shape a compound path.
    if matches!(n.kind, NodeKind::Compound { .. }) {
        return true;
    }
    frames.unmark_empty_clip(n);
    let (frames, _left_out) = frames.in_members_of(n, false);
    let member = RowTransfer { level: transfer.level + 1, ..transfer };
    if let Some(clip) = n.clipping_path().filter(|c| c.visible && c.clips_as_type() && crate::clip::clip_paints(c)).map(|c| c.id) {
        let charge = |nodes| reserve(nodes).then_some(()).ok_or(());
        let outline = |c: &mut Arc<Node>| {
            // The painted parts are art, without the mark of a clipping path.
            if c.id == clip && c.is_clipping_path() {
                Arc::make_mut(c).set_clipping_path(false);
            }
            outline_printed_member(c, member, frames).then_some(()).ok_or(())
        };
        let Ok(separated) = try_separate_type_clip_reserving(n, charge, outline) else { return false };
        if let Some(mut separated) = separated {
            if !reserve(carry_marks_without_region(n, &mut separated, frames)) {
                return false;
            }
            *n = separated;
            if !n.clips() {
                drop_clip_group_pathfinder(n);
            }
        }
        return true;
    }
    let clip = n.clipping_path_index();
    n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| clip != Some(*i)).all(|(_, c)| outline_printed_member(c, member, frames))
}

/// [`outline_printed_type`] for `c`, a member of the art at the drawing level of `transfer`. Type becomes
/// the art that [`printed_type_art`] makes, so its own effects run before those of the live object.
/// Symbol instances inside inline graphics become their placed art. Hidden members keep their
/// geometry. Artwork past the drawing depth becomes an empty group.
fn outline_printed_member(c: &mut Arc<Node>, transfer: RowTransfer<'_>, frames: MarkedFrames) -> bool {
    let Some((_, reserve, outline)) = transfer.print else { return true };
    if !c.visible {
        return outline_hidden_type(c, transfer, frames);
    }
    if !matches!(c.kind, NodeKind::Text(_)) {
        if matches!(c.kind, NodeKind::SymbolInstance { .. }) && inline_graphics_held() > 0 {
            let Some(mut art) = outline(c, transfer.level, transfer.slice_levels, false) else {
                *c = Arc::new(Node::group(c.id, vec![]));
                return reserve(0);
            };
            if !outline_live_inline_art(&mut art, transfer) {
                return false;
            }
            *c = Arc::new(art);
            return true;
        }
        if c.children().is_none() {
            return true;
        }
        let _later = later_effects_of(c);
        return outline_printed_type(Arc::make_mut(c), transfer, frames);
    }
    let mut art = match printed_type_art(c, transfer, frames) {
        PrintedType::Art(art) => Arc::unwrap_or_clone(art),
        PrintedType::TooDeep => {
            *c = Arc::new(Node::group(c.id, vec![]));
            return reserve(0);
        }
        PrintedType::Stays => return reserve(0),
        PrintedType::Refused => return false,
    };
    art.take_shape_mode(c);
    {
        // The art of an object in an Intertwine group is raised where the object is.
        let mut extras = art.extras_mut();
        (extras.intertwine, extras.intertwine_tiers) = (c.extras().intertwine.clone(), c.extras().intertwine_tiers.clone());
    }
    *c = Arc::new(art);
    true
}

/// What print makes of type in the art of a live object ([`printed_type_art`]).
enum PrintedType {
    /// Its art, charged.
    Art(Arc<Node>),
    /// Print draws nothing of it, as it is past the drawing depth.
    TooDeep,
    /// It has no art of its own and stays type.
    Stays,
    /// Print refuses it.
    Refused,
}

/// The art that type `c` draws in print with its own effects, and the frame of it that only Crop Marks
/// draw as `frames` says ([`framed_type_art`]). The characters are print's outlines
/// ([`printed_characters_art`]).
fn printed_type_art(c: &Node, transfer: RowTransfer<'_>, frames: MarkedFrames) -> PrintedType {
    let Some((_, reserve, _)) = transfer.print else { return PrintedType::Stays };
    let Some(mut group) = framed_type_group(transfer.doc, c, frames) else { return printed_characters_art(c, transfer) };
    let mut charged = 0;
    if let Some(text) = group.children_mut().and_then(|pieces| pieces.get_mut(1)) {
        // The effects of the type are on the group.
        let _later = later_effects_of(c);
        match printed_characters_art(text, transfer) {
            PrintedType::Art(mut art) => {
                Arc::make_mut(&mut art).take_shape_mode(text);
                *text = art;
                charged = text.count_with_masks();
            }
            PrintedType::Stays => {}
            left_out => return left_out,
        }
    }
    // The type's opacity mask was charged with the type.
    let held = c.count_with_masks().saturating_sub(1).saturating_add(charged);
    let room = transfer.work_room(&group, held);
    let Some(art) = transfer.within_room(room, || framed_group_art(transfer.doc, group, frames)) else { return PrintedType::Refused };
    let growth = art.count_with_masks().saturating_sub(held);
    if reserve(growth) { PrintedType::Art(Arc::new(art)) } else { PrintedType::Refused }
}

/// The art that [`as_art`] makes of print's outlines of type `c`.
fn printed_characters_art(c: &Node, transfer: RowTransfer<'_>) -> PrintedType {
    let Some((_, reserve, outline)) = transfer.print else { return PrintedType::Stays };
    let NodeKind::Text(t) = &c.kind else { return PrintedType::Stays };
    let has_graphics = t.runs.iter().any(|r| r.inline.is_some());
    // as_art gives the outlines the type's effects, opacity mask and perspective.
    let mut plain = unprojected(c).unwrap_or_else(|| Node::clone(c));
    plain.appearance.effects.clear();
    plain.extras_mut().mask = None;
    let Some(mut outlines) = outline(&plain, transfer.level, transfer.slice_levels, false) else { return PrintedType::TooDeep };
    if has_graphics {
        let _later = later_effects_of(c);
        let _frame = InlineFrame::enter();
        if !printed_graphics_as_drawn(&mut outlines, c.id, transfer) {
            return PrintedType::Refused;
        }
    }
    // The type's opacity mask was charged with the type.
    let held = c.count_with_masks().saturating_sub(1).saturating_add(outlines.count_with_masks());
    let room = transfer.work_room(c, held);
    let Some(made) = transfer.within_room(room, || as_art(transfer.doc, c, Some(&outlines))) else { return PrintedType::Refused };
    let Some(art) = made else { return PrintedType::Stays };
    let growth = art.count_with_masks().saturating_sub(held);
    if reserve(growth) { PrintedType::Art(Arc::new(art)) } else { PrintedType::Refused }
}

/// Keep hidden geometry for effect bounds, that of the type frames that only Crop Marks draw as `frames`
/// says too. Outline type without placing its inline graphics.
fn outline_hidden_type(c: &mut Arc<Node>, transfer: RowTransfer<'_>, frames: MarkedFrames) -> bool {
    let (doc, Some((_, reserve, _))) = (transfer.doc, transfer.print) else { return true };
    match c.kind {
        NodeKind::Text(_) => {
            // The symbols of the inline graphics are not placed, so the room does not count them.
            let room = RowTransfer { doc: None, ..transfer }.work_room(c, c.count_with_masks());
            let outlined = || framed_hidden_type(doc, c, frames).or_else(|| as_art(doc, c, outline_text(c).as_ref()));
            let Some(made) = transfer.within_room(room, outlined) else { return false };
            let Some(mut art) = made else { return reserve(0) };
            art.take_shape_mode(c);
            {
                let mut extras = art.extras_mut();
                (extras.intertwine, extras.intertwine_tiers) = (c.extras().intertwine.clone(), c.extras().intertwine_tiers.clone());
            }
            // The type and its opacity mask were already charged.
            let growth = art.count_with_masks().saturating_sub(c.count_with_masks());
            *c = Arc::new(art);
            reserve(growth)
        }
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            let clip = c.clipping_path_index();
            let (frames, _left_out) = frames.in_members_of(c, false);
            let members = Arc::make_mut(c).children_mut().into_iter().flatten().enumerate();
            members.filter(|(i, _)| clip != Some(*i)).all(|(_, child)| outline_hidden_type(child, transfer, frames))
        }
        _ => true,
    }
}

/// [`framed_type_art`] of hidden type `n`, whose characters are outlined without its inline graphics.
fn framed_hidden_type(doc: Option<&Document>, n: &Node, frames: MarkedFrames) -> Option<Node> {
    let mut group = framed_type_group(doc, n, frames)?;
    if let Some(text) = group.children_mut().and_then(|pieces| pieces.get_mut(1))
        && let Some(mut art) = as_art(doc, text, outline_text(text).as_ref())
    {
        art.take_shape_mode(text);
        *text = Arc::new(art);
    }
    Some(framed_group_art(doc, group, frames))
}

/// Evaluate live art at the inline depth where it draws, then outline the type in the evaluated art and
/// draw the instances in perspective on their planes ([`draw_printed_flat_art`]).
fn outline_live_inline_art(art: &mut Node, transfer: RowTransfer<'_>) -> bool {
    if holds_drawn_live(art) {
        if !outline_nested_printed_graphics(art, transfer) {
            return false;
        }
        let Some(evaluated) = evaluate_row_art(art, transfer) else { return false };
        *art = evaluated;
        if !outline_printed_type(art, transfer, MarkedFrames::Members) {
            return false;
        }
    }
    draw_printed_flat_art(art, transfer)
}

/// [`draw_flat_art`] for `art`, in which print's outliner leaves the art of instances in perspective
/// flat. Charges what drawing it adds. Returns `false` when print refuses it or a limit leaves art out.
fn draw_printed_flat_art(art: &mut Node, transfer: RowTransfer<'_>) -> bool {
    let Some((_, reserve, _)) = transfer.print else { return true };
    let mut flat = false;
    art.walk(&mut |c| flat |= c.extras().flat_of.is_some());
    if !flat {
        return reserve(0);
    }
    let (nodes, refusals) = (art.count_with_masks(), vectorcraft_doc::live::generation_refusals());
    let room = transfer.work_room(art, nodes).map(|room| room.saturating_add(typed_room_on_planes(transfer.doc, art)));
    if transfer.within_room(room, || draw_flat_art(transfer.doc, art, &SymbolNodes::default())).is_none() {
        return false;
    }
    if vectorcraft_doc::live::generation_refusals() != refusals {
        // Print reports art that a limit leaves out as past its own limit.
        return reserve(usize::MAX);
    }
    reserve(art.count_with_masks().saturating_sub(nodes))
}

/// Process nested inline graphics from the inside out while holding the frames of their enclosing type.
fn outline_nested_printed_graphics(art: &mut Node, transfer: RowTransfer<'_>) -> bool {
    if matches!(art.kind, NodeKind::Compound { .. }) {
        return true;
    }
    let outlined_type = matches!(art.kind, NodeKind::Group { .. }) && art.extras().type_outlines;
    let _frame = if outlined_type { InlineFrame::enter() } else { None };
    let member = RowTransfer { level: transfer.level + 1, ..transfer };
    for c in art.children_mut().into_iter().flatten().filter(|c| c.visible && holds_drawn_live(c)) {
        if !outline_nested_printed_graphics(Arc::make_mut(c), member) {
            return false;
        }
    }
    let id = art.id;
    !outlined_type || printed_graphics_as_drawn(art, id, transfer)
}

/// Give each inline graphic in `art`, print's outlines of type `id` at the drawing level of `transfer`,
/// as the group that [`placed_inline`] makes: the live objects in it evaluated, the type in them outlined
/// and the geometry effects of its members applied. Print keeps the ids of the graphics' own art, and the
/// pieces of the type have its id. Returns `false` when print refuses the art.
fn printed_graphics_as_drawn(art: &mut Node, id: NodeId, transfer: RowTransfer<'_>) -> bool {
    let Some((_, reserve, _)) = transfer.print else { return true };
    for c in art.children_mut().into_iter().flatten().filter(|c| c.id != id) {
        if !reserve(1) {
            return false;
        }
        let mut graphic = Node::group(id, vec![Arc::clone(c)]);
        if !outline_live_inline_art(&mut graphic, transfer) {
            return false;
        }
        let nodes = graphic.count_with_masks();
        let room = transfer.work_room(&graphic, nodes);
        if transfer.within_room(room, || crate::group::members_as_drawn(transfer.doc, &mut graphic)).is_none() {
            return false;
        }
        if !reserve(graphic.count_with_masks().saturating_sub(nodes)) {
            return false;
        }
        graphic.extras_mut().inline_art = true;
        *c = Arc::new(graphic);
    }
    true
}

/// `n` as Edit Text shows it, flat, when it is type or a symbol instance in perspective. The attachment
/// stays, since it hides type's own frame.
fn unprojected(n: &Node) -> Option<Node> {
    n.projection().map(|_| {
        let mut flat = n.clone();
        if let Some(plane) = flat.extras_mut().perspective.as_mut() {
            plane.editing = true;
        }
        flat
    })
}

/// `n`, a live object in the art of an instance of the symbol named `outer`, as the art it draws with its
/// own effects ([`live_member_art`], and in print [`printed_own_effects`]), for the effects of the
/// instance's fill and stroke to run after them. Evaluated as [`evaluate_row_art`] does, with the same
/// marks. `None` when print or the generation budget refuses it.
fn live_row_art(outer: &str, n: &Node, transfer: RowTransfer<'_>) -> Option<Node> {
    if !n.appearance.effects.iter().any(|e| e.visible) {
        let _boundary = boundary_later_effects(n);
        return evaluate_row_art(n, transfer);
    }
    // An instance of the same symbol in it stays an instance, which takes no effects.
    crate::group::in_symbols(&[outer.to_string()], || {
        if let Some((_, reserve, _)) = transfer.print {
            return printed_own_effects(n, transfer, reserve);
        }
        let marked = MarkedStrokes::enter();
        let within = (&SymbolNodes::default(), &[] as &[String], None);
        let left = vectorcraft_doc::live::generation_left().unwrap_or(0);
        let mut art = live_member_art(transfer.doc, transfer.doc, n, &outline_text, within, None);
        if let Some(art) = &mut art {
            outline_nested_text(transfer.doc, art, false);
            let charged = left.saturating_sub(vectorcraft_doc::live::generation_left().unwrap_or(0));
            if !vectorcraft_doc::live::charge_generated_only(art.count().saturating_sub(charged)) {
                return None;
            }
        }
        drop(marked);
        art.or_else(|| evaluate_row_art(n, transfer))
    })
}

/// For a live object `n`, with effects or without, one total of the art of images and symbol instances
/// for what the live objects in `n` draw and the other objects in it ([`crate::group::PlacedTotal`]).
/// Held while `n` is evaluated and, where the effects of the objects in it are applied after that, until
/// they are. `None` for one that [`counts_apart`]. A caller that evaluates `n` one level at a time
/// ([`crate::expand_live_for_drawing`]) holds no such total: each live object in `n` has its own.
fn live_total(n: &Node) -> Option<crate::group::PlacedTotal> {
    if vectorcraft_doc::live::is_live(n) && !counts_apart(n) { crate::group::PlacedTotal::enter() } else { None }
}

/// Is `n` a placed document without geometry effects? Evaluated on its own, it holds no total of placed
/// art for all of its file: the images in the file take no room from its symbol instances, which all
/// stay instances once their count refuses one ([`crate::placed::file_art`]).
pub(crate) fn counts_apart(n: &Node) -> bool {
    matches!(n.kind, NodeKind::PlacedDocument(_)) && geometry_effects(n).is_empty()
}

/// [`Hooks::enter_member`] for `n`: [`later_effects_of`], for a live object [`live_total`], and while
/// the live objects in a group or layer that takes the shapes of its members are evaluated, envelopes
/// give the shapes of their paths ([`PathShapes`]). The live objects in an object with a 3D effect do
/// not keep their effects ([`KeptLiveEffects`]).
fn enter_member(n: &Node) -> Option<Box<dyn std::any::Any>> {
    let (later, shapes, total) = (later_effects_of(n), PathShapes::for_members_of(n), live_total(n));
    let applied = (KEPT_LIVE_EFFECTS.get() && (crate::has_solid(n) || crate::has_revolve(n))).then(|| KeptLiveEffects::set(false));
    let any = later.is_some() || shapes.is_some() || total.is_some() || applied.is_some();
    any.then(|| Box::new((later, shapes, total, applied)) as Box<dyn std::any::Any>)
}

/// [`enter_member`] while a live member of a group or layer is evaluated to be drawn
/// ([`crate::live::expand_live_deep_showing`]). Under a group or layer whose own fills and strokes
/// alone take the shapes of its members, envelopes still bend what they draw.
pub(crate) fn enter_shown_member(n: &Node) -> Option<Box<dyn std::any::Any>> {
    let (later, shapes, total) = (later_effects_of(n), crate::group::has_pathfinder(n).then(PathShapes::enter), live_total(n));
    (later.is_some() || shapes.is_some() || total.is_some()).then(|| Box::new((later, shapes, total)) as Box<dyn std::any::Any>)
}

/// While the live objects in `n`, a group, layer or live object, are evaluated, the Transform
/// effects of `n` count among those their raster effects still go through
/// ([`crate::raster::LaterGroups`]). `None` for paths, and for an object whose 3D effect keeps its
/// effects on it ([`crate::group::members_as_drawn`], [`builds_solid`]). The boundary's effects on a
/// distorted Repeater's copies count before the Repeater's own.
pub(crate) fn later_effects_of(n: &Node) -> Option<Box<dyn std::any::Any>> {
    // A tuple drops its fields in order, the last one entered first.
    own_later_effects(n).map(|own| Box::new((boundary_later_effects(n), own)) as Box<dyn std::any::Any>)
}

/// [`later_effects_of`] for the effects of `n` itself.
fn own_later_effects(n: &Node) -> Option<crate::raster::LaterGroups> {
    let applies = match n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Text(_) | NodeKind::SymbolInstance { .. } => {
            !crate::has_solid(n) && !crate::has_revolve(n)
        }
        _ => needs_outline(n) && !builds_solid(n),
    };
    applies.then(|| crate::raster::LaterGroups::enter(n))
}

/// [`later_effects_of`] for the boundary's effects on the copies of distorted Repeater `n`.
fn boundary_later_effects(n: &Node) -> Option<crate::raster::LaterGroups> {
    let NodeKind::Repeat(r) = &n.kind else { return None };
    let vectorcraft_doc::RepeatKind::Repeater(grid) = &r.kind else { return None };
    let distortion = grid.boundary_distortion.as_deref().filter(|_| grid.distorted)?;
    // The group of the copies that takes these effects has the Repeater's id
    // ([`vectorcraft_doc::RepeatSpec::expands_to_one_group`]).
    Some(crate::raster::LaterGroups::enter_effects(&distortion.effects, n.id.0))
}

thread_local! {
    /// Are the strokes that become filled paths marked ([`MarkedStrokes`])?
    static MARKED_STROKES: Cell<bool> = const { Cell::new(false) };
    /// Are only outlined character strokes marked ([`MarkedCharacterStrokes`])?
    static MARKED_CHARACTER_STROKES: Cell<bool> = const { Cell::new(false) };
}

/// Should a stroke that becomes a filled path be marked now ([`MarkedStrokes`])?
pub(crate) fn marks_strokes() -> bool {
    MARKED_STROKES.get()
}

/// Until it is dropped, the outlines of type and [`crate::bake_appearance`] mark the strokes that
/// became filled paths ([`vectorcraft_doc::NodeExtras::outlined_text_stroke`]), as print's own
/// outlines mark those of type.
struct MarkedStrokes(bool);

impl MarkedStrokes {
    fn enter() -> Self {
        Self(MARKED_STROKES.replace(true))
    }
}

impl Drop for MarkedStrokes {
    fn drop(&mut self) {
        MARKED_STROKES.set(self.0);
    }
}

fn marks_character_strokes() -> bool {
    marks_strokes() || MARKED_CHARACTER_STROKES.get()
}

/// Mark outlined character strokes, and what clipping type paints, for symbol row effects without
/// changing how live art is evaluated. An enclosing stroke-marking scope keeps ownership of its marks.
pub(crate) struct MarkedCharacterStrokes;

impl MarkedCharacterStrokes {
    pub(crate) fn for_instance(n: &Node) -> Option<Self> {
        (!marks_character_strokes() && matches!(n.kind, NodeKind::SymbolInstance { .. }) && (has_item_geometry(n) || has_instance_row_raster(n)))
            .then(|| {
                MARKED_CHARACTER_STROKES.set(true);
                Self
            })
    }

    /// Take the marks off `art`, which has the effects of the instance `held` is for. Without `held`,
    /// they stay for the instance around it.
    pub(crate) fn finish(held: Option<Self>, art: &mut Node) {
        if held.is_some() {
            unmark_strokes(art);
        }
    }
}

impl Drop for MarkedCharacterStrokes {
    fn drop(&mut self) {
        MARKED_CHARACTER_STROKES.set(false);
    }
}

thread_local! {
    /// Do live members keep their own geometry effects on their art ([`KeptLiveEffects`])?
    static KEPT_LIVE_EFFECTS: Cell<bool> = const { Cell::new(false) };
}

/// With `true` and until it is dropped, the art that a live object inside the art being evaluated
/// gives ([`live_member_art`]) is a group with the object's own geometry effects still on it, for
/// [`crate::group::members_as_drawn`] to apply. That leaves the members of an object with a 3D effect
/// alone, so the live objects in one give their ordinary art.
pub(crate) struct KeptLiveEffects(bool);

impl KeptLiveEffects {
    pub(crate) fn set(kept: bool) -> Self {
        Self(KEPT_LIVE_EFFECTS.replace(kept))
    }
}

impl Drop for KeptLiveEffects {
    fn drop(&mut self) {
        KEPT_LIVE_EFFECTS.set(self.0);
    }
}

thread_local! {
    /// Do envelopes give the shapes of their paths ([`PathShapes`])?
    static PATH_SHAPES: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, an envelope evaluated for effects ([`crate::live::with_distort_hooks`])
/// gives the paths it bends with their own fills and strokes, and no outline of a stroke: a
/// compound shape, a Pathfinder operation, a clipping path or a group's own fill or stroke takes the
/// shapes of the paths.
pub(crate) struct PathShapes(bool);

impl PathShapes {
    pub(crate) fn enter() -> Self {
        Self(PATH_SHAPES.replace(true))
    }

    /// [`Self::enter`] when `n` is a group or layer that takes the shapes of its members: one with a
    /// Pathfinder effect, a compound shape, or one with a fill or stroke of its own. In a compound shape
    /// or a group with a Pathfinder effect, the copies of the raised members of an Intertwine are
    /// marked: they add no shapes to the operation, only where members are raised, and are still drawn
    /// with the members where the operation leaves them as they are.
    fn for_members_of(n: &Node) -> Option<(Self, Option<MarkRaised>)> {
        let pathfinder = crate::group::has_pathfinder(n);
        (pathfinder || crate::group::has_own_paint(n)).then(|| (Self::enter(), pathfinder.then(MarkRaised::enter)))
    }

    pub(crate) fn on() -> bool {
        PATH_SHAPES.get()
    }
}

impl Drop for PathShapes {
    fn drop(&mut self) {
        PATH_SHAPES.set(self.0);
    }
}

thread_local! {
    /// Does the type in evaluated art stay type ([`KeepsType`])?
    static KEEPS_TYPE: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, the type that [`evaluated`] leaves in the art stays type, so copies of it
/// hold no anchors. Otherwise it is outlined next, and a copy counts by its outlines.
pub(crate) struct KeepsType(bool);

impl KeepsType {
    pub(crate) fn enter() -> Self {
        Self(KEEPS_TYPE.replace(true))
    }

    fn on() -> bool {
        KEEPS_TYPE.get()
    }
}

impl Drop for KeepsType {
    fn drop(&mut self) {
        KEEPS_TYPE.set(self.0);
    }
}

thread_local! {
    /// Does an Outline Stroke effect run on the members being drawn ([`OutlinedMembers`])?
    static OUTLINED_MEMBERS: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, the members drawn with their own effects are those of a group, layer or live
/// object with an Outline Stroke effect, or lie at any depth in one: the pieces that a path's fill
/// becomes keep the path's stroke for that effect ([`keep_outlined_stroke`]). In one with any
/// geometry effect, type keeps its fill and stroke on one path. The outlines of type under effects of
/// its own count too, where a Transform effect that makes no copies leaves them on two paths
/// ([`effects_take_paths`]).
pub(crate) struct OutlinedMembers {
    /// What [`Self::on`] was before.
    was: bool,
    _shapes: TypeOnOnePath,
}

impl OutlinedMembers {
    /// Draw the members of an object with `effects`, in the ones that already count.
    pub(crate) fn enter(effects: &[Effect]) -> Self {
        Self::when(outlines_stroke(effects), crate::has_geometry(effects))
    }

    /// Draw the members of `owner`, or the outlines of type `owner`, in the ones that already count.
    pub(crate) fn enter_node(owner: &Node) -> Self {
        Self::when(outlines_stroke(&owner.appearance.effects), effects_take_paths(owner))
    }

    /// Draw the members of a group whose own geometry effects take the overlap of those members as one
    /// path ([`reshapes_overlap`]): no Outline Stroke effect, its own or one around it, reaches them.
    pub(crate) fn suspend() -> Self {
        Self { was: OUTLINED_MEMBERS.replace(false), _shapes: TypeOnOnePath::when(false) }
    }

    /// Draw members that an Outline Stroke effect takes when `outlined`, with type on one path when
    /// `one_path`.
    fn when(outlined: bool, one_path: bool) -> Self {
        Self { was: OUTLINED_MEMBERS.replace(OUTLINED_MEMBERS.get() || outlined), _shapes: TypeOnOnePath::when(one_path) }
    }

    /// Are such members being drawn?
    pub(crate) fn on() -> bool {
        OUTLINED_MEMBERS.get()
    }
}

impl Drop for OutlinedMembers {
    fn drop(&mut self) {
        OUTLINED_MEMBERS.set(self.was);
    }
}

thread_local! {
    /// Does an effect that moves no whole symbol instance run on the members being drawn
    /// ([`ReshapedInstances`])?
    static RESHAPED_INSTANCES: Cell<bool> = const { Cell::new(false) };
}

/// Does a visible effect of `effects` reshape the paths of a symbol's art and leave a symbol instance as
/// it is? A Transform effect moves the instance whole ([`transform_placed`]).
pub(crate) fn reshapes_instance_art(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && is_geometry(&e.id) && e.id != "distort.transform")
}

/// Until it is dropped, the members drawn with their own effects are those of an object with effects that
/// reshape the art of symbol instances ([`reshapes_instance_art`]), or lie at any depth in one:
/// [`crate::group::members_as_drawn`] then gives the art of the instances without effects of their own too.
pub(crate) struct ReshapedInstances(bool);

impl ReshapedInstances {
    /// Draw the members of an object with `effects`, in the ones that already count.
    pub(crate) fn enter(effects: &[Effect]) -> Self {
        Self(RESHAPED_INSTANCES.replace(RESHAPED_INSTANCES.get() || reshapes_instance_art(effects)))
    }

    /// Draw art that the effects around it do not reshape this way: that of an opacity mask, or art whose
    /// symbol instances its caller replaces.
    pub(crate) fn leave() -> Self {
        Self(RESHAPED_INSTANCES.replace(false))
    }

    /// Are such members being drawn?
    pub(crate) fn on() -> bool {
        RESHAPED_INSTANCES.get()
    }
}

impl Drop for ReshapedInstances {
    fn drop(&mut self) {
        RESHAPED_INSTANCES.set(self.0);
    }
}

thread_local! {
    /// The type whose outlines only paint ([`PaintedType`]).
    static PAINTED_TYPE: Cell<PaintedOutlines> = const { Cell::new(PaintedOutlines::None) };
}

/// Which type a [`PaintedType`] lets [`OutlineUse::Paint`] outline.
#[derive(Clone, Copy)]
enum PaintedOutlines {
    None,
    /// The type with this id.
    Only(NodeId),
    /// All type in the art.
    Members,
}

/// Until it is dropped, the outlines of some type only paint it, so that its fills and strokes can
/// take paths of their own ([`OutlineUse::Paint`]).
struct PaintedType(PaintedOutlines);

impl PaintedType {
    /// Use paint outlines for type in `n` when its paths only paint.
    fn enter(n: &Node) -> Self {
        let painted = match n.kind {
            NodeKind::Text(_) => PaintedOutlines::Only(n.id),
            _ if !takes_member_paths(n) && !has_item_geometry(n) => PaintedOutlines::Members,
            _ => PaintedOutlines::None,
        };
        Self(PAINTED_TYPE.replace(painted))
    }

    /// Make the art of a mask or an inline graphic, whose type is outlined for `made`.
    fn members(made: OutlineUse) -> Self {
        let painted = if matches!(made, OutlineUse::Paint | OutlineUse::Print) { PaintedOutlines::Members } else { PaintedOutlines::None };
        Self(PAINTED_TYPE.replace(painted))
    }

    /// What the outlines of type `n` are for.
    fn outlines(n: &Node) -> OutlineUse {
        match PAINTED_TYPE.get() {
            PaintedOutlines::Members => OutlineUse::Paint,
            PaintedOutlines::Only(id) if id == n.id => OutlineUse::Paint,
            _ => OutlineUse::Shapes,
        }
    }
}

impl Drop for PaintedType {
    fn drop(&mut self) {
        PAINTED_TYPE.set(self.0);
    }
}

/// What the outlines of type are for ([`outline_text_art`]).
#[derive(Clone, Copy, PartialEq)]
enum OutlineUse {
    /// A region to clip by, without what type draws beside its glyph outlines: its painted frame and
    /// the art of its colour glyphs. It has the contours of the fonts, or where an Outline Stroke
    /// effect of the type or of an object around it takes them, the paths that strokes follow.
    Region,
    /// Shapes for an operation, an effect or an envelope: one path for each run and one for the
    /// object's fills and strokes below the characters or above them.
    Shapes,
    /// Art that only paints: fills and strokes on paths of their own where they need them
    /// ([`TypePaths::rows`]).
    Paint,
    /// [`Self::Paint`] with the character strokes that became filled paths marked
    /// ([`vectorcraft_doc::NodeExtras::outlined_text_stroke`]).
    Print,
}

/// Give the paths under `art`, the pieces that a path with appearance `look` becomes, the path's
/// stroke as a [`hidden_stroke`] where they have only fills, in [`OutlinedMembers`]: the Outline
/// Stroke effect around them then takes the width it takes for the whole path.
pub(crate) fn keep_outlined_stroke(look: &Appearance, art: &mut Node) {
    if !OutlinedMembers::on() {
        return;
    }
    let Some(stroke) = look.stroke().map(hidden_stroke) else { return };
    for_each_leaf(art, &mut |piece| {
        let items = &piece.appearance.items;
        if !items.is_empty() && items.iter().all(AppearanceItem::is_fill) {
            piece.appearance.items.push(stroke.clone());
        }
    });
}

/// Does the art of the symbol named `from` in `doc` hold an instance of the symbol named `to`, at
/// any depth of the symbols placed in it? `seen` holds the symbols already looked into.
fn places_symbol(doc: &Document, from: &str, to: &str, seen: &mut HashSet<String>) -> bool {
    if !seen.insert(from.to_string()) {
        return false;
    }
    let Some(sym) = doc.symbols.iter().find(|s| s.name == from) else { return false };
    let mut names = vec![];
    sym.art.walk(&mut |c| {
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            names.push(symbol.clone());
        }
    });
    names.iter().any(|name| name == to || places_symbol(doc, name, to, seen))
}

/// Does `item`, a fill or stroke in the art of a symbol instance, take `fx`, the effects that the
/// instance passes on to it? One that draws ([`crate::draws`]) does, and so does a stroke of no
/// weight that draws once it has them, as with a Rasterize on white among them.
fn takes_row_effects(item: &AppearanceItem, fx: &[Effect]) -> bool {
    if fx.is_empty() {
        return false;
    }
    if crate::draws(item) {
        return true;
    }
    if !item.visible() || item.paint().is_none() {
        return false;
    }
    // Incoming effects can paint without input or push a Rasterize past the limit and let an
    // existing effect paint without input.
    if !fx.iter().any(Effect::paints_without_input) {
        let rasterizes = |effects: &[Effect]| effects.iter().filter(|e| e.visible && e.id == crate::RASTERIZE).count();
        let incoming = rasterizes(fx);
        if incoming == 0
            || incoming + rasterizes(item.effects()) <= vectorcraft_doc::appearance::MAX_RASTERIZE
            || !item.effects().iter().any(Effect::paints_without_input)
        {
            return false;
        }
    }
    let mut with = item.clone();
    with.effects_mut().extend_from_slice(fx);
    crate::draws(&with)
}

/// Add `fill` to the effects of the fills of `n` itself, and `stroke` to those of its strokes, that
/// take them ([`takes_row_effects`]). The fills of a path that was a character's stroke take `stroke`.
/// A path that takes some without image marks of an instance of its own takes `around`.
fn add_to_rows(n: &mut Node, fill: &[Effect], stroke: &[Effect], around: Option<&ImageMarks>) {
    let outlined_stroke = n.extras().outlined_text_stroke;
    let row = |item: &AppearanceItem| if !outlined_stroke && matches!(item, AppearanceItem::Fill(_)) { fill } else { stroke };
    if !n.appearance.items.iter().any(|item| takes_row_effects(item, row(item))) {
        return;
    }
    if let Some(around) = around
        && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.extras().image_marks.as_deref().is_none_or(|marks| marks.symbol_images == 0)
    {
        add_instance_image_marks(n, around);
    }
    for item in &mut n.appearance.items {
        let fx = row(item);
        if takes_row_effects(item, fx) {
            item.effects_mut().extend_from_slice(fx);
        }
    }
}

/// [`add_instance_row_effects`] of `rows` to `n` and the art in it, the art of an
/// instance of the symbol named `outer`. Live objects stay as they are without `live`
/// ([`add_instance_row_effects_to_parts`]) or when generation refuses their art on the canvas.
/// Returns `false` when print refuses the art.
fn add_row_effects(outer: &str, n: &mut Node, rows: &InstanceRowEffects, transfer: RowTransfer<'_>) -> bool {
    if !transfer.print.is_none_or(|(_, reserve, _)| reserve(0)) {
        return false;
    }
    if n.extras().clip_type_paint {
        return true;
    }
    let (fill, stroke) = (rows.fill.as_slice(), rows.stroke.as_slice());
    let mut evaluated_on_canvas = false;
    match &n.kind {
        NodeKind::Path { clipping: true, .. } | NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => return true,
        NodeKind::SymbolInstance { symbol, .. } => {
            let allowed = if let Some((cache, reserve, _)) = transfer.print {
                let Some(recursive) = cache.places_symbol(symbol, outer, reserve) else { return false };
                !recursive
            } else {
                transfer.doc.is_some_and(|doc| !places_symbol(doc, symbol, outer, &mut HashSet::new()))
            };
            if allowed {
                add_to_instance(n, fill, stroke);
            }
            return true;
        }
        _ if vectorcraft_doc::live::is_live(n) => {
            if !transfer.live {
                return true;
            }
            let refusals = vectorcraft_doc::live::generation_refusals();
            let art = live_row_art(outer, n, transfer);
            evaluated_on_canvas = transfer.print.is_none();
            if evaluated_on_canvas && vectorcraft_doc::live::generation_refusals() != refusals {
                note_unexpanded_live_art();
                return true;
            }
            let Some(mut art) = art else { return false };
            art.stand_in_for(n);
            *n = art;
        }
        _ if n.extras().pattern_tiles => {
            let row = if n.extras().outlined_text_stroke { stroke } else { fill };
            return add_pattern_row_effects(transfer.doc, n, row, transfer.print.map(|(_, reserve, _)| reserve));
        }
        _ => {}
    }
    add_to_rows(n, fill, stroke, rows.around.as_deref());
    // A compound path paints its members with its own fills and strokes.
    if matches!(n.kind, NodeKind::Compound { .. }) {
        return true;
    }
    // A clip group's clipping path takes none, whatever its kind.
    let clip = n.clipping_path_index();
    let _later = later_effects_of(n);
    // The live objects in `n` are evaluated apart from it, and `n` still takes the shapes in their art.
    let (frames, _left_out) = MarkedFrames::Members.in_members_of(n, false);
    let _carried = (frames == MarkedFrames::Carried).then(CarriedFrames::enter);
    let child = RowTransfer { level: transfer.level + 1, ..transfer };
    let added = n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip).all(|(_, c)| {
        let child = child.enter(c);
        (transfer.print.is_some() && !c.visible) || add_row_effects(outer, Arc::make_mut(c), rows, child)
    });
    if evaluated_on_canvas && !marks_character_strokes() {
        // Expand Appearance does not save these marks. An enclosing row still needs them.
        unmark_strokes(n);
    }
    added
}

/// Take [`vectorcraft_doc::NodeExtras::outlined_text_stroke`] and
/// [`vectorcraft_doc::NodeExtras::clip_type_paint`] off the art in `n` and its opacity masks. Art
/// without a mark is not copied.
fn unmark_strokes(n: &mut Node) {
    if let Some(clean) = without_stroke_marks(n) {
        *n = clean;
    }
}

/// Copy just the branches containing a marked path, leaving unrelated members and masks shared.
fn without_stroke_marks(n: &Node) -> Option<Node> {
    let mut clean = (n.extras().outlined_text_stroke || n.extras().clip_type_paint).then(|| {
        let mut n = n.clone();
        {
            let mut extras = n.extras_mut();
            (extras.outlined_text_stroke, extras.clip_type_paint) = (false, false);
        }
        n
    });
    if let Some(mask) = &n.extras().mask
        && let Some(art) = without_stroke_marks(&mask.art)
        && let Some(mask) = clean.get_or_insert_with(|| n.clone()).extras_if_any().and_then(|e| e.mask.as_mut())
    {
        mask.art = Arc::new(art);
    }
    for (index, child) in n.children().into_iter().flatten().enumerate() {
        if let Some(child) = without_stroke_marks(child)
            && let Some(member) = clean.get_or_insert_with(|| n.clone()).children_mut().and_then(|children| children.get_mut(index))
        {
            *member = Arc::new(child);
        }
    }
    clean
}

/// The objects of `n` and its opacity masks, with the copies that visible Transform effects on `n` and
/// on the visible objects in it make of them.
fn count_with_copies(n: &Node) -> usize {
    let members = n.children().into_iter().flatten();
    let own = members.clone().fold(n.count_with_masks(), |nodes, c| nodes.saturating_sub(c.count_with_masks()));
    let nodes = members.fold(own, |nodes, c| nodes.saturating_add(if c.visible { count_with_copies(c) } else { c.count_with_masks() }));
    n.appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform").fold(nodes, |nodes, e| {
        let copies = crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), 0).1;
        nodes.saturating_mul(copies.saturating_add(1))
    })
}

/// Add the effects of `row` to `n`, the bent tiles of a pattern fill, in order: Transform and
/// raster effects act on the tiles together, while other geometry effects reshape the clipping
/// paths alone. The tiles are paths, so Transform Objects moves them, as it moves other bent art,
/// and Transform Patterns does not. Pending Transforms, and those of the art in the tiles, are charged
/// to the print limit before they are evaluated to keep the effect order. `false` when `reserve`
/// refuses.
fn add_pattern_row_effects(doc: Option<&Document>, n: &mut Node, row: &[Effect], reserve: Option<ReserveArtwork<'_>>) -> bool {
    // Raster effects before a copying Transform can leave a plain group of clip groups.
    fn add_to_clips(n: &mut Node, e: &Effect) {
        match &mut n.kind {
            NodeKind::Group { children, clip: true } => {
                if let Some(clip) = vectorcraft_doc::clipping_path_in(children).and_then(|k| children.get_mut(k)) {
                    // Clip outline evaluation applies geometry to a clipping group of copies too.
                    Arc::make_mut(clip).appearance.effects.push(e.clone());
                }
            }
            NodeKind::Group { children, clip: false } => {
                for c in children {
                    add_to_clips(Arc::make_mut(c), e);
                }
            }
            _ => {}
        }
    }

    for e in row {
        if is_geometry(&e.id) && e.id != "distort.transform" {
            // Evaluate pending Transforms before a visible geometry effect reshapes the clips,
            // so a copy's scale does not change the later effect's dimensions.
            if e.visible && n.appearance.effects.iter().any(|fx| fx.visible && fx.id == "distort.transform") {
                let nodes = count_with_copies(n);
                if reserve.is_some_and(|reserve| !reserve(nodes)) {
                    return false;
                }
                if let Some(art) = crate::group::evaluate_container(doc, n) {
                    // Charge what other effects of the art in the tiles add, too.
                    let more = art.count_with_masks().saturating_sub(nodes);
                    if more > 0 && reserve.is_some_and(|reserve| !reserve(more)) {
                        return false;
                    }
                    *n = art;
                }
            }
            add_to_clips(n, e);
            continue;
        }
        n.appearance.effects.push(e.clone());
    }
    true
}

/// Add `fill` to the effects of symbol instance `n`'s active fill and `stroke` to those of its
/// active stroke ([`active_fill`], [`active_stroke`]); without one, to a new topmost fill or stroke
/// without paint, which neither stains nor strokes its art.
fn add_to_instance(n: &mut Node, fill: &[Effect], stroke: &[Effect]) {
    if !fill.is_empty() {
        match n.appearance.fill_mut().filter(|f| f.visible && f.opacity > 0.0) {
            Some(f) => f.effects.extend_from_slice(fill),
            None => {
                let mut f = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::None);
                f.effects = fill.to_vec();
                n.appearance.items.push(AppearanceItem::Fill(f));
            }
        }
    }
    if !stroke.is_empty() {
        match n.appearance.stroke_mut().filter(|s| s.visible && s.opacity > 0.0) {
            Some(s) => s.effects.extend_from_slice(stroke),
            None => {
                let mut s = vectorcraft_doc::StrokeLayer::new(vectorcraft_doc::color::Paint::None, 0.0);
                s.effects = stroke.to_vec();
                n.appearance.items.push(AppearanceItem::Stroke(s));
            }
        }
    }
}

/// Does effect `e` give an image's fill or stroke a shape to paint (a visible Convert to Shape or
/// Outline Object, [`Effect::gives_image_shape`])?
fn gives_shape(e: &Effect) -> bool {
    e.gives_image_shape()
}

/// Is `n` a symbol instance whose active fill, and whose active stroke, has an effect that gives the
/// fills, and the strokes, of the images in its art a shape to paint ([`gives_shape`])?
pub(crate) fn instance_shapes_images(n: &Node) -> (bool, bool) {
    if !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return (false, false);
    }
    (active_fill(n).is_some_and(|f| gives_image_shape(&f.effects)), active_stroke(n).is_some_and(|s| gives_image_shape(&s.effects)))
}

/// Does image `n` have a fill, with `fills` on, or a stroke, with `strokes` on, that draws
/// ([`crate::draws`]) without an effect of its own that gives it a shape ([`gives_shape`])?
pub(crate) fn has_shapeless_row(n: &Node, (fills, strokes): (bool, bool)) -> bool {
    n.appearance.items.iter().any(|i| if i.is_fill() { fills } else { strokes } && crate::draws(i) && !gives_image_shape(i.effects()))
}

/// Does `item`, a fill or stroke of an image, draw something: does it carry an effect that gives it a
/// shape ([`gives_shape`]), and does it paint, or is it a stroke of no weight whose effects from that
/// one on draw ([`crate::draws`])?
fn shapes_image(item: &AppearanceItem) -> bool {
    gives_image_shape(item.effects()) && (crate::paints(item) || (crate::draws(item) && crate::draws(&from_shape(item))))
}

/// Do `effects`, those of an image's fill or stroke, give that fill or stroke a shape to paint
/// ([`gives_shape`])?
pub fn gives_image_shape(effects: &[Effect]) -> bool {
    effects.iter().any(gives_shape)
}

/// The fills and strokes of `items` (an image's own) that draw something ([`shapes_image`]), each
/// without the effects before its first Convert to Shape or Outline Object ([`from_shape`]). Convert
/// to Shape sizes its shape from the image's box, and Outline Object gives the outline of the image's
/// opaque area ([`opaque_area`]), or its frame when it has no transparency. The others draw nothing.
fn image_rows(items: &[AppearanceItem]) -> Vec<AppearanceItem> {
    items.iter().filter(|i| shapes_image(i)).map(from_shape).collect()
}

/// `item`, a fill or stroke of an image, without the effects before the first one that gives it a
/// shape ([`gives_shape`]).
fn from_shape(item: &AppearanceItem) -> AppearanceItem {
    let mut item = item.clone();
    let fx = item.effects_mut();
    let first = fx.iter().position(gives_shape).unwrap_or(0);
    fx.drain(..first);
    item
}

/// Does `item`, one of [`image_rows`], start from the outline of the image's opaque area (is its
/// first effect Outline Object rather than Convert to Shape)?
fn follows_opaque_area(item: &AppearanceItem) -> bool {
    item.effects().first().is_some_and(|e| e.id == "path.outlineObject")
}

/// Is `n` an image with a fill or stroke of its own that follows the outline of the image's opaque
/// area ([`image_rows`], [`opaque_area`])? The shape that fill or stroke paints then changes with
/// the image's pixels in the document while `n` stays the same.
pub fn follows_image_pixels(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_))
        && n.appearance
            .items
            .iter()
            .any(|i| shapes_image(i) && i.effects().iter().find(|e| gives_shape(e)).is_some_and(|e| e.id == "path.outlineObject"))
}

/// The outline of a set of pixels' opaque area, in the pixel space they decode to, with that size
/// ([`traced_opaque_area`]). `None` for pixels that have no transparency or could not be traced.
type Traced = Option<(Arc<PathData>, (u32, u32))>;

/// One of [`Outlines`]' entries: the pixels, held weakly, and their outline once it is traced.
type Entry = (Weak<Vec<u8>>, Arc<OnceLock<Traced>>);

/// The outlines [`opaque_area`] has traced, by the address of the pixels each was traced from.
struct Outlines {
    /// Each outline with its pixels. An entry does not keep its pixels, and while it is kept no
    /// other pixels can take their address. Entries whose pixels are gone are dropped before a
    /// new outline is traced and every [`PRUNE_EVERY`] lookups.
    kept: BTreeMap<usize, Entry>,
    /// The lookups since the last pruning.
    lookups: usize,
}

static OUTLINES: Mutex<Outlines> = Mutex::new(Outlines { kept: BTreeMap::new(), lookups: 0 });

/// How many lookups [`OUTLINES`] takes between two prunings of its entries for pixels that are gone.
const PRUNE_EVERY: usize = 256;

#[cfg(test)]
thread_local! {
    /// The outlines [`traced_opaque_area`] has traced on this thread.
    pub(crate) static TRACES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does [`OUTLINES`] keep an entry for `pixels`?
#[cfg(test)]
pub(crate) fn keeps_outline(pixels: &Weak<Vec<u8>>) -> bool {
    OUTLINES.lock().unwrap_or_else(PoisonError::into_inner).kept.values().any(|(w, _)| w.ptr_eq(pixels))
}

/// The outline of the opaque area of the image `im` in the document
/// ([`vectorcraft_trace::opaque_outline`]: its pixels that are at least half opaque, outlined with
/// fitted curves), its pixels taken from `im` itself or from the first of `docs` that holds them.
/// `None` when the image has no transparency, its pixels can't be read or are too large to read
/// ([`vectorcraft_trace::decode_alpha`]), or its outline would be too complex: Outline Object then
/// follows the image's frame. The outline is traced once for each set of pixels and kept while
/// those pixels are: a caller that asks while another thread traces the same pixels waits for that
/// trace.
pub(crate) fn opaque_area(docs: &[Option<&Document>], im: &ImageObject) -> Option<PathData> {
    let blob = im.pixels.as_deref().or_else(|| docs.iter().flatten().find_map(|d| d.images.get(&im.key)))?;
    let bytes = &blob.bytes;
    let cell = {
        let mut o = OUTLINES.lock().unwrap_or_else(PoisonError::into_inner);
        o.lookups += 1;
        if o.lookups >= PRUNE_EVERY {
            o.lookups = 0;
            o.kept.retain(|_, (w, _)| w.strong_count() > 0);
        }
        let key = Arc::as_ptr(bytes).addr();
        match o.kept.get(&key) {
            Some((_, cell)) => Arc::clone(cell),
            None => {
                o.kept.retain(|_, (w, _)| w.strong_count() > 0);
                let cell = Arc::new(OnceLock::new());
                o.kept.insert(key, (Arc::downgrade(bytes), Arc::clone(&cell)));
                cell
            }
        }
    };
    // Traced without the lock: another image's outline need not wait for this one.
    let (path, (w, h)) = cell.get_or_init(|| traced_opaque_area(bytes)).clone()?;
    let to_image = Affine::scale_non_uniform(f64::from(im.width) / f64::from(w.max(1)), f64::from(im.height) / f64::from(h.max(1)));
    Some(path.transformed(im.xf * to_image))
}

/// [`opaque_area`]'s outline of the encoded image `bytes`. An image whose format has no alpha is
/// not decoded.
fn traced_opaque_area(bytes: &[u8]) -> Traced {
    #[cfg(test)]
    TRACES.with(|t| t.set(t.get() + 1));
    let (w, h, alpha) = vectorcraft_trace::decode_alpha(bytes).ok()??;
    let outline = vectorcraft_trace::opaque_outline(w, h, alpha).ok()??;
    Some((Arc::new(outline), (w, h)))
}

/// The shapes that the image `n`'s own fills and strokes paint ([`image_rows`]), each with its fill
/// rule and the fill or stroke that paints it: the paths (or compound paths) that [`reshape`]
/// makes along its frame or, for those whose first effect is Outline Object, along the outline of
/// its opaque area ([`opaque_area`]), with each fill's or stroke's geometry effects applied as the
/// renderer applies them. For a symbol instance whose active fill or stroke has a visible geometry
/// effect ([`has_item_geometry`]), the shapes that the fills and strokes of the art it draws paint
/// ([`instance_paint`]). For a group or layer with fills of its own that paint, the shapes of its
/// members ([`crate::member_shapes`]): each once with the topmost of those fills that have no
/// effects, which all paint the same shapes, and once with each fill that has effects, its geometry
/// effects applied. Empty for anything else. The
/// swatches and patterns that live-effect plug-ins painting their pieces name are looked up in `doc`,
/// and the image's pixels in `doc` when the image does not hold them.
pub fn image_paint(doc: Option<&Document>, n: &Node) -> Vec<(BezPath, FillRule, AppearanceItem)> {
    let mut out = vec![];
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        let mut budget = SYMBOL_ART_MAX_NODES;
        instance_paint(doc, n, 1, &mut budget, &mut out);
        return out;
    }
    if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        let fills = n.appearance.items.iter().filter(|i| i.is_fill() && crate::paints(i));
        let (plain, with_effects): (Vec<&AppearanceItem>, Vec<&AppearanceItem>) = fills.partition(|i| i.effects().is_empty());
        if plain.is_empty() && with_effects.is_empty() {
            return out;
        }
        let shapes = crate::member_shapes(doc, n);
        if let Some(fill) = plain.last() {
            out.extend(shapes.iter().map(|(path, rule)| (path.to_bezpath(), *rule, (*fill).clone())));
        }
        if with_effects.is_empty() {
            return out;
        }
        // The art that the canvas draws of such a fill, each shape given with the effects of the fill.
        let bounds = clip_bounds(doc, n);
        for fill in with_effects {
            let at = out.len();
            if let Some(art) = crate::group::item_art(n.id, fill, &shapes, bounds) {
                push_fill_art(doc, &art, (1.0, Default::default()), &mut out);
            }
            out.iter_mut().skip(at).for_each(|(.., item)| item.effects_mut().clone_from(fill.effects()));
        }
        return out;
    }
    if !matches!(n.kind, NodeKind::Image(_)) || !has_item_geometry(n) {
        return out;
    }
    let Some(art) = reshape(doc, n, None) else { return out };
    art.walk(&mut |c| push_painted(doc, c, &mut out));
    out
}

/// The shapes that `n`, the art of one own fill of a group or layer ([`crate::group::item_art`]), paints
/// with that fill's effects: the copies and pieces that they make are shapes of their own
/// ([`crate::bake_type_appearance`]). Each fill is given the opacity and the blend mode of the objects
/// that hold it as well, `around` those of the ones around `n`.
fn push_fill_art(
    doc: Option<&Document>,
    n: &Node,
    around: (f32, vectorcraft_doc::color::BlendMode),
    out: &mut Vec<(BezPath, FillRule, AppearanceItem)>,
) {
    if !n.visible {
        return;
    }
    let normal = vectorcraft_doc::color::BlendMode::Normal;
    let look = (around.0 * n.opacity, if n.blend == normal { around.1 } else { n.blend });
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            // The baked art carries the opacity and blend mode of `n`.
            if let Some(pieces) = crate::bake_type_appearance(doc, n) {
                return push_fill_art(doc, &pieces, around, out);
            }
            let at = out.len();
            push_painted(doc, n, out);
            for (.., item) in out.iter_mut().skip(at) {
                if let AppearanceItem::Fill(f) = item {
                    f.opacity *= look.0;
                    f.blend = if f.blend == normal { look.1 } else { f.blend };
                }
            }
        }
        _ => n.children().into_iter().flatten().for_each(|c| push_fill_art(doc, c, look, out)),
    }
}

/// The shapes that the fills and strokes of path or compound path `c` paint, each with the
/// geometry effects of that fill or stroke applied ([`image_paint`]); nothing for other objects.
fn push_painted(doc: Option<&Document>, c: &Node, out: &mut Vec<(BezPath, FillRule, AppearanceItem)>) {
    let (NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. }) = &c.kind else { return };
    let Some(g) = c.stroke_path() else { return };
    let ctx = GeomContext { doc, ..GeomContext::of(c) };
    for item in c.appearance.items.iter().filter(|i| crate::paints(i)) {
        let fx = item.effects();
        let shape = if crate::has_geometry(fx) && !g.elements().is_empty() {
            crate::apply_geometry_bez(fx, &g, craft_geom::path::anchored_curve_bounds(&g).unwrap_or_default(), &ctx.item(item))
        } else {
            g.clone()
        };
        out.push((shape, *rule, item.clone()));
    }
}

/// The shapes that symbol instance `n`, `depth` instances deep, paints with the geometry effects of
/// its active fill and stroke ([`has_item_geometry`]): the paths of the art [`reshape`] makes of it,
/// each with its own geometry effects and those of each fill and stroke applied
/// ([`crate::bake_type_appearance`], [`push_painted`]), the paths that the own fills and strokes of
/// the groups and layers in the art paint and the results of their Pathfinder effects
/// ([`crate::evaluate_container`]), the shapes that the own fills and strokes of the images in the
/// art paint ([`image_paint`]), and the instances in that art that took those effects, in turn.
/// Hidden objects, clipping paths, guides, the members of clip groups and the original shapes of
/// Shaper groups add nothing, and neither does an instance more than
/// [`vectorcraft_doc::depth::MAX_DEPTH`] deep or whose symbol's art would take the objects measured
/// so far past `budget`.
fn instance_paint(doc: Option<&Document>, n: &Node, depth: usize, budget: &mut u64, out: &mut Vec<(BezPath, FillRule, AppearanceItem)>) {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return };
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !has_item_geometry(n) {
        return;
    }
    let Some(sym) = doc.and_then(|d| d.symbols.iter().find(|s| s.name == *symbol)) else { return };
    let count = sym.art.count() as u64;
    if count > *budget {
        return;
    }
    *budget -= count;
    let Some(art) = reshape(doc, n, Some(&vectorcraft_doc::symbol_overrides::dynamic_art(&sym.art, n))) else { return };
    painted_in(doc, &art, depth, budget, out);
}

/// [`instance_paint`] of the objects in `n`, art of an instance `depth` instances deep.
fn painted_in(doc: Option<&Document>, n: &Node, depth: usize, budget: &mut u64, out: &mut Vec<(BezPath, FillRule, AppearanceItem)>) {
    if !n.visible {
        return;
    }
    match &n.kind {
        NodeKind::Path { clipping: false, guide: false, .. } | NodeKind::Compound { .. } => match crate::bake_type_appearance(doc, n) {
            // One path for each fill and stroke, its effects applied.
            Some(pieces) => painted_in(doc, &pieces, depth, budget, out),
            None => push_painted(doc, n, out),
        },
        NodeKind::Path { .. } => {}
        NodeKind::Image(_) => out.extend(image_paint(doc, n)),
        NodeKind::SymbolInstance { .. } => instance_paint(doc, n, depth + 1, budget, out),
        _ if n.clips() => {}
        _ => {
            // A Pathfinder effect paints its result, not the members it combines.
            let evaluated = (crate::has_container_appearance(n) || crate::has_pathfinder(n)).then(|| crate::evaluate_container(doc, n)).flatten();
            let g = evaluated.as_ref().unwrap_or(n);
            if g.clips() {
                return;
            }
            // A Shaper group's first member holds its original shapes, which are not drawn. Its
            // evaluated art does not hold them ([`crate::evaluate_container`]).
            for c in g.children().into_iter().flatten().skip(usize::from(g.extras().shaper.is_some())) {
                painted_in(doc, c, depth, budget, out);
            }
        }
    }
}

/// The glyph outlines of type `t` in text space with its underline and strikethrough bars, as one
/// path of the contours of its fonts.
pub(crate) fn glyph_outlines(t: &vectorcraft_doc::TextObject) -> kurbo::BezPath {
    let db = vectorcraft_text::FontDb::global();
    let layout = vectorcraft_text::layout(db, t);
    whole_type_outline(&layout, &vectorcraft_text::decorations(&layout, db, t), &[]).into_fill()
}

/// [`glyph_outlines`] as one path for each run.
pub(crate) fn glyph_outlines_by_run(t: &vectorcraft_doc::TextObject) -> Vec<kurbo::BezPath> {
    let db = vectorcraft_text::FontDb::global();
    let layout = vectorcraft_text::layout(db, t);
    let unstroked = (|_: &vectorcraft_doc::CharStyle| false, false);
    let (runs, _) = collect_glyph_outlines(t, db, &layout, unstroked, true, &|_| Ok::<_, Infallible>(())).unwrap_or_else(|never| match never {});
    runs.into_iter().map(TypePaths::into_fill).collect()
}

/// Same-direction contours can overlap inside the ink. Ignore ordinary counters and separated
/// components before running the Boolean sweep. Keep the exact original if the sweep fails or
/// yields no boundary. Equal signed areas can still enclose different outlines. The boundary runs
/// the way the glyph's contours do, so dashes run the same way along every letter of a font, and a
/// letter that overlaps the next one in the same path doesn't cut a hole in it. Contours whose
/// anchors and handles lie at a point or on a line enclose nothing and follow the boundary as they
/// are. A round or projecting cap draws a dot on the point, and any stroke draws the line.
pub fn stroke_boundary(glyph: &kurbo::BezPath) -> Option<kurbo::BezPath> {
    use craft_geom::Shape;

    let path = PathData::from_bezpath(glyph);
    if path.subpaths.iter().any(|part| !part.closed) {
        return None;
    }
    let contours: Vec<_> = path
        .subpaths
        .iter()
        .map(|part| {
            let mut curve = kurbo::BezPath::new();
            part.to_bezpath_into(&mut curve);
            (curve.area(), curve.bounding_box())
        })
        .collect();
    if !same_way_boxes_overlap(&contours) {
        return None;
    }
    let mut boundary = craft_pathops::try_normalize(&path, FillRule::NonZero).ok()?.to_bezpath();
    if boundary.elements().is_empty() {
        return None;
    }
    let direction: f64 = contours.iter().map(|(area, _)| area).sum();
    if boundary.area() * direction < 0.0 {
        boundary = boundary.reverse_subpaths();
    }
    // A point or a straight line encloses nothing and is no part of the boundary.
    for part in path.subpaths.iter().filter(|part| lies_on_a_line(&part.anchors)) {
        part.to_bezpath_into(&mut boundary);
    }
    Some(boundary)
}

/// Do the boxes of two of `contours`, each a signed area and a box, overlap where both areas have the
/// same sign? The boxes are swept from left to right. Those open at once with one sign lie above one
/// another, so each box is compared only with its neighbors there, however many are open.
fn same_way_boxes_overlap(contours: &[(f64, Rect)]) -> bool {
    let encloses = |(area, b): &&(f64, Rect)| area.abs() > 0.0 && b.area() > 0.0;
    let mut boxes: Vec<(bool, Rect)> = contours.iter().filter(encloses).map(|(area, b)| (*area > 0.0, *b)).collect();
    boxes.sort_unstable_by(|(_, a), (_, b)| a.y0.total_cmp(&b.y0));
    let mut from_left: Vec<_> = boxes.iter().enumerate().map(|(at, (forward, b))| (at, *forward, *b)).collect();
    from_left.sort_unstable_by(|(_, _, a), (_, _, b)| a.x0.total_cmp(&b.x0));
    // By their place in `boxes`, from the lowest `y0`.
    let (mut forward_open, mut backward_open) = (BTreeMap::<usize, Rect>::new(), BTreeMap::<usize, Rect>::new());
    for (at, forward, b) in from_left {
        let open = if forward { &mut forward_open } else { &mut backward_open };
        loop {
            let before = open.range(..at).next_back().filter(|(_, o)| o.y1 > b.y0);
            let beside = before.or_else(|| open.range(at..).next().filter(|(_, o)| o.y0 < b.y1));
            let Some((beside, right)) = beside.map(|(beside, o)| (*beside, o.x1)) else { break };
            if right > b.x0 {
                return true;
            }
            open.remove(&beside);
        }
        open.insert(at, b);
    }
    false
}

/// Do all `anchors` and their handles lie at one point or on one straight line, but for rounding?
fn lies_on_a_line(anchors: &craft_geom::Anchors) -> bool {
    let Some(from) = anchors.first().map(|a| a.p) else { return false };
    let offsets = || anchors.iter().flat_map(move |a| [a.p - from, a.h_in - from, a.h_out - from]);
    let farthest = offsets().max_by(|a, b| a.hypot2().total_cmp(&b.hypot2())).unwrap_or_default();
    // The cross product is the distance from the line times the length of `farthest`.
    offsets().all(|v| farthest.cross(v).abs() <= farthest.hypot2() * 1e-9)
}

/// `glyph`, a glyph or bar of laid-out type, as the outline to paint it on. A `stroked` one whose
/// contours overlap is its [`stroke_boundary`], as the canvas strokes it. A nonzero fill of the glyph
/// alone covers the same area on both. [`TypePaths`] tells whether that holds for several glyphs.
pub fn type_outline(glyph: &kurbo::BezPath, stroked: bool) -> Cow<'_, kurbo::BezPath> {
    if !stroked || glyph.iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).nth(1).is_none() {
        return Cow::Borrowed(glyph);
    }
    stroke_boundary(glyph).map_or(Cow::Borrowed(glyph), Cow::Owned)
}

/// The whole outline of type laid out as `layout`, in text space, that the object's own fills and
/// strokes `items` paint: every glyph, ruby glyph and underline and strikethrough bar in `bars`
/// ([`vectorcraft_text::decorations`]).
pub fn whole_type_outline(layout: &vectorcraft_text::TextLayout, bars: &[(usize, kurbo::BezPath)], items: &[AppearanceItem]) -> TypePaths {
    outline_of_all(layout, bars, follows_a_stroke(items, false))
}

/// [`whole_type_outline`] for `items`, those of type with `appearance` below or above its characters,
/// that the effects of the type and those around it go on to reshape. An Outline Stroke effect among
/// them ([`OutlinedMembers`]) takes the strokes of the type that show nothing too.
pub fn whole_type_outline_of(
    layout: &vectorcraft_text::TextLayout,
    bars: &[(usize, kurbo::BezPath)],
    items: &[AppearanceItem],
    appearance: &Appearance,
) -> TypePaths {
    let outlines = outlines_stroke(&appearance.effects) || OutlinedMembers::on();
    outline_of_all(layout, bars, follows_a_stroke(if outlines { &appearance.items } else { items }, outlines))
}

/// The glyphs, ruby glyphs and `bars` of `layout`, with a stroke on them when `stroked`.
fn outline_of_all(layout: &vectorcraft_text::TextLayout, bars: &[(usize, kurbo::BezPath)], stroked: bool) -> TypePaths {
    let mut all = TypePaths::default();
    for outline in layout.glyphs.iter().chain(&layout.ruby).map(|g| &g.outline).chain(bars.iter().map(|(_, bar)| bar)) {
        all.push(outline, stroked);
    }
    all
}

/// Does a stroke among `items` show, or does an Outline Stroke effect take the settings of the top one,
/// hidden or at 0% opacity as it can be? The effect is on the object or around it (`outlines`), or on a
/// fill that shows.
fn follows_a_stroke(items: &[AppearanceItem], outlines: bool) -> bool {
    let shows = |i: &AppearanceItem| crate::paints(i) && i.opacity() > 0.0;
    let outlined = || outlines || items.iter().any(|i| i.is_fill() && shows(i) && outlines_stroke(i.effects()));
    let taken = || items.iter().rfind(|i| !i.is_fill()).is_some_and(crate::paints_when_shown);
    items.iter().any(|i| !i.is_fill() && shows(i)) || (outlined() && taken())
}

/// Collect the paths of each painted run, reserving one when its first contour is encountered, and
/// those of all runs. Strokes paint on the runs whose style `run_stroked` is true for, and on all
/// runs together when `all_stroked`. With `bars`, the paths hold the runs' underline and strikethrough
/// bars as well as their glyphs.
fn collect_glyph_outlines<E>(
    t: &TextObject,
    db: &vectorcraft_text::FontDb,
    layout: &vectorcraft_text::TextLayout,
    (run_stroked, all_stroked): (impl Fn(&vectorcraft_doc::CharStyle) -> bool, bool),
    bars: bool,
    reserve: &impl Fn(usize) -> Result<(), E>,
) -> Result<(Vec<TypePaths>, TypePaths), E> {
    let stroked_runs: Vec<bool> = t.runs.iter().map(|r| run_stroked(&r.style)).collect();
    let mut runs = vec![TypePaths::default(); t.runs.len()];
    let mut all = TypePaths::default();
    let mut append = |run: usize, path: &kurbo::BezPath| -> Result<(), E> {
        let stroked = stroked_runs.get(run).copied().unwrap_or(false);
        let outline = type_outline(path, stroked || all_stroked);
        let outside = if let Cow::Owned(outside) = &outline { Some(outside) } else { None };
        if let Some(r) = runs.get_mut(run).filter(|_| !path.elements().is_empty()) {
            if r.is_empty() {
                reserve(1)?;
            }
            r.push_outline(path, outside.filter(|_| stroked));
        }
        all.push_outline(path, outside.filter(|_| all_stroked));
        Ok(())
    };
    // Ruby (furigana) glyphs are painted with their base text's run, as the renderer paints them.
    for g in layout.glyphs.iter().chain(&layout.ruby) {
        append(g.run, &g.outline)?;
    }
    // Underline and strikethrough bars, painted as their run's type is (#847).
    if bars {
        for (run, bar) in vectorcraft_text::decorations(layout, db, t) {
            append(run, &bar)?;
        }
    }
    Ok((runs, all))
}

/// Colour glyphs paint under their run's fill, bitmaps before COLR and SVG art.
fn outline_colour_glyphs<E>(
    layout: &vectorcraft_text::TextLayout,
    xf: Affine,
    reserve: &impl Fn(usize) -> Result<(), E>,
) -> Result<BTreeMap<usize, Vec<Node>>, E> {
    let mut colours = BTreeMap::<_, Vec<_>>::new();
    for glyph in layout.glyphs.iter().filter(|g| g.image.is_some()) {
        reserve(1)?;
        colours.entry(glyph.run).or_default().extend(glyph.placed_image_node(xf));
    }
    for glyph in &layout.glyphs {
        if let Some(art) = &glyph.colour {
            reserve(art.count_with_masks())?;
            colours.entry(glyph.run).or_default().extend(glyph.placed_colour(xf));
        }
    }
    Ok(colours)
}

/// Paint `piece`, a piece of type's outline in text space (glyphs, ruby glyphs or an underline or
/// strikethrough bar), with `style`, the fills and strokes of its run, and place it in the document
/// by `xf`, the type's transform, as the renderer paints the run: its unplaced gradients are fixed
/// to `bounds`, the layout's bounds in text space, so every piece of the type shows the one
/// gradient fitted across the whole layout, and the transform also scales its stroke weights and
/// dashes and transforms its pattern tiles. Placed gradients keep their place in text space and
/// move with the type.
///
/// When `xf` is not a similarity (it scales unevenly, shears or flattens), one weight can't give
/// the stroke the thickness the canvas paints in each direction: `piece` keeps only the run's fill,
/// and the returned path is the area the run's stroke paints around `piece` in text space
/// ([`crate::stroke::outline_region`]: dashes, caps, joins and alignment), placed by `xf` and
/// filled with the stroke's paint, to paint over `piece`. Tiny type that `xf` enlarges is outlined
/// as precisely as type of the size it is placed at. `None` under a similarity and for a run
/// without a stroke.
pub fn paint_type_piece(piece: &mut Node, style: &vectorcraft_doc::CharStyle, bounds: Rect, xf: Affine) -> Option<Node> {
    try_paint_type_piece(piece, style, bounds, xf, &|_| Ok::<_, std::convert::Infallible>(())).unwrap_or_else(|never| match never {})
}

/// [`paint_type_piece`] for a run of type `n`. When `n` is the fills of clipping type, whose
/// characters only keep the weights of their strokes
/// ([`vectorcraft_doc::NodeExtras::hidden_text_strokes`]), `piece` gets the run's stroke as a
/// [`hidden_stroke`], whose settings an Outline Stroke effect takes.
pub fn paint_run_piece(n: &Node, piece: &mut Node, style: &vectorcraft_doc::CharStyle, bounds: Rect, xf: Affine) -> Option<Node> {
    try_paint_run_piece(n, piece, style, bounds, xf, &|_| Ok::<_, std::convert::Infallible>(())).unwrap_or_else(|never| match never {})
}

fn try_paint_run_piece<E>(
    n: &Node,
    piece: &mut Node,
    style: &vectorcraft_doc::CharStyle,
    bounds: Rect,
    xf: Affine,
    reserve: &impl Fn(usize) -> Result<(), E>,
) -> Result<Option<Node>, E> {
    if !n.extras().hidden_text_strokes || !is_similarity(xf) {
        return try_paint_type_piece(piece, style, bounds, xf, reserve);
    }
    // An effect takes the settings of a stroke only when the stroke has a paint.
    let paint = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
    let style = vectorcraft_doc::CharStyle { stroke: paint, ..style.clone() };
    let stroke = try_paint_type_piece(piece, &style, bounds, xf, reserve)?;
    hide_stroke_items(&mut piece.appearance.items);
    Ok(stroke)
}

fn try_paint_type_piece<E>(
    piece: &mut Node,
    style: &vectorcraft_doc::CharStyle,
    bounds: Rect,
    xf: Affine,
    reserve: &impl Fn(usize) -> Result<(), E>,
) -> Result<Option<Node>, E> {
    let scaling = vectorcraft_doc::Scaling { strokes: true, patterns: true, ..Default::default() };
    let mut ap = style.appearance();
    ap.pin_gradients(bounds);
    let stroke = if is_similarity(xf) { None } else { filled_stroke(piece, &mut ap, xf, reserve)? };
    piece.appearance = ap.into();
    piece.transform(xf, scaling);
    Ok(stroke.map(|mut s| {
        s.transform(xf, scaling);
        s
    }))
}

/// Does `xf` keep angles and scale every direction alike (a move, a rotation, a uniform scale or a
/// reflection), without flattening?
pub(crate) fn is_similarity(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let tol = 1e-9 * x.max(y);
    x.is_finite() && y.is_finite() && x > 0.0 && y > 0.0 && (x - y).abs() <= tol && (a * c + b * d).abs() <= tol * x.max(y)
}

/// The area stroke `st` paints along `path`, both in text space, for a caller that places it by
/// `xf`. A stroke that `xf` enlarges is outlined as precisely as the most `xf` stretches any
/// direction needs ([`crate::geometry::live_outline_region_enlarged`]), as far as the enlarged
/// stroke stays within the document's coordinates ([`vectorcraft_doc::MAX_COORD`]).
fn placed_stroke_region(path: &PathData, st: &vectorcraft_doc::StrokeLayer, xf: Affine) -> PathData {
    let reach = path.bounds().map_or(0.0, |b| [b.x0, b.y0, b.x1, b.y1].into_iter().fold(0.0, |far, v| v.abs().max(far))) + st.width;
    let scale = vectorcraft_doc::image_quad::max_stretch(xf).min(vectorcraft_doc::MAX_COORD / reach);
    if scale > 1.0 {
        crate::geometry::live_outline_region_enlarged(path, FillRule::NonZero, st, scale)
    } else {
        crate::geometry::live_outline_region(path, FillRule::NonZero, st)
    }
}

/// Takes the stroke out of `ap`, the appearance of `piece` (a path or compound path in text space),
/// and returns the area it paints there as a path filled with its paint, opacity, blend mode,
/// effects and overprint, with `piece`'s id. The area is as precise as the size `xf` places it at
/// needs ([`placed_stroke_region`]). `None` when `ap` has no stroke or it paints nothing.
pub(crate) fn filled_stroke<E>(piece: &Node, ap: &mut Appearance, xf: Affine, reserve: &impl Fn(usize) -> Result<(), E>) -> Result<Option<Node>, E> {
    let Some(i) = ap.items.iter().position(|i| matches!(i, AppearanceItem::Stroke(_))) else { return Ok(None) };
    let AppearanceItem::Stroke(st) = ap.items.remove(i) else { return Ok(None) };
    let Some(path) = piece.stroke_path() else { return Ok(None) };
    let path = PathData::from_bezpath(&path);
    let region = placed_stroke_region(&path, &st, xf);
    if region.is_empty() {
        return Ok(None);
    }
    reserve(1)?;
    let fill = vectorcraft_doc::FillLayer {
        source_inks: st.source_inks.clone(),
        opacity: st.opacity,
        blend: st.blend,
        effects: st.effects.clone(),
        overprint: st.overprint,
        darkened: st.darkened,
        ..vectorcraft_doc::FillLayer::new(st.paint.stroke_as_fill())
    };
    Ok(Some(Node::path(piece.id, region, Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() })))
}

/// Type as glyph outlines in document space: one path per run with the run's fill and stroke,
/// over its colour glyphs (images, art), and (when the object has its own fills/strokes) the whole
/// outline with the object's items below the characters under them and the others over them, as
/// the renderer paints them. Each run's path is placed by the type's transform, which also scales its stroke
/// weights and dashes and transforms its pattern tiles (a transform that is not a similarity puts
/// the run's stroke on a filled path over it, [`paint_type_piece`]); its unplaced gradients are first fixed to
/// the layout's bounds in text space. The object's own unplaced gradients are fixed to the
/// bounding box of those bounds in the document. The group is marked as type's outlines
/// ([`vectorcraft_doc::NodeExtras::type_outlines`]). The visible Pathfinder effects of type
/// combine its letters first, so its outlines are the shapes they leave and the group does not carry
/// them ([`Node::combines_letters`]).
pub fn outline_text(n: &Node) -> Option<Node> {
    outline_text_for(n, OutlineUse::Shapes)
}

/// [`outline_text`] for a caller that only paints it: a fill and a stroke are on paths of their own
/// where the fill needs the contours of the fonts ([`TypePaths::rows`]), unless something else takes
/// their path ([`crate::outlines_as_one_path`]).
pub fn outline_text_to_paint(n: &Node) -> Option<Node> {
    outline_text_for(n, OutlineUse::Paint)
}

/// [`outline_text`], or without `drawn` the glyph outlines to clip by, which exclude the frame, the
/// underline and strikethrough bars and the art of colour glyphs, even when the type has geometry
/// effects.
pub(crate) fn outline_text_with_frame(n: &Node, drawn: bool) -> Option<Node> {
    outline_text_for(n, if drawn { OutlineUse::Shapes } else { OutlineUse::Region })
}

/// How type is laid out when it is drawn as its outlines for the raster effects on its own fills and
/// strokes ([`has_type_row_raster`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct TypeRowLayout {
    /// Color glyphs keep their links to the inks of the characters' own paints.
    pub ink_links: bool,
    /// The map from the document to device pixels when the glyphs go on whole pixels, as those of
    /// type without such effects do ([`vectorcraft_text::TextLayout::snap_to_pixels`]).
    pub snap: Option<Affine>,
}

/// Whether type is outlined for the raster effects on its own fills and strokes.
#[derive(Clone, Copy)]
enum OutlinePaint {
    Standard,
    RowRaster(TypeRowLayout),
}

fn outline_text_for(n: &Node, made: OutlineUse) -> Option<Node> {
    outline_text_with_paint(n, made, OutlinePaint::Standard, &InstanceRowEffects::default())
}

/// The outlines of type `n` for `made`, its characters and painted frame with the effects of `rows`.
fn outline_text_with_paint(n: &Node, made: OutlineUse, paint: OutlinePaint, rows: &InstanceRowEffects) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    outline_text_art(None, n, t, (made, paint), rows, |_| Ok::<_, Infallible>(()), |_, _| Ok(None)).ok().flatten()
}

/// [`outline_text_to_paint`] with the art of the type's inline graphics as the canvas draws it
/// ([`placed_inline`]), without its marks ([`unmark_inlines`]). A graphic whose symbol `doc` lacks,
/// or that passes a limit, is left out.
pub fn outline_text_with_graphics(doc: &Document, n: &Node) -> Option<Node> {
    let mut art = outline_text_with_marked_graphics(doc, n)?;
    if matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some())) {
        unmark_inlines(&mut art);
    }
    Some(art)
}

/// [`outline_text_with_graphics`] with its marks ([`unmark_inlines`]).
fn outline_text_with_marked_graphics(doc: &Document, n: &Node) -> Option<Node> {
    outline_text_with_graphics_and_paint(doc, n, OutlinePaint::Standard)
}

fn outline_text_with_graphics_and_paint(doc: &Document, n: &Node, paint: OutlinePaint) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let rows = InstanceRowEffects::default();
    if t.runs.iter().all(|r| r.inline.is_none()) {
        return outline_text_with_paint(n, OutlineUse::Paint, paint, &rows);
    }
    let Some(frame) = InlineFrame::enter() else {
        if matches!(paint, OutlinePaint::RowRaster(TypeRowLayout { ink_links: false, .. })) {
            note_inlines_past_depth(doc, t);
        }
        return outline_text_with_paint(n, OutlineUse::Paint, paint, &rows);
    };
    outline_text_as_drawn(doc, n, &frame, (OutlineUse::Paint, paint), &rows)
}

/// [`outline_text_with_graphics`] with its marks ([`unmark_inlines`]), returning `None` if a limit
/// left inline artwork out or its geometry effects were incomplete ([`INLINES_DROPPED`]).
pub fn outline_text_with_complete_graphics(doc: &Document, n: &Node) -> Option<Node> {
    with_complete_inlines(|| outline_text_with_marked_graphics(doc, n))
}

/// [`outline_text_to_paint`] with the type's inline graphics as instances of their symbols in `doc`
/// ([`Document::inline_instance`]) where the canvas draws them: over the characters and under the
/// object's fills and strokes above them. A graphic whose symbol `doc` lacks is left out.
pub fn outline_text_with_instances(doc: &Document, n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    if t.runs.iter().all(|r| r.inline.is_none()) {
        return outline_text_to_paint(n);
    }
    let symbols = doc.symbol_boxes().quick();
    let place = |symbol: &vectorcraft_doc::Symbol, placement| Ok(Some(Arc::new(doc.inline_instance(n.id, &symbol.name, placement))));
    let rows = InstanceRowEffects::default();
    let made = (OutlineUse::Paint, OutlinePaint::Standard);
    outline_text_art(Some(&symbols), n, &doc.inline_resolved(t), made, &rows, |_| Ok::<_, Infallible>(()), place).ok().flatten()
}

/// The outlines of type `n` for `made` with the art of its inline graphics ([`placed_inline`]) where
/// the canvas draws them: over the characters and under the object's fills and strokes above them.
/// `frame` counts that art. The characters, the painted frame and the art of the graphics get the
/// effects of `rows`.
fn outline_text_as_drawn(
    doc: &Document,
    n: &Node,
    frame: &InlineFrame,
    (made, paint): (OutlineUse, OutlinePaint),
    rows: &InstanceRowEffects,
) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let symbols = doc.symbol_boxes().quick();
    let place = |symbol: &vectorcraft_doc::Symbol, placement| {
        let mut graphic = placed_inline(&symbols, n, symbol, placement, frame, made);
        if let Some(graphic) = &mut graphic {
            rows.apply_to_art(Some(doc), graphic);
        }
        Ok(graphic.map(Arc::new))
    };
    outline_text_art(Some(&symbols), n, &doc.inline_resolved(t), (made, paint), rows, |_| Ok::<_, Infallible>(()), place).ok().flatten()
}

/// The art of `symbol` that an inline graphic of type `n` shows, placed by `placement`, as a
/// group of plain art marked [`vectorcraft_doc::NodeExtras::inline_art`], whose objects count the
/// images around `n` ([`count_images_around`]): the
/// symbol instances and live objects in it given as their art ([`inline_member_art`], the live
/// objects reshaped by their own geometry effects), the type in it outlined and its members' own
/// geometry effects applied. Remove cycle edges back to `symbol`, preserving clipping paths and
/// the instances in them. Other unresolved instances may stay as they are. [`inline_member_art`]
/// records visible unresolved instances it removes as dropped, except at cycle edges. Charge the source art to
/// `frame` before placement and deduct frame charges made during evaluation from the final growth.
/// `None` when the art has more objects than `frame`, the placement limit
/// ([`vectorcraft_doc::live::reserve_placement_work`]) or the symbol art limit
/// ([`SYMBOL_ART_MAX_NODES`]) takes; the placement limit, for the art of a symbol instance in it,
/// leaves the instance's art out. A live object that would make more objects than live evaluation
/// takes ([`vectorcraft_doc::live::generation_refusals`]) is drawn empty. The images in the graphic
/// that take their own effects share one total ([`crate::group::PlacedTotal`]), and one that total has
/// no room for keeps its effects and makes the graphic incomplete. An instance whose art its
/// symbol's 9-slice guides would cut into more than [`vectorcraft_doc::MAX_SYMBOL_NODES`] objects
/// is not given as its art, and neither is one nested more than
/// [`vectorcraft_doc::depth::MAX_DEPTH`] symbols deep below `symbol`. Type at the inline depth limit
/// keeps its glyph outlines. Artwork left out by any of these limits records a dropped graphic
/// ([`INLINES_DROPPED`]).
fn placed_inline(
    symbols: &SymbolBoxes,
    n: &Node,
    symbol: &vectorcraft_doc::Symbol,
    placement: InlinePlacement,
    frame: &InlineFrame,
    made: OutlineUse,
) -> Option<Node> {
    let _painted = PaintedType::members(made);
    let doc = Some(symbols.document());
    let art = &*symbol.art;
    // A spent frame takes nothing more, so the art is not counted for it.
    let source = if frame.take(0) { art.count_with_masks() } else { usize::MAX };
    if !frame.take(source as u64) || !vectorcraft_doc::live::reserve_placement_work(|| source) {
        INLINES_DROPPED.set(true);
        return None;
    }
    let before_expansion = INLINES.get().1;
    let mut placed = art.clone();
    // The canvas draws an inline graphic whatever the visibility of its symbol's art.
    placed.visible = true;
    count_images_around(&mut placed, n);
    placement.place(&mut placed);
    let nodes = SymbolNodes::with_drawn_instances();
    // `shown` starts with the graphic's own symbol, which finds the cycles back to it. The depth
    // limit counts the symbols nested in it, so the names given to `resolved` leave it out.
    let inside = std::slice::from_ref(&symbol.name);
    let shown = RefCell::new(inside.to_vec());
    let member = |m: &Node| inline_member_art(symbols, m, &nodes, &shown, frame);
    let mut graphic = Node::group(n.id, vec![Arc::new(placed)]);
    // What the live objects in the graphic draw and its other members share one total of placed art.
    let _total = crate::group::PlacedTotal::enter();
    // `member` gives the symbol instances in it as art, whatever effects are around the type.
    let _instances = ReshapedInstances::leave();
    let graphic = crate::group::in_symbols(inside, || {
        noting_refusals(true, || {
            let prepass = live_effects_as_drawn(doc, &mut graphic, &member, &nodes, frame, true);
            (prepass && !nodes.spent()).then(|| resolved(doc, doc, &graphic, &member, &nodes, &[], None))
        })
    });
    // Symbol art past its limit stays a live instance, which the type's effects do not reach. The
    // frame is spent too, so the type's other graphics are not built only to be left out.
    if nodes.spent() {
        frame.take(u64::MAX);
        INLINES_DROPPED.set(true);
        return None;
    }
    let mut graphic = graphic?;
    if !frame.take(0) || !vectorcraft_doc::live::reserve_placement_work(|| 0) {
        INLINES_DROPPED.set(true);
        return None;
    }
    remove_unresolved_instances(&mut graphic, inside, false, true);
    noting_refusals(true, || {
        outline_nested_text(doc, &mut graphic, false);
        crate::group::members_as_drawn(doc, &mut graphic);
    });
    // Nested graphics and the prepass have already charged this frame for their art.
    let charged = INLINES.get().1.saturating_sub(before_expansion);
    let growth = graphic.count_with_masks().saturating_sub(source) as u64;
    if !frame.take(growth.saturating_sub(charged)) {
        INLINES_DROPPED.set(true);
        return None;
    }
    graphic.extras_mut().inline_art = true;
    Some(graphic)
}

/// Give `m` as art when evaluating an inline graphic ([`placed_inline`]). Outline type, including
/// its inline graphics as deep as [`InlineFrame`] allows. For a symbol instance that passes fill
/// or stroke effects to art with nested instances, use [`instance_as_art`] so the instance's own
/// effects run before nested resolution. Use the same order when the copies of a Transform effect
/// carry raster effects of the instance's own ([`copied_raster_at`]) and it is not in perspective,
/// or when neither a live object with visible geometry effects nor early nested resolution calls
/// for placing first.
/// On this path, visible live objects with geometry effects are evaluated without their own
/// effects. Record incomplete artwork ([`INLINES_DROPPED`]) for these objects when the instance
/// is visible. The instance draws the symbol regardless of the definition root's visibility.
/// When nested resolution follows geometry effects other than Transform, record incomplete
/// artwork only if a visible nested instance refers to a symbol outside `shown`. Transform
/// passes to nested instances through [`transform_placed`].
///
/// When placing first, apply live objects' geometry effects ([`live_effects_as_drawn`]). Resolve
/// nested instances early only when `m` has a geometry effect other than Transform, has no
/// visible Transform effect that makes copies, and passes the dependency scan
/// ([`eager_symbol_depth`]). Then apply `m`'s effects in place. Keeping nested instances
/// through a copying Transform lets [`copy_placed`] give each copy its own compositing.
/// If the geometry check fails, record incomplete artwork and use unchecked art.
/// Both paths keep the current symbol in `shown` during nested resolution. Remove cycle edges,
/// including at the root. Early resolution also removes other unresolved instances and records
/// visible removals as dropped. Preserve instances used as clipping paths on both paths.
///
/// Use a local counter for the prepass and nested resolution so [`art_of`] charges the returned
/// art to `nodes` once. If the local counter is spent, mark `nodes` spent and return `None`.
/// On both paths, charge the source art, including masks, to `frame` when it holds a nested
/// instance or a live object with geometry effects. This bounds the work even if little art
/// remains after evaluation. On both paths, reserve any additional 9-slice work against the
/// shared placement budget before building the pieces.
/// `shown` holds the graphic's own symbol and the symbols around `m` in it, outermost first.
/// Return `None` for a missing symbol or a symbol already in `shown`.
/// A symbol nested more than [`vectorcraft_doc::depth::MAX_DEPTH`] deep below the graphic's own
/// ([`note_inline_instance_past_depth`]), or a refusal by `frame`, the shared placement work limit,
/// or the 9-slice placement limit also returns `None` and records a dropped graphic
/// ([`INLINES_DROPPED`]).
fn inline_member_art(symbols: &SymbolBoxes, m: &Node, nodes: &SymbolNodes, shown: &RefCell<Vec<String>>, frame: &InlineFrame) -> Option<Node> {
    let around = shown.borrow().clone();
    crate::group::in_symbols(&around, || crate::group::in_symbol_of(m, || inline_member_art_inside(symbols, m, nodes, shown, frame)))
}

/// [`inline_member_art`], inside the art of `m`'s symbol and of those in `shown`
/// ([`crate::group::in_symbols`]).
fn inline_member_art_inside(symbols: &SymbolBoxes, m: &Node, nodes: &SymbolNodes, shown: &RefCell<Vec<String>>, frame: &InlineFrame) -> Option<Node> {
    if nodes.spent() || !frame.take(0) {
        return None;
    }
    let doc = Some(symbols.document());
    let _type_shapes = TypeOnOnePath::in_members_of(m);
    let made = PaintedType::outlines(m);
    match &m.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            if shown.borrow().contains(symbol) {
                return None;
            }
            // The graphic's own symbol, the first in `shown`, does not count.
            if shown.borrow().len() > vectorcraft_doc::depth::MAX_DEPTH {
                note_inline_instance_past_depth();
                return None;
            }
            let art = &*symbols.symbol(symbol)?.art;
            let mut source_count = 0;
            if !vectorcraft_doc::live::reserve_placement_work(|| {
                source_count = art.count_with_masks();
                source_count
            }) {
                INLINES_DROPPED.set(true);
                return None;
            }
            let art = vectorcraft_doc::symbol_overrides::instance_art(art, m);
            let mut holds_nested_instance = false;
            let mut holds_live_effects = false;
            let transfers_rows = has_item_geometry(m) || has_instance_row_raster(m);
            art.walk(&mut |c| {
                holds_nested_instance |= matches!(c.kind, NodeKind::SymbolInstance { .. });
                holds_live_effects = holds_live_effects || has_live_geometry_effects(c);
            });
            if (holds_nested_instance || holds_live_effects) && !frame.take(art.count_with_masks() as u64) {
                INLINES_DROPPED.set(true);
                return None;
            }
            let resolve_nested = holds_nested_instance
                && !transfers_rows
                && geometry_effects(m).iter().any(|e| e.id != "distort.transform")
                && !geometry_makes_copies(&m.appearance.effects)
                && eager_symbol_depth(symbols, symbol, &shown.borrow(), 0, &mut HashMap::new(), &mut 0).is_some();
            // The copies carry raster effects of the instance's own, not only crop marks or those of its fill or stroke.
            let carries_own = copied_raster_at(m).is_some_and(|t| m.appearance.effects.iter().take(t).any(crate::raster::paints_on_copies));
            let place_first =
                !(transfers_rows && holds_nested_instance) && (holds_live_effects || resolve_nested) && (!carries_own || m.projection().is_some());
            let own = SymbolNodes::with_drawn_instances();
            let member = |c: &Node| inline_member_art(symbols, c, &own, shown, frame);
            if !place_first {
                if m.visible
                    && holds_live_effects
                    && (has_live_geometry_effects(&art) || art.children().into_iter().flatten().any(|c| visible_live_geometry_effects(c)))
                {
                    INLINES_DROPPED.set(true);
                }
                shown.borrow_mut().push(symbol.clone());
                let art = as_art(doc, m, Some(&art));
                if art.is_none() {
                    // The 9-slice guides would cut the art into too many objects.
                    INLINES_DROPPED.set(true);
                }
                let art = art.map(|art| {
                    let mut holds_instance = false;
                    art.walk(&mut |c| holds_instance |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
                    if !holds_instance {
                        return art;
                    }
                    let inside = shown.borrow().clone();
                    if geometry_effects(m).iter().any(|e| e.id != "distort.transform") && has_visible_non_cycle_instance(&art, &inside) {
                        INLINES_DROPPED.set(true);
                    }
                    // Wrap the result so resolution and removal can reach an instance at its root.
                    let (id, name, visible) = (art.id, art.name.clone(), art.visible);
                    let (opacity, blend, isolate) = (art.opacity, art.blend, art.isolate);
                    let wrapped = Node::group(id, vec![Arc::new(art)]);
                    let mut wrapped = resolved(doc, doc, &wrapped, &member, &own, &inside[1..], None);
                    remove_unresolved_instances(&mut wrapped, &inside, false, m.visible);
                    let child = match &mut wrapped.kind {
                        NodeKind::Group { children, .. } if children.len() == 1 => children.pop(),
                        _ => None,
                    };
                    let mut art = child.map_or(wrapped, Arc::unwrap_or_clone);
                    (art.id, art.name, art.visible) = (id, name, visible);
                    (art.opacity, art.blend, art.isolate) = (opacity, blend, isolate);
                    art
                });
                shown.borrow_mut().pop();
                if own.spent() {
                    nodes.spend();
                    return None;
                }
                return art;
            }
            let Some(mut art) = place_as_written(symbols.document(), symbol, &art, *xf, || source_count) else {
                INLINES_DROPPED.set(true);
                return None;
            };
            art.visible = true;
            shown.borrow_mut().push(symbol.clone());
            // A 9-slice placement can create pieces beyond those already charged as source art.
            let source_charged = symbols.document().symbol_nine_slice(symbol).is_none();
            // The raster effects in the art then go through the instance's own Transform effects.
            let later = later_effects_of(m);
            let prepass = live_effects_as_drawn(doc, &mut art, &member, &own, frame, source_charged);
            if !prepass || own.spent() {
                shown.borrow_mut().pop();
                if own.spent() {
                    nodes.spend();
                }
                return None;
            }
            let mut holds_instance = false;
            art.walk(&mut |c| holds_instance |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
            let art = if holds_instance {
                // Wrap the art so resolution and removal can reach an instance at its root.
                let (id, visible) = (art.id, art.visible);
                let mut wrapped = Node::group(art.id, vec![Arc::new(art)]);
                let inside = shown.borrow().clone();
                if resolve_nested {
                    wrapped = resolved(doc, doc, &wrapped, &member, &own, &inside[1..], None);
                }
                remove_unresolved_instances(&mut wrapped, &inside, resolve_nested, m.visible);
                if !resolve_nested
                    && geometry_effects(m).iter().any(|e| e.id != "distort.transform")
                    && has_visible_non_cycle_instance(&wrapped, &inside)
                {
                    INLINES_DROPPED.set(true);
                }
                // Resolution replaces the group's child in place, and removal may empty it.
                wrapped.children_mut().and_then(Vec::pop).map(|child| {
                    let mut child = Arc::unwrap_or_clone(child);
                    (child.id, child.visible) = (id, visible);
                    child
                })
            } else {
                Some(art)
            };
            drop(later);
            shown.borrow_mut().pop();
            if own.spent() {
                nodes.spend();
                return None;
            }
            let Some(art) = art else {
                // Return empty art so the removed root instance is not left live.
                return Some(dressed(Node::group(m.id, vec![]), m));
            };
            // The instance's own effects then reshape the placed art where it is.
            let mut in_place = m.clone();
            if let NodeKind::SymbolInstance { xf, .. } = &mut in_place.kind {
                *xf = Affine::IDENTITY;
            }
            let before_placed = crate::group::PlacedTotal::placed();
            let before_nested = crate::bake::nested_counts();
            let mut complete = true;
            let result = as_art_opts(
                None,
                doc,
                &in_place,
                Some(&art),
                &outline_text,
                (nodes, &[], None),
                (false, Some(&mut complete), OutlinePaint::Standard),
            );
            if complete {
                return result;
            }
            crate::group::PlacedTotal::restore(before_placed);
            crate::bake::restore_nested(before_nested);
            INLINES_DROPPED.set(true);
            as_art_with(None, doc, &in_place, Some(&art), &outline_text, nodes)
        }
        NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => match InlineFrame::enter() {
            Some(nested) => outline_text_as_drawn(symbols.document(), m, &nested, (made, OutlinePaint::Standard), &InstanceRowEffects::default()),
            None => {
                note_inlines_past_depth(symbols.document(), t);
                outline_text_for(m, made)
            }
        },
        _ => outline_text_for(m, made),
    }
}

/// The deepest nesting below `symbol`. Treat a symbol in `shown` as a leaf of depth 0 without
/// scanning its definition because resolution stops at that cycle edge.
/// Return `None` for cycles on the current scan path, 9-slice scaling, excessive depth, or more
/// than [`SYMBOL_ART_MAX_NODES`] nodes visited. Count nodes walked across symbol definitions in
/// `visited`, scanning each definition at most once using `depths`. An entry of `None` in
/// `depths` marks a symbol on the current scan path.
fn eager_symbol_depth<'a>(
    symbols: &SymbolBoxes<'a>,
    symbol: &str,
    shown: &[String],
    depth: usize,
    depths: &mut HashMap<&'a str, Option<usize>>,
    visited: &mut u64,
) -> Option<usize> {
    use std::ops::ControlFlow::{Break, Continue};
    use vectorcraft_doc::depth::MAX_DEPTH;

    if depth >= MAX_DEPTH {
        return None;
    }
    if shown.iter().any(|ancestor| ancestor == symbol) {
        return Some(0);
    }
    if let Some(&nested) = depths.get(symbol) {
        return nested.filter(|nested| depth + nested < MAX_DEPTH);
    }
    if symbols.document().symbol_nine_slice(symbol).is_some() {
        return None;
    }
    let Some(definition) = symbols.symbol(symbol) else { return Some(0) };
    depths.insert(definition.name.as_str(), None);
    let mut names = vec![];
    if let Break(()) = definition.art.try_walk(&mut |c| {
        *visited += 1;
        if *visited > SYMBOL_ART_MAX_NODES {
            return Break(());
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            names.push(symbol.as_str());
        }
        Continue(())
    }) {
        return None;
    }
    let mut deepest = 0;
    for name in names {
        deepest = deepest.max(1 + eager_symbol_depth(symbols, name, shown, depth + 1, depths, visited)?);
    }
    depths.insert(definition.name.as_str(), Some(deepest));
    Some(deepest)
}

/// Does `art` contain a visible instance of a symbol outside `inside`, with no hidden ancestor in `art`?
/// Instances in a clipping path draw nothing and do not count.
fn has_visible_non_cycle_instance(art: &Node, inside: &[String]) -> bool {
    let clip = art.clipping_path_index();
    let mut members = art.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip);
    art.visible
        && (matches!(&art.kind, NodeKind::SymbolInstance { symbol, .. } if !inside.contains(symbol))
            || members.any(|(_, c)| has_visible_non_cycle_instance(c, inside)))
}

/// Remove instances of symbols in `inside` under `art`. The canvas also leaves out these cycle
/// edges. If `remove_all` is true, remove other unresolved instances too and record visible ones
/// as dropped artwork ([`INLINES_DROPPED`]). Preserve the clipping path of a clipping group or layer
/// with everything in it, where instances add nothing to the region, and any child marked as a
/// clipping path. `visible` starts with the instance's visibility and tracks visibility through
/// enclosing members.
fn remove_unresolved_instances(art: &mut Node, inside: &[String], remove_all: bool, visible: bool) {
    let clip = art.clipping_path_index();
    let Some(children) = art.children_mut() else { return };
    for (_, c) in children.iter_mut().enumerate().filter(|(i, c)| Some(*i) != clip && c.children().is_some()) {
        let visible = visible && c.visible;
        remove_unresolved_instances(Arc::make_mut(c), inside, remove_all, visible);
    }
    let mut at = 0..children.len();
    children.retain(|c| {
        if at.next() == clip && clip.is_some() || c.is_clipping_path() {
            return true;
        }
        let NodeKind::SymbolInstance { symbol, .. } = &c.kind else { return true };
        if inside.contains(symbol) {
            return false;
        }
        if remove_all && visible && c.visible {
            INLINES_DROPPED.set(true);
        }
        !remove_all
    });
}

fn has_live_geometry_effects(n: &Node) -> bool {
    vectorcraft_doc::live::is_live(n) && !geometry_effects(n).is_empty()
}

/// Does this visible subtree contain a live object with geometry effects?
fn visible_live_geometry_effects(n: &Node) -> bool {
    n.visible && (has_live_geometry_effects(n) || n.children().into_iter().flatten().any(|c| visible_live_geometry_effects(c)))
}

/// Check `n` itself and recurse through visible members of groups and layers. Use [`as_art_opts`]
/// to replace live objects that have visible geometry effects of their own with their reshaped
/// art. Give symbol instances and type as their art through `outline` and charge symbol art to
/// `nodes`. Symbol instances in a clipping path, which add nothing to its region, stay, and a placed
/// document with geometry effects there becomes the path of its frame with those effects, which then
/// apply once, as a path's do.
/// The result keeps a blend's knockout setting, except that On becomes Off if its steps show no
/// knockout; the art of another live object never knocks itself out. Before building another
/// replacement, charge `frame` for the replacement's node count, including masks. If
/// `source_charged` is true, count only growth over the source subtree for a replacement.
/// A bending Warp on a live object whose expanded art contains a masked image records incomplete
/// inline artwork ([`INLINES_DROPPED`]).
/// Keep live objects with visible 3D effects intact and record incomplete artwork when they also
/// have visible geometry effects, so the prepass preserves the original effect order.
/// Record incomplete artwork when a visible live object has a visible live descendant with
/// geometry effects, whether or not the outer object has effects of its own.
/// When the checked effect pass reports incomplete artwork, record it to prevent Expand
/// Appearance. Before rebuilding with [`as_art_with`], restore the previous symbol art count
/// if it was within the limit, the previous count of placed art
/// ([`crate::group::PlacedTotal::placed`]), the previous counts of nested symbol art in an export
/// ([`crate::bake::nested_counts`]) and the previous object count for `frame`. Any limit refusal
/// recorded in [`INLINES_DROPPED`] stays recorded. If the unchecked pass returns `None`, keep the
/// live object and charge for its source subtree, including masks. Deduct the frame
/// charges from the pass used for drawing from the final count.
/// Returns `false` and records incomplete inline artwork when a limit stops the prepass.
fn live_effects_as_drawn(
    doc: Option<&Document>,
    n: &mut Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
    frame: &InlineFrame,
    source_charged: bool,
) -> bool {
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    if n.visible && vectorcraft_doc::live::is_live(n) && n.children().into_iter().flatten().any(|c| visible_live_geometry_effects(c)) {
        INLINES_DROPPED.set(true);
    }
    if has_live_geometry_effects(n) {
        if nodes.region.get()
            && let Some(framed) = n.placed_frame()
        {
            *n = framed;
            return true;
        }
        if crate::has_solid(n) || crate::has_revolve(n) {
            INLINES_DROPPED.set(true);
            return true;
        }
        let before_expansion = INLINES.get().1;
        let before_nodes = nodes.count();
        let before_placed = crate::group::PlacedTotal::placed();
        let before_nested = crate::bake::nested_counts();
        let mut complete = true;
        let art = as_art_opts(doc, doc, n, None, outline, (nodes, &[], None), (false, Some(&mut complete), OutlinePaint::Standard));
        let art = if complete {
            art
        } else {
            nodes.restore(before_nodes);
            crate::group::PlacedTotal::restore(before_placed);
            crate::bake::restore_nested(before_nested);
            let (frames, _) = INLINES.get();
            INLINES.set((frames, before_expansion));
            INLINES_DROPPED.set(true);
            as_art_with(doc, doc, n, None, outline, nodes)
        };
        let charged = INLINES.get().1.saturating_sub(before_expansion);
        let count = match art.as_ref() {
            Some(art) => {
                let source = if source_charged { n.count_with_masks() } else { 0 };
                art.count_with_masks().saturating_sub(source)
            }
            None if !complete => n.count_with_masks(),
            None => 0,
        } as u64;
        if !frame.take(count.saturating_sub(charged)) || !vectorcraft_doc::live::reserve_placement_work(|| 0) || nodes.spent() {
            INLINES_DROPPED.set(true);
            return false;
        }
        if let Some(mut art) = art {
            if geometry_effects(n).iter().any(|e| {
                e.id.strip_prefix("warp.").and_then(crate::warp::WarpStyle::from_id).is_some()
                    && crate::warp::bends(&e.id, &merged_params(&e.id, &e.params))
            }) && has_masked_image(&art)
            {
                INLINES_DROPPED.set(true);
            }
            art.knockout = live_knockout(n, &art);
            *n = art;
        }
        return true;
    }
    let _later = later_effects_of(n);
    let clip = n.clipping_path_index();
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &mut n.kind else { return true };
    children.iter_mut().enumerate().filter(|(_, c)| c.visible).all(|(i, c)| {
        let mut holds = false;
        c.walk(&mut |m| holds |= has_live_geometry_effects(m));
        let region = nodes.region.get() || Some(i) == clip;
        !holds || nodes.in_region(region, || live_effects_as_drawn(doc, Arc::make_mut(c), outline, nodes, frame, source_charged))
    })
}

/// Run `f`, which evaluates art that is in an inline graphic when `inline` is set, and record a
/// dropped graphic ([`INLINES_DROPPED`]) when live evaluation left some of that art out
/// ([`vectorcraft_doc::live::generation_refusals`]).
fn noting_refusals<T>(inline: bool, f: impl FnOnce() -> T) -> T {
    let before = vectorcraft_doc::live::generation_refusals();
    let out = f();
    if inline && vectorcraft_doc::live::generation_refusals() != before {
        INLINES_DROPPED.set(true);
    }
    out
}

thread_local! {
    /// How many [`InlineFrame`]s are held, one inside another, and how many objects of inline
    /// graphics they have taken since the outermost one was entered.
    static INLINES: Cell<(u32, u64)> = const { Cell::new((0, 0)) };
    /// How many objects of inline graphics were made only to count the anchors of copies since the
    /// outermost [`InlineFrame`] was entered ([`resolved`]).
    static MEASURED_INLINES: Cell<u64> = const { Cell::new(0) };
    /// Whether a limit left the art of an inline graphic, or of a symbol instance or linked opacity
    /// mask in one, out ([`placed_inline`], [`inline_member_art`], [`noting_refusals`],
    /// [`note_inlines_past_depth`], [`note_inline_instance_past_depth`], [`note_inline_art_left`]),
    /// visible unresolved symbol artwork was removed ([`remove_unresolved_instances`]), or a
    /// geometry effect on inline artwork was skipped, unchecked or incomplete ([`Step::run`],
    /// [`inline_member_art`], [`live_effects_as_drawn`]), since [`with_complete_inlines`] last
    /// cleared it.
    static INLINES_DROPPED: Cell<bool> = const { Cell::new(false) };
    /// How many times the depth limit of nested symbols left a symbol instance in an inline graphic
    /// as it was ([`note_inline_instance_past_depth`]).
    static INSTANCES_PAST_DEPTH: Cell<u64> = const { Cell::new(0) };
}

/// The number of inline graphics frames held on this thread.
pub fn inline_graphics_held() -> u32 {
    INLINES.get().0
}

/// Inline art counts before an evaluation that may be discarded.
#[derive(Clone, Copy)]
pub(crate) struct InlineCounts((u32, u64), bool, u64, u64);

pub(crate) fn inline_counts() -> InlineCounts {
    InlineCounts(INLINES.get(), INLINES_DROPPED.get(), INSTANCES_PAST_DEPTH.get(), MEASURED_INLINES.get())
}

/// Put back `counts` ([`inline_counts`]) from before an evaluation that was dropped.
pub(crate) fn set_inline_counts(counts: InlineCounts) {
    INLINES.set(counts.0);
    INLINES_DROPPED.set(counts.1);
    INSTANCES_PAST_DEPTH.set(counts.2);
    MEASURED_INLINES.set(counts.3);
}

/// At the depth limit, only graphics that would have been placed count as dropped.
fn note_inlines_past_depth(doc: &Document, t: &TextObject) {
    let t = doc.inline_resolved(t);
    if !vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).inlines.is_empty() {
        INLINES_DROPPED.set(true);
    }
}

/// Record a dropped graphic ([`INLINES_DROPPED`]) for a symbol instance at the depth limit of nested
/// symbols, when it is in an inline graphic being placed ([`InlineFrame`]), and count it
/// ([`INSTANCES_PAST_DEPTH`]).
fn note_inline_instance_past_depth() {
    if INLINES.get().0 > 0 {
        INSTANCES_PAST_DEPTH.set(INSTANCES_PAST_DEPTH.get().wrapping_add(1));
    }
    note_inline_art_left(|| true);
}

/// Record a dropped graphic ([`INLINES_DROPPED`]) when an inline graphic is being placed
/// ([`InlineFrame`]) and `left` finds art in it that a limit left as it was.
pub(crate) fn note_inline_art_left(left: impl FnOnce() -> bool) {
    if INLINES.get().0 > 0 && !INLINES_DROPPED.get() && left() {
        INLINES_DROPPED.set(true);
    }
}

/// The inline graphics of one type object being placed ([`placed_inline`]). Type in the art of an
/// inline graphic has its own inside it, as deep as the canvas draws them
/// ([`vectorcraft_doc::MAX_INLINE_DEPTH`]), and together they hold at most [`SYMBOL_ART_MAX_NODES`]
/// objects.
struct InlineFrame;

impl InlineFrame {
    /// Enter one more level. `None` when [`vectorcraft_doc::MAX_INLINE_DEPTH`] are held. The
    /// outermost level starts the count of objects again.
    fn enter() -> Option<Self> {
        let (frames, objects) = INLINES.get();
        if frames >= vectorcraft_doc::MAX_INLINE_DEPTH {
            return None;
        }
        INLINES.set((frames + 1, if frames == 0 { 0 } else { objects }));
        if frames == 0 {
            MEASURED_INLINES.set(0);
        }
        Some(Self)
    }

    /// Count `objects` more: `false` once they would pass [`SYMBOL_ART_MAX_NODES`], and from then on.
    fn take(&self, objects: u64) -> bool {
        let (frames, taken) = INLINES.get();
        let total = taken.saturating_add(objects);
        let fits = total <= SYMBOL_ART_MAX_NODES;
        INLINES.set((frames, if fits { total } else { u64::MAX }));
        fits
    }
}

impl Drop for InlineFrame {
    fn drop(&mut self) {
        let (frames, objects) = INLINES.get();
        INLINES.set((frames.saturating_sub(1), objects));
    }
}

thread_local! {
    /// How many [`ShapeSources`] are held, and how many objects have been numbered while one was.
    static SHAPE_SOURCES: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
}

/// While held, the shapes that evaluating art on this thread makes are marked with the type object, or
/// the path without a fill, that they outline and with whether they draw only strokes
/// ([`vectorcraft_doc::NodeExtras::shape_source`]).
pub(crate) struct ShapeSources;

impl ShapeSources {
    pub(crate) fn mark() -> Self {
        let (held, objects) = SHAPE_SOURCES.get();
        SHAPE_SOURCES.set((held.saturating_add(1), objects));
        Self
    }

    fn held() -> bool {
        SHAPE_SOURCES.get().0 > 0
    }

    /// The number of the next object, or `None` when shapes are not marked.
    pub(crate) fn next_object() -> Option<u32> {
        let (held, objects) = SHAPE_SOURCES.get();
        if held == 0 {
            return None;
        }
        SHAPE_SOURCES.set((held, objects.wrapping_add(1)));
        Some(objects)
    }
}

impl Drop for ShapeSources {
    fn drop(&mut self) {
        let (held, objects) = SHAPE_SOURCES.get();
        SHAPE_SOURCES.set((held.saturating_sub(1), objects));
    }
}

/// Mark `art` and all its members as made from the object numbered `object` when it is given, and with
/// `stroke` as drawing only strokes. Shapes already marked as strokes stay marked so.
pub(crate) fn mark_source(art: &mut Node, object: Option<u32>, stroke: bool) {
    let had = art.extras().shape_source;
    let stroke = stroke || had.is_some_and(|s| s.stroke);
    let object = object.or(had.and_then(|s| s.object));
    art.extras_mut().shape_source = Some(vectorcraft_doc::ShapeSource { object, stroke });
    for c in art.children_mut().into_iter().flatten() {
        mark_source(Arc::make_mut(c), object, stroke);
    }
}

/// While a [`ShapeSources`] is held, mark `art` as made from what `from` is marked with, and with
/// `stroke` as drawing only strokes.
pub(crate) fn keep_source(art: &mut Node, from: Option<&Node>, stroke: bool) {
    let had = from.and_then(|n| n.extras().shape_source);
    if ShapeSources::held() && (stroke || had.is_some()) {
        mark_source(art, had.and_then(|s| s.object), stroke || had.is_some_and(|s| s.stroke));
    }
}

/// Does a fill in `items` paint?
pub(crate) fn paints_a_fill(items: &[AppearanceItem]) -> bool {
    items.iter().any(|i| i.is_fill() && crate::paints(i))
}

/// Outline type with its painted frame and give each inline graphic to `place_inline`,
/// with the text renderer's placement. Share the symbol lookup and inline bounds across placements.
/// Reserve generated artwork before retaining it. Stop on a reservation or placement error.
pub fn outline_text_with_inlines<E>(
    symbols: &SymbolBoxes,
    bounds: &InlineBounds,
    n: &Node,
    rows: &InstanceRowEffects,
    reserve: impl Fn(usize) -> Result<(), E>,
    mut place_inline: impl FnMut(&Node, InlinePlacement) -> Result<Option<Arc<Node>>, E>,
) -> Result<Option<Node>, E> {
    let NodeKind::Text(t) = &n.kind else { return Ok(None) };
    let place = |symbol: &vectorcraft_doc::Symbol, placement| place_inline(&symbol.art, placement);
    outline_text_art(Some(symbols), n, &bounds.resolve(t), (OutlineUse::Print, OutlinePaint::Standard), rows, reserve, place)
}

/// Split `piece` into paths for [`TypePaths::rows`], placed by `xf`, when its fills need their own
/// contours. Keep the stroke path and all its rows together when an effect of one reads the others.
/// `reserve` is charged for the paths past the first.
fn row_pieces<E>(piece: Node, paths: &TypePaths, xf: Affine, reserve: &impl Fn(usize) -> Result<(), E>) -> Result<Vec<Arc<Node>>, E> {
    if reads_sibling_rows(&piece.appearance.items) {
        return Ok(vec![Arc::new(piece)]);
    }
    let rows = paths.rows(&piece.appearance.items);
    if matches!(rows.as_slice(), [(path, _)] if std::ptr::eq(*path, paths.stroke())) {
        drop(rows);
        return Ok(vec![Arc::new(piece)]);
    }
    if rows.len() > 1 {
        reserve(rows.len() - 1)?;
    }
    let part = |(path, items): (&kurbo::BezPath, &[AppearanceItem])| {
        let appearance = Appearance { items: items.to_vec(), ..Default::default() };
        let mut part = Node::path(piece.id, PathData::from_bezpath(path).transformed(xf), appearance);
        keep_source(&mut part, None, !paints_a_fill(items));
        Arc::new(part)
    };
    Ok(rows.into_iter().map(part).collect())
}

/// Give `piece`, a shape of type in the paint of its run, and `stroke`, the area that the run's stroke
/// paints when it is a path of its own, the effects that `rows` give fills and strokes. `print`: the
/// outlines are for [`OutlineUse::Print`].
fn dress_run_piece((piece, stroke): (&mut Node, &mut Option<Node>), rows: &InstanceRowEffects, print: bool) {
    for item in piece.appearance.items.iter_mut().filter(|item| crate::paints(item)) {
        let row = if matches!(item, AppearanceItem::Fill(_)) { &rows.fill } else { &rows.stroke };
        item.effects_mut().extend_from_slice(row);
    }
    // A stroke outlined for a nonuniform placement is now a filled path, but it still
    // receives the effects of the original stroke row.
    if let Some(stroke) = stroke {
        keep_source(stroke, None, true);
        if print || marks_character_strokes() {
            stroke.extras_mut().outlined_text_stroke = true;
        }
        for item in stroke.appearance.items.iter_mut().filter(|item| crate::paints(item)) {
            item.effects_mut().extend_from_slice(&rows.stroke);
        }
    }
}

/// The outlines that [`outline_text_art`] makes the art of type from.
struct LetterOutlines {
    /// The paths of each run, in text space ([`collect_glyph_outlines`]). Empty when `combined` has an
    /// outline in their place, as is `all`.
    runs: Vec<TypePaths>,
    /// The paths of all runs together, in text space.
    all: TypePaths,
    /// Does an Outline Stroke effect of the type or around it take the paths?
    outlines: bool,
    /// What the type's Pathfinder effects make of the letters.
    combined: Option<CombinedLetters>,
}

impl LetterOutlines {
    /// `drawn`: the outlines are not those to clip by, which have no underline and strikethrough bars
    /// and which the Pathfinder effects of the type do not combine.
    fn new<E>(
        n: &Node,
        t: &TextObject,
        (db, layout): (&vectorcraft_text::FontDb, &vectorcraft_text::TextLayout),
        drawn: bool,
        reserve: &impl Fn(usize) -> Result<(), E>,
    ) -> Result<Self, E> {
        let combined = if drawn { combined_letters(n, t, layout, db) } else { None };
        let outlines = outlines_stroke(&n.appearance.effects) || OutlinedMembers::on();
        // The combined shapes have no contours that overlap inside them.
        if combined.as_ref().is_some_and(|letters| letters.outline.is_some()) {
            return Ok(Self { runs: vec![], all: TypePaths::default(), outlines, combined });
        }
        // Hidden strokes keep the weights that an Outline Stroke effect takes ([`try_paint_run_piece`]).
        let hidden = n.extras().hidden_text_strokes;
        // Type clips by the contours of its fonts. An Outline Stroke effect takes the outside of its letters.
        let outside = drawn || outlines;
        let stroked = |style: &vectorcraft_doc::CharStyle| outside && (style.has_stroke() || (hidden && style.stroke_width > 0.0));
        let (below, above) = n.appearance.split_contents();
        let own_stroked =
            if outlines { follows_a_stroke(&n.appearance.items, true) } else { follows_a_stroke(below, false) || follows_a_stroke(above, false) };
        let (runs, all) = collect_glyph_outlines(t, db, layout, (stroked, outside && own_stroked), drawn, reserve)?;
        Ok(Self { runs, all, outlines, combined })
    }

    /// The paths of run `i`, when it has any.
    fn run(&self, i: usize) -> Option<&TypePaths> {
        self.runs.get(i).filter(|paths| !paths.is_empty())
    }

    /// `items`, fills and strokes of type `id` itself, those below its characters or those above, on the
    /// outline of all its letters placed by `xf`. Unplaced gradients are fixed to `bounds`. They are one
    /// path with `one_path` and on what a Pathfinder effect leaves of the letters, or else one for each
    /// of [`TypePaths::rows`]. Without a stroke among them, that path has the contours of the fonts.
    fn paint_rows<E>(
        &self,
        id: NodeId,
        items: &[AppearanceItem],
        (bounds, xf): (Rect, Affine),
        one_path: bool,
        reserve: &impl Fn(usize) -> Result<(), E>,
    ) -> Result<Vec<Arc<Node>>, E> {
        let combined = self.combined.as_ref().and_then(|letters| letters.outline.as_ref());
        if items.is_empty() || combined.map_or(self.all.is_empty(), PathData::is_empty) {
            return Ok(vec![]);
        }
        reserve(1)?;
        let stroked = self.outlines || follows_a_stroke(items, false);
        let all = if stroked { self.all.stroke() } else { self.all.fill() };
        let path = combined.cloned().unwrap_or_else(|| PathData::from_bezpath(all).transformed(xf));
        let mut ap = Appearance { items: items.to_vec(), ..Default::default() };
        ap.pin_gradients(bounds);
        let mut piece = Node::path(id, path, ap);
        keep_source(&mut piece, None, !paints_a_fill(items));
        if one_path || !stroked || combined.is_some() { Ok(vec![Arc::new(piece)]) } else { row_pieces(piece, &self.all, xf, reserve) }
    }

    /// Whether the outlines that [`Self::paint_rows`] copies for `parts`, the fills and strokes below
    /// and above the characters, fit the limit on copies ([`take_row_copies`]).
    fn take_row_copies(&self, parts: [&[AppearanceItem]; 2]) -> bool {
        take_row_copies(&self.all, &parts)
    }
}

/// Whether the outlines of `all` that are copied for `parts`, lists of fills and strokes that each paint
/// on their own, fit the limit on the copies of one effect. Those that fit are taken from the room for
/// copies. A part copies one outline for each run of fills or strokes when it has several runs, one of
/// its fills paints and its fills need contours of their own ([`TypePaths::rows`]).
pub fn take_row_copies(all: &TypePaths, parts: &[&[AppearanceItem]]) -> bool {
    let (fill, stroke) = (all.fill().elements().len(), all.stroke().elements().len());
    let copied = parts
        .iter()
        .filter(|items| paints_a_fill(items) && row_runs(items).nth(1).is_some())
        .flat_map(|items| row_runs(items))
        .map(|run| if run.iter().any(AppearanceItem::is_fill) { fill } else { stroke })
        .fold(0, usize::saturating_add);
    copied == 0 || all.fills_alike() || take_outline_copies(copied)
}

/// `items` as runs of fills and runs of strokes.
fn row_runs(items: &[AppearanceItem]) -> impl Iterator<Item = &[AppearanceItem]> {
    items.chunk_by(|a, b| a.is_fill() == b.is_fill())
}

/// Whether outlines of `copied` path elements fit the limit on the copies of one effect.
fn outline_copies_fit(copied: usize) -> bool {
    copied <= crate::distort::MAX_COPY_ANCHORS && vectorcraft_doc::live::effect_copies_fit(copied)
}

/// [`outline_copies_fit`], where outlines that fit are taken from the room for copies. Those past the
/// limit share a path or draw into one image, so they do not count as copies left out.
fn take_outline_copies(copied: usize) -> bool {
    outline_copies_fit(copied) && vectorcraft_doc::live::EffectCopies::default().take(copied)
}

/// The outlines of type `n`, laid out as `t`, with its inline graphics from `place_inline` when
/// their symbols are looked up in `symbols`. `made` says what they are for: all but
/// [`OutlineUse::Region`] let the Pathfinder effects of the type combine its letters and bars
/// ([`combined_letters`]), above the art of the color glyphs. A [`MarkedStrokes`] held marks the
/// character strokes that became filled paths, as [`OutlineUse::Print`] does. While a
/// [`ShapeSources`] is held, every piece is marked with its type object.
fn outline_text_art<E>(
    symbols: Option<&SymbolBoxes>,
    n: &Node,
    t: &TextObject,
    (made, paint): (OutlineUse, OutlinePaint),
    rows: &InstanceRowEffects,
    reserve: impl Fn(usize) -> Result<(), E>,
    mut place_inline: impl FnMut(&vectorcraft_doc::Symbol, InlinePlacement) -> Result<Option<Arc<Node>>, E>,
) -> Result<Option<Node>, E> {
    reserve(1)?;
    let (drawn, print) = (made != OutlineUse::Region, made == OutlineUse::Print);
    let doc = symbols.map(SymbolBoxes::document);
    let db = vectorcraft_text::FontDb::global();
    let rows_as = if let OutlinePaint::RowRaster(rows_as) = paint { Some(rows_as) } else { None };
    let ink_links = rows_as.is_some_and(|rows| rows.ink_links);
    let mut layout = if ink_links { vectorcraft_text::layout_for_proof(db, t) } else { vectorcraft_text::layout(db, t) };
    if let Some(view) = rows_as.and_then(|rows| rows.snap) {
        layout.snap_to_pixels(view * t.xf);
    }
    let letters = LetterOutlines::new(n, t, (db, &layout), drawn, &reserve)?;
    let bounds = layout.bounds;
    let mut colours = if drawn { outline_colour_glyphs(&layout, t.xf, &reserve)? } else { Default::default() };
    let object = ShapeSources::next_object();
    // An Outline Stroke effect takes a hidden stroke from the path that it reshapes.
    let one_path = matches!(made, OutlineUse::Region | OutlineUse::Shapes) || n.extras().hidden_text_strokes || crate::outlines_as_one_path(n);
    let split = |piece: Node, paths: &TypePaths| if one_path { Ok(vec![Arc::new(piece)]) } else { row_pieces(piece, paths, t.xf, &reserve) };
    let mut children: Vec<Arc<Node>> = vec![];
    for (i, run) in t.runs.iter().enumerate() {
        children.extend(colours.remove(&i).into_iter().flatten().map(|mut piece| {
            set_outline_id(&mut piece, n.id);
            rows.apply_to_art(doc, &mut piece);
            Arc::new(piece)
        }));
        let Some(paths) = letters.run(i) else {
            continue;
        };
        let (mut piece, mut stroke) = outlined_run(n, paths, &run.style, (bounds, t.xf), &reserve)?;
        dress_run_piece((&mut piece, &mut stroke), rows, print);
        children.extend(split(piece, paths)?);
        children.extend(stroke.map(Arc::new));
    }
    if let Some(combined) = &letters.combined {
        reserve(combined.count())?;
        for (mut piece, mut stroke) in combined.pieces.iter().cloned() {
            dress_run_piece((&mut piece, &mut stroke), rows, print);
            children.push(Arc::new(piece));
            children.extend(stroke.map(Arc::new));
        }
    }
    let (below, above) = n.appearance.split_contents();
    // Past the limit on copies, the fills and strokes share the path that strokes follow.
    let one_path = one_path || !letters.take_row_copies([below, above]);
    let glyphs = |items: &[AppearanceItem]| letters.paint_rows(n.id, items, (t.xf.transform_rect_bbox(bounds), t.xf), one_path, &reserve);
    let below = glyphs(below)?;
    let below_count = below.len();
    children.splice(..0, below);
    if let Some(symbols) = symbols {
        let doc = symbols.document();
        let placements = layout.inlines.iter().filter_map(|inline| {
            let art = t.runs.get(inline.run)?.inline.as_ref()?;
            let symbol = symbols.symbol(&art.symbol)?;
            Some((symbol, doc.inline_placement(&art.symbol, t.xf * inline.xf)))
        });
        for (symbol, placement) in placements {
            children.extend(place_inline(symbol, placement)?);
        }
    }
    children.extend(glyphs(above)?);
    let mut frame_count = 0;
    // Vector shapes include the frame only when its fill or stroke paints.
    let vector_frame = || type_frame_appearance(n).is_some_and(|appearance| appearance.items.iter().any(crate::paints));
    if drawn && has_painted_type_frame(n) && (!PathShapes::on() || vector_frame()) {
        reserve(1)?;
        if let Some(mut frame) = n.type_path_shape() {
            rows.apply_to_art(doc, &mut frame);
            let stroke = !paints_a_fill(&frame.appearance.items);
            keep_source(&mut frame, None, stroke);
            children.insert(0, Arc::new(frame));
            frame_count = 1;
        }
    }
    if let Some(object) = object {
        for c in &mut children {
            mark_source(Arc::make_mut(c), Some(object), false);
        }
    }
    let mut g = Node::group(n.id, children);
    {
        let mut extras = g.extras_mut();
        extras.type_outlines = true;
        if rows_as.is_some() {
            extras.type_rows_below = frame_count..frame_count + below_count;
        }
    }
    Ok(Some(g))
}

/// The run `outlines` of type `n` on the path of its stroke, painted with `style`, and its stroke as a
/// filled path of its own where a nonuniform placement needs one ([`try_paint_run_piece`]).
fn outlined_run<E>(
    n: &Node,
    outlines: &TypePaths,
    style: &vectorcraft_doc::CharStyle,
    (bounds, xf): (Rect, Affine),
    reserve: &impl Fn(usize) -> Result<(), E>,
) -> Result<(Node, Option<Node>), E> {
    let mut piece = Node::path(n.id, PathData::from_bezpath(outlines.stroke()), Appearance::default());
    let stroke = try_paint_run_piece(n, &mut piece, style, bounds, xf, reserve)?;
    Ok((piece, stroke))
}

fn type_row_split(appearance: &Appearance) -> (usize, usize) {
    let (below, above) = appearance.split_contents();
    let raster = |i: &AppearanceItem| crate::paints(i) && i.effects().iter().any(|e| e.visible && crate::is_raster(&e.id));
    (below.iter().rposition(raster).map_or(0, |i| i + 1), above.iter().position(raster).unwrap_or(above.len()))
}

/// Whether the outlines that the rows `under` and `over` of type `t` copy fit, as `fits` finds for the
/// number of their path elements.
fn type_row_outlines_fit(
    fits: fn(usize) -> bool,
    t: &TextObject,
    db: &vectorcraft_text::FontDb,
    layout: &vectorcraft_text::TextLayout,
    under: &[AppearanceItem],
    over: &[AppearanceItem],
) -> bool {
    let pieces = under.iter().chain(over).filter(|i| crate::paints(i)).count();
    let bars = vectorcraft_text::decorations(layout, db, t);
    let elements = layout
        .glyphs
        .iter()
        .chain(&layout.ruby)
        .map(|g| g.outline.elements().len())
        .chain(bars.iter().map(|(_, bar)| bar.elements().len()))
        .fold(0, usize::saturating_add);
    fits(elements.saturating_mul(pieces))
}

/// Whether separating the type's painted rows fits within the copied outline limit.
pub fn type_row_split_fits(doc: &Document, n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return true };
    let (below, above) = n.appearance.split_contents();
    let (from, to) = type_row_split(&n.appearance);
    if from == 0 && to == above.len() {
        return true;
    }
    let t = doc.inline_resolved(t);
    let db = vectorcraft_text::FontDb::global();
    let layout = vectorcraft_text::layout(db, &t);
    type_row_outlines_fit(outline_copies_fit, &t, db, &layout, &below[..from], &above[to..])
}

/// Type `n` as a group, under its transparency and object effects, in which each of its own fills and
/// strokes with raster effects is an object of its own: a path of the whole outline of the type with
/// that fill or stroke, in its place below or above the characters. The characters stay type, with
/// the fills and strokes next to them that have no raster effects. A fill or stroke further away is a
/// path too. `None` for other objects, for type without such a fill or stroke, and for type with a
/// painted frame or path, perspective or geometry effects that draw, or too many copied outlines.
pub fn split_type_rows(doc: &mut Document, n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    if has_painted_type_frame(n) || n.projection().is_some() || !geometry_effects(n).is_empty() || has_item_geometry(n) {
        return None;
    }
    let painted = with_painted_row_effects(n);
    let (below, above) = painted.appearance.split_contents();
    let (from, to) = type_row_split(&painted.appearance);
    if from == 0 && to == above.len() {
        return None;
    }
    let (under, over) = {
        let t = doc.inline_resolved(t);
        let db = vectorcraft_text::FontDb::global();
        let layout = vectorcraft_text::layout(db, &t);
        if !type_row_outlines_fit(take_outline_copies, &t, db, &layout, &below[..from], &above[to..]) {
            return None;
        }
        let reserve = |_: usize| Ok::<_, Infallible>(());
        // The fills and strokes paint what a Pathfinder effect of the type leaves of its letters.
        let outlines = LetterOutlines::new(n, &t, (db, &layout), true, &reserve).ok()?;
        let place = (t.xf.transform_rect_bbox(layout.bounds), t.xf);
        let paths = |rows: &[AppearanceItem]| -> Option<Vec<Arc<Node>>> {
            let mut pieces = vec![];
            for row in rows.iter().filter(|i| crate::paints(i)) {
                let row = std::slice::from_ref(row);
                pieces.extend(outlines.paint_rows(n.id, row, place, false, &reserve).ok()?);
            }
            Some(pieces)
        };
        (paths(&below[..from])?, paths(&above[to..])?)
    };
    let mut text = painted.type_piece();
    let next_below = below[from..].iter().filter(|i| crate::paints(i));
    let contents_at = next_below.clone().count();
    text.appearance.items = next_below.chain(above[..to].iter().filter(|i| crate::paints(i))).cloned().collect();
    text.appearance.set_contents_at(contents_at);
    let mut pieces = under;
    pieces.push(Arc::new(text));
    pieces.extend(over);
    for piece in &mut pieces {
        doc.set_fresh_id(Arc::make_mut(piece));
    }
    Some(painted.group_of_type_pieces(pieces))
}

/// Whether type's frame or path paints below its characters, including effects that create pixels
/// without painted input.
pub fn has_painted_type_frame(n: &Node) -> bool {
    type_frame_appearance(n).is_some_and(paints_type_frame)
}

/// [`has_painted_type_frame`] for the appearance of a frame or path of type.
fn paints_type_frame(frame: &Appearance) -> bool {
    frame.items.iter().any(crate::draws) || paints_pieces(&frame.effects) || crate::raster::paints_without_input(&frame.effects)
}

/// The stored frame appearance without constructing its document-space geometry.
fn type_frame_appearance(n: &Node) -> Option<&Appearance> {
    let NodeKind::Text(t) = &n.kind else { return None };
    if n.extras().perspective.is_some() {
        return None;
    }
    t.type_path_appearance()
}

/// Set `id` on this art and all its members, as the other pieces of outlined type have the type's
/// (Expand Appearance gives them ids of their own).
fn set_outline_id(art: &mut Node, id: NodeId) {
    art.id = id;
    for c in art.children_mut().into_iter().flatten() {
        set_outline_id(Arc::make_mut(c), id);
    }
}

/// `n` as plain art that geometry effects can reshape, without its transparency and object
/// effects: type outlined ([`outline_text`], with the art of its inline graphics when `doc` is
/// given, or `symbol_art` as its outlines), live objects evaluated (type inside them outlined),
/// a symbol instance as `symbol_art` (the symbol's art, stained as the caller draws it) placed by
/// the instance's transform (through the symbol's 9-slice guides in `doc`, when it has them), as
/// the art its members draw when the instance has geometry effects of its own
/// ([`crate::group::members_as_drawn`]), its Intertwine groups then being plain groups of their
/// art, and its fills and strokes carrying the geometry and raster
/// effects of the instance's active fill and stroke ([`add_instance_row_effects`]).
/// `None` for other kinds (images, paths, containers), and for an instance whose art placed
/// through the guides could hold more than [`vectorcraft_doc::MAX_SYMBOL_NODES`] objects. A Repeat counts the Repeats in the art of
/// `doc`'s symbols that its instances show toward its instance budget.
pub fn outline_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    let _painted = PaintedType::enter(n);
    outline_art_with(doc, doc, n, symbol_art, &outline_text, (&SymbolNodes::default(), &[], None), (ArtUse::Plain, OutlinePaint::Standard))
}

/// [`outline_art`] for the canvas, which draws the art's members with their own effects. In the art of a
/// symbol instance that neither reshapes nor recolors it, type whose own effects place an image of it
/// ([`places_own_image`]), or whose inline graphics hold an object that does, stays live when its painted
/// fills and strokes have no visible geometry or raster effects. The Transform effects then move that
/// image, as in a group. Clipping paths are outlined.
pub fn canvas_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    let _painted = PaintedType::enter(n);
    let to = if keeps_canvas_type(n) { ArtUse::Canvas } else { ArtUse::Plain };
    outline_art_with(doc, doc, n, symbol_art, &outline_text, (&SymbolNodes::default(), &[], None), (to, OutlinePaint::Standard))
}

/// Does the canvas art of `n` keep type whose own effects place an image of it?
fn keeps_canvas_type(n: &Node) -> bool {
    let passes = |fx: &[Effect]| fx.iter().any(is_visible_row_effect);
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        && geometry_effects(n).is_empty()
        && !crate::has_adjustment(n)
        && n.projection().is_none()
        && !active_fill(n).is_some_and(|f| passes(&f.effects))
        && !active_stroke(n).is_some_and(|s| passes(&s.effects))
}

/// What the art that [`outline_art_with`] makes is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArtUse {
    /// Art to reshape or write, all of its type outlined.
    Plain,
    /// The one piece that the copies of a path's Transform effect are made from.
    Copies,
    /// Art whose members are drawn with their own effects ([`canvas_art`]).
    Canvas,
}

/// [`outline_art`], returning `None` if a limit left inline artwork out ([`placed_inline`]).
pub fn outline_art_with_complete_inlines(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    with_complete_inlines(|| outline_art(doc, n, symbol_art))
}

/// `n` with each visible Intertwine group in it, at any depth of its groups and layers, as the plain
/// group of the art it draws with its own effects ([`art_with_own_effects`]). One in a clipping path
/// stays, and so does one in a compound shape or a group with a Pathfinder effect, whose operation
/// takes its members as shapes, and one whose art does not fit in `left` objects, from which the art
/// of the others is taken. `None` when none is replaced.
fn intertwines_as_groups(doc: Option<&Document>, n: &Node, left: &mut usize) -> Option<Node> {
    if matches!(n.kind, NodeKind::Intertwine { .. }) {
        let Some(art) = crate::live::expand_live_charged(doc, n, left) else {
            note_unexpanded_live_art();
            return None;
        };
        let mut group = vectorcraft_doc::live::expanded_group_with_children(n, art);
        let later = later_effects_of(n);
        if let Some(grouped) = intertwines_as_groups(doc, &group, left) {
            group = grouped;
        }
        let made = vectorcraft_doc::live::with_inner_placement_work(left, || {
            let before = group.count_with_masks();
            live_members_as_art((doc, doc), n, &mut group, &outline_text, (&SymbolNodes::default(), &[], None));
            ((), group.count_with_masks().saturating_sub(before))
        });
        if made.is_none() {
            note_unexpanded_live_art();
            return None;
        }
        drop(later);
        let art = art_with_own_effects(doc, doc, n, Some(&group), &outline_text, (&SymbolNodes::default(), &[], None))?;
        return Some(with_attributes(art, n));
    }
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return None };
    if crate::group::has_pathfinder(n) {
        return None;
    }
    let _later = later_effects_of(n);
    let mut out: Option<Node> = None;
    let clip = n.clipping_path_index();
    for (i, c) in children.iter().enumerate().filter(|(i, c)| Some(*i) != clip && c.visible) {
        let Some(group) = intertwines_as_groups(doc, c, left) else { continue };
        if let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i)) {
            *slot = Arc::new(group);
        }
    }
    out
}

/// Make the Intertwine groups in `art`, the art of a symbol instance whose own geometry effects
/// reshape it, plain groups ([`intertwines_as_groups`]), so that those effects reach their raised
/// parts as well as their objects. They hold at most [`SYMBOL_ART_MAX_NODES`] objects in all.
pub(crate) fn group_intertwines(doc: Option<&Document>, art: &mut Node) {
    let mut left = usize::try_from(SYMBOL_ART_MAX_NODES).unwrap_or(usize::MAX);
    // The live objects in all of them share one budget too.
    let grouped = vectorcraft_doc::live::with_generation_budget(vectorcraft_doc::live::MAX_GENERATED, || intertwines_as_groups(doc, art, &mut left));
    if let Some(grouped) = grouped {
        *art = grouped;
    }
}

/// Replace each visible live object in `art`, the art that symbol instance `n` places, at any depth of
/// its groups and layers, by the art it draws with its own effects, type in it outlined, as
/// [`outlined_members`] does in a group, so that the geometry effects of `n` reach it. The replacement
/// carries the object's attributes, such as its URL, and its text wrap options. An object that is or
/// shapes a clipping path becomes the region it clips to ([`clipping_member_replaced`]), and so does a
/// distorted image there ([`is_plain_distorted_image`]). Other distorted images stay images. The members
/// of a compound shape, or of a group or layer with a visible Pathfinder, geometry or 3D effect,
/// stay for those operations to evaluate, and Intertwine groups stay for [`group_intertwines`].
/// A member that the generation budget refuses stays live and draws
/// without the instance's geometry effects. The caller holds one generation budget for all members
/// ([`sharing_generation`]). With effects
/// on the active fill or stroke of `n`, the filled paths that were strokes are marked
/// ([`MarkedStrokes`]); returns whether they are, for the caller to take the marks off
/// ([`unmark_strokes`]). `docs` are the `symbols` and `paint_doc` of [`outline_art_with`], and the other
/// arguments are its own.
fn live_members_as_art(
    docs: (Option<&Document>, Option<&Document>),
    n: &Node,
    art: &mut Node,
    outline: OutlineHook,
    (nodes, shown, reserve): (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
) -> bool {
    let live = vectorcraft_doc::live::subtree_has_live(art);
    if !live && !clips_by_distorted_image(art, false) {
        return false;
    }
    let evaluate = |c: &Arc<Node>, clips: bool| {
        let refusals = vectorcraft_doc::live::generation_refusals();
        // A spent budget ends the work on the members left.
        if !vectorcraft_doc::live::fits_generation(1) {
            return None;
        }
        let generation_refused = || vectorcraft_doc::live::generation_refusals() != refusals;
        let holder = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::clone(c)], clip: clips });
        let mut art = resolved(docs.0.or(docs.1), docs.1, &holder, outline, nodes, shown, reserve);
        if generation_refused() {
            return None;
        }
        // Outlining clipping type can move the members of its group, so this comes first.
        if let Some(made) = art.children_mut().and_then(|ch| ch.first_mut()) {
            distorted_image_extras_once(c, Arc::make_mut(made));
        }
        outline_nested_text(docs.1, &mut art, false);
        if generation_refused() {
            return None;
        }
        let art = art.children_mut()?.pop()?;
        if !vectorcraft_doc::live::is_live(c) {
            return Some(art);
        }
        let mut art = Arc::unwrap_or_clone(art);
        // A live object's own geometry effects can supply its attributes, and its clipping region can supply its text wrap.
        if art.extras().attrs != c.extras().attrs || art.extras().slice != c.slice_for_art() {
            art = with_attributes(art, c);
        }
        if art.extras().wrap != c.extras().wrap {
            let _ = art.take_text_wrap(c);
        }
        Some(Arc::new(art))
    };
    // Marks that a caller around asked for stay for it. A distorted image has no strokes to mark.
    let rows = live && !marks_strokes() && (has_item_geometry(n) || has_instance_row_raster(n));
    let _marked = rows.then(MarkedStrokes::enter);
    let refusals = vectorcraft_doc::live::generation_refusals();
    if let Some(replaced) = crate::group::in_symbol_of(n, || live_members_replaced(art, &evaluate)) {
        *art = replaced;
    }
    if vectorcraft_doc::live::generation_refusals() != refusals {
        note_unexpanded_live_art();
    }
    rows
}

/// Give the art of each distorted image in `n` ([`is_plain_distorted_image`]), at any depth of its
/// groups and layers, the image's attributes, slice options and text wrap options, and take them off
/// the groups in that art, which are copies of the image that have them too. `art` is `n` evaluated by
/// [`resolved`], with its members in the same places. What a live object holds stays as it is.
fn distorted_image_extras_once(n: &Node, art: &mut Node) {
    if is_plain_distorted_image(n) {
        if art.is_distorted_image() {
            return;
        }
        if n.extras().attrs.is_some() || n.extras().slice.is_some() {
            clear_attributes(art);
            let mut extras = art.extras_mut();
            (extras.attrs, extras.slice) = (n.extras().attrs.clone(), n.slice_for_art());
        }
        let _ = art.take_text_wrap(n);
        return;
    }
    if vectorcraft_doc::live::is_live(n) {
        return;
    }
    let (Some(members), Some(made)) = (n.children(), art.children_mut()) else { return };
    for (c, made) in members.iter().zip(made) {
        if holds_drawn_live(c) {
            distorted_image_extras_once(c, Arc::make_mut(made));
        }
    }
}

/// Report incomplete live art to inline placement and edits that require whole effects.
pub(crate) fn note_unexpanded_live_art() {
    note_inline_art_left(|| true);
    crate::note_incomplete_effect();
}

/// `n` with the live objects in it that [`live_members_as_art`] evaluates replaced by what `evaluate`
/// gives for each, told whether the object is the clipping path of `n` or holds one. `None` when none is
/// replaced.
fn live_members_replaced(n: &Node, evaluate: &EvaluateMember<'_>) -> Option<Node> {
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return None };
    let own = !geometry_effects(n).is_empty() || crate::has_solid(n) || crate::has_revolve(n);
    if own || crate::group::cuts_members(n) {
        return None;
    }
    let clip = n.clipping_path_index();
    let _entered = enter_member(n);
    let mut out: Option<Node> = None;
    for (i, c) in children.iter().enumerate() {
        let art = if clip == Some(i) {
            clipping_member_replaced(c, evaluate)
        } else if !c.visible || matches!(c.kind, NodeKind::Intertwine { .. }) {
            None
        } else if vectorcraft_doc::live::is_live(c) {
            evaluate(c, false)
        } else {
            live_members_replaced(c, evaluate).map(Arc::new)
        };
        let Some(art) = art else { continue };
        if let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i)) {
            *slot = art;
        }
    }
    out
}

/// Is `n` a distorted image without fills, strokes and effects of its own? Evaluation gives such an
/// image as the art that draws it ([`vectorcraft_doc::image_quad::distorted_art`]), and leaves other
/// distorted images as they are.
pub(crate) fn is_plain_distorted_image(n: &Node) -> bool {
    n.is_distorted_image() && n.appearance.items.is_empty() && n.appearance.effects.is_empty()
}

/// Does `n` or any descendant draw as evaluated art ([`vectorcraft_doc::live::is_drawn_live`])?
pub(crate) fn holds_drawn_live(n: &Node) -> bool {
    let mut any = false;
    n.walk(&mut |c| any = any || vectorcraft_doc::live::is_drawn_live(c));
    any
}

/// Does a clipping path in `n`, or `n` itself as part of one (`clipping`), hold a distorted image that
/// supplies its frame to the region ([`is_plain_distorted_image`])? An image in a compound shape or a
/// Pathfinder operation supplies none. Part of a clipping path, `n` clips by its
/// [`clip_members`](crate::clip::clip_members).
fn clips_by_distorted_image(n: &Node, clipping: bool) -> bool {
    if crate::group::cuts_members(n) {
        return false;
    }
    if clipping {
        return is_plain_distorted_image(n) || crate::clip::clip_members(n).any(|(_, c)| clips_by_distorted_image(c, true));
    }
    let clip = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| {
        let clipping = clip == Some(i);
        (clipping || c.visible) && clips_by_distorted_image(c, clipping)
    })
}

/// Does [`live_members_as_art`] have members to evaluate in `art`?
fn holds_evaluated_members(art: &Node) -> bool {
    vectorcraft_doc::live::subtree_has_live(art) || clips_by_distorted_image(art, false)
}

/// Evaluates live clipping members, distorted images and members with their own geometry effects whole,
/// leaving Pathfinder operations in place. Walks other containers and evaluates nested clipped art as paint.
fn clipping_member_replaced(c: &Arc<Node>, evaluate: &EvaluateMember<'_>) -> Option<Arc<Node>> {
    if crate::group::cuts_members(c) || !(vectorcraft_doc::live::subtree_has_live(c) || clips_by_distorted_image(c, true)) {
        return None;
    }
    if vectorcraft_doc::live::is_live(c) || is_plain_distorted_image(c) {
        return evaluate(c, true);
    }
    if !geometry_effects(c).is_empty() {
        return if holds_operation(c) { None } else { evaluate(c, true) };
    }
    // The loop visits only the clipping path of a clip group with a 3D effect.
    if matches!(c.kind, NodeKind::Group { clip: true, .. }) && !crate::has_solid(c) && !crate::has_revolve(c) {
        return live_members_replaced(c, evaluate).map(Arc::new);
    }
    let _entered = enter_member(c);
    let mut out: Option<Node> = None;
    for (i, member) in crate::clip::clip_members(c) {
        let Some(art) = clipping_member_replaced(member, evaluate) else { continue };
        if let Some(slot) = out.get_or_insert_with(|| Node::clone(c)).children_mut().and_then(|ch| ch.get_mut(i)) {
            *slot = art;
        }
    }
    out.map(Arc::new)
}

/// Gives the art that replaces a member, told whether the member is a clipping path or part of one.
type EvaluateMember<'a> = dyn Fn(&Arc<Node>, bool) -> Option<Arc<Node>> + 'a;

/// Checks `n` and its group and layer descendants for compound shapes or Pathfinder effects that replace members.
fn holds_operation(n: &Node) -> bool {
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return false };
    crate::group::cuts_members(n) || children.iter().any(|c| holds_operation(c))
}

/// Runs `f` with a shared generation budget when `live` is true.
/// Keeps an active budget or starts one with [`vectorcraft_doc::live::MAX_GENERATED`].
fn sharing_generation<T>(live: bool, f: impl FnOnce() -> T) -> T {
    if live { vectorcraft_doc::live::with_generation_budget(vectorcraft_doc::live::MAX_GENERATED, f) } else { f() }
}

/// `art`, the art of the symbol of `d` named `symbol`, placed by `xf` through the symbol's 9-slice
/// guides, whose cells are clipped only for a writer that clips ([`crate::bake::clips_slices`]). The
/// caller charges the `charged` objects of the art, and the pieces that the guides add are reserved
/// here. `None` when the placement limit refuses those.
fn place_as_written(d: &Document, symbol: &str, art: &Node, xf: Affine, charged: impl FnOnce() -> usize) -> Option<Node> {
    let reserve = |most: u64| {
        let most = usize::try_from(most).unwrap_or(usize::MAX);
        vectorcraft_doc::live::reserve_placement_work(|| most.saturating_sub(charged()))
    };
    if crate::bake::clips_slices() {
        d.place_symbol_art_reserving(symbol, art, xf, reserve)
    } else {
        d.place_symbol_art_unclipped_reserving(symbol, art, xf, reserve)
    }
}

/// `art`, the art of the symbol named `symbol`, as an instance placed by `xf` shows it, through the
/// symbol's 9-slice guides in `symbols`. The canvas draws it whatever its visibility, as the instance's
/// own applies. `None` when the placement limit refuses what the guides cut it into.
fn placed_art_of(symbols: Option<&Document>, symbol: &str, art: &Node, xf: Affine) -> Option<Node> {
    let mut placed = match symbols {
        Some(d) => place_as_written(d, symbol, art, xf, || art.count_with_masks())?,
        None => {
            let mut placed = art.clone();
            placed.transform(xf, false);
            placed
        }
    };
    placed.visible = true;
    Some(placed)
}

/// [`outline_art`] with live objects evaluated through `outline` inside the art of the symbols
/// named in `shown` ([`resolved`]), or given as `symbol_art` when `n` is a live object that is
/// evaluated already; for [`ArtUse::Copies`], also a path or compound path whose Transform effect makes
/// copies ([`has_transform_copies`]), as the one piece the copies are made from. `symbols` is the document
/// the symbols of the art come from; `paint_doc` is the one the swatches and patterns of painted
/// pieces are looked up in. `reserve` is that of [`resolved`]; `None` once it refuses.
fn outline_art_with(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    symbol_art: Option<&Node>,
    outline: OutlineHook,
    within: (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
    (to, paint): (ArtUse, OutlinePaint),
) -> Option<Node> {
    let made = || outlined_art(symbols, paint_doc, n, symbol_art, outline, within, (to, paint));
    let reshaped_instance = matches!(n.kind, NodeKind::SymbolInstance { .. }) && !geometry_effects(n).is_empty();
    sharing_generation(reshaped_instance && symbol_art.is_some_and(holds_evaluated_members), made)
}

/// [`outline_art_with`] within the generation budget that is running.
fn outlined_art(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    symbol_art: Option<&Node>,
    outline: OutlineHook,
    (nodes, shown, reserve): (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
    (to, paint): (ArtUse, OutlinePaint),
) -> Option<Node> {
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    // Type inside the art of `n` does not take the effects that `n` takes.
    let type_rows = TypeRows::suspend();
    // Held until the type in the art is outlined, which places the inline graphics of that type.
    let inlines = match &n.kind {
        NodeKind::Text(t) if symbol_art.is_none() && t.runs.iter().any(|r| r.inline.is_some()) => {
            symbols.or(paint_doc).and_then(|d| match InlineFrame::enter() {
                Some(frame) => Some((d, frame)),
                None => {
                    note_inlines_past_depth(d, t);
                    None
                }
            })
        }
        _ => None,
    };
    // The raster effects of what `n` holds still go through the Transform effects of `n`, after the
    // boundary's effects on a distorted Repeater's copies.
    let _later = own_later_effects(n);
    let boundary = boundary_later_effects(n);
    // An instance's own geometry effects reshape what the live objects in its symbol's art draw.
    let reshaped_instance = matches!(n.kind, NodeKind::SymbolInstance { .. }) && !geometry_effects(n).is_empty();
    // Held until the effects of what `n` holds are applied, those the boundary's effects follow included.
    let _total = if reshaped_instance { crate::group::PlacedTotal::enter() } else { live_total(n) };
    let marked_type = MarkedCharacterStrokes::for_instance(n);
    // Whether evaluating the live members marked their strokes ([`MarkedStrokes`]).
    let mut marked_live = false;
    let mut art = match &n.kind {
        NodeKind::Text(_) => match symbol_art {
            Some(outlines) => {
                let mut art = outlines.clone();
                set_outline_id(&mut art, n.id);
                art
            }
            None => match &inlines {
                Some((d, frame)) => outline_text_as_drawn(d, n, frame, (PaintedType::outlines(n), paint), &type_rows.effects())?,
                None => outline_text_with_paint(n, PaintedType::outlines(n), paint, &type_rows.effects())?,
            },
        },
        NodeKind::SymbolInstance { symbol, xf } => {
            let mut art = Node::group(n.id, vec![Arc::new(placed_art_of(symbols, symbol, symbol_art?, *xf)?)]);
            if reshaped_instance {
                marked_live = live_members_as_art((symbols, paint_doc), n, &mut art, outline, (nodes, shown, reserve));
            }
            art
        }
        // The object as the one piece the copies of its Transform effect are made from.
        _ if has_transform_art(n) || (to == ArtUse::Copies && has_transform_copies(n)) => one_piece(n),
        _ if vectorcraft_doc::live::is_live(n) => match symbol_art {
            Some(evaluated) => evaluated.clone(),
            None => resolved(symbols, paint_doc, n, outline, nodes, shown, reserve),
        },
        _ => return None,
    };
    if reserve.is_some_and(|charge| !charge(0)) {
        return None;
    }
    outline_type_in(paint_doc, &mut art, false, (to == ArtUse::Canvas, MarkedFrames::Members));
    // The boundary's effects are the ones that evaluating the art applies.
    drop(boundary);
    if matches!(&n.kind, NodeKind::Repeat(r) if r.distorted())
        && let Some(shaped) = crate::group::evaluate_container(paint_doc, &art)
    {
        // The boundary's effects on a distorted Repeater's copies apply before the Repeater's own.
        art = shaped;
    }
    if matches!(n.kind, NodeKind::Text(_)) && !geometry_effects(n).is_empty() {
        // The frame's and runs' effects shape their own art before the whole type's effects.
        crate::group::members_as_drawn(paint_doc, &mut art);
    }
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        // The instance's own geometry effects reshape what the symbol's members draw.
        if reshaped_instance {
            let _marked = marked_live.then(MarkedStrokes::enter);
            crate::group::instance_members_as_drawn(paint_doc, n, &mut art);
        }
        add_instance_row_effects(symbols, n, &mut art);
        if marked_type.is_some() || (marked_live && !marks_character_strokes()) {
            // Expand Appearance can make this art objects of the document, which does not save the mark.
            unmark_strokes(&mut art);
        }
    }
    art.opacity = 1.0;
    art.blend = Default::default();
    art.isolate = false;
    // One element: its pieces never knock each other out.
    art.knockout = vectorcraft_doc::Knockout::Off;
    art.extras_mut().mask = None;
    art.appearance.effects.clear();
    Some(art)
}

/// `n` with every live object in it evaluated, type inside them outlined ([`outline_text`]). The
/// live objects inside `n` are the art they draw with their own effects ([`live_member_art`]);
/// those of `n` itself are left to the caller. The
/// Repeats among them count the Repeats in the art of `doc`'s symbols that their instances show
/// toward their instance budget ([`vectorcraft_doc::RepeatSpec::expand`]).
pub(crate) fn evaluated(doc: Option<&Document>, n: &Node) -> Node {
    evaluated_with(doc, doc, n, &outline_text, &SymbolNodes::default())
}

/// Most objects of symbol art that one compound shape or live Pathfinder operation gives its
/// members in all ([`SymbolNodes`]): four for each segment the operation takes in
/// ([`crate::group::PATHFINDER_MAX_SEGMENTS`]).
pub const SYMBOL_ART_MAX_NODES: u64 = 4 * crate::group::PATHFINDER_MAX_SEGMENTS as u64;

/// The budget for expanded art, counted against [`SYMBOL_ART_MAX_NODES`]. Instances of symbols
/// that hold several instances of others multiply at each level, which the depth limit does not stop.
#[derive(Debug, Default)]
pub(crate) struct SymbolNodes {
    count: Cell<u64>,
    /// The objects of art that was expanded only to count the anchors of copies
    /// ([`Self::measuring`]), against a limit of its own.
    measured: Cell<u64>,
    /// Is the art that is evaluated now part of a clipping path ([`Self::in_region`])?
    region: Cell<bool>,
    /// The outline hook of the art gives a symbol instance with the geometry effects of its own
    /// applied ([`Self::with_drawn_instances`]). Without it, evaluation leaves those effects to the
    /// caller ([`InstanceEffects`]).
    drawn_instances: bool,
    /// Is the art that the hook gives now for an envelope to map ([`Self::in_envelope`])?
    in_envelope: Cell<bool>,
    /// The steps taken to compare raised copies with their members
    /// ([`vectorcraft_doc::intertwine::raised_runs`]).
    pub(crate) compared: Cell<usize>,
    /// The objects and anchors of the art given to raised copies ([`Self::charge_copies`]).
    copied: Cell<u64>,
    /// Is the art evaluated now for the paths in it alone ([`Self::for_leaves`])?
    for_leaves: Cell<bool>,
}

/// What [`resolved`] does with the geometry effects of the visible symbol instances
/// ([`has_instance_geometry`]) in the art it evaluates.
#[derive(Clone, Copy)]
enum InstanceEffects<'a> {
    /// The art of the outline hook stands for the instance as it is.
    InArt,
    /// The instance stays an instance, for the caller to draw.
    Stay,
    /// The art that this gives replaces the instance, and an empty group does when it gives none.
    Draw(OutlineHook<'a>),
    /// The art carries the instance's own effects, for the caller to apply: before the effects of the
    /// live object around the instance, and after the map of an envelope around it. That of an instance
    /// in perspective outside an envelope has them applied ([`crate::group::instance_on_plane`]).
    Carry,
}

impl SymbolNodes {
    /// A count for art whose outline hook applies the geometry effects of the instances it gives.
    fn with_drawn_instances() -> Self {
        Self { drawn_instances: true, ..Default::default() }
    }

    /// Run `f`, which gives an envelope the art of an object in its contents.
    pub(crate) fn for_envelope<T>(&self, f: impl FnOnce() -> T) -> T {
        let before = self.in_envelope.replace(true);
        let out = f();
        self.in_envelope.set(before);
        out
    }

    /// Run `f`, which evaluates art outside the region and the envelope that this count is used in now
    /// with an outline hook of its own, on the same counts.
    fn apart<T>(&self, f: impl FnOnce(&Self) -> T) -> T {
        let inner = Self {
            count: self.count.clone(),
            measured: self.measured.clone(),
            compared: self.compared.clone(),
            copied: self.copied.clone(),
            ..Self::default()
        };
        let out = f(&inner);
        self.count.set(inner.count.get());
        self.measured.set(inner.measured.get());
        self.compared.set(inner.compared.get());
        self.copied.set(inner.copied.get());
        out
    }

    /// Does the outline hook give art for an envelope to map, at any depth of the symbols in its
    /// contents? The canvas maps symbol instances there without the geometry effects of their fills
    /// and strokes.
    pub(crate) fn in_envelope(&self) -> bool {
        self.in_envelope.get()
    }

    /// Run `f`, which takes the paths of the art it evaluates and puts the opacity and blend mode of
    /// the groups around them on them itself, so the groups in the art keep theirs.
    pub(crate) fn for_leaves<T>(&self, f: impl FnOnce() -> T) -> T {
        let before = self.for_leaves.replace(true);
        let out = f();
        self.for_leaves.set(before);
        out
    }

    /// Is the art evaluated now for the paths in it alone ([`Self::for_leaves`])?
    pub(crate) fn are_for_leaves(&self) -> bool {
        self.for_leaves.get()
    }

    /// `f` run for art that is part of a clipping path (`region`) or not. The symbol instances in a
    /// clipping path add nothing to its region, so [`resolved`] keeps them, and it gives type there as
    /// its glyph outlines alone. The linked opacity masks that bend with that art are evaluated as
    /// other masks are.
    fn in_region<T>(&self, region: bool, f: impl FnOnce() -> T) -> T {
        let around = self.region.replace(region);
        let out = crate::group::in_region(region, f);
        self.region.set(around);
        out
    }

    /// Start the count again with room for at most `left` more objects, up to [`SYMBOL_ART_MAX_NODES`].
    pub(crate) fn restart_with(&self, left: u64) {
        self.count.set(SYMBOL_ART_MAX_NODES.saturating_sub(left));
        self.measured.set(self.count.get());
    }

    /// The number of objects the count still takes, or zero after it refuses art.
    pub(crate) fn left(&self) -> u64 {
        SYMBOL_ART_MAX_NODES.saturating_sub(self.count.get())
    }

    /// Save the current symbol art count before an attempt that may be discarded.
    fn count(&self) -> u64 {
        self.count.get()
    }

    /// Restore a saved count from before a discarded attempt if it was within the allowance.
    fn restore(&self, count: u64) {
        if count <= SYMBOL_ART_MAX_NODES {
            self.count.set(count);
        }
    }

    /// `make` run to count the anchors of the art it gives, which is not drawn. Its objects are
    /// counted with those of the other art made this way and take none of the room of drawn art, nor
    /// of the art of images and nested symbol instances.
    /// → `false` once they pass the same limit.
    fn measuring<T>(&self, make: impl FnOnce() -> T) -> (T, bool) {
        let drawn = self.count.replace(self.measured.get());
        let (placed, nested) = (crate::group::PlacedTotal::placed(), crate::bake::nested_counts());
        let out = make();
        crate::group::PlacedTotal::restore(placed);
        crate::bake::restore_nested(nested);
        self.measured.set(self.count.replace(drawn));
        (out, self.measured.get() <= SYMBOL_ART_MAX_NODES)
    }

    /// Count the objects of `art`, including its opacity mask art: `false` once they would pass
    /// [`SYMBOL_ART_MAX_NODES`], and from then on for all art.
    pub(crate) fn charge_with_masks(&self, art: &Node) -> bool {
        self.charge_count(art.count_with_masks() as u64)
    }

    /// Count `count` more objects, as [`Self::charge_with_masks`] counts those of art, or as many
    /// segments that an operation cuts to a clipping path.
    pub(crate) fn charge_count(&self, count: u64) -> bool {
        let total = self.count.get().saturating_add(count);
        let fits = total <= SYMBOL_ART_MAX_NODES;
        self.count.set(if fits { total } else { u64::MAX });
        fits
    }

    /// Count `size` objects and anchors of art that raised copies are given, which later passes copy for
    /// each of them: `false` once they would pass [`SYMBOL_ART_MAX_NODES`], and from then on. They have a
    /// count of their own, so that the operation still runs without the raised areas past it.
    pub(crate) fn charge_copies(&self, size: u64) -> bool {
        let total = self.copied.get().saturating_add(size);
        let fits = total <= SYMBOL_ART_MAX_NODES;
        self.copied.set(if fits { total } else { u64::MAX });
        fits
    }

    /// Has comparing raised copies with their members, or giving them art, passed its limit? Both counts
    /// go on when the count of symbol art starts again or goes back ([`Self::restart_with`],
    /// [`Self::restore`]), as they stand for work that has been done.
    pub(crate) fn refused_copies(&self) -> bool {
        self.compared.get() == usize::MAX || self.copied.get() == u64::MAX
    }

    /// Has some symbol art been left out for passing [`SYMBOL_ART_MAX_NODES`]?
    pub(crate) fn spent(&self) -> bool {
        self.count.get() > SYMBOL_ART_MAX_NODES
    }

    /// Mark the symbol art allowance as exceeded so this counter refuses further art.
    pub(crate) fn spend(&self) {
        self.count.set(u64::MAX);
    }
}

/// [`evaluated`] with type and symbol instances inside live objects given as their art by
/// `outline`, and every symbol instance left in the result (a blend's steps, an instance in a
/// plain group) replaced by its art from `outline`, with the instance's name, visibility and
/// transparency. The live objects and symbol instances inside that art are given as their art in
/// turn, except an instance of a symbol that holds an instance of itself, of a symbol nested
/// more than [`vectorcraft_doc::depth::MAX_DEPTH`] deep, or whose art would take `nodes` past
/// [`SYMBOL_ART_MAX_NODES`], which stays as it is. An instance in a clipping path, which adds
/// nothing to the region, stays as well, and with [`outline_text`] every instance does. A visible
/// instance with geometry effects of its own stays too, unless `nodes` says that `outline` applies
/// them ([`SymbolNodes::with_drawn_instances`]). When `n` is a live object, and inside an envelope,
/// its art carries them, for the caller to apply as those of the other objects in it. Outside an
/// envelope, the art of an instance in perspective is on its plane, its own effects applied first; an
/// envelope draws it on its plane before it bends it. Type in the clipping path of a clip group that
/// an envelope maps is outlined without its frame and inline graphics, laid out with the room they
/// take, so the group clips to its letters. What clipping type paints becomes art beside that region
/// ([`separate_clipping_text_paint`]). The symbols of the art come from `doc`, and the swatches and
/// patterns of painted pieces from `paint_doc`.
pub(crate) fn evaluated_with(doc: Option<&Document>, paint_doc: Option<&Document>, n: &Node, outline: OutlineHook, nodes: &SymbolNodes) -> Node {
    resolved(doc, paint_doc, n, outline, nodes, &[], None)
}

/// `art`, the art `outline` gave an instance inside the art of the symbols named in `shown`, its own
/// symbol last, with the live objects and symbol instances inside it given as their art as
/// [`evaluated_with`] does, painted pieces with the swatches and patterns of `paint_doc`. `draw`
/// gives the art of each visible instance with geometry effects of its own
/// ([`has_instance_geometry`]) or in perspective outside the envelopes, called inside the art of the
/// symbols around the instance ([`crate::group::in_symbols`]). A visible instance without art, such as
/// one inside the art of its own symbol, draws nothing.
pub(crate) fn symbol_art_with(
    paint_doc: Option<&Document>,
    art: &Node,
    outline: OutlineHook,
    draw: OutlineHook,
    nodes: &SymbolNodes,
    shown: &[String],
) -> Node {
    resolved_with(None, paint_doc, art, outline, (nodes, shown, None), InstanceEffects::Draw(draw))
}

/// The art that `n`, a live object inside the art being evaluated, draws with the effects of its
/// own, as [`reshape`] gives it on its own: its geometry effects applied, and its remaining effects
/// but Pathfinder, which only a group or layer draws, on the group of that art. A live object
/// with a 3D effect keeps all of them in order on the group, as a group with one does
/// ([`crate::group::members_as_drawn`]). The box that Outline mode shows for a placed document draws
/// flat, so its 3D effects are left out ([`builds_solid`]). The Knockout Group of the art is that of a blend, and Off for the
/// other live objects and where a 3D effect builds a solid ([`live_knockout`]). Type in the art stays
/// type unless geometry effects, a 3D effect or a distorted Repeater reshape it. `None` when `n` has
/// no visible effect. With `reserve`, live art is charged while it is generated, and what outlining
/// type and the effects add to it once `n`'s art is made; a refusal gives an empty group. With
/// `draw`, which comes without `reserve`, the symbol instances in `n` are drawn as those around it
/// are ([`InstanceEffects::Draw`]), before the effects of `n`. The other arguments are those of
/// [`resolved`].
fn live_member_art(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    outline: OutlineHook,
    (nodes, shown, reserve): (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
    draw: Option<OutlineHook>,
) -> Option<Node> {
    if !n.appearance.effects.iter().any(|e| e.visible) {
        return None;
    }
    let _marked_frames = builds_solid(n).then(MarkedFramesLeftOut::enter);
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    let _total = live_total(n);
    let evaluated = draw.map(|draw| {
        let _later = later_effects_of(n);
        resolved_with(symbols, paint_doc, n, outline, (nodes, shown, reserve), InstanceEffects::Draw(draw))
    });
    // What generating the art charges, so that the charge for its growth leaves it out.
    let charged = Cell::new(0_usize);
    let counting = |count: usize| {
        let accepted = reserve.is_none_or(|charge| charge(count));
        if accepted {
            charged.set(charged.get().saturating_add(count));
        }
        accepted
    };
    let within = (nodes, shown, reserve.map(|_| &counting as ReserveArtwork<'_>));
    let left_out = crate::live::left_out();
    let art = art_with_own_effects(symbols, paint_doc, n, evaluated.as_ref(), outline, within);
    if let Some(charge) = reserve {
        let left_out = crate::live::left_out().wrapping_sub(left_out);
        let made = |art: &Node| art.count_with_masks().saturating_add(left_out);
        let growth = art.as_ref().map_or(0, |art| made(art).saturating_sub(n.count_with_masks()).saturating_sub(charged.get()));
        if !charge(growth) {
            return Some(Node::group(n.id, vec![]));
        }
    }
    art
}

/// Group or layer `n`, whose geometry effects an envelope bends with its art
/// ([`crate::bake_container_appearance`]), with these live objects among its members, at any depth
/// of its groups and layers outside clipping paths, and in the opacity masks that move with those,
/// as the art they draw with their own effects:
/// - each envelope, and each live object that holds one, other than a distorted Repeater. The
///   envelope's art also bends the symbol instances in it, as [`crate::expand_live_deep`] gives it.
///   Its strokes with a gradient along or across them stay strokes on the bent paths, because the
///   effects of `n` do not reshape gradient meshes. In a group that takes the shapes of its members
///   ([`PathShapes`]) only the symbol instances become art, and all of them stay as they are while
///   strokes are marked ([`MarkedStrokes`]).
/// - without `visible_only`, each hidden live object with visible effects of its own, still hidden.
///   The effects of `n` can then reshape it and leave its raster effects on it.
///
/// With `visible_only`, objects that do not draw stay as they are, except the root of the art of an
/// enabled mask, which draws also when it is hidden. `None` when `n` has no such member, and inside
/// [`MAX_HOOK_DEPTH`](vectorcraft_doc::live::MAX_HOOK_DEPTH) of these calls. Inside another call it
/// is also `None` for a group that shows a symbol whose art holds an instance of itself
/// ([`places_itself`]), which would go on without end.
pub(crate) fn container_members_as_art(doc: Option<&Document>, n: &Node, visible_only: bool) -> Option<Node> {
    thread_local! {
        /// How many calls are running, one inside another.
        static CONTAINERS: Cell<u32> = const { Cell::new(0) };
    }
    struct Running(u32);
    impl Drop for Running {
        fn drop(&mut self) {
            CONTAINERS.set(self.0);
        }
    }
    /// Is `n` a live object with an envelope whose art is made here?
    fn bends(n: &Node) -> bool {
        if !vectorcraft_doc::live::is_live(n) || marks_strokes() || matches!(&n.kind, NodeKind::Repeat(r) if r.distorted()) {
            return false;
        }
        let (mut envelope, mut instance) = (false, false);
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
            envelope |= matches!(c.kind, NodeKind::Envelope { .. });
            instance |= matches!(c.kind, NodeKind::SymbolInstance { .. });
        });
        envelope && (instance || !PathShapes::on())
    }
    fn gives_art(n: &Node, visible_only: bool) -> bool {
        if bends(n) {
            return n.visible || !visible_only;
        }
        !visible_only && !n.visible && vectorcraft_doc::live::is_live(n) && n.appearance.effects.iter().any(|e| e.visible)
    }
    fn holds_any(n: &Node, visible_only: bool) -> bool {
        if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || (visible_only && (!n.visible || n.is_template())) {
            return false;
        }
        let _shapes = PathShapes::for_members_of(n);
        let clip = n.clipping_path_index();
        let mut members = n.children().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip);
        members.any(|(_, c)| gives_art(c, visible_only) || holds_any(c, visible_only))
    }
    fn expand(doc: Option<&Document>, n: &mut Node, visible_only: bool, nodes: &SymbolNodes) {
        let _shapes = PathShapes::for_members_of(n);
        // Their raster effects also follow the Transform effects of the groups around them.
        let _later = later_effects_of(n);
        let clip = n.clipping_path_index();
        for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            let _hidden = c.draws_nothing().then(crate::HiddenArt::enter);
            if gives_art(c, visible_only) {
                let art = if bends(c) {
                    bent_member_art(doc, c, visible_only, nodes)
                } else {
                    art_with_own_effects(doc, doc, c, None, &outline_text, (nodes, &[], None))
                };
                if let Some(art) = art {
                    *c = Arc::new(Node { visible: c.visible, ..art });
                }
            } else if holds_any(c, visible_only) {
                expand(doc, Arc::make_mut(c), visible_only, nodes);
            }
        }
    }
    let running = CONTAINERS.get();
    let masked = |n: &Node| !marks_strokes() && has_moving_mask(n, MaskScope::default(), false, 0, None);
    if running >= vectorcraft_doc::live::MAX_HOOK_DEPTH || !(masked(n) || holds_any(n, visible_only)) {
        return None;
    }
    if running > 0 && doc.is_some_and(|doc| places_itself(doc, n, &mut vec![], &mut HashSet::new())) {
        return None;
    }
    CONTAINERS.set(running + 1);
    let _running = Running(running);
    let nodes = SymbolNodes::default();
    let mut out = n.clone();
    expand(doc, &mut out, visible_only, &nodes);
    // The art made above can have masks of its own, such as those of the copies in a repeat.
    if masked(&out) {
        let outlined = |art: &Node| {
            // The root of a mask that draws does so even when it is hidden.
            let shown = visible_only && !crate::HiddenArt::on();
            // The art is itself a member that can be an envelope.
            let root = Node { visible: art.visible || shown, ..art.clone() };
            let mut held = Node::group(NodeId(0), vec![Arc::new(root)]);
            if !holds_any(&held, visible_only) {
                return art.clone();
            }
            expand(doc, &mut held, visible_only, &nodes);
            held.children().and_then(|c| c.first()).map_or_else(|| art.clone(), |c| Node { visible: art.visible, ..(**c).clone() })
        };
        outline_moving_masks(&mut out, MaskScope::default(), false, 0, None, &outlined);
    }
    Some(out)
}

/// Does `n` show a symbol whose art holds an instance of itself, at any depth of the symbols placed
/// in it, opacity masks included? `open` has the symbols that the art `n` is in is shown by, and
/// `done` those that end. More symbols inside one another than
/// [`MAX_DEPTH`](vectorcraft_doc::depth::MAX_DEPTH) count as one that holds itself.
fn places_itself(doc: &Document, n: &Node, open: &mut Vec<String>, done: &mut HashSet<String>) -> bool {
    let mut names = vec![];
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
            names.push(symbol.clone());
        }
    });
    names.into_iter().any(|name| {
        if done.contains(&name) {
            return false;
        }
        if open.contains(&name) || open.len() >= vectorcraft_doc::depth::MAX_DEPTH {
            return true;
        }
        let Some(symbol) = doc.symbols.iter().find(|s| s.name == name) else { return false };
        open.push(name.clone());
        let itself = places_itself(doc, &symbol.art, open, done);
        open.pop();
        done.insert(name);
        itself
    })
}

/// The art that `n`, a live object in a group or layer whose effects reshape its members, draws with
/// the effects of its own, its envelopes bending what they bend and draw
/// ([`crate::live::expand_live_deep_showing`]). A distorted Repeater is evaluated in one step with its
/// boundary's effects, which are part of its own art, and the symbols in it become their art
/// ([`crate::live::outline_showing`]).
pub(crate) fn bent_member_art(doc: Option<&Document>, n: &Node, visible_only: bool, nodes: &SymbolNodes) -> Option<Node> {
    let _total = live_total(n);
    let distorted = matches!(&n.kind, NodeKind::Repeat(r) if r.distorted());
    if distorted {
        let outline = |c: &Node| crate::live::outline_showing(doc, c);
        return art_with_own_effects(doc, doc, n, None, &outline, (nodes, &[], None));
    }
    let drawn = {
        let _entered = enter_member(n);
        Some(crate::live::expand_live_deep_showing(doc, n, visible_only, nodes))
    };
    art_with_own_effects(doc, doc, n, drawn.as_ref(), &outline_text, (nodes, &[], None))
}

/// Take the mark of a symbol's art ([`vectorcraft_doc::NodeExtras::symbol_art`]) off the groups in
/// `n`, once the fills and strokes of the groups around them have painted.
pub(crate) fn unmark_symbol_art(n: &mut Node) {
    fn unmark(n: &mut Node) {
        if let Some(extras) = n.extras_if_any() {
            extras.symbol_art = false;
            if let Some(mask) = extras.mask.as_mut() {
                unmark(Arc::make_mut(&mut mask.art));
            }
        }
        for c in n.children_mut().into_iter().flatten() {
            unmark(Arc::make_mut(c));
        }
    }
    let mut marked = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| marked |= c.extras().symbol_art);
    if marked {
        unmark(n);
    }
}

/// The art of live object `n` with the effects of its own, as [`live_member_art`] gives it,
/// without charging the art the effects add. `evaluated` is `n` already evaluated, when it is given.
fn art_with_own_effects(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    evaluated: Option<&Node>,
    outline: OutlineHook,
    within: (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
) -> Option<Node> {
    let solid = builds_solid(n);
    let _applied = solid.then(|| KeptLiveEffects::set(false));
    if KEPT_LIVE_EFFECTS.get() && !solid && needs_outline(n) && !geometry_effects(n).is_empty() {
        // The art of a distorted Repeater has the boundary's effects on it, to apply before these.
        let (nodes, shown, reserve) = within;
        let art = evaluated.cloned().unwrap_or_else(|| resolved(symbols, paint_doc, n, outline, nodes, shown, reserve));
        let mut kept = Node::group(n.id, vec![Arc::new(art)]);
        // A Transform effect keeps the room of the raster effects before it, which are not kept.
        let mut effects = n.appearance.effects.clone();
        crate::raster::pin_list(&mut effects);
        effects.retain(|e| e.visible && is_geometry(&e.id));
        kept.appearance.effects = effects;
        return Some(kept);
    }
    let mut art = if !solid && needs_outline(n) && !geometry_effects(n).is_empty() {
        as_art_opts(symbols, paint_doc, n, evaluated, outline, within, (false, None, OutlinePaint::Standard))?
    } else if solid || matches!(&n.kind, NodeKind::Repeat(r) if r.distorted()) {
        dressed(outline_art_with(symbols, paint_doc, n, evaluated, outline, within, (ArtUse::Plain, OutlinePaint::Standard))?, n)
    } else {
        let (nodes, shown, reserve) = within;
        dressed(evaluated.cloned().unwrap_or_else(|| resolved(symbols, paint_doc, n, outline, nodes, shown, reserve)), n)
    };
    if solid {
        art.appearance.effects = n.appearance.effects.clone();
    } else {
        art.appearance.effects.retain(|e| !crate::is_three_d(&e.id));
    }
    art.appearance.effects.retain(|e| !crate::is_pathfinder(&e.id));
    art.knockout = live_knockout(n, &art);
    Some(art)
}

/// Do the visible 3D effects of live object `n` build a solid from its art ([`crate::solids::resolves_live`])?
/// Such solids never knock each other out, whatever the Knockout Group of `n` and of the group
/// around it. A group that takes the place of `n` with its 3D effects must therefore have
/// [`vectorcraft_doc::Knockout::Off`] to draw the same.
pub fn builds_solid(n: &Node) -> bool {
    crate::solids::resolves_live(n) && (crate::has_solid(n) || crate::has_revolve(n))
}

/// The Knockout Group of `art`, the art of live object `n`, whatever is around `n`: that of a blend,
/// except that On is Off when its steps show no knockout, and Off when a 3D effect of `n` builds a
/// solid ([`builds_solid`]) and for the other live objects
/// ([`vectorcraft_doc::live::draws_as_one_element`]).
fn live_knockout(n: &Node, art: &Node) -> vectorcraft_doc::Knockout {
    if builds_solid(n) || vectorcraft_doc::live::draws_as_one_element(n) {
        return vectorcraft_doc::Knockout::Off;
    }
    if n.knockout == vectorcraft_doc::Knockout::On && !vectorcraft_doc::blend::knockout_shows(art) {
        return vectorcraft_doc::Knockout::Off;
    }
    n.knockout
}

/// Take [`vectorcraft_doc::NodeExtras::operand_instance`] off `n` and the objects in it: the art of an
/// instance can be a single path.
fn unmark_instances(n: &mut Node) {
    if n.extras().operand_instance {
        n.extras_mut().operand_instance = false;
    }
    for c in n.children_mut().into_iter().flatten() {
        if c.extras().operand_instance || c.children().is_some() {
            unmark_instances(Arc::make_mut(c));
        }
    }
}

/// Is `n` a symbol instance with visible geometry effects of its own, or of its active fill or
/// stroke ([`has_item_geometry`])?
pub(crate) fn has_instance_geometry(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && (has_item_geometry(n) || !geometry_effects(n).is_empty())
}

/// [`evaluated_with`] inside the art of the symbols named in `shown`, outermost first. A placed
/// document whose file shows symbol instances or effects gives the art they draw at the file's
/// size, placed ([`crate::placed::file_art`]), and expansion continues on its remaining live art.
/// A visible live object inside `n` with effects of its own becomes the art it draws with them
/// ([`live_member_art`]), except in a clipping path and in the contents of an envelope
/// ([`Hooks::live_member`]), and its raster effects follow the Transform
/// effects of the groups and live objects around it inside `n` as well ([`later_effects_of`]). An
/// instance that art still holds ends the art of a symbol that holds itself, so it stays an
/// instance. The effects of `n` itself are left to the caller. An envelope bends its strokes and
/// effects as its options ask, except for [`PathShapes`].
/// `reserve` is charged for live art while it is generated. It is given only with an `outline` that
/// leaves symbol instances in place, and a placed document is then expanded without `file_art`,
/// which does not charge what it makes.
fn resolved(
    doc: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
    shown: &[String],
    reserve: Option<ReserveArtwork<'_>>,
) -> Node {
    let effects = match n.kind {
        _ if nodes.drawn_instances => InstanceEffects::InArt,
        _ if vectorcraft_doc::live::is_live(n) => InstanceEffects::Carry,
        _ => InstanceEffects::Stay,
    };
    resolved_with(doc, paint_doc, n, outline, (nodes, shown, reserve), effects)
}

/// Type `n`, or a group that holds type, with the inline graphics at the current size of their symbols
/// ([`InlineBounds::resolve`]). `None` when that changes nothing.
fn with_inline_resolved(bounds: &InlineBounds<'_>, n: &Node) -> Option<Node> {
    match &n.kind {
        NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => match bounds.resolve(t) {
            Cow::Owned(t) => Some(Node { kind: NodeKind::Text(Box::new(t)), ..n.clone() }),
            Cow::Borrowed(_) => None,
        },
        NodeKind::Group { children, clip: false } => {
            let mut out: Option<Node> = None;
            for (i, child) in children.iter().enumerate() {
                if let Some(new) = with_inline_resolved(bounds, child)
                    && let Some(slot) = out.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
                {
                    *slot = Arc::new(new);
                }
            }
            out
        }
        _ => None,
    }
}

/// [`resolved`], with `effects` for the instances outside the envelopes in `n`.
fn resolved_with(
    doc: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    outline: OutlineHook,
    (nodes, shown, reserve): (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
    effects: InstanceEffects<'_>,
) -> Node {
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    // Only the contents of an envelope reach the outline hook of live evaluation.
    let mapped = if matches!(effects, InstanceEffects::InArt) { effects } else { InstanceEffects::Carry };
    let inner = |m: &Node, _: usize, clipping: bool| match &m.kind {
        // The letters keep the room their inline graphics take at the current size of the symbols.
        NodeKind::Text(t) if clipping => match doc.filter(|_| t.runs.iter().any(|r| r.inline.is_some())).map(|d| d.inline_resolved(t)) {
            Some(Cow::Owned(t)) => clipping_text_region(&Node { kind: NodeKind::Text(Box::new(t)), ..m.clone() }),
            _ => clipping_text_region(m),
        },
        // An envelope maps the instances in it as plain art, which the groups in it paint.
        _ => {
            let _type_shapes = TypeOnOnePath::enter();
            nodes.for_envelope(|| art_of(doc, paint_doc, m, outline, (nodes, shown), mapped)).map(|mut art| {
                unmark_instances(&mut art);
                art
            })
        }
    };
    // What the type paints is laid out as its region is.
    let separate = |n: &Node| {
        let clip = n.clipping_path()?;
        let Some(clip) = doc.and_then(|d| with_inline_resolved(&d.inline_bounds(), clip)) else { return separate_type_paint(n) };
        let (at, mut n) = (n.clipping_path_index()?, n.clone());
        *n.children_mut()?.get_mut(at)? = Arc::new(clip);
        separate_type_paint(&n)
    };
    let placed = |file: &FileArt<'_>| crate::placed::file_art(doc?, file, outline, nodes, shown);
    // The hook of an inline graphic gives the art of an instance on its plane.
    let drawn = |m: &Node, clipping: bool| {
        (nodes.drawn_instances && matches!(m.kind, NodeKind::SymbolInstance { .. })) || (!clipping && crate::live::makes_solid(m))
    };
    // The instances left in the art of the live objects inside `n`, which `outline` has nothing more
    // to give for.
    let finished = RefCell::new(FinishedInstances::new());
    let live_member = |m: &Node, _: usize| {
        let draw = if let InstanceEffects::Draw(draw) = effects { Some(draw) } else { None };
        let art = live_member_art(doc, paint_doc, m, outline, (nodes, shown, reserve), draw)?;
        note_instances(&art, &mut finished.borrow_mut());
        Some(art)
    };
    // Counting what a copy holds takes none of the objects that the art of symbols and inline graphics
    // may still have. The art made for it has as many of its own, for all copies together, and a copy
    // past them has no room.
    let copy_anchors = |m: &Node| {
        let none = HashSet::new();
        let outlines = !KeepsType::on();
        let mut evaluates = false;
        m.walk(&mut |c| {
            evaluates |= match c.kind {
                NodeKind::Text(_) => outlines,
                NodeKind::SymbolInstance { .. } => true,
                _ => vectorcraft_doc::live::is_drawn_live(c),
            };
        });
        if !evaluates {
            return vectorcraft_doc::live::drawn_anchors(m, &none);
        }
        let (inlines, dropped) = (INLINES.get(), INLINES_DROPPED.get());
        let in_graphic = inlines.0 > 0;
        if in_graphic {
            INLINES.set((inlines.0, MEASURED_INLINES.get()));
        }
        let copy = Node::group(NodeId(0), vec![Arc::new(m.clone())]);
        let (art, mut fits) = nodes.measuring(|| {
            crate::geometry::measuring_effects(|| {
                // An instance with effects of its own is counted by its art too.
                let mut art = resolved_with(doc, paint_doc, &copy, outline, (nodes, shown, None), mapped);
                if outlines {
                    outline_nested_text(paint_doc, &mut art, false);
                }
                art
            })
        });
        let (_, objects) = INLINES.replace(inlines);
        if in_graphic {
            MEASURED_INLINES.set(objects);
            fits &= objects <= SYMBOL_ART_MAX_NODES;
        }
        INLINES_DROPPED.set(dropped);
        if fits { vectorcraft_doc::live::drawn_anchors(&art, &none) } else { usize::MAX }
    };
    let _shapes = PathShapes::for_members_of(n);
    let _total = live_total(n);
    // An export also bakes the clipping path of a clip group through here. Where something takes
    // the shapes of the paths, strokes and pattern fills already stay paint.
    let region = nodes.region.get() || (crate::bake::baking_clipping_path() && !PathShapes::on());
    crate::group::in_symbols(shown, || {
        let mut art = crate::live::with_distort_hooks(paint_doc, reserve, |h| {
            let hooks = Hooks {
                copy_anchors: Some(&copy_anchors),
                outline_at_depth: Some(DepthOutliner::new(&inner)),
                separate_clip: Some(&separate),
                symbols: doc,
                placed_art: if reserve.is_none() { Some(&placed) } else { None },
                live_member: Some(&live_member),
                enter_member: Some(&enter_member),
                reserve,
                on_plane: Some(&drawn),
                keep_distorted_images: crate::group::keeps_distorted_images(),
                ..h
            };
            vectorcraft_doc::live::expand_deep_hooks(n, hooks.in_clipping_path(region))
        });
        if !region {
            instances_as_art(doc, paint_doc, &mut art, outline, (nodes, shown), effects, &finished.borrow());
        }
        // A live object in the art that an envelope bends is evaluated on its own only for its own
        // effects ([`live_member_art`]), which run on what the object draws on the page.
        if nodes.in_envelope() && vectorcraft_doc::live::is_live(n) {
            draw_flat_art(paint_doc, &mut art, nodes);
        }
        art
    })
}

/// `n`, a group or layer in an envelope with a 3D effect, with the flat art in it, or all of its art
/// when it is marked itself, drawn on the plane ([`draw_flat_art`]), as the solid is made of what the
/// page shows. `None` when nothing in it is flat.
pub(crate) fn flat_art_drawn(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut any = false;
    n.walk(&mut |c| any |= c.extras().flat_of.is_some());
    any.then(|| {
        let mut n = n.clone();
        draw_flat_art(doc, &mut n, &SymbolNodes::default());
        n
    })
}

/// Draw the flat art of the instances in perspective under `n` ([`vectorcraft_doc::NodeExtras::flat_of`])
/// on their planes ([`draw_instance_on_plane`]), and then `n` itself when it is marked. Fitted gradients
/// stay fitted ([`FittedGradients`]). All of them share `nodes`, the objects that one evaluation may
/// make ([`vectorcraft_doc::live::MAX_GENERATED`]) and the placement limit running here. Flat art that
/// one of these has no room for is empty, and so is the flat art after it. Art left out so adds to the
/// [`vectorcraft_doc::live::generation_refusals`], and unless it is hidden it fails an evaluation that
/// requires whole effects ([`crate::try_whole_effects`]).
fn draw_flat_art(doc: Option<&Document>, n: &mut Node, nodes: &SymbolNodes) {
    fn draw_members(doc: Option<&Document>, n: &mut Node, nodes: &SymbolNodes, shown: bool, fits: &mut bool) {
        for c in n.children_mut().into_iter().flatten() {
            let c = Arc::make_mut(c);
            let shown = shown && c.visible;
            draw_members(doc, c, nodes, shown, fits);
            if let Some(h) = c.extras_if_any().and_then(|e| e.flat_of.take()) {
                // What the effects of hidden art leave out is no loss either.
                let mut draw = || draw_instance_on_plane(doc, c, *h, nodes);
                *fits = *fits && if shown { draw() } else { crate::trial_effects(draw).0 };
                if !*fits {
                    leave_out(c, shown);
                }
            }
        }
    }
    fn leave_out(n: &mut Node, shown: bool) {
        *n = Node::group(n.id, vec![]);
        if shown {
            // An edit that keeps the art, such as Expand, fails instead of losing it.
            crate::note_incomplete_effect();
        }
    }
    let mut any = false;
    n.walk(&mut |c| any |= c.extras().flat_of.is_some());
    if any {
        let _fitted = FittedGradients::enter(true);
        vectorcraft_doc::live::with_generation_budget(vectorcraft_doc::live::MAX_GENERATED, || {
            let mut fits = true;
            draw_members(doc, n, nodes, true, &mut fits);
            if let Some(h) = n.extras_if_any().and_then(|e| e.flat_of.take()) {
                fits = fits && draw_on_plane(doc, n, *h, nodes);
                if !fits {
                    leave_out(n, true);
                }
            }
            if !fits {
                vectorcraft_doc::live::note_generation_refusal();
            }
        });
    }
}

/// [`draw_on_plane`] for group `n`, the flat art of a symbol instance with the instance's own effects.
/// Its geometry effects run on the flat art, as on the page, and are gone from `n`. The objects they
/// add count toward `nodes` and the placement limit too, and the copies that the Transform effects of
/// `n` and of the groups in it ask for, and the characters of the type that the effects outline, are
/// counted before any is made.
pub(crate) fn draw_instance_on_plane(doc: Option<&Document>, n: &mut Node, h: craft_geom::Homography, nodes: &SymbolNodes) -> bool {
    use vectorcraft_doc::live;

    if !live::reserve_placement_work(|| 0) {
        return false;
    }
    if !geometry_effects(n).is_empty() {
        let refusals = live::generation_refusals();
        let before = n.count_with_masks();
        let copied = copied_count(n).saturating_sub(before as u64);
        if copied > nodes.left() || !live::has_work_room(usize::try_from(copied).unwrap_or(usize::MAX)) {
            return false;
        }
        let growth = |art: &Option<Node>| art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(before));
        let evaluate = || {
            let room = live::reserve_placement_work(|| TypeCount::combined(doc, n, true).total());
            // The 3D effects in the art run after the instance's own effects, as on the page.
            if room { crate::group::keeping_three_d_members(|| crate::group::evaluate_container(doc, n)) } else { None }
        };
        let Some(art) = live::charging_unreserved(evaluate, growth) else { return false };
        if live::generation_refusals() != refusals || !nodes.charge_count(growth(&art) as u64) {
            return false;
        }
        if let Some(art) = art {
            *n = art;
        }
    }
    draw_on_plane(doc, n, h, nodes)
}

/// Draw flat art `n` on the plane of `h`, the type in it outlined and the live objects in it
/// evaluated, those with effects of their own as they draw. Type and a live object become a group. The
/// symbol art made counts toward `nodes`, and every object made toward the placement limit running here
/// ([`vectorcraft_doc::live::reserve_placement_work`]): copies, blend steps, symbol art and the
/// characters of type before they are made. `false` when either, or the evaluation around it, has no
/// room for the art, and `n` is then incomplete.
fn draw_on_plane(doc: Option<&Document>, n: &mut Node, h: craft_geom::Homography, nodes: &SymbolNodes) -> bool {
    use vectorcraft_doc::live;

    let refusals = live::generation_refusals();
    let fits = || live::reserve_placement_work(|| 0) && live::generation_refusals() == refusals;
    let before = n.count_with_masks();
    let draw = || {
        let is_live = live::is_live(n);
        if is_live || matches!(n.kind, NodeKind::Text(_)) {
            *n = Node::group(n.id, vec![Arc::new(n.clone())]);
        }
        let has_live = is_live || live::subtree_has_live(n);
        // Evaluation outlines the type in envelopes, that in the masks there included, and leaves type
        // that it copies as type. The type in masks that it leaves is counted when they are outlined.
        let typed = if has_live { TypeCount::new(doc, true, false).count(n) } else { Typed { art: characters(n), masks: 0 } };
        if !live::reserve_placement_work(|| typed.total()) {
            return None;
        }
        if has_live {
            *n = nodes.apart(|nodes| evaluated_with(doc, doc, n, &|m| crate::outline_object(doc, m), nodes));
            if nodes.spent() {
                return None;
            }
        }
        if !fits() || !live::reserve_placement_work(|| characters(n).saturating_sub(typed.art)) {
            return None;
        }
        outline_nested_text(doc, n, false);
        transform_items(n, doc);
        // As `project_leaves` projects it, with the type in each mask reserved as well.
        let room = |typed: usize| live::reserve_placement_work(|| typed);
        let outlined = |m: &Node| if fits() { as_mask_art(m, |m| outlined_unreserved(doc, m, Some(&room))) } else { m.clone() };
        linking_design_masks(n, Some(&h), &outlined, |art| project_art(art, &h, false, None));
        project_instances_with_masks(n, &h, &outlined);
        Some(n.count_with_masks())
    };
    let drawn = live::charging_unreserved(draw, |made| made.map_or(0, |made| made.saturating_sub(before)));
    drawn.flatten().is_some() && fits()
}

/// How many characters the type under `n` holds, ruby readings included.
fn characters(n: &Node) -> usize {
    let mut count = 0_usize;
    n.walk(&mut |c| {
        if let NodeKind::Text(t) = &c.kind {
            count = count.saturating_add(characters_in(t));
        }
    });
    count
}

/// The room that the type in `art` takes while the instances in it are drawn on their planes. The effects
/// of an instance and its plane each reserve the characters of type that is still to be outlined, that in
/// opacity masks and type that draws nothing included ([`draw_instance_on_plane`]). Type that draws nothing
/// stays type, so the plane reserves it in each copy that the effects make ([`blank_type_in_copies`]). 0
/// when there are more than any limit has room for, so that drawing them is refused.
fn typed_room_on_planes(doc: Option<&Document>, art: &Node) -> usize {
    let symbols = vectorcraft_doc::live::subtree_has_live(art) || combines_instances(art);
    let mut count = TypeCount::new(doc, symbols, true);
    count.masks = Some(MovingMasks { maps: true, effects: true, ..Default::default() });
    let typed = count.count(art);
    let total = typed.art.max(characters(art)).saturating_add(typed.masks);
    if total == usize::MAX { 0 } else { total.saturating_mul(2).saturating_add(blank_type_in_copies(art, 1)) }
}

/// The characters of the type of spaces alone in `n`, opacity masks included, that the copies of the
/// Transform effects on and around it hold beside the type itself. `placed` is how many times the
/// effects around `n` place it.
fn blank_type_in_copies(n: &Node, placed: usize) -> usize {
    let placed = placed.saturating_mul(usize::try_from(own_transform_copies(n)).unwrap_or(usize::MAX));
    let own = match &n.kind {
        NodeKind::Text(t) if texts_in(t).all(|text| text.chars().all(char::is_whitespace)) => characters_in(t).saturating_mul(placed - 1),
        _ => 0,
    };
    let mask = n.extras().mask.as_deref().map_or(0, |m| blank_type_in_copies(&m.art, placed));
    let members = n.children().into_iter().flatten().map(|c| blank_type_in_copies(c, placed));
    members.fold(own.saturating_add(mask), usize::saturating_add)
}

/// The characters of `t` and of its ruby readings, which are outlined with it
/// ([`collect_glyph_outlines`]). Overset ones count too, as nothing is laid out for this.
fn characters_in(t: &TextObject) -> usize {
    texts_in(t).fold(0, |count: usize, text| count.saturating_add(text.chars().count()))
}

/// The text of each run of `t`, and each ruby reading over some of it. Type on a path draws no
/// readings.
fn texts_in(t: &TextObject) -> impl Iterator<Item = &str> {
    let on_path = matches!(t.kind, TextKind::OnPath { .. });
    let readings = t.ruby.iter().filter(move |r| !on_path && r.start < r.end).map(|r| r.text.as_str());
    t.runs.iter().map(|r| r.text.as_str()).chain(readings)
}

/// Does each instance of `r` draw one of its source objects and not all of them?
fn places_one_source(r: &RepeatSpec) -> bool {
    use vectorcraft_doc::repeater::RepeaterGeometry;
    use vectorcraft_doc::repeater_sources::SourceSelection;

    let RepeatKind::Repeater(grid) = &r.kind else { return false };
    grid.geometry == RepeaterGeometry::Template || grid.source_selection != SourceSelection::Together
}

/// Is there a compound shape or a Pathfinder effect under `n` that takes symbol instances as art?
fn combines_instances(n: &Node) -> bool {
    let mut any = false;
    n.walk(&mut |c| any |= crate::group::has_pathfinder(c));
    any
}

/// What evaluating the art around an object does to it that outlines the type in opacity masks.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct MovingMasks {
    /// The scope around the object: the masks that move with it are outlined.
    scope: MaskScope,
    /// An envelope bends the art, and evaluates the art of the masks with it. The type in other masks is
    /// outlined as [`outlined_mask_art`] outlines it.
    bends: bool,
    /// An envelope bends the art or a plane takes it, with the masks of every kind of object.
    maps: bool,
    /// Geometry effects apply. They leave the masks of some objects ([`Self::takes_mask_of`]) and
    /// outline the art of the instances with effects of their own.
    effects: bool,
    /// The object is in a key of a blend, whose steps have its effects without its mask.
    steps: bool,
}

impl MovingMasks {
    /// Is the type in a mask of `n` that moves outlined? Geometry effects leave the mask of an image or
    /// symbol instance that they neither turn into a group nor draw the mask of first
    /// ([`crate::group::has_undrawn_mask`]). `symbols` tells that instances become groups.
    fn takes_mask_of(self, n: &Node, symbols: bool) -> bool {
        let stays = match n.kind {
            NodeKind::Image(_) => true,
            NodeKind::SymbolInstance { .. } => !symbols,
            _ => false,
        };
        self.maps || !stays || if has_own_effects_art(n) { self.draws_effects_of(n) } else { crate::group::has_undrawn_mask(n) }
    }

    /// Do geometry effects around `n` make its art with its own effects first ([`own_effects_art`])? An
    /// image or symbol instance whose mask holds more than paths and type stays as it is
    /// ([`crate::group::members_as_drawn`]), except where the mask is evaluated before them.
    fn draws_effects_of(self, n: &Node) -> bool {
        self.effects && has_own_effects_art(n) && (self.maps || !crate::group::has_placed_mask(n))
    }
}

/// How the masks of the members of `n` move, where `around` is how those around them do: an envelope
/// bends them, a live object with geometry effects reshapes them ([`art_with_own_effects`]), and an
/// instance in perspective puts them on its plane ([`crate::group::instance_on_plane`]). `None` when
/// evaluation leaves them, for [`linking_design_masks`] to outline. Hidden objects count as shown ones.
fn member_masks(n: &Node, around: Option<MovingMasks>) -> Option<MovingMasks> {
    let bends = matches!(n.kind, NodeKind::Envelope { .. });
    let maps = bends || on_own_plane(n);
    let effects = match &n.kind {
        NodeKind::Repeat(r) if r.distorted() => n.appearance.effects.iter().any(|e| e.visible),
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            !builds_solid(n) && !geometry_effects(n).is_empty()
        }
        _ => false,
    };
    if !maps && !effects {
        return around;
    }
    let around = around.unwrap_or_default();
    Some(MovingMasks { bends: around.bends || bends, maps: around.maps || maps, effects: around.effects || effects, ..around })
}

/// Is `n` a symbol instance in perspective? Evaluation draws its art on its plane, the type outlined.
fn on_own_plane(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) && n.projection().is_some()
}

/// Characters that [`TypeCount`] counts.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Typed {
    /// Those outside opacity masks.
    art: usize,
    /// Those in opacity masks.
    masks: usize,
}

impl Typed {
    /// More than any limit has room for.
    const MAX: Self = Self { art: usize::MAX, masks: 0 };

    fn total(self) -> usize {
        self.art.saturating_add(self.masks)
    }

    fn plus(self, other: Self) -> Self {
        Self { art: self.art.saturating_add(other.art), masks: self.masks.saturating_add(other.masks) }
    }

    fn times(self, copies: usize) -> Self {
        Self { art: self.art.saturating_mul(copies), masks: self.masks.saturating_mul(copies) }
    }

    /// The more of each.
    fn most(self, other: Self) -> Self {
        Self { art: self.art.max(other.art), masks: self.masks.max(other.masks) }
    }
}

/// Counts the characters that outlining art outlines, before the live objects in it are made: the type
/// in a Repeat once for each instance, the longest of its sources when an instance draws one of them,
/// the type in a blend once more for each step, in which the nearer key gives it its type, a member that
/// blends to several counted for each of them, and that in a member of an Intertwine once more for each
/// area where it is raised. The type in opacity masks counts where evaluation outlines it
/// ([`MovingMasks`]).
struct TypeCount<'a> {
    doc: Option<&'a Document>,
    /// Is the type in the art of every symbol instance outlined too? Where it is not, only that of an
    /// instance with geometry effects of its own is.
    symbols: bool,
    /// Do reshaping effects in the art being counted apply to the instances they reach?
    scoped: bool,
    /// How the masks of the art being counted move, when the type in them is outlined.
    masks: Option<MovingMasks>,
    /// The symbols whose art is being counted, outermost first. One inside itself adds nothing, nor does
    /// one inside [`vectorcraft_doc::depth::MAX_DEPTH`] others, as [`art_of`] draws neither.
    shown: Vec<&'a str>,
    /// The characters in each symbol counted so far, by how many others it was in, `symbols` and `masks`.
    /// `None` when something in it added nothing for the symbols around it: under others it can hold
    /// more.
    seen: HashMap<(&'a str, usize, bool, Option<MovingMasks>), Option<Typed>>,
    /// The instances of each Repeat counted so far, and for each pair of keys of each blend the steps
    /// that are nearer each ([`vectorcraft_doc::blend::blend_steps_by_key`]).
    copies: HashMap<*const Node, Vec<usize>>,
    /// While the keys of a blend are counted, what is known of each object in them.
    held: Option<HashMap<*const Node, Held>>,
    /// How many instances added nothing for the symbols around the one they are in.
    cut: usize,
    /// How many objects and bytes of type the symbols held that were counted again, up to
    /// [`SYMBOL_ART_MAX_NODES`].
    recounted: u64,
}

impl<'a> TypeCount<'a> {
    /// With `effects`, geometry effects apply to the art counted.
    fn new(doc: Option<&'a Document>, symbols: bool, effects: bool) -> Self {
        let masks = effects.then(|| MovingMasks { effects, ..Default::default() });
        Self { doc, symbols, scoped: false, masks, shown: Vec::new(), seen: HashMap::new(), copies: HashMap::new(), held: None, cut: 0, recounted: 0 }
    }

    fn combined(doc: Option<&'a Document>, n: &'a Node, effects: bool) -> Typed {
        Self { scoped: true, ..Self::new(doc, combines_instances(n), effects) }.count(n)
    }

    /// The characters in `n`, [`Typed::MAX`] when symbols that hold each other are counted again too
    /// often.
    fn count(mut self, n: &'a Node) -> Typed {
        let count = self.of(n);
        if self.recounted > SYMBOL_ART_MAX_NODES { Typed::MAX } else { count }
    }

    fn of(&mut self, n: &'a Node) -> Typed {
        let (mask, own) = self.parts(n);
        mask.plus(own)
    }

    /// The characters in the opacity mask of `n`, and those in `n` without it.
    fn parts(&mut self, n: &'a Node) -> (Typed, Typed) {
        let (around, symbols, scoped) = (self.masks, self.symbols, self.scoped);
        let inside = around.map(|around| MovingMasks { scope: around.scope.at(n), ..around });
        let mut mask = Typed::default();
        if let Some(inside) = inside
            && let Some(m) = n.extras().mask.as_deref().filter(|m| inside.scope.moves(m))
            && inside.takes_mask_of(n, symbols)
        {
            self.masks = Some(MovingMasks { scope: inside.scope.mask_art(), ..inside });
            self.symbols = (inside.bends && symbols) || combines_instances(&m.art);
            self.scoped = true;
            mask.masks = self.of(&m.art).total();
            (self.symbols, self.scoped) = (symbols, scoped);
        }
        self.masks = member_masks(n, inside);
        self.symbols |=
            scoped && !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && reshapes_instance_art(&n.appearance.effects);
        // An envelope bends the solid that a 3D effect makes of the instances in `n`.
        self.symbols |= inside.is_some_and(|inside| inside.bends) && (crate::has_solid(n) || crate::has_revolve(n));
        let own = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. }
                if inside.is_some_and(|inside| inside.draws_effects_of(n) || inside.steps && inside.effects && has_own_effects_art(n)) =>
            {
                // The effects of the fill and stroke of `n` go on to the instances in its art.
                self.symbols |= has_item_geometry(n);
                self.of_symbol(symbol)
            }
            _ => self.members(n),
        };
        (self.masks, self.symbols) = (around, symbols);
        if let Some(held) = &mut self.held {
            let held = held.entry(std::ptr::from_ref(n)).or_default();
            held.own = held.own.most(own);
        }
        (mask, own)
    }

    /// The numbers that `count` gives for the Repeat or blend `n`, from the first time it is counted.
    fn copies_of(&mut self, n: &'a Node, count: impl FnOnce() -> Vec<usize>) -> Vec<usize> {
        self.copies.entry(std::ptr::from_ref(n)).or_insert_with(count).clone()
    }

    /// The characters in `n` without its opacity mask.
    fn members(&mut self, n: &'a Node) -> Typed {
        match &n.kind {
            NodeKind::Text(t) => Typed { art: characters_in(t), masks: 0 },
            NodeKind::SymbolInstance { symbol, .. } if self.symbols => self.of_symbol(symbol),
            NodeKind::Repeat(r) => {
                let each = if places_one_source(r) {
                    r.repeated().iter().fold(Typed::default(), |most, source| most.most(self.of(source)))
                } else {
                    self.of_all(r.repeated())
                };
                // The boundary of a clipped Repeater clips its instances, with its mask.
                let clip = match (&r.kind, r.boundary()) {
                    (RepeatKind::Repeater(grid), Some(boundary)) if grid.clipped => self.parts(boundary).0,
                    _ => Typed::default(),
                };
                if each == Typed::default() && clip == each {
                    return each;
                }
                let doc = self.doc;
                let instances = self.copies_of(n, || vec![r.instances(doc)]).first().copied().unwrap_or(1);
                each.times(instances).plus(clip.times(instances.min(1)))
            }
            NodeKind::Blend { children, spec } => self.of_blend(n, children, spec),
            // Each member is copied for each area where it is raised.
            NodeKind::Intertwine { children } => children.iter().fold(Typed::default(), |count, c| {
                let raised = vectorcraft_doc::intertwine::tier_areas(c).count();
                count.plus(self.of(c).times(raised.saturating_add(1)))
            }),
            _ => n.children().map_or_else(Typed::default, |children| self.of_children(n, children)),
        }
    }

    /// The characters in the `children` of `n`. An envelope bends the background, fill and stroke that a
    /// clipping path paints as copies of it, each with its opacity mask ([`Node::clip_paint`]). The
    /// background holds no type, and the region of a path has no mask.
    fn of_children(&mut self, n: &'a Node, children: &'a [Arc<Node>]) -> Typed {
        if n.clips()
            && let Some((clip, clipped)) = vectorcraft_doc::split_clipping_path(children)
            && self.masks.is_some_and(|masks| masks.bends)
            && crate::clip::clip_paints(clip)
        {
            let paint = clip.clip_paint();
            let painted = usize::from(paint.fill.is_some()) + usize::from(paint.stroke.is_some());
            let masked = painted + usize::from(paint.background.is_some()) + usize::from(matches!(clip.kind, NodeKind::Text(_)));
            let (mask, own) = self.parts(clip);
            if let Some(held) = self.held.as_mut().and_then(|held| held.get_mut(&std::ptr::from_ref::<Node>(clip))) {
                held.fill |= paint.fill.is_some();
                held.stroke |= paint.stroke.is_some();
            }
            return mask.times(masked).plus(own.times(1 + painted)).plus(self.of_all(clipped));
        }
        self.of_all(children)
    }

    fn of_all(&mut self, nodes: impl IntoIterator<Item = &'a Arc<Node>>) -> Typed {
        nodes.into_iter().fold(Typed::default(), |count, n| count.plus(self.of(n)))
    }

    fn of_symbol(&mut self, symbol: &'a str) -> Typed {
        let depth = self.shown.len();
        // Whatever is around, these add nothing here.
        if depth >= vectorcraft_doc::depth::MAX_DEPTH || self.shown.last() == Some(&symbol) {
            return Typed::default();
        }
        if self.shown.contains(&symbol) {
            self.cut += 1;
            return Typed::default();
        }
        if self.recounted > SYMBOL_ART_MAX_NODES {
            return Typed::MAX;
        }
        let key = (symbol, depth, self.symbols, self.masks);
        let seen = self.seen.get(&key).copied();
        if let Some(Some(count)) = seen {
            return count;
        }
        let Some(sym) = self.doc.and_then(|d| d.symbols.iter().find(|s| s.name == symbol)) else { return Typed::default() };
        if seen.is_some() {
            vectorcraft_doc::swatches::walk_with_masks(&sym.art, &mut |n| {
                let bytes: u64 = if let NodeKind::Text(t) = &n.kind { texts_in(t).map(|text| 1 + text.len() as u64).sum() } else { 0 };
                self.recounted = self.recounted.saturating_add(1 + bytes);
            });
        }
        if self.recounted > SYMBOL_ART_MAX_NODES {
            return Typed::MAX;
        }
        let (cut, symbols, scoped) = (self.cut, self.symbols, self.scoped);
        self.shown.push(symbol);
        self.symbols |= combines_instances(&sym.art);
        self.scoped = true;
        let count = self.of(&sym.art);
        (self.symbols, self.scoped) = (symbols, scoped);
        self.shown.pop();
        self.seen.insert(key, (self.cut == cut).then_some(count));
        count
    }

    /// The characters in the blend `n` of `keys`. The steps have no opacity mask of their own, whatever
    /// the keys have. Those of the members of the keys count in each step: a step between unlike members
    /// keeps them.
    fn of_blend(&mut self, n: &'a Node, keys: &'a [Arc<Node>], spec: &BlendSpec) -> Typed {
        self.masks = self.masks.map(|masks| MovingMasks { steps: true, ..masks });
        let around = self.held.replace(HashMap::new());
        let all = self.of_all(keys);
        let held = std::mem::replace(&mut self.held, around).unwrap_or_default();
        if all == Typed::default() {
            return all;
        }
        let steps = self.copies_of(n, || vectorcraft_doc::blend::blend_steps_by_key(keys, spec).into_flattened());
        steps.as_chunks::<2>().0.iter().zip(keys.windows(2)).fold(all, |all, (steps, pair)| match (steps, pair) {
            (&[near_a, near_b], [a, b]) if (near_a, near_b) != (0, 0) => {
                let [from_a, from_b] = typed_in_step(a, b, &held);
                all.plus(from_a.times(near_a)).plus(from_b.times(near_b))
            }
            _ => all,
        })
    }
}

/// What [`TypeCount`] knows of an object in a key of a blend.
#[derive(Clone, Copy, Default)]
struct Held {
    /// The characters in it without its opacity mask: the most, for one that is there more than once.
    own: Typed,
    /// Does an envelope bend copies of it with the fill and the stroke that it paints as a clipping path?
    fill: bool,
    stroke: bool,
}

/// The characters in a blend step between `a` and `b` that takes its type from `a`, and in one that
/// takes it from `b`, where `held` tells of the objects in the keys. Where the two blend member by
/// member, the step draws a member for each pair, so one that blends to several counts for each of them,
/// and one with no counterpart counts whichever the step takes the others from
/// ([`vectorcraft_doc::blend::member_pairs_of`]). The step can take the effects of either object, and
/// effects outline the type of a symbol instance, so an object with instances that may not be outlined
/// yet counts at least as much as the one it blends with. A step can have the fill of one clipping path
/// and the stroke of the other.
fn typed_in_step(a: &Node, b: &Node, held: &HashMap<*const Node, Held>) -> [Typed; 2] {
    let [x, y] = [a, b].map(|n| held.get(&std::ptr::from_ref(n)).copied().unwrap_or_default());
    if x.own.plus(y.own) == Typed::default() {
        return [Typed::default(); 2];
    }
    let copies = 1 + usize::from(x.fill || y.fill) + usize::from(x.stroke || y.stroke);
    let [from_a, from_b] = match vectorcraft_doc::blend::member_pairs_of(a, b) {
        Some(pairs) => pairs.into_iter().fold([Typed::default(); 2], |[from_a, from_b], pair| {
            let [x, y] = match pair {
                (Some(x), Some(y)) => typed_in_step(x, y, held),
                (Some(lone), None) | (None, Some(lone)) => typed_in_step(lone, lone, held),
                (None, None) => return [from_a, from_b],
            };
            [from_a.plus(x), from_b.plus(y)]
        }),
        None => [(a, x, y), (b, y, x)].map(|(n, this, other)| {
            // An instance that counts already is outlined whatever effects the step takes.
            let counted = matches!(n.kind, NodeKind::SymbolInstance { .. }) && this.own != Typed::default();
            if !counted && crate::placed::holds_instance(n) { other.own } else { Typed::default() }
        }),
    };
    [x.own.most(from_a).times(copies), y.own.most(from_b).times(copies)]
}

thread_local! {
    /// Do the gradients of projected art stay fitted ([`FittedGradients`])?
    static FITTED_GRADIENTS: Cell<bool> = const { Cell::new(false) };
}

/// Until it is dropped, the gradients that projected art ([`project_leaves`]) fits to its box fit the
/// box of what the plane draws ([`vectorcraft_doc::Appearance::refit_gradients_of`]) instead of
/// staying at a place, so they go with the art when an envelope bends it.
pub struct FittedGradients(bool);

impl FittedGradients {
    pub fn enter(on: bool) -> Self {
        Self(FITTED_GRADIENTS.replace(on))
    }
}

impl Drop for FittedGradients {
    fn drop(&mut self) {
        FITTED_GRADIENTS.set(self.0);
    }
}

/// Symbol instances in finished art, by address. Each is held, so no other node takes its address.
type FinishedInstances = HashMap<*const Node, Arc<Node>>;

/// Adds the symbol instances under `n` to `out`.
fn note_instances(n: &Node, out: &mut FinishedInstances) {
    for c in n.children().into_iter().flatten() {
        if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
            out.insert(Arc::as_ptr(c), Arc::clone(c));
        } else {
            note_instances(c, out);
        }
    }
}

/// `n`'s art from `outline`, inside the art of the symbols named in `shown`. For a symbol instance
/// it is the symbol's art with the live objects and instances inside it given as their art in turn
/// ([`resolved`]); `None` for an instance of a symbol in `shown` (one that holds an instance of
/// itself), for every instance once `shown` holds [`vectorcraft_doc::depth::MAX_DEPTH`] symbols,
/// and for an instance whose symbol's art, opacity masks included, `nodes` cannot take
/// ([`SymbolNodes::charge_with_masks`]). In an inline graphic, the depth limit records a dropped
/// graphic ([`note_inline_instance_past_depth`]). When `outline` itself gives nested instances as
/// their art ([`inline_member_art`]) and stops at that limit, the instances left in its art stay as
/// they are. Any other `outline` gives the art without the geometry effects of the instance's active
/// fill and stroke, which it then carries ([`add_instance_row_effects`]), except for an envelope
/// ([`SymbolNodes::in_envelope`]). `effects` is for the instances inside the art. When the art
/// carries the effects of `n` ([`InstanceEffects::Carry`]), the raster effects inside it follow the
/// Transform effects of `n` as well ([`later_effects_of`]), and the copies that those ask for count
/// toward `nodes` too, multiplied with those the art inside carries.
fn art_of(
    doc: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    outline: OutlineHook,
    (nodes, shown): (&SymbolNodes, &[String]),
    effects: InstanceEffects<'_>,
) -> Option<Node> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return outline(n) };
    if shown.contains(symbol) {
        return None;
    }
    if shown.len() >= vectorcraft_doc::depth::MAX_DEPTH {
        note_inline_instance_past_depth();
        return None;
    }
    // The hook of an inline graphic records the graphics it leaves out itself.
    if nodes.spent() && !nodes.drawn_instances {
        return None;
    }
    let past_depth = INSTANCES_PAST_DEPTH.get();
    let mut art = nodes.in_region(false, || outline(n))?;
    if !nodes.drawn_instances && !nodes.in_envelope() {
        let rows = add_instance_row_effects(paint_doc, n, &mut art);
        if matches!(effects, InstanceEffects::Draw(_)) && has_instance_row_raster(n) {
            // The art around the instance is outlined without these effects.
            outline_type_with_rows(paint_doc, &mut art, rows);
        }
    }
    if !nodes.charge_with_masks(&art) {
        return None;
    }
    let mut inside = shown.to_vec();
    inside.push(symbol.clone());
    if INSTANCES_PAST_DEPTH.get() != past_depth {
        // An instance the limit left in `art` is nearer the top here than where it was refused.
        inside.resize(vectorcraft_doc::depth::MAX_DEPTH, symbol.clone());
    }
    let carries = matches!(effects, InstanceEffects::Carry);
    let later = if carries { later_effects_of(n) } else { None };
    let art = nodes.in_region(false, || resolved_with(doc, paint_doc, &art, outline, (nodes, &inside, None), effects));
    drop(later);
    if carries && own_transform_copies(n) > 1 {
        let count = copied_count(&art);
        if !nodes.charge_count(copied_art_nodes(n, &art, count).saturating_sub(count)) {
            return None;
        }
    }
    Some(art)
}

/// How many objects `n` holds, itself and opacity masks included, once the visible Transform effects
/// of the groups and layers in it, such as those the art of symbol instances carries
/// ([`InstanceEffects::Carry`]), have made their copies ([`copied_art_nodes`]).
fn copied_count(n: &Node) -> u64 {
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return n.count_with_masks() as u64 };
    let mask = n.extras().mask.as_deref().map_or(0, |m| m.art.count_with_masks()) as u64;
    let count = children.iter().fold(mask.saturating_add(1), |count, c| count.saturating_add(copied_count(c)));
    if own_transform_copies(n) > 1 { copied_art_nodes(n, n, count) } else { count }
}

/// `art`, the art of symbol instance `n`, in the place of `n`: with its name, visibility and
/// transparency, its shape mode in a compound shape and its attributes ([`Node::stand_in_for`]).
pub(crate) fn in_place_of(mut art: Node, n: &Node) -> Node {
    art.name = n.name.clone();
    (art.visible, art.opacity, art.blend, art.isolate) = (n.visible, n.opacity, n.blend, n.isolate);
    art.stand_in_for(n);
    art
}

/// Replace every symbol instance under `n` for which [`art_of`] gives art by that art, with the
/// instances' own geometry effects as `effects` says. Nothing draws those of an instance in a hidden
/// object, so its art stands for it. Outside an envelope, the art of an instance in perspective is the
/// one on its plane ([`crate::group::instance_on_plane`]), with its own geometry effects applied where
/// that of others carries theirs. An envelope gets the flat art with that plane, on which it draws the
/// art before it bends it ([`vectorcraft_doc::NodeExtras::flat_of`]). `shown` names the symbols whose art
/// `n` is in, outermost first, and an instance that stays keeps those names
/// ([`vectorcraft_doc::NodeExtras::inside_symbols`]). The instances in `finished` stay as they are, and
/// so does one in the clipping path of a clip group or clipping layer: it adds nothing to the region
/// ([`Node::clip_shapes`]), which its art would widen.
fn instances_as_art(
    doc: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &mut Node,
    outline: OutlineHook,
    (nodes, shown): (&SymbolNodes, &[String]),
    effects: InstanceEffects<'_>,
    finished: &FinishedInstances,
) {
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    let clip = n.clipping_path_index();
    let Some(ch) = n.children_mut() else { return };
    for (_, c) in ch.iter_mut().enumerate().filter(|(i, _)| Some(*i) != clip) {
        let _hidden = c.draws_nothing().then(crate::HiddenArt::enter);
        let effects = if c.visible { effects } else { InstanceEffects::InArt };
        if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
            if finished.contains_key(&Arc::as_ptr(c)) {
                continue;
            }
            let on_plane = matches!(effects, InstanceEffects::Stay | InstanceEffects::Carry) && c.projection().is_some() && !nodes.in_envelope();
            let art = match effects {
                InstanceEffects::Stay if has_instance_geometry(c) => None,
                InstanceEffects::Draw(draw) if has_instance_geometry(c) || c.projection().is_some() => draw(c),
                // The projection runs after the instance's own effects, so its art cannot carry them.
                _ if on_plane => crate::group::instance_on_plane(paint_doc, c, outline, nodes),
                _ => art_of(doc, paint_doc, c, outline, (nodes, shown), effects),
            };
            let art = match effects {
                // An instance left in the art would be drawn outside the symbols around it.
                InstanceEffects::Draw(_) => Some(art.unwrap_or_else(|| Node::group(c.id, vec![]))),
                _ => art,
            };
            if let Some(art) = art {
                let mut art = in_place_of(art, c);
                // A Pathfinder effect around it puts the transparency of the groups in the art on their
                // paths. Other callers for paths take the objects of a group without the group's.
                // Elsewhere the groups in the art are drawn, each with its own.
                let moves = !nodes.are_for_leaves();
                if moves && (matches!(effects, InstanceEffects::Draw(_)) || on_plane && PathShapes::on()) {
                    crate::group::transparency_onto_objects(&mut art);
                } else if moves && on_plane {
                    crate::group::transparency_onto_members(&mut art);
                }
                if matches!(effects, InstanceEffects::Carry) && !on_plane && !geometry_effects(c).is_empty() {
                    art.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(c);
                }
                // The hook of an inline graphic gives the art on its plane.
                let drawn = nodes.drawn_instances || matches!(effects, InstanceEffects::Draw(_));
                if nodes.in_envelope()
                    && !(drawn || crate::live::makes_solid(c))
                    && let Some(h) = c.projection()
                {
                    art.extras_mut().flat_of = Some(Box::new(h));
                }
                *c = Arc::new(art);
            } else if !shown.is_empty() && !matches!(effects, InstanceEffects::InArt) {
                Arc::make_mut(c).extras_mut().inside_symbols = Some(shown.into());
            }
        } else if c.children().is_some() {
            let _later = later_effects_of(c);
            instances_as_art(doc, paint_doc, Arc::make_mut(c), outline, (nodes, shown), effects, finished);
        }
    }
}

/// Type `t` in a clipping path as the outlines used by container geometry effects, one path of
/// glyphs per run, with underline and strikethrough bars and frame paint excluded, projected onto
/// its plane when it has one, with `t`'s visibility. When the type's own geometry effects apply, the
/// result is instead the path of the region they give it. When `t` is the clipping path itself, what
/// takes its place stays the clipping path ([`Node::is_clipping_path`]), wherever it lies among the
/// members. `None` when `t` is not type or has no outlines.
pub fn clipping_text_outline(t: &Node) -> Option<Node> {
    if let Some(p) = crate::clip::with_clip_effects_applied(t) {
        return Some(p);
    }
    let mut o = outline_text_with_frame(t, false)?;
    if let Some(h) = t.projection() {
        project_leaves(&mut o, &h, None);
    }
    if t.is_clipping_path() {
        o.set_clipping_path(true);
    }
    Some(Node { visible: t.visible, ..o })
}

/// What `outline` gives for clipping type in object `holder` of `doc`, for the effects of the holder
/// and the objects around it to reshape: where one of them is Outline Stroke, the paths are those that
/// strokes follow. A group in the clipping path that reshapes the overlap of its members
/// ([`reshapes_overlap`]) gives its own effects and those around it that one path, so they don't count
/// for the type in it.
pub fn outlining_clip_in<T>(doc: &Document, holder: Option<NodeId>, outline: impl FnOnce() -> T) -> T {
    let around = holder.and_then(|id| doc.ancestry(id)).unwrap_or_default();
    // From the outermost object inward: is what it holds outlined, and is it in a clipping path?
    let (mut outlined, mut clipping) = (false, false);
    for (i, id) in around.iter().enumerate() {
        let Some(n) = doc.node(*id) else { continue };
        outlined = !(clipping && reshapes_overlap(n)) && (outlined || outlines_stroke(&n.appearance.effects));
        clipping |= around.get(i + 1).and_then(|inner| doc.node(*inner)).is_some_and(|inner| n.clips_by(inner));
    }
    let _outlined = OutlinedMembers::when(outlined, false);
    outline()
}

/// Do the geometry effects of `n`, a group in a clipping path, reshape the overlap of its members as
/// one path ([`Node::clips_by_overlap`])? Without such effects its members stay apart until the
/// effects around it have reshaped each of them.
pub(crate) fn reshapes_overlap(n: &Node) -> bool {
    n.clips_by_overlap() && crate::has_geometry(&n.appearance.effects)
}

/// The type's flat glyph outlines, without its underline and strikethrough bars, before its own
/// geometry effects or an envelope around it reshape its clipping region.
pub fn clipping_text_runs(n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    if is_similarity(t.xf) {
        return outline_text_with_frame(n, false);
    }
    let mut glyphs = n.clone();
    clear_clipping_text_paint(&mut glyphs);
    outline_text_with_frame(&glyphs, false)
}

/// The run paths of clipping type with their paint removed. An Outline Stroke effect of the type or
/// around it takes the paths that the strokes follow. The strokes stay as hidden strokes for an effect
/// of the type that reads them ([`keeps_strokes`]), and for the effects around it when
/// `keep_ancestor_strokes` is set.
pub fn unpainted_clipping_text_runs(n: &Node, keep_ancestor_strokes: bool) -> Option<Node> {
    let reads_strokes = keeps_strokes(&n.appearance.effects);
    let mut runs = if OutlinedMembers::on() || reads_strokes { clipping_text_runs(n) } else { clipping_text_runs(&n.only_fills()) }?;
    for_each_leaf(&mut runs, &mut |path| {
        path.appearance.items.retain(|i| (keep_ancestor_strokes || reads_strokes) && !i.is_fill());
        hide_stroke_items(&mut path.appearance.items);
    });
    Some(runs)
}

/// [`clipping_text_runs`] for the clipping path of evaluated art. When an effect of the type reads its
/// strokes ([`keeps_strokes`]), the paths keep them as hidden strokes: the effect takes their widths
/// ([`GeomContext::stroke`]) or measures them, and a command that changes the strokes of the art leaves
/// the region.
pub(crate) fn clipping_text_region(n: &Node) -> Option<Node> {
    let mut runs = clipping_text_runs(n)?;
    if keeps_strokes(&n.appearance.effects) {
        for_each_leaf(&mut runs, &mut |path| {
            for item in &mut path.appearance.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.measure_in_clip_fill |= stroke.visible;
                    stroke.visible = false;
                }
            }
        });
    }
    Some(runs)
}

/// Type `n` as its glyphs alone ([`crate::clip::outline_clip_glyphs`]), for the region of evaluated
/// art. When an effect of the type reads its strokes ([`keeps_strokes`]), it is one path per run
/// ([`crate::clip::glyph_runs`]) with the run's stroke as a [`hidden_stroke`], and one with those of
/// the type's own strokes when it has any. The strokes of type placed unevenly are not measured, as
/// [`clipping_text_runs`] drops them.
pub(crate) fn clipping_glyph_region(n: &Node) -> Option<Node> {
    if keeps_strokes(&n.appearance.effects)
        && let Some(mut runs) = crate::clip::glyph_runs(n)
    {
        let even = matches!(&n.kind, NodeKind::Text(t) if is_similarity(t.xf));
        for_each_leaf(&mut runs, &mut |path| {
            hide_strokes(path);
            for item in &mut path.appearance.items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.measure_in_clip_fill &= even;
                }
            }
        });
        return Some(runs);
    }
    crate::clip::outline_clip_glyphs(n, None)
}

/// The outlines clipping type `n` clips by, projected, laid out with the room its inline symbols
/// take in `inline_bounds`, before its own geometry effects, which the caller keeps on the result.
/// Type with geometry effects gives a group with one unpainted path per run, as its painted
/// outlines are grouped, so the effects reshape the region and the paint alike. When one of them reads
/// the type's strokes ([`keeps_strokes`]), the paths have them as hidden strokes, as in
/// [`clipping_text_region`]. Other type gives one path of its glyphs. `reserve` is charged for the
/// outlines before they are made.
pub fn clipping_type_art<E>(n: &Node, inline_bounds: &InlineBounds, reserve: impl Fn(usize) -> Result<(), E>) -> Result<Option<Node>, E> {
    let NodeKind::Text(t) = &n.kind else { return Ok(None) };
    if !crate::has_geometry(&n.appearance.effects) {
        reserve(1)?;
        return Ok(crate::clip::outline_clip_glyphs(n, Some(inline_bounds)));
    }
    let mut unpainted = Node { kind: NodeKind::Text(Box::new(inline_bounds.resolve(t).into_owned())), ..n.clone() };
    // Strokes on type placed unevenly become outlines of their own, which are no part of the region.
    let strokes = is_similarity(t.xf) && keeps_strokes(&n.appearance.effects);
    if !strokes {
        clear_clipping_text_paint(&mut unpainted);
    }
    let NodeKind::Text(t) = &unpainted.kind else { return Ok(None) };
    let made = (OutlineUse::Region, OutlinePaint::Standard);
    let art = outline_text_art(None, &unpainted, t, made, &InstanceRowEffects::default(), reserve, |_, _| Ok(None))?;
    Ok(art.map(|mut art| {
        if strokes {
            for_each_leaf(&mut art, &mut hide_strokes);
        }
        if let Some(h) = n.projection() {
            project_leaves(&mut art, &h, None);
        }
        art
    }))
}

/// Clipping path `clip` of a clip group as a clipping path of the region it clips to
/// ([`crate::clip_outline`]), with its id, name, visibility and text wrap options. For type that
/// paints, the geometry effects of its fills and strokes reshape what they paint and leave that
/// region as it is. A path past the outline limit has no text wrap options, which the caller sees by
/// comparing it with `clip`. `None` when it has nothing to clip by.
pub fn clip_region_path(clip: &Node) -> Option<Node> {
    clip_region_path_reserving(clip, None)
}

/// [`clip_region_path`] with the live art it generates charged to `reserve`.
pub(crate) fn clip_region_path_reserving(clip: &Node, reserve: Option<ReserveArtwork<'_>>) -> Option<Node> {
    let (bp, rule) = crate::clip::clip_outline_reserving(clip, reserve)?;
    let mut p = Node::path(clip.id, PathData::from_bezpath(&bp), Appearance::default());
    if let NodeKind::Path { rule: r, clipping, .. } = &mut p.kind {
        (*r, *clipping) = (rule, true);
    }
    p.name = clip.name.clone();
    p.visible = clip.visible;
    let _ = p.take_text_wrap(clip);
    Some(p)
}

/// Separate a group's or layer's clipping type into its glyph region and painted artwork.
/// Frame artwork stays behind the glyph clip; character fills stay inside it and strokes paint
/// above it. The fills and strokes of the group or layer itself move with the glyph clip, as they
/// paint inside it. Effects remain live for the caller to evaluate, and source ids are retained.
pub fn separate_type_clip(n: &Node) -> Option<Node> {
    try_separate_type_clip(n, |_| Ok::<_, std::convert::Infallible>(())).ok().flatten()
}

/// Separate clipping type as in [`separate_type_clip`]. Visit the painted pieces and original
/// contents at their source depth before assembling any wrapper groups. When there is no glyph
/// region, only the frame paint, the stroke and trailing guides survive, and of the stroke of a group of
/// a clipping path's pieces only the Crop Marks.
pub fn try_separate_type_clip<E>(n: &Node, visit: impl FnMut(&mut Arc<Node>) -> Result<(), E>) -> Result<Option<Node>, E> {
    separate_type_clip_with(n, None, visit)
}

/// [`try_separate_type_clip`] for print artwork, with `reserve` charged for the frame paint, the
/// glyph clip path and the inner clip group before they are made. A glyph region without contours
/// reveals nothing, so the original contents and the fill are not visited; the stroke still is.
pub fn try_separate_type_clip_reserving<E>(
    n: &Node,
    reserve: impl Fn(usize) -> Result<(), E>,
    visit: impl FnMut(&mut Arc<Node>) -> Result<(), E>,
) -> Result<Option<Node>, E> {
    separate_type_clip_with(n, Some(&reserve), visit)
}

/// Separate the clipping path of clip group or clipping layer `n`, of any kind, into the region it
/// clips to and what it paints ([`Node::clip_paint`]), as [`separate_type_clip`] separates type.
/// The painted pieces are ordinary art, without the mark of a clipping path, and keep their
/// effects. `None` when `n` does not clip or is empty.
pub(crate) fn separate_clip(n: &Node) -> Option<Node> {
    let id = n.clipping_path()?.id;
    separate_clip_with(n, None, |part| {
        if part.id == id && part.is_clipping_path() {
            Arc::make_mut(part).set_clipping_path(false);
        }
        Ok::<_, std::convert::Infallible>(())
    })
    .ok()
    .flatten()
}

/// [`separate_clip_with`] of a clipping path that clips as type ([`Node::clips_as_type`]); `None` for
/// any other.
fn separate_type_clip_with<E>(
    n: &Node,
    charge: Option<&dyn Fn(usize) -> Result<(), E>>,
    visit: impl FnMut(&mut Arc<Node>) -> Result<(), E>,
) -> Result<Option<Node>, E> {
    if !n.clipping_path().is_some_and(|clip| clip.clips_as_type()) {
        return Ok(None);
    }
    separate_clip_with(n, charge, visit)
}

/// Is a visible Outline Stroke effect among `effects`?
pub(crate) fn outlines_stroke(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id == "path.outlineStroke")
}

/// Does a visible effect among `effects` read the strokes of the object it is on: Outline Stroke, which
/// takes the settings of one, or a Warp or Twist that measures them?
pub(crate) fn keeps_strokes(effects: &[Effect]) -> bool {
    outlines_stroke(effects) || effects.iter().any(|e| e.visible && crate::geometry::measures_strokes(&e.id, &e.params))
}

/// `stroke` as a hidden stroke without effects, which paints nothing, gives an Outline Stroke effect its
/// settings ([`GeomContext::stroke`]) and, when it showed, counts for a Warp or Twist that measures the
/// strokes.
fn hidden_stroke(stroke: &vectorcraft_doc::StrokeLayer) -> AppearanceItem {
    let measure_in_clip_fill = stroke.visible || stroke.measure_in_clip_fill;
    AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer { visible: false, measure_in_clip_fill, effects: vec![], ..stroke.clone() })
}

/// Leave path `n` only its strokes, as [`hidden_stroke`]s.
fn hide_strokes(n: &mut Node) {
    n.appearance.items.retain(|i| !i.is_fill());
    hide_stroke_items(&mut n.appearance.items);
    n.appearance.contents_index = None;
}

/// Turn the strokes among `items` into [`hidden_stroke`]s.
fn hide_stroke_items(items: &mut [AppearanceItem]) {
    for item in items {
        if let AppearanceItem::Stroke(stroke) = item {
            *item = hidden_stroke(stroke);
        }
    }
}

fn separate_clip_with<E>(
    n: &Node,
    charge: Option<&dyn Fn(usize) -> Result<(), E>>,
    mut visit: impl FnMut(&mut Arc<Node>) -> Result<(), E>,
) -> Result<Option<Node>, E> {
    let reserve = |nodes| charge.map_or(Ok(()), |charge| charge(nodes));
    let Some((first, rest)) = n.children().filter(|_| n.clips()).and_then(|children| vectorcraft_doc::split_clipping_path(children)) else {
        return Ok(None);
    };
    let rest: Vec<Arc<Node>> = rest.cloned().collect();
    let mut paint = first.clip_paint();
    let mut background = paint.background.take().map(Arc::new);
    if let Some(frame) = &mut background {
        reserve(frame.count_with_masks())?;
        visit(frame)?;
    }
    let mut m = n.clone();
    reserve(1)?;
    let empty = |clip: &Node| charge.is_some() && clip.path_data().is_some_and(|path| path.subpaths.is_empty());
    let region = clip_region_path(first);
    // The canvas draws only the Crop Marks of pieces that have no region.
    if region.is_none() && matches!(first.kind, NodeKind::Group { .. }) {
        paint.stroke = first.clip_crop_marks();
    }
    let Some(clip) = region.filter(|clip| !empty(clip)) else {
        let mut stroke = paint.stroke.map(Arc::new);
        if let Some(stroke) = &mut stroke {
            visit(stroke)?;
        }
        let mut m = without_clip_region(m, background, stroke);
        drop_clip_group_pathfinder(&mut m);
        return Ok(Some(m));
    };
    if matches!(first.kind, NodeKind::Group { .. }) {
        paint.keep_shared_stroke_links();
    }
    keep_stroke_link(&mut paint.stroke, paint.fill.is_some());
    let mut members = vec![Arc::new(clip)];
    members.extend(paint.fill.map(Arc::new));
    members.extend(rest);
    for content in &mut members[1..] {
        visit(content)?;
    }
    let mut stroke = paint.stroke.map(Arc::new);
    if let Some(stroke) = &mut stroke {
        visit(stroke)?;
    }
    if stroke.is_none() && background.is_none() {
        if let Some(children) = m.children_mut() {
            *children = members;
        }
        return Ok(Some(m));
    }
    reserve(1)?;
    let inner_at = usize::from(background.is_some());
    let mut m = wrap_clip(n, m, members, background, stroke);
    if charge.is_some() {
        // Print can give the visited pieces ids of their own.
        tell_clip_pieces(&mut m, inner_at);
    }
    drop_clip_group_pathfinder(&mut m);
    Ok(Some(m))
}

/// Clip group or clipping layer `n`, whose clipping path reveals nothing, as the art it still draws:
/// that path's `background` and `stroke`, which paint outside the clip, and the ruler guides. The
/// fills and strokes of `n` itself paint inside the clip, so they go with the art it hides. Its
/// Knockout Group is set as [`knockout_inside`] sets that of the group around a clip group.
fn without_clip_region(mut n: Node, background: Option<Arc<Node>>, stroke: Option<Arc<Node>>) -> Node {
    if let Some(children) = n.children_mut() {
        let guides = children.split_off(Node::guide_run_start(children));
        *children = background.into_iter().chain(stroke).chain(guides).collect();
    }
    n.appearance.items.clear();
    n.appearance.contents_index = None;
    if n.knockout != vectorcraft_doc::Knockout::Neutral {
        n.knockout = vectorcraft_doc::Knockout::Off;
    }
    n.set_clips(false);
    n
}

/// Remove clipping type's paint while keeping its glyphs and object effects.
pub fn clear_clipping_text_paint(n: &mut Node) {
    if let NodeKind::Text(t) = &mut n.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            (r.style.fill, r.style.stroke) = (vectorcraft_doc::color::Paint::None, vectorcraft_doc::color::Paint::None);
        }
        n.appearance.items.clear();
        n.appearance.contents_index = None;
    }
}

/// Clipping type `clip`, whose paint is taken apart, as the clipping path of the region it gives,
/// with its effects live but for its visible Crop Marks, which are part of that paint. Type with an
/// effect that reads its strokes keeps them ([`keeps_strokes`]), in a group: a group that is a
/// clipping path paints nothing ([`Node::clip_paint`]), and [`clipping_text_region`] hides the strokes
/// when it outlines the type. The strokes of type placed unevenly are dropped, as [`clipping_text_runs`] drops them.
/// A group that clips as type does ([`Node::clips_as_type`]) loses its mark, and each member is
/// taken this way.
fn clipping_type_region(mut clip: Node) -> Node {
    if let NodeKind::Group { children, clip: false } = &mut clip.kind {
        for c in children {
            *c = Arc::new(clipping_type_region((**c).clone()));
        }
        clip.extras_mut().clip_pieces = false;
        return clip;
    }
    if crate::has_crop_marks(&clip) {
        clip.appearance.effects.retain(|e| !crate::marks::draws_marks(e));
    }
    let keeps = matches!(&clip.kind, NodeKind::Text(t) if is_similarity(t.xf)) && keeps_strokes(&clip.appearance.effects);
    if !keeps {
        clear_clipping_text_paint(&mut clip);
        return clip;
    }
    if let NodeKind::Text(t) = &mut clip.kind {
        t.type_path_paint = None;
        for r in &mut t.runs {
            r.style.fill = vectorcraft_doc::color::Paint::None;
        }
    }
    for item in &mut clip.appearance.items {
        // The effects of a fill or stroke reshape what it paints, not the region.
        item.effects_mut().clear();
        if item.is_fill() {
            *item.paint_mut() = vectorcraft_doc::color::Paint::None;
        }
    }
    let (id, name, visible) = (clip.id, clip.name.take(), std::mem::replace(&mut clip.visible, true));
    let marked = clip.is_clipping_path();
    let mut region = Node::group(id, vec![Arc::new(clip)]);
    (region.name, region.visible) = (name, visible);
    region.set_clipping_path(marked);
    region
}

/// `n`, a clipping path or part of one, with the clipping type of each clip group and clipping layer
/// that it clips by as the region that the type gives ([`clipping_type_region`]), where the type paints a
/// frame or strokes: [`paint_type_clip`] makes those art beside the clip group.
pub(crate) fn clipping_by_type_regions(n: &Node) -> Cow<'_, Node> {
    fn painted_type(n: &Node) -> bool {
        n.clipping_path().filter(|clip| clip.clips_as_type()).is_some_and(|clip| {
            let paint = clip.clip_paint();
            paint.background.is_some() || paint.stroke.is_some()
        })
    }
    fn holds(n: &Node) -> bool {
        painted_type(n) || crate::clip::clip_members(n).any(|(_, c)| holds(c))
    }
    fn take_regions(n: &mut Node) {
        if painted_type(n) {
            if let Some(at) = n.clipping_path_index()
                && let Some(children) = n.children_mut()
                && let Some(clip) = children.get_mut(at)
            {
                *clip = Arc::new(clipping_type_region((**clip).clone()));
            }
            return;
        }
        let members: Vec<usize> = crate::clip::clip_members(n).filter(|(_, c)| holds(c)).map(|(i, _)| i).collect();
        let Some(children) = n.children_mut() else { return };
        for i in members {
            if let Some(c) = children.get_mut(i) {
                take_regions(Arc::make_mut(c));
            }
        }
    }
    if !holds(n) {
        return Cow::Borrowed(n);
    }
    let mut regions = n.clone();
    take_regions(&mut regions);
    Cow::Owned(regions)
}

/// Separate clipping type's paint, leaving the type and its effects live ([`clipping_type_region`]).
/// With `paints` unset, for a clip group that is, or is in, a clipping path itself, the paint is
/// dropped, as it is not drawn. The paint of hidden type is dropped too, and so are the strokes of a
/// group of a clipping path's pieces without a region, but for its Crop Marks.
pub fn separate_clipping_text_paint(n: &Node, paints: bool) -> Option<Node> {
    separate_clipping_text_paint_with_marks(n, paints, false)
}

/// Separate the paint before an envelope bends it. Mark the paint while the canvas applies symbol
/// row effects so it keeps its own effects.
pub(crate) fn separate_type_paint(n: &Node) -> Option<Node> {
    separate_clipping_text_paint_with_marks(n, true, marks_character_strokes())
}

fn separate_clipping_text_paint_with_marks(n: &Node, paints: bool, mark: bool) -> Option<Node> {
    let at = n.clipping_path_index()?;
    let mut members = n.children()?.to_vec();
    let first = Arc::make_mut(members.get_mut(at)?);
    if !first.clips_as_type() {
        return None;
    }
    let mut paint = first.clip_paint();
    if paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none() {
        return None;
    }
    if !paints || !first.visible {
        paint = Default::default();
    }
    if paint.stroke.is_some() && matches!(first.kind, NodeKind::Group { .. }) && clip_region_path(first).is_none() {
        paint.stroke = first.clip_crop_marks();
    }
    *first = clipping_type_region(first.clone());
    for part in paint.fill.iter_mut().chain(paint.stroke.iter_mut()) {
        part.set_clipping_path(false);
    }
    if mark {
        for part in paint.background.iter_mut().chain(&mut paint.fill).chain(&mut paint.stroke) {
            mark_clip_paint(part);
        }
    }
    if let Some(fill) = paint.fill {
        // Below the members the type clips: above the type only when it is the bottom member.
        members.insert(usize::from(at == 0), Arc::new(fill));
    }
    let mut m = n.clone();
    if paint.background.is_none() && paint.stroke.is_none() {
        *m.children_mut()? = members;
        return Some(m);
    }
    Some(wrap_clip(n, m, members, paint.background.map(Arc::new), paint.stroke.map(Arc::new)))
}

/// Place the clipping members inside a wrapper with their outside paint. [`painted_clip_inner`] finds
/// the clip group in it.
pub(crate) fn wrap_clip(n: &Node, mut m: Node, mut members: Vec<Arc<Node>>, background: Option<Arc<Node>>, stroke: Option<Arc<Node>>) -> Node {
    let guides = members.split_off(Node::guide_run_start(&members));
    let mut inner = Node::new(n.id, NodeKind::Group { children: members, clip: true });
    move_clip_appearance(n.extras().clip_wrapper, &mut m, &mut inner);
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut m.kind {
        *children = background.into_iter().chain(std::iter::once(Arc::new(inner))).chain(stroke).chain(guides).collect();
        *clip = false;
    }
    m
}

/// Move the original clip group's appearance and release behavior to the inner clip group.
/// `clip_wrapper`: the original's [`vectorcraft_doc::NodeExtras::clip_wrapper`], which `m` no longer
/// has when nothing is left to clip by. When both have the id 0, which does not tell them from other
/// objects, they are flagged ([`vectorcraft_doc::NodeExtras::clip_apart`]).
pub(crate) fn move_clip_appearance(clip_wrapper: bool, m: &mut Node, inner: &mut Node) {
    knockout_inside(m, inner);
    if (m.id, inner.id) == (NodeId(0), NodeId(0)) {
        (m.extras_mut().clip_apart, inner.extras_mut().clip_apart) = (true, true);
    }
    if !m.appearance.items.is_empty() {
        inner.appearance.items = std::mem::take(&mut m.appearance.items);
        inner.appearance.contents_index = m.appearance.contents_index.take();
    }
    if clip_wrapper {
        (m.extras_mut().clip_wrapper, inner.extras_mut().clip_wrapper) = (false, true);
    }
}

/// Give `n`, a group around a clip group ([`painted_clip_inner`]), the fills and strokes that
/// [`paint_type_clip`] moved to that clip group, for a caller that makes art of them after the
/// geometry effects of `n` ([`crate::group::evaluate_container`]). Does nothing to other objects.
pub(crate) fn restore_clip_appearance(n: &mut Node) {
    if !n.appearance.items.is_empty() || painted_clip_inner(n).is_none_or(|inner| inner.appearance.items.is_empty()) {
        return;
    }
    let Some(at) = painted_clip_inner_at(n) else { return };
    let Some(inner) = n.children_mut().and_then(|children| children.get_mut(at)) else { return };
    let inner = Arc::make_mut(inner);
    let (items, contents_index) = (std::mem::take(&mut inner.appearance.items), inner.appearance.contents_index.take());
    n.appearance.items = items;
    n.appearance.contents_index = contents_index;
}

/// Knockout Group for clip group `m` turned into a group around `inner`, a clip group of its
/// members, and its clipping path's strokes: `inner` takes `m`'s setting, so the clipped art knocks
/// out as before, and `m` is set Off so the strokes paint over it, as the renderer draws them. A
/// neutral `m` stays neutral, so both take the setting of the groups around them.
pub(crate) fn knockout_inside(m: &mut Node, inner: &mut Node) {
    inner.knockout = m.knockout;
    if m.knockout != vectorcraft_doc::Knockout::Neutral {
        m.knockout = vectorcraft_doc::Knockout::Off;
    }
}

/// The inner glyph clip in a temporary wrapper whose pieces share IDs with their source, or that are told
/// without them ([`told_without_ids`]).
pub(crate) fn painted_clip_inner(n: &Node) -> Option<&Node> {
    n.children()?.get(painted_clip_inner_at(n)?).map(|inner| &**inner)
}

/// Is `n`, a group around a clip group or that clip group, told by a flag: did print give it an id of its
/// own ([`vectorcraft_doc::NodeExtras::told_pieces`]), or does it have the id 0, which unrelated objects
/// share ([`vectorcraft_doc::NodeExtras::clip_apart`])?
fn told_without_ids(n: &Node) -> bool {
    n.extras().told_pieces || (n.id == NodeId(0) && n.extras().clip_apart)
}

/// The place of [`painted_clip_inner`] among the members of `n`.
pub(crate) fn painted_clip_inner_at(n: &Node) -> Option<usize> {
    if n.clips() || !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return None;
    }
    let children = n.children()?;
    children.iter().position(|inner| {
        let Some(clip) = inner.clipping_path() else { return false };
        if told_without_ids(n) && told_without_ids(inner) {
            return true;
        }
        n.id != NodeId(0) && inner.id == n.id && children.iter().any(|part| part.id == clip.id && !part.clips())
    })
}

/// Is `part`, a member of the group around `inner` ([`painted_clip_inner`]), what the clipping path of
/// `inner` paints beside it?
pub(crate) fn paints_beside(inner: &Node, part: &Node) -> bool {
    if told_without_ids(inner) {
        return !std::ptr::eq(inner, part) && !part.is_ruler_guide();
    }
    inner.clipping_path().is_some_and(|clip| clip.id == part.id)
}

/// The geometric bounds of `n`, its symbol instances measured by their art in `doc`
/// ([`Node::geometric_bounds_in`]), with each group or layer in it that [`painted_clip_inner`]
/// finds measured as its clip group, so the strokes of a clipping type outside the clip do not
/// widen them, each group that its last member measures
/// ([`vectorcraft_doc::NodeExtras::measured_by_last`]) measured by that member, and without the crop
/// marks that copies in it carry ([`crate::without_carried_marks`]).
pub(crate) fn clip_bounds(doc: Option<&Document>, n: &Node) -> Option<Rect> {
    let art = crate::without_carried_marks(n);
    let n = art.as_ref();
    fn holds(n: &Node) -> bool {
        n.extras().measured_by_last
            || n.clip_paint_bounds().is_some()
            || painted_clip_inner(n).is_some()
            || n.children().into_iter().flatten().any(|c| holds(c))
    }
    fn unwrap(n: &mut Node) {
        if n.extras().measured_by_last
            && let Some(children) = n.children_mut()
        {
            children.drain(..children.len().saturating_sub(1));
        }
        if let Some(inner) = painted_clip_inner(n) {
            let mut inner = inner.clone();
            inner.visible = n.visible;
            *n = inner;
        }
        if let Some(bounds) = n.clip_paint_bounds().cloned()
            && let Some(children) = n.children_mut()
        {
            children.retain(|child| !bounds.excludes_node(child));
        }
        for c in n.children_mut().into_iter().flatten() {
            if holds(c) {
                unwrap(Arc::make_mut(c));
            }
        }
    }
    if !holds(n) {
        return n.geometric_bounds_in(doc);
    }
    let mut probe = n.clone();
    unwrap(&mut probe);
    probe.geometric_bounds_in(doc)
}

/// The reference box of an effect on `art`, whose [`clip_bounds`] are `None` because groups in it clip by
/// the overlap of their members ([`Node::clips_by_overlap`]) and those do not overlap, as a line that
/// encloses nothing overlaps no other member: the box around the objects that shape the visible members of
/// such groups ([`Node::clip_shapes`]). The effect reshapes each member on its own, after which they can
/// overlap. `None` when `art` has no such group or its members have no box.
pub(crate) fn apart_overlap_bounds(art: &Node) -> Option<Rect> {
    /// The box around every object that gives `n` a shape to clip by.
    fn shapes_box(n: &Node) -> Option<Rect> {
        match &n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                crate::clip::clip_members(n).fold(None, |bounds, (_, c)| craft_geom::union_opt(bounds, shapes_box(c)))
            }
            _ => n.clip_box(None),
        }
    }
    match art.clipping_path() {
        Some(clip) if clip.clips_by_overlap() => shapes_box(clip),
        Some(_) => None,
        // As in the bounds of art, the hidden members of a layer do not count and those of a group do.
        None => art
            .editing_children()
            .iter()
            .filter(|c| c.visible || !matches!(art.kind, NodeKind::Layer { .. }))
            .fold(None, |bounds, c| craft_geom::union_opt(bounds, apart_overlap_bounds(c))),
    }
}

/// Replace type anywhere inside `n` by its outlines, with its inline graphics when `doc` is
/// given ([`as_art`]). Type in a clip group's clipping path (all of `n` when `clipping` is set) becomes
/// its outlines with its visibility and effects ([`clipping_text_outline`]), and its fills and
/// strokes become art of their own ([`paint_type_clip`]). The outlines of type in a compound shape
/// keep its shape mode. The swatches and patterns that
/// live-effect plug-ins painting their pieces name are looked up in `doc`.
/// The frame of area type that only Crop Marks draw becomes art too, where the art is not taken for its
/// shapes ([`MarkedFrames`]).
pub(crate) fn outline_nested_text(doc: Option<&Document>, n: &mut Node, clipping: bool) {
    outline_type_in(doc, n, clipping, (false, MarkedFrames::Members));
}

/// [`outline_nested_text`], which without `keep_marked_frames` leaves the type frames that only Crop
/// Marks draw out of the art.
pub(crate) fn outline_nested_text_in(doc: Option<&Document>, n: &mut Node, clipping: bool, keep_marked_frames: bool) {
    let frames = if keep_marked_frames { MarkedFrames::Members } else { MarkedFrames::LeftOut };
    outline_type_in(doc, n, clipping, (false, frames));
}

/// What outlining type makes of type frames that only Crop Marks draw ([`outline_type_in`],
/// [`framed_type_group`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MarkedFrames {
    /// The art does not have them.
    LeftOut,
    /// A member of the art beside the characters ([`marked_frame_art`]).
    Members,
    /// The marks that a copy of the characters carries ([`framed_group_art`]), which are no shape of
    /// the objects around it.
    Carried,
}

impl MarkedFrames {
    /// What becomes of the frames in the art made on this thread where nothing in that art says more:
    /// [`MarkedFrames::Carried`] in an object that paints the shapes of its members ([`CarriedFrames`]).
    pub fn here() -> Self {
        if CARRIED_FRAMES.get() { Self::Carried } else { Self::Members }
    }

    /// While the guard lives, the live objects evaluated on this thread are in art made as `self` says.
    pub fn enter(self) -> MarkedFramesAround {
        MarkedFramesAround {
            _carried: (self == Self::Carried).then(CarriedFrames::enter),
            _left_out: (self == Self::LeftOut).then(MarkedFramesLeftOut::enter),
        }
    }

    /// What becomes of the frames in the members of `n`, art that is made as `self` says. Where members
    /// supply shapes, their unpainted type frames and Crop Marks are left out throughout the subtree,
    /// while the guard lives. This applies in a clipping path (`clipping`), under [`PathShapes`], under a
    /// Pathfinder or 3D effect and in an envelope, which bends the characters alone. An object with a fill
    /// or stroke of its own paints the shapes of its members and draws the members too, so its art has
    /// them as [`MarkedFrames::Carried`].
    pub fn in_members_of(self, n: &Node, clipping: bool) -> (Self, Option<MarkedFramesLeftOut>) {
        let takes_shapes = clipping
            || PathShapes::on()
            || crate::group::has_pathfinder(n)
            || crate::has_solid(n)
            || crate::has_revolve(n)
            || matches!(n.kind, NodeKind::Envelope { .. });
        let paints = crate::group::has_own_paint(n);
        let frames = match self {
            _ if takes_shapes => Self::LeftOut,
            Self::Members if paints || CARRIED_FRAMES.get() => Self::Carried,
            frames => frames,
        };
        let left_out = takes_shapes || (paints && frames == Self::LeftOut);
        (frames, left_out.then(MarkedFramesLeftOut::enter))
    }

    /// Take the Crop Marks off the clipping type of `n` ([`unmark_type`]) when that type reveals nothing
    /// and a fill or stroke around `n`, art that is made as `self` says, paints shapes. Type without
    /// characters clips by a path without contours, for which print makes no clip group
    /// ([`try_separate_type_clip_reserving`]). Without a clip group beside it ([`painted_clip_inner`]), the
    /// frame of the type is one of the shapes that the fill or stroke paints. A group of clipping pieces
    /// whose members do not overlap has no region at all: its art carries the marks ([`carry_marks`]).
    fn unmark_empty_clip(self, n: &mut Node) {
        let painted_around = self == Self::Carried || (self == Self::Members && CARRIED_FRAMES.get());
        let Some(at) = n.clipping_path_index().filter(|_| painted_around) else { return };
        let reveals = |clip: &Node| clip_region_path(clip).is_none_or(|region| region.path_data().is_some_and(|path| !path.subpaths.is_empty()));
        let Some(clip) = n.children().and_then(|ch| ch.get(at)) else { return };
        if !clip.visible || !clip.clips_as_type() || !holds_marked_type(clip) || reveals(clip) {
            return;
        }
        if let Some(clip) = n.children_mut().and_then(|ch| ch.get_mut(at)) {
            unmark_type(Arc::make_mut(clip));
        }
    }
}

/// The guard of [`MarkedFrames::enter`].
#[must_use]
pub struct MarkedFramesAround {
    _carried: Option<CarriedFrames>,
    _left_out: Option<MarkedFramesLeftOut>,
}

/// Take the Crop Marks off the clipping type of clip group or clipping layer `n`, art that print outlines
/// as `frames` says, when that type reveals nothing and a fill or stroke around `n` paints shapes
/// ([`MarkedFrames::unmark_empty_clip`]).
pub fn unmark_empty_type_clip(n: &mut Arc<Node>, frames: MarkedFrames) {
    if frames == MarkedFrames::Carried && n.clipping_path().is_some_and(|clip| clip.clips_as_type() && holds_marked_type(clip)) {
        frames.unmark_empty_clip(Arc::make_mut(n));
    }
}

/// Take the paint off the type path of `n`, type whose caller draws the frame that only Crop Marks draw.
/// A type path that something else draws keeps its paint.
pub fn remove_marked_type_frame(n: &mut Node) {
    if !has_painted_type_frame(n)
        && let NodeKind::Text(t) = &mut n.kind
    {
        t.type_path_paint = None;
    }
}

/// Are pieces in evaluated art `n` told by the ids they share: the marks that a copy carries
/// ([`crate::is_marked_copy`]), or what a clipping path paints beside its clip group
/// ([`painted_clip_inner`])?
pub fn shares_ids(n: &Node) -> bool {
    crate::is_marked_copy(n) || painted_clip_inner(n).is_some() || n.children().into_iter().flatten().any(|c| shares_ids(c))
}

/// [`shares_ids`] of `n` or of the art of an opacity mask in it, at any depth.
fn shares_ids_with_masks(n: &Node) -> bool {
    let in_mask = || n.extras().mask.as_ref().is_some_and(|mask| shares_ids_with_masks(&mask.art));
    let in_members = || n.children().into_iter().flatten().any(|c| shares_ids_with_masks(c));
    crate::is_marked_copy(n) || painted_clip_inner(n).is_some() || in_mask() || in_members()
}

/// Mark `n`, a group around the clip group at `inner_at` and what its clipping type paints beside it, and
/// that clip group ([`vectorcraft_doc::NodeExtras::told_pieces`]).
fn tell_clip_pieces(n: &mut Node, inner_at: usize) {
    n.extras_mut().told_pieces = true;
    if let Some(inner) = n.children_mut().and_then(|children| children.get_mut(inner_at)) {
        Arc::make_mut(inner).extras_mut().told_pieces = true;
    }
}

/// Keep the pieces in evaluated art `n` and its opacity masks that are told by the ids they share
/// ([`shares_ids`]) told apart once they get ids of their own
/// ([`vectorcraft_doc::NodeExtras::told_pieces`]). The id 0 tells nothing: unrelated objects that live
/// objects made have it too. A flag tells a clip group with that id
/// ([`vectorcraft_doc::NodeExtras::clip_apart`]).
pub fn keep_pieces_told(n: &mut Node) {
    if let Some(at) = painted_clip_inner_at(n) {
        tell_clip_pieces(n, at);
    } else if crate::is_marked_copy(n) {
        n.extras_mut().told_pieces = true;
    }
    if let Some(mask) = n.extras_if_any().and_then(|extras| extras.mask.as_mut()) {
        keep_pieces_told(Arc::make_mut(&mut mask.art));
    }
    for child in n.children_mut().into_iter().flatten() {
        keep_pieces_told(Arc::make_mut(child));
    }
}

/// How many objects the effects of `n` may reserve ([`vectorcraft_doc::live::reserve_placement_work`]) while
/// they make art of at most `finished` objects. The work can reserve the same objects at several stages. The
/// fills and strokes reserve the shapes that they paint, together at most the finished art, and one more
/// group for each of them. Each stage ([`EffectStages`]) reserves at most twice the finished art: a
/// Transform effect the original, the copies it keeps and one that it discards. Art without a stage has the
/// room of one. Where Pathfinder combines art that is still to be made, the room is at least the copy limit
/// ([`crate::distort::max_copy_objects`]). `doc` has the symbols of the art.
fn effect_work_room(doc: Option<&Document>, n: &Node, finished: usize) -> usize {
    let mut counted = EffectStages { doc, symbols: HashMap::new(), depth: 0, symbol_depth: 0, rows: 0 };
    let stages = counted.of(n);
    if stages == usize::MAX {
        return crate::distort::max_copy_objects().max(stage_room(1, finished, counted.rows));
    }
    stage_room(stages, finished, counted.rows)
}

/// The room for `stages` stages, at least one, that make at most `finished` objects and paint `rows` fills
/// and strokes ([`effect_work_room`]).
fn stage_room(stages: usize, finished: usize, rows: usize) -> usize {
    finished.saturating_mul(stages.max(1).saturating_mul(2).saturating_add(1)).saturating_add(rows)
}

/// Counts the stages that one after another make art of the same part of an object, and the fills and strokes.
struct EffectStages<'a> {
    doc: Option<&'a Document>,
    /// The stages in the art of the symbols counted so far, by name. A symbol whose art is being counted has
    /// none, so one that holds itself ends.
    symbols: HashMap<&'a str, usize>,
    /// How many objects are around the one being counted.
    depth: usize,
    /// How many symbols the object being counted is in.
    symbol_depth: usize,
    /// The fills and strokes of the objects counted so far. Those of a symbol count once.
    rows: usize,
}

impl EffectStages<'_> {
    /// The visible effects of `n` and those of its fills and strokes that can change what it draws
    /// ([`crate::group::draws_effects`]), but for those that copies carry as they are
    /// ([`crate::raster::on_copies`]), one for a live object or symbol instance, which places art, one for
    /// flat art that is drawn on a plane ([`draw_flat_art`]), and the most stages in one of its members, its
    /// opacity mask or the symbols it shows. A hidden root counts. Hidden children count only as flat art
    /// and in a Blend, whose steps can show them. Art nested deeper than
    /// [`vectorcraft_doc::depth::MAX_DRAWN_DEPTH`] has no stages. `usize::MAX` where
    /// Pathfinder combines art that is still to be made.
    fn of(&mut self, n: &Node) -> usize {
        if self.depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            return 0;
        }
        self.depth += 1;
        self.rows = self.rows.saturating_add(n.appearance.items.len());
        let making = |effects: &[Effect]| effects.iter().filter(|e| e.visible && !crate::raster::on_copies(e)).count();
        let places = matches!(n.kind, NodeKind::SymbolInstance { .. }) || vectorcraft_doc::live::is_live(n);
        let flat = |n: &Node| n.extras().flat_of.is_some();
        let drawn = n.appearance.items.iter().filter(|item| crate::group::draws_effects(n, item));
        let items: usize = drawn.map(|item| making(item.effects())).sum();
        let own = making(&n.appearance.effects) + items + usize::from(places) + usize::from(flat(n));
        let mut within = n.extras().mask.as_ref().map_or(0, |mask| self.of(&mask.art));
        let blend = matches!(n.kind, NodeKind::Blend { .. });
        for c in n.children().into_iter().flatten().filter(|c| c.visible || blend || flat(c)) {
            within = within.max(self.of(c));
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => within = within.max(self.of_symbol(symbol)),
            NodeKind::Text(t) => {
                for graphic in t.runs.iter().filter_map(|run| run.inline.as_ref()) {
                    within = within.max(self.of_symbol(&graphic.symbol).saturating_add(1));
                }
            }
            _ => {}
        }
        self.depth -= 1;
        if crate::group::has_pathfinder(n) && (within > 0 || self.symbol_depth > 0) {
            return usize::MAX;
        }
        own.saturating_add(within)
    }

    /// The stages in the art of the symbol named `name`.
    fn of_symbol(&mut self, name: &str) -> usize {
        if let Some(&stages) = self.symbols.get(name) {
            return stages;
        }
        let Some(symbol) = self.doc.and_then(|doc| doc.symbol(name)) else { return 0 };
        self.symbols.insert(&symbol.name, 0);
        self.symbol_depth += 1;
        let stages = self.of(&symbol.art);
        self.symbol_depth -= 1;
        self.symbols.insert(&symbol.name, stages);
        stages
    }
}

/// Turn the fills and strokes of the groups and layers in `n` into art ([`crate::evaluate_container`])
/// where the pieces of an object are told by the ids they share ([`shares_ids`]). Those are no shapes that
/// the fills and strokes paint, and new ids would make them shapes. The art of opacity masks gets new ids
/// too, so the groups in it are painted as well, and so are those in the masks of that art. An enabled
/// mask draws its root also when that is hidden ([`vectorcraft_doc::OpacityMask::drawn_art`]); the root
/// stays hidden. The added art is taken from `left`, how many objects may still be made, which also limits the work that makes it. Returns `false`
/// when that is not enough or the work running here is canceled.
pub fn paint_groups_of_shared_ids(doc: Option<&Document>, n: &mut Arc<Node>, left: &mut usize) -> bool {
    if vectorcraft_doc::cancel::is_cancelled() {
        return false;
    }
    if !n.visible {
        return true;
    }
    if let Some(mask) = n.extras().mask.as_ref().filter(|mask| shares_ids_with_masks(&mask.art)) {
        let visible = mask.art.visible;
        let mut art = if mask.disabled { Arc::clone(&mask.art) } else { mask.drawn_art() };
        if !paint_groups_of_shared_ids(doc, &mut art, left) {
            return false;
        }
        if art.visible != visible {
            Arc::make_mut(&mut art).visible = visible;
        }
        if let Some(mask) = Arc::make_mut(n).extras_mut().mask.as_mut() {
            mask.art = art;
        }
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        return true;
    }
    if crate::group::has_own_paint(n) && shares_ids(n) {
        // The Transform effects of the group that make copies are the stages of its own work. The exact limit
        // applies to the objects the finished art adds.
        let stages = copies_made(&n.appearance.effects).filter(|&copies| copies > 0).count();
        let mut room = stage_room(stages, left.saturating_add(n.count_with_masks()), n.appearance.items.len());
        let made = vectorcraft_doc::live::with_placement_work(&mut room, || {
            let art = crate::evaluate_container(doc, n);
            let added = art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(n.count_with_masks()));
            (art, added)
        });
        let Some((art, added)) = made else { return false };
        let Some(rest) = left.checked_sub(added) else { return false };
        *left = rest;
        if let Some(art) = art {
            *n = Arc::new(art);
        }
    }
    Arc::make_mut(n).children_mut().into_iter().flatten().all(|c| paint_groups_of_shared_ids(doc, c, left))
}

/// Is `n` type with visible Crop Marks on it or its frame, or a group that holds such type?
fn holds_marked_type(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Text(t) => crate::has_crop_marks(n) || t.type_path_paint.as_deref().is_some_and(Appearance::has_crop_marks),
        NodeKind::Group { children, .. } => children.iter().any(|c| holds_marked_type(c)),
        _ => false,
    }
}

/// Take the visible Crop Marks off the type in `n`, a clipping path, and off each type frame that only
/// they draw.
fn unmark_type(n: &mut Node) {
    let marks = |e: &Effect| e.visible && e.id == crate::marks::CROP_MARKS;
    let frame_paints = has_painted_type_frame(n);
    match &mut n.kind {
        NodeKind::Text(t) => {
            if let Some(look) = t.type_path_paint.as_deref_mut().filter(|_| !frame_paints) {
                look.effects.retain(|e| !marks(e));
            }
            if n.appearance.has_crop_marks() {
                n.appearance.effects.retain(|e| !marks(e));
            }
        }
        NodeKind::Group { children, .. } => {
            for c in children.iter_mut().filter(|c| holds_marked_type(c)) {
                unmark_type(Arc::make_mut(c));
            }
        }
        _ => {}
    }
}

std::thread_local! {
    /// Is the art made on this thread in an object with a fill or stroke of its own ([`CarriedFrames`])?
    static CARRIED_FRAMES: Cell<bool> = const { Cell::new(false) };
}

/// While it lives, the art made on this thread has the type frames that only Crop Marks draw as
/// [`MarkedFrames::Carried`] in place of [`MarkedFrames::Members`]: the art is of a live object in a
/// group or layer that paints the shapes of its members.
struct CarriedFrames(bool);

impl CarriedFrames {
    fn enter() -> Self {
        Self(CARRIED_FRAMES.replace(true))
    }

    /// For the art of an opacity mask, which is no shape of the group or layer around the masked object.
    fn leave() -> Self {
        Self(CARRIED_FRAMES.replace(false))
    }
}

impl Drop for CarriedFrames {
    fn drop(&mut self) {
        CARRIED_FRAMES.set(self.0);
    }
}

/// [`outline_nested_text_in`], with the type frames that only Crop Marks draw as
/// [`MarkedFrames::in_members_of`] says.
/// With `keep_images`, type whose own effects place an image of it
/// ([`places_own_image`]), or whose inline graphics hold an object that does ([`inlines_place_images`]),
/// stays live outside clipping paths and groups with color adjustments, provided its painted fills and
/// strokes have no visible geometry or raster effects.
fn outline_type_in(doc: Option<&Document>, n: &mut Node, clipping: bool, (keep_images, frames): (bool, MarkedFrames)) {
    if !clipping {
        frames.unmark_empty_clip(n);
    }
    let (frames, _left_out) = frames.in_members_of(n, clipping);
    let _type_shapes = TypeOnOnePath::in_members_of(n);
    let _overlap = (clipping && reshapes_overlap(n)).then(OutlinedMembers::suspend);
    if !clipping {
        paint_type_clip_with(doc, n, frames);
    }
    let clip = n.clipping_path_index();
    let Some(ch) = n.children_mut() else { return };
    for (i, c) in ch.iter_mut().enumerate() {
        let clipping = clipping || Some(i) == clip;
        let art = match &c.kind {
            NodeKind::Text(_) if clipping => clipping_text_outline(c),
            NodeKind::Text(_)
                if keep_images
                    && !c.appearance.items.iter().any(|i| crate::paints(i) && i.effects().iter().any(is_visible_row_effect))
                    && (places_own_image(c) || inlines_place_images(doc, c)) =>
            {
                continue;
            }
            NodeKind::Text(_) => framed_type_art(doc, c, frames).or_else(|| as_art(doc, c, None)),
            _ => None,
        };
        let (raised, tiers) = (c.extras().intertwine.clone(), c.extras().intertwine_tiers.clone());
        if let Some(mut o) = art {
            o.take_shape_mode(c);
            *c = Arc::new(o);
        } else if c.children().is_some() {
            let _later = later_effects_of(c);
            let keep_images = keep_images && !crate::has_adjustment(c);
            outline_type_in(doc, Arc::make_mut(c), clipping, (keep_images, frames));
        }
        // The art of an object in an Intertwine group is raised where the object is.
        if raised.is_some() || !tiers.is_empty() {
            let mut extras = Arc::make_mut(c).extras_mut();
            (extras.intertwine, extras.intertwine_tiers) = (raised, tiers);
        }
    }
}

/// When `n` is a clip group or clipping layer whose clipping path is type that paints
/// ([`Node::clip_paint`]), make it the art the canvas draws for it: a path of the region the type
/// clips to clips ([`clip_region_path`]), its fills as art ([`as_art`]) paint behind the clipped
/// art inside the clip, and its strokes as art paint over it, outside the clip. Each part is the
/// type's art with only those fills or strokes, their own geometry effects applied. With frame
/// artwork or character strokes, `n` becomes a group (keeping its id, name, visibility and
/// transparency, but not a clip group's own Pathfinder effects, which do not run) that holds a clip
/// group of the clipping path, the character fills and the other members, with `n`'s id, then the
/// strokes. Frame artwork paints before that clip group; a clipping layer keeps its ruler guides
/// last. The fills and strokes of `n` itself paint inside the clip, so they move to that clip group
/// ([`move_clip_appearance`], which also sets the Knockout Group of both). [`painted_clip_inner`]
/// finds that clip group. The other members stay as they are. Hidden type paints nothing.
/// When type has both fills and strokes, Expand Appearance keeps its slice on the fills alone,
/// while document export keeps it on both parts so each link has its description. Type without a region
/// to clip to keeps its frame artwork and its Crop Marks.
pub(crate) fn paint_type_clip(doc: Option<&Document>, n: &mut Node) {
    paint_type_clip_with(doc, n, MarkedFrames::Members);
}

/// [`paint_type_clip`], with `frames` for how `n` has the Crop Marks of type without a region to clip
/// to: it can carry them ([`carry_marks`]) or leave them out.
fn paint_type_clip_with(doc: Option<&Document>, n: &mut Node, frames: MarkedFrames) {
    let Some(at) = n.clipping_path_index() else { return };
    let Some(text) = n.children().and_then(|ch| ch.get(at)) else { return };
    if !text.clips_as_type() || !text.visible {
        return;
    }
    // What a clipping path paints takes no effects of an instance around it.
    let _rows = TypeRows::suspend();
    let mut paint = text.clip_paint();
    if paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none() {
        return;
    }
    keep_stroke_link(&mut paint.stroke, paint.fill.is_some());
    let grouped = matches!(text.kind, NodeKind::Group { .. });
    let own = |p: Node| if grouped { pieces_art(p, &|p| own_effects_art(doc, p)) } else { own_effects_art(doc, &p).unwrap_or(p) };
    let mark = |mut part: Node| {
        if MARKED_CHARACTER_STROKES.get() {
            mark_clip_paint(&mut part);
        }
        Arc::new(part)
    };
    let background = paint.background.map(|p| mark(own(p)));
    let as_pieces = |p: Node| match p.kind {
        _ if grouped => Some(pieces_art(p, &|p| as_art(doc, p, None))),
        // The box that the type's Crop Marks go around.
        NodeKind::Path { .. } => Some(own(p)),
        _ => as_art(doc, &p, None),
    };
    // Clear the clipping flag so the type's copies draw as ordinary art.
    let art = |part: Option<Node>| {
        part.and_then(as_pieces).map(|mut a| {
            a.set_clipping_path(false);
            mark(a)
        })
    };
    let Some(clip) = clip_region_path(text) else {
        let marks = art(text.clip_crop_marks().filter(|_| frames != MarkedFrames::LeftOut));
        let id = text.id;
        *n = without_clip_region(n.clone(), background, marks);
        drop_clip_group_pathfinder(n);
        if frames == MarkedFrames::Carried {
            carry_marks(n, id);
        }
        return;
    };
    let (fill, stroke) = (art(paint.fill), art(paint.stroke));
    let id = n.id;
    let Some(ch) = n.children_mut() else { return };
    let Some(slot) = ch.get_mut(at) else { return };
    *slot = Arc::new(clip);
    if let Some(fill) = fill {
        // Below the members the clipping path clips: above the clipping path only when it is the
        // bottom member.
        let below = usize::from(at == 0);
        ch.insert(below.min(ch.len()), fill);
    }
    if background.is_none() && stroke.is_none() {
        return;
    }
    let guides = ch.split_off(Node::guide_run_start(ch));
    let mut inner = Node::new(id, NodeKind::Group { children: std::mem::take(ch), clip: true });
    move_clip_appearance(n.extras().clip_wrapper, n, &mut inner);
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut n.kind {
        *children = background.into_iter().chain(std::iter::once(Arc::new(inner))).chain(stroke).chain(guides).collect();
        *clip = false;
    }
    drop_clip_group_pathfinder(n);
}

/// Make the members of `n` that paint nothing, the boxes of Crop Marks in what is left of a clip group
/// without a region ([`without_clip_region`]), marks that an object with `id` carries
/// ([`crate::marks::carrying`]), so that a fill or stroke of an object around `n` does not paint them.
/// That object holds the members that paint below them.
fn carry_marks(n: &mut Node, id: NodeId) {
    fn paints(n: &Node) -> bool {
        n.appearance.items.iter().any(|i| crate::paints(i) || i.paints_without_input())
            || crate::raster::paints_without_input(&n.appearance.effects)
            || n.children().into_iter().flatten().any(|c| paints(c))
    }
    let Some(members) = n.children_mut() else { return };
    let guides = members.split_off(Node::guide_run_start(members));
    let (painted, boxes): (Vec<_>, Vec<_>) = std::mem::take(members).into_iter().partition(|c| paints(c));
    if boxes.is_empty() {
        members.extend(painted);
    } else {
        members.push(Arc::new(crate::marks::carrying(Node::group(id, painted), boxes)));
    }
    members.extend(guides);
}

/// Make the Crop Marks in `separated`, the art that [`try_separate_type_clip_reserving`] made of `n`, marks
/// that it carries ([`carry_marks`]), where the clipping type of `n` has no region to clip to and `frames`,
/// for the members of `n`, says so. Returns how many objects that adds.
pub fn carry_marks_without_region(n: &Node, separated: &mut Node, frames: MarkedFrames) -> usize {
    let clip = n.clipping_path().filter(|clip| frames == MarkedFrames::Carried && clip.clips_as_type());
    let Some(clip) = clip.filter(|clip| clip_region_path(clip).is_none()) else { return 0 };
    let nodes = separated.count_with_masks();
    carry_marks(separated, clip.id);
    separated.count_with_masks().saturating_sub(nodes)
}

/// Mark `art`, which clipping type paints, and the objects in it
/// ([`vectorcraft_doc::NodeExtras::clip_type_paint`]).
fn mark_clip_paint(art: &mut Node) {
    art.extras_mut().clip_type_paint = true;
    for c in art.children_mut().into_iter().flatten() {
        mark_clip_paint(Arc::make_mut(c));
    }
}

/// Group `n` with each object in it and in its plain groups replaced by what `art` makes of it. One
/// that it makes nothing of stays.
fn pieces_art(mut n: Node, art: &dyn Fn(&Node) -> Option<Node>) -> Node {
    if let NodeKind::Group { children, clip: false } = &mut n.kind {
        for c in children {
            *c = Arc::new(pieces_art((**c).clone(), art));
        }
        return n;
    }
    art(&n).unwrap_or(n)
}

/// Remove the Pathfinder effects of `n`, a clip group that became a plain group when its clipping
/// path's paint was taken apart ([`paint_type_clip`], [`separate_clip`], [`separate_type_clip`]):
/// they do not run on a clip group ([`crate::has_pathfinder`]), so they must not run over its parts.
/// Those of a clipping layer stay, since they run on the layer.
fn drop_clip_group_pathfinder(n: &mut Node) {
    if matches!(n.kind, NodeKind::Group { .. }) && n.appearance.effects.iter().any(|e| crate::is_pathfinder(&e.id)) {
        n.appearance.effects.retain(|e| !crate::is_pathfinder(&e.id));
    }
}

/// `n` (see [`needs_outline`]) with its object-level geometry effects and its perspective applied:
/// its [`outline_art`] reshaped as one piece, or for an image the image clipped by its reshaped
/// frame. Type's own fills and strokes keep their effects on its whole outline. An image's own
/// fills and strokes that paint a shape ([`image_rows`]) become paths below and above it, along
/// its frame or, from Outline Object, along the outline of its opaque area ([`opaque_area`]),
/// reshaped with it, and keep their effects from their first Convert to Shape or Outline Object
/// on. The result is a group with `n`'s id, name, visibility, lock, transparency, opacity mask,
/// attributes and remaining (raster) effects. For type, `symbol_art` is a group of its flat outlines to use in
/// place of [`outline_text`]'s: its pieces take `n`'s id, which seeds their random effects. The
/// symbol instances among them (type's inline graphics) take its Transform effects using the
/// letters' bounds when available, and are drawn through its projection. Their presence can
/// change how the other pieces are reshaped. `None` when `n` has no visible geometry effect, no
/// perspective and is not type whose letters a Pathfinder effect combines ([`Node::combines_letters`]),
/// type or an image with a fill or stroke of its own that [`has_item_geometry`] counts,
/// type with a fill or stroke of its own that has a raster effect ([`has_type_row_raster`])
/// or a symbol instance whose active fill or stroke has a raster effect
/// ([`has_instance_row_raster`]), or has no art (a symbol instance without `symbol_art`). A path
/// with [`has_transform_art`] is always reshaped. The fills and strokes in the art whose own
/// Transform effects reach their appearance become objects of their own ([`transform_items`]).
pub fn reshape(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    if !reshapes_for_drawing(n) {
        return None;
    }
    let _painted = PaintedType::enter(n);
    if let Some(art) = marked_frame_art(doc, n, false) {
        return Some(art);
    }
    if !has_type_row_raster(n) {
        return as_art(doc, n, symbol_art);
    }
    if !has_shape_effects(n) {
        return reshape_type_rows(doc, n, symbol_art, OutlinePaint::RowRaster(TypeRowLayout::default()));
    }
    let flags = (false, None, OutlinePaint::RowRaster(TypeRowLayout::default()));
    as_art_opts(doc, doc, n, symbol_art, &outline_text, (&SymbolNodes::default(), &[], None), flags)
}

/// Whether drawing `n` calls for reshaped art.
pub(crate) fn reshapes_for_drawing(n: &Node) -> bool {
    has_transform_art(n) || needs_outline(n) && (has_shape_effects(n) || has_type_row_raster(n))
}

fn has_shape_effects(n: &Node) -> bool {
    crate::has_geometry(&n.appearance.effects)
        || n.projection().is_some()
        || has_item_geometry(n)
        || has_instance_row_raster(n)
        || n.combines_letters()
}

/// [`reshape`] of type drawn as its outlines only for the raster effects on its own fills and strokes
/// ([`has_type_row_raster`]), laid out as `rows` says.
pub fn reshape_type_rows_as(doc: &Document, n: &Node, rows: TypeRowLayout) -> Option<Node> {
    marked_frame_art(Some(doc), n, false).or_else(|| reshape_type_rows(Some(doc), n, None, OutlinePaint::RowRaster(rows)))
}

fn reshape_type_rows(doc: Option<&Document>, n: &Node, outlines: Option<&Node>, paint: OutlinePaint) -> Option<Node> {
    let painted = with_painted_row_effects(n);
    if let Some(outlines) = outlines {
        return as_art(doc, &painted, Some(outlines));
    }
    let outlines = match doc {
        Some(doc) => outline_text_with_graphics_and_paint(doc, &painted, paint),
        None => outline_text_with_paint(&painted, OutlineUse::Paint, paint, &InstanceRowEffects::default()),
    }?;
    as_art(doc, &painted, Some(&outlines))
}

/// Type `n` without the effects on its own fills and strokes that it does not draw where only their
/// raster effects have it drawn as its outlines: geometry effects, on type that holds inline graphics
/// ([`has_item_geometry`]), and 3D effects that built nothing.
fn with_painted_row_effects(n: &Node) -> Cow<'_, Node> {
    if !n.appearance.items.iter().any(|i| i.effects().iter().any(left_out_of_rows)) {
        return Cow::Borrowed(n);
    }
    let mut painted = n.clone();
    for item in &mut painted.appearance.items {
        item.effects_mut().retain(|e| !left_out_of_rows(e));
    }
    Cow::Owned(painted)
}

/// Is `e`, an effect on a fill or stroke of type, of a kind that [`with_painted_row_effects`] leaves out?
fn left_out_of_rows(e: &Effect) -> bool {
    crate::is_geometry(&e.id) || crate::is_three_d(&e.id)
}

/// `effects`, those of a fill or stroke of type that is drawn as its outlines only for the raster
/// effects on its fills and strokes ([`has_type_row_raster`]), without the effects it does not draw.
/// Its raster effects do not follow a Transform effect among those.
pub fn painted_row_effects(effects: &[Effect]) -> Cow<'_, [Effect]> {
    if !effects.iter().any(left_out_of_rows) {
        return Cow::Borrowed(effects);
    }
    Cow::Owned(effects.iter().filter(|e| !left_out_of_rows(e)).cloned().collect())
}

/// The art of type `n` whose frame only Crop Marks draw: the frame and the characters as separate
/// objects ([`Node::separate_type_path`]) in a group that `n`'s geometry effects reshape, as an
/// export writes them. With `outline`, the characters become outlines even when the group has no
/// geometry effects of its own. `None` for anything else, and for type with a 3D effect that builds
/// art.
pub(crate) fn marked_frame_art(doc: Option<&Document>, n: &Node, outline: bool) -> Option<Node> {
    let mut group = marked_frame_group(doc, n, outline)?;
    if let Some(art) = crate::evaluate_container(doc, &group) {
        return Some(art);
    }
    if outline {
        outline_nested_text(doc, &mut group, false);
    }
    Some(group)
}

/// The art of type `n` with the frame that only Crop Marks draw, as `frames` has it. `None` for type
/// without such a frame and where `frames` leaves it out.
fn framed_type_art(doc: Option<&Document>, n: &Node, frames: MarkedFrames) -> Option<Node> {
    framed_type_group(doc, n, frames).map(|group| framed_group_art(doc, group, frames))
}

/// Groups the frame and characters of [`framed_type_art`] before the group's effects apply.
/// With [`MarkedFrames::Carried`], returns `None` for a painted frame. The copies that a repeat makes of
/// type have no IDs, and the group of the characters and their marks tells the marks
/// ([`vectorcraft_doc::NodeExtras::carries_marks`]).
pub fn framed_type_group(doc: Option<&Document>, n: &Node, frames: MarkedFrames) -> Option<Node> {
    let has_frame = match frames {
        MarkedFrames::LeftOut => false,
        MarkedFrames::Members => true,
        MarkedFrames::Carried => !has_painted_type_frame(n),
    };
    if has_frame { marked_frame_group(doc, n, true) } else { None }
}

/// `group`, that of [`framed_type_group`], as the art that its effects make, with the characters as
/// outlines. For [`MarkedFrames::Carried`] the frame becomes the marks that the characters carry
/// ([`crate::marks::with_frame_marks`]): it follows the Transform effects on the art, and is no part of
/// its shapes or bounds.
fn framed_group_art(doc: Option<&Document>, mut group: Node, frames: MarkedFrames) -> Node {
    carry_frame_marks(&mut group, frames);
    if let Some(art) = crate::evaluate_container(doc, &group) {
        return art;
    }
    outline_nested_text(doc, &mut group, false);
    group
}

/// For [`MarkedFrames::Carried`], gives the characters in `group` the marks of its frame, which is then no
/// object of its own.
fn carry_frame_marks(group: &mut Node, frames: MarkedFrames) {
    if frames == MarkedFrames::Carried
        && let Some(pieces) = group.children_mut()
        && let [frame, text] = pieces.as_slice()
    {
        let carried = crate::marks::with_frame_marks(Node::clone(text), Arc::clone(frame));
        *pieces = vec![Arc::new(carried)];
    }
}

/// How many objects the Transform effects of `group` add when [`framed_group_art`] makes its art, before
/// the limits on copies, found without making them.
pub fn framed_group_copies(group: &Node, frames: MarkedFrames) -> usize {
    if own_transform_copies(group) <= 1 {
        return 0;
    }
    let mut art = group.clone();
    carry_frame_marks(&mut art, frames);
    let own = art.count_with_masks() as u64;
    usize::try_from(copied_art_nodes(group, &art, own).saturating_sub(own)).unwrap_or(usize::MAX)
}

/// The art that the effects of `group`, that of [`framed_type_group`], make with its frame as `frames` says,
/// where print may still make `left` objects. `None` once the effects take more work than art that fits
/// does, before they make the rest. The caller charges the objects that the art adds to `group`.
pub fn framed_group_art_within(doc: Option<&Document>, group: Node, frames: MarkedFrames, left: usize) -> Option<Node> {
    let room = effect_work_room(doc, &group, left.saturating_add(group.count_with_masks()));
    vectorcraft_doc::live::within_placement_room(room, || framed_group_art(doc, group, frames))
}

/// The frame and the characters of [`marked_frame_art`] in their group, before the effects of the
/// group apply.
fn marked_frame_group(doc: Option<&Document>, n: &Node, outline: bool) -> Option<Node> {
    n.type_path_shape().filter(|frame| crate::has_crop_marks(frame) && !frame.appearance.items.iter().any(crate::paints))?;
    if outline && doc.is_none() && (crate::has_solid(n) || crate::has_revolve(n)) {
        return None;
    }
    let mut group = match doc {
        Some(doc) => crate::bake::separate_type_path(doc, n)?,
        None => n.separate_type_path()?,
    };
    if outline && let Some(text) = group.children_mut().and_then(|children| children.get_mut(1)) {
        // The frame and characters share the enclosing group's Intertwine regions.
        let mut extras = Arc::make_mut(text).extras_mut();
        extras.intertwine = None;
        extras.intertwine_tiers.clear();
    }
    Some(group)
}

std::thread_local! {
    static BENDING: Cell<bool> = const { Cell::new(false) };
}

/// While it lives, the art made on this thread is for an envelope to bend ([`art_to_bend`]): a Warp
/// effect cuts images into pieces only while the placement running here has room for the pieces
/// ([`fits_placement_work`](vectorcraft_doc::live::fits_placement_work)) and the evaluation has room
/// for what the envelope makes of them ([`fits_generation`](vectorcraft_doc::live::fits_generation)).
struct Bending(bool);

impl Bending {
    fn enter() -> Self {
        Self(BENDING.replace(true))
    }

    fn on() -> bool {
        BENDING.get()
    }
}

impl Drop for Bending {
    fn drop(&mut self) {
        BENDING.set(self.0);
    }
}

/// Image or gradient mesh `n` as the art its geometry effects make of it, for an envelope with
/// Distort Appearance to bend: the art that [`reshape`] gives, which the canvas draws outside an
/// envelope. `None` for other kinds of objects, and when `n` has no visible geometry effect and is
/// not an image with a fill or stroke of its own that paints a shape ([`has_item_geometry`]). During
/// a bounded placement, a mesh or an image is cut into pieces only while the placement has room for
/// them ([`fits_placement_work`](vectorcraft_doc::live::fits_placement_work), [`Bending`]).
pub(crate) fn art_to_bend(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Image(_) | NodeKind::Mesh(_)) || !(crate::has_geometry(&n.appearance.effects) || has_item_geometry(n)) {
        return None;
    }
    // The evaluation reserves the pieces of the mesh once it has them all, so they are only counted
    // here. A count of 0 asks whether to go on, also after that.
    let made = Cell::new(0usize);
    let fits = |pieces: usize| {
        made.set(made.get().saturating_add(pieces));
        vectorcraft_doc::live::fits_placement_work(if pieces == 0 { 0 } else { made.get() })
    };
    let reserve: ReserveArtwork<'_> = &fits;
    let _bending = Bending::enter();
    as_art_opts(doc, doc, n, None, &outline_text, (&SymbolNodes::default(), &[], Some(reserve)), (false, None, OutlinePaint::Standard))
}

/// [`reshape`], returning `None` if a limit left inline artwork out ([`placed_inline`]) or its
/// geometry effects were incomplete ([`INLINES_DROPPED`]).
pub fn reshape_with_complete_inlines(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    with_complete_inlines(|| reshape(doc, n, symbol_art))
}

/// Supplied outlines of projected type, as in [`reshape`], when the geometry effects this applies,
/// its own and those that make a fill or stroke art of its own, can be applied in full
/// ([`crate::try_whole_effects`]). Returns `None` when reshaping fails, exceeds its geometry budget
/// or meets a stroke too complex to outline completely ([`crate::try_live_outlines`]).
pub fn reshape_type_checked(doc: Option<&Document>, n: &Node, outlines: &Node) -> Option<Node> {
    checked_type_art(doc, n, Some(outlines))
}

/// Projected type `n` reshaped with the art of its inline graphics, as the canvas draws it
/// ([`reshape`]), when its object geometry effects can be applied in full. The art of each graphic
/// is a group marked [`vectorcraft_doc::NodeExtras::inline_art`] ([`unmark_inlines`] takes the
/// marks off). Returns `None` as [`reshape_type_checked`] does, and when a limit leaves inline
/// artwork out ([`placed_inline`]), including in the art of a linked opacity mask.
pub fn reshape_type_with_inline_art_checked(doc: &Document, n: &Node) -> Option<Node> {
    with_complete_inlines(|| checked_type_art(Some(doc), n, None))
}

/// [`reshape_type_checked`] of `symbol_art` as the outlines of `n`, or of the outlines with inline
/// graphics that `doc` gives when it is `None` ([`outline_art_with`]).
fn checked_type_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Text(_)) || n.projection().is_none() {
        return None;
    }
    let mut complete = true;
    let flags = (false, Some(&mut complete), OutlinePaint::Standard);
    let art = || as_art_opts(doc, doc, n, symbol_art, &outline_text, (&SymbolNodes::default(), &[], None), flags);
    crate::try_whole_effects(|| crate::try_live_outlines(art)).ok()?.ok()?
}

/// `n` (see [`needs_outline`], or a path with [`has_transform_art`]) as plain art for Expand
/// Appearance: [`reshape`]d when it has
/// geometry effects, else type with fills or strokes of its own, or with a Pathfinder effect that
/// combines its letters ([`Node::combines_letters`]), outlined, an image with fills or
/// strokes of its own that paint a shape, or a symbol instance's art reshaped by the geometry
/// effects of its active fill or stroke ([`has_item_geometry`]), in the same form, without the
/// visible Pathfinder effects of `n`. `None` when it has none of these or when inline
/// artwork or its geometry effects are incomplete ([`INLINES_DROPPED`]): the object then stays as
/// it is.
pub fn expand_outlined(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    expand_outlined_with_type_row_raster(doc, n, symbol_art, has_type_row_raster(n))
}

/// Expand outlined art using the type row raster state before raster effects were removed.
pub fn expand_outlined_with_type_row_raster(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>, type_row_raster: bool) -> Option<Node> {
    let paint = if type_row_raster { OutlinePaint::RowRaster(TypeRowLayout::default()) } else { OutlinePaint::Standard };
    with_complete_inlines(|| expanded_art(doc, n, symbol_art, paint))
}

/// Reject art when a limit left inline artwork out or its geometry effects were incomplete
/// ([`INLINES_DROPPED`]). A geometry effect left incomplete also fails the enclosing evaluation
/// that requires whole effects ([`crate::try_whole_effects`]).
fn with_complete_inlines(build: impl FnOnce() -> Option<Node>) -> Option<Node> {
    let outer = INLINES_DROPPED.replace(false);
    let art = crate::try_whole_effects(build);
    let dropped = INLINES_DROPPED.replace(outer);
    if art.is_err() {
        crate::note_incomplete_effect();
    }
    art.ok()?.filter(|_| !dropped)
}

/// [`expand_outlined`] whatever happened to the inline graphics.
fn expanded_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>, paint: OutlinePaint) -> Option<Node> {
    let _painted = PaintedType::enter(n);
    // A path whose Transform effect copies it, or scales its strokes or moves its patterns: each
    // copy an object of its own with the path's fills and strokes, the copies of each Transform
    // effect in a group of their own (copies of copies nest), as the reference app expands them
    // (#5612).
    let mut art = if has_transform_art(n) || has_transform_copies(n) {
        as_art_opts(doc, doc, n, symbol_art, &outline_text, (&SymbolNodes::default(), &[], None), (true, None, paint))?
    } else {
        let own_paint = match n.kind {
            NodeKind::Text(_) => !n.appearance.items.is_empty() || n.combines_letters(),
            _ => has_item_geometry(n),
        };
        if !needs_outline(n) || (geometry_effects(n).is_empty() && !own_paint) {
            return None;
        }
        if matches!(paint, OutlinePaint::RowRaster(_)) && !has_item_geometry(n) && geometry_effects(n).is_empty() && n.projection().is_none() {
            reshape_type_rows(doc, n, symbol_art, paint)?
        } else {
            as_art_opts(doc, doc, n, symbol_art, &outline_text, (&SymbolNodes::default(), &[], None), (false, None, paint))?
        }
    };
    if art.extras().type_rows_below != (0..0) {
        art.extras_mut().type_rows_below = 0..0;
    }
    // A Pathfinder effect does nothing on an object that isn't a group, a layer or type, whose outlines
    // are what it made of the letters. Here it would combine the pieces of the group that takes the
    // place of the object.
    art.appearance.effects.retain(|e| !(e.visible && crate::is_pathfinder(&e.id)));
    // The art becomes objects of the document, which does not save the mark.
    unmark_inlines(&mut art);
    Some(art)
}

/// Take [`vectorcraft_doc::NodeExtras::inline_art`] off the groups in `n` and its opacity masks.
pub fn unmark_inlines(n: &mut Node) {
    if n.extras().inline_art {
        n.extras_mut().inline_art = false;
    }
    for c in n.children_mut().into_iter().flatten() {
        if c.extras().inline_art || c.children().is_some() || c.extras().mask.is_some() {
            unmark_inlines(Arc::make_mut(c));
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        unmark_inlines(Arc::make_mut(&mut mask.art));
    }
}

/// Symbol instance `n` as plain art for Expand Appearance, with or without geometry effects: the
/// art it places, reshaped by those effects when it has some, in the form [`expand_outlined`]
/// gives. `None` for other kinds of objects and for an instance without `symbol_art`.
pub fn instance_as_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    if !matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return None;
    }
    let _painted = PaintedType::enter(n);
    as_art(doc, n, symbol_art)
}

/// The art of a symbol instance with effects, with its outer raster effects and attributes for measurement.
/// Type that places its own image stays live in [`canvas_art`]; reshaped art outlines it.
pub fn instance_as_drawn(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    if keeps_canvas_type(n) && !has_transform_art(n) {
        canvas_art(doc, n, symbol_art).map(|art| with_attributes(dressed(art, n), n))
    } else {
        instance_as_art(doc, n, symbol_art)
    }
}

/// [`reshape`] without its checks (no geometry effects: just the art).
pub(crate) fn as_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>) -> Option<Node> {
    as_art_with(doc, doc, n, symbol_art, &outline_text, &SymbolNodes::default())
}

/// Type outlined for painting, with its object geometry effects applied.
pub(crate) fn painted_type_art(doc: &Document, n: &Node) -> Option<Node> {
    if let Some(art) = reshape(Some(doc), n, None) {
        return Some(art);
    }
    let _painted = PaintedType::enter(n);
    as_art(Some(doc), n, None)
}

/// [`as_art`] with live objects evaluated through `outline` ([`evaluated_with`]). `symbols` is the
/// document the symbols of the art come from; `paint_doc` is the one the swatches and patterns of
/// painted pieces are looked up in.
pub(crate) fn as_art_with(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    symbol_art: Option<&Node>,
    outline: OutlineHook,
    nodes: &SymbolNodes,
) -> Option<Node> {
    as_art_opts(symbols, paint_doc, n, symbol_art, outline, (nodes, &[], None), (false, None, OutlinePaint::Standard))
}

/// [`as_art_with`] inside the art of the symbols named in `shown` ([`resolved`]); with `apart`, a
/// path's or compound path's Transform effects make each copy an
/// object of its own ([`copy_leaf`]) rather than one path of every copy. The geometry effects of the
/// objects in a live object run before its own ([`crate::group::members_as_drawn`]). With `complete`,
/// report incomplete object geometry effects and return `None` when they are incomplete.
fn as_art_opts(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    symbol_art: Option<&Node>,
    outline: OutlineHook,
    within: (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
    (apart, complete, paint): (bool, Option<&mut bool>, OutlinePaint),
) -> Option<Node> {
    as_art_carrying(symbols, paint_doc, n, symbol_art, outline, within, (apart, true, complete, paint)).map(|(art, _)| art)
}

/// [`as_art_opts`], and the Transform effects of `n` left out of the art
/// ([`crate::Carry::hide_skipped`]). Without `pieces`, the fills and strokes in the art keep the
/// effects of their own that [`transform_items`] makes objects of.
fn as_art_carrying(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    symbol_art: Option<&Node>,
    outline: OutlineHook,
    (nodes, shown, reserve): (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>),
    (apart, pieces, mut complete, paint): (bool, bool, Option<&mut bool>, OutlinePaint),
) -> Option<(Node, crate::Carry)> {
    if let Some(t) = copied_raster_at(n) {
        let checked = complete.is_some();
        let (whole, mut copied) = (Cell::new(true), true);
        let outlined = |s: &Node| {
            let mut ok = true;
            // The fills and strokes of what a live object holds take their own effects on each copy.
            let flags = (apart, pieces && !vectorcraft_doc::live::is_live(n), checked.then_some(&mut ok), paint);
            // Held until the effects of what a live object shows are applied, as they are below.
            let _later = if vectorcraft_doc::live::is_live(n) { own_later_effects(n) } else { None };
            let _total = live_total(n);
            let mut art = as_art_carrying(symbols, paint_doc, s, symbol_art, outline, (nodes, shown, reserve), flags);
            if vectorcraft_doc::live::is_live(n)
                && geometry_effects(s).is_empty()
                && let Some((art, _)) = &mut art
            {
                // The copying Transform effect reshapes what they draw.
                live_members_as_drawn(symbols, paint_doc, nodes, art);
            }
            whole.set(whole.get() && ok);
            art
        };
        let check = checked.then_some((Budget::EFFECTS, &mut copied));
        // Type and symbols in perspective: the copies are made flat, as Edit Text shows the type,
        // then projected with the art.
        let flat = unprojected(n);
        let art = copied_raster_art(paint_doc, flat.as_ref().unwrap_or(n), t, (apart, pieces), &outlined, check);
        if let Some(complete) = complete.filter(|_| !(copied && whole.get())) {
            *complete = false;
            return None;
        }
        return art.map(|(mut art, left)| {
            if pieces {
                if vectorcraft_doc::live::is_live(n) {
                    transform_items(&mut art, paint_doc);
                }
                split_parts(&mut art, paint_doc);
            }
            project_onto_plane(&mut art, n, paint_doc);
            (with_attributes(dressed_keeping_effects(art, n), n), left)
        });
    }
    let fx = geometry_effects(n);
    let total = live_total(n);
    let mut art = match &n.kind {
        NodeKind::Image(im) => {
            // A distorted image's frame joins its corners.
            let frame = match n.image_frame().filter(|_| n.is_distorted_image()) {
                Some(bp) => PathData::from_bezpath(&bp),
                None => shapes::rectangle(Rect::new(0.0, 0.0, im.width as f64, im.height as f64)).transformed(im.xf),
            };
            let mut image = Node::new(n.id, n.kind.clone());
            // Its pixels draw as the image's do: colorized by a grayscale image's fill color,
            // smoothed or not, with its color mask's masked pixels, with its inks through the
            // profile it shows them through, and distorted. Its color
            // overprints only when every fill and stroke that draws overprints too, as it does
            // while they are the image's own rows.
            {
                let mut e = image.extras_mut();
                e.colorize = n.extras().colorize.clone();
                e.colorize_overprint = n.extras().colorize_overprint && {
                    let discard_white = paint_doc.map_or_else(|| DiscardWhite::new(false), DiscardWhite::of);
                    image_rows_overprint(n, &discard_white)
                };
                e.colorize_opaque = n.extras().colorize_opaque;
                e.colorize_clear_on_screen = n.extras().colorize_clear_on_screen;
                e.pixelated = n.extras().pixelated;
                e.color_mask = n.extras().color_mask.clone();
                e.embedded_profile = n.extras().embedded_profile;
                e.image_quad = n.extras().image_quad.clone();
            }
            flag_piece(&mut image);
            let clipped = || {
                let mut clip = Node::path(n.id, frame.clone(), Appearance::default());
                if let NodeKind::Path { clipping, .. } = &mut clip.kind {
                    *clipping = true;
                }
                Node::new(n.id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(image.clone())], clip: true })
            };
            // The fills and strokes that paint a shape, as paths below and above the image: along
            // the frame, or for those whose first effect is Outline Object along the outline of
            // the image's opaque area (traced only when one of them needs it). A run of either
            // kind is one path; a fill or stroke whose outline is empty (an image with no opaque
            // pixel) paints nothing.
            let (below, above) = n.appearance.split_contents();
            let (below, above) = (image_rows(below), image_rows(above));
            if below.is_empty() && above.is_empty() {
                clipped()
            } else {
                let opaque = std::cell::OnceCell::new();
                // A distorted image's opaque area, traced in its pixels, goes to the page through
                // its projective map.
                let opaque_on_page = || match n.image_map().filter(|_| n.is_distorted_image()) {
                    Some(map) => {
                        let plain = ImageObject { xf: Affine::IDENTITY, ..(**im).clone() };
                        let piece = f64::from(im.width.max(im.height).max(1)) / 64.0;
                        opaque_area(&[symbols, paint_doc], &plain)
                            .map(|p| vectorcraft_doc::live::map_nonlinear(&p, piece, |q| map.apply(q).unwrap_or(q)))
                    }
                    None => opaque_area(&[symbols, paint_doc], im),
                };
                let rows = |items: Vec<AppearanceItem>| {
                    let mut out = vec![];
                    let mut items = items.into_iter().peekable();
                    while let Some(first) = items.next() {
                        let follows = follows_opaque_area(&first);
                        let mut run = vec![first];
                        while let Some(next) = items.next_if(|i| follows_opaque_area(i) == follows) {
                            run.push(next);
                        }
                        let path = if follows { opaque.get_or_init(opaque_on_page).as_ref() } else { None };
                        let path = path.unwrap_or(&frame);
                        if !path.is_empty() {
                            out.push(Arc::new(Node::path(n.id, path.clone(), Appearance { items: run, ..Default::default() })));
                        }
                    }
                    out
                };
                // Without geometry effects, the image is not clipped.
                let image = if fx.is_empty() { image.clone() } else { clipped() };
                Node::group(n.id, rows(below).into_iter().chain([Arc::new(image)]).chain(rows(above)).collect())
            }
        }
        _ => {
            let to = if apart { ArtUse::Copies } else { ArtUse::Plain };
            outline_art_with(symbols, paint_doc, n, symbol_art, outline, (nodes, shown, reserve), (to, paint))?
        }
    };
    if vectorcraft_doc::live::is_live(n) && !fx.is_empty() {
        // The effects of what a live object shows run before its own, as a group's members' do.
        let _later = own_later_effects(n);
        live_members_as_drawn(symbols, paint_doc, nodes, &mut art);
    }
    drop(total);
    let carry = reshape_leaves_checked(
        &mut art,
        &fx,
        &n.appearance.effects,
        Budget::EFFECTS,
        (apart, has_copied_row_raster(n) || has_copied_image_rows(n), ArtOf::object(n)),
        paint_doc,
        complete.as_deref_mut(),
    );
    if complete.is_some_and(|complete| !*complete) {
        return None;
    }
    if apart {
        hoist_copies(&mut art);
    }
    if pieces {
        transform_items(&mut art, paint_doc);
        split_parts(&mut art, paint_doc);
    }
    project_onto_plane(&mut art, n, paint_doc);
    // The art is a group with `n`'s id (for an image without fills or strokes that paint, a clip
    // group).
    let mut art = dressed(art, n);
    // The raster effects follow only the Transform effects that ran.
    if carry.skipped() {
        let mut ran = n.appearance.effects.clone();
        carry.hide_skipped(&mut ran);
        art.appearance.effects = crate::raster::on_art(&ran, n.id.0);
    }
    Some((with_attributes(art, n), carry))
}

/// [`crate::group::members_as_drawn`] of `art`, what a live object evaluates to ([`as_art_with`]).
fn live_members_as_drawn(symbols: Option<&Document>, paint_doc: Option<&Document>, nodes: &SymbolNodes, art: &mut Node) {
    let mut drawn = || crate::group::counting_own_members(|| crate::group::members_as_drawn(paint_doc, art));
    // Without `symbols`, `nodes` counts the symbol art that `outline` gives, and that of the
    // instances left in it.
    if symbols.is_none() { crate::group::counted_in(nodes, drawn) } else { drawn() }
}

/// Make what the Transform effects of fills and strokes reach in `art`, the flat art of symbol instance
/// `n`, into objects of its own ([`transform_items`]) when `n` is in perspective, so those effects run
/// before [`project_onto_plane`].
pub(crate) fn transform_items_on_plane(art: &mut Node, n: &Node, doc: Option<&Document>) {
    if n.projection().is_some() {
        transform_items(art, doc);
    }
}

/// Project `art`, the flat art made of type or symbol instance `n`, onto the plane `n` is on in
/// perspective, the symbol instances in it included. The raster effects in the art keep their
/// distances, as those of `n` do. Does nothing for an object that is not in perspective.
pub(crate) fn project_onto_plane(art: &mut Node, n: &Node, doc: Option<&Document>) {
    if let Some(h) = n.projection() {
        project_leaves(art, &h, doc);
        project_instances_with_masks(art, &h, &|m| outlined_mask_art(doc, m, None));
    }
}

/// `art`, the art made of `n`, with `n`'s attributes (its URL, SVG id, classes, data, events and tags
/// among them) and slice options for replacement art ([`Node::slice_for_art`]). The pieces in it have
/// none ([`drop_attributes`]), so an object drawn as several pieces has them once.
pub(crate) fn with_attributes(mut art: Node, n: &Node) -> Node {
    if n.extras().attrs.is_some() || n.extras().slice.is_some() {
        let mut extras = art.extras_mut();
        (extras.attrs, extras.slice) = (n.extras().attrs.clone(), n.slice_for_art());
    }
    art
}

/// Take the attributes and slice options off `n` and everything in it.
fn clear_attributes(n: &mut Node) {
    if let Some(extras) = n.extras_if_any() {
        (extras.attrs, extras.slice) = (None, None);
    }
    for c in n.children_mut().into_iter().flatten() {
        clear_attributes(Arc::make_mut(c));
    }
}

/// Takes the attributes and slice options off `piece`, a copy of an object that becomes a piece of the
/// group that has them ([`with_attributes`]). The data that tools read from a path itself stays on it
/// ([`ObjectAttributes::tool_data`]).
pub(crate) fn drop_attributes(piece: &mut Node) {
    if piece.extras().attrs.is_none() && piece.extras().slice.is_none() {
        return;
    }
    let tool_data = piece.extras().attrs.as_deref().and_then(ObjectAttributes::tool_data);
    let mut extras = piece.extras_mut();
    (extras.attrs, extras.slice) = (tool_data, None);
}

/// Moves the attributes and slice options for replacement art of `object` to `group`, the group around
/// the pieces it becomes, and leaves `object` what [`drop_attributes`] does.
pub(crate) fn move_attributes(object: &mut Node, group: &mut Node) {
    if object.extras().attrs.is_none() && object.extras().slice.is_none() {
        return;
    }
    let mut to = group.extras_mut();
    (to.attrs, to.slice) = (object.extras().attrs.clone(), object.slice_for_art());
    drop(to);
    drop_attributes(object);
}

/// Leaves `stroke`, the strokes of a clipping path ([`Node::clip_paint`]), only the link of its
/// attributes when `fills`: the clipping path's fills then have all of them and its slice options, and
/// the SVG id, data and events go on one element. Document export keeps the slice options on both parts,
/// so that each link has its description ([`crate::bake::baking_for_export`]).
pub(crate) fn keep_stroke_link(stroke: &mut Option<Node>, fills: bool) {
    let Some(stroke) = stroke.as_mut().filter(|_| fills) else { return };
    if stroke.extras().slice.is_some() && !crate::bake::baking_for_export() {
        stroke.extras_mut().slice = None;
    }
    if stroke.extras().attrs.is_some() {
        stroke.edit_attrs(|a| *a = ObjectAttributes { url: std::mem::take(&mut a.url), image_map: a.image_map, ..Default::default() });
    }
}

/// `art`, the art made of `n`, which is no group or layer, with `n`'s name, visibility, lock,
/// transparency, opacity mask, mark of a graph's copy of a design and remaining (raster) effects
/// ([`crate::raster::on_art`]).
pub(crate) fn dressed(mut art: Node, n: &Node) -> Node {
    art.name = n.name.clone();
    (art.visible, art.locked) = (n.visible, n.locked);
    art.opacity = n.opacity;
    art.blend = n.blend;
    art.isolate = n.isolate;
    // One element: its pieces never knock each other out.
    art.knockout = vectorcraft_doc::Knockout::Off;
    art.knockout_shape = n.knockout_shape;
    art.extras_mut().mask = n.extras().mask.clone();
    art.extras_mut().design_mask_link = n.extras().design_mask_link;
    if n.extras().graph_design_art {
        art.extras_mut().graph_design_art = true;
    }
    art.appearance.effects = crate::raster::on_art(&n.appearance.effects, n.id.0);
    art
}

/// [`dressed`] that keeps the effects of `art`.
fn dressed_keeping_effects(mut art: Node, n: &Node) -> Node {
    let effects = std::mem::take(&mut art.appearance.effects);
    let mut art = dressed(art, n);
    art.appearance.effects = effects;
    art
}

/// The art of `n` whose own effects split at `t` ([`copied_raster_at`]): the art the effects before
/// the Transform effect at `t` make of `n`, with their raster effects, then copied by that
/// Transform effect, each copy an object of its own carrying those raster effects moved, turned,
/// reflected and scaled with it ([`follow_art`], and [`map_filters`] for SVG filters), and then
/// reshaped by the geometry effects after it. Each copy also holds the crop marks among those effects
/// ([`crate::marks::carried_marks`]). The art keeps `n`'s id and carries the raster effects from `t`
/// on, without `n`'s name, visibility, lock, transparency and opacity mask, and neither the art nor the
/// copies have `n`'s attributes and slice options ([`with_attributes`]). Type is copied with its type
/// path as that path's own effects draw it ([`crate::marks::draw_type_paths`]). The copies stop where
/// [`copy_art`]'s do, each with its raster effects. With `apart`, the Transform effects before
/// `t` make each copy of a path an object of its own ([`copy_leaf`]). Type, an image, a symbol
/// instance or a live object becomes its art through `outlined` ([`as_art_carrying`]) before it is
/// copied: type as its outlines, an image in its frame, an instance as its symbol's art, and a live
/// object as what it evaluates to, once for all the copies. The members of the last two take their
/// own geometry effects first ([`crate::group::members_as_drawn`]), and those of a live object keep
/// their own raster effects as they are in each copy ([`follow_live_copy`]). With `items`, the pieces a
/// path's fills and strokes make of it ([`transform_items`]) are made before it is copied; without,
/// its fills and strokes keep their effects for their own stage. Given `check`, a budget and a
/// flag, the art keeps to that budget in place of [`Budget::EFFECTS`], and the flag is set to
/// `false` when an effect leaves a path with its shape or makes fewer copies than it asks for
/// ([`reshape_leaves_checked`]); the art is then incomplete. The [`crate::Carry`] with the art lists
/// the Transform effects left out of it ([`crate::Carry::hide_skipped`]) and nothing of the copies'
/// maps. `None` when `outlined` gives no art.
fn copied_raster_art(
    doc: Option<&Document>,
    n: &Node,
    t: usize,
    (apart, items): (bool, bool),
    outlined: &dyn Fn(&Node) -> Option<(Node, crate::Carry)>,
    mut check: Option<(Budget, &mut bool)>,
) -> Option<(Node, crate::Carry)> {
    let budget = check.as_ref().map_or(Budget::EFFECTS, |(b, _)| *b);
    // The effects from `t` on reshape the members of the source too.
    let _instances = ReshapedInstances::enter(&n.appearance.effects);
    let mut source = n.clone();
    source.appearance.effects.truncate(t);
    if n.combines_letters() {
        // Those listed after the Transform effect combine the letters before it copies them, too.
        source.appearance.effects.extend(n.appearance.effects.iter().skip(t).filter(|e| !e.goes_on_art()).cloned());
    }
    // The Transform effects before `t` that were left out, by their index in `n`'s list too.
    let (mut piece, mut left) = match copied_raster_at(&source) {
        Some(at) => copied_raster_art(doc, &source, at, (apart, items), outlined, check.as_mut().map(|(b, c)| (*b, &mut **c)))?,
        None if needs_outline(&source) => {
            let (mut art, carry) = outlined(&source)?;
            if matches!(source.kind, NodeKind::SymbolInstance { .. }) && geometry_effects(&source).is_empty() {
                // The copying Transform effect reshapes what the symbol's members draw. The live members and
                // the others share one total of placed art.
                let _total = crate::group::PlacedTotal::enter();
                let evaluated = holds_evaluated_members(&art);
                sharing_generation(evaluated, || {
                    let marked = live_members_as_art((doc, doc), &source, &mut art, &outline_text, (&SymbolNodes::default(), &[], None));
                    crate::group::in_symbol_of(&source, || {
                        group_intertwines(doc, &mut art);
                        crate::group::members_as_drawn(doc, &mut art);
                    });
                    if marked {
                        unmark_strokes(&mut art);
                    }
                });
            }
            crate::marks::draw_type_paths(doc, &source, &mut art);
            art.name = None;
            (art.visible, art.locked) = (true, false);
            (art.opacity, art.blend, art.isolate, art.knockout_shape) = (1.0, Default::default(), false, false);
            art.extras_mut().mask = None;
            drop_attributes(&mut art);
            (art, carry)
        }
        None => {
            let mut art = one_piece(&source);
            let rows = has_copied_row_raster(&source);
            let fx = geometry_effects(&source);
            let flags = (apart, rows, ArtOf::object(&source));
            let carry = reshape_leaves_checked(&mut art, &fx, &source.appearance.effects, budget, flags, doc, check.as_mut().map(|(_, c)| &mut **c));
            if apart {
                hoist_copies(&mut art);
            }
            if items {
                // The effects from `t` on, applied below, reshape the pieces.
                let _outlined = OutlinedMembers::enter(n.appearance.effects.get(t..).unwrap_or_default());
                transform_items(&mut art, doc);
            }
            let mut ran = source.appearance.effects.clone();
            if carry.skipped() {
                carry.hide_skipped(&mut ran);
            }
            art.appearance.effects = crate::raster::on_art(&ran, n.id.0);
            (art, carry)
        }
    };
    // The Transform effects from `t` on measure the raster effects before them, listed or stored, as
    // the Transform effects that ran left them.
    let mut ran = n.appearance.effects.clone();
    left.hide_skipped(&mut ran);
    let marks = crate::marks::carried_marks(doc, &source, &mut piece).map(crate::marks::flagged_marks);
    piece.appearance.effects.retain(|e| !crate::is_adjustment(&e.id));
    // Each copy is the piece with its marks.
    let piece = crate::marks::with_marks(piece, marks);
    // Hidden filters as well: they draw with their copy once shown.
    let filters = source.appearance.effects.iter().any(|e| e.id == crate::SVG_FILTER).then(|| piece.clone());
    // The own raster effects of what a live object holds stay as they are in each copy, as those of a
    // group's members do ([`copied_container_art`]). Its copies carry no crop marks.
    let live = vectorcraft_doc::live::is_live(n).then(|| piece.clone());
    let mut art = Node::group(n.id, vec![Arc::new(piece)]);
    // Type's effects measure its letters. The copies are placed about the art without crop marks.
    let is_type = matches!(n.kind, NodeKind::Text(_));
    let measure = |art: &Node| {
        let art = &*crate::without_carried_marks(art);
        let letters = if is_type { letter_bounds(art, |letters| letters.geometric_bounds_in(doc)) } else { None };
        letters.or_else(|| crate::group::measured_bounds(doc, art))
    };
    let later: Vec<&Effect> = ran.iter().skip(t + 1).filter(|e| e.visible && is_geometry(&e.id)).collect();
    if let (Some(e), Some(bounds)) = (ran.get(t), measure(&art)) {
        // The raster effects of the copies then follow the Transform effects after `t`.
        let _later = crate::raster::LaterGroups::enter_listed(&later, n.id.0);
        let params = params_on(&ran, e, &art, n.id.0, measure);
        let (m, copies) = crate::distort::transform_map(bounds, &params, n.id.0);
        let options = crate::distort::TransformOptions::of(&params);
        // The raster effects follow the copies below; Scale Strokes & Effects scales the others.
        let mut scaling = copy_scaling(options);
        if live.is_none() {
            scaling.effects = options.strokes.then_some(scale_unfollowed as fn(&mut Effect, f64));
        }
        let max = budget.at_least(art_cost(&art));
        let room = copy_room(&art);
        let (_, wrapped) = copy_art(&mut art, m, copies, scaling, max, &room);
        if let Some((_, complete)) = check.as_mut()
            && art.children().map_or(0, Vec::len) <= copies
            && !vectorcraft_doc::live::copies_left_out()
        {
            **complete = false;
        }
        if wrapped && let Some(children) = art.children_mut() {
            let holds_objects = live.is_some() || matches!(n.kind, NodeKind::SymbolInstance { .. });
            copies_follow(children, m, (n.id, copying_splits(&source)), live.as_ref(), filters.as_ref().map(|piece| (piece, holds_objects)));
        }
    }
    let rows = has_copied_row_raster(n);
    // The copies made here and those of the Transform effects before `t` are groups in one another.
    let of = match ArtOf::object(n) {
        ArtOf::Members(_) => ArtOf::Members(copying_splits(n)),
        of => of,
    };
    let carry = reshape_leaves_checked(&mut art, &later, &ran, budget, (apart, rows, of), doc, check.map(|(_, c)| c));
    carry.hide_skipped(&mut ran);
    let outer = crate::raster::on_art(ran.get(t..).unwrap_or_default(), n.id.0);
    art.appearance.effects = with_adjustments(n.appearance.effects.get(..t).unwrap_or_default(), outer);
    left.push(carry);
    Some((art, left))
}

/// Make the raster effects in `copies`, which the copying Transform effect of the object with `id` made
/// of its piece by `m` ([`copied_raster_art`]), follow the map of each copy, and take each out of the
/// group [`copy_art`] puts it in. `earlier` is how many of the object's earlier Transform effects made
/// copies in the piece ([`copying_splits`]). With `live`, the piece of a live object, only the object's
/// own effects follow ([`follow_live_copy`]). `filters` is the piece when it has SVG filters, and whether
/// it is the art of other objects, as that of a live object or symbol instance is. Those objects can have
/// the id 0 as the object can, so its filters are then found by `earlier` ([`map_filters_of_copies`]).
/// Those of any other object, on its fills, strokes and type path too, are found by its id
/// ([`map_filters`]).
fn copies_follow(copies: &mut [Arc<Node>], m: Affine, (id, earlier): (NodeId, usize), live: Option<&Node>, filters: Option<(&Node, bool)>) {
    // The original is last, and each copy above it is mapped once more by `m`.
    let step = m.with_translation(craft_geom::Vec2::ZERO);
    let (mut a, mut xf) = (Affine::IDENTITY, Affine::IDENTITY);
    let none = HashSet::new();
    for (k, c) in copies.iter_mut().rev().enumerate() {
        if k > 0 {
            a *= step;
            xf *= m;
            if live.is_none() {
                follow_art(Arc::make_mut(c), a, Some(&none), None, 0);
            }
        }
        // Each copy is the piece in a group of its own: the piece takes its place.
        if let Some([one]) = c.children().map(Vec::as_slice) {
            *c = one.clone();
        }
        if k == 0 {
            continue;
        }
        if let Some(piece) = live {
            follow_live_copy(Arc::make_mut(c), piece, id, a, earlier);
        }
        match filters {
            Some((piece, true)) => map_filters_of_copies(Arc::make_mut(c), piece, xf, earlier),
            Some((piece, false)) => map_filters(Arc::make_mut(c), piece, (id, None), xf),
            None => {}
        }
    }
}

/// How many Transform effects of `n` split its effects so that their copies carry the raster effects and
/// Crop Marks listed before them ([`copied_raster_at`]): `n` with the effects before the last of
/// those splits again at the one before it. The art of [`copied_raster_art`] is that many groups of
/// copies, one inside another. Counted in one pass: when the last one splits them, so does each
/// earlier one that makes copies and has a raster effect that paints or Crop Marks before it, or a
/// fill or stroke with raster effects that follow it.
fn copying_splits(n: &Node) -> usize {
    let Some(last) = copied_raster_at(n) else { return 0 };
    let rows = has_followed_rows(n);
    let before = n.appearance.effects.iter().take(last);
    let painted = before.skip_while(|e| !(rows || crate::raster::paints_on_copies(e) || crate::marks::draws_marks(e)));
    1 + painted.filter(|e| makes_copies(e)).count()
}

/// Is `e` a visible Transform effect that makes copies?
fn makes_copies(e: &Effect) -> bool {
    e.visible && e.id == "distort.transform" && crate::distort::transform_map(Rect::ZERO, &merged_params(&e.id, &e.params), 0).1 > 0
}

/// Give `copy`, which the copying Transform effect of a live object with `id` made from `original`,
/// the own effects of `original`, its raster effects made to follow `a`
/// ([`crate::raster::follow_contents`]), and the same to the copies that `earlier` such effects made
/// inside it ([`copying_splits`]), one level for each. What the live object holds keeps its effects as
/// the copy has them.
fn follow_live_copy(copy: &mut Node, original: &Node, id: NodeId, a: Affine, earlier: usize) {
    copy.appearance.effects = original.appearance.effects.clone();
    crate::raster::follow_contents(&mut copy.appearance.effects, a, Affine::IDENTITY, id.0);
    let Some(inner) = earlier.checked_sub(1) else { return };
    let (Some(ch), Some(was)) = (copy.children_mut(), original.children()) else { return };
    for (c, w) in ch.iter_mut().zip(was) {
        follow_live_copy(Arc::make_mut(c), w, id, a, inner);
    }
}

/// Map the user spaces of the SVG filters that `copy` has as its own effects by `xf`, from their values
/// on `original`, the piece that a copying Transform effect made `copy` of ([`map_own_filters`]), and
/// those of the copies that `earlier` such effects made inside it ([`copying_splits`]), one level for
/// each, beside their crop marks or without any. What the object holds keeps its filters as the copy has
/// them.
fn map_filters_of_copies(copy: &mut Node, original: &Node, xf: Affine, earlier: usize) {
    map_own_filters(copy, original, xf);
    let marked = crate::marks::copy_in_marks(original).is_some();
    let levels = if marked { Some(earlier) } else { earlier.checked_sub(1) };
    let Some(inner) = levels else { return };
    let (Some(ch), Some(was)) = (copy.children_mut(), original.children()) else { return };
    // The marks are above the copy.
    let copies = if marked { 1 } else { was.len() };
    for (c, w) in ch.iter_mut().zip(was).take(copies) {
        map_filters_of_copies(Arc::make_mut(c), w, xf, inner);
    }
}

/// The effects of `n` that paint around its whole art: all of its own, or from the Transform effect
/// on for a path, compound path, type, image, symbol instance or live object whose copies each carry
/// the raster effects and Crop Marks listed before it ([`copied_raster_at`]) and for a group or layer
/// whose copies do ([`copied_container_raster_at`]). They can be all of its own in those cases too,
/// when only a fill or stroke has raster effects before the copies: [`copies_carry_raster`] tells.
pub fn outer_effects(n: &Node) -> &[Effect] {
    match copied_raster_at(n).or_else(|| copied_container_raster_at(n)) {
        Some(t) => n.appearance.effects.get(t..).unwrap_or_default(),
        None => &n.appearance.effects,
    }
}

/// [`outer_effects`] of `n`, a group or layer, as they are drawn around its art
/// ([`drawn_outer_effects`]). The art is made only when a Transform effect after the copies moves a
/// raster effect.
pub fn container_outer_effects<'a>(doc: Option<&Document>, n: &'a Node) -> Cow<'a, [Effect]> {
    let outer = outer_effects(n);
    let moved = outer.len() < n.appearance.effects.len()
        && outer.iter().skip(1).any(|e| e.visible && e.id == "distort.transform")
        && !crate::raster_effects(outer).is_empty();
    match if moved { crate::evaluate_container(doc, n) } else { None } {
        Some(art) => drawn_outer_effects(n, &art),
        None => Cow::Borrowed(outer),
    }
}

/// [`outer_effects`] of `n` as they are drawn around `art`, the art its effects make: with a
/// Transform effect left out past the budget, the raster effects as `art` carries them
/// ([`crate::Carry::hide_skipped`]), in the colors of `n`'s own and without its Pathfinder effects.
pub fn drawn_outer_effects<'a>(n: &'a Node, art: &Node) -> Cow<'a, [Effect]> {
    let own = outer_effects(n);
    let moves = |e: &Effect| e.visible && e.id == "distort.transform";
    if !own.iter().any(moves) || crate::has_revolve(n) || crate::has_solid(n) || art.appearance.effects.iter().any(|e| is_geometry(&e.id)) {
        return Cow::Borrowed(own);
    }
    // Pathfinder effects and color adjustments paint nothing around the art, which carries some or
    // none of the first and also the adjustments listed before its copies ([`with_adjustments`]).
    let around = |mut list: Vec<Effect>| {
        list.retain(|e| !crate::is_pathfinder(&e.id) && !crate::is_adjustment(&e.id));
        list
    };
    let followed = around(crate::raster::without_geometry(own, n.id.0));
    let carried = around(art.appearance.effects.clone());
    let same = |(a, b): (&Effect, &Effect)| a.id == b.id && a.visible == b.visible;
    if followed.len() != carried.len() || followed == carried || !followed.iter().zip(&carried).all(same) {
        return Cow::Borrowed(own);
    }
    let mut out = carried;
    for (e, was) in out.iter_mut().zip(&followed) {
        let (Some(params), Some(was)) = (e.params.as_object_mut(), was.params.as_object()) else { continue };
        for (key, value) in was.iter().filter(|(key, _)| key.to_ascii_lowercase().contains("color")) {
            params.insert(key.clone(), value.clone());
        }
    }
    Cow::Owned(out)
}

/// A group with `n`'s id holding `n` without its lock, transparency, opacity mask, attributes and
/// effects: the one piece that `n`'s own geometry effects reshape. Its fills that paint only some of its
/// subpaths keep those ([`crate::geometry::start_parts`]) until [`split_parts`]. The art made of it takes
/// `n`'s lock ([`dressed`]), so its copies are unlocked, and its attributes ([`with_attributes`]).
/// [`is_piece_of`] finds the piece in it.
fn one_piece(n: &Node) -> Node {
    let mut one = n.clone();
    drop_attributes(&mut one);
    one.locked = false;
    one.opacity = 1.0;
    one.blend = Default::default();
    one.isolate = false;
    one.extras_mut().mask = None;
    one.appearance.effects.clear();
    crate::geometry::start_parts(&mut one);
    flag_piece(&mut one);
    Node::group(n.id, vec![Arc::new(one)])
}

/// Flag `piece`, a member of the group that holds the art of one object, when the object has the id 0
/// ([`vectorcraft_doc::NodeExtras::clip_apart`]), for [`is_piece_of`].
fn flag_piece(piece: &mut Node) {
    if piece.id == NodeId(0) {
        piece.extras_mut().clip_apart = true;
    }
}

/// [`flag_piece`] for each member of `group`, which holds the art of one object.
pub(crate) fn flag_pieces(group: &mut Node) {
    if group.id == NodeId(0) {
        group.children_mut().into_iter().flatten().for_each(|piece| flag_piece(Arc::make_mut(piece)));
    }
}

/// Is `c`, a member of `group`, a piece of the one object that `group` holds the art of, such as an image
/// in a [`placed_image_group`]? A piece has the id of the object, and so has `group`. The members of a
/// group with the id 0 can have that id too, so there a flag tells the piece.
pub fn is_piece_of(group: &Node, c: &Node) -> bool {
    c.id == group.id && (c.id != NodeId(0) || c.extras().clip_apart)
}

/// Every path under `art` with a fill that keeps the subpaths it paints ([`one_piece`]), as a group of
/// a path for each such fill, with the fill's own geometry effects applied, and one for each run of the
/// other fills and strokes between them. A path whose subpaths still tell what its fills paint stays
/// one path, and so does one whose pieces would take the art past [`Budget::EFFECTS`]: its fills keep
/// their subpaths, which drawing goes by.
fn split_parts(art: &mut Node, doc: Option<&Document>) {
    split_parts_within(art, doc, Budget::EFFECTS);
}

/// [`split_parts`] within `budget`, or what `art` costs already where that is more.
pub(crate) fn split_parts_within(art: &mut Node, doc: Option<&Document>, budget: Budget) {
    let mut held = false;
    art.walk(&mut |n| held |= n.appearance.items.iter().any(crate::geometry::paints_part));
    if !held {
        return;
    }
    let mut used = art_cost(art);
    let max = budget.at_least(used);
    for_each_leaf(art, &mut |leaf| {
        if !leaf.appearance.items.iter().any(crate::geometry::paints_part) {
            return;
        }
        if !crate::geometry::needs_parts(&leaf.appearance.items) {
            crate::geometry::forget_parts(&mut leaf.appearance.items);
            return;
        }
        let Some((path, rule)) = leaf_geometry(leaf).filter(|_| !matches!(leaf.kind, NodeKind::Path { clipping: true, .. })) else { return };
        if !vectorcraft_doc::live::reserve_placement_work(|| {
            leaf.appearance.items.len().saturating_mul(1usize.saturating_add(compound_members(&path))).saturating_add(1)
        }) {
            return;
        }
        // What the pieces cost together, in place of the leaf's own path.
        let cost = Budget::of(&path);
        let others = used.minus(cost);
        let mut made = Budget { anchors: 0, lines: 0 };
        let mut fits = |piece: Budget| {
            made = made.plus(piece);
            max.fits(others.plus(made))
        };
        let original = leaf.clone();
        // The object's effects are in the leaf's path already.
        let ctx = GeomContext { source: None, doc, ..GeomContext::of(&original) };
        let piece = |items: Vec<AppearanceItem>| plain_piece(&original, items);
        let paints = |id: &str| original.appearance.items.iter().any(|i| i.effects().first().is_some_and(|e| e.id == id));
        let mut pieces: Vec<Arc<Node>> = vec![];
        let mut plain: Vec<AppearanceItem> = vec![];
        // A run of rows that draw nothing makes no path of its own.
        let draws = |i: &AppearanceItem| crate::group::makes_piece(i) || (crate::draws_effects(&original, i) && !i.effects().is_empty());
        let whole = original.appearance.items.iter().any(|i| !crate::geometry::paints_part(i) && draws(i));
        if !whole && !(paints(open_fills::OPEN_PARTS) && paints(open_fills::CLOSED_PARTS)) {
            // The later effects of the art around it measure the whole path.
            if !fits(cost) {
                return;
            }
            pieces.push(Arc::new(piece(vec![])));
        }
        for item in &original.appearance.items {
            if !crate::geometry::paints_part(item) {
                plain.push(item.clone());
                continue;
            }
            let plain = std::mem::take(&mut plain);
            if plain.iter().any(draws) {
                if !fits(cost) {
                    return;
                }
                pieces.push(Arc::new(piece(plain)));
            }
            let (part, item) = crate::bake::apply_item(item, item, &path, &ctx);
            if part.is_empty() {
                continue;
            }
            if !fits(Budget::of(&part)) {
                return;
            }
            let mut items = [item];
            crate::bake::clear_item_effects(&mut items[0], ctx.seed);
            crate::geometry::forget_parts(&mut items);
            let mut p = piece(items.into());
            set_geometry(&mut p, part, rule);
            pieces.push(Arc::new(p));
        }
        if plain.iter().any(draws) {
            if !fits(cost) {
                return;
            }
            pieces.push(Arc::new(piece(plain)));
        }
        used = others.plus(made);
        leaf.appearance.items.clear();
        leaf.appearance.contents_index = None;
        leaf.knockout = vectorcraft_doc::Knockout::Off;
        leaf.kind = NodeKind::Group { children: pieces, clip: false };
    });
}

/// `leaf`, a path or compound path, painted by `items` alone, without its transparency, opacity mask
/// and object effects.
fn plain_piece(leaf: &Node, items: Vec<AppearanceItem>) -> Node {
    let mut p = leaf.clone();
    keep_source(&mut p, None, paints_a_fill(&leaf.appearance.items) && !paints_a_fill(&items));
    p.appearance.items = items;
    p.appearance.effects.clear();
    p.appearance.contents_index = None;
    p.opacity = 1.0;
    p.blend = Default::default();
    p.isolate = false;
    p.knockout = Default::default();
    p.extras_mut().mask = None;
    p
}

/// Does `frame`, the frame or path of type ([`Node::type_path_shape`]), draw anything: with a fill or
/// stroke that does, an effect that paints without them, or Crop Marks? A blur on a frame without
/// them draws nothing.
pub fn type_path_draws(frame: &Node) -> bool {
    paints_type_frame(&frame.appearance) || crate::has_crop_marks(frame) || has_painted_effects(frame)
}

/// Does a Rasterize effect of `n` make one image of copies that each carry the raster effects listed
/// before their Transform effect ([`copied_raster_at`])? The Transform effects after it then move that
/// image ([`crate::rasterize_stage`]).
pub fn images_copies(n: &Node) -> bool {
    copied_raster_at(n).is_some_and(|t| n.appearance.effects.iter().skip(t + 1).any(|e| e.visible && e.id == crate::RASTERIZE))
}

/// Is `stage`, a path or compound path without the Transform effects that place its Rasterize image
/// ([`crate::staged`]), drawn through art of separate objects ([`has_transform_art`]) that the image is
/// made of as a whole? Not where no image of it is placed ([`places_no_image`]).
pub fn images_transform_art(stage: &Node) -> bool {
    matches!(stage.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && stage.projection().is_none()
        && has_transform_art(stage)
        && !places_no_image(stage)
}

/// Is `n` drawn through art other than its own shape, so that no image of it is placed: with a 3D
/// effect, Crop Marks, Vector Halftone, a color adjustment, a live-effect plug-in that paints what it
/// returns, or copies that each carry the raster effects listed before them ([`copied_raster_at`])
/// and that no Rasterize effect makes one image of ([`images_copies`])?
/// Type is too when its painted frame has effects, a brush or more than one fill or stroke: export and
/// Expand Appearance take it apart into a group of the frame and the characters
/// ([`Node::separate_type_path`]). A symbol instance is too when its active fill or stroke has a
/// Rasterize effect ([`has_instance_row_raster`]).
pub(crate) fn places_no_image(n: &Node) -> bool {
    let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
    let rasterizes = |fx: &[Effect]| fx.iter().any(|e| e.visible && e.id == crate::RASTERIZE);
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let apart = |frame: Node| (!frame.appearance.is_basic() || frame.appearance.items.iter().any(brushed)) && type_path_draws(&frame);
    (instance && (active_fill(n).is_some_and(|f| rasterizes(&f.effects)) || active_stroke(n).is_some_and(|s| rasterizes(&s.effects))))
        || n.type_path_shape().is_some_and(apart)
        || crate::has_solid(n)
        || crate::has_revolve(n)
        || crate::has_crop_marks(n)
        || crate::has_vector_bevel(n)
        || crate::addons::halftone::has_halftone(n)
        || crate::has_adjustment(n)
        || has_painted_effects(n)
        || (places_art_images(n) && painting_plugin_draws(n))
        || (copied_raster_at(n).is_some() && !images_copies(n))
}

/// Is `n` type, an image, a symbol instance or a group of the reshaped art of one
/// ([`is_placed_art`]), whose Rasterize image is made of its art ([`crate::rasterize_stage`]) instead
/// of a path?
pub fn places_art_images(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Text(_) | NodeKind::Image(_) | NodeKind::SymbolInstance { .. }) || is_placed_art(n)
}

/// Is `n` a group of art that Transform effects place the image of
/// ([`vectorcraft_doc::ImageMarks::placed_art`])?
fn is_placed_art(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. }) && n.extras().image_marks.as_ref().is_some_and(|marks| marks.placed_art)
}

/// How many objects in the art of nested symbol instances [`MeasuredPaths`] takes the paths of. The
/// instances past it count by their boxes.
const MEASURED_SYMBOL_OBJECTS: usize = 4_096;

/// How many anchors those paths can have together.
const MEASURED_SYMBOL_ANCHORS: usize = 200_000;

/// The anchors of the paths in `art`.
fn anchors_in(art: &Node) -> usize {
    let mut anchors = 0usize;
    art.walk(&mut |n| {
        if let NodeKind::Path { path, .. } = &n.kind {
            anchors = anchors.saturating_add(path.anchor_count());
        }
    });
    anchors
}

/// Paths with the box of art, as it is and turned ([`Self::push`]).
struct MeasuredPaths<'a, 'd> {
    /// The document, when the art is measured with one.
    doc: Option<&'d Document>,
    /// The symbols of `doc`, when the art shows an instance.
    symbols: Option<&'a SymbolBoxes<'d>>,
    /// How many more objects in the art of nested instances their paths can be taken of.
    room: usize,
    /// How many more anchors those paths can have.
    anchors: usize,
    out: PathData,
}

impl MeasuredPaths<'_, '_> {
    /// The paths of `art`, the art of type, of an image or of a symbol instance in `doc`.
    fn of(doc: Option<&Document>, art: &Node) -> PathData {
        let symbols = doc.and_then(|doc| doc.symbol_boxes_for(art));
        let (room, anchors) = (MEASURED_SYMBOL_OBJECTS, MEASURED_SYMBOL_ANCHORS);
        let mut paths = MeasuredPaths { doc, symbols: symbols.as_deref(), room, anchors, out: PathData::default() };
        paths.push(art);
        paths.out
    }

    /// Add those of `n`: its paths, the clipping path of a clip group, the paths of the art that a
    /// nested symbol instance shows, and the frame or the box of any other object.
    fn push(&mut self, n: &Node) {
        let paths = match &n.kind {
            NodeKind::Group { clip: false, .. } if n.clip_paint_bounds().is_none() && painted_clip_inner(n).is_none() => {
                return n.editing_children().iter().for_each(|c| self.push(c));
            }
            NodeKind::Group { clip: true, .. } if n.clipping_path().is_some_and(|c| leaf_geometry(c).is_some()) => {
                n.clipping_path().and_then(|c| leaf_geometry(c)).map(|(path, _)| path)
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => leaf_geometry(n).map(|(path, _)| path),
            NodeKind::Image(_) => n.image_frame().map(|frame| PathData::from_bezpath(&frame)),
            NodeKind::SymbolInstance { .. } => {
                if let Some(art) = self.nested_art(n) {
                    return self.push(&art);
                }
                self.symbols.map_or_else(|| n.geometric_bounds(), |symbols| n.geometric_bounds_with(symbols)).map(shapes::rectangle)
            }
            _ => clip_bounds(self.doc, n).map(shapes::rectangle),
        };
        self.out.subpaths.extend(paths.into_iter().flat_map(|path| path.subpaths));
    }

    /// The art that instance `n` shows, where it places it, without the hidden objects in it. The effects
    /// of the objects in it do not count, as in the box of `n` ([`Node::geometric_bounds_with`]). `None`
    /// for an instance in perspective, when `n` is measured without its art
    /// ([`SymbolBoxes::art_bounds`]), and for one that does not fit in [`Self::room`] and
    /// [`Self::anchors`] and all those after it.
    fn nested_art(&mut self, n: &Node) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let symbols = self.symbols.filter(|_| n.projection().is_none())?;
        symbols.art_bounds(symbol)?;
        let source = &symbols.symbol(symbol)?.art;
        // The room stays taken when the art does not fit.
        let room = std::mem::take(&mut self.room);
        if room == 0 {
            return None;
        }
        let objects = source.count();
        let left = room.checked_sub(objects)?;
        if anchors_in(source) > self.anchors {
            return None;
        }
        let art = vectorcraft_doc::symbol_overrides::dynamic_art(source, n);
        let shown = vectorcraft_doc::without_hidden_members(&art, false).filter(|shown| shown.geometric_bounds().is_some());
        let fits = |pieces: u64| usize::try_from(pieces).is_ok_and(|pieces| pieces <= room);
        let placed = symbols.document().place_symbol_art_reserving(symbol, shown.as_ref().unwrap_or(&art), *xf, fits)?;
        self.anchors = self.anchors.checked_sub(anchors_in(&placed))?;
        self.room = left.saturating_sub(placed.count().saturating_sub(objects));
        Some(placed)
    }
}

/// What the effects `fx` make of the art of `n`, type, an image or a symbol instance, as one path with
/// the box that the next effect takes its reference point from ([`reshape_leaves_checked`]): type by its
/// letters and its painted frame, without its inline graphics when it has either, an image by its frame,
/// and an instance by `symbol_art`, its symbol's art as it shows it, where it places it, with the
/// symbol instances in it measured by their own art in `doc` ([`MeasuredPaths`]). The effects of
/// the fills and strokes of `n` leave that box as it is. With the [`crate::Carry`] of that pass.
fn measured_art(doc: Option<&Document>, n: &Node, symbol_art: Option<&Node>, fx: &[Effect]) -> (PathData, crate::Carry) {
    let mut one = n.clone();
    one.appearance.effects = fx.to_vec();
    // Without geometry effects in `fx`, the art of an instance is not evaluated: the members of the
    // symbol's art still take their own, before the effects of the instance's fill and stroke.
    let undrawn = matches!(n.kind, NodeKind::SymbolInstance { .. }) && geometry_effects(&one).is_empty();
    if undrawn {
        one.appearance.items.iter_mut().for_each(|item| item.effects_mut().clear());
    }
    if n.combines_letters() && !one.combines_letters() {
        one.appearance.effects.extend(n.appearance.effects.iter().filter(|e| !e.goes_on_art()).cloned());
    }
    let within: (&SymbolNodes, &[String], Option<ReserveArtwork<'_>>) = (&SymbolNodes::default(), &[], None);
    let flags = (false, false, None, OutlinePaint::Standard);
    let Some((mut art, carry)) = as_art_carrying(doc, doc, &one, symbol_art, &outline_text, within, flags) else {
        return Default::default();
    };
    if undrawn {
        crate::group::instance_members_as_drawn(doc, n, &mut art);
    }
    let paths = |art: &Node| MeasuredPaths::of(doc, art);
    let letters = if matches!(n.kind, NodeKind::Text(_)) { letters_of(&art) } else { None };
    let letters = letters.map(|letters| paths(&letters)).filter(|path| path.bounds().is_some());
    (letters.unwrap_or_else(|| paths(&art)), carry)
}

/// The places that the Transform effects at `at` of `n`, one of the objects [`places_art_images`] finds,
/// put its Rasterize image in ([`crate::stage_maps`]). `stage` is `n` with those effects hidden
/// ([`crate::staged`]). `None` for any other object, for one in perspective or drawn through other art
/// ([`places_no_image`]), when its art is empty, and for an instance when `doc` does not have its symbol.
pub fn art_stage_maps(doc: Option<&Document>, stage: &Node, n: &Node, at: &[usize]) -> Option<Vec<Affine>> {
    art_stage_maps_within(doc, stage, n, at, usize::MAX, crate::note_incomplete_effect)
}

/// [`art_stage_maps`], or `None` when it would give more than `most` maps
/// ([`crate::raster::stage_maps_within`]). `omitted` reports copies left out of these maps.
pub(crate) fn art_stage_maps_within(
    doc: Option<&Document>,
    stage: &Node,
    n: &Node,
    at: &[usize],
    most: usize,
    omitted: impl FnMut(),
) -> Option<Vec<Affine>> {
    if !places_art_images(stage) || stage.projection().is_some() || places_no_image(stage) {
        return None;
    }
    if is_placed_art(stage) {
        let path = MeasuredPaths::of(doc, stage);
        let ctx = GeomContext { doc, ..GeomContext::of(stage) };
        let geometry = |fx: &[Effect]| crate::apply_geometry_carrying(fx, &path, path.bounds().unwrap_or_default(), &ctx);
        return crate::raster::stage_maps_within_reporting(n, at, &geometry, most, omitted);
    }
    let shown = match &stage.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            let source = &doc?.symbols.iter().find(|s| s.name == *symbol)?.art;
            Some(vectorcraft_doc::symbol_overrides::instance_art(source, stage))
        }
        _ => None,
    };
    crate::raster::stage_maps_within_reporting(n, at, &|fx| measured_art(doc, stage, shown.as_ref(), fx), most, omitted)
}

/// The group that draws `n`, a path, compound path, type, image or symbol instance, with images that
/// Transform effects place: a group with `n`'s id, name, transparency and opacity mask, whose effects
/// are raster effects that paint around its members. Each image keeps its pixel grid in each place the Transform effects
/// put it ([`crate::rasterize_stage`]). There are three:
///
/// - for an object whose own effects list a Rasterize effect, Transform effects that move its image and
///   then raster effects only ([`own_image_group`]), the one member is `n` with the effects before those
///   last raster effects;
/// - for a path or compound path in an image that its own Transform effects place, whose Rasterize effect
///   makes that image of copies that are objects of their own ([`copies_in_image_end`]), the one member is
///   `n` with the effects that make the copies, and no image is placed in the group;
/// - for a path or compound path with a fill or stroke whose own effects list a Rasterize effect, and
///   Transform effects after it in that list or in the object's ([`item_image_group`]), each such fill
///   or stroke is a member of its own. It is `None` while Transform effects of the object place the
///   image of the object's own Rasterize effect: that image is made of what the object draws without
///   them ([`crate::staged`]), which has this group.
///
/// `None` for any other object, for one in perspective, and for one drawn through other art: with a 3D
/// effect, Crop Marks, Vector Halftone, a color adjustment, a live-effect plug-in that paints what it
/// returns, or copies that each carry the raster effects listed before them ([`copied_raster_at`])
/// without a Rasterize effect that makes one image of them ([`images_copies`]), and for a symbol
/// instance whose active fill or stroke has a Rasterize effect.
pub fn placed_image_group(n: &Node) -> Option<Node> {
    own_image_group(n).or_else(|| {
        let own = || crate::rasterize_stage(n).is_some();
        if has_item_image(n) && !own() { item_image_group(n) } else { None }
    })
}

/// Is the [`placed_image_group`] of `n` its [`item_image_group`]?
pub fn places_item_images(n: &Node) -> bool {
    has_item_image(n) && own_image_group(n).is_none() && crate::rasterize_stage(n).is_none() && item_image_group(n).is_some()
}

/// Does the Transform effect of a fill or stroke of `n` that draws, or one of `n` itself, follow a
/// Rasterize effect of that fill or stroke? Checked before anything is made: this runs for every object
/// with effects drawn.
pub(crate) fn has_item_image(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| images_item(n, i))
}

/// Do the effects of a fill or stroke cut what it draws to the outline of what it paints: Feather,
/// Inner Glow, and Rasterize with Create Clipping Mask? On an object they cut to the outline of its path,
/// which is also what a fill paints but not what a stroke does ([`cuts_to_stroke`]).
fn clips_to_paint(effects: &[Effect]) -> bool {
    crate::raster_effects(effects).iter().any(|fx| match fx {
        RasterFx::Feather { .. } | RasterFx::InnerGlow { .. } => true,
        RasterFx::Rasterize(r) => r.clipping_mask,
        _ => false,
    })
}

/// Are the raster effects of path or compound path `n` those of its one stroke, which cut to the outline
/// of what the stroke paints ([`ImageMarks::cuts_to_stroke`])? Only a member of [`item_image_group`] and
/// what [`crate::staged`] makes of it are marked so.
pub fn cuts_to_stroke(n: &Node) -> bool {
    n.extras().image_marks.as_ref().is_some_and(|marks| marks.cuts_to_stroke)
}

/// Does an effect in `effects`, those of a stroke of the object `seed` names, cut to the outline of what
/// the stroke paints ([`clips_to_paint`]) after a Transform effect that moves the image of an earlier
/// Rasterize effect? Such an effect cuts the images that Transform effect places, which are outlined by
/// the path.
fn cuts_placed_image(effects: &[Effect], seed: u64) -> bool {
    crate::raster::first_image_move(effects, seed).is_some_and(|i| clips_to_paint(&effects[i..]))
}

/// See [`has_item_image`]. A stroke with an effect that cuts images already placed to the outline of what
/// it paints ([`cuts_placed_image`]) has none.
fn images_item(n: &Node, item: &AppearanceItem) -> bool {
    let own = &n.appearance.effects;
    let mut from = item.effects().iter().skip_while(|e| !(e.visible && e.id == crate::RASTERIZE));
    let moves = crate::raster::moves_image;
    if from.next().is_none() || !crate::draws(item) || n.extras().image_marks.as_ref().is_some_and(|marks| marks.items_stay) {
        return false;
    }
    if !item.is_fill() && cuts_placed_image(item.effects(), n.id.0) {
        return false;
    }
    let art = crate::raster::moves_art(n);
    if !from.any(moves) && !own.iter().enumerate().any(|(i, e)| moves(e) && art.binary_search(&i).is_err()) {
        return false;
    }
    // The object's Transform effects before another of its geometry effects apply before the image is
    // made ([`ItemPieces::before`]).
    let end = own.iter().rposition(|e| e.visible && is_geometry(&e.id) && e.id != "distort.transform").map_or(0, |last| last + 1);
    let mut list = item.effects().to_vec();
    let mut moves_art = vec![];
    for (i, e) in own.iter().enumerate().skip(end).filter(|(_, e)| moves(e)) {
        if art.binary_search(&i).is_ok() {
            moves_art.push(list.len());
        }
        list.push(e.clone());
    }
    crate::raster::image_draws(&list, &moves_art, n.id.0).is_some()
}

/// Does `item`, a fill or stroke of path or compound path `n`, draw anything? One that paints does, and
/// so can the raster effects of a stroke of no weight ([`crate::draws_effects`]).
fn draws_item(n: &Node, item: &AppearanceItem) -> bool {
    crate::paints(item) || (crate::draws_effects(n, item) && !crate::raster_effects(item.effects()).is_empty())
}

/// For path or compound path `n` with a fill or stroke whose own effects list a Rasterize effect with
/// Transform effects after it, in that list or among `n`'s own: the group of [`placed_image_group`],
/// whichever effects of its own `n` has. In paint order, each such fill or stroke is a path of its own
/// whose effects are `n`'s geometry effects, then those of the fill or stroke, and then the Transform
/// effects at the end of `n`'s, which keep the reference points they have on `n`
/// ([`fixed_transforms`]). The other fills and strokes stay together on paths between them, with their
/// own effects and `n`'s geometry effects. `n`'s raster effects are the group's.
///
/// `None` when no image of a fill or stroke moves, within the limits on the images one object draws
/// ([`crate::raster::ImageRoom`]) and on the anchors its geometry effects make ([`Budget::EFFECTS`]); a
/// fill or stroke past them stays with the others, and so does a stroke with an effect that cuts placed
/// images to its outline ([`cuts_placed_image`]). Also `None` for an object in perspective or drawn
/// through other art ([`places_no_image`]), and where the pieces would draw something else than the
/// object: with a plug-in effect, which is told every fill and stroke of the object, with Outline Stroke
/// on the object or on a fill, which takes the object's stroke, with a Warp or Twist on the object that
/// measures its strokes, and with several fills and strokes that
/// the object's own Transform effect copies, which each copy paints together.
pub fn item_image_group(n: &Node) -> Option<Node> {
    let (around, pieces) = item_image_pieces(n)?;
    let mut group = Node::group(n.id, pieces.finish()?);
    flag_pieces(&mut group);
    group.appearance.effects = around;
    Some(with_attributes(dressed_keeping_effects(group, n), n))
}

/// The images that the Transform effects of `n`, or of its fills and strokes, place of single fills and
/// strokes: the members of its [`item_image_group`] that are images, each with the index of its fill or
/// stroke. Empty when the canvas does not draw `n` with that group ([`places_item_images`]).
pub(crate) fn item_images(n: &Node) -> Vec<(usize, Arc<Node>)> {
    if !places_item_images(n) {
        return vec![];
    }
    let Some((_, pieces)) = item_image_pieces(n) else { return vec![] };
    let images = pieces.images.iter().filter_map(|(at, member)| Some((*at, pieces.made.get(*member)?.clone())));
    images.collect()
}

/// The raster effects of `n` around the members of its [`item_image_group`], and those members.
fn item_image_pieces(n: &Node) -> Option<(Vec<Effect>, ItemPieces<'_>)> {
    let leaf = matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. });
    if !leaf || !has_item_image(n) || n.projection().is_some() || places_no_image(n) || crate::has_plugin_effect(n) {
        return None;
    }
    // Each copy carries the raster effects before it, which a member for each fill and stroke has not.
    if copied_raster_at(n).is_some() {
        return None;
    }
    let items = &n.appearance.items;
    let own = &n.appearance.effects;
    let leaves_stroke_out = items.len() > 1 && items.iter().any(|i| !i.is_fill());
    if outlines_stroke(own)
        || (leaves_stroke_out && keeps_strokes(own))
        || items.iter().any(|i| i.is_fill() && crate::paints(i) && outlines_stroke(i.effects()))
        || (geometry_makes_copies(own) && items.iter().filter(|i| draws_item(n, i)).count() > 1)
    {
        return None;
    }
    let around: Vec<Effect> = crate::raster::without_geometry(own, n.id.0).into_iter().filter(|e| e.visible && crate::is_raster(&e.id)).collect();
    let (path, _) = leaf_geometry(n)?;
    let mut pieces = ItemPieces::of(n, &path, around.len())?;
    for (at, item) in items.iter().enumerate() {
        pieces.add(at, item);
    }
    Some((around, pieces))
}

/// The members of an [`item_image_group`], made one fill or stroke at a time.
struct ItemPieces<'a> {
    n: &'a Node,
    /// The visible geometry effects of `n`.
    geometry: Vec<Effect>,
    /// Those of them before the Transform effects at their end, and those Transform effects with the
    /// reference points they have on `n`.
    before: Vec<Effect>,
    after: Vec<Effect>,
    /// The indices in `after` of those that move the art a later image is made of
    /// ([`crate::raster::moves_art`]).
    after_moves_art: Vec<usize>,
    /// What one more path of `n`'s geometry costs, and what is left for them.
    cost: Budget,
    budget: Budget,
    room: crate::raster::ImageRoom,
    /// The fills and strokes since the last member that is an image.
    plain: Vec<AppearanceItem>,
    /// Whether one of those has an image that would move but for the limits.
    refused: bool,
    made: Vec<Arc<Node>>,
    /// The index of each fill or stroke that is an image, and that of its member in `made`.
    images: Vec<(usize, usize)>,
}

impl<'a> ItemPieces<'a> {
    /// No members yet for `n`, whose geometry is `path`, in a group with `paints` raster effects.
    fn of(n: &'a Node, path: &PathData, paints: usize) -> Option<Self> {
        let own = &n.appearance.effects;
        let mut geometry = own.clone();
        crate::raster::pin_list(&mut geometry);
        let art = crate::raster::moves_art(n);
        let kept = geometry.into_iter().enumerate().filter(|(_, e)| e.visible && is_geometry(&e.id));
        let (geometry, moves_art): (Vec<Effect>, Vec<bool>) = kept.map(|(i, e)| (e, art.binary_search(&i).is_ok())).unzip();
        let end = geometry.iter().rposition(|e| e.id != "distort.transform").map_or(0, |last| last + 1);
        let after_moves_art = moves_art.iter().skip(end).enumerate().filter(|(_, moves)| **moves).map(|(i, _)| i).collect();
        let (before, after) = geometry.split_at(end);
        let (after, made) = fixed_transforms(n, path, before, after)?;
        let (before, cost) = (before.to_vec(), Budget::of(&made));
        let budget = Budget::EFFECTS.at_least(cost.plus(cost));
        let room = crate::raster::ImageRoom::of(n, paints);
        let (plain, made, images) = (vec![], vec![], vec![]);
        Some(Self { n, geometry, before, after, after_moves_art, cost, budget, room, plain, refused: false, made, images })
    }

    /// A path of `n`'s geometry painted by `items` alone, with the effects `effects` and without `n`'s
    /// name, visibility, lock, transparency, opacity mask and attributes, which the group has.
    fn piece(&self, items: Vec<AppearanceItem>, effects: Vec<Effect>) -> Node {
        let mut p = self.n.clone();
        drop_attributes(&mut p);
        keep_source(&mut p, None, paints_a_fill(&self.n.appearance.items) && !paints_a_fill(&items));
        p.appearance.items = items;
        p.appearance.effects = effects;
        p.appearance.contents_index = None;
        (p.name, p.visible, p.locked) = (None, true, false);
        (p.opacity, p.blend, p.isolate) = (1.0, Default::default(), false);
        p.knockout = Default::default();
        p.extras_mut().mask = None;
        p
    }

    /// Add `item`, the fill or stroke at index `at` of `n`, above those added before.
    fn add(&mut self, at: usize, item: &AppearanceItem) {
        // The image is one more path, and so are the fills and strokes below it.
        let two = self.cost.plus(self.cost);
        if !images_item(self.n, item) {
            self.plain.push(item.clone());
        } else if self.budget.fits(two)
            && let Some(image) = self.image_of(item)
        {
            self.budget = self.budget.minus(two);
            self.flush();
            self.images.push((at, self.made.len()));
            self.made.push(Arc::new(image));
        } else {
            // The member that it goes into is drawn without a group of its own.
            self.plain.push(item.clone());
            self.refused = true;
        }
    }

    /// `item` as a path of its own whose image its effects and `n`'s place. Its raster effects follow the
    /// Transform effects of `n` that apply before them, as they do on `n` ([`crate::item_effects_in`]).
    /// A fill that paints only some subpaths ([`crate::geometry::paints_part`]) takes them from the path
    /// that the effects of `n` have not changed yet.
    /// The image has the blend mode of `item` ([`crate::raster::blend_image`]), and the opacity of `item`
    /// stays in it. Past the limits on the images, the first Transform effects move the art, and as many
    /// of the last images as fit are placed. `None` when the effects place none, and when not even the
    /// last one fits.
    fn image_of(&mut self, item: &AppearanceItem) -> Option<Node> {
        let effects = crate::item_effects_in(&self.before, item.effects(), self.n.id.0);
        let (part, own) = effects.split_at(usize::from(crate::geometry::paints_part(item)));
        let list: Vec<Effect> = part.iter().chain(&self.before).chain(own).chain(&self.after).cloned().collect();
        let after = self.before.len() + effects.len();
        let moves_art: Vec<usize> = self.after_moves_art.iter().map(|i| after + i).collect();
        let moves_art = self.room.moves_art(&list, &moves_art, self.n.id.0);
        let mut alone = item.clone();
        alone.effects_mut().clear();
        let blend = std::mem::take(match &mut alone {
            AppearanceItem::Fill(f) => &mut f.blend,
            AppearanceItem::Stroke(s) => &mut s.blend,
        });
        let mut image = self.piece(vec![alone], list);
        // The fill or stroke of `image` has no effects left, so no more images are counted from its marks.
        let cuts_to_stroke = !item.is_fill() && clips_to_paint(item.effects());
        let marked = cuts_to_stroke || !moves_art.is_empty();
        image.extras_mut().image_marks = marked.then(|| Box::new(ImageMarks { moves_art, cuts_to_stroke, ..Default::default() }));
        crate::raster::blend_image(&mut image, blend);
        (places_row_image(&image) && self.room.take(&image)).then_some(image)
    }

    /// Make a member of the fills and strokes since the last one, when one of them draws anything.
    fn flush(&mut self) {
        let items = std::mem::take(&mut self.plain);
        let refused = std::mem::take(&mut self.refused);
        if items.iter().any(|i| draws_item(self.n, i)) {
            let mut plain = self.piece(items, self.geometry.clone());
            // None of these fills and strokes has an image that moves, whatever is left of the marks of
            // `n` in the shorter list of effects.
            let stay = refused || !crate::raster::moves_art(self.n).is_empty();
            plain.extras_mut().image_marks = stay.then(|| Box::new(ImageMarks { items_stay: true, ..Default::default() }));
            self.made.push(Arc::new(plain));
        }
    }

    /// The members. `None` when none of them is an image.
    fn finish(mut self) -> Option<Vec<Arc<Node>>> {
        self.flush();
        (!self.images.is_empty()).then_some(self.made)
    }
}

/// `after`, the Transform effects at the end of the geometry effects of `n`, a path or compound path
/// with the geometry `path`, each about the point that it has on `n` ([`crate::distort::fix_reference`]):
/// they turn and scale what a fill or stroke draws about the center of the object, wherever its own
/// effects put it. `before` are the geometry effects before them. With what they all make of `path`.
/// `None` when there is no geometry to turn.
fn fixed_transforms(n: &Node, path: &PathData, before: &[Effect], after: &[Effect]) -> Option<(Vec<Effect>, PathData)> {
    let mut after = after.to_vec();
    let ctx = GeomContext::of(n);
    let mut g = crate::apply_geometry_with(before, path, path.bounds()?, &ctx);
    for e in &mut after {
        crate::distort::fix_reference(e, ctx.seed, |back| g.transformed(back).bounds())?;
        g = crate::apply_geometry_with(std::slice::from_ref(e), &g, g.bounds()?, &ctx);
    }
    Some((after, g))
}

/// Do the effects of `n`, type or a path or compound path whose fills and strokes have none, place an image
/// of it as the renderer draws one? Not when `n` without the Transform effects that place it is drawn through
/// art of several objects ([`has_transform_art`]) that is no image either.
pub(crate) fn places_own_image(n: &Node) -> bool {
    placed_stage(n).is_some_and(|stage| !has_transform_art(&stage) || own_image_group(&stage).is_some())
}

/// `n`, or the image in its [`own_image_group`], without the Transform effects that place its Rasterize
/// image ([`crate::staged`]). `None` when no image of it is placed.
fn placed_stage(n: &Node) -> Option<Node> {
    if places_no_image(n) {
        return None;
    }
    let group = own_image_group(n);
    let image = group.as_ref().and_then(|g| g.children()?.first()).map_or(n, |c| &**c);
    let at = crate::rasterize_stage(image)?;
    Some(crate::staged(image, &at))
}

/// [`places_own_image`] for `image`, a fill or stroke as a path of its own ([`ItemPieces::image_of`]). Copies
/// that each carry the raster effects listed before them ([`copied_row_raster_at`]) are objects of their own
/// in the list of a fill or stroke too, and an image of them ([`images_transform_art`]) is placed. Copies
/// without such effects are one path there, and so are those that a Transform effect before the raster
/// effects makes: no image is placed where a path would draw them as objects ([`copies_in_image_end`]).
/// None is placed either of copies when an effect cuts the image to what a stroke paints
/// ([`cuts_to_stroke`]).
fn places_row_image(image: &Node) -> bool {
    let Some(stage) = placed_stage(image) else { return false };
    if !has_transform_art(&stage) || (own_image_group(&stage).is_some() && copies_in_image_end(&stage).is_none()) {
        return true;
    }
    let effects = &stage.appearance.effects;
    let carried = copied_row_raster_at(effects).is_some_and(|t| !effects.get(..t).is_some_and(geometry_makes_copies));
    carried && !cuts_to_stroke(image) && images_transform_art(&stage)
}

/// Does an inline graphic of type `n` show an object whose own effects place an image of it
/// ([`places_own_image`])? The symbol instances in the graphic are searched too, each symbol of `doc` once.
fn inlines_place_images(doc: Option<&Document>, n: &Node) -> bool {
    let (Some(doc), NodeKind::Text(t)) = (doc, &n.kind) else { return false };
    let mut left: Vec<String> = t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.clone()).collect();
    if left.is_empty() {
        return false;
    }
    let symbols = doc.symbol_boxes().quick();
    let mut seen = HashSet::new();
    while let Some(name) = left.pop() {
        if seen.contains(&name) {
            continue;
        }
        let mut places = false;
        if let Some(symbol) = symbols.symbol(&name) {
            symbol.art.walk(&mut |c| {
                let object = places_art_images(c) || matches!(c.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. });
                places = places || (object && places_own_image(c));
                match &c.kind {
                    NodeKind::SymbolInstance { symbol, .. } => left.push(symbol.clone()),
                    NodeKind::Text(t) => left.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.clone())),
                    _ => {}
                }
            });
        }
        if places {
            return true;
        }
        seen.insert(name);
    }
    false
}

/// Where the effects of `n`, a path or compound path in an image that its own Transform effects place
/// ([`crate::staged`]), split when a Rasterize effect makes that image of art of several objects, such as
/// the copies of a path with a fill and a stroke. The split follows the last visible non-raster
/// effect, skipping Transform effects that leave the art in place without copies. The effects before
/// the split make the art ([`has_transform_art`]), and the raster effects after it paint around that
/// art. With Transform Patterns or Scale Strokes & Effects on, Rasterize makes one image of all the
/// copies and this returns `None`.
///
/// Returns `None` also for a path drawn as one path, a path whose preceding effects place another
/// image, or a path with a fill or stroke whose raster effects its copies carry or whose image is
/// placed. The split requires a visible Rasterize effect after it. If the list has more than
/// [`MAX_RASTERIZE`] visible Rasterize effects, they must all follow the split so the same effects
/// survive the limit.
pub(crate) fn copies_in_image_end(n: &Node) -> Option<usize> {
    // Checked first: this runs for every object drawn.
    if n.extras().image_marks.as_ref().is_none_or(|marks| marks.images <= marks.symbol_images) {
        return None;
    }
    let effects = &n.appearance.effects;
    let shapes_art = |e: &Effect| {
        e.visible
            && !crate::is_raster(&e.id)
            && (e.id != "distort.transform" || crate::raster::transform_image_places(&merged_params(&e.id, &e.params), n.id.0).is_some())
    };
    let end = effects.iter().rposition(shapes_art)? + 1;
    let rasterizes = |e: &Effect| e.visible && e.id == crate::RASTERIZE;
    let (before, after) = effects.split_at(end);
    // Past the limit, an earlier Rasterize effect is left out for the later ones in the same list.
    if !after.iter().any(rasterizes) || (before.iter().any(rasterizes) && effects.iter().filter(|e| rasterizes(e)).count() > MAX_RASTERIZE) {
        return None;
    }
    let copied = (has_gradient_copies(n) || has_layered_copies(n)) && !has_transform_options(n);
    let places = || crate::raster::placed_image_end(n).is_some();
    (copied && !has_copied_row_raster(n) && !has_item_image(n) && !places()).then_some(end)
}

/// The group of [`placed_image_group`] for `n`, a path, compound path, type, image or symbol instance,
/// whose own effects list a Rasterize effect, Transform effects that move its image and then raster
/// effects only ([`crate::raster::placed_image_end`]): its effects are those last raster effects, and its
/// one member is `n` with the effects before them. A path in a placed image that is drawn through copies
/// of its art has one too ([`copies_in_image_end`]), whose member places no image.
pub(crate) fn own_image_group(n: &Node) -> Option<Node> {
    let placed = places_art_images(n) || matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. });
    if !placed || n.projection().is_some() {
        return None;
    }
    let end = crate::raster::placed_image_end(n).or_else(|| copies_in_image_end(n))?;
    if places_no_image(n) {
        return None;
    }
    let effects = &n.appearance.effects;
    let mut marks = crate::raster::image_marks_within(n);
    // Transform effects that go into the member keep the reference point that the raster effects
    // before them give them.
    let later = crate::raster::pinned_in_image(effects, &marks.moves_art, end, n.id.0);
    let (around, on_the_art): (Vec<Effect>, Vec<Effect>) = later.into_iter().filter(|e| e.visible).partition(|e| crate::is_raster(&e.id));
    // The raster effects around the image draw what is in it once more each.
    marks.draws = marks.draws.saturating_mul(around.len().saturating_add(1));
    marks.moves_art.retain(|i| *i < end);
    let blend = std::mem::take(&mut marks.blend);
    let mut group = one_piece(n);
    for piece in group.children_mut()?.iter_mut().map(Arc::make_mut) {
        (piece.name, piece.visible) = (None, true);
        // The effects of the object are still to be applied: its fills find their subpaths after them.
        piece.appearance.items.clone_from(&n.appearance.items);
        // Later Transform effects that leave geometry in place still belong on the member, where
        // they can scale its strokes or move its patterns if those options are on.
        piece.appearance.effects = effects.iter().take(end).chain(&on_the_art).cloned().collect();
        piece.extras_mut().image_marks = Some(Box::new(marks.clone()));
        crate::raster::blend_image(piece, blend);
    }
    // An effect around the image that changes its pixels draws them over nothing, and then its own
    // with the same mode.
    let changes = blend != Default::default() && !crate::raster_effects(&around).iter().all(RasterFx::is_below);
    group.appearance.effects = around;
    let mut group = with_attributes(dressed_keeping_effects(group, n), n);
    if changes {
        group.extras_mut().image_marks = Some(Box::new(ImageMarks { blend, ..Default::default() }));
    }
    Some(group)
}

/// Is `n` a path or compound path whose visible geometry effects, its own or those of a fill or
/// stroke that draws ([`crate::draws`]), [`own_effects_art`] applies, an image with visible geometry
/// effects of its own or with a fill or stroke that paints a shape, or a symbol instance with visible
/// geometry effects of its own or of its active fill or stroke ([`has_item_geometry`])?
pub(crate) fn has_own_effects_art(n: &Node) -> bool {
    let items = match n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()))
        }
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => has_item_geometry(n),
        _ => return false,
    };
    (items || crate::has_geometry(&n.appearance.effects)) && !crate::has_solid(n) && !crate::has_revolve(n)
}

/// Path, compound path, image or symbol instance `n` with its own geometry effects applied, as the
/// art it draws. A path or compound path with geometry effects in a visible fill or stroke of its own
/// is a group of one path for each fill and stroke, its effects and that fill's or stroke's applied
/// ([`crate::bake_type_appearance`]); any other is a group with `n`'s id holding the path reshaped by
/// its effects ([`reshape_leaves`]). An image is the art [`reshape`] makes of it: a clip group of its
/// frame and the image, with the paths its fills and strokes paint beside it. A symbol instance is
/// the art [`reshape`] makes of its symbol's art with the instance's overrides and stain
/// ([`vectorcraft_doc::symbol_overrides::instance_art`]), with the effects that its active fill and
/// stroke pass on, and those of the members they pass them to, applied too
/// ([`crate::group::members_as_drawn`]). The live objects left in it are then evaluated
/// ([`outlined_members`]) so the effects of a group around it reach what they draw, unless the
/// generation budget refuses them, in which case they stay live.
/// The art keeps `n`'s id, name, visibility, transparency, opacity mask and raster effects, the
/// mask where `n` has it. The copies `n`'s own Transform effect makes of a path whose fills or
/// strokes have raster effects each carry them ([`has_copied_row_raster`]). `None` for a guide, for
/// other kinds of objects, for an object with a 3D effect, and when `n` has no visible geometry
/// effect of its own or in a visible fill or stroke ([`has_own_effects_art`]). An image needs `doc`:
/// without a document only the region that clipping art covers is evaluated, which an image adds its
/// frame to. So does a symbol instance, and `doc` must have its symbol. The art is marked as one
/// object ([`vectorcraft_doc::NodeExtras::drawn_object`]).
pub(crate) fn own_effects_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if has_own_effects_art(n) { drawn_object_art(doc, n) } else { None }
}

/// [`own_effects_art`] of `n`, or of a symbol instance without geometry effects of its own, which gives
/// the art it places.
pub(crate) fn drawn_object_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut art = match &n.kind {
        NodeKind::Image(_) => {
            let mut art = as_art(Some(doc?), n, None)?;
            apply_row_effects(doc, &mut art);
            art
        }
        NodeKind::SymbolInstance { symbol, .. } => {
            use vectorcraft_doc::live::{generation_refusals, is_live};

            let source = &doc?.symbols.iter().find(|s| s.name == *symbol)?.art;
            let mut art = crate::group::in_symbol_of(n, || {
                let own = || as_art(doc, n, Some(&vectorcraft_doc::symbol_overrides::instance_art(source, n)));
                let refusals = generation_refusals();
                let mut art = crate::group::counting_own_members(own)?;
                let mut live = false;
                art.walk(&mut |c| live |= is_live(c));
                if live {
                    if generation_refusals() == refusals {
                        let outlined = crate::group::counting_own_members(|| outlined_members(doc, &art));
                        if generation_refusals() == refusals {
                            art = outlined;
                        }
                    }
                    if generation_refusals() != refusals {
                        note_unexpanded_live_art();
                    }
                }
                crate::group::counting_own_members(|| crate::group::members_as_drawn(doc, &mut art));
                Some(art)
            })?;
            art.extras_mut().drawn_instance = true;
            art
        }
        _ => crate::member_images::placed_images_art(doc, n).or_else(|| applied_own_effects(doc, n))?,
    };
    art.extras_mut().drawn_object = true;
    Some(art)
}

/// Apply the geometry effects that the fills and strokes of the paths under `art`, which
/// [`as_art`] makes of an image, still have, such as the Convert to Shape that gives them a shape.
fn apply_row_effects(doc: Option<&Document>, art: &mut Node) {
    for c in art.children_mut().into_iter().flatten() {
        if has_own_effects_art(c) {
            if let Some(applied) = applied_own_effects(doc, c) {
                *c = Arc::new(applied);
            }
        } else if c.children().is_some() {
            apply_row_effects(doc, Arc::make_mut(c));
        }
    }
}

/// At least how many objects [`own_effects_art`] makes of image `n`, before the limits on copies: its
/// frame, the image or the pieces a Warp effect cuts it into, and a path for each fill or stroke that
/// paints a shape, for each copy that its own Transform effects make, and once the art of its opacity
/// mask, which those effects leave alone.
pub(crate) fn image_art_nodes(n: &Node) -> u64 {
    let mut pieces = 1;
    for e in geometry_effects(n) {
        let bends = || crate::warp::bends(&e.id, &merged_params(&e.id, &e.params));
        if e.id.strip_prefix("warp.").and_then(crate::warp::WarpStyle::from_id).is_some() && bends() {
            pieces = vectorcraft_doc::live::mesh_warp_cost(WARP_IMAGE_CELLS) as u64;
        }
    }
    let rows = n.appearance.items.iter().filter(|i| shapes_image(i)).count() as u64;
    let mask = n.extras().mask.as_deref().map_or(0, |m| m.art.count_with_masks()) as u64;
    own_transform_copies(n).saturating_mul(pieces + rows + 2).saturating_add(mask)
}

/// How many times `n` is drawn after its own visible Transform effects, itself included, before the
/// limits on copies.
fn own_transform_copies(n: &Node) -> u64 {
    let transforms = geometry_effects(n).into_iter().filter(|e| e.id == "distort.transform");
    transforms.fold(1, |copies, e| {
        let params = merged_params(&e.id, &e.params);
        copies.saturating_mul(crate::distort::transform_map(Rect::ZERO, &params, 0).1 as u64 + 1)
    })
}

/// How many objects [`own_effects_art`] makes at first of symbol instance `n`, found without making
/// them: the art of its symbol in `doc` as the instance places it, through the symbol's 9-slice guides
/// when it has them, as [`place_as_written`] places it, for each copy that `n`'s own Transform effects
/// make, before the limits on copies. They copy art of several objects, and art whose copies carry
/// raster effects ([`copied_raster_at`]), whole ([`copies_whole`]); of other art, only an image or
/// symbol instance is one more object in each copy. `None` when `doc` has no such symbol, and when an
/// effect around the art could not reach every object in it ([`holds_placed_mask`]).
pub(crate) fn instance_art_nodes(doc: &Document, n: &Node) -> Option<u64> {
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
    let art = &doc.symbols.iter().find(|s| s.name == *symbol)?.art;
    if holds_placed_mask(art) {
        return None;
    }
    let placed = match doc.symbol_slice_map(symbol, *xf) {
        Some(map) if crate::bake::clips_slices() => map.most_placed(art, doc),
        Some(map) => map.most_placed_unclipped(art, doc),
        None => art.count_with_masks() as u64,
    };
    Some(copied_art_nodes(n, art, placed))
}

/// How many objects the art of symbol instance `n` holds at least once the symbol instances nested in it
/// that become art are art too, found without making it: those with own geometry effects, and all of them
/// under an effect that reshapes their art ([`ReshapedInstances`]). An instance nested deeper than
/// that art is made ([`vectorcraft_doc::depth::MAX_DEPTH`]) counts what it places as well. Copies, and
/// members of groups whose own effects can leave fewer objects, are not counted.
pub(crate) fn nested_art_nodes(doc: &Document, n: &Node) -> u64 {
    /// What an instance adds: its objects, and the symbols whose instances were left out because they are
    /// around it.
    #[derive(Default)]
    struct Count<'a> {
        nodes: u64,
        cut: HashSet<&'a str>,
    }

    #[derive(Default)]
    struct Counts<'a> {
        active: HashSet<&'a str>,
        /// The objects of the symbols visited so far, all of them part of the result. Past
        /// [`SYMBOL_ART_MAX_NODES`] no more are visited, so symbols that show one another in many orders
        /// take no longer than that many objects.
        visited: u64,
        /// The objects that an instance of a symbol adds, which depend on the remaining depth and on which
        /// effects reach the instance. Only for symbols in which no instance was left out: their art
        /// shows no symbol that can be around them.
        by_placement: HashMap<(&'a str, usize, bool, bool), u64>,
    }

    /// What the instances under `n`, a member of the art of a symbol, add to it.
    fn add_members<'a>(doc: &'a Document, n: &'a Node, counts: &mut Counts<'a>, depth: usize, all: bool, total: &mut Count<'a>) {
        if !n.visible || crate::has_solid(n) || crate::has_revolve(n) || crate::group::has_pathfinder(n) {
            return;
        }
        let inside = all || reshapes_instance_art(&n.appearance.effects);
        match &n.kind {
            NodeKind::SymbolInstance { .. } if crate::group::has_placed_mask(n) => {}
            NodeKind::SymbolInstance { symbol, .. } if has_own_effects_art(n) => add_symbol(doc, symbol, counts, depth, (inside, false), total),
            NodeKind::SymbolInstance { symbol, .. } if all => add_symbol(doc, symbol, counts, depth, (true, true), total),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                let clip = n.clipping_path_index();
                let members = children.iter().enumerate().filter(|(i, _)| Some(*i) != clip);
                for (_, c) in members {
                    add_members(doc, c, counts, depth, inside, total);
                }
            }
            _ => {}
        }
    }
    fn add_symbol<'a>(doc: &'a Document, symbol: &'a str, counts: &mut Counts<'a>, depth: usize, (all, plain): (bool, bool), total: &mut Count<'a>) {
        // An instance of any enclosing symbol stays an instance.
        if counts.active.contains(symbol) {
            total.cut.insert(symbol);
            return;
        }
        let key = (symbol, depth, all, plain);
        if let Some(nodes) = counts.by_placement.get(&key) {
            total.nodes = total.nodes.saturating_add(*nodes);
            return;
        }
        let Some(s) = doc.symbols.iter().find(|s| s.name == symbol).filter(|_| depth < vectorcraft_doc::depth::MAX_DEPTH) else { return };
        // A plain instance stays when its symbol shows itself or an object with a 3D effect.
        if counts.visited > SYMBOL_ART_MAX_NODES || plain && crate::group::keeps_plain_instances(doc, s) {
            return;
        }
        let nodes = s.art.count_with_masks() as u64;
        counts.visited = counts.visited.saturating_add(nodes);
        let mut count = Count { nodes, cut: HashSet::new() };
        counts.active.insert(symbol);
        add_members(doc, &s.art, counts, depth + 1, all, &mut count);
        counts.active.remove(symbol);
        total.nodes = total.nodes.saturating_add(count.nodes);
        // A count that leaves out an instance of a symbol around it, or of its own, depends on where it was
        // made: the symbols between the two are around one another.
        if count.cut.is_empty() {
            counts.by_placement.insert(key, count.nodes);
        }
        count.cut.remove(symbol);
        total.cut.extend(count.cut);
    }
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return 0 };
    let all = ReshapedInstances::on() || reshapes_instance_art(&n.appearance.effects);
    let mut total = Count::default();
    add_symbol(doc, symbol, &mut Counts::default(), 0, (all, false), &mut total);
    total.nodes
}

/// How many objects the visible Transform effects of symbol instance `n` make at first of `art`,
/// `placed` objects of its symbol's art, in one group, before the limits on copies
/// ([`instance_art_nodes`]).
pub(crate) fn copied_art_nodes(n: &Node, art: &Node, placed: u64) -> u64 {
    /// How many objects other than groups and layers does `n` hold, itself included?
    fn objects(n: &Node) -> usize {
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().map(|c| objects(c)).sum(),
            _ => 1,
        }
    }
    let copies = own_transform_copies(n);
    if copies > 1 && (objects(art) > 1 || copied_raster_at(n).is_some()) {
        // Each copy, the original included, is in a group of its own.
        return copies.saturating_mul(placed.saturating_add(1)).saturating_add(1);
    }
    let copied = copies.saturating_sub(1).saturating_mul(u64::from(is_placed(art)) + placed_count(art) as u64);
    placed.saturating_add(copied).saturating_add(1)
}

/// Does `n`, the art of a symbol instance, hold an image that has a linked opacity mask, or another
/// object whose linked mask holds art that takes only Transform effects
/// ([`crate::group::has_placed_mask`])? An effect that such art cannot take leaves everything beside
/// it as it is too.
pub(crate) fn holds_placed_mask(n: &Node) -> bool {
    let mut any = false;
    n.walk(&mut |c| {
        any |= match &c.kind {
            NodeKind::SymbolInstance { .. } => false,
            NodeKind::Image(_) => c.extras().mask.as_ref().is_some_and(|m| m.linked),
            _ => crate::group::has_placed_mask(c),
        };
    });
    any
}

/// Is `n` the art of an image with its own geometry effects applied, which [`own_effects_art`] marks?
/// The art of a symbol instance is not, whatever images it holds.
pub(crate) fn is_drawn_image(n: &Node) -> bool {
    !n.extras().drawn_instance && moves_images_whole(n)
}

/// Is `n` the art of one object with its own geometry effects applied, which [`own_effects_art`]
/// marks, and does it hold an image: the art of an image ([`is_drawn_image`]), or of a symbol instance
/// that shows one?
fn moves_images_whole(n: &Node) -> bool {
    n.extras().drawn_object && holds_image(n)
}

/// Does a live-effect plug-in that paints its pieces leave `n` as it is: the art of an image
/// ([`is_drawn_image`]), or of a symbol instance that has a linked opacity mask or holds an object with
/// one, which cannot take the pieces?
fn stays_unpainted(n: &Node) -> bool {
    is_drawn_image(n) || n.extras().drawn_instance && (has_own_linked_mask(n) || has_linked_mask_past_images(n))
}

/// Is `n` an image or does it hold one, at any depth?
fn holds_image(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_)) || n.children().into_iter().flatten().any(|c| holds_image(c))
}

/// An image, or a symbol instance that shows one, drawn with its own effects ([`moves_images_whole`])
/// before an effect runs on the art: the image's frame, its pixels or the pieces a Warp effect cut
/// them into, and the paths its fills and strokes paint, or all the art of the instance.
struct DrawnImage {
    /// Where it is in the art: the index of the child to take at each depth.
    at: Vec<usize>,
    /// The places of its paths in the order [`for_each_leaf_outside`] visits the paths of the art.
    leaves: std::ops::Range<usize>,
    /// Under a Warp effect, the places of the paths that clip it in the groups it is in: when one of
    /// them keeps its shape, the images it clips keep their pixels ([`mark_warped_images`]).
    clips: Vec<std::ops::Range<usize>>,
    was: Node,
}

/// Every [`DrawnImage`] in `art`, before a Warp effect with `warp` and a Transform effect without. A
/// Warp effect leaves the triangles of the pieces of a warped image ([`is_drawn_piece`]) out of the
/// paths counted ([`Outside::pieces`]).
fn drawn_images(art: &Node, warp: bool) -> Vec<DrawnImage> {
    fn leaves(n: &Node, warp: bool) -> usize {
        match &n.kind {
            NodeKind::Group { .. } if warp && is_drawn_piece(n) => 0,
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().map(|c| leaves(c, warp)).sum(),
            _ => leaf_count(n),
        }
    }
    /// Where the walk is: the index taken at each depth, the paths passed, and the clipping paths of
    /// the groups around.
    #[derive(Default)]
    struct Place {
        at: Vec<usize>,
        leaf: usize,
        clips: Vec<std::ops::Range<usize>>,
    }
    fn walk(n: &Node, warp: bool, place: &mut Place, out: &mut Vec<DrawnImage>) {
        if moves_images_whole(n) {
            let end = place.leaf + leaves(n, warp);
            out.push(DrawnImage { at: place.at.clone(), leaves: place.leaf..end, clips: place.clips.clone(), was: n.clone() });
            place.leaf = end;
            return;
        }
        let (NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. }) = &n.kind else {
            place.leaf += leaf_count(n);
            return;
        };
        // The leaves of the clipping path come after those of the members below it.
        let clipping = vectorcraft_doc::clipping_path_in(children).filter(|_| warp && *clip).map(|k| {
            let start = place.leaf + children.iter().take(k).map(|c| leaves(c, warp)).sum::<usize>();
            start..start + children.get(k).map_or(0, |c| leaf_count(c))
        });
        let clips = place.clips.len();
        place.clips.extend(clipping);
        for (i, c) in children.iter().enumerate() {
            place.at.push(i);
            walk(c, warp, place, out);
            place.at.pop();
        }
        place.clips.truncate(clips);
    }
    let mut out = vec![];
    walk(art, warp, &mut Place::default(), &mut out);
    out
}

/// Does `n`, a [`DrawnImage`] or part of one, hold pixels that a Warp effect cuts into pieces,
/// rather than pieces already ([`is_drawn_piece`])?
fn holds_uncut_image(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_)) || !is_drawn_piece(n) && n.children().into_iter().flatten().any(|c| holds_uncut_image(c))
}

/// Put each of `images` that has a path whose place is in `kept`, or is clipped by one, back in `art`
/// as it was, each whose pixels a Transform effect could not move ([`copy_placed`]), and with `uncut`
/// also each that a Warp effect would still cut ([`holds_uncut_image`]). Add its paths to `kept`, mark
/// it as left as it was ([`vectorcraft_doc::NodeExtras::kept_shape`]), and count what it costs in
/// `used` as it was. Returns how many images and symbol instances they hold, one or more for each put
/// back.
fn put_back_kept_images(art: &mut Node, images: Vec<DrawnImage>, uncut: bool, kept: &mut HashSet<usize>, used: &mut Budget) -> usize {
    fn at<'a>(n: &'a mut Node, path: &[usize]) -> Option<&'a mut Node> {
        let Some((i, rest)) = path.split_first() else { return Some(n) };
        at(Arc::make_mut(n.children_mut()?.get_mut(*i)?), rest)
    }
    let mut placed = 0;
    for image in images {
        let stays = image.clips.iter().chain([&image.leaves]).any(|places| places.clone().any(|p| kept.contains(&p)));
        if let Some(n) = at(art, &image.at)
            && (stays || uncut && holds_uncut_image(&image.was) || holds_kept(n))
        {
            *used = used.minus(art_cost(n)).plus(art_cost(&image.was));
            placed += placed_count(&image.was);
            kept.extend(image.leaves);
            *n = image.was;
            n.extras_mut().kept_shape = true;
        }
    }
    placed
}

/// Did the effect that runs leave `n`, or something under it, as it was
/// ([`vectorcraft_doc::NodeExtras::kept_shape`])? The marks are on the objects themselves because two
/// instances of a symbol have the same ids in their art.
fn holds_kept(n: &Node) -> bool {
    n.extras().kept_shape || n.children().into_iter().flatten().any(|c| holds_kept(c))
}

/// Take the marks that [`holds_kept`] looks for off `n` and what is under it.
fn unmark_kept(n: &mut Node) {
    if n.extras().kept_shape {
        n.extras_mut().kept_shape = false;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_kept(c)) {
        unmark_kept(Arc::make_mut(c));
    }
}

/// Run `f` on the appearance of each object with raster effects under `n` that [`own_effects_art`]
/// made (and of `n` with `own`), and of the copies in it, and of each group with the raster effects around
/// the images that type places ([`crate::member_images::is_around_own_images`]). The paths in it are left
/// to [`transform_leaf`]. An object that kept its shape, or has a path under it that did, is left out
/// ([`holds_kept`]).
fn each_drawn_object(n: &mut Node, own: bool, f: &mut dyn FnMut(&mut vectorcraft_doc::Appearance)) {
    /// Returns [`holds_kept`] of `n`.
    fn walk(n: &mut Node, inside: bool, f: &mut dyn FnMut(&mut vectorcraft_doc::Appearance)) -> bool {
        let inside = inside || n.extras().drawn_object || crate::member_images::is_around_own_images(n);
        let mut keeps = n.extras().kept_shape;
        let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &mut n.kind else { return keeps };
        for c in children.iter_mut() {
            keeps |= walk(Arc::make_mut(c), inside, f);
        }
        if inside && !n.appearance.effects.is_empty() && !keeps {
            f(&mut n.appearance);
        }
        keeps
    }
    if own {
        walk(n, false, f);
    } else {
        for c in n.children_mut().into_iter().flatten() {
            walk(Arc::make_mut(c), false, f);
        }
    }
}

/// The group of [`placed_image_group`] for `n`, a path or compound path whose effects end with the
/// Transform effects that place its image ([`crate::rasterize_stage`]): its one member is `n` with all its
/// effects, and nothing is painted around it.
pub(crate) fn image_alone(n: &Node) -> Node {
    let mut group = one_piece(n);
    for piece in group.children_mut().into_iter().flatten().map(Arc::make_mut) {
        (piece.name, piece.visible) = (None, true);
        piece.appearance.effects = n.appearance.effects.clone();
    }
    dressed_keeping_effects(group, n)
}

/// The one path or compound path that `art`, a group, holds. `None` when it holds anything else.
pub(crate) fn only_path(mut art: Node) -> Option<Node> {
    let only = art.children_mut().filter(|c| c.len() == 1)?.pop()?;
    matches!(only.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }).then(|| Arc::unwrap_or_clone(only))
}

/// `leaf`, a path or compound path without effects of its own, reshaped by the geometry effects `fx` within
/// `budget`. `None` when the budget keeps its shape, and when they make more than one path of it.
pub(crate) fn reshape_path_alone(leaf: Node, fx: &[Effect], budget: Budget, doc: Option<&Document>) -> Option<Node> {
    let mut art = Node::group(leaf.id, vec![Arc::new(leaf)]);
    let listed: Vec<&Effect> = fx.iter().collect();
    let carry = reshape_leaves_apart(&mut art, &listed, fx, budget, (false, false, ArtOf::Object), doc);
    if carry.skipped() { None } else { only_path(art) }
}

/// The art of [`own_effects_art`] for `n`, which [`has_own_effects_art`].
pub(crate) fn applied_own_effects(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if let Some(t) = copied_raster_at(n) {
        let (mut art, _) = copied_raster_art(doc, n, t, (false, true), &|_| None, None)?;
        split_parts(&mut art, doc);
        return Some(with_attributes(dressed_keeping_effects(art, n), n));
    }
    if n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects())) {
        // One element: its pieces never knock each other out.
        return crate::bake_type_appearance(doc, n).map(|art| Node { knockout: vectorcraft_doc::Knockout::Off, ..art });
    }
    let fx = geometry_effects(n);
    let mut art = one_piece(n);
    let flags = (false, has_copied_row_raster(n), ArtOf::Object);
    let carry = reshape_leaves_apart(&mut art, &fx, &n.appearance.effects, Budget::EFFECTS, flags, doc);
    transform_items(&mut art, doc);
    split_parts(&mut art, doc);
    let mut art = with_attributes(dressed(art, n), n);
    // The raster effects before a Transform effect the path did not take stay as the path does.
    if carry.skipped() {
        let mut ran = n.appearance.effects.clone();
        carry.hide_skipped(&mut ran);
        art.appearance.effects = crate::raster::on_art(&ran, n.id.0);
    }
    Some(art)
}

/// Map every path (and its gradients), image and gradient mesh under `art`, and those in the art of
/// the linked opacity masks of the objects under it and of the masks of a graph's copies of its
/// designs ([`linking_design_masks`]), through the projective map `h`, curves split finely enough to
/// follow it. The type and live objects in the art of those masks are outlined and evaluated
/// first, using the symbols of `doc`.
pub fn project_leaves(art: &mut Node, h: &craft_geom::Homography, doc: Option<&Document>) {
    let outlined = |m: &Node| outlined_mask_art(doc, m, None);
    linking_design_masks(art, Some(h), &outlined, |art| project_art(art, h, false, None));
}

/// The place in the effects of `n` of the 3D effect on the object itself that builds its solid.
fn three_d_at(n: &Node) -> Option<usize> {
    let at = |found: fn(&str) -> bool| n.appearance.effects.iter().position(|e| e.visible && found(&e.id));
    // Revolve builds the solids of an object that also has another 3D effect.
    at(crate::is_revolve).or_else(|| at(crate::is_three_d))
}

/// The projection of `n` followed by `h`, or `None` when they do not make a map together. An instance
/// with a 3D effect draws the solid of its flat art, so its own projection is left out.
fn projection_through(n: &Node, h: &craft_geom::Homography) -> Option<craft_geom::Homography> {
    match n.projection().filter(|_| three_d_at(n).is_none()) {
        Some(existing) => h.checked_then_after(&existing).and_then(|map| craft_geom::Homography::from_array(map.to_array())),
        None => Some(*h),
    }
}

/// Draw symbol instance `n` through `projection` in place of the perspective it has.
fn set_projection(n: &mut Node, projection: &craft_geom::Homography) {
    n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(projection.to_array()), ..Default::default() }));
}

/// Symbol instance `n`, whose 3D effect is at `index` ([`three_d_at`]), as a group with that effect that
/// holds the instance drawn through `h`. The group draws the solid of what the plane shows, as a group or
/// path with a 3D effect does. The geometry effects listed before the 3D effect run on the flat art, as
/// those of other instances do. The group takes the other effects, transparency, opacity mask and
/// attributes of `n`. `None` without an effect at `index`.
fn solid_on_plane(n: &Node, index: usize, h: &craft_geom::Homography) -> Option<Node> {
    let effects = &n.appearance.effects;
    let (before, rest) = effects.split_at_checked(index)?;
    let (solid, after) = rest.split_first()?;

    let mut group = one_piece(n);
    for flat in group.children_mut().into_iter().flatten().map(Arc::make_mut) {
        (flat.name, flat.visible) = (None, true);
        flat.appearance.effects = before.iter().filter(|e| e.visible && is_geometry(&e.id)).cloned().collect();
        set_projection(flat, h);
    }
    let mut group = dressed(group, n);
    group.stand_in_for(n);
    let mut around = crate::solids::past_effect(effects, index, n.id.0);
    around.insert(around.len().saturating_sub(after.len()), solid.clone());
    // A Pathfinder effect does nothing on an instance, and would combine the members of the group.
    around.retain(|e| !crate::is_pathfinder(&e.id));
    group.appearance.effects = around;
    Some(group)
}

/// Draw the symbol instances in `n` through `h` and call `projected` on each instance that moves, or on
/// the group that takes the place of one with a 3D effect ([`solid_on_plane`]). `reserve` is charged for
/// each group before it is made, and the instances stay as they are once it refuses.
fn project_instances(n: &mut Node, h: &craft_geom::Homography, reserve: Option<ReserveArtwork<'_>>, projected: &dyn Fn(&mut Node)) {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        let Some(projection) = projection_through(n, h) else { return };
        let solid = three_d_at(n);
        if reserve.is_some_and(|charge| !charge(usize::from(solid.is_some()))) {
            return;
        }
        match solid.and_then(|index| solid_on_plane(n, index, &projection)) {
            Some(group) => *n = group,
            None => set_projection(n, &projection),
        }
        projected(n);
    } else if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            if reserve.is_some_and(|charge| !charge(0)) {
                return;
            }
            project_instances(Arc::make_mut(c), h, reserve, projected);
        }
    }
}

/// [`project_instances`], with the linked opacity mask of each instance that moves drawn through `h` as
/// well, its art as `outlined` gives it. An unlinked mask stays where it is.
fn project_instances_with_masks(n: &mut Node, h: &craft_geom::Homography, outlined: &dyn Fn(&Node) -> Node) {
    project_instances(n, h, None, &|symbol| {
        if let Some(m) = symbol.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| m.linked) {
            m.art = Arc::new(outlined(&m.art));
            project_placed_mask(symbol, h, None);
        }
    });
}

/// [`project_leaves`] for print artwork, whose live objects are evaluated first, as a projection reaches
/// only the paths, images and meshes in groups and layers. The symbol instances left in what they make
/// are drawn through `h` too, with their linked masks. One with a 3D effect on the object itself becomes a
/// group with its id and that effect, which holds the instance on the plane of `h` without the
/// perspective it had, and the group is charged to `reserve` as one object. The images and gradient meshes beside them stay
/// whole, but for the meshes whose own effects run before the projection. The art that this
/// and evaluating and outlining linked masks make is charged to `reserve`, live art while it is
/// generated. `false` once `reserve` refuses, and `art` is then incomplete.
pub fn project_leaves_reserving(art: &mut Node, h: &craft_geom::Homography, doc: Option<&Document>, reserve: &dyn Fn(usize) -> bool) -> bool {
    let refused = Cell::new(false);
    let charge = |nodes| {
        let accepted = !refused.get() && reserve(nodes);
        refused.set(!accepted);
        accepted
    };
    let (mut holds_live, mut used) = (false, HashSet::new());
    art.walk(&mut |c| {
        holds_live |= vectorcraft_doc::live::is_live(c) && !projects_whole(c);
        used.insert(c.id);
    });
    if holds_live && charge(0) {
        let mut placed = HashMap::new();
        if !vectorcraft_doc::live::is_live(art) {
            let mut free = (0..=u64::MAX).rev().map(NodeId).filter(|id| !used.contains(id));
            set_placed_aside(art, &mut free, &mut placed);
        }
        *art = outlined_painted_art(doc, art, Some(&charge));
        put_placed_back(art, &mut placed);
    }
    let outlined = |m: &Node| if charge(0) { outlined_mask_art(doc, m, Some(&charge)) } else { m.clone() };
    linking_design_masks(art, Some(h), &outlined, |art| project_art(art, h, false, Some(&charge)));
    let project_mask = |symbol: &mut Node| {
        if let Some(m) = symbol.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| m.linked && charge(0)) {
            m.art = Arc::new(outlined(&m.art));
            project_placed_mask(symbol, h, Some(&charge));
        }
    };
    project_instances(art, h, Some(&charge), &project_mask);
    !refused.get()
}

/// Does [`project_images`] draw `n` through a projection as it is: an image, or a gradient mesh without
/// geometry or 3D effects of its own?
fn projects_whole(n: &Node) -> bool {
    match n.kind {
        NodeKind::Image(_) => true,
        NodeKind::Mesh(_) => geometry_effects(n).is_empty() && !crate::live::makes_solid(n),
        _ => false,
    }
}

/// Move the images and gradient meshes in the groups and layers of `art` that [`projects_whole`] to
/// `placed`. An empty group with one of the `free` ids, which nothing in the art has, takes the place of
/// each.
fn set_placed_aside(art: &mut Node, free: &mut dyn Iterator<Item = NodeId>, placed: &mut HashMap<NodeId, Arc<Node>>) {
    for c in art.children_mut().into_iter().flatten() {
        if projects_whole(c) {
            let Some(id) = free.next() else { return };
            placed.insert(id, std::mem::replace(c, Arc::new(Node::group(id, vec![]))));
        } else if matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            set_placed_aside(Arc::make_mut(c), free, placed);
        }
    }
}

/// Put the objects that [`set_placed_aside`] moved to `placed` back in `art`.
fn put_placed_back(art: &mut Node, placed: &mut HashMap<NodeId, Arc<Node>>) {
    for c in art.children_mut().into_iter().flatten() {
        if placed.is_empty() {
            return;
        }
        if let Some(object) = placed.remove(&c.id) {
            *c = object;
        } else if c.children().is_some() {
            put_placed_back(Arc::make_mut(c), placed);
        }
    }
}

/// [`project_leaves`] of `art` whose linked masks have outlined art ([`linking_design_masks`]), the
/// linked opacity mask of `art` itself included when `own`.
/// In that case `art` is mask artwork, so its symbol instances follow the projection too.
fn project_art(art: &mut Node, h: &craft_geom::Homography, own: bool, reserve: Option<ReserveArtwork<'_>>) {
    project_paths(art, h);
    let project_symbol_mask = |symbol: &mut Node| {
        // `each_linked_mask_mut` reaches the mask of the group made for an instance with a 3D effect.
        if matches!(symbol.kind, NodeKind::SymbolInstance { .. }) && reserve.is_none_or(|charge| charge(0)) {
            project_placed_mask(symbol, h, reserve);
        }
    };
    if own {
        project_instances(art, h, reserve, &project_symbol_mask);
    }
    each_linked_mask_mut(art, own, 0, &mut |m| {
        if reserve.is_some_and(|charge| !charge(0)) {
            return;
        }
        project_paths(m, h);
        project_instances(m, h, reserve, &project_symbol_mask);
        project_image_masks(m, h, reserve);
    });
    project_image_masks(art, h, reserve);
}

/// The art of the linked opacity masks of the images and gradient meshes under `art` (`art` itself,
/// and in groups and layers, as [`project_images`] reaches them) projected through `h` as
/// [`project_leaves`] projects art, the linked mask of that art's own root included, so that each mask
/// stays on the object it masks. Unlinked masks stay where they are.
fn project_image_masks(art: &mut Node, h: &craft_geom::Homography, reserve: Option<ReserveArtwork<'_>>) {
    if reserve.is_some_and(|charge| !charge(0)) {
        return;
    }
    match &mut art.kind {
        NodeKind::Image(_) | NodeKind::Mesh(_) => project_placed_mask(art, h, reserve),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children.iter_mut() {
                project_image_masks(Arc::make_mut(c), h, reserve);
            }
        }
        _ => {}
    }
}

fn project_placed_mask(art: &mut Node, h: &craft_geom::Homography, reserve: Option<ReserveArtwork<'_>>) {
    if let Some(m) = art.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| m.linked) {
        project_art(Arc::make_mut(&mut m.art), h, true, reserve);
    }
}

/// `art`, the art of an opacity mask, with type and live objects in it outlined and evaluated
/// ([`outlined_members`]), and as art that keeps its look when it is type ([`as_art`]) or a live
/// object with effects of its own ([`live_member_art`]) itself.
/// With `reserve`, live art is charged while it is evaluated, also that of live objects with
/// effects, and outlined type and what effects add when they are made.
pub(crate) fn outlined_mask_art(doc: Option<&Document>, art: &Node, reserve: Option<ReserveArtwork<'_>>) -> Node {
    as_mask_art(art, |art| outlined_painted_art(doc, art, reserve))
}

/// Run `f`, which outlines and evaluates `art`, the art of an opacity mask. It is painted art, also
/// that of an object in a clipping path. Distorted Repeaters in it take nothing from what an export
/// lets them generate ([`vectorcraft_doc::live::RepeatersInMask`]). A hidden `art` is evaluated as art
/// that draws, outside [`crate::HiddenArt`], and stays hidden. The symbol instances without geometry
/// effects of their own that the live objects in it show stay, whatever effects are around the masked
/// object ([`ReshapedInstances`]).
fn as_mask_art(art: &Node, f: impl FnOnce(&Node) -> Node) -> Node {
    if !art.visible && !crate::HiddenArt::on() {
        let shown = Node { visible: true, ..art.clone() };
        return Node { visible: false, ..as_mask_art(&shown, f) };
    }
    let _mask = vectorcraft_doc::live::RepeatersInMask::enter();
    let _painted = PaintedType::members(OutlineUse::Paint);
    let _shapes = TypeOnOnePath::separate();
    let _instances = ReshapedInstances::leave();
    let _frames = CarriedFrames::leave();
    crate::group::as_painted(|| f(art))
}

/// [`outlined_mask_art`] without `reserve`, called in [`as_mask_art`]. `room` is asked about the
/// characters of the type in the art before it is outlined and before the live objects in it are
/// evaluated ([`TypeCount`]), and the art stays as it is when it says no.
fn outlined_unreserved(doc: Option<&Document>, art: &Node, room: Option<&dyn Fn(usize) -> bool>) -> Node {
    let typed = room.map_or_else(Typed::default, |_| TypeCount::combined(doc, art, false));
    let fits = |typed: usize| room.is_none_or(|room| room(typed));
    if !fits(typed.total()) {
        return art.clone();
    }
    let outlined = |mut out: Node| {
        if fits(room.map_or(0, |_| characters(&out).saturating_sub(typed.art))) {
            outline_nested_text(doc, &mut out, false);
        }
        out
    };
    if matches!(art.kind, NodeKind::Text(_)) {
        let mut out = marked_frame_art(doc, art, true).or_else(|| as_art(doc, art, None)).unwrap_or_else(|| art.clone());
        outline_nested_text(doc, &mut out, false);
        return out;
    }
    if vectorcraft_doc::live::is_live(art)
        && let Some(out) = live_member_art(doc, doc, art, &outline_text, (&SymbolNodes::default(), &[], None), None)
    {
        return outlined(out);
    }
    let _later = later_effects_of(art);
    outlined(evaluated(doc, art))
}

fn outlined_painted_art(doc: Option<&Document>, art: &Node, reserve: Option<ReserveArtwork<'_>>) -> Node {
    let Some(charge) = reserve else { return outlined_unreserved(doc, art, None) };
    let nodes = SymbolNodes::default();
    let live_member = |m: &Node, reserve| live_member_art(doc, doc, m, &outline_text, (&nodes, &[], reserve), None);
    let whole = |reserve| match art.kind {
        NodeKind::Text(_) => Some(marked_frame_art(doc, art, true).or_else(|| as_art(doc, art, None)).unwrap_or_else(|| art.clone())),
        _ if vectorcraft_doc::live::is_live(art) => live_member(art, reserve),
        _ => None,
    };
    let before = art.count_with_masks();
    // What the live-art hooks reserve while they generate it, so the growth charge leaves it out.
    let reserved = Cell::new(0_usize);
    // Objects left out for the regions of live clipping paths do not offset growth elsewhere.
    let left_out = crate::live::left_out();
    let hook_charge = |nodes: usize| {
        let accepted = charge(nodes);
        if accepted {
            reserved.set(reserved.get().saturating_add(nodes));
        }
        accepted
    };
    // Growth that expanding the live art makes beyond what its hooks reserved, and the growth from
    // outlining the type left in the expanded art, measured on its own.
    let added = |expanded: usize| {
        let left_out = crate::live::left_out().wrapping_sub(left_out);
        expanded.saturating_add(left_out).saturating_sub(before).saturating_sub(reserved.get())
    };
    let (mut out, growth) = match whole(Some(&hook_charge)) {
        Some(mut out) => {
            let expanded = out.count_with_masks();
            let added = added(expanded);
            outline_nested_text(doc, &mut out, false);
            let outlined = out.count_with_masks().saturating_sub(expanded);
            (out, added.saturating_add(outlined))
        }
        None => {
            let _later = later_effects_of(art);
            let live_member = |m: &Node, _: usize| live_member(m, Some(&hook_charge));
            // As `evaluated` evaluates it: type outlined and symbol instances left in place.
            let _shapes = PathShapes::for_members_of(art);
            let _total = live_total(art);
            let mut out = crate::live::with_distort_hooks(doc, Some(&hook_charge), |h| {
                let hooks = Hooks {
                    outline: Some(&outline_text),
                    outline_clip: Some(&clipping_text_region),
                    separate_clip: Some(&separate_type_paint),
                    symbols: doc,
                    reserve: Some(&hook_charge),
                    live_member: Some(&live_member),
                    enter_member: Some(&enter_member),
                    ..h
                };
                vectorcraft_doc::live::expand_deep_hooks(art, hooks)
            });
            let expanded = out.count_with_masks();
            let added = added(expanded);
            outline_nested_text(doc, &mut out, false);
            let outlined = out.count_with_masks().saturating_sub(expanded);
            (out, added.saturating_add(outlined))
        }
    };
    // Each new node is charged once: the hooks charged what they reserved.
    if !charge(growth) {
        out = art.clone();
    }
    out
}

/// The paths of [`project_leaves`] outside the art of masks.
fn project_paths(art: &mut Node, h: &craft_geom::Homography) {
    project_path_leaves(art, h, 0.0);
    project_images(art, h);
}

/// Split the curves of the paths and compound paths of [`project_paths`] using a piece size of
/// one 64th of the size of `art`, floored at 0.25 and `least`. Use 1.0 before applying `least`
/// if bounds are unavailable. When `art` holds inline graphic groups or symbol instance
/// placeholders, use the bounds of the letters and painted frame if available ([`letter_bounds`]).
/// Split each inline graphic group's paths by its own size, with the letter piece size as a
/// minimum when there are letter bounds. Symbol instances are not paths and are left to
/// [`project_instances`].
fn project_path_leaves(art: &mut Node, h: &craft_geom::Homography, least: f64) {
    let f = |p: craft_geom::Point| h.apply(p).unwrap_or(p);
    let letters = letter_bounds(art, Node::geometric_bounds);
    let mut holds_inlines = false;
    each_inline(art, &mut |_| holds_inlines = true);
    let piece = letters.or_else(|| art.geometric_bounds()).map_or(1.0, |b| (b.width().max(b.height()) / 64.0).max(0.25)).max(least);
    let project = |path: &mut PathData| *path = vectorcraft_doc::live::map_nonlinear(path, piece, f);
    let mut each_path = |leaf: &mut Node| {
        let fitted = FITTED_GRADIENTS.get().then(|| leaf.appearance.clone());
        leaf.pin_gradients();
        // The path is measured only for a gradient past the horizon, and then once.
        let mut look = std::mem::take(&mut leaf.appearance);
        let bounds = std::cell::LazyCell::new(|| leaf.geometric_bounds());
        look.warp_gradients(&|p| vectorcraft_doc::live::affine_in_front(h, p, || *bounds));
        leaf.appearance = look;
        if let Some(fitted) = fitted {
            leaf.appearance.refit_gradients_of(&fitted);
        }
        match &mut leaf.kind {
            NodeKind::Path { path, live, .. } => {
                project(path);
                *live = None;
            }
            NodeKind::Compound { children, .. } => {
                for c in children.iter_mut() {
                    if let NodeKind::Path { path, live, .. } = &mut Arc::make_mut(c).kind {
                        project(path);
                        *live = None;
                    }
                }
            }
            _ => {}
        }
    };
    if !holds_inlines {
        for_each_leaf(art, &mut each_path);
        return;
    }
    for_each_letter(art, &mut each_path);
    let least = if letters.is_some() { piece } else { least };
    each_inline_mut(art, &mut |graphic| project_path_leaves(graphic, h, least));
}

/// Place the corners of every image under `art` (in groups and layers, as [`for_each_leaf`] reaches
/// paths) where the projective map `h` takes them, so that its pixels are drawn in perspective
/// between them ([`Node::set_image_corners`]), and the points of every gradient mesh there. An image
/// with a corner that `h` sends past its horizon keeps its place, as the points of a path or mesh
/// there do.
fn project_images(n: &mut Node, h: &craft_geom::Homography) {
    match &mut n.kind {
        NodeKind::Mesh(m) => {
            m.map(&|p| h.apply(p).unwrap_or(p));
            if let Some(extras) = n.extras_if_any() {
                extras.mesh_grid = None;
            }
        }
        NodeKind::Image(_) => {
            if let Some([Some(a), Some(b), Some(c), Some(d)]) = n.image_corners().map(|q| q.map(|p| h.apply(p))) {
                let _ = n.set_image_corners([a, b, c, d]);
            }
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children.iter_mut() {
                project_images(Arc::make_mut(c), h);
            }
        }
        _ => {}
    }
}

/// The visible geometry effects of `n`'s own effect list, in order.
pub(crate) fn geometry_effects(n: &Node) -> Vec<&Effect> {
    n.appearance.effects.iter().filter(|e| e.visible && is_geometry(&e.id)).collect()
}

/// Apply `fx` to every path under `art` as one piece: each effect takes the whole art's bounds as
/// its reference box and the art's seed (a random Transform moves the pieces together). Images and
/// symbol instances follow a Transform effect the same way ([`transform_placed`]), and images
/// follow a Warp effect as a raster mesh warp ([`cut_warped_images`]); other geometry effects leave them
/// as they are. The paths keep to one [`Budget::EFFECTS`] together (or to what they cost, when that is more): a path
/// whose effect would pass what the others leave of it keeps its shape. The swatches and patterns
/// that live-effect plug-ins painting their pieces name are looked up in `doc`, and a deferred one
/// is listed by its index in `owner`, the effect list `fx` was taken from ([`reshape_leaves_apart`]).
/// `of` is what `art` is made of.
pub(crate) fn reshape_leaves(art: &mut Node, fx: &[&Effect], owner: &[Effect], of: ArtOf, doc: Option<&Document>) {
    reshape_leaves_apart(art, fx, owner, Budget::EFFECTS, (false, false, of), doc);
}

/// [`reshape_leaves`] of `art`, plain paths that stand for `drawn`, the art `of` an object: each effect
/// takes its reference box from `drawn`, which the effects before it reshaped the same way, on a budget
/// of its own, or from `art` once those left nothing of `drawn`.
pub(crate) fn reshape_leaves_as(art: &mut Node, mut drawn: Node, fx: &[&Effect], owner: &[Effect], mut of: ArtOf, doc: Option<&Document>) {
    let mut copy_whole = copies_whole(art);
    let mut used = art_cost(art);
    let max = Budget::EFFECTS.at_least(used);
    let wholes = HashMap::new();
    let strict = crate::requires_whole_effects();
    // `owner` with the Transform effects left out so far hidden ([`reshape_linked_leaves`]).
    let mut applied = Cow::Borrowed(owner);
    for (i, e) in fx.iter().enumerate() {
        let measure = |n: &Node| WarpedImages::new().reference_bounds(doc, n);
        let Some((measured, bounds)) = measure(&drawn).map(|b| (&drawn, b)).or_else(|| Some((&*art, measure(art)?))) else { break };
        let effect = owner.iter().position(|x| std::ptr::eq(x, *e));
        let e = effect.and_then(|i| applied.get(i)).unwrap_or(e);
        let (seed, room) = (art.id.0, copy_room(art));
        let params = params_on(&applied, e, measured, seed, measure);
        let offset_later = offset_later(fx, i);
        let step = Step {
            e,
            params: &params,
            bounds,
            seed,
            effect,
            apart: false,
            rows: false,
            of: Cell::new(of),
            pieces: false,
            doc,
            wholes: &wholes,
            held: false,
            strict,
            room,
            offset_later,
        };
        let ran = step.run(art, max, &mut used, copy_whole, None, None, 0);
        copy_whole = copy_whole || (works_on_art(e) && pieces_copy_whole(art));
        if !ran.complete() && strict {
            crate::note_incomplete_effect();
        }
        if i + 1 < fx.len() {
            reshape_leaves_carrying(&mut drawn, &[e], &applied, of, doc);
        }
        of = step.of.get();
        if ran.kept
            && !ran.took
            && e.id == "distort.transform"
            && !crate::raster::holds_back(e)
            && let Some(i) = effect
        {
            crate::raster::leave_out(applied.to_mut(), i);
        }
    }
}

/// [`reshape_leaves`], and how gradients that paint the art as a whole (a group's own fills and
/// strokes) follow the effects ([`crate::Carry`]).
pub(crate) fn reshape_leaves_carrying(art: &mut Node, fx: &[&Effect], owner: &[Effect], of: ArtOf, doc: Option<&Document>) -> crate::Carry {
    reshape_leaves_apart(art, fx, owner, Budget::EFFECTS, (false, false, of), doc)
}

/// [`reshape_leaves_carrying`] whose paths keep to `budget` together, or to what they cost.
#[cfg(test)]
pub(crate) fn reshape_leaves_within(art: &mut Node, fx: &[&Effect], budget: Budget, doc: Option<&Document>) -> crate::Carry {
    reshape_leaves_apart(art, fx, &[], budget, (false, false, ArtOf::Object), doc)
}

/// `art`, the group of the one piece a path's copies are made from ([`outline_art_with`]), holding
/// the group of its copies ([`copy_leaf`]) as its only member: the copies become its members, so
/// the expanded path is one group of its copies rather than a group in a group.
fn hoist_copies(art: &mut Node) {
    let id = art.id;
    let Some(children) = art.children_mut() else { return };
    let [only] = children.as_slice() else { return };
    if only.id != id || !matches!(only.kind, NodeKind::Group { clip: false, .. }) {
        return;
    }
    let copies = only.children().cloned().unwrap_or_default();
    if !copies.is_empty() {
        *children = copies;
    }
}

/// [`reshape_leaves_carrying`] whose paths keep to `budget` together, or to what they cost; with
/// `apart`, a Transform effect's copies of each path are objects
/// of their own ([`copy_leaf`]) whatever paints them, as Expand Appearance makes them. With `rows`,
/// so are the copies of a path with a fill or stroke whose raster effects follow a Transform effect
/// ([`crate::raster::follows`]), and each copy's fills and strokes carry those raster effects moved,
/// turned, reflected and scaled with it ([`follow_copies`]). A live-effect
/// plug-in that paints what it returns makes each path a group of its pieces ([`paint_leaf`]),
/// whose swatches and patterns must be in `doc` (without one, pieces that name one are refused).
/// Returns how gradients that paint the art as a whole follow the effects, and the Transform
/// effects that nothing in the art took past the budget ([`crate::Carry::skipped`]). A deferred live-effect
/// plug-in is listed by its index in `owner`, the effect list `fx` was taken from, or in `fx` when
/// `owner` does not hold it. The art of the linked opacity masks of the objects in `art` (not of
/// `art` itself) takes each effect as the paths it masks do ([`Step::reshape_masks`]), with the
/// type and live objects in it outlined and evaluated first ([`outlined_members`]). When a mask
/// stays as it was, or a Transform effect makes fewer copies than it asks for, art with linked
/// masks keeps its shape under that effect.
fn reshape_leaves_apart(
    art: &mut Node,
    fx: &[&Effect],
    owner: &[Effect],
    budget: Budget,
    flags: (bool, bool, ArtOf),
    doc: Option<&Document>,
) -> crate::Carry {
    reshape_leaves_checked(art, fx, owner, budget, flags, doc, None)
}

/// Is `n`, in the outlines of type, the art of an inline graphic ([`placed_inline`]) or a symbol
/// instance that stands for one?
fn is_inline_graphic(n: &Node) -> bool {
    n.extras().inline_art || matches!(n.kind, NodeKind::SymbolInstance { .. })
}

/// Remove the inline graphics in `n`, the outlines of type, at any depth of its groups.
pub(crate) fn without_inlines(n: &mut Node) {
    let Some(children) = n.children_mut() else { return };
    children.retain(|c| !is_inline_graphic(c));
    for c in children.iter_mut().filter(|c| matches!(c.kind, NodeKind::Group { .. })) {
        without_inlines(Arc::make_mut(c));
    }
}

/// The letters of `art`, the outlines of type, and its painted frame, without its inline graphics.
/// `None` when it holds no inline graphic.
fn letters_of(art: &Node) -> Option<Node> {
    let mut holds = false;
    art.walk(&mut |n| holds |= is_inline_graphic(n));
    holds.then(|| {
        let mut letters = art.clone();
        without_inlines(&mut letters);
        letters
    })
}

/// The bounds that `measure` gives the [`letters_of`] `art`. `None` when it holds no inline graphic
/// or nothing else that has bounds.
fn letter_bounds(art: &Node, measure: impl FnOnce(&Node) -> Option<Rect>) -> Option<Rect> {
    measure(&letters_of(art)?)
}

/// Run `f` on the art of each inline graphic in `n`, a group of type's outlines, in order.
pub(crate) fn each_inline<'a>(n: &'a Node, f: &mut dyn FnMut(&'a Node)) {
    for c in n.children().into_iter().flatten() {
        if c.extras().inline_art {
            f(c);
        } else {
            each_inline(c, f);
        }
    }
}

/// [`each_inline`] to change the placed art. Plain symbol instance placeholders are skipped.
fn each_inline_mut(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    for c in n.children_mut().into_iter().flatten() {
        if c.extras().inline_art {
            f(Arc::make_mut(c));
        } else if c.children().is_some() {
            each_inline_mut(Arc::make_mut(c), f);
        }
    }
}

/// [`reshape_leaves_apart`] that, given `complete`, stops at the first effect that leaves a path in
/// the art with its shape, makes fewer copies than it asks for, or cannot reshape a linked mask
/// ([`Ran::complete`]), and sets `complete` to `false`; the art is then partly reshaped. A mesh
/// warp past the object budget also sets `complete` to `false`. With
/// [`ArtOf::Type`], effects take their reference box from the letters of the art when it holds inline
/// graphics too ([`letter_bounds`]). Without `complete`, an
/// evaluation that requires whole effects ([`crate::try_whole_effects`]) runs the same checks and
/// fails. The unlinked masks of a graph's copies of its designs in `art` take the effects as linked
/// ones do ([`linking_design_masks`]).
fn reshape_leaves_checked(
    art: &mut Node,
    fx: &[&Effect],
    owner: &[Effect],
    budget: Budget,
    flags: (bool, bool, ArtOf),
    doc: Option<&Document>,
    complete: Option<&mut bool>,
) -> crate::Carry {
    if fx.is_empty() {
        return crate::Carry::default();
    }
    // The raster effects in the art of a mask that follows then go through the Transform effects of `fx`.
    let seed = art.id.0;
    let outlined = |m: &Node| {
        let _later = crate::raster::LaterGroups::enter_listed(fx, seed);
        outlined_mask_art(doc, m, None)
    };
    linking_design_masks(art, None, &outlined, |art| {
        if complete.is_none() && crate::requires_whole_effects() {
            let mut full = true;
            let carry = reshape_linked_leaves(art, fx, owner, budget, flags, doc, Some(&mut full));
            if !full {
                crate::note_incomplete_effect();
            }
            return carry;
        }
        reshape_linked_leaves(art, fx, owner, budget, flags, doc, complete)
    })
}

/// Run `f` on `art` with the unlinked opacity masks of the graphs' copies of designs in it linked,
/// so that they follow what `f` does to the art as linked masks do, then unlink them again. `art`
/// is where [`MaskScope`] starts, and its own mask keeps its Link setting. The masks are told by a mark on
/// their objects ([`vectorcraft_doc::NodeExtras::design_mask_link`]), which copies keep, also those
/// of a Repeat, whose ids are 0, and by their [`MaskIds`], which the copies that effects make share.
/// In generated art, whose objects can share an id, a design's object whose mask has the ids of
/// another mask gets an id of its own while `f` runs. Masks that `f` makes, such as those of the
/// pieces of a warped image, stay linked.
///
/// The art of the masks that follow is replaced by what `outlined` gives for it before any mask is
/// linked ([`outline_moving_masks`]): the live objects in it are evaluated with the masks as they
/// are, and `f` moves the masks of designs in what they make. `h` is the map when `f` projects the
/// art.
pub(crate) fn linking_design_masks<T>(
    art: &mut Node,
    h: Option<&craft_geom::Homography>,
    outlined: &dyn Fn(&Node) -> Node,
    f: impl FnOnce(&mut Node) -> T,
) -> T {
    static RUNS: AtomicUsize = AtomicUsize::new(1);
    outline_moving_masks(art, MaskScope::default(), false, 0, h, outlined);
    let scope = MaskScope::default().at(art);
    let mut masks = DesignMasks { run: std::num::NonZeroUsize::new(RUNS.fetch_add(1, Ordering::Relaxed)), ..Default::default() };
    for c in art.children().into_iter().flatten() {
        masks.find(c, scope);
    }
    // A projection takes the linked mask of an image or mesh it is given ([`project_image_masks`]).
    let own = h.is_some() && matches!(art.kind, NodeKind::Image(_) | NodeKind::Mesh(_)) && art.extras().mask.as_ref().is_some_and(|m| m.linked);
    if own && let Some(m) = &art.extras().mask {
        masks.find(&m.art, scope.mask_art());
    }
    if masks.design.is_empty() {
        return f(art);
    }
    masks.others.retain(|ids| masks.design.contains(ids));
    if !masks.others.is_empty() {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            masks.used.insert(n.id);
        });
    }
    for c in art.children_mut().into_iter().flatten() {
        masks.link(c, scope);
    }
    if own && let Some(m) = art.extras_if_any().and_then(|x| x.mask.as_mut()) {
        masks.link(&mut m.art, scope.mask_art());
    }
    let out = f(art);
    let mut holders = HashSet::new();
    for c in art.children().into_iter().flatten() {
        masks.find_linked(c, &mut holders);
    }
    if own && let Some(m) = &art.extras().mask {
        masks.find_linked(&m.art, &mut holders);
    }
    for c in art.children_mut().into_iter().flatten() {
        masks.unlink(c, &holders);
    }
    if own && let Some(m) = art.extras_if_any().and_then(|x| x.mask.as_mut()) {
        masks.unlink(&mut m.art, &holders);
    }
    out
}

/// Replace the art of each opacity mask that follows `n` (its own mask with `own`), of the masks in
/// `n` and of the masks inside that art, by what `outlined` gives for it. `outer` is the scope
/// around `n`, which is `depth` masks deep, up to [`vectorcraft_doc::depth::MAX_DEPTH`]. These are
/// the masks of paths, compound paths, groups and layers, as [`each_linked_mask_mut`] reaches them,
/// and with `h` those of images and gradient meshes, and of the symbol instances in the art of masks
/// that move through `h`. A mask in an inline graphic that live evaluation leaves out counts as a
/// dropped graphic ([`noting_refusals`]). The art of a disabled mask, and of the masks of an object that
/// draws nothing, does not draw ([`crate::HiddenArt`]). The root of the art of any other mask draws also
/// when it is hidden, so the art of its own mask draws too.
fn outline_moving_masks(
    n: &mut Node,
    outer: MaskScope,
    own: bool,
    depth: usize,
    h: Option<&craft_geom::Homography>,
    outlined: &dyn Fn(&Node) -> Node,
) {
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !has_moving_mask(n, outer, own, depth, h) {
        return;
    }
    let scope = outer.at(n);
    let _hidden = n.draws_nothing().then(crate::HiddenArt::enter);
    noting_refusals(n.extras().inline_art, || {
        if outlines_mask_of(n, own, depth, h)
            && let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| scope.moves(m))
        {
            let _hidden = m.disabled.then(crate::HiddenArt::enter);
            let mut art = outlined(&m.art);
            let visible = art.visible;
            art.visible |= !crate::HiddenArt::on();
            outline_moving_masks(&mut art, scope.mask_art(), true, depth + 1, h, outlined);
            art.visible = visible;
            m.art = Arc::new(art);
        }
        if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
            for c in children.iter_mut() {
                if has_moving_mask(c, scope, true, depth, h) {
                    outline_moving_masks(Arc::make_mut(c), scope, true, depth, h, outlined);
                }
            }
        }
    });
}

/// Does [`outline_moving_masks`] replace the art of a mask of `n` or of an object in it?
fn has_moving_mask(n: &Node, outer: MaskScope, own: bool, depth: usize, h: Option<&craft_geom::Homography>) -> bool {
    let scope = outer.at(n);
    let mine = n.extras().mask.as_ref().is_some_and(|m| scope.moves(m)) && outlines_mask_of(n, own, depth, h);
    mine || match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| has_moving_mask(c, scope, true, depth, h)),
        _ => false,
    }
}

/// Is `n` an object whose own mask [`outline_moving_masks`] looks at?
fn outlines_mask_of(n: &Node, own: bool, depth: usize, h: Option<&craft_geom::Homography>) -> bool {
    match n.kind {
        NodeKind::Image(_) | NodeKind::Mesh(_) => h.is_some(),
        NodeKind::SymbolInstance { .. } => depth > 0 && h.is_some_and(|h| projection_through(n, h).is_some()),
        _ => own && reshapes_mask_of(n),
    }
}

/// The id of an object with an opacity mask, and the id of the mask's art.
type MaskIds = (NodeId, NodeId);

/// The masks [`linking_design_masks`] links.
#[derive(Default)]
struct DesignMasks {
    /// The mark on the objects whose masks this run links: a run inside another leaves its masks
    /// linked.
    run: Option<std::num::NonZeroUsize>,
    /// The ids of the masks.
    design: HashSet<MaskIds>,
    /// The ids of the other masks.
    others: HashSet<MaskIds>,
    /// Every id in the art, when an object in `design` needs an id of its own.
    used: HashSet<NodeId>,
    /// The ids given to objects for the time, with their own.
    given: HashMap<NodeId, NodeId>,
    /// Where the objects are that hold a mask in `design`, or have it themselves: the only ones
    /// [`Self::link`] copies when another document shares them.
    holders: HashSet<*const Node>,
}

impl DesignMasks {
    /// List the masks of `n`, of everything under it and inside the art of the masks that move,
    /// where `outer` is the scope around `n`. The art of a mask that stays is not looked at, as
    /// nothing in it moves. Returns whether one of the masks is a design's.
    fn find(&mut self, n: &Node, outer: MaskScope) -> bool {
        let scope = outer.at(n);
        let mut holds = false;
        if let Some(m) = n.extras().mask.as_deref() {
            holds = !m.linked && scope.moves(m);
            let ids = if holds { &mut self.design } else { &mut self.others };
            ids.insert((n.id, m.art.id));
            if scope.moves(m) {
                holds |= self.find(&m.art, scope.mask_art());
            }
        }
        for c in n.children().into_iter().flatten() {
            holds |= self.find(c, scope);
        }
        if holds {
            self.holders.insert(std::ptr::from_ref(n));
        }
        holds
    }

    /// Link the masks of designs that [`Self::find`] lists.
    fn link(&mut self, n: &mut Arc<Node>, outer: MaskScope) {
        if !self.holders.contains(&Arc::as_ptr(n)) {
            return;
        }
        let n = Arc::make_mut(n);
        let scope = outer.at(n);
        let (mut linked, mut shared) = (false, false);
        let owner = n.id;
        if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()) {
            linked = !m.linked && scope.moves(m);
            m.linked |= linked;
            shared = linked && self.others.contains(&(owner, m.art.id));
            // `holders` can list the art of a mask that stays when a mask that moves shares it.
            if m.linked {
                self.link(&mut m.art, scope.mask_art());
            }
        }
        if linked {
            n.extras_mut().design_mask_link = self.run;
        }
        if shared {
            let mut id = u64::MAX - self.given.len() as u64;
            while !self.used.insert(NodeId(id)) {
                id -= 1;
            }
            self.given.insert(NodeId(id), n.id);
            n.id = NodeId(id);
        }
        for c in n.children_mut().into_iter().flatten() {
            self.link(c, scope);
        }
    }

    /// Does `n` have the mark of this run?
    fn marked(&self, n: &Node) -> bool {
        let mark = n.extras().design_mask_link;
        mark.is_some() && mark == self.run
    }

    /// The id that `id` stands for.
    fn own_id(&self, id: NodeId) -> NodeId {
        self.given.get(&id).copied().unwrap_or(id)
    }

    /// Add to `holders` where the objects are that [`Self::unlink`] changes, and those that hold
    /// them, outside the art of masks that are not linked. Returns whether `n` is one.
    fn find_linked(&self, n: &Node, holders: &mut HashSet<*const Node>) -> bool {
        let mut holds = self.marked(n) || self.given.contains_key(&n.id);
        if let Some(m) = n.extras().mask.as_deref().filter(|m| m.linked) {
            holds |= self.design.contains(&(n.id, self.own_id(m.art.id)));
            holds |= self.find_linked(&m.art, holders);
        }
        for c in n.children().into_iter().flatten() {
            holds |= self.find_linked(c, holders);
        }
        if holds {
            holders.insert(std::ptr::from_ref(n));
        }
        holds
    }

    /// Undo [`Self::link`] in `n`, and in every copy of what it linked there, in the objects that
    /// `holders` lists ([`Self::find_linked`]). A mask made for a piece of an object has the
    /// object's id on its art too: it stays linked. Objects with id 0, which copies of different
    /// objects share, are told by their mark alone.
    fn unlink(&self, n: &mut Arc<Node>, holders: &HashSet<*const Node>) {
        if !holders.contains(&Arc::as_ptr(n)) {
            return;
        }
        let n = Arc::make_mut(n);
        let marked = self.marked(n);
        if marked {
            n.extras_mut().design_mask_link = None;
        }
        let owner = n.id;
        let given = self.given.get(&owner).copied();
        n.id = given.unwrap_or(owner);
        let (id, piece) = (n.id, given.is_some() || n.extras().warp_piece);
        if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()) {
            let ids = (id, self.own_id(m.art.id));
            let made = piece && m.art.id == owner;
            let told = id != NodeId(0) && self.design.contains(&ids) && (given.is_some() || !self.others.contains(&ids));
            m.linked &= !marked && (made || !told);
            self.unlink(&mut m.art, holders);
        }
        for c in n.children_mut().into_iter().flatten() {
            self.unlink(c, holders);
        }
    }
}

/// [`reshape_leaves_checked`] of art whose masks are linked where they follow the art, the art of
/// those masks outlined ([`linking_design_masks`]), with `complete` where the evaluation requires
/// whole effects.
fn reshape_linked_leaves(
    art: &mut Node,
    fx: &[&Effect],
    owner: &[Effect],
    budget: Budget,
    (apart, rows, mut of): (bool, bool, ArtOf),
    doc: Option<&Document>,
    mut complete: Option<&mut bool>,
) -> crate::Carry {
    let mut whole = crate::Carry::default();
    // An unavailable plug-in would be dropped even if the art has no paths on which to run it.
    if let Some(complete) = complete.as_deref_mut()
        && fx.iter().any(|e| {
            vectorcraft_plugins::effect::plugin_id(&e.id).is_some()
                && (vectorcraft_plugins::effect::installed(&e.id).is_none() || vectorcraft_plugins::effect::skipped(&e.id))
        })
    {
        *complete = false;
        return whole;
    }
    let masked = has_linked_mask(art, false);
    let mut masks_safe = true;
    each_linked_mask(art, false, 0, &mut |_, m| masks_safe &= leaves_safe(m));
    let art_stroke = art.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.width > 0.0);
    let style_safe = leaves_safe(art) && masks_safe && !art_stroke;
    let listed = fx;
    let opt_fx = crate::geometry::optimize_geometry_effects(fx, style_safe);
    let fx = opt_fx.as_slice();
    let seed = art.id.0;
    let mut used = art_cost(art);
    each_linked_mask(art, false, 0, &mut |_, m| used = used.plus(art_cost(m)));
    let max = budget.at_least(used);
    // Read before the effects run: a path's own copies don't make it art of several objects. The
    // same holds for the art of each mask, listed by the object it masks. When objects share an id
    // and their masks differ in it, each object is marked with its own. The pieces an effect that
    // [`works_on_art`] makes of a path are copied together too (`pieces`).
    let copy_whole = copies_whole(art);
    let mut pieces = false;
    let mut wholes = HashMap::new();
    let mut differ = false;
    each_linked_mask(art, false, 0, &mut |id, m| {
        let whole = copies_whole(m);
        differ |= *wholes.entry(id).or_insert(whole) != whole;
    });
    if differ {
        mark_masks_copied_whole(art, false, 0);
    }
    let mut warped = WarpedImages::new();
    // The raster effects of what the art holds follow each Transform effect that moves it once,
    // whatever its options, unless one of the effects makes copies ([`crate::raster::contents_step`],
    // [`follow_art`]).
    let held = listed.iter().any(|e| crate::raster::holds_back(e));
    // `owner` with the Transform effects left out so far hidden, which the reference points of the
    // later ones are measured from.
    let mut applied = Cow::Borrowed(owner);
    for (i, e) in fx.iter().enumerate() {
        // The raster effects that follow this effect then follow the Transform effects after it.
        let _later = (!held).then(|| crate::raster::LaterGroups::enter_listed(fx.get(i + 1..).unwrap_or_default(), seed));
        warped.refuse_unmeasured(art);
        let measure = |art: &Node| {
            let letters = if of == ArtOf::Type { letter_bounds(art, |letters| warped.bounds(doc, letters)) } else { None };
            letters.or_else(|| warped.reference_bounds(doc, art))
        };
        // Empty outlines (including art emptied by an earlier effect) have nothing left to reshape.
        let Some(bounds) = measure(art) else { break };
        let index = owner.iter().position(|x| std::ptr::eq(x, *e));
        let params = params_on(&applied, index.and_then(|i| applied.get(i)).unwrap_or(e), art, seed, measure);
        // Where a live-effect plug-in sits, which it is listed by when it is deferred.
        let effect = index.or_else(|| listed.iter().position(|x| std::ptr::eq(*x, *e)));
        // Its index when it is a Transform effect that moves the art once.
        let moving = index.filter(|_| e.id == "distort.transform" && !crate::raster::holds_back(e));
        let strict = complete.is_some();
        let (room, offset_later) = (copy_room(art), offset_later(fx, i));
        let made_of = of;
        let of_step = Cell::new(of);
        let step = Step {
            e,
            params: &params,
            bounds,
            seed,
            effect,
            apart,
            rows,
            of: of_step,
            pieces,
            doc,
            wholes: &wholes,
            held,
            strict,
            room,
            offset_later,
        };
        // Art with linked masks keeps its shape under an effect that a mask in it could not take
        // as the art it masks did, so no mask is left apart from its art.
        let before = masked.then(|| (art.clone(), used, crate::member_images::places_counted()));
        let ran = step.run(art, max, &mut used, copy_whole || pieces, Some(&mut warped), None, 0);
        of = step.of.get();
        pieces = pieces || (!copy_whole && works_on_art(e) && pieces_copy_whole(art));
        if !ran.complete()
            && let Some(complete) = complete.as_deref_mut()
        {
            *complete = false;
            if differ {
                unmark_masks_copied_whole(art);
            }
            return whole;
        }
        if (ran.masks || ran.short)
            && let Some((was, cost, counted)) = before
        {
            *art = was;
            used = cost;
            crate::member_images::uncount_places(counted);
            of = made_of;
            if let Some(i) = moving {
                crate::raster::leave_out(applied.to_mut(), i);
                whole.skip(i);
            }
            continue;
        }
        // A Transform effect that moves the art once and that nothing in it took (past the budget)
        // is left out ([`crate::Carry::hide_skipped`]), listed by its index in `owner`.
        if ran.kept
            && !ran.took
            && let Some(i) = moving
        {
            crate::raster::leave_out(applied.to_mut(), i);
            whole.skip(i);
        }
        if let Some(carry) = ran.whole {
            whole.push(carry);
        }
    }
    if !cut_warped_images(art, &warped)
        && let Some(complete) = complete
    {
        *complete = false;
    }
    if differ {
        unmark_masks_copied_whole(art);
    }
    whole
}

/// Mark each object with a linked mask that [`each_linked_mask`] reaches in `n` with
/// [`copies_whole`] of the mask's art ([`vectorcraft_doc::NodeExtras::mask_copied_whole`]).
fn mark_masks_copied_whole(n: &mut Node, own: bool, depth: usize) {
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !has_linked_mask(n, own) {
        return;
    }
    if own
        && reshapes_mask_of(n)
        && let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| m.linked)
    {
        let whole = copies_whole(&m.art);
        if has_linked_mask(&m.art, true) {
            mark_masks_copied_whole(Arc::make_mut(&mut m.art), true, depth + 1);
        }
        n.extras_mut().mask_copied_whole = Some(whole);
    }
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
        for c in children.iter_mut() {
            if has_linked_mask(c, true) {
                mark_masks_copied_whole(Arc::make_mut(c), true, depth);
            }
        }
    }
}

/// Take the marks of [`mark_masks_copied_whole`] off `n`, everything under it and its mask art.
fn unmark_masks_copied_whole(n: &mut Node) {
    fn marked(n: &Node) -> bool {
        let x = n.extras();
        x.mask_copied_whole.is_some() || x.mask.as_deref().is_some_and(|m| marked(&m.art)) || n.children().into_iter().flatten().any(|c| marked(c))
    }
    if n.extras().mask_copied_whole.is_some() {
        n.extras_mut().mask_copied_whole = None;
    }
    if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| marked(&m.art)) {
        unmark_masks_copied_whole(Arc::make_mut(&mut m.art));
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| marked(c)) {
        unmark_masks_copied_whole(Arc::make_mut(c));
    }
}

/// What the art that geometry effects reshape is made of. The objects that a live object makes have the
/// id 0, and so do the objects in them: their ids do not tell the pieces of one object from the members
/// of a group.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArtOf {
    /// The pieces of a path, a compound path or an image, or what the 3D effects of an object draw.
    Object,
    /// The outlines of type and its inline graphics.
    Type,
    /// The members of a group or layer, or what a symbol instance or a live object shows, in this many
    /// groups of copies, one inside another ([`copy_art`]).
    Members(usize),
}

impl ArtOf {
    /// [`Self::Members`] that no Transform effect copied.
    pub(crate) const MEMBERS: Self = Self::Members(0);

    /// What the art of `n`, which is no group or layer, is made of.
    pub(crate) fn object(n: &Node) -> Self {
        match n.kind {
            NodeKind::Text(_) => Self::Type,
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => Self::Object,
            _ => Self::MEMBERS,
        }
    }

    /// What `n` is made of, a group or layer or the art of the 3D effects of an object
    /// ([`vectorcraft_doc::NodeExtras::solid_art`]).
    pub(crate) fn group(n: &Node) -> Self {
        if n.extras().solid_art { Self::Object } else { Self::MEMBERS }
    }

    /// What the copies are made of that a Transform effect makes of the art of `source`, the group or
    /// layer with the effects before it ([`copied_container_art`]). Each earlier Transform effect whose
    /// copies carry raster effects made a level too. The copies of the art of 3D effects ([`Self::group`])
    /// are pieces of one object at every level.
    fn copies(source: &Node) -> Self {
        if Self::group(source) == Self::Object {
            return Self::Object;
        }
        let (mut before, mut levels) = (source.clone(), 1);
        while let Some(t) = copied_container_raster_at(&before) {
            before.appearance.effects.truncate(t);
            levels += 1;
        }
        Self::Members(levels)
    }

    /// This art after a Transform effect copied it whole.
    fn copied(self) -> Self {
        if let Self::Members(levels) = self { Self::Members(levels.saturating_add(1)) } else { self }
    }
}

/// One geometry effect of an object run over its art ([`reshape_leaves_apart`]): the effect, its
/// merged params, the reference box and seed of the object's art, where a deferred live-effect
/// plug-in is listed, whether each Transform copy becomes an object, the document that the
/// swatches and patterns of painted pieces are looked up in, [`copies_whole`] of the art of
/// each linked mask before the first effect, by the id of the object it masks (objects that share
/// an id can carry their own, [`mark_masks_copied_whole`]), and whether one of
/// the object's effects holds the raster effects in its art back from its Transform effects
/// ([`follow_art`]), whether incomplete plug-in results and Transform copies anywhere in the
/// art are reported (`strict`), and how many nodes the effect's copies can still add to the art and
/// its masks together ([`copy_room`]).
struct Step<'a> {
    e: &'a Effect,
    params: &'a serde_json::Value,
    bounds: Rect,
    seed: u64,
    effect: Option<usize>,
    apart: bool,
    rows: bool,
    /// What the art is made of. An effect that copies it whole adds a level.
    of: Cell<ArtOf>,
    /// Whether the art is copied whole as the pieces that an effect made of a path ([`pieces_copy_whole`]).
    pieces: bool,
    doc: Option<&'a Document>,
    wholes: &'a HashMap<NodeId, bool>,
    held: bool,
    strict: bool,
    room: Cell<isize>,
    /// Whether an Offset Path effect comes after this one.
    offset_later: bool,
}

/// Does an Offset Path come after effect `i` of `fx`, in the list or on a group around it?
fn offset_later(fx: &[&Effect], i: usize) -> bool {
    crate::raster::LaterGroups::offsets() || crate::offset::offsets(fx.iter().skip(i + 1).copied())
}

/// What [`Step::run`] did to a piece of art.
struct Ran {
    /// A path in the art kept its shape (past the budget or a failed plug-in run), or an image or
    /// symbol instance stayed where it is because its move was refused ([`copy_placed`]).
    kept: bool,
    /// A path, image or symbol instance in the art took the effect.
    took: bool,
    /// The linked opacity mask of an object in the art stayed as it was while the paths it masks
    /// took the effect, or could have ([`Step::reshape_masks`]).
    masks: bool,
    /// A Transform effect made fewer copies of a path, image or symbol instance than it asks for
    /// (past the budget or out of reach), where a linked mask could take a different number, or
    /// anywhere in the art for a [`Step`] with `strict`, which does not count empty paths.
    short: bool,
    /// How what paints the art as a whole follows the effect, when it does.
    whole: Option<crate::Carry>,
}

impl Ran {
    /// Nothing in the art kept its shape or made fewer copies, and every linked mask in it moved. Copies
    /// that a writer has no room for ([`vectorcraft_doc::live::copies_left_out`]) are missing from the
    /// art and its masks alike, so they don't count.
    fn complete(&self) -> bool {
        !self.kept && !self.masks && (!self.short || vectorcraft_doc::live::copies_left_out())
    }
}

impl Step<'_> {
    /// Run the effect over `art`, whose paths and those of the linked opacity masks in it keep to
    /// `max` together with what they cost so far (`used`). `copy_whole` is [`copies_whole`] of the
    /// art, or of a mask's art, before the first effect, or [`pieces_copy_whole`] after one.
    /// `warped` lists the images Warp effects bend in the art ([`WarpedImages`]); a mask's art has
    /// none. `mask_bounds` supplies the source reference box when `art` is a mask. Its own linked mask
    /// takes the effect too. `depth` counts the masks `art` is in. A live-effect plug-in that paints its
    /// pieces leaves images as they are, with their linked masks, frames and the shapes their fills and
    /// strokes paint ([`is_drawn_image`]), and the art of a symbol instance with a linked mask in it
    /// ([`stays_unpainted`]). It also leaves a mask's art, and art that holds other objects with
    /// linked masks, as they are and reports the masks as stayed: a mask can't take the pieces as the art it masks does. So does a Warp effect
    /// that bends an image with a linked mask. An inline graphic of type that holds such an image can
    /// keep its shape on its own. An ancestor's linked mask or clipping path that would take the
    /// Warp, or an ancestor's own fill or stroke, keeps the whole art as it is. Both cases record a
    /// graphic left as it was ([`INLINES_DROPPED`]). A graphic held on its own also reports a path
    /// that kept its shape. If a masked image still prevents Warp while an
    /// [`InlineFrame`] is held, record the skipped Warp as incomplete inline artwork too.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        art: &mut Node,
        max: Budget,
        used: &mut Budget,
        copy_whole: bool,
        mut warped: Option<&mut WarpedImages>,
        mask_bounds: Option<Rect>,
        depth: usize,
    ) -> Ran {
        let (e, params, bounds, seed) = (self.e, self.params, self.bounds, self.seed);
        let own = mask_bounds.is_some();
        let stayed = Ran { kept: false, took: false, masks: true, short: false, whole: None };
        // Art with a linked mask, which cannot take the pieces, takes the effect on its paths.
        if works_on_art(e) && !own && !has_linked_mask_past_images(art) {
            let mut kept = false;
            let outside = Outside { objects: false, pieces: true, images: true };
            let mut marks = crate::marks::mark_lines(art, stays_unpainted);
            let mut at = 0;
            let mut split = false;
            // Resolve rows that make pieces before using their geometry and paint.
            for_each_leaf_outside(art, outside, &mut |leaf| {
                let marked = marks.contains(&at);
                at += 1;
                if !marked && !leaf.is_clipping_path() && leaf.appearance.items.iter().any(item_makes_piece) {
                    transform_item_leaf(leaf, max, used, self.doc);
                    let transformed = matches!(leaf.kind, NodeKind::Group { .. });
                    split |= transformed;
                    kept |= !transformed;
                }
            });
            if kept {
                crate::note_incomplete_effect();
                return Ran { kept, took: false, masks: false, short: false, whole: None };
            }
            if split {
                marks = crate::marks::mark_lines(art, stays_unpainted);
            }
            if e.id.starts_with("convertToShape.") {
                art_shape(art, (e.id.as_str(), params), &marks, used);
                return Ran { kept, took: true, masks: false, short: false, whole: None };
            }
            let mut leaf_at = 0usize;
            for_each_leaf_outside(art, outside, &mut |leaf| {
                let place = leaf_at;
                leaf_at += 1;
                if marks.contains(&place) {
                    return;
                }
                let Some((path, _)) = leaf_geometry(leaf).filter(|_| leaf.opacity > 0.0) else { return };
                let before = Budget::of(&path);
                let room = max.minus(used.minus(before));
                if let Some(made) = art_leaf(leaf, (e.id.as_str(), params), &path, room) {
                    *used = used.minus(before).plus(made);
                } else {
                    crate::note_incomplete_effect();
                    kept = true;
                }
            });
            return Ran { kept, took: true, masks: false, short: false, whole: None };
        }
        if let Some(plugin) = painted_plugin(e) {
            if own || has_linked_mask_past_images(art) {
                return stayed;
            }
            let at = self.effect.map(|effect| vectorcraft_plugins::deferred::Stage { object: seed, effect, item: None });
            let mut kept = false;
            // The crop marks on copies stay lines, as under the other effects.
            let marks = crate::marks::mark_lines(art, stays_unpainted);
            let mut leaf_at = 0usize;
            for_each_leaf_outside(art, Outside { objects: false, pieces: true, images: true }, &mut |leaf| {
                let place = leaf_at;
                leaf_at += 1;
                if marks.contains(&place) {
                    return;
                }
                let Some((path, _)) = leaf_geometry(leaf) else { return };
                let before = Budget::of(&path);
                let room = max.minus(used.minus(before));
                if let Some(made) = paint_leaf(leaf, plugin, params, bounds, room, self.doc, at) {
                    *used = used.minus(before).plus(made);
                } else if self.strict && !(self.doc.is_none() && leaf_pieces_need_document(leaf, plugin, params, bounds, at)) {
                    kept = true;
                }
            });
            return Ran { kept, took: true, masks: false, short: false, whole: None };
        }
        // A Warp effect that bends images ([`mark_warped_images`]) bends an image's pixels, not the
        // art of its linked mask.
        let warp = e.id.strip_prefix("warp.").and_then(crate::warp::WarpStyle::from_id).filter(|_| crate::warp::bends(&e.id, params));
        if warp.is_some() && !own && has_masked_inline_under_mask_clip_or_paint(art, false) {
            INLINES_DROPPED.set(true);
            return stayed;
        }
        // Reserve the temporary image-key prefix while held graphics are still in the tree.
        if warp.is_some()
            && let Some(warped) = warped.as_deref_mut()
        {
            warped.reserve(art);
        }
        // In type's outlines, an inline graphic that holds such an image keeps its shape, with its
        // mask, while the letters and the other graphics take the effect.
        let held_inlines = if warp.is_some() && !own { take_masked_inlines(art) } else { vec![] };
        if warp.is_some() && has_masked_image(art) {
            if !held_inlines.is_empty() || INLINES.get().0 > 0 {
                INLINES_DROPPED.set(true);
            }
            put_back_inlines(art, held_inlines);
            return stayed;
        }
        let mut ran = self.run_effect(art, max, used, copy_whole, warped, mask_bounds, depth, warp);
        if !held_inlines.is_empty() {
            put_back_inlines(art, held_inlines);
            ran.kept = true;
            INLINES_DROPPED.set(true);
        }
        ran
    }

    /// The groups in `art` whose gradients follow the effect ([`group_marks`]). The images that
    /// earlier Warps bend (`warped`) are measured by their pieces only when such a group needs the
    /// bounds.
    fn marked_groups(&self, art: &Node, warped: Option<&WarpedImages>) -> Vec<GroupMark> {
        let mut groups = vec![];
        group_marks(self.doc, art, None, &mut groups);
        if !groups.is_empty()
            && let Some(images) = warped.and_then(|w| w.when_cut(art))
        {
            groups.clear();
            group_marks(self.doc, art, Some(images), &mut groups);
        }
        groups
    }

    /// The reference box of an effect measured with the strokes ([`crate::STROKE_BOUNDS`]) on `art`: a
    /// path or compound path, or the group that holds one while its own effects reshape it, which has
    /// its id ([`one_piece`]). It is [`Self::bounds`] for a group of other objects ([`Self::measured_in`]).
    fn stroked_bounds(&self, art: &Node) -> Rect {
        let mut bounds = self.bounds;
        let copies = if let ArtOf::Members(levels) = self.of.get() { levels } else { 0 };
        let mut waiting = vec![(art, copies)];
        while let Some((n, copies)) = waiting.pop() {
            if let Some((path, _)) = leaf_geometry(n) {
                // The strokes of the art are as the Transform effects before this one left them.
                bounds = bounds.union(crate::geometry::stroked_box(&self.e.id, self.params, &path, self.bounds, &GeomContext::of(n), 1.0));
            } else if let NodeKind::Group { children, .. } = &n.kind {
                // A copy and its crop marks are in a group that is no level of copies.
                let inside = if crate::marks::copy_in_marks(n).is_some() { copies } else { copies.saturating_sub(1) };
                waiting.extend(self.measured_in(art.id, n, children, copies).into_iter().map(|c| (c, inside)));
            }
        }
        bounds
    }

    /// Where [`Self::stroked_bounds`] looks for strokes among `children`, the members of `n`, a group in
    /// the art of the object `id`: in all of them when one has that id, else in none. The members of a
    /// group with the id 0 can have that id too, so what the art is made of ([`ArtOf`]) tells there.
    /// `copies` is how many groups of copies `n` is one of, itself and those inside it. Beside what the
    /// group itself paints, only the members that are paths count: a member's group has the id of the
    /// member. The lines of crop marks take the place of their group.
    fn measured_in<'n>(&self, id: NodeId, n: &'n Node, children: &'n [Arc<Node>], copies: usize) -> Vec<&'n Node> {
        let all = |held: bool| -> Vec<&'n Node> { if held { children.iter().map(|c| &**c).collect() } else { vec![] } };
        if id != NodeId(0) {
            return all(children.iter().any(|c| c.id == id));
        }
        let ArtOf::Members(_) = self.of.get() else { return all(!n.extras().inline_art) };
        if let Some((copy, marks)) = crate::marks::copy_in_marks(n) {
            return std::iter::once(copy).chain(marks.children().into_iter().flatten()).map(|c| &**c).collect();
        }
        if copies > 0 {
            return all(true);
        }
        let inner = painted_clip_inner_at(n);
        let own = |i: usize, c: &Node| inner == Some(i) || crate::group::is_own_paint_art(c, id);
        if !children.iter().enumerate().any(|(i, c)| own(i, c)) {
            return vec![];
        }
        let is_path = |c: &Node| matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
        let counted = children.iter().enumerate().filter(|(i, c)| own(*i, c) || is_path(c));
        counted.map(|(_, c)| &**c).collect()
    }

    /// [`copy_art`] of `art` with the map `m`, `copies` and `options` of a Transform effect. Where `art`
    /// is the pieces of one path whose copies carry the raster effects of its fills and strokes
    /// (`pieces` and `rows`), those of each copy follow its map, as [`follow_copies`] has them, and Scale
    /// Strokes & Effects doesn't scale them a second time. Returns what the art then costs.
    fn copy_together(&self, art: &mut Node, m: Affine, copies: usize, options: crate::distort::TransformOptions, max: Budget) -> Budget {
        let follows = self.pieces && self.rows;
        let mut scaling = copy_scaling(options);
        if follows {
            scaling.effects = options.strokes.then_some(scale_unfollowed as fn(&mut Effect, f64));
        }
        let (made, wrapped) = copy_art(art, m, copies, scaling, max, &self.room);
        if follows && wrapped {
            follow_whole_copies(art, m);
        }
        if wrapped {
            self.of.set(self.of.get().copied());
        }
        made
    }

    /// [`Step::run`] of an effect other than a painted plug-in, with `warp` the style of a Warp
    /// effect that bends the art.
    #[allow(clippy::too_many_arguments)]
    fn run_effect(
        &self,
        art: &mut Node,
        max: Budget,
        used: &mut Budget,
        copy_whole: bool,
        mut warped: Option<&mut WarpedImages>,
        mask_bounds: Option<Rect>,
        depth: usize,
        warp: Option<crate::warp::WarpStyle>,
    ) -> Ran {
        let (e, params, seed) = (self.e, self.params, self.seed);
        let own = mask_bounds.is_some();
        let bounds =
            mask_bounds.unwrap_or_else(|| if crate::geometry::measures_strokes(&e.id, params) { self.stroked_bounds(art) } else { self.bounds });
        // Placed gradients follow a Transform effect, Free Distort and the Warp effects
        // ([`crate::Carry`]): under Free Distort and Warp (`boxes`) each path's move and scale from
        // its bounds before the effect to its bounds after it. Under those and the other effects,
        // the placed gradients of type's outlines in `art` (`outline_text`) move and scale with
        // the outlines' bounds. A Transform effect moves them itself, on each of its copies.
        let follows = crate::Carry::follows(&e.id, params, bounds, seed);
        let boxes = follows && crate::Carry::by_bounds(&e.id);
        let mut outlines = vec![];
        if e.id != "distort.transform" && (!follows || boxes) {
            type_outline_bounds(art, &mut outlines);
        }
        let mut leaves = vec![];
        if boxes {
            leaf_bounds(art, &mut leaves);
        }
        let groups = if follows { self.marked_groups(art, warped.as_deref()) } else { vec![] };
        // The places of the paths that kept their shape (past the budget), in the order
        // [`for_each_leaf`] visits the paths; each is marked too ([`holds_kept`]). And the ids of the
        // leaves transformed as objects, whose linked masks move with them.
        let mut kept_leaves = HashSet::new();
        let mut leaf_at = 0usize;
        // The crop marks on copies stay lines: only a Transform effect changes them.
        let marks = if e.id == "distort.transform" { HashSet::new() } else { crate::marks::mark_lines(art, |_| false) };
        let mut moved_ids = HashSet::new();
        let transform = (e.id == "distort.transform").then(|| {
            let (m, copies) = crate::distort::transform_map(bounds, params, seed);
            let options = crate::distort::TransformOptions::of(params);
            (m, copies, options, crate::distort::transform_affine(bounds, params, seed))
        });
        // What the effect does to the raster effects in the art, when they follow it.
        let raster_map = if self.held { None } else { crate::raster::contents_step(std::slice::from_ref(e), seed) };
        // In a mask's art, images and symbol instances take only a Transform effect
        // ([`transform_placed`]): a mask's art that holds one can't take another effect as the art
        // it masks does.
        if own && transform.is_none() && (is_placed(art) || placed_count(art) > 0) {
            return Ran { kept: false, took: false, masks: true, short: false, whole: None };
        }
        // A mask's art that is one object copied whole is copied with its own mask, as a path is.
        if let Some((m, copies, options, _)) = transform
            && copies > 0
            && own
            && is_whole_object(art)
            && art.geometric_bounds().is_some()
        {
            let before = copy_cost(art);
            let (made, count) = copy_object(art, m, copies, copy_scaling(options), max.minus(used.minus(before)), &self.room);
            *used = used.minus(before).plus(made);
            let short = count < copies;
            return Ran { kept: false, took: true, masks: false, short, whole: None };
        }
        // Art of several objects is copied whole, so the copies don't interleave member by member.
        // The copies of its members carry their linked masks, moved with them.
        if let Some((m, copies, options, _)) = transform
            && copies > 0
            && copy_whole
        {
            if !own {
                *used = self.copy_together(art, m, copies, options, max);
                let short = self.strict && art.children().is_some_and(|c| c.iter().filter(|c| !c.is_guide()).count() <= copies);
                return Ran { kept: false, took: true, masks: false, short, whole: None };
            }
            // A mask's art: its copies keep to what the rest of the art leaves of `max`, and the
            // linked mask of the art itself takes them too. That mask's art stays in `used`, as
            // [`copy_art`] counts only the members.
            let before = copy_cost(art);
            let rest = used.minus(before).plus(art.extras().mask.as_deref().map_or(Budget { anchors: 0, lines: 0 }, |k| copy_cost(&k.art)));
            // Art that its own effects left empty has nothing to copy.
            let empty = art.geometric_bounds().or_else(|| apart_overlap_bounds(art)).is_none();
            let (made, _) = copy_art(art, m, copies, copy_scaling(options), max.minus(rest), &self.room);
            *used = rest.plus(made);
            let short = !empty && art.children().is_some_and(|c| c.iter().filter(|c| !c.is_guide()).count() <= copies);
            let none = HashSet::new();
            let masks = self.reshape_own_mask(art, &MaskStep { bounds, moved: &none, kept: false, objects: false }, max, used, depth);
            return Ran { kept: false, took: true, masks, short, whole: None };
        }
        // A shortfall in the copies matters for the objects a linked mask above them covers, which
        // the mask would take a different number of copies than, and anywhere in a mask's art.
        let watch = transform.is_some_and(|(_, copies, options, _)| copies > 0 && options.objects) && (own || has_linked_mask(art, false));
        let mut covered = HashSet::new();
        if watch && !own {
            masked_ids(art, false, &mut covered);
        }
        let counts = |id: NodeId| self.strict || (watch && (own || covered.contains(&id)));
        let mut short = false;
        let mut took = false;
        // An image drawn with its own effects, and an object with a linked mask that is drawn as
        // several pieces, are copied whole, each copy with the mask moved with it, and their pieces
        // and masks take nothing more below.
        let objects = transform.is_some_and(|(_, copies, _, _)| copies > 0);
        if objects && let Some(marked) = mark_lone_letters(art) {
            *art = marked;
        }
        if let Some((m, copies, options, _)) = transform
            && objects
        {
            each_whole_object(art, &mut |object| {
                let before = copy_cost(object);
                // An object that its own effects left without art has nothing to copy.
                if object.geometric_bounds().is_none() {
                    return;
                }
                let (made, count) = copy_object(object, m, copies, copy_scaling(options), max.minus(used.minus(before)), &self.room);
                *used = used.minus(before).plus(made);
                took = true;
                short |= counts(object.id) && count < copies;
            });
        }
        // The triangles that a drawn image's own Warp cut it into move with a Transform effect, and
        // with a Warp effect below ([`mark_warped_images`]). Other effects reshape its frame alone.
        let moves_pixels = transform.map_or(warp.is_some() && warped.is_some(), |(_, copies, options, _)| copies == 0 && options.objects);
        let images_before = if moves_pixels { drawn_images(art, transform.is_none()) } else { vec![] };
        for_each_leaf_outside(art, Outside { objects, pieces: transform.is_none(), images: false }, &mut |leaf| {
            let at = leaf_at;
            leaf_at += 1;
            if marks.contains(&at) {
                return;
            }
            let Some((path, rule)) = leaf_geometry(leaf) else { return };
            // What the other paths leave of the budget.
            let before = Budget::of(&path);
            let room = max.minus(used.minus(before));
            if let Some((m, copies, options, map)) = transform {
                // Transform Patterns and Scale Strokes & Effects change each copy's fills and
                // strokes; a gradient paints each copy by itself, not the one piece the copies
                // make together; and Expand Appearance (`apart`) makes each copy an object.
                // Fills and strokes that stack paint each copy below the one before (#5920, #6316).
                // Each copy of a path with a linked mask carries the mask, moved with it.
                // With `rows`, each copy carries the raster effects of its fills and strokes,
                // following that copy's map. Each copy of a member with a placed image has
                // its own placement.
                let rows = self.rows && copies > 0 && leaf.appearance.items.iter().any(follows_row_raster);
                let separate = copies > 0
                    && (self.apart
                        || rows
                        || crate::member_images::has_place(leaf)
                        || leaf.appearance.has_unplaced_gradient()
                        || leaf.appearance.has_placed_gradient()
                        || paints_copies_apart(&leaf.appearance, &path, rule)
                        || leaf.extras().mask.as_ref().is_some_and(|m| m.linked));
                // The copies of a path replace it by a group of them, the path included. A compound
                // path left as it is has members, not copies.
                let copied = |leaf: &Node| if matches!(leaf.kind, NodeKind::Group { .. }) { leaf.children().map_or(0, Vec::len) } else { 0 };
                if options.reach_appearance() {
                    let follows = raster_map.is_some() || rows;
                    let (made, moved) = transform_leaf(leaf, &path, map, copies, options, (room, &self.room), follows, None);
                    *used = used.minus(before).plus(made);
                    took |= moved;
                    if moved && rows {
                        follow_copies(leaf, map, None);
                    }
                    if moved {
                        // With Transform Objects off the path stays, and its mask takes the
                        // effect's stroke and pattern changes as its own art.
                        if options.objects {
                            moved_ids.insert(leaf.id);
                        }
                        // An empty path has nothing to copy.
                        short |= copies > 0 && counts(leaf.id) && copied(leaf) <= copies && !path.is_empty();
                    } else {
                        leaf.extras_mut().kept_shape = true;
                        kept_leaves.insert(at);
                    }
                    return;
                }
                if separate {
                    let scaling = vectorcraft_doc::Scaling { keep_fit_when_flat: true, ..Default::default() };
                    let made = copy_leaf(leaf, &path, m, copies, scaling, (room, &self.room), None);
                    if rows {
                        follow_copies(leaf, m, None);
                    }
                    *used = used.minus(before).plus(made);
                    took = true;
                    moved_ids.insert(leaf.id);
                    short |= counts(leaf.id) && copied(leaf) <= copies && !path.is_empty();
                    return;
                }
            }
            let map = transform.as_ref().filter(|(_, copies, ..)| self.offset_later && *copies > 0).map(|(m, ..)| *m);
            let copied = crate::geometry::Copied { map, rule };
            let whole = path;
            let path = copied.source(&whole);
            let stage = self.effect.map(|effect| vectorcraft_plugins::deferred::Stage { object: seed, effect, item: None });
            let ctx = GeomContext { seed, stage, ..GeomContext::of(leaf) };
            let out = charging_members(|| apply_counted(&e.id, params, &path, bounds, &ctx, room, self.strict)).and_then(|out| {
                // The subpaths that a fill of the path keeps ([`one_piece`]) take the effect with it.
                let effect = (e.id.as_str(), params, bounds);
                let items = crate::geometry::advanced_parts(&leaf.appearance.items, effect, (&whole, &out, copied), &ctx, room)?;
                Some((out, items))
            });
            let Some((out, items)) = out else {
                leaf.extras_mut().kept_shape = true;
                kept_leaves.insert(at);
                return;
            };
            took = true;
            if let Some(items) = items {
                leaf.appearance.items = items;
            }
            // A Transform effect's copies of a path are subpaths of it, each with the path's anchors.
            if counts(leaf.id)
                && let Some((_, copies, _, _)) = transform
            {
                short |= out.anchor_count() < path.anchor_count().saturating_mul(copies.saturating_add(1));
            }
            let out = copied.together(out, path.subpaths.len());
            *used = used.minus(before).plus(Budget::of(&out));
            if follows && !boxes {
                // A gradient fitted to the path fits the path's own bounds.
                let carry = crate::Carry::of(&e.id, params, bounds, path.bounds(), None, seed);
                if carry.moves(&leaf.appearance) {
                    carry.apply(&mut leaf.appearance);
                }
            }
            // Copies that are subpaths of the path make it a compound path with a member for each. As
            // for the other copies of a path without a mask ([`copy_leaf`]), the budget alone limits
            // them, and they leave less room to the objects copied after it.
            if objects {
                let grown = compound_members(&out).saturating_add(1).saturating_sub(leaf.count());
                self.room.set(self.room.get() - room_for(grown));
            }
            set_geometry(leaf, out, rule);
        });
        // Without copies, the raster effects around a member's drawn paths change as [`transform_leaf`]
        // changes those of a path: Scale Strokes & Effects scales them, and the user space of an SVG
        // filter moves with the paths. [`follow_art`] moves the ones that follow the effect.
        if let Some((_, 0, options, map)) = transform
            && options.reach_appearance()
        {
            let k = vectorcraft_doc::Scaling::factor(map).filter(|k| options.strokes && k.is_finite() && *k > 0.0);
            let scale = if raster_map.is_some() { scale_unfollowed } else { crate::scale_effect };
            each_drawn_object(art, own, &mut |appearance| {
                if let Some(k) = k {
                    appearance.scale_effects(k, scale);
                }
                if options.objects && appearance.has_svg_filter() {
                    appearance.transform_svg_filters(map);
                }
            });
        }
        if boxes {
            rebase_leaves(art, &mut leaves.into_iter());
        }
        // Warp bends images too: each one's pixels follow the warp's map over the same box. The
        // images are cut into pieces once, after the last effect ([`cut_warped_images`]). An image
        // whose clipping frame kept its shape (past the budget) keeps its pixels as they are.
        if let Some(style) = warp
            && let Some(warped) = warped.as_deref_mut()
        {
            let f: WarpMap = Rc::from(crate::warp::warp_map(bounds, style, params));
            mark_warped_images(art, &f, &kept_leaves, false, &mut 0, warped);
        }
        // How many images and symbol instances stayed where they are, each marked ([`holds_kept`]).
        let mut stayed = 0;
        if let Some((m, copies, options, _)) = transform
            && options.objects
        {
            // A mask's art that is one image or symbol instance is placed as the only member of a
            // group of it.
            let root = is_placed(art);
            if root {
                let id = art.id;
                let one = std::mem::replace(art, Node::group(id, vec![]));
                *art = Node::group(id, vec![Arc::new(one)]);
            }
            let placed = if self.strict {
                placed_outside(art, objects)
            } else if watch {
                masked_placed(art, own)
            } else {
                0
            };
            // Scale Strokes & Effects leaves the raster effects that follow the effect to
            // [`follow_art`].
            let mut scaling = copy_scaling(options);
            if raster_map.is_some() {
                scaling.effects = options.strokes.then_some(scale_unfollowed as fn(&mut Effect, f64));
            }
            stayed = transform_placed(art, m, copies, scaling, &self.room);
            // Images and symbol instances take the effect whatever the budget, except those whose move
            // was refused.
            took = took || placed_count(art) > stayed;
            if self.strict || watch {
                let after = if self.strict { placed_outside(art, objects) } else { masked_placed(art, own) };
                short |= after < placed.saturating_mul(copies.saturating_add(1));
            }
            if root && let Some([one]) = art.children().map(Vec::as_slice) {
                *art = (**one).clone();
            }
        }
        // An image drawn with its own effects stays whole as it was when its frame, or a path its
        // fills and strokes paint, kept its shape (past the budget), when its pixels could not be moved
        // past the steps left for 3D geometry ([`copy_placed`]), or when the art has no room for
        // the pieces of the images a Warp effect bends ([`cut_warped_images`]). The effect moved the
        // art only when something else took it.
        let uncut = warp.is_some()
            && !images_before.is_empty()
            && warped.as_deref().is_some_and(|w| !w.images.is_empty() && !w.fits(art, crate::distort::max_copy_objects()));
        let mut kept = !kept_leaves.is_empty() || stayed > 0;
        if uncut || kept {
            let placed = put_back_kept_images(art, images_before, uncut, &mut kept_leaves, used);
            took &= placed == 0 || kept_leaves.len() < leaf_at || placed_count(art) > placed;
            kept |= placed > 0;
        }
        crate::member_images::follow_transform(art, transform);
        // A mask's art takes them as a group inside the art: its own raster effects follow too.
        if let Some(a) = raster_map {
            follow_art(art, a, Some(&moved_ids), own.then_some(Affine::IDENTITY), depth);
        }
        if outlines.iter().any(Option::is_some) {
            rebase_type_outlines(art, &mut outlines.into_iter());
        }
        // Under Transform copies, a mask takes the copies as the paths it masks do; the copies of a
        // path with a mask of its own each carry it ([`copy_leaf`], [`copy_object`]).
        let masks = self.reshape_masks(art, own, &MaskStep { bounds, moved: &moved_ids, kept, objects }, max, used, depth);
        // What paints the art as a whole, and the own fills and strokes of the groups inside it,
        // follow their bounds under Free Distort and Warp (they stay when no path changed them).
        // Each stays when a path under it that its bounds measure kept its shape (past the budget).
        let mut after = vec![];
        let images = if groups.is_empty() { None } else { warped.as_deref().and_then(|w| w.when_cut(art)) };
        let held = (!groups.is_empty() || kept) && group_marks(self.doc, art, images, &mut after).1;
        if kept {
            unmark_kept(art);
        }
        if !groups.is_empty() {
            carry_groups(art, groups, after, &|from, to| crate::Carry::of(&e.id, params, bounds, from, to, seed));
        }
        let drawn =
            warped.as_deref().map_or_else(|| clip_bounds(self.doc, art).or_else(|| apart_overlap_bounds(art)), |w| w.reference_bounds(self.doc, art));
        let whole = (follows && !held).then(|| crate::Carry::of(&e.id, params, bounds, Some(bounds), drawn, seed));
        Ran { kept, took, masks, short, whole }
    }

    /// Run the effect over the art of the linked opacity mask of `n` (with `own`) and of each path,
    /// compound path, group and layer under it, with the art's reference box, as the paths the mask
    /// covers take it: the mask moves and bends with what it masks. The mask of a leaf transformed
    /// as an object moves with it and needs no separate reshape. A mask stays as it was
    /// past [`vectorcraft_doc::depth::MAX_DEPTH`] masks inside masks, and for the reasons
    /// [`Step::reshape_own_mask`] gives. Returns whether a mask stayed for one of those reasons.
    fn reshape_masks(&self, n: &mut Node, own: bool, step: &MaskStep, max: Budget, used: &mut Budget, depth: usize) -> bool {
        if depth >= vectorcraft_doc::depth::MAX_DEPTH || !has_linked_mask(n, own) {
            return false;
        }
        // Everything in an object left as it was stays, its masks too.
        if n.extras().kept_shape {
            return true;
        }
        let mut stayed = own && self.reshape_own_mask(n, step, max, used, depth);
        if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
            for c in children.iter_mut() {
                if has_linked_mask(c, true) && !(step.objects && is_whole_object(c)) {
                    stayed |= self.reshape_masks(Arc::make_mut(c), true, step, max, used, depth);
                }
            }
        }
        stayed
    }

    /// Run the effect over the art of the linked opacity mask of `n` itself, when `n` is a path,
    /// compound path, group or layer whose mask does not move with an object transform
    /// ([`moved_as_leaf`]). The mask stays as it is when a path it masks keeps its shape, and when
    /// its own art cannot take the effect whole: a path in it would keep its shape, its copies
    /// would stop short, or a mask inside it would stay
    /// (no mask is left half moved). Returns whether the mask stayed for one of those reasons.
    fn reshape_own_mask(&self, n: &mut Node, step: &MaskStep, max: Budget, used: &mut Budget, depth: usize) -> bool {
        if depth >= vectorcraft_doc::depth::MAX_DEPTH || !reshapes_mask_of(n) || moved_as_leaf(n, step.moved) {
            return false;
        }
        let stays = step.kept && holds_kept(n);
        let whole = n.extras().mask_copied_whole.or_else(|| self.wholes.get(&n.id).copied());
        let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| m.linked) else { return false };
        let before = (*used, self.room.get(), crate::member_images::places_counted());
        let mut art = (*m.art).clone();
        let whole = whole.unwrap_or_else(|| copies_whole(&art));
        let ran = (!stays).then(|| self.run(&mut art, max, used, whole, None, Some(step.bounds), depth + 1));
        match ran {
            Some(ran) if ran.complete() => {
                // What paints the mask's art as a whole follows the effect as the art does.
                if let Some(carry) = ran.whole
                    && carry.moves(&art.appearance)
                {
                    carry.apply(&mut art.appearance);
                }
                m.art = Arc::new(art);
                false
            }
            _ => {
                *used = before.0;
                self.room.set(before.1);
                crate::member_images::uncount_places(before.2);
                true
            }
        }
    }
}

/// The source art's reference box, the ids of leaves transformed as objects (`moved`), and whether
/// an object kept its shape (`kept`), which [`holds_kept`] finds. With `objects`, the objects drawn as several pieces that are copied
/// whole ([`is_whole_object`]) took the effect whole. [`Step::reshape_masks`] leaves the linked masks
/// of moved leaves, of those objects and of objects holding kept paths as they are.
struct MaskStep<'a> {
    bounds: Rect,
    moved: &'a HashSet<NodeId>,
    kept: bool,
    objects: bool,
}

/// Is `n` art that a Transform effect's copies copy whole: what an image or a symbol instance draws
/// with its own geometry effects, or a path or compound path with a linked opacity mask, which
/// [`own_effects_art`] marks ([`vectorcraft_doc::NodeExtras::drawn_object`],
/// [`vectorcraft_doc::NodeExtras::drawn_instance`]), or the art of an object that names a place for its own
/// images ([`crate::member_images::has_place`]), alone or in the group around all the images of the object
/// ([`crate::member_images::is_around_own_images`])? The art of an image or a path is a group of
/// paths, and of clip groups of an image, that all have its id. The pieces that Expand Appearance puts
/// in the document have ids of their own.
fn is_whole_object(n: &Node) -> bool {
    /// Do the pieces of `n` all have `id`? `image` is set when one is an image.
    fn pieces(n: &Node, id: NodeId, image: &mut bool) -> bool {
        n.id == id
            && match &n.kind {
                NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => true,
                NodeKind::Image(_) => {
                    *image = true;
                    true
                }
                NodeKind::Group { children, .. } => children.iter().all(|c| pieces(c, id, image)),
                _ => false,
            }
    }
    let mut image = false;
    matches!(n.kind, NodeKind::Group { .. })
        && (crate::member_images::has_place(n)
            || crate::member_images::is_around_own_images(n)
            || n.extras().drawn_object && (n.extras().drawn_instance || pieces(n, n.id, &mut image) && (image || has_own_linked_mask(n))))
}

/// Run `f` on each [`is_whole_object`] under `n`, which `f` may replace.
fn each_whole_object(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    fn holds(n: &Node) -> bool {
        is_whole_object(n) || n.children().into_iter().flatten().any(|c| holds(c))
    }
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &mut n.kind else { return };
    for c in children.iter_mut().filter(|c| holds(c)) {
        if is_whole_object(c) {
            f(Arc::make_mut(c));
        } else {
            each_whole_object(Arc::make_mut(c), f);
        }
    }
}

/// Which paths [`for_each_leaf_outside`] leaves out: with `objects` those of each
/// [`is_whole_object`], with `pieces` the triangles clipping the pieces of a warped image in the art of
/// an object's own effects ([`is_drawn_piece`]), and with `images` everything in an image drawn with
/// its own effects, and in the art of a symbol instance with a linked opacity mask in it
/// ([`stays_unpainted`]).
#[derive(Clone, Copy)]
struct Outside {
    objects: bool,
    pieces: bool,
    images: bool,
}

/// [`for_each_leaf`] on the paths under `n` that `outside` does not leave out.
fn for_each_leaf_outside(n: &mut Node, outside: Outside, f: &mut dyn FnMut(&mut Node)) {
    fn walk(n: &mut Node, drawn: bool, outside: Outside, f: &mut dyn FnMut(&mut Node)) {
        let drawn = drawn || n.extras().drawn_object;
        match &mut n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                for c in children.iter_mut() {
                    let whole = outside.objects && is_whole_object(c) || outside.images && stays_unpainted(c);
                    if !(whole || outside.pieces && drawn && is_drawn_piece(c)) {
                        walk(Arc::make_mut(c), drawn, outside, f);
                    }
                }
            }
            _ => for_each_leaf(n, f),
        }
    }
    walk(n, false, outside, f);
}

/// Is `n`, in the art of an object's own effects ([`vectorcraft_doc::NodeExtras::drawn_object`]), one
/// of the pieces that a Warp effect of an image cut it into?
pub(crate) fn is_drawn_piece(n: &Node) -> bool {
    vectorcraft_doc::live::warp_piece_corners(n).is_some()
}

/// Does `n` carry its mask through a leaf's object transform? A group or layer can share an id
/// with a transformed member, but its own mask takes the effect separately. A path that kept its
/// shape can share an id with one that moved, in the art of another instance of its symbol.
fn moved_as_leaf(n: &Node, moved: &HashSet<NodeId>) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && moved.contains(&n.id) && !n.extras().kept_shape
}

/// Is `n` an object whose linked opacity mask a geometry effect on the art it is in reshapes with
/// it: a path, compound path, group or layer? An image or symbol instance moves its mask only
/// with the map a Transform effect places it by ([`transform_placed`]).
fn reshapes_mask_of(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// Does `n` (with `own`) or a path, compound path, group or layer under it carry a linked opacity
/// mask that [`Step::reshape_masks`] reshapes?
fn has_linked_mask(n: &Node, own: bool) -> bool {
    let mine = own && reshapes_mask_of(n) && n.extras().mask.as_ref().is_some_and(|m| m.linked);
    mine || match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().any(|c| has_linked_mask(c, true)),
        _ => false,
    }
}

/// [`has_linked_mask`] of what is under `n`, leaving out the images and symbol instances drawn with
/// their own effects ([`is_drawn_image`], [`vectorcraft_doc::NodeExtras::drawn_instance`]).
fn has_linked_mask_past_images(n: &Node) -> bool {
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return false };
    let whole = |c: &Node| c.extras().drawn_instance || is_drawn_image(c);
    children.iter().any(|c| !whole(c) && (has_own_linked_mask(c) || has_linked_mask_past_images(c)))
}

/// Run `f` on the id of `n` (with `own`) and of each path, compound path, group and layer under it
/// that carries a linked opacity mask, with the art of that mask, and on the masks inside that
/// art, as [`Step::reshape_masks`] reaches them: `depth` masks deep already, up to
/// [`vectorcraft_doc::depth::MAX_DEPTH`].
fn each_linked_mask(n: &Node, own: bool, depth: usize, f: &mut dyn FnMut(NodeId, &Node)) {
    if depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    if own
        && reshapes_mask_of(n)
        && let Some(m) = n.extras().mask.as_deref().filter(|m| m.linked)
    {
        f(n.id, &m.art);
        each_linked_mask(&m.art, true, depth + 1, f);
    }
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &n.kind {
        for c in children {
            each_linked_mask(c, true, depth, f);
        }
    }
}

/// [`each_linked_mask`] that changes the art of each mask: `f` runs on a mask's art before the
/// masks inside it are reached.
fn each_linked_mask_mut(n: &mut Node, own: bool, depth: usize, f: &mut dyn FnMut(&mut Node)) {
    if depth >= vectorcraft_doc::depth::MAX_DEPTH || !has_linked_mask(n, own) {
        return;
    }
    if own
        && reshapes_mask_of(n)
        && let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| m.linked)
    {
        let art = Arc::make_mut(&mut m.art);
        f(art);
        each_linked_mask_mut(art, true, depth + 1, f);
    }
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
        for c in children.iter_mut() {
            if has_linked_mask(c, true) {
                each_linked_mask_mut(Arc::make_mut(c), true, depth, f);
            }
        }
    }
}

/// Does [`Step::reshape_masks`] reshape the linked opacity mask of `n` itself?
fn has_own_linked_mask(n: &Node) -> bool {
    reshapes_mask_of(n) && n.extras().mask.as_ref().is_some_and(|m| m.linked)
}

/// Add to `out` the ids of the objects under `n` that the linked opacity mask of an object above
/// them covers (every one of them with `under`).
fn masked_ids(n: &Node, under: bool, out: &mut HashSet<NodeId>) {
    for c in n.children().into_iter().flatten() {
        if under {
            out.insert(c.id);
        }
        // The pieces of an object copied whole have its id, and each of its copies carries its mask.
        if under || !is_whole_object(c) {
            masked_ids(c, under || has_own_linked_mask(c), out);
        }
    }
}

/// How many images and symbol instances under `n` the linked opacity mask of an object above them
/// covers (every one of them with `under`), outside the objects copied whole ([`is_whole_object`]).
fn masked_placed(n: &Node, under: bool) -> usize {
    let members = n.children().into_iter().flatten().filter(|c| !is_whole_object(c));
    members.map(|c| usize::from(under && is_placed(c)) + masked_placed(c, under || has_own_linked_mask(c))).sum()
}

/// Do the paths under `n` that [`for_each_leaf`] visits all fill by the non-zero rule without a
/// stroke that paints? Effects then reshape their outlines alike in any order that the
/// optimization of [`crate::geometry::optimize_geometry_effects`] takes.
fn leaves_safe(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            let has_stroke = n.appearance.stroke().is_some_and(|s| !s.paint.is_none() && s.width > 0.0);
            leaf_geometry(n).is_none_or(|(_, rule)| rule == FillRule::NonZero && !has_stroke)
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().all(|c| leaves_safe(c)),
        _ => true,
    }
}

/// Is there an image with a linked opacity mask among the members of `n`, or among its groups'
/// and layers' members, which [`mark_warped_images`] walks?
fn has_masked_image(n: &Node) -> bool {
    let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return false };
    children.iter().any(|c| match c.kind {
        NodeKind::Image(_) => c.extras().mask.as_ref().is_some_and(|m| m.linked),
        _ => has_masked_image(c),
    })
}

/// Does an inline graphic among the members of `n` that holds a masked image
/// ([`has_masked_image`]) sit under a linked opacity mask or clipping path that would take
/// the Warp, or under a container with a fill or stroke of its own? Holding the graphic apart
/// would exclude it from the bounds used to warp the container's paint. `under` records any of
/// these conditions above `n`, or a linked mask on `n` itself when it is a member. The starting
/// node's linked mask stays as it is ([`Step::run`]), and its clipping and paint are checked.
fn has_masked_inline_under_mask_clip_or_paint(n: &Node, under: bool) -> bool {
    let under = under || n.clips() || n.appearance.items.iter().any(crate::draws);
    n.children().into_iter().flatten().any(|c| {
        if c.extras().inline_art {
            under && has_masked_image(c)
        } else {
            has_masked_inline_under_mask_clip_or_paint(c, under || has_own_linked_mask(c))
        }
    })
}

/// Take the art of each inline graphic in `art`, type's outlines, that holds an image with a linked
/// opacity mask ([`has_masked_image`]) out of it, leaving an empty group marked as inline art in
/// its place. Returns each graphic taken with its place among the graphics [`each_inline_mut`]
/// visits, for [`put_back_inlines`].
fn take_masked_inlines(art: &mut Node) -> Vec<(usize, Node)> {
    let mut held = vec![];
    let mut at = 0;
    each_inline_mut(art, &mut |graphic| {
        if has_masked_image(graphic) {
            let mut empty = Node::group(graphic.id, vec![]);
            empty.extras_mut().inline_art = true;
            held.push((at, std::mem::replace(graphic, empty)));
        }
        at += 1;
    });
    held
}

/// Put the graphics that [`take_masked_inlines`] took back in their places in `art`.
fn put_back_inlines(art: &mut Node, held: Vec<(usize, Node)>) {
    if held.is_empty() {
        return;
    }
    let mut held = held.into_iter().peekable();
    let mut at = 0;
    each_inline_mut(art, &mut |graphic| {
        if let Some((_, back)) = held.next_if(|(place, _)| *place == at) {
            *graphic = back;
        }
        at += 1;
    });
}

/// Largest factor a Transform effect's Scale Strokes & Effects scales one object's strokes by
/// (its copies stop before one would take more), so stroke weights stay finite where the geometry
/// doesn't grow with them (a horizontal line stretched vertically).
pub(crate) const MAX_STROKE_SCALE: f64 = 1.0e6;

/// How a Transform effect with `options` scales what it maps: strokes, effects and patterns as
/// its options say.
fn copy_scaling(options: crate::distort::TransformOptions) -> vectorcraft_doc::Scaling {
    vectorcraft_doc::Scaling {
        strokes: options.strokes,
        effects: options.strokes.then_some(crate::scale_effect as fn(&mut Effect, f64)),
        patterns: options.patterns,
        // A map that flattens the path leaves its fitted gradients fitted, as `fixes_fit` does.
        keep_fit_when_flat: true,
        ..Default::default()
    }
}

/// [`crate::scale_effect`] for the effects that do not follow a Transform effect as raster effects
/// do ([`crate::raster::follows`]): Scale Strokes & Effects scales them, and [`follow_art`] moves
/// the others, and the raster effects stored on a Transform effect
/// ([`crate::raster::pin_transforms`]).
pub(crate) fn scale_unfollowed(e: &mut Effect, s: f64) {
    if !crate::raster::follows(&e.id) {
        crate::raster::keeping_stored(e, |e| crate::scale_effect(e, s));
    }
}

/// Make the raster effects under `art` follow `a`, the linear part of a Transform effect that moved
/// it ([`crate::raster::follow_contents`]): those of every object in it (its own and its fills' and
/// strokes'), the art's own effects excepted (`up` is `None` for the art itself). A path that kept
/// its shape ([`holds_kept`]), and a group with such a path under it, keep their own and their fills'
/// and strokes'. `up` is what the Transform effects of the groups between an object and the art do
/// to the object's effects. A Transform effect of an object's own that makes copies leaves the
/// effects it holds back as they are, so those follow `a` and the groups' maps alone. The linked
/// opacity mask of a leaf that takes the effect as an object ([`moved_as_leaf`]), or of an image or
/// symbol instance, moves with it, so the raster effects in the mask's art follow `a` as those of a
/// mask that takes the effect as art do ([`Step::reshape_masks`]); `moved` is `None` inside such a
/// mask's art, where every linked mask moved. The walk reaches the groups and
/// layers that [`for_each_leaf`] made the art's own, so it copies nothing. An object that the effect
/// left as it was stays, with all in it. Returns [`holds_kept`] of `n`.
fn follow_art(n: &mut Node, a: Affine, moved: Option<&HashSet<NodeId>>, up: Option<Affine>, depth: usize) -> bool {
    if n.is_guide() {
        return false;
    }
    if n.extras().kept_shape {
        return true;
    }
    if moved.is_none_or(|moved| moved_as_leaf(n, moved)) || is_placed(n) {
        follow_moved_mask(n, a, depth);
    }
    let seed = n.id.0;
    // What the object's own Transform effects then do to its fills' and strokes' effects and its
    // members' (nothing when one of them holds those back); the art's own effects are the ones
    // being applied.
    let below = up.map_or(Affine::IDENTITY, |up| crate::raster::contents_step(&n.appearance.effects, seed).map_or(up, |s| up * s));
    let mut keeps = false;
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
        for c in children.iter_mut() {
            keeps |= follow_art(Arc::make_mut(c), a, moved, Some(below), depth);
        }
    }
    if !keeps {
        if let Some(up) = up
            && contents_raster(&n.appearance.effects)
        {
            crate::raster::follow_contents(&mut n.appearance.effects, a, up, seed);
        }
        if n.appearance.items.iter().any(|i| contents_raster(i.effects())) {
            for item in &mut n.appearance.items {
                crate::raster::follow_contents(item.effects_mut(), a, below, seed);
            }
        }
    }
    keeps
}

/// Make the raster effects in the art of the linked opacity mask of `n`, which moved with `n`,
/// follow `a` ([`follow_art`]), with those of the linked masks inside that art, which moved too. A
/// mask past [`vectorcraft_doc::depth::MAX_DEPTH`] masks inside masks stays as it is.
fn follow_moved_mask(n: &mut Node, a: Affine, depth: usize) {
    if depth >= vectorcraft_doc::depth::MAX_DEPTH {
        return;
    }
    let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| m.linked) else { return };
    follow_art(Arc::make_mut(&mut m.art), a, None, Some(Affine::IDENTITY), depth + 1);
}

/// Does any of `effects` follow a Transform effect as a raster effect ([`crate::raster::follows`])?
fn contents_raster(effects: &[Effect]) -> bool {
    effects.iter().any(|e| crate::raster::follows(&e.id) || crate::raster::has_stored(e))
}

/// A Transform effect whose Transform Patterns or Scale Strokes & Effects is on (`options`), with
/// map `m` and `copies`, applied to `leaf` (a path or compound path with geometry `path`) as Object
/// › Transform with those options transforms an object (#885): the strokes' weights and dashes
/// and the distances of the effects on its fills and strokes scale by `m`'s mean scale, and its
/// pattern paints transform by `m`. With copies, the original keeps them and copy `k` takes them
/// `k` times, each copy an object of its own ([`copy_leaf`], within `budget` and `room`). With
/// Transform Objects off the geometry stays and the options apply once. With `follows`, Scale Strokes &
/// Effects leaves the raster effects that follow the Transform effect ([`follow_art`]) to the
/// caller. The effects `kept` names keep their values on the leaf and on each copy
/// ([`keep_listed`]), whether Scale Strokes & Effects scaled them or left them to the caller.
/// Returns what the leaf costs after, and `false` when the path kept its shape because the moved
/// path would pass `budget`, or moving it takes more steps than are left for 3D geometry
/// ([`placing_work`]), which fails an evaluation that requires whole effects
/// ([`crate::try_whole_effects`]).
#[allow(clippy::too_many_arguments)]
fn transform_leaf(
    leaf: &mut Node,
    path: &PathData,
    m: Affine,
    copies: usize,
    options: crate::distort::TransformOptions,
    (budget, room): (Budget, &Cell<isize>),
    follows: bool,
    kept: Kept,
) -> (Budget, bool) {
    let mut scaling = copy_scaling(options);
    if follows {
        scaling.effects = options.strokes.then_some(scale_unfollowed as fn(&mut Effect, f64));
    }
    // Copies count one at a time, in [`copy_leaf`].
    if copies == 0 && !spend_geometry_work(placing_work(leaf)) {
        crate::note_incomplete_effect();
        return (Budget::of(path), false);
    }
    if !options.objects {
        if options.strokes
            && let Some(k) = vectorcraft_doc::Scaling::factor(m).filter(|k| k.is_finite() && *k > 0.0)
        {
            leaf.appearance.scale_strokes(k);
            leaf.appearance.scale_effects(k, crate::scale_effect);
        }
        if options.patterns {
            vectorcraft_doc::pattern::transform_pattern_paints(leaf, m);
        }
        keep_listed(leaf, kept);
        return (Budget::of(path), true);
    }
    if copies == 0 {
        // A path scaled up is drawn with more lines; past the budget it keeps its shape.
        let moved = path.transformed(m);
        if !budget.fits(Budget::of(&moved)) {
            crate::note_incomplete_effect();
            return (Budget::of(path), false);
        }
        leaf.transform(m, scaling);
        keep_listed(leaf, kept);
        return (Budget::of(&moved), true);
    }
    (copy_leaf(leaf, path, m, copies, scaling, (budget, room), kept), true)
}

/// Does a Transform effect's copies of `art` copy it whole ([`copy_art`])? They do when `art` is a
/// group or layer of several objects, at least one of which draws, with no type left in it and no
/// fill or stroke of its own that draws ([`crate::draws`]). Type that stays type is copied in its
/// place by the baking that keeps it, a clipping group's clip is among its members, and the art's own
/// fills and strokes paint the shape of everything under it, copies included. A member that
/// [`makes_art`] is copied in its place as well: each copy would make that art again, past what
/// [`copy_art`] counts.
fn copies_whole(art: &Node) -> bool {
    copied_together(art, false)
}

/// [`copies_whole`] of `art` right after an effect that [`works_on_art`]. A fill or stroke that Outline
/// Stroke or Scribble leaves on the path keeps its own geometry effects, and it is still copied together
/// with the other pieces: [`copy_art`] counts what these effects make in each copy.
fn pieces_copy_whole(art: &Node) -> bool {
    copied_together(art, true)
}

/// [`copies_whole`] of `art`, or with `pieces` [`pieces_copy_whole`].
fn copied_together(art: &Node, pieces: bool) -> bool {
    fn parts(n: &Node, count: &mut usize, painted: &mut bool, text: &mut bool) {
        match &n.kind {
            NodeKind::Text(_) => *text = true,
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
                *count += 1;
                *painted |= n.appearance.items.iter().any(crate::draws);
            }
            NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => {
                *count += 1;
                *painted = true;
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                *painted |= n.appearance.items.iter().any(crate::draws);
                children.iter().for_each(|c| parts(c, count, painted, text));
            }
            _ => {}
        }
    }
    if art.clips() || !matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || art.appearance.items.iter().any(crate::draws) {
        return false;
    }
    let (mut count, mut painted, mut text) = (0, false, false);
    parts(art, &mut count, &mut painted, &mut text);
    count > 1 && painted && !text && !art.children().into_iter().flatten().any(|c| makes_art(c, pieces))
}

/// Does `n` or anything visible under it, the art of its opacity masks included, carry a visible
/// effect that makes art when it is drawn (its own or that of a fill or stroke that paints), or is
/// any of them a compound shape? Raster effects, color adjustments and unknown effects make none.
/// With `pieces`, the geometry effects of the fills and strokes that paint don't count, except in the
/// art of a mask, whose effects [`live_effects_cost`] leaves out.
fn makes_art(n: &Node, pieces: bool) -> bool {
    let makes = |e: &Effect| {
        e.visible
            && (is_geometry(&e.id)
                || crate::is_pathfinder(&e.id)
                || crate::is_three_d(&e.id)
                || e.id == crate::CROP_MARKS
                || e.id == crate::addons::halftone::HALFTONE)
    };
    let row_makes = |i: &AppearanceItem| {
        let counted = pieces && crate::paints(i);
        crate::draws(i) && i.effects().iter().any(|e| makes(e) && !(counted && is_geometry(&e.id)))
    };
    n.visible
        && (n.is_compound_shape()
            || n.appearance.effects.iter().any(makes)
            || n.appearance.items.iter().any(row_makes)
            || n.extras().mask.as_deref().is_some_and(|m| makes_art(&m.art, false))
            || n.children().into_iter().flatten().any(|c| makes_art(c, pieces)))
}

/// What the paths under `n` cost together, those of its opacity masks included.
fn copy_cost(n: &Node) -> Budget {
    let mut cost = Budget { anchors: 0, lines: 0 };
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        if let NodeKind::Path { guide: false, path, .. } = &c.kind {
            cost = cost.plus(Budget::of(path));
        }
    });
    cost
}

/// What the live geometry effects of the visible paths under `n`, and of their fills and strokes, add
/// to [`copy_cost`] when `n` is drawn ([`effects_cost`]): those of a group's own fills and strokes,
/// which run on the art that these paint in each copy.
fn live_effects_cost(n: &Node) -> Budget {
    let mut cost = Budget { anchors: 0, lines: 0 };
    each_live_cost(n, &mut |c| {
        cost = cost.plus(c);
        true
    });
    cost
}

/// Do the paths under `n` fit `budget` with what their live geometry effects make
/// ([`live_effects_cost`])? The effects run one path at a time, up to the first that passes
/// `budget`. Art without live geometry effects fits.
fn live_effects_fit(n: &Node, budget: Budget) -> bool {
    let mut cost = copy_cost(n);
    each_live_cost(n, &mut |c| {
        cost = cost.plus(c);
        budget.fits(cost)
    })
}

/// Call `f` with what the live geometry effects of each visible path under `n`, and of its fills and
/// strokes, add to what the path costs ([`effects_cost`]), until `f` returns `false`. `false` when
/// it did.
fn each_live_cost(n: &Node, f: &mut impl FnMut(Budget) -> bool) -> bool {
    if !n.visible {
        return true;
    }
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return n.children().into_iter().flatten().all(|c| each_live_cost(c, f));
    }
    let live = crate::has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()));
    match leaf_geometry(n).filter(|_| live && !n.is_guide()) {
        Some((path, _)) => f(effects_cost(n, &path)),
        None => true,
    }
}

/// What the geometry effects of `leaf` (with geometry `path`) and of its fills and strokes add to
/// what `path` costs when it is drawn. An effect that does not run in full here is not reported
/// ([`crate::trial_effects`]): it runs again when the copy is drawn or baked.
fn effects_cost(leaf: &Node, path: &PathData) -> Budget {
    crate::trial_effects(|| measured_effects_cost(leaf, path)).0
}

fn measured_effects_cost(leaf: &Node, path: &PathData) -> Budget {
    let none = Budget { anchors: 0, lines: 0 };
    let items: Vec<&AppearanceItem> = leaf.appearance.items.iter().filter(|i| crate::draws(i) && crate::has_geometry(i.effects())).collect();
    if items.is_empty() && !crate::has_geometry(&leaf.appearance.effects) {
        return none;
    }
    let Some(bounds) = path.bounds() else { return none };
    let ctx = GeomContext { seed: leaf.id.0, ..GeomContext::of(leaf) };
    let (own, carry) = crate::apply_geometry_carrying(&leaf.appearance.effects, path, bounds, &ctx);
    let ctx = ctx.after(&carry);
    let item_cost = |i: &&AppearanceItem| {
        let b = own.bounds()?;
        Some(Budget::of(&crate::apply_geometry_with(i.effects(), &own, b, &ctx.item(i))))
    };
    // The object's geometry is drawn as it is only by what has no geometry effect of its own.
    let plain = items.is_empty() || leaf.appearance.items.iter().any(|i| crate::draws(i) && !crate::has_geometry(i.effects()));
    let base = if plain { Budget::of(&own) } else { none };
    base.plus(items.iter().filter_map(item_cost).fold(none, Budget::plus)).minus(Budget::of(path))
}

/// Remove the guides anywhere under `n`.
fn without_guides(n: &mut Node) {
    let Some(children) = n.children_mut() else { return };
    children.retain(|c| !c.is_guide());
    children.iter_mut().for_each(|c| without_guides(Arc::make_mut(c)));
}

/// Mark copied template layers and their descendants for ID reassignment. The child walk
/// skips opacity mask art, whose IDs can be shared.
fn mark_copied_templates(n: &mut Node, in_template: bool) {
    let in_template = in_template || n.is_template();
    if in_template {
        n.extras_mut().effect_copy = true;
    }
    n.children_mut().into_iter().flatten().for_each(|c| mark_copied_templates(Arc::make_mut(c), in_template));
}

/// Remove the subpaths without anchors ([`crate::distort::drop_empty_subpaths`]) from the paths of `n`
/// and of everything under it, the art of opacity masks included, from the uncut outlines of their
/// Live Corners, and the members of compound paths that are left without a subpath. They draw nothing,
/// and neither a [`Budget`] nor, for the subpaths of one path, a count of nodes includes them, so a
/// Transform effect that makes copies leaves them out of the original and of each copy. Returns how
/// many nodes that takes out of `n`, the art of opacity masks counted, which leave room for copies.
fn without_empty_subpaths(n: &mut Node) -> usize {
    use vectorcraft_doc::LiveShape;
    fn remove(n: &mut Node) {
        match &mut n.kind {
            NodeKind::Path { path, live, .. } => {
                crate::distort::drop_empty_subpaths(path);
                if let Some(LiveShape::Path { base, .. }) = live.as_deref_mut() {
                    crate::distort::drop_empty_subpaths(base);
                }
            }
            NodeKind::Compound { children, .. } => {
                children.iter_mut().for_each(|c| remove(Arc::make_mut(c)));
                children.retain(|c| c.path_data().is_none_or(|p| !p.subpaths.is_empty()));
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Intertwine { children } => {
                children.iter_mut().for_each(|c| remove(Arc::make_mut(c)));
            }
            _ => {}
        }
        if let Some(m) = n.extras_if_any().and_then(|x| x.mask.as_mut()) {
            remove(Arc::make_mut(&mut m.art));
        }
    }
    let empty = |path: &PathData| path.subpaths.iter().any(|sp| sp.anchors.is_empty());
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
        found |= match &c.kind {
            NodeKind::Path { path, live, .. } => empty(path) || matches!(live.as_deref(), Some(LiveShape::Path { base, .. }) if empty(base)),
            NodeKind::Compound { children, .. } => children.iter().any(|c| c.path_data().is_some_and(|p| p.subpaths.is_empty())),
            _ => false,
        };
    });
    if !found {
        return 0;
    }
    let before = n.count_with_masks();
    remove(n);
    before.saturating_sub(n.count_with_masks())
}

/// Replace the members of `art` by groups of them: the original on top and `copies` more below it,
/// each mapped once more by `m` than the last (with `scaling`), as a Transform effect copies a
/// group, without its guides. The original and the copies are without the subpaths that have no
/// anchors ([`without_empty_subpaths`]). The copies stop where [`copy_leaf`]'s would, before they pass
/// `budget` with what the live geometry effects in each one make ([`live_effects_cost`]), add more
/// nodes than `room` holds, the art of opacity masks counted, or take more steps than are left for 3D
/// geometry ([`placing_work`]), and what they and the group around the original add is taken off
/// `room` ([`copy_room`]). They also stop where there is no room for their anchors
/// ([`vectorcraft_doc::live::with_copy_room`]). For any other reason, fewer copies than asked of art
/// that has bounds fail an evaluation that requires whole effects ([`crate::try_whole_effects`]). A
/// Shaper group's original shapes are not copied, and its art is no Shaper group
/// ([`crate::group::drop_shaper_sources`]). The original and the copies of type's outlines with a
/// gradient are type's outlines too ([`each_letters`]). Returns the cost and whether it installed wrappers.
fn copy_art(art: &mut Node, m: Affine, copies: usize, scaling: vectorcraft_doc::Scaling, budget: Budget, room: &Cell<isize>) -> (Budget, bool) {
    copy_art_counting(art, m, copies, scaling, budget, (room, 0))
}

/// [`copy_art`], where the caller takes `around` nodes out of each copy after, which take nothing
/// from `room`.
fn copy_art_counting(
    art: &mut Node,
    m: Affine,
    copies: usize,
    scaling: vectorcraft_doc::Scaling,
    budget: Budget,
    (room, around): (&Cell<isize>, usize),
) -> (Budget, bool) {
    crate::group::drop_shaper_sources(art);
    let Some(mut members) = art.children().cloned() else { return (art_cost(art), false) };
    // A layer's ruler guides are not copied: they stay above the copies, once.
    let guides = members.split_off(Node::guide_run_start(&members));
    let mut original = Node::group(art.id, members);
    // The gradients of each copy of type then follow that copy alone ([`each_letters`]).
    if is_type_outlines(art) && holds_gradient(&original) {
        let mut extras = original.extras_mut();
        extras.type_outlines = true;
        extras.converted_type = art.extras().converted_type;
    }
    if let Some(bounds) = art.clip_paint_bounds() {
        original.extras_mut().clip_paint_bounds = Some(Box::new(bounds.clone()));
    }
    let (told, clip_apart) = (art.extras().told_pieces, art.extras().clip_apart);
    if told || clip_apart {
        let mut extras = original.extras_mut();
        (extras.told_pieces, extras.clip_apart) = (told, clip_apart);
    }
    let freed = without_empty_subpaths(&mut original);
    let mut made = copy_cost(&original).plus(live_effects_cost(&original));
    let mut taken = vectorcraft_doc::live::EffectCopies::default();
    if !vectorcraft_doc::live::reserve_placement_work(|| original.count_with_masks()) {
        crate::note_incomplete_effect();
        return (made, false);
    }
    // The group around the original is a node more.
    room.set(room.get() + room_for(freed) - 1);
    let mut drawn = original.clone();
    without_guides(&mut drawn);
    mark_copied_templates(&mut drawn, false);
    let made_nodes = drawn.count_with_masks();
    let one = made_nodes.saturating_sub(around);
    let steps = placing_work(&drawn);
    let places = crate::member_images::copy_counts(&drawn);
    // A later effect can make the members of a clipping overlap meet, so its copies count without an overlap.
    let bounds = |art: &Node| art.geometric_bounds().or_else(|| apart_overlap_bounds(art));
    let mut placements: Vec<Arc<Node>> = vec![];
    let mut xf = Affine::IDENTITY;
    for _ in 0..copies {
        if vectorcraft_doc::live::copies_left_out() {
            break;
        }
        xf *= m;
        if scaling.strokes && vectorcraft_doc::Scaling::factor(xf).is_some_and(|k| !(k.is_finite() && k <= MAX_STROKE_SCALE)) {
            break;
        }
        if room_for(one) > room.get() || !vectorcraft_doc::live::reserve_placement_work(|| made_nodes) || !spend_geometry_work(steps) {
            break;
        }
        #[cfg(test)]
        crate::distort::COPIES_MADE.with(|n| n.set(n.get() + 1));
        let mut copy = drawn.clone();
        copy.transform(xf, scaling);
        let held = copy_cost(&copy);
        // Each copy's live geometry effects make a different amount, as the copy and its effects scale.
        let cost = held.plus(live_effects_cost(&copy));
        if !budget.fits(made.plus(cost))
            || !bounds(&copy).is_some_and(crate::distort::within_reach)
            || !taken.take(held.anchors)
            || !crate::member_images::places_fit(places.iter().map(|(&id, &count)| (id, count)))
        {
            break;
        }
        crate::member_images::follow(&mut copy, xf);
        crate::member_images::count_places(places.iter().map(|(&id, &count)| (id, count)));
        placements.push(Arc::new(copy));
        made = made.plus(cost);
        room.set(room.get() - room_for(one));
    }
    if placements.len() < copies && bounds(&drawn).is_some() && !vectorcraft_doc::live::copies_left_out() {
        crate::note_incomplete_effect();
    }
    // The last copy is the lowest.
    placements.reverse();
    placements.push(Arc::new(original));
    placements.extend(guides);
    if let Some(children) = art.children_mut() {
        *children = placements;
    }
    if let Some(extras) = art.extras_if_any() {
        extras.clip_paint_bounds = None;
        (extras.told_pieces, extras.clip_apart) = (false, false);
    }
    (made, true)
}

/// Replace `object` ([`is_whole_object`]) by a group with its id, name and attributes of it and `copies`
/// more below it, as [`copy_leaf`] does for a path: each copy is an object of its own with the mask moved
/// with it. The copies stop where [`copy_art`]'s do, and `object` stays as it is when `room` holds no
/// copy of it. Returns what they cost, the original included, and how many copies there are.
fn copy_object(
    object: &mut Node,
    m: Affine,
    copies: usize,
    scaling: vectorcraft_doc::Scaling,
    budget: Budget,
    room: &Cell<isize>,
) -> (Budget, usize) {
    let mut drawn = object.clone();
    let freed = without_empty_subpaths(&mut drawn);
    // A copy, and the group that holds the copies.
    if room_for(drawn.count_with_masks()) >= room.get() + room_for(freed) {
        crate::note_incomplete_effect();
        return (copy_cost(object), 0);
    }
    let mut group = Node::group(object.id, vec![]);
    group.name = object.name.clone();
    let own = (object.extras().attrs.clone(), object.extras().slice.clone());
    move_attributes(object, &mut group);
    let one = std::mem::replace(object, group);
    if let Some(children) = object.children_mut() {
        children.push(Arc::new(one));
    }
    // Each copy is a group of the object's one member, which is taken out of the group below.
    let (made, wrapped) = copy_art_counting(object, m, copies, scaling, budget, (room, 1));
    if !wrapped {
        if let Some(original) = object.children_mut().and_then(Vec::pop) {
            *object = Arc::unwrap_or_clone(original);
            // No group holds them: the object stays as it was.
            if own.0.is_some() || own.1.is_some() {
                let mut extras = object.extras_mut();
                (extras.attrs, extras.slice) = own;
            }
        }
        return (copy_cost(object), 0);
    }
    let count = object.children().map_or(0, |c| c.len().saturating_sub(1));
    for c in object.children_mut().into_iter().flatten().filter(|c| !c.extras().drawn_object) {
        if let Some([one]) = c.children().map(Vec::as_slice) {
            let one = one.clone();
            *c = one;
        }
    }
    (made, count)
}

/// How many nodes a Transform effect's copies can add to `art`, the art of opacity masks counted,
/// before it holds [`crate::distort::max_copy_objects`]. Below 0 for art that holds more already, so the
/// nodes that a copied object leaves out make room for copies only past that many.
fn copy_room(art: &Node) -> Cell<isize> {
    Cell::new(room_for(crate::distort::max_copy_objects()) - room_for(art.count_with_masks()))
}

/// The room that `nodes` nodes take in [`copy_room`].
fn room_for(nodes: usize) -> isize {
    isize::try_from(nodes).unwrap_or(isize::MAX)
}

/// Replace `leaf` (a path or compound path with geometry `path`) by a group, which has its id, name and
/// attributes ([`with_attributes`]), of it and `copies` more below it, each mapped once more by `m` than
/// the last (with `scaling`), as a Transform effect copies an object. Each copy is an object of its own,
/// so its gradients fit it (a placed gradient moves with it) rather than spanning every copy, and its
/// strokes and patterns can differ from the others'. The copies stop where
/// [`crate::distort::transform_within`]'s would, before they pass `budget` with what each copy's own
/// geometry effects make ([`effects_cost`]), before one's strokes would scale past
/// [`MAX_STROKE_SCALE`], before one would take more steps than are left for 3D geometry
/// ([`placing_work`]), and where they have no room for their anchors
/// ([`vectorcraft_doc::live::with_copy_room`]). The original and the copies are without the subpaths
/// that have no anchors ([`without_empty_subpaths`]). When a copy has more nodes than its anchors
/// account for (`leaf` or a member of it has an opacity mask), the copies also stop before they add
/// more nodes than `room` holds, the art of masks counted, and `leaf` stays as it is when `room` holds
/// no copy of it. The nodes of the copies of any leaf and of the group that holds them are taken off
/// `room` ([`copy_room`]). The effects `kept` names keep their values on each copy, before its cost is
/// counted ([`keep_listed`]). Fewer copies than asked of a path that is not empty, for another reason
/// than that there is no room for their anchors, fail an evaluation that requires whole effects
/// ([`crate::try_whole_effects`]). Returns what the copies cost, the original included.
fn copy_leaf(
    leaf: &mut Node,
    path: &PathData,
    m: Affine,
    copies: usize,
    scaling: vectorcraft_doc::Scaling,
    (budget, room): (Budget, &Cell<isize>),
    kept: Kept,
) -> Budget {
    let mut made = Budget::of(path);
    let (mut drawn, mut shape) = (leaf.clone(), path.clone());
    drop_attributes(&mut drawn);
    let freed = without_empty_subpaths(&mut drawn);
    crate::distort::drop_empty_subpaths(&mut shape);
    crate::geometry::parts_without_empty(&mut drawn.appearance.items, path);
    let one = drawn.count_with_masks();
    // `budget` counts anchors, so it does not bound the art of a mask on the leaf or on a member of a
    // compound path, or members that are not paths.
    let limited = one > drawn.count() || one > shape.anchor_count().saturating_add(1);
    // The first copy comes with the group that holds the copies.
    if limited && room_for(one) >= room.get() + room_for(freed) {
        if !path.is_empty() {
            crate::note_incomplete_effect();
        }
        return made;
    }
    if !vectorcraft_doc::live::reserve_placement_work(|| one.saturating_add(1)) {
        crate::note_incomplete_effect();
        return made;
    }
    room.set(room.get() + room_for(freed) - 1);
    made = made.plus(effects_cost(&drawn, &shape));
    let steps = placing_work(&drawn);
    let places = crate::member_images::copy_counts(&drawn);
    let mut placements: Vec<Arc<Node>> = vec![Arc::new(drawn.clone())];
    let mut taken = vectorcraft_doc::live::EffectCopies::default();
    let mut xf = Affine::IDENTITY;
    for _ in 0..copies {
        if vectorcraft_doc::live::copies_left_out() {
            break;
        }
        xf *= m;
        if scaling.strokes && vectorcraft_doc::Scaling::factor(xf).is_some_and(|k| !(k.is_finite() && k <= MAX_STROKE_SCALE)) {
            break;
        }
        if limited && room_for(one) > room.get() || !vectorcraft_doc::live::reserve_placement_work(|| one) || !spend_geometry_work(steps) {
            break;
        }
        // A copy scaled up is drawn with more lines.
        let moved = shape.transformed(xf);
        #[cfg(test)]
        crate::distort::COPIES_MADE.with(|n| n.set(n.get() + 1));
        let mut copy = drawn.clone();
        copy.transform(xf, scaling);
        keep_listed(&mut copy, kept);
        // Each copy's own geometry effects make a different amount, as the copy and its effects scale.
        let mut cost = Budget::of(&moved).plus(effects_cost(&copy, &moved));
        // Each copy carries the art of its linked masks, moved with it.
        each_linked_mask(&copy, true, 0, &mut |_, m| cost = cost.plus(art_cost(m)));
        if !budget.fits(made.plus(cost))
            || !copy.geometric_bounds().is_some_and(crate::distort::within_reach)
            || !taken.take(cost.anchors)
            || !crate::member_images::places_fit(places.iter().map(|(&id, &count)| (id, count)))
        {
            break;
        }
        crate::member_images::follow(&mut copy, xf);
        crate::member_images::count_places(places.iter().map(|(&id, &count)| (id, count)));
        placements.push(Arc::new(copy));
        made = made.plus(cost);
        room.set(room.get() - room_for(one));
    }
    if placements.len() <= copies && !path.is_empty() && !vectorcraft_doc::live::copies_left_out() {
        crate::note_incomplete_effect();
    }
    // The copies become nodes of their own under a group with the object's id and name, the object
    // on top.
    placements.reverse();
    let mut g = Node::group(leaf.id, placements);
    g.name = leaf.name.clone();
    move_attributes(leaf, &mut g);
    *leaf = g;
    made
}

/// Live-effect plug-in `plugin` (one that paints what it returns) with `params` run on `leaf`, a
/// path or compound path, as one of its object's effects with reference box `bounds`: `leaf`
/// becomes a group with its id, name and attributes of one object for each piece returned, in order,
/// each with the piece's geometry and the leaf's appearance with the piece's fills and strokes in place
/// of its own ([`vectorcraft_plugins::painted::appearance`]), and the piece's opacity, blending mode
/// and effects ([`dress_piece`]). The swatches and patterns the pieces
/// name must be in `doc`, and without one the pieces may name none. Returns what the pieces cost
/// ([`piece_cost`]); `None` (the leaf stays as it is) when the plug-in fails, the pieces are
/// refused, they would pass `budget`, or the run takes more steps than are left for 3D geometry
/// ([`spend_painted_run`]). A deferred run is listed by `at`.
fn paint_leaf(
    leaf: &mut Node,
    plugin: &str,
    params: &serde_json::Value,
    bounds: Rect,
    budget: Budget,
    doc: Option<&Document>,
    at: Option<vectorcraft_plugins::deferred::Stage>,
) -> Option<Budget> {
    let (path, rule) = leaf_geometry(leaf).filter(|(path, _)| spend_painted_run(path))?;
    crate::params::check_returned_effects();
    let paints = vectorcraft_plugins::effect::Paints { appearance: Some(&leaf.appearance), item: None, at };
    let pieces = vectorcraft_plugins::effect::apply_painted(plugin, params, &path, bounds, rule, paints, doc)?;
    let mut made = pieces.iter().map(|p| piece_cost(&p.path)).fold(Budget { anchors: 0, lines: 0 }, Budget::plus);
    if !budget.fits(made) {
        return None;
    }
    if !vectorcraft_doc::live::reserve_placement_work(|| painted_piece_nodes(pieces.iter().map(|piece| &piece.path)).saturating_add(1)) {
        return None;
    }
    let mut children = Vec::with_capacity(pieces.len());
    for p in pieces.iter() {
        let mut one = leaf.clone();
        one.name = None;
        drop_attributes(&mut one);
        one.appearance = vectorcraft_plugins::painted::appearance(&leaf.appearance, p).into();
        set_geometry(&mut one, p.path.clone(), p.rule);
        crate::member_images::refuse(&mut one);
        // A fill that paints only some subpaths of the leaf goes by those of the piece from here on.
        crate::geometry::start_parts(&mut one);
        // The pieces' own geometry effects keep to what the pieces before them leave of the budget.
        made = made.plus(dress_piece(&mut one, &p.look, budget.minus(made), doc)?);
        children.push(Arc::new(one));
    }
    let mut g = Node::group(leaf.id, children);
    g.name = leaf.name.clone();
    move_attributes(leaf, &mut g);
    *leaf = g;
    Some(made)
}

/// A piece that [`art_pieces`] makes: its geometry, fill rule, and fills and strokes.
type ArtPiece = (PathData, FillRule, Vec<AppearanceItem>);

/// Does `item` draw with an opacity over 0?
fn shows(item: &AppearanceItem) -> bool {
    crate::draws(item) && item.opacity() > 0.0
}

/// `path` with the geometry effects that `item`, a fill or stroke of the object `ctx` is of, has of its
/// own, and `item` without them.
fn row_drawn(item: &AppearanceItem, path: &PathData, ctx: &GeomContext) -> (PathData, AppearanceItem) {
    let (path, mut item) = crate::bake::apply_item(item, item, path, ctx);
    crate::bake::clear_item_effects(&mut item, ctx.seed);
    (path, item)
}

/// `path` with each open contour closed as a fill closes it, by a straight line: the handles at its two
/// ends that an open contour doesn't use are left out, as closing it would bend that line.
fn closed_for_fill(mut path: PathData) -> PathData {
    for contour in path.subpaths.iter_mut().filter(|c| !c.closed) {
        if let Some(first) = contour.anchors.first_mut() {
            first.h_in = first.p;
        }
        if let Some(last) = contour.anchors.last_mut() {
            last.h_out = last.p;
        }
        contour.closed = true;
    }
    path
}

/// Convert to Shape `effect` (its id and merged params) with `onArt` ([`works_on_art`]) on `art`: the
/// paths under it become one shape, sized from the area that their fills and strokes cover and painted
/// by the topmost of these. The paths in `marks` stay, and so does art whose paths draw nothing. `used`
/// is what the art costs.
fn art_shape(art: &mut Node, (id, params): (&str, &serde_json::Value), marks: &HashSet<usize>, used: &mut Budget) {
    const PATHS: Outside = Outside { objects: false, pieces: true, images: true };
    let mut covered: Option<Rect> = None;
    // The place of the topmost path that draws, and its topmost fill or stroke.
    let mut top = None;
    let mut at = 0usize;
    for_each_leaf_outside(art, PATHS, &mut |leaf| {
        let place = at;
        at += 1;
        let Some((path, rule)) = leaf_geometry(leaf).filter(|_| !marks.contains(&place) && leaf.opacity > 0.0) else { return };
        let ctx = GeomContext::of(leaf);
        for item in leaf.appearance.items.iter().filter(|i| shows(i)) {
            let (path, item) = row_drawn(item, &path, &ctx);
            let area = match &item {
                AppearanceItem::Stroke(s) if crate::paints(&item) => crate::geometry::live_outline_region(&path, rule, s).bounds(),
                AppearanceItem::Fill(_) if !crate::raster::item_paints_without_input(&item) => {
                    // The region leaves out contours without area and lines that a contour runs out and back along.
                    path.bounds().filter(|_| crate::preview::encloses_area(&path.to_bezpath(), rule)).map(|own| {
                        craft_pathops::try_normalize(&closed_for_fill(path.clone()), rule).ok().and_then(|region| region.bounds()).unwrap_or(own)
                    })
                }
                _ => path.bounds(),
            };
            if let Some(area) = area {
                covered = Some(covered.map_or(area, |all| all.union(area)));
                top = Some((place, item));
            }
        }
    });
    let (Some(covered), Some((top, item))) = (covered, top) else { return };
    let mut shape = Some((crate::stylize::convert_to_shape(id, covered, params), item));
    at = 0;
    for_each_leaf_outside(art, PATHS, &mut |leaf| {
        let place = at;
        at += 1;
        let Some((path, _)) = leaf_geometry(leaf).filter(|_| !marks.contains(&place)) else { return };
        let (made, items) = match shape.take_if(|_| place == top) {
            Some((shape, item)) => (shape, vec![item]),
            None => (PathData::default(), vec![]),
        };
        *used = used.minus(Budget::of(&path)).plus(Budget::of(&made));
        leaf.appearance.items = items;
        leaf.appearance.contents_index = None;
        set_geometry(leaf, made, FillRule::NonZero);
        crate::member_images::refuse(leaf);
    });
}

/// What Outline Stroke or Scribble (effect `id`) with `params` and `onArt` ([`works_on_art`]) makes of
/// `path`, that of the object `ctx` is of, painted by `items`, in paint order, with what the pieces cost
/// ([`piece_cost`]). Outline Stroke leaves the fills on the path and gives each stroke's area as a shape
/// filled with the stroke's paint. Scribble hatches the path for each fill, and each stroke's area for
/// the stroke, each in its own paint. A stroke with a brush, or with a gradient along or across it, which
/// a fill can't hold, keeps its path. A fill or stroke that keeps the path and has geometry effects of
/// its own is a piece with these applied, so that a later Transform effect copies the pieces together
/// ([`copies_whole`]). A path that draws nothing stays as it is. `None` when the pieces
/// would pass `budget`, or their lines take more steps than are left for 3D geometry.
fn art_pieces(
    (id, params): (&str, &serde_json::Value),
    path: &PathData,
    ctx: &GeomContext,
    items: &[AppearanceItem],
    budget: Budget,
) -> Option<(Vec<ArtPiece>, Budget)> {
    let rule = ctx.rule;
    let mut made = Budget { anchors: 0, lines: 0 };
    // Counts a piece before the next one is made.
    let mut fits = |path: &PathData| {
        made = made.plus(piece_cost(path));
        budget.fits(made).then(|| budget.minus(made))
    };
    let Some(bounds) = path.bounds().filter(|_| items.iter().any(crate::draws)) else {
        fits(path)?;
        return Some((vec![(path.clone(), rule, items.to_vec())], made));
    };
    // Outline Stroke's own weight, in place of the stroke's.
    let weight = params.get("width").and_then(serde_json::Value::as_f64).filter(|w| id == "path.outlineStroke" && *w > 0.0);
    let area = |path: &PathData, s: &StrokeLayer| match weight {
        Some(width) => crate::geometry::live_outline_region(path, rule, &StrokeLayer { width, ..s.clone() }),
        None => crate::geometry::live_outline_region(path, rule, s),
    };
    let scribbles = id == "stylize.scribble";
    let hatched = |shape: &PathData, rule: FillRule, room: Budget| {
        let ctx = GeomContext { rule, ..Default::default() };
        apply_counted(id, params, shape, bounds, &ctx, room, true)
    };
    let mut room = budget;
    let mut pieces: Vec<ArtPiece> = vec![];
    // The fills and strokes since the last piece that stay on the path.
    let mut plain: Vec<AppearanceItem> = vec![];
    for item in items.iter().filter(|i| crate::draws(i)) {
        let keeps = match item {
            AppearanceItem::Stroke(s) => s.brush.is_some() || s.path_gradient().is_some() || !crate::paints(item),
            AppearanceItem::Fill(_) => !scribbles,
        };
        if keeps && !crate::has_geometry(item.effects()) {
            plain.push(item.clone());
            continue;
        }
        let (shape, shape_rule, painted) = match row_drawn(item, path, ctx) {
            (shape, AppearanceItem::Stroke(s)) if !keeps => {
                let mut paint = s.paint.stroke_as_fill();
                if let vectorcraft_doc::color::Paint::Gradient(g) = &mut paint
                    && let Some(bounds) = shape.bounds()
                {
                    g.pin(s.paint_bounds(bounds));
                }
                let fill = vectorcraft_doc::FillLayer {
                    source_inks: s.source_inks.clone(),
                    opacity: s.opacity,
                    blend: s.blend,
                    effects: s.effects.clone(),
                    overprint: s.overprint,
                    darkened: s.darkened,
                    ..vectorcraft_doc::FillLayer::new(paint)
                };
                (area(&shape, &s), FillRule::NonZero, AppearanceItem::Fill(fill))
            }
            (shape, fill) if scribbles && !keeps => {
                // Normalize complex nonzero regions for the parity hatcher.
                let mut shape = closed_for_fill(shape);
                if rule == FillRule::NonZero
                    && (shape.subpaths.len() > 1
                        || craft_pathops::addons::pathtools::crossings(&[&shape], true)?.iter().any(|places| !places.is_empty()))
                {
                    shape = craft_pathops::try_normalize(&shape, rule).ok()?;
                }
                (shape, rule, fill)
            }
            (shape, kept) => (shape, rule, kept),
        };
        if !plain.is_empty() {
            room = fits(path)?;
            pieces.push((path.clone(), rule, std::mem::take(&mut plain)));
        }
        let (shape, shape_rule) = if scribbles && !keeps { (hatched(&shape, shape_rule, room)?, FillRule::NonZero) } else { (shape, shape_rule) };
        room = fits(&shape)?;
        pieces.push((shape, shape_rule, vec![painted]));
    }
    if !plain.is_empty() {
        fits(path)?;
        pieces.push((path.clone(), rule, plain));
    }
    Some((pieces, made))
}

/// Effect `effect` (its id and merged params), one that [`works_on_art`], run on `leaf`, a path or
/// compound path with geometry `path`: `leaf` becomes a group with its id, name, attributes, opacity,
/// blend mode and effects of one object for each of the [`art_pieces`]. Returns what the pieces cost; `None`
/// (the leaf stays as it is) when they would pass `budget` or the placement limit has no room for them.
fn art_leaf(leaf: &mut Node, effect: (&str, &serde_json::Value), path: &PathData, budget: Budget) -> Option<Budget> {
    let (pieces, made) = art_pieces(effect, path, &GeomContext::of(leaf), &leaf.appearance.items, budget)?;
    if !vectorcraft_doc::live::reserve_placement_work(|| painted_piece_nodes(pieces.iter().map(|(path, ..)| path)).saturating_add(1)) {
        return None;
    }
    let mut children = Vec::with_capacity(pieces.len());
    for (path, rule, items) in pieces {
        let mut one = leaf.clone();
        one.name = None;
        drop_attributes(&mut one);
        one.appearance.items = items;
        one.appearance.effects.clear();
        one.appearance.contents_index = None;
        one.opacity = 1.0;
        one.blend = Default::default();
        one.isolate = false;
        one.knockout = Default::default();
        one.extras_mut().mask = None;
        set_geometry(&mut one, path, rule);
        crate::member_images::refuse(&mut one);
        children.push(Arc::new(one));
    }
    leaf.appearance.items.clear();
    leaf.appearance.contents_index = None;
    leaf.knockout = vectorcraft_doc::Knockout::Off;
    leaf.kind = NodeKind::Group { children, clip: false };
    Some(made)
}

/// Do the pieces that live-effect plug-in `plugin` returns for `leaf`, from the run [`paint_leaf`] makes
/// of these inputs, name a swatch or pattern, so that it refuses them without a document? The leaf then
/// stays as it is for the evaluation that has one, which is no incomplete effect, as in
/// [`crate::apply_geometry`].
fn leaf_pieces_need_document(
    leaf: &Node,
    plugin: &str,
    params: &serde_json::Value,
    bounds: Rect,
    at: Option<vectorcraft_plugins::deferred::Stage>,
) -> bool {
    let Some((path, rule)) = leaf_geometry(leaf) else { return false };
    let paints = vectorcraft_plugins::effect::Paints { appearance: Some(&leaf.appearance), item: None, at };
    painted_run_needs_document(plugin, params, &path, bounds, rule, paints)
}

/// Gives `one`, the object a painted piece becomes, the piece's `look`: its opacity times the
/// object's, its blending mode, and its effects after the object's own. The visible geometry effects
/// among them, and only those, reshape the piece at once ([`reshape_leaves_checked`], with `doc`), so they run
/// before the source's later effects and the effects of its fills and strokes stay for their own
/// stage; the object becomes a group with its id around the reshaped piece, carrying its
/// transparency and effects. The piece's raster effects stay on it and draw on it, except that when
/// they are listed before a Transform effect that makes copies ([`copied_raster_at`]), each copy
/// carries its own, moved, turned, reflected and scaled with it ([`copied_raster_art`]). When the object
/// has a blending mode other than Normal and the piece gives one, the same one included, the object
/// becomes a group with its blending mode around the piece, so both apply. Returns what the reshaped piece costs
/// past its own path; `None` when its geometry effects cannot be applied in full within `room` past it:
/// they stop at the first incomplete effect, and `one` is then incomplete.
pub(crate) fn dress_piece(one: &mut Node, look: &vectorcraft_plugins::painted::Look, room: Budget, doc: Option<&Document>) -> Option<Budget> {
    use vectorcraft_doc::color::BlendMode;
    let none = Budget { anchors: 0, lines: 0 };
    if look.is_empty() {
        return Some(none);
    }
    let outer = look.blend.filter(|_| one.blend != BlendMode::Normal).map(|_| one.blend);
    if outer.is_some() && !vectorcraft_doc::live::reserve_placement_work(|| 1) {
        return None;
    }
    if let Some(o) = look.opacity {
        one.opacity *= o;
    }
    if let Some(b) = look.blend {
        one.blend = b;
    }
    // A Transform effect that makes copies, with raster effects listed before it: each copy is an
    // object of its own carrying those raster effects, as an object's copies are
    // ([`copied_raster_art`]). The object's own effects paint around all of them, then the piece's
    // from the Transform effect on.
    let mut probe = one.clone();
    probe.appearance.effects = look.effects.clone();
    let mut extra = none;
    if let Some(t) = copied_raster_at(&probe) {
        let before = art_cost(one);
        let mut complete = true;
        let (art, _) = copied_raster_art(doc, &probe, t, (false, false), &|_| None, Some((room.plus(before), &mut complete)))?;
        #[cfg(test)]
        DRESSED.with(|d| d.set(d.get().plus(art_cost(&art))));
        extra = art_cost(&art).minus(before);
        if !complete || !room.fits(extra) {
            return None;
        }
        let mut effects = std::mem::take(&mut one.appearance.effects);
        effects.extend(art.appearance.effects.iter().cloned());
        let mut art = dressed(art, one);
        art.appearance.effects = effects;
        *one = art;
    } else {
        // A Transform effect keeps the room of the raster effects before it, which it is parted from.
        let mut shape = look.effects.clone();
        crate::raster::pin_list(&mut shape);
        shape.retain(|e| e.visible && is_geometry(&e.id));
        // The raster effects before a Transform effect follow it, as an object's do once its
        // geometry effects are applied ([`crate::raster::without_geometry`]); hidden records stay
        // as they are.
        let followed = crate::raster::followed(&look.effects, Some(one.id.0));
        one.appearance.effects.extend(followed.iter().filter(|e| !(e.visible && is_geometry(&e.id))).cloned());
        if !shape.is_empty() {
            let before = art_cost(one);
            let mut art = one_piece(one);
            let mut complete = true;
            let fx: Vec<_> = shape.iter().collect();
            reshape_leaves_checked(&mut art, &fx, &shape, room.plus(before), (false, false, ArtOf::Object), doc, Some(&mut complete));
            #[cfg(test)]
            DRESSED.with(|d| d.set(d.get().plus(art_cost(&art))));
            extra = art_cost(&art).minus(before);
            if !complete || !room.fits(extra) {
                return None;
            }
            let mut art = dressed(art, one);
            art.appearance.effects = one.appearance.effects.clone();
            *one = art;
        }
    }
    if let Some(blend) = outer {
        let mut g = Node::group(one.id, vec![Arc::new(one.clone())]);
        g.blend = blend;
        *one = g;
    }
    Some(extra)
}

#[cfg(test)]
thread_local! {
    /// What the art [`dress_piece`] has reshaped on this thread has cost, all together.
    pub(crate) static DRESSED: std::cell::Cell<Budget> = const { std::cell::Cell::new(Budget { anchors: 0, lines: 0 }) };
}

/// What a painted piece with geometry `path` costs: its anchors and lines, plus a share of the
/// effects' budget for the object it becomes, so that a budget of [`Budget::EFFECTS`] holds at most
/// [`MAX_OBJECTS`](vectorcraft_plugins::objects::MAX_OBJECTS) pieces however small their paths.
fn piece_cost(path: &PathData) -> Budget {
    Budget::of(path).plus(piece_share())
}

/// Reserve each piece's root and the members that [`set_geometry`] builds for a compound.
fn painted_piece_nodes<'a>(paths: impl Iterator<Item = &'a PathData>) -> usize {
    paths.map(|path| 1usize.saturating_add(compound_members(path))).fold(0, usize::saturating_add)
}

/// The share of the effects' budget each painted piece costs besides its path ([`piece_cost`]).
fn piece_share() -> Budget {
    let max = vectorcraft_plugins::objects::MAX_OBJECTS;
    Budget { anchors: Budget::EFFECTS.anchors / max, lines: Budget::EFFECTS.lines / max }
}

/// Live-effect plug-in `plugin` (one that paints what it returns) with `params`, a later effect of
/// `item`, run on `leaf`, a path of [`transform_piece`] painted by `item` (its first fill or stroke),
/// with reference box `bounds`: `leaf` becomes a group of one path for each piece returned, in
/// order. The plug-in is given `appearance`'s fills and strokes and told that it is on item `index`
/// of them. A piece that gives fills (on a fill) or strokes (on a stroke) is painted by copies of
/// `item` with those paints ([`vectorcraft_plugins::painted::items`]), under the leaf's other fills
/// and strokes; one that gives none keeps the leaf's. Each path takes its piece's opacity, blending
/// mode and effects ([`dress_piece`]). Returns
/// what the paths cost ([`piece_cost`]); `None` (the leaf stays as it is) when the plug-in fails,
/// the pieces are refused (a swatch or pattern not in `doc`, or any without one), they would pass
/// `budget`, or the run takes more steps than are left for 3D geometry ([`spend_painted_run`]). A
/// deferred run is listed by `at`.
#[allow(clippy::too_many_arguments)]
fn paint_piece(
    leaf: &mut Node,
    item: &AppearanceItem,
    (appearance, index): (&Appearance, usize),
    (plugin, params): (&str, &serde_json::Value),
    bounds: Rect,
    budget: Budget,
    doc: Option<&Document>,
    at: Option<vectorcraft_plugins::deferred::Stage>,
) -> Option<Budget> {
    let (path, rule) = leaf_geometry(leaf).filter(|(path, _)| spend_painted_run(path))?;
    crate::params::check_returned_effects();
    let paints = vectorcraft_plugins::effect::Paints { appearance: Some(appearance), item: Some(index), at };
    let pieces = vectorcraft_plugins::effect::apply_painted(plugin, params, &path, bounds, rule, paints, doc)?;
    let mut made = pieces.iter().map(|p| piece_cost(&p.path)).fold(Budget { anchors: 0, lines: 0 }, Budget::plus);
    if !budget.fits(made) {
        return None;
    }
    if !vectorcraft_doc::live::reserve_placement_work(|| painted_piece_nodes(pieces.iter().map(|piece| &piece.path)).saturating_add(1)) {
        return None;
    }
    let mut children = vec![];
    for p in pieces.iter() {
        let gives = match item {
            AppearanceItem::Fill(_) => p.fills.is_some(),
            AppearanceItem::Stroke(_) => p.strokes.is_some(),
        };
        let items = if gives {
            let mut items = vectorcraft_plugins::painted::items(item, p);
            items.extend_from_slice(leaf.appearance.items.get(1..).unwrap_or_default());
            items
        } else {
            leaf.appearance.items.clone()
        };
        if items.is_empty() {
            continue;
        }
        let mut one = leaf.clone();
        one.appearance.items = items;
        set_geometry(&mut one, p.path.clone(), p.rule);
        made = made.plus(dress_piece(&mut one, &p.look, budget.minus(made), doc)?);
        children.push(Arc::new(one));
    }
    *leaf = Node::group(leaf.id, children);
    Some(made)
}

/// Every path and compound path under `art` (other than clipping paths) with a fill or stroke whose
/// own Transform effect has Transform Patterns or Scale Strokes & Effects on
/// ([`item_transform_options`]) or makes copies that carry the raster effects before it
/// ([`copied_row_raster_at`]), or whose own live-effect plug-in paints what it returns
/// ([`painted_plugin`]), made into a group of objects of its own ([`transform_item_leaf`]). The
/// new paths keep to one [`Budget::EFFECTS`] together (or to what `art` costs, when that is more).
/// The swatches and patterns painted pieces name must be in `doc`; without one they may name none.
fn transform_items(art: &mut Node, doc: Option<&Document>) {
    let mut used = art_cost(art);
    let max = Budget::EFFECTS.at_least(used);
    for_each_leaf(art, &mut |leaf| transform_item_leaf(leaf, max, &mut used, doc));
}

/// Path or compound path `n` as [`transform_items`] makes it into a group; `None` when it stays one
/// object.
pub(crate) fn item_pieces(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if !n.appearance.items.iter().any(item_makes_piece) {
        return None;
    }
    let mut art = n.clone();
    transform_items(&mut art, doc);
    matches!(art.kind, NodeKind::Group { .. }).then_some(art)
}

/// Is `e` an effect that makes a fill's or stroke's piece of a path an object of its own: a
/// Transform effect that [`reaches_appearance`], or a live-effect plug-in that paints what it
/// returns ([`painted_plugin`])?
fn makes_piece(e: &Effect) -> bool {
    reaches_appearance(e) || painted_plugin(e).is_some()
}

/// Where the fill's or stroke's own effects `fx` make its piece of a path an object of its own: the
/// index of the first effect that [`makes_piece`], or of the Transform effect whose copies carry the
/// raster effects before it ([`copied_row_raster_at`]), whichever is listed first.
fn piece_at(fx: &[Effect]) -> Option<usize> {
    let copied = copied_row_raster_at(fx);
    match fx.iter().position(makes_piece) {
        Some(at) => Some(copied.map_or(at, |t| t.min(at))),
        None => copied,
    }
}

/// Does `item` draw ([`crate::draws`]) and carry an effect that makes its piece an object of its own
/// ([`piece_at`])?
fn item_makes_piece(item: &AppearanceItem) -> bool {
    crate::draws(item) && piece_at(item.effects()).is_some()
}

/// `leaf`, a path or compound path with a fill or stroke whose own Transform effect has Transform
/// Patterns or Scale Strokes & Effects on, as a group with its id, name, transparency and the object
/// effects that go on its pieces ([`vectorcraft_doc::live::dress_pieces`]): a Pathfinder effect does
/// not combine them. In paint order, each such fill or stroke is a path of its own: the leaf's geometry after
/// the geometry effects of that fill or stroke before its first such Transform effect, transformed
/// as [`transform_leaf`] transforms an object with that effect's map, copies and options, so the
/// stroke's weight and dashes, the distances of the effects before the Transform effect and its
/// pattern follow the map, and the raster effects before it that follow it take their followed
/// values ([`follow_piece`]), on each copy the values that copy's map gives them
/// ([`follow_copies`]). The effects after it keep their values and apply to what it made
/// ([`keep_listed`]), and with Transform Objects off so do the effects before it. The reference box
/// is that geometry's bounds and the seed is the leaf's id, as the renderer draws a fill's or
/// stroke's own effects. A fill or stroke whose first such Transform effect makes copies that carry
/// the raster effects before it ([`copied_row_raster_at`]) becomes a path of its own the same way,
/// with neither option. The geometry effects after the Transform effect then
/// apply to the transformed path and its copies as one piece ([`transform_piece`]), and its other
/// effects stay on each of them, except that without either option the raster effects after a
/// Transform effect that makes copies paint once around all of them ([`lift_later_raster`]). The
/// other fills and strokes stay together on paths of the leaf's
/// geometry between them, with their own effects. Where something else takes the shapes of the art
/// ([`PathShapes`]), those that draw nothing are left out, so that they add no shape where the leaf
/// was before its painted fill or stroke moved, and a leaf that its effects leave nothing of is one path
/// without points. `max` is the budget of the whole art and `used`
/// what it has spent.
///
/// A fill or stroke whose first such effect is a live-effect plug-in that paints what it returns
/// ([`painted_plugin`]) becomes, in place of a transformed path, one path for each piece the
/// plug-in returns, painted by copies of the fill or stroke with the piece's paints
/// ([`vectorcraft_plugins::painted::items`]); the plug-in is given the geometry before it and told
/// which fill or stroke it is on. When it fails (or names a swatch or pattern not in `doc`, or any
/// without a document), the
/// fill or stroke paints that geometry as it is. The geometry effects after it then apply to all
/// the pieces as one ([`transform_piece`]).
fn transform_item_leaf(leaf: &mut Node, max: Budget, used: &mut Budget, doc: Option<&Document>) {
    if leaf.is_clipping_path() || !leaf.appearance.items.iter().any(item_makes_piece) {
        return;
    }
    let Some((path, rule)) = leaf_geometry(leaf) else { return };
    let mut original = leaf.clone();
    drop_attributes(&mut original);
    // The object's effects are in the leaf's path already.
    let ctx = GeomContext { source: None, ..GeomContext::of(&original) };
    let bounds = path.bounds().unwrap_or_default();
    // A path of the leaf's geometry painted by `items` alone, without the leaf's transparency,
    // attributes and object effects (the group keeps them).
    let piece = |items: Vec<AppearanceItem>| plain_piece(&original, items);
    // The pieces replace the leaf's own geometry (counted in `used`): each plain piece costs that
    // geometry again, and each transformed fill or stroke what its paths cost.
    let cost = Budget::of(&path);
    let mut pieces: Vec<Arc<Node>> = vec![];
    let mut plain: Vec<AppearanceItem> = vec![];
    // A run that draws nothing adds no shape of its own beside the shapes of the painted pieces.
    let draws = |i: &AppearanceItem| crate::group::makes_piece(i) || (crate::draws_effects(&original, i) && !i.effects().is_empty());
    let gives_shape = |run: &[AppearanceItem]| !run.is_empty() && (!PathShapes::on() || run.iter().any(draws));
    // Which items become a transformed piece of their own; every other run of items is one plain piece.
    let transformed: Vec<bool> = original.appearance.items.iter().map(item_makes_piece).collect();
    // The number of pieces after item `i` in paint order: each costs at least the leaf's geometry.
    if !vectorcraft_doc::live::reserve_placement_work(|| {
        1 + (0..transformed.len()).filter(|&i| transformed[i] || i == 0 || transformed[i - 1]).count()
    }) {
        return;
    }
    let used_before = *used;
    *used = used.minus(cost);
    let later = |i: usize| (i + 1..transformed.len()).filter(|&j| transformed[j] || j == i + 1 || transformed[j - 1]).count();
    for (i, item) in original.appearance.items.iter().enumerate() {
        let Some(at) = piece_at(item.effects()).filter(|_| crate::draws(item)) else {
            plain.push(item.clone());
            continue;
        };
        // The stages below run one effect at a time on changing lists: each Transform effect keeps
        // the room that the raster effects before it add now.
        let mut fx = item.effects().to_vec();
        crate::raster::pin_list(&mut fx);
        let run = std::mem::take(&mut plain);
        if gives_shape(&run) {
            pieces.push(Arc::new(piece(run)));
            *used = used.plus(cost);
        }
        // What the art's other paths leave of the budget, less the leaf's geometry for each piece
        // still to come: the geometry before the Transform effect and its copies keep to it.
        let reserved = (0..later(i)).fold(Budget { anchors: 0, lines: 0 }, |r, _| r.plus(cost));
        let limit = max.minus(reserved);
        let room = limit.minus(*used);
        // The fill's or stroke's gradient follows the geometry effects before the Transform effect.
        let mut carry = crate::Carry::default();
        let before = &fx[..at];
        let reshaped = crate::has_geometry(before) && !path.is_empty();
        // A limit on the work takes the copies in the geometry as they are made. The members it
        // becomes are charged with them, not again below.
        let charged = reshaped && vectorcraft_doc::live::counts_work();
        // `whole`: the leaf's path after them, for a fill that paints only some of its subpaths.
        let mut whole = None;
        let mut geometry = || {
            if reshaped {
                let (g, measured) = crate::geometry::apply_geometry_measured_within(before, &path, bounds, &ctx.item(item), room, &mut carry);
                whole = measured;
                g
            } else {
                path.clone()
            }
        };
        let Some(g) = (if charged { charging_members(|| Some(geometry())) } else { Some(geometry()) }) else {
            *used = used_before;
            return;
        };
        let Some(tb) = g.bounds() else { continue };
        let tb = whole.as_ref().and_then(|(path, _)| path.bounds()).unwrap_or(tb);
        // The Transform effects left out move neither the raster effects before them nor the
        // reference points of the ones after them ([`crate::Carry::hide_skipped`]).
        carry.hide_skipped(&mut fx);
        let before = &fx[..at];
        let mut params = merged_params(&fx[at].id, &fx[at].params);
        let measured = whole.as_ref().map_or(&g, |(path, _)| path);
        crate::distort::pin_reference(&fx[at].id, &mut params, ctx.seed, |back| measured.transformed(back).bounds());
        // Where each effect the piece keeps sits among the item's effects.
        let kept: Vec<usize> = (0..at).filter(|&k| !is_geometry(&fx[k].id)).chain(at + 1..fx.len()).collect();
        // A Transform effect after this one that makes copies holds the raster effects before this
        // one back from every Transform effect ([`crate::raster::followed`]).
        let held_later = fx.get(at + 1..).unwrap_or_default().iter().any(crate::raster::holds_back);
        // The effects before the Transform effect that it keeps, each raster effect following the
        // geometry effects before it that moved the geometry ([`crate::raster::without_geometry`])
        // unless held back.
        let kept_before: Vec<Effect> =
            if held_later { before.iter().filter(|e| !is_geometry(&e.id)).cloned().collect() } else { crate::without_geometry(before, ctx.seed) };
        if let Some(plugin) = painted_plugin(&fx[at]) {
            let mut it = item.clone();
            let rest: Vec<Effect> = kept_before.iter().chain(&fx[at + 1..]).cloned().collect();
            *it.effects_mut() = rest.clone();
            let mut one = Appearance { items: vec![it.clone()], ..Default::default() };
            if carry.moves(&one) {
                carry.apply(&mut one);
            }
            let it = one.items.pop().unwrap_or(it);
            let stage = vectorcraft_plugins::deferred::Stage { object: ctx.seed, effect: at, item: Some(i) };
            let paints = vectorcraft_plugins::effect::Paints { appearance: Some(&original.appearance), item: Some(i), at: Some(stage) };
            // The plug-in is left out for the piece when it would be for the whole path. The effects after
            // it measure what it makes of the whole path.
            let later = rest.iter().any(|e| e.visible && is_geometry(&e.id));
            let measured = |path: &PathData| {
                let ctx = GeomContext { doc, stage: Some(stage), ..ctx.item(item) };
                measure_whole(&fx[at], &params, std::slice::from_ref(path), (tb, room), &ctx, false)
            };
            let whole = whole.map(|(path, _)| {
                let made = measured(&path);
                (path, made)
            });
            let left_out = matches!(whole, Some((_, None)));
            crate::params::check_returned_effects();
            let painted = (!left_out && spend_painted_run(&g))
                .then(|| vectorcraft_plugins::effect::apply_painted(plugin, &params, &g, tb, rule, paints, doc))
                .flatten()
                .map(|pieces| {
                    pieces.iter().map(|p| (p.path.clone(), p.rule, vectorcraft_plugins::painted::items(&it, p), p.look.clone())).collect::<Vec<_>>()
                })
                .filter(|pieces| room.fits(pieces.iter().map(|(p, ..)| piece_cost(p)).fold(Budget { anchors: 0, lines: 0 }, Budget::plus)))
                .map(|mut pieces| {
                    pieces.retain(|(_, _, items, _)| !items.is_empty());
                    pieces
                });
            // The estimate includes the first piece's root. Reserve the item group and the
            // remaining piece nodes. The same group also wraps the fallback piece.
            if !vectorcraft_doc::live::reserve_placement_work(|| {
                painted.as_ref().map_or(0, |pieces| painted_piece_nodes(pieces.iter().map(|(path, ..)| path)).saturating_sub(1)).saturating_add(1)
            }) {
                *used = used_before;
                return;
            }
            // The paths the pieces become, with their own geometry effects applied, and what they
            // cost; `None` as soon as a piece's own geometry effects would pass `room`.
            let build = |returned: Vec<(PathData, FillRule, Vec<AppearanceItem>, vectorcraft_plugins::painted::Look)>| {
                let mut made = returned.iter().map(|(path, ..)| piece_cost(path)).fold(Budget { anchors: 0, lines: 0 }, Budget::plus);
                let mut group: Vec<Arc<Node>> = vec![];
                for (path, rule, items, look) in returned {
                    let mut p = piece(items);
                    set_geometry(&mut p, path, rule);
                    made = made.plus(dress_piece(&mut p, &look, room.minus(made), doc)?);
                    group.push(Arc::new(p));
                }
                Some((group, made))
            };
            // A failed run, or pieces whose own geometry effects would pass the budget, draws the
            // fill or stroke on the geometry it was given, at that geometry's own cost.
            let built = painted.and_then(build);
            let took = built.is_some();
            let (group, made) = if let Some(built) = built {
                built
            } else {
                // Pieces refused only for want of a document, for the piece's path or the whole one, are left to the
                // evaluation that has one.
                let needs_document = |path: &PathData| painted_run_needs_document(plugin, &params, path, tb, rule, paints);
                let given = || whole.iter().map(|(path, _)| path).chain([&g]);
                let waits = doc.is_none() && given().any(needs_document) && given().all(|path| needs_document(path) || measured(path).is_some());
                if !waits {
                    crate::note_incomplete_effect();
                }
                if !charged && !vectorcraft_doc::live::reserve_placement_work(|| compound_members(&g)) {
                    *used = used_before;
                    return;
                }
                let mut p = piece(vec![it]);
                set_geometry(&mut p, g.clone(), rule);
                (vec![Arc::new(p)], piece_cost(&g))
            };
            *used = used.plus(made);
            let mut p = Node::group(leaf.id, group);
            let whole = whole.filter(|_| later).map(|(path, made)| WholePath {
                paths: made.filter(|_| took).unwrap_or_else(|| vec![path]),
                places: None,
                effects: rest,
            });
            transform_piece(&mut p, (ctx.seed, i, &kept), (crate::raster::held_back(before), whole), true, limit, used, doc);
            pieces.push(Arc::new(p));
            continue;
        }
        if !charged && !vectorcraft_doc::live::reserve_placement_work(|| compound_members(&g)) {
            *used = used_before;
            return;
        }
        let (_, copies) = crate::distort::transform_map(tb, &params, ctx.seed);
        let options = crate::distort::TransformOptions::of(&params);
        let map = crate::distort::transform_affine(tb, &params, ctx.seed);
        let mut it = item.clone();
        let rest: Vec<Effect> = kept_before.iter().chain(&fx[at + 1..]).cloned().collect();
        *it.effects_mut() = rest.clone();
        let mut p = piece(vec![it]);
        if carry.moves(&p.appearance) {
            carry.apply(&mut p.appearance);
        }
        set_geometry(&mut p, g.clone(), rule);
        let after = kept_before.len();
        let keep = |k: usize| k >= after || !options.objects;
        let from = crate::raster::held_back(before);
        // Each copy carries the raster effects before the Transform effect, following that copy's
        // map, unless a Transform effect before or after it holds them back.
        let copied = copies > 0 && !held_later && from == 0;
        // The Transform effect is left out for the piece when it would be for the whole path.
        // Its copies are objects of their own.
        let moved_whole =
            whole.as_ref().map(|(whole, _)| measure_whole(&fx[at], &params, std::slice::from_ref(whole), (tb, room), &ctx.item(item), true));
        // Where the whole path has no room for all the copies, the piece has no more of them.
        let fewer = moved_whole.iter().flatten().map(|paths| paths.len().saturating_sub(1)).fold(copies, usize::min);
        let (made, moved) = if matches!(moved_whole, Some(None)) {
            crate::note_incomplete_effect();
            (Budget::of(&g), false)
        } else if fewer == 0 && copies > 0 {
            // Without a copy, the original stays where it is.
            (Budget::of(&g), false)
        } else {
            let nodes = copy_room(&p);
            transform_leaf(&mut p, &g, map, fewer, options, (room, &nodes), copied, Some((&rest, &keep)))
        };
        *used = used.plus(made);
        if moved && copied {
            follow_copies(&mut p, map, Some(0..after));
        } else if moved && !held_later {
            follow_piece(&mut p, kept_before.get(from..).unwrap_or_default(), from, &fx[at], ctx.seed);
        }
        if !moved {
            // Left out, it moves no later reference point either.
            crate::raster::leave_out_of_stored(&mut fx, at);
            for item in &mut p.appearance.items {
                for (e, left) in item.effects_mut().iter_mut().skip(after).zip(&fx[at + 1..]) {
                    *e = left.clone();
                }
            }
        }
        let whole = whole.map(|(path, places)| {
            let (paths, places) = match moved_whole.flatten().filter(|_| moved) {
                Some(paths) => {
                    let places = places.map(|places| places.drawn(&path, &paths));
                    (paths, places)
                }
                None => (vec![path], places),
            };
            WholePath { paths, places, effects: kept_before.iter().chain(&fx[at + 1..]).cloned().collect() }
        });
        transform_piece(&mut p, (ctx.seed, i, &kept), (crate::raster::held_back(&fx[..=at]), whole), false, limit, used, doc);
        // Without Transform Patterns and Scale Strokes & Effects, the raster effects after the
        // Transform effect paint once around all the copies, as they paint around the one path of
        // every copy.
        if copies > 0 && !options.reach_appearance() {
            lift_later_raster(&mut p, after);
        }
        pieces.push(Arc::new(p));
    }
    if gives_shape(&plain) {
        pieces.push(Arc::new(piece(plain)));
        *used = used.plus(cost);
    }
    if pieces.is_empty() && PathShapes::on() {
        // The effects emptied every painted piece: the leaf still takes part, without area.
        let mut items = original.appearance.items.clone();
        items.iter_mut().for_each(|i| i.effects_mut().clear());
        let mut emptied = piece(items);
        set_geometry(&mut emptied, PathData::default(), rule);
        pieces.push(Arc::new(emptied));
    }
    leaf.appearance.items.clear();
    leaf.appearance.contents_index = None;
    leaf.knockout = vectorcraft_doc::Knockout::Off;
    leaf.kind = NodeKind::Group { children: pieces, clip: false };
    vectorcraft_doc::live::dress_pieces(&original, leaf);
    keep_outlined_stroke(&original.appearance, leaf);
}

/// Apply the visible geometry effects left on the fills or strokes of each path under `p` (a
/// transformed piece of [`transform_item_leaf`] and its copies) to all of `p`'s paths as one piece:
/// each effect takes the bounds of all the paths as its reference box and `seed`, as an object's
/// own effects reshape all its paths ([`reshape_leaves_carrying`]). Each path applies its own copy of
/// the effect, at the effect's own distances. A Transform effect with Transform Patterns or Scale
/// Strokes & Effects on transforms each path as [`transform_leaf`] does, and leaves the values of
/// the effects after it, and with Transform Objects off those before it, as they are
/// ([`keep_listed`]).
/// A live-effect plug-in that paints what it returns ([`painted_plugin`]) makes each path one path
/// for each piece it returns ([`paint_piece`]). A path with several fills or strokes (those a
/// painted plug-in returned) takes such an effect, a live-effect plug-in or a geometry effect on
/// strokes once for each of them, in paint order, given its own place among them
/// ([`shares_stage`]): each run's pieces replace only that fill or stroke, and a run that fails or
/// would pass the budget leaves that fill or stroke on the path as it was, which fails an evaluation
/// that requires whole effects ([`crate::try_whole_effects`]). The raster effects
/// before a Transform effect follow it ([`follow_piece`]), except the first `held` effects, which
/// a Transform effect before the piece's effects that makes copies holds back, and the effects
/// before such a Transform effect among the piece's effects. The geometry effects then
/// leave the fills and strokes; their other effects stay. The paths keep to `max` together with
/// the rest of the art (`used`), and the swatches and patterns painted pieces name must be in
/// `doc`. `(seed, source, kept)`: the object's seed, the index in the object's appearance of the
/// fill or stroke the piece was made from, and the index among that item's effects of each effect
/// the piece kept, which a deferred live-effect plug-in is listed by. `painted`: `p`'s paths are
/// the pieces of a painted run, each of which `used` counts at [`piece_cost`]. `whole`: for a fill
/// that paints only some subpaths of its path, that path: each effect then takes its bounds as its
/// reference box.
fn transform_piece(
    p: &mut Node,
    (seed, source, kept): (u64, usize, &[usize]),
    (held, mut whole): (usize, Option<WholePath>),
    painted: bool,
    max: Budget,
    used: &mut Budget,
    doc: Option<&Document>,
) {
    let mut count = 0;
    for_each_leaf(p, &mut |l| {
        for item in &l.appearance.items {
            count = count.max(item.effects().len());
        }
    });
    let outer = held;
    // The effects before a Transform effect among the piece's effects that makes copies are held back
    // from the Transform effects before it too.
    let mut held = held;
    for_each_leaf(p, &mut |l| {
        for item in &l.appearance.items {
            if let Some(last) = item.effects().iter().rposition(crate::raster::holds_back) {
                held = held.max(last);
            }
        }
    });
    // Whether `used` counts each path under `p`, in the order `for_each_leaf` visits them, at
    // [`piece_cost`] (its geometry and a painted piece's share) rather than at its geometry alone.
    // The pieces of a painted run are counted so, and so is the first path an effect makes of one
    // that was: the paths of a Transform effect's copies share their original's share.
    let mut shares = vec![painted; leaf_count(p)];
    for j in 0..count {
        let Some(bounds) = p.geometric_bounds() else { break };
        let bounds = whole.as_ref().and_then(WholePath::bounds).unwrap_or(bounds);
        let turned = turned_boxes(p, j, whole.as_ref());
        // What the effect makes of the whole path, within what the piece could take: it is left out
        // for the piece when it would be for the whole path.
        let next_whole = whole.as_ref().and_then(|WholePath { paths, effects, .. }| {
            let e = effects.get(j).filter(|e| e.visible && is_geometry(&e.id))?;
            // A live-effect plug-in is given what the piece gives it.
            let mut first = None;
            p.walk(&mut |l| {
                if first.is_none() && !l.appearance.items.is_empty() {
                    first = leaf_geometry(l).map(|(_, rule)| (l.appearance.clone(), rule));
                }
            });
            let (appearance, rule) = first?;
            let stage = vectorcraft_plugins::deferred::Stage { object: seed, effect: kept.get(j).copied().unwrap_or(j), item: Some(source) };
            let ctx = GeomContext { seed, doc, rule, appearance: Some(&appearance), item: Some(0), stage: Some(stage), ..Default::default() };
            let room = max.minus(used.minus(art_cost(p)));
            // The copies of a Transform effect are objects of their own where [`piece_stage`] makes them so.
            let apart = reaches_appearance(e) || copies_carry(effects, e, (j, outer));
            let params = merged_params(&e.id, &pinned(e, seed, &turned).params);
            let next = measure_whole(e, &params, paths, (bounds, room), &ctx, apart);
            if next.is_none() && crate::raster::holds_back(e) {
                held = held.max(j);
            }
            Some(next)
        });
        if matches!(next_whole, Some(None)) {
            crate::note_incomplete_effect();
            leave_out_of_piece(p, whole.as_mut(), j);
            continue;
        }
        let from = held.min(j);
        let mut holds = false;
        let stage = vectorcraft_plugins::deferred::Stage { object: seed, effect: kept.get(j).copied().unwrap_or(j), item: Some(source) };
        let places = whole.as_ref().and_then(|w| w.places.as_ref());
        let at = PieceStage { j, from, outer, seed, bounds, turned, doc, stage, places, took: Cell::new(false) };
        // Stage `j` on `leaf`, a path `used` counts at `piece_cost` when `share`: whether `used`
        // counts each path it became so, or `None` when it stays as it was.
        let mut on_leaf = |leaf: &mut Node, share: bool| -> Option<Vec<bool>> {
            let effect = |item: &AppearanceItem| item.effects().get(j).filter(|e| e.visible && is_geometry(&e.id)).cloned();
            let items = &leaf.appearance.items;
            let first = items.first()?;
            let (path, _) = leaf_geometry(leaf)?;
            // What `used` counts the path at; what the other paths leave of the budget is the rest.
            let geometry = Budget::of(&path);
            let counted = if share { piece_cost(&path) } else { geometry };
            if shares_stage(items, j) {
                let e = effect(first)?;
                holds |= crate::raster::holds_back(&e);
                let appearance = leaf.appearance.clone();
                // A painted run's pieces each cost a share of their own ([`paint_piece`]); the
                // paths of any other effect keep the leaf's.
                let painted = painted_plugin(&e).is_some();
                let before = if painted { counted } else { geometry };
                let room = max.minus(used.minus(before));
                let Some(made) = piece_stage(leaf, &e, &at, (&appearance, 0), room) else {
                    if !stage_needs_document(leaf, &e, &at, (&appearance, 0)) {
                        crate::note_incomplete_effect();
                    }
                    return None;
                };
                *used = used.minus(before).plus(made);
                return Some((0..leaf_count(leaf)).map(|k| painted || (share && k == 0)).collect());
            }
            // Each fill or stroke takes the effect on its own path, given the leaf's fills and
            // strokes and its own place among them; those left with the same path as the one
            // before them stay on it. Each path costs its geometry and a painted piece's share.
            // Each run is first given all the room the art leaves. When a fill or stroke that keeps
            // the leaf's path then finds no room for its copy of it, the results are placed again,
            // each but the last leaving room for one more copy of the leaf's own path; a result
            // that does not fit that room is left out. Only a fill or stroke that keeps the leaf's
            // path right after one that changed costs such a copy (the ones after it stay on that
            // copy), so every copy fits but the first fill's or stroke's, when the art leaves no
            // room for it: the leaf then stays as it was. A live-effect plug-in is given all the
            // room the art leaves, and each placing checks that its result fits; a built-in effect
            // builds within the room of each placing.
            let appearance = leaf.appearance.clone();
            let one = piece_cost(&path);
            let n = appearance.items.len();
            let base = used.minus(counted);
            let alone = |item: &AppearanceItem| {
                let mut sub = leaf.clone();
                sub.appearance.items = vec![item.clone()];
                sub
            };
            // `item`, the `k`th fill or stroke, alone on the leaf's path with effect `e` applied
            // within `room`, what its paths cost, whether `e` was left incomplete on them
            // ([`crate::trial_effects`]) and whether they took `e`, a Transform effect: `at` is told
            // only of a result that a placing keeps. `None` when it failed or found no room.
            let apply = |item: &AppearanceItem, k: usize, e: &Effect, room: Budget| {
                let painted = painted_plugin(e).is_some();
                let room = if painted { room } else { room.minus(piece_share()) };
                let mut sub = alone(item);
                let before = at.took.replace(false);
                let (made, partial) = crate::trial_effects(|| piece_stage(&mut sub, e, &at, (&appearance, k), room));
                let took = at.took.replace(before);
                let made = made?;
                Some((sub, if painted { made } else { made.plus(piece_share()) }, partial, took))
            };
            // Each fill's or stroke's live-effect plug-in run. A result is kept only while a
            // placing places it on a path of its own; one that does not fit is dropped, with what
            // it cost, and the plug-in runs again in the second placing only when that much room
            // is left there (a result small enough to cache comes back from the cache). A result
            // with the same path as the one before it costs nothing: it is placed on that path
            // whatever room is left, and dropped once its fill or stroke is moved there. The
            // results kept at once cost at most what the two placings place.
            let mut runs: Vec<PluginRun> = vec![PluginRun::Not; n];
            let mut kept_cost = Budget { anchors: 0, lines: 0 };
            // Each placing gives the paths, whether `used` counts each of the paths they hold at
            // `piece_cost` (all of a painted run's, and the first of any other result's), what
            // the art then spends, and whether a fill or stroke took its effect incompletely or not
            // at all. `at` is told when a result it placed took a Transform effect.
            let mut split = |reserve: bool| -> Option<(Vec<Node>, Vec<bool>, Budget, bool)> {
                let mut spent = base;
                let (mut incomplete, mut took) = (false, false);
                let mut out: Vec<Node> = vec![];
                let mut counts: Vec<bool> = vec![];
                for (k, (item, ran)) in appearance.items.iter().zip(runs.iter_mut()).enumerate() {
                    let room = if reserve && k + 1 < n { max.minus(spent).minus(one) } else { max.minus(spent) };
                    let e = effect(item);
                    let takes = e.is_some();
                    let paints = e.as_ref().is_some_and(|e| painted_plugin(e).is_some());
                    // Does `sub` stay on the path of the result before it, at no cost?
                    let merges = |sub: &Node| out.last().is_some_and(|last| same_path(last, sub));
                    // What the kept plug-in result this fill or stroke takes cost.
                    let mut taken = None;
                    let result = match e {
                        None => None,
                        Some(e) => {
                            holds |= crate::raster::holds_back(&e);
                            if vectorcraft_plugins::effect::plugin_id(&e.id).is_some() {
                                let again = match ran {
                                    PluginRun::Not | PluginRun::Merged => true,
                                    PluginRun::Left(cost) => room.fits(*cost),
                                    PluginRun::Kept(..) | PluginRun::Failed => false,
                                };
                                if again {
                                    #[cfg(test)]
                                    PLUGIN_RUNS.with(|n| n.set(n.get() + 1));
                                    *ran = match apply(item, k, &e, max.minus(base)) {
                                        None => PluginRun::Failed,
                                        Some((sub, cost, ..)) if !room.fits(cost) && !merges(&sub) => PluginRun::Left(cost),
                                        Some((sub, cost, partial, _)) => {
                                            kept_cost = kept_cost.plus(cost);
                                            PluginRun::Kept(sub, cost, partial)
                                        }
                                    };
                                }
                                match ran {
                                    PluginRun::Kept(sub, cost, partial) if room.fits(*cost) || merges(sub) => {
                                        taken = Some(*cost);
                                        Some((sub.clone(), *cost, *partial, false))
                                    }
                                    PluginRun::Kept(_, cost, _) => {
                                        let cost = *cost;
                                        kept_cost = kept_cost.minus(cost);
                                        *ran = PluginRun::Left(cost);
                                        None
                                    }
                                    PluginRun::Not | PluginRun::Merged | PluginRun::Left(_) | PluginRun::Failed => None,
                                }
                            } else {
                                // A built-in effect that finds no room within `room` leaves the
                                // leaf's path. When its result is not on the path before it, it
                                // is built again with all the room the art leaves and taken only
                                // when that result is on the path before it, which costs nothing.
                                let made = apply(item, k, &e, room);
                                let short = match &made {
                                    None => true,
                                    Some((sub, cost, ..)) => !merges(sub) && (!room.fits(*cost) || same_path(sub, leaf)),
                                };
                                match out.last() {
                                    Some(_) if short => match apply(item, k, &e, max.minus(base)) {
                                        Some(again) if merges(&again.0) => Some(again),
                                        _ => made,
                                    },
                                    _ => made,
                                }
                            }
                        }
                    };
                    let placed = match result {
                        Some((sub, cost, partial, moved)) if room.fits(cost) || merges(&sub) => {
                            incomplete |= partial;
                            took |= moved;
                            Some((sub, cost, paints))
                        }
                        _ => {
                            incomplete |= takes && !effect(item).is_some_and(|e| stage_needs_document(leaf, &e, &at, (&appearance, k)));
                            None
                        }
                    };
                    // A fill or stroke whose result is not placed stays on the leaf's path, which
                    // is copied only when the path before it is another.
                    let (mut sub, cost, all) = match placed {
                        Some(placed) => placed,
                        None => match out.last_mut() {
                            Some(last) if same_path(last, leaf) => {
                                last.appearance.items.push(item.clone());
                                continue;
                            }
                            _ => (alone(item), one, true),
                        },
                    };
                    match out.last_mut() {
                        Some(last) if same_path(last, &sub) => {
                            last.appearance.items.append(&mut sub.appearance.items);
                            if let Some(cost) = taken {
                                kept_cost = kept_cost.minus(cost);
                                *ran = PluginRun::Merged;
                            }
                        }
                        _ if !max.minus(spent).fits(cost) => return None,
                        _ => {
                            spent = spent.plus(cost);
                            counts.extend((0..leaf_count(&sub)).map(|k| all || k == 0));
                            out.push(sub);
                        }
                    }
                    #[cfg(test)]
                    HELD_PEAK.with(|p| p.set(p.get().at_least(kept_cost)));
                }
                if took {
                    at.took.set(true);
                }
                Some((out, counts, spent, incomplete))
            };
            let split = split(false).or_else(|| split(true));
            if split.as_ref().is_none_or(|(.., incomplete)| *incomplete) {
                crate::note_incomplete_effect();
            }
            let (mut out, counts, spent, _) = split?;
            *used = spent;
            *leaf = match out.len() {
                1 => out.pop().unwrap_or_else(|| leaf.clone()),
                _ => Node::group(leaf.id, out.into_iter().map(Arc::new).collect()),
            };
            Some(counts)
        };
        let mut next: Vec<bool> = vec![];
        let mut visited = 0;
        let mut took = false;
        for_each_leaf(p, &mut |leaf| {
            let share = shares.get(visited).copied().unwrap_or(false);
            visited += 1;
            let made = on_leaf(leaf, share);
            took |= made.is_some();
            next.extend(made.unwrap_or_else(|| vec![share]));
        });
        shares = next;
        let moved = at.took.get();
        if let (Some(whole), Some(next)) = (&mut whole, next_whole.flatten())
            && let Some(id) = whole.effects.get(j).map(|e| e.id.clone())
            && took
            && (moved || id != "distort.transform")
        {
            let paths = std::mem::replace(&mut whole.paths, next);
            let places = whole.places.take().and_then(|places| places.after(&id));
            whole.places = places.map(|places| match paths.first() {
                Some(path) => places.drawn(path, &whole.paths),
                None => places,
            });
        }
        // A Transform effect that no path took is left out of the reference points of the ones after
        // it. One that some paths took counts for all of them, so that they stay in place together.
        if !moved {
            leave_out_of_piece(p, whole.as_mut(), j);
        }
        if holds {
            held = held.max(j);
        }
    }
    for_each_leaf(p, &mut |leaf| {
        for item in &mut leaf.appearance.items {
            item.effects_mut().retain(|e| !(e.visible && is_geometry(&e.id)));
        }
    });
}

/// The path of which the fill of a piece ([`transform_piece`]) paints only some subpaths.
struct WholePath {
    /// The whole path as the effects so far leave it: a path for each object that they make of it.
    paths: Vec<PathData>,
    /// Where the subpaths of each path of the piece are in the one it is made from, while the effects
    /// keep that.
    places: Option<crate::geometry::Places>,
    /// The effects of the piece.
    effects: Vec<Effect>,
}

impl WholePath {
    fn bounds(&self) -> Option<Rect> {
        self.paths.iter().filter_map(PathData::bounds).reduce(|a, b| a.union(b))
    }
}

/// What effect `e` with params `p`, whose reference box is `b`, makes of `paths`, a [`WholePath`],
/// within `room`: only to measure it, so the placement limit is not charged for it. `apart`: each copy
/// a Transform effect makes is a path of its own, as is each piece of a live-effect plug-in that paints
/// what it returns. `None` when the effect is left out.
fn measure_whole(
    e: &Effect,
    p: &serde_json::Value,
    paths: &[PathData],
    (b, room): (Rect, Budget),
    ctx: &GeomContext,
    apart: bool,
) -> Option<Vec<PathData>> {
    use vectorcraft_doc::live::{generation_refusals, without_second_charge};
    let painting = painted_plugin(e).zip(ctx.appearance.and_then(|a| a.items.get(ctx.item?)));
    without_second_charge(generation_refusals(), || {
        let mut left = room;
        let mut out = vec![];
        for path in paths {
            let made = if let Some((plugin, item)) = painting {
                // Each piece with its own geometry effects applied, as it is drawn.
                let mut item = item.clone();
                item.effects_mut().clear();
                let mut art = Node::path(NodeId(ctx.seed), PathData::new(vec![]), Appearance { items: vec![item.clone()], ..Default::default() });
                set_geometry(&mut art, path.clone(), ctx.rule);
                paint_piece(&mut art, &item, (ctx.appearance?, ctx.item?), (plugin, p), b, left, ctx.doc, ctx.stage)?;
                let mut pieces = vec![];
                for_each_leaf(&mut art, &mut |leaf| pieces.extend(leaf_geometry(leaf).map(|(path, _)| path)));
                pieces
            } else {
                let made = crate::geometry::apply_one(&e.id, p, path, b, ctx, left, false)?;
                if apart && e.id == "distort.transform" {
                    // Its copies leave out the subpaths without anchors.
                    let drawn = |sp: &&craft_geom::SubPath| crate::geometry::has_empty(&made) || !sp.anchors.is_empty();
                    let count = path.subpaths.iter().filter(drawn).count().max(1);
                    made.subpaths.chunks(count).map(|copy| PathData::new(copy.to_vec())).collect()
                } else {
                    vec![made]
                }
            };
            for path in made {
                let cost = Budget::of(&path);
                if !left.fits(cost) {
                    return None;
                }
                left = left.minus(cost);
                out.push(path);
            }
        }
        Some(out)
    })
}

/// The Transform effect at `j` of the effects of the piece `p` was left out: the reference points of
/// the ones after it, on `p` and on its `whole` path, go without it
/// ([`crate::raster::leave_out_of_stored`]).
fn leave_out_of_piece(p: &mut Node, whole: Option<&mut WholePath>, j: usize) {
    for_each_leaf(p, &mut |leaf| {
        for item in &mut leaf.appearance.items {
            crate::raster::leave_out_of_stored(item.effects_mut(), j);
        }
    });
    if let Some(whole) = whole {
        crate::raster::leave_out_of_stored(&mut whole.effects, j);
    }
}

/// A fill's or stroke's live-effect plug-in run in a placing of [`transform_piece`]: not run yet,
/// its result, what that costs and whether it is incomplete while a placing places it on a path of
/// its own, what a result that did not fit cost (the result itself is dropped), a result dropped
/// once its fill or stroke was placed on the path before it, or failed.
#[derive(Clone)]
enum PluginRun {
    Not,
    Kept(Node, Budget, bool),
    Left(Budget),
    Merged,
    Failed,
}

#[cfg(test)]
thread_local! {
    /// The most the live-effect plug-in results [`transform_piece`] keeps from one fill or stroke
    /// to the next have cost at once on this thread.
    pub(crate) static HELD_PEAK: std::cell::Cell<Budget> = const { std::cell::Cell::new(Budget { anchors: 0, lines: 0 }) };
    /// How many times [`transform_piece`] has run a fill's or stroke's live-effect plug-in on this
    /// thread when they did not share the stage.
    pub(crate) static PLUGIN_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Where a stage of [`transform_piece`] runs: `j`, the index of its effect among the piece's
/// effects; `from`, the first of the effects before it whose raster effects follow a Transform
/// effect; `outer`, how many of the piece's effects a Transform effect before them holds back; the
/// object's `seed`; the reference box `bounds` of all the piece's paths and that box `turned` back
/// ([`turned_boxes`]); the document that painted pieces' swatches and patterns must be in; the
/// `stage` a deferred live-effect plug-in is listed by; the `places` of the paths' subpaths, for a
/// fill that paints only some subpaths of its path; and whether a path `took` the effect.
struct PieceStage<'a> {
    j: usize,
    from: usize,
    outer: usize,
    seed: u64,
    bounds: Rect,
    turned: Vec<(Affine, Rect)>,
    doc: Option<&'a Document>,
    stage: vectorcraft_plugins::deferred::Stage,
    places: Option<&'a crate::geometry::Places>,
    /// Set once a path takes the effect.
    took: Cell<bool>,
}

impl PieceStage<'_> {
    /// See [`pinned`].
    fn pinned<'e>(&self, e: &'e Effect) -> Cow<'e, Effect> {
        pinned(e, self.seed, &self.turned)
    }
}

/// `e`, an effect of a piece of the object `seed` names, with its reference point found on the bounds
/// of the whole piece ([`crate::distort::pin_reference`]), which are `turned` back ([`turned_boxes`]),
/// as the paths of the piece take it one by one.
fn pinned<'e>(e: &'e Effect, seed: u64, turned: &[(Affine, Rect)]) -> Cow<'e, Effect> {
    let Some(map) = crate::distort::reference_map(&e.params) else { return Cow::Borrowed(e) };
    let mut e = e.clone();
    crate::distort::pin_reference(&e.id, &mut e.params, seed, |_| turned.iter().find(|(m, _)| *m == map).map(|(_, b)| *b));
    Cow::Owned(e)
}

/// Is `e`, the effect of stage `at` that [`piece_stage`] did not apply to `leaf`, a live-effect plug-in
/// that paints pieces which name a swatch or pattern, in an evaluation without a document? The fill or
/// stroke then stays as it is for the evaluation that has one, which is no incomplete effect.
fn stage_needs_document(leaf: &Node, e: &Effect, at: &PieceStage, (appearance, index): (&Appearance, usize)) -> bool {
    if at.doc.is_some() {
        return false;
    }
    let e = &*at.pinned(e);
    let (Some(plugin), Some((path, rule))) = (painted_plugin(e), leaf_geometry(leaf)) else { return false };
    let paints = vectorcraft_plugins::effect::Paints { appearance: Some(appearance), item: Some(index), at: Some(at.stage) };
    painted_run_needs_document(plugin, &merged_params(&e.id, &e.params), &path, at.bounds, rule, paints)
}

/// Each map that a placement gave the Transform effects at index `j` of the fills and strokes in `p`
/// ([`crate::distort::reference_map`]), with the bounds of all of `p`, or of its `whole` path, turned
/// back by it.
fn turned_boxes(p: &mut Node, j: usize, whole: Option<&WholePath>) -> Vec<(Affine, Rect)> {
    let mut maps: Vec<Affine> = vec![];
    for_each_leaf(p, &mut |l| {
        for e in l.appearance.items.iter().filter_map(|item| item.effects().get(j)).filter(|e| e.visible && e.id == "distort.transform") {
            if let Some(map) = crate::distort::reference_map(&e.params)
                && !maps.contains(&map)
            {
                maps.push(map);
            }
        }
    });
    let turned = |back: Affine| match whole {
        Some(whole) => whole.paths.iter().filter_map(|path| path.transformed(back).bounds()).reduce(|a, b| a.union(b)),
        None => transformed(p, back).geometric_bounds(),
    };
    maps.into_iter().filter_map(|map| Some((map, turned(map.inverse())?))).collect()
}

/// Can stage `j` of [`transform_piece`] run once for all of a path's `items`: there is at most one,
/// or they hold the same effects and the effect at `j` is not a visible geometry effect, is a
/// Transform effect, or is a built-in geometry effect and they are all fills (an effect that
/// changes a fill's path does not depend on which fill it is on)?
fn shares_stage(items: &[AppearanceItem], j: usize) -> bool {
    let Some(first) = items.first() else { return true };
    if items.len() == 1 {
        return true;
    }
    if !items.iter().all(|i| i.effects() == first.effects()) {
        return false;
    }
    match first.effects().get(j) {
        Some(e) if e.visible && is_geometry(&e.id) => {
            vectorcraft_plugins::effect::plugin_id(&e.id).is_none() && (reaches_appearance(e) || items.iter().all(AppearanceItem::is_fill))
        }
        _ => true,
    }
}

/// Effect `e`, a visible geometry effect at stage `at` of [`transform_piece`], applied to `leaf`, a
/// path painted by its first fill or stroke (and, when they share the stage, [`shares_stage`], the
/// others): `appearance` is what the effect is given of the path's fills and strokes and `index`
/// which of them it is on. A live-effect plug-in that paints what it returns makes `leaf` a group
/// of its pieces ([`paint_piece`]), and a Transform effect that reaches its appearance transforms
/// it ([`transform_leaf`]). Returns what the new paths cost, within `room`; `None` when `leaf`
/// stays as it is.
fn piece_stage(leaf: &mut Node, e: &Effect, at: &PieceStage, (appearance, index): (&Appearance, usize), room: Budget) -> Option<Budget> {
    let item = leaf.appearance.items.first()?.clone();
    // The effects before this one as they were before it moved the path.
    let was = item.effects().get(at.from..at.j).unwrap_or_default();
    let (path, rule) = leaf_geometry(leaf)?;
    let e = &*at.pinned(e);
    if let Some(plugin) = painted_plugin(e) {
        let params = merged_params(&e.id, &e.params);
        return paint_piece(leaf, &item, (appearance, index), (plugin, &params), at.bounds, room, at.doc, Some(at.stage));
    }
    let copied = copies_carry(item.effects(), e, (at.j, at.outer));
    if reaches_appearance(e) || copied {
        let params = merged_params(&e.id, &e.params);
        let (_, copies) = crate::distort::transform_map(at.bounds, &params, at.seed);
        let options = crate::distort::TransformOptions::of(&params);
        let map = crate::distort::transform_affine(at.bounds, &params, at.seed);
        let j = at.j;
        let keep = |k: usize| k > j || (k < j && !options.objects);
        let nodes = copy_room(leaf);
        let (made, moved) = transform_leaf(leaf, &path, map, copies, options, (room, &nodes), copied, Some((item.effects(), &keep)));
        if moved && copied {
            // Each copy's raster effects before the Transform effect follow that copy's map. The
            // Transform effects before it have already moved them, so each run between two of
            // them follows on its own.
            let fx = item.effects();
            let mut start = 0;
            for k in 0..=j {
                if k == j || fx.get(k).is_some_and(|f| f.id == "distort.transform") {
                    if start < k {
                        follow_copies(leaf, map, Some(start..k));
                    }
                    start = k + 1;
                }
            }
        } else if moved {
            follow_piece(leaf, was, at.from, e, at.seed);
        }
        if moved {
            at.took.set(true);
        }
        return Some(made);
    }
    let stroke = match &item {
        AppearanceItem::Stroke(s) => Some(s),
        AppearanceItem::Fill(_) => None,
    };
    // With an Offset Path on a group around it, the effect below unites the copies itself.
    let copied = !crate::raster::LaterGroups::offsets()
        && crate::offset::offsets(item.effects().get(at.j + 1..).unwrap_or_default())
        && crate::geometry_makes_copies(std::slice::from_ref(e));
    let outline = copied.then(|| crate::offset::to_copy(path.clone(), rule));
    let source = outline.as_ref().unwrap_or(&path);
    let ctx = GeomContext {
        stroke,
        rule,
        seed: at.seed,
        appearance: Some(appearance),
        item: Some(index),
        doc: at.doc,
        stage: Some(at.stage),
        ..Default::default()
    };
    let mut carry = crate::Carry::default();
    let out = charging_members(|| {
        let mut make = |path: &PathData| {
            Some(crate::geometry::apply_geometry_carrying_within(std::slice::from_ref(e), path, at.bounds, &ctx, room, Some(&mut carry)))
        };
        match at.places {
            Some(places) => places.apply(&e.id, source, make),
            None => make(source),
        }
    })?;
    let out = match copied {
        true if carry.skipped() => path,
        true => {
            let (m, _) = crate::distort::transform_map(at.bounds, &merged_params(&e.id, &e.params), at.seed);
            crate::offset::united(out, rule, (m, source.subpaths.len()))
        }
        false => out,
    };
    let made = Budget::of(&out);
    // The fill's or stroke's gradient follows the effect as the object's does.
    if carry.moves(&leaf.appearance) {
        carry.apply(&mut leaf.appearance);
    }
    set_geometry(leaf, out, rule);
    // A Transform effect left out (past the budget) leaves the path and its raster effects as they were.
    if !carry.skipped() {
        follow_piece(leaf, was, at.from, e, at.seed);
        at.took.set(true);
    }
    Some(made)
}

/// Does Transform effect `e`, at stage `j` of [`transform_piece`] ([`PieceStage`], with its `outer`) of a
/// fill or stroke whose effects are `fx`, make copies that each carry the raster effects listed before
/// it, following that copy's map ([`follow_copies`]), as the copies of the piece's first Transform
/// effect do ([`transform_item_leaf`])? It does when it makes copies with Transform Objects on, a visible
/// raster effect that follows a Transform effect ([`crate::raster::follows`]) is listed before it,
/// and no other Transform effect that makes copies holds those raster effects back: none before the
/// piece's effects, none listed before it after such a raster effect, and none after it. Without
/// Transform Patterns and Scale Strokes & Effects, every other visible effect before it must also be
/// a geometry effect or such a raster effect, and no visible raster effect may be listed after it,
/// as for [`copied_row_raster_at`].
fn copies_carry(fx: &[Effect], e: &Effect, (j, outer): (usize, usize)) -> bool {
    if !e.visible || e.id != "distort.transform" || outer > 0 {
        return false;
    }
    let params = merged_params(&e.id, &e.params);
    if !crate::distort::TransformOptions::of(&params).objects || crate::distort::transform_map(Rect::ZERO, &params, 0).1 == 0 {
        return false;
    }
    let before = fx.get(..j).unwrap_or_default();
    let after = fx.get(j + 1..).unwrap_or_default();
    if crate::raster::held_back(before) > 0
        || !before.iter().any(|f| f.visible && crate::raster::follows(&f.id))
        || after.iter().any(crate::raster::holds_back)
    {
        return false;
    }
    reaches_appearance(e)
        || (before.iter().all(|f| !f.visible || is_geometry(&f.id) || crate::raster::follows(&f.id))
            && !after.iter().any(|f| f.visible && crate::is_raster(&f.id)))
}

/// Are `a` and `b` paths or compound paths that differ only in their fills and strokes?
fn same_path(a: &Node, b: &Node) -> bool {
    let leaf = |n: &Node| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    if !leaf(a) || !leaf(b) {
        return false;
    }
    // Every field but the fills and strokes, compared in place; the geometry last.
    let Node { id, name, visible, locked, opacity, blend, isolate, knockout, knockout_shape, appearance, kind, bbox_angle, extras } = a;
    let Appearance { items: _, effects, contents_index } = &**appearance;
    *id == b.id
        && *name == b.name
        && *visible == b.visible
        && *locked == b.locked
        && *opacity == b.opacity
        && *blend == b.blend
        && *isolate == b.isolate
        && *knockout == b.knockout
        && *knockout_shape == b.knockout_shape
        && *bbox_angle == b.bbox_angle
        && *extras == b.extras
        && *effects == b.appearance.effects
        && *contents_index == b.appearance.contents_index
        && *kind == b.kind
}

/// The effects a Transform effect in a fill's or stroke's own list leaves as they were
/// ([`keep_listed`]): the list as it was before the Transform effect was applied, and which of its
/// indices keep their values. `None` for an object's own Transform effect.
type Kept<'a> = Option<(&'a [Effect], &'a dyn Fn(usize) -> bool)>;

/// Put back on the fills and strokes of each path under `p` the effect `kept`'s list holds at each
/// index it takes, in place of what a Transform effect in their own list scaled or moved with its
/// options ([`transform_leaf`]). The effects after the Transform effect apply to the art it made,
/// and with Transform Objects off the effects before it keep their values too. A piece's fills and
/// strokes share one list: a live-effect plug-in that paints what it returns gives each paint a copy
/// of the fill or stroke ([`vectorcraft_plugins::painted::items`]).
fn keep_listed(p: &mut Node, kept: Kept) {
    let Some((was, keep)) = kept else { return };
    for_each_leaf(p, &mut |leaf| {
        for item in &mut leaf.appearance.items {
            for (k, (e, old)) in item.effects_mut().iter_mut().zip(was).enumerate() {
                if keep(k) {
                    e.clone_from(old);
                }
            }
        }
    });
}

/// Make the raster effects of each of `leaf`'s fills and strokes from index `from` on follow
/// Transform effect `t` of the object `seed` names, listed after them, once `t` has moved the leaf
/// ([`crate::raster::follow_one`]). The fills and strokes are copies of one fill or stroke (those a
/// painted plug-in returns, [`vectorcraft_plugins::painted::items`]), with the same effects. `was`
/// holds those effects of the first one as they were before `t` was applied: each one that
/// follows takes the value [`crate::raster::followed`] gives it, in place of what Scale Strokes &
/// Effects made of it, and the others keep theirs.
fn follow_piece(leaf: &mut Node, was: &[Effect], from: usize, t: &Effect, seed: u64) {
    let mut follow = was.to_vec();
    if !crate::raster::follow_one(&mut follow, t, seed) {
        return;
    }
    for item in &mut leaf.appearance.items {
        for (k, (new, old)) in follow.iter().zip(was).enumerate() {
            if new != old
                && let Some(e) = item.effects_mut().get_mut(from + k)
            {
                *e = new.clone();
            }
        }
    }
}

/// Make the raster effects that follow a Transform effect ([`crate::raster::follows`]) on the fills
/// and strokes of each copy [`copy_leaf`] made of `leaf` with map `m` follow that copy's map: the
/// copy `k` places below the original takes the linear part of `m` `k` times
/// ([`crate::raster::follow_contents`]), and the original, on top, keeps its effects. `range`, when
/// given, is which of each fill's or stroke's effects follow; the others keep their values. A path
/// or compound path that [`copy_leaf`] left as it is has no copies.
fn follow_copies(leaf: &mut Node, m: Affine, range: Option<std::ops::Range<usize>>) {
    let step = m.with_translation(craft_geom::Vec2::ZERO);
    let seed = leaf.id.0;
    let NodeKind::Group { children, .. } = &mut leaf.kind else { return };
    let mut a = Affine::IDENTITY;
    for c in children.iter_mut().rev().skip(1) {
        a *= step;
        for item in &mut Arc::make_mut(c).appearance.items {
            let fx = item.effects_mut();
            let fx = match &range {
                Some(r) => fx.get_mut(r.clone()).unwrap_or_default(),
                None => fx.as_mut_slice(),
            };
            crate::raster::follow_contents(fx, a, Affine::IDENTITY, seed);
        }
    }
}

/// [`follow_copies`] for the copies that [`copy_art`] made with map `m` of `art`, the pieces of one path:
/// the raster effects in each copy follow that copy's map ([`follow_art`]), those of the pieces' fills and
/// strokes, those that a fill's or stroke's own copies share, and those in linked masks.
fn follow_whole_copies(art: &mut Node, m: Affine) {
    let step = m.with_translation(craft_geom::Vec2::ZERO);
    let Some(children) = art.children_mut() else { return };
    let mut a = Affine::IDENTITY;
    for c in children.iter_mut().rev().skip(1) {
        a *= step;
        follow_art(Arc::make_mut(c), a, None, Some(Affine::IDENTITY), 0);
    }
}

/// Move the raster effects from index `after` on of the fills and strokes of the paths under `p`,
/// a group of copies of one fill or stroke with the same effects, onto `p` itself, so they paint
/// once around all of the copies. The other effects stay where they are.
fn lift_later_raster(p: &mut Node, after: usize) {
    if p.children().is_none() {
        return;
    }
    let mut lifted: Option<Vec<Effect>> = None;
    for_each_leaf(p, &mut |l| {
        for item in &mut l.appearance.items {
            let fx = item.effects_mut();
            if fx.len() <= after {
                continue;
            }
            let (raster, other): (Vec<Effect>, Vec<Effect>) = fx.split_off(after).into_iter().partition(|e| crate::is_raster(&e.id));
            fx.extend(other);
            lifted.get_or_insert(raster);
        }
    });
    if let Some(raster) = lifted {
        p.appearance.effects.extend(raster);
    }
}

/// Is `n` a group of type's outlines ([`outline_text`])? A path with the mark is one of the copies in
/// such a group ([`mark_lone_letters`]).
fn is_type_outlines(n: &Node) -> bool {
    n.extras().type_outlines && matches!(n.kind, NodeKind::Group { .. })
}

/// Does a fill or stroke of `n`, or of an object under it outside the inline graphics, hold a gradient?
fn holds_gradient(n: &Node) -> bool {
    let ap = &n.appearance;
    ap.has_positioned_gradient()
        || ap.has_unplaced_gradient()
        || n.children().into_iter().flatten().any(|c| !is_inline_graphic(c) && holds_gradient(c))
}

/// `n` with the letters of each group of type's outlines that holds them in one path marked as type's
/// outlines too, when a gradient paints them: each copy that a Transform effect makes of the path then
/// has the mark, and its gradient follows that copy alone ([`each_letters`]). [`copy_art`] marks the
/// copies of letters in several paths. `None` when nothing takes a mark; art without one stays shared.
pub(crate) fn mark_lone_letters(n: &Node) -> Option<Node> {
    /// The marked copy of `n`, which is `inside` a group of type's outlines, outside its inline graphics.
    fn marked(n: &Node, inside: bool) -> Option<Node> {
        let of_type = !inside && is_type_outlines(n);
        let children = n.children().filter(|_| inside || matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }))?;
        let mut copy: Option<Node> = None;
        for (i, c) in children.iter().enumerate() {
            let new = if of_type && is_lone_letter(children, c) {
                let mut letters = Node::clone(c);
                let mut extras = letters.extras_mut();
                extras.type_outlines = true;
                extras.converted_type = n.extras().converted_type;
                drop(extras);
                Some(letters)
            } else {
                marked(c, (inside || of_type) && !c.extras().inline_art)
            };
            if let Some(new) = new
                && let Some(children) = copy.get_or_insert_with(|| n.clone()).children_mut()
            {
                children[i] = Arc::new(new);
            }
        }
        copy
    }
    /// Is `c` the one path among the letters of type's outlines `members`, painted with a gradient and
    /// without a mark?
    fn is_lone_letter(members: &[Arc<Node>], c: &Node) -> bool {
        matches!(c.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
            && !c.extras().type_outlines
            && members.iter().filter(|m| !is_inline_graphic(m)).take(2).count() == 1
            && holds_gradient(c)
    }
    marked(n, false)
}

/// Does `n` hold type copies? It must have at least one gradient-bearing child, and each
/// must be marked ([`copy_art`], [`mark_lone_letters`]) or hold type copies. Skip inline graphics.
fn holds_type_copies(n: &Node) -> bool {
    let mut painted = n.children().into_iter().flatten().filter(|c| !is_inline_graphic(c) && holds_gradient(c)).peekable();
    painted.peek().is_some() && painted.all(|c| c.extras().type_outlines || holds_type_copies(c))
}

/// Run `f` on `n` if its gradients follow the whole group's bounds. If it [`holds_type_copies`],
/// visit each child in order instead. Skip inline graphics.
fn each_letters<'a>(n: &'a Node, f: &mut dyn FnMut(&'a Node)) {
    if holds_type_copies(n) {
        for c in n.children().into_iter().flatten().filter(|c| !is_inline_graphic(c)) {
            each_letters(c, f);
        }
    } else {
        f(n);
    }
}

/// [`each_letters`] to change the art.
fn each_letters_mut(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    if holds_type_copies(n) {
        for c in n.children_mut().into_iter().flatten().filter(|c| !is_inline_graphic(c)) {
            each_letters_mut(Arc::make_mut(c), f);
        }
    } else {
        f(n);
    }
}

/// The bounds of the letters in each group of type's outlines under `n` ([`outline_text`]), `n`
/// included, in order, those of each copy of the type on their own ([`each_letters`]): the bounds
/// without the inline graphics when it has some ([`letter_bounds`]). A group inside one of them is
/// part of it, except in the art of an inline graphic.
fn type_outline_bounds(n: &Node, out: &mut Vec<Option<Rect>>) {
    if is_type_outlines(n) {
        each_letters(n, &mut |letters| out.push(letter_bounds(letters, Node::geometric_bounds).or_else(|| letters.geometric_bounds())));
        each_inline(n, &mut |inline| type_outline_bounds(inline, out));
    } else if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &n.kind {
        for c in children {
            type_outline_bounds(c, out);
        }
    }
}

/// Move and scale the placed gradients of each group of type's outlines under `n`, or of each copy of
/// the type in it, from its bounds in `before` ([`type_outline_bounds`] before its paths changed) to
/// its bounds now. Those in the art of its inline graphics stay.
fn rebase_type_outlines(n: &mut Node, before: &mut std::vec::IntoIter<Option<Rect>>) {
    if !is_type_outlines(n) {
        if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
            for c in children.iter_mut() {
                rebase_type_outlines(Arc::make_mut(c), before);
            }
        }
        return;
    }
    each_letters_mut(n, &mut |letters| {
        if let Some(Some(from)) = before.next()
            && let Some(to) = letter_bounds(letters, Node::geometric_bounds).or_else(|| letters.geometric_bounds())
            && from != to
        {
            for_each_letter(letters, &mut |leaf| {
                if leaf.appearance.has_positioned_gradient() {
                    follow_boxes(&mut leaf.appearance, from, to);
                }
            });
        }
    });
    each_inline_mut(n, &mut |inline| rebase_type_outlines(inline, before));
}

/// Run `f` on every path and compound path under `n` (guides skipped), skipping inline graphic
/// groups and symbol instance placeholders among its members.
fn for_each_letter(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    match &mut n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => f(n),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children.iter_mut().filter(|c| !is_inline_graphic(c)) {
                for_each_letter(Arc::make_mut(c), f);
            }
        }
        _ => {}
    }
}

/// The geometric bounds of each path under `n` that [`for_each_leaf`] visits, outside the letters
/// of groups of type's outlines (those follow the letters' bounds, [`rebase_type_outlines`]).
fn leaf_bounds(n: &Node, out: &mut Vec<Option<Rect>>) {
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => out.push(n.geometric_bounds()),
        _ if n.extras().type_outlines => each_inline(n, &mut |inline| leaf_bounds(inline, out)),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children {
                leaf_bounds(c, out);
            }
        }
        _ => {}
    }
}

/// A group inside the art whose own fills and strokes [`carry_groups`] moves (groups of type's
/// outlines follow the outlines' bounds, [`rebase_type_outlines`]).
fn is_member_group(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !n.extras().type_outlines
}

/// A group below the art that [`is_member_group`] takes and whose own fills or strokes hold a
/// gradient: the child indices that lead to it from the art, its geometric bounds, and
/// whether a path below it that its bounds measure kept its shape.
type GroupMark = (Vec<usize>, Option<Rect>, bool);

/// The geometric bounds of `n` ([`clip_bounds`]) and whether an object below it that those bounds
/// measure kept its shape ([`vectorcraft_doc::NodeExtras::kept_shape`]), measured in one walk. Each
/// group below `n` that [`GroupMark`] describes goes into `out`; all those in an object left as it was
/// count as kept. A symbol instance is measured by its art in `doc`, and an image that `images` lists
/// by the pieces it will be cut into ([`WarpedImages::image_bounds`]).
fn group_marks(doc: Option<&Document>, n: &Node, images: Option<&WarpedImages>, out: &mut Vec<GroupMark>) -> (Option<Rect>, bool) {
    let symbols = doc.and_then(|doc| doc.symbol_boxes_for(n));
    group_marks_at(n, &mut vec![], (symbols.as_deref(), images), out)
}

/// What [`group_marks_at`] measures the symbol instances and the bent images in the art by.
type MarkedBy<'a, 'd> = (Option<&'a SymbolBoxes<'d>>, Option<&'a WarpedImages>);

/// [`group_marks`] of `n`, an object that `at` leads to from the art, measured by `by`.
fn group_marks_at(n: &Node, at: &mut Vec<usize>, by: MarkedBy, out: &mut Vec<GroupMark>) -> (Option<Rect>, bool) {
    let first = out.len();
    let (bounds, held) = group_marks_within(n, at, by, out);
    if n.extras().kept_shape {
        for (_, _, held) in &mut out[first..] {
            *held = true;
        }
    }
    (bounds, held || n.extras().kept_shape)
}

/// [`group_marks_at`] without the mark of `n` itself.
fn group_marks_within(n: &Node, at: &mut Vec<usize>, by: MarkedBy, out: &mut Vec<GroupMark>) -> (Option<Rect>, bool) {
    let (symbols, images) = by;
    let measured = || symbols.map_or_else(|| n.geometric_bounds(), |symbols| n.geometric_bounds_with(symbols));
    match &n.kind {
        NodeKind::Image(_) => (images.map_or_else(|| n.geometric_bounds(), |w| w.image_bounds(n)), false),
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } if !n.extras().type_outlines => {
            let layer = matches!(n.kind, NodeKind::Layer { .. });
            // A clip group whose clipping type's strokes paint around it is measured as that clip
            // group: the strokes outside the clip do not widen it ([`clip_bounds`]).
            let inner = painted_clip_inner(n);
            let stored = n.clip_paint_bounds();
            let clip_index = inner
                .and_then(|inner| children.iter().position(|c| std::ptr::eq(&**c, inner)))
                .or_else(|| clip.then(|| vectorcraft_doc::clipping_path_in(children)).flatten());
            let skip = children.len().saturating_sub(n.editing_children().len());
            let (mut bounds, mut held) = (None, false);
            for (i, c) in children.iter().enumerate() {
                at.push(i);
                let (b, h) = group_marks_at(c, at, by, out);
                if is_member_group(c) && (c.appearance.has_positioned_gradient() || c.appearance.has_unplaced_gradient()) {
                    out.push((at.clone(), b, h));
                }
                at.pop();
                // Only members measured in the bounds hold the group's gradients in place.
                let counts = if let Some(index) = clip_index {
                    i == index
                } else {
                    i >= skip && (c.visible || !layer) && stored.is_none_or(|bounds| !bounds.excludes_node(c))
                };
                if counts {
                    bounds = craft_geom::union_opt(bounds, b);
                    held |= h;
                }
            }
            (bounds, held)
        }
        // Type's outlines: measured as a whole, with each outline that kept its shape counted.
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            inline_marks(n, at, by, out);
            (measured(), holds_kept(n))
        }
        _ => (measured(), false),
    }
}

/// [`group_marks_at`] of the groups in the art of each inline graphic in `n`, type's outlines.
fn inline_marks(n: &Node, at: &mut Vec<usize>, by: MarkedBy, out: &mut Vec<GroupMark>) {
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        at.push(i);
        if c.extras().inline_art {
            group_marks_at(c, at, by, out);
        } else {
            inline_marks(c, at, by, out);
        }
        at.pop();
    }
}

/// Move the placed gradients of the own fills and strokes of each group in `after` (the groups of
/// `before`, measured again once the paths changed) by what `carry` gives for its bounds before
/// and after. A group with a path below it that kept its shape keeps them in place.
fn carry_groups(art: &mut Node, before: Vec<GroupMark>, after: Vec<GroupMark>, carry: &dyn Fn(Option<Rect>, Option<Rect>) -> crate::Carry) {
    for ((at, from, _), (at_after, to, held)) in before.into_iter().zip(after) {
        if held || at != at_after {
            continue;
        }
        let k = carry(from, to);
        if k.is_empty() {
            continue;
        }
        if let Some(n) = node_at(art, &at)
            && is_member_group(n)
            && k.moves(&n.appearance)
        {
            k.apply(&mut n.appearance);
        }
    }
}

/// The node below `n` that the child indices `at` lead to.
fn node_at<'a>(n: &'a mut Node, at: &[usize]) -> Option<&'a mut Node> {
    let Some((first, rest)) = at.split_first() else { return Some(n) };
    let c = n.children_mut()?.get_mut(*first)?;
    node_at(Arc::make_mut(c), rest)
}

/// Move and scale the placed gradients of each path under `n` that [`leaf_bounds`] lists from its
/// bounds in `before` (before its geometry changed) to its bounds now.
fn rebase_leaves(n: &mut Node, before: &mut std::vec::IntoIter<Option<Rect>>) {
    if matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
        if let Some(Some(from)) = before.next()
            && let Some(to) = n.geometric_bounds()
            && from != to
            && n.appearance.has_positioned_gradient()
        {
            follow_boxes(&mut n.appearance, from, to);
        }
        return;
    }
    if n.extras().type_outlines {
        return each_inline_mut(n, &mut |inline| rebase_leaves(inline, before));
    }
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &mut n.kind {
        for c in children.iter_mut() {
            if matches!(c.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. }) {
                rebase_leaves(Arc::make_mut(c), before);
            }
        }
    }
}

/// Map the placed gradients of `ap` from box `from` to box `to` through the map that takes one box
/// onto the other (strokes: their stroke-inflated boxes). The start and end go where
/// [`Appearance::rebase_gradients`] puts them, and a radial's ellipse and a linear's isolines are
/// mapped with them.
pub(crate) fn follow_boxes(ap: &mut Appearance, from: Rect, to: Rect) {
    for i in &mut ap.items {
        let (paint, source, map) = match i {
            AppearanceItem::Fill(f) => (&mut f.paint, &mut f.plate_source, box_map(from, to)),
            AppearanceItem::Stroke(s) => {
                let m = box_map(s.paint_bounds(from), s.paint_bounds(to));
                (&mut s.paint, &mut s.plate_source, m)
            }
        };
        for paint in std::iter::once(paint).chain(source.as_deref_mut()) {
            if let vectorcraft_doc::color::Paint::Gradient(g) = paint {
                g.transform(map);
            }
        }
    }
}

/// The map that takes box `from` onto box `to` along each axis (along an axis `from` has no extent
/// on, a move from its center to `to`'s).
pub(crate) fn box_map(from: Rect, to: Rect) -> craft_geom::Affine {
    let axis = |a0: f64, a1: f64, b0: f64, b1: f64| {
        if (a1 - a0).abs() > 1e-12 {
            let s = (b1 - b0) / (a1 - a0);
            (s, b0 - a0 * s)
        } else {
            (1.0, (b0 + b1 - a0 - a1) / 2.0)
        }
    };
    let (sx, tx) = axis(from.x0, from.x1, to.x0, to.x1);
    let (sy, ty) = axis(from.y0, from.y1, to.y0, to.y1);
    craft_geom::Affine::new([sx, 0.0, 0.0, sy, tx, ty])
}

/// Apply the Transform effect's map `m` to every image and symbol instance under `n`, as
/// [`for_each_leaf`] does to paths: the map goes into the object's placement, and `copies` more
/// follow, each mapped once more than the last. Without copies the object itself takes the map,
/// as a path does. The art of each one's linked opacity mask takes the map with `scaling`, as a
/// path's mask does. The images in an object copied whole ([`is_whole_object`]) take nothing with
/// copies: [`copy_object`] mapped them. The copies keep to `room` ([`copy_room`]). Returns how many
/// objects could not be moved, as [`copy_placed`] does.
fn transform_placed(n: &mut Node, m: Affine, copies: usize, scaling: vectorcraft_doc::Scaling, room: &Cell<isize>) -> usize {
    copy_placed(n, m, copies, scaling, room)
}

/// [`transform_placed`] whose copies make at most `max` nodes of the art, the originals and the
/// groups that hold the copies included: each copy adds the object once more, and a Transform after
/// this one copies the lot again, so copies stop where the result would pass `max` (#2042).
#[cfg(test)]
pub(crate) fn transform_placed_within(n: &mut Node, m: Affine, copies: usize, max: usize) {
    let room = Cell::new(room_for(max) - room_for(n.count_with_masks()));
    transform_placed(n, m, copies, vectorcraft_doc::Scaling::default(), &room);
}

/// Rows and columns of the pieces a Warp effect cuts an image into (VectorCraft's own number).
pub(crate) const WARP_IMAGE_CELLS: usize = 10;

/// The room, in objects, that a piece of a warped image needs when an envelope cuts it again: 3 × 3
/// of the envelope's cells, of two triangles of three objects each, since the envelope makes at most
/// 16 rows and columns of an image and a piece is half of one of its 10 × 10 cells. A piece only a
/// fraction of a point high can reach into more, as its overlap covers more of them. The cells are
/// spent when they are made, and again in the finished art with the piece's clip group, its
/// clipping path and the group of the cells.
pub(crate) const BENT_PIECE_OBJECTS: usize = 2 * (3 * 3 * 6) + 3;

/// A Warp effect's point map, shared by the images it bends.
pub(crate) type WarpMap = Rc<dyn Fn(Point) -> Point>;

/// One image a Warp effect bent: the image's own key, and each warp it took with the placement
/// the image had when it took it, in order.
type WarpedImage = (String, Vec<(WarpMap, Affine)>);

/// The images Warp effects bend while [`reshape_leaves_apart`] runs the effects. Each such image's
/// key is replaced by a key of this table ([`WarpedImages::add`]), which a copy a later Transform
/// effect makes keeps. The images are cut into pieces once, after the last effect
/// ([`cut_warped_images`]): the effects after a Warp reshape the image's frame, not each piece,
/// and a later Warp or Transform moves the one set of pieces.
pub(crate) struct WarpedImages {
    /// What this table's keys start with: no image key in the art starts with it
    /// ([`WarpedImages::reserve`]).
    prefix: String,
    /// The prefix was checked against the art's image keys.
    reserved: bool,
    images: Vec<WarpedImage>,
}

impl WarpedImages {
    pub(crate) fn new() -> Self {
        static TABLES: AtomicUsize = AtomicUsize::new(0);
        Self { prefix: format!("\0warp{}:", TABLES.fetch_add(1, Ordering::Relaxed)), reserved: false, images: vec![] }
    }

    /// Before the first image of `art` is marked: lengthen the prefix until no image key in `art`
    /// starts with it, so no key from the document is read as one of this table's.
    pub(crate) fn reserve(&mut self, art: &Node) {
        if self.reserved {
            return;
        }
        self.reserved = true;
        let mut keys = vec![];
        art.walk(&mut |c| {
            if let NodeKind::Image(im) = &c.kind {
                keys.push(im.key.clone());
            }
        });
        while keys.iter().any(|k| k.starts_with(self.prefix.as_str())) {
            self.prefix.push(':');
        }
    }

    /// What this table's keys start with.
    #[cfg(test)]
    pub(crate) fn prefix(&self) -> &str {
        &self.prefix
    }

    /// The image that `key`, a key of this table, stands for.
    fn get(&self, key: &str) -> Option<&WarpedImage> {
        self.images.get(key.strip_prefix(self.prefix.as_str())?.parse::<usize>().ok()?)
    }

    /// Have the limits of the evaluation running here room for the pieces of the images under `n` that
    /// this table lists, and for what the envelope around them makes of the pieces ([`Bending`])?
    fn fits_bend(&self, n: &Node) -> bool {
        let objects = self.pieces(n);
        // Each piece is three objects, and the envelope cuts it again.
        vectorcraft_doc::live::fits_placement_work(objects)
            && vectorcraft_doc::live::fits_generation((objects / 3).saturating_mul(BENT_PIECE_OBJECTS))
    }

    /// Record that the image with key `key`, placed by `xf`, takes warp `f`; returns the image's
    /// new key.
    fn add(&mut self, key: &str, xf: Affine, f: &WarpMap) -> String {
        let (own, mut warps) = self.get(key).cloned().unwrap_or_else(|| (key.to_string(), vec![]));
        warps.push((f.clone(), xf));
        self.images.push((own, warps));
        format!("{}{}", self.prefix, self.images.len() - 1)
    }

    /// Does the art `n` have room, within `max` nodes, for the pieces of every image under it that
    /// this table lists?
    fn fits(&self, n: &Node, max: usize) -> bool {
        (!Bending::on() || self.fits_bend(n)) && self.pieces(n) <= max.saturating_sub(n.count())
    }

    /// Can `art` be measured by the pieces of the images under it that this table lists: does it have
    /// room for them, as a limit on the work does ([`vectorcraft_doc::live::has_work_room`])?
    fn measures(&self, art: &Node) -> bool {
        !self.images.is_empty() && self.fits(art, crate::distort::max_copy_objects()) && vectorcraft_doc::live::has_work_room(self.pieces(art))
    }

    /// Before an effect takes `art`: a limit on the work without room to measure the images under it
    /// bent ([`Self::measures`]) refuses it. The effect would be placed by the bounds of the images
    /// unbent, also when it leaves an image without pieces ([`image_cut`]).
    fn refuse_unmeasured(&self, art: &Node) {
        if !self.images.is_empty() && self.fits(art, crate::distort::max_copy_objects()) {
            let pieces = self.pieces(art);
            if !vectorcraft_doc::live::has_work_room(pieces) {
                vectorcraft_doc::live::reserve_copy_work(pieces);
            }
        }
    }

    /// How many objects the pieces of the images under `n` that this table lists are. An image that
    /// is not cut ([`image_cut`]) has none.
    fn pieces(&self, n: &Node) -> usize {
        let mut count = 0usize;
        n.walk(&mut |c| {
            if let NodeKind::Image(im) = &c.kind
                && self.get(&im.key).is_some_and(|(_, warps)| image_cut(c, im.xf, warps).is_some())
            {
                count += 1;
            }
        });
        vectorcraft_doc::live::mesh_warp_cost(WARP_IMAGE_CELLS).saturating_mul(count)
    }

    /// The geometric bounds of `art` as it draws after the effects so far: each image this table
    /// lists measured by the pieces the warps and moves it took would cut it into, when the art
    /// has room for them ([`cut_warped_images`]). The strokes of clipping type outside its clip
    /// are left out, and its symbol instances measured by their art in `doc` ([`clip_bounds`]).
    pub(crate) fn bounds(&self, doc: Option<&Document>, art: &Node) -> Option<Rect> {
        self.measured(art, |art| clip_bounds(doc, art))
    }

    /// The reference box of an effect on `art`: its [`Self::bounds`], or without any those of the members
    /// that do not overlap in the groups it clips by ([`apart_overlap_bounds`]).
    fn reference_bounds(&self, doc: Option<&Document>, art: &Node) -> Option<Rect> {
        self.measured(art, |art| clip_bounds(doc, art).or_else(|| apart_overlap_bounds(art)))
    }

    /// What `measure` gives for `art` with the images this table lists as their pieces, when the art has
    /// room for them.
    fn measured(&self, art: &Node, measure: impl FnOnce(&Node) -> Option<Rect>) -> Option<Rect> {
        if !self.measures(art) {
            return measure(art);
        }
        // The pieces the images would be cut into now: each group of pieces is shown or hidden as
        // its image is, and hidden objects are left out of a layer's bounds.
        let mut probe = art.clone();
        restore_warped_images(&mut probe, self, true);
        measure(&probe)
    }

    /// The geometric bounds of image `n`: when this table lists it, measured by the pieces the
    /// warps and moves it took would cut it into.
    fn image_bounds(&self, n: &Node) -> Option<Rect> {
        let NodeKind::Image(im) = &n.kind else { return n.geometric_bounds() };
        if self.get(&im.key).is_none() {
            return n.geometric_bounds();
        }
        let mut probe = Node::group(n.id, vec![Arc::new(n.clone())]);
        restore_warped_images(&mut probe, self, true);
        probe.geometric_bounds()
    }

    /// This table when the art `art` has room for the pieces of the images it lists, so that a
    /// measure of the art takes them bent ([`WarpedImages::bounds`]); `None` otherwise.
    fn when_cut(&self, art: &Node) -> Option<&Self> {
        self.measures(art).then_some(self)
    }
}

/// Record in `warped` that each image under `n` takes warp `f`, walking the groups and layers
/// [`for_each_leaf`] walks and counting the paths it passes in `at`. `kept` holds the places of
/// the paths that kept their shape (past the budget), in the order [`for_each_leaf`] visits the
/// paths of the art: an image in a clip group whose clipping art holds one (`held`) does not take
/// the warp. The pieces that the own Warp of an image in the art cut it into ([`is_drawn_piece`]) are
/// not cut again: `f` moves them ([`vectorcraft_doc::live::move_warp_piece`]), and their triangles
/// are not among the paths counted.
pub(crate) fn mark_warped_images(n: &mut Node, f: &WarpMap, kept: &HashSet<usize>, held: bool, at: &mut usize, warped: &mut WarpedImages) {
    mark_warped_within(n, f, kept, (held, false), at, warped);
}

/// [`mark_warped_images`], with whether `n` is in the art of an object's own effects (`drawn`).
fn mark_warped_within(n: &mut Node, f: &WarpMap, kept: &HashSet<usize>, (held, drawn): (bool, bool), at: &mut usize, warped: &mut WarpedImages) {
    let drawn = drawn || n.extras().drawn_object;
    let (NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. }) = &mut n.kind else { return };
    let mut held = held;
    // A clip group's clipping path is its clipping art: when a path in it kept its shape, it and
    // the members it clips keep theirs. Its paths are counted after those of the members below it.
    if *clip
        && let Some(k) = vectorcraft_doc::clipping_path_in(children)
        && let Some(path) = children.get(k)
    {
        let start = *at + children.iter().take(k).map(|c| leaf_count(c)).sum::<usize>();
        held |= (start..start + leaf_count(path)).any(|p| kept.contains(&p));
    }
    for c in children.iter_mut() {
        match &c.kind {
            NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => *at += 1,
            NodeKind::Group { .. } if drawn && is_drawn_piece(c) => {
                if !held {
                    vectorcraft_doc::live::move_warp_piece(Arc::make_mut(c), &**f);
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } => mark_warped_within(Arc::make_mut(c), f, kept, (held, drawn), at, warped),
            NodeKind::Image(_) if !held => {
                if let NodeKind::Image(im) = &mut Arc::make_mut(c).kind {
                    im.key = warped.add(&im.key, im.xf, f);
                }
            }
            _ => {}
        }
    }
}

/// Give each image under `n` that `warped` lists its own key back, and cut it into the pieces of
/// a raster mesh warp ([`vectorcraft_doc::live::mesh_warp_image`], each piece drawn as the image
/// is, smoothed or not) through the warps it took and the moves between and after them
/// ([`warped_map`]). The art keeps to [`crate::distort::MAX_COPY_OBJECTS`] nodes: when the pieces
/// would pass it, no image is cut and `false` is returned. A limit on the work takes the pieces before
/// they are made, and no image is cut when it refuses them
/// ([`vectorcraft_doc::live::reserve_copy_work`]). An image that a placement without an inverse keeps
/// from being cut ([`image_cut`]) stays whole and takes no room.
fn cut_warped_images(n: &mut Node, warped: &WarpedImages) -> bool {
    cut_warped_images_within(n, warped, crate::distort::max_copy_objects())
}

/// [`cut_warped_images`] with the art keeping to `max` nodes.
pub(crate) fn cut_warped_images_within(n: &mut Node, warped: &WarpedImages, max: usize) -> bool {
    if warped.images.is_empty() {
        return true;
    }
    let cut = warped.fits(n, max) && vectorcraft_doc::live::reserve_copy_work(warped.pieces(n));
    restore_warped_images(n, warped, cut);
    cut
}

#[cfg(test)]
std::thread_local! {
    /// The images [`restore_warped_images`] has cut into pieces on this thread.
    pub(crate) static IMAGES_CUT: Cell<usize> = const { Cell::new(0) };
}

/// The walk of [`cut_warped_images`]: each listed image gets its key back, and with `cut` is cut
/// into pieces.
fn restore_warped_images(n: &mut Node, warped: &WarpedImages, cut: bool) {
    let Some(children) = n.children_mut() else { return };
    for c in children.iter_mut() {
        let NodeKind::Image(im) = &c.kind else {
            if c.children().is_some() {
                restore_warped_images(Arc::make_mut(c), warped, cut);
            }
            continue;
        };
        let Some((key, warps)) = warped.get(&im.key) else { continue };
        let mut image = (**c).clone();
        let NodeKind::Image(own) = &mut image.kind else { continue };
        own.key = key.clone();
        *c = Arc::new(match cut.then(|| image_cut(c, im.xf, warps)).flatten() {
            Some(ImageCut { at, map, back }) => {
                // The pieces start from the image as it was placed when it took its first warp.
                let first = ImageObject { xf: at, ..(**own).clone() };
                // A distorted image's corners go back to where they stood at its first warp, as
                // its placement does: the moves since then are in `map`.
                if let Some(back) = back
                    && let Some(q) = image.extras_if_any().and_then(|e| e.image_quad.as_mut())
                {
                    for p in q.iter_mut() {
                        *p = back * *p;
                    }
                }
                let pixelated = image.extras().pixelated;
                #[cfg(test)]
                IMAGES_CUT.with(|n| n.set(n.get() + 1));
                vectorcraft_doc::live::mesh_warp_image(&image, &first, &*map, WARP_IMAGE_CELLS, pixelated, false)
            }
            None => image,
        });
    }
}

/// How an image that Warp effects bent is cut into pieces.
struct ImageCut {
    /// The placement the image had when it took its first warp.
    at: Affine,
    /// The map from there through its warps and the moves between and after them ([`warped_map`]).
    map: Box<dyn Fn(Point) -> Point>,
    /// What takes its placement now back to `at`. `None` when that placement has no inverse.
    back: Option<Affine>,
}

/// How image `n`, placed by `placed`, is cut for the `warps` it took. `None` when it is not cut: a
/// placement it had at a warp has no inverse, or it is distorted and `placed` has no inverse to take
/// its corners back.
fn image_cut(n: &Node, placed: Affine, warps: &[(WarpMap, Affine)]) -> Option<ImageCut> {
    let at = warps.first()?.1;
    let map = warped_map(warps, placed)?;
    let det = placed.determinant();
    let back = (det.is_finite() && det != 0.0).then(|| at * placed.inverse()).filter(Affine::is_finite);
    (back.is_some() || n.extras().image_quad.is_none()).then_some(ImageCut { at, map, back })
}

/// The map that takes a point of an image placed by the first of `warps`' placements to where the
/// warps and the moves between them take it, for an image now placed by `placed`: each warp in
/// turn, then the move from the placement the image had when it took that warp to the one it had
/// at the next, or to `placed` after the last. `None` when a placement has no inverse.
fn warped_map(warps: &[(WarpMap, Affine)], placed: Affine) -> Option<Box<dyn Fn(Point) -> Point>> {
    let mut steps: Vec<(WarpMap, Affine)> = Vec::with_capacity(warps.len());
    for (i, (f, at)) in warps.iter().enumerate() {
        let det = at.determinant();
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let next = warps.get(i + 1).map_or(placed, |(_, at)| *at);
        let m = next * at.inverse();
        if !m.is_finite() {
            return None;
        }
        steps.push((f.clone(), m));
    }
    Some(Box::new(move |p| steps.iter().fold(p, |q, (f, m)| *m * f(q))))
}

/// How many paths [`for_each_leaf`] visits in `n`.
fn leaf_count(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => 1,
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().map(|c| leaf_count(c)).sum(),
        _ => 0,
    }
}

/// An object that a Transform effect places through its transform rather than reshapes: an image
/// (pixel space to document) or a symbol instance (the symbol's art to document).
fn is_placed(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_) | NodeKind::SymbolInstance { .. })
}

/// The walk of [`transform_placed`]: the map and its copies go to each image and symbol instance in
/// document order, an instance in perspective with its plane ([`Node::transform_projection`]). Each
/// copy takes its nodes, the art of its masks counted, from `room` (what the art can still grow by),
/// and the group that holds them one more, until one does not fit. As with a
/// path, the copies stop before one reaches past [`crate::distort::within_reach`], and the art of
/// the masks of the object and its copies is without the subpaths that have no anchors
/// ([`without_empty_subpaths`]). An object that `room` holds no copy of stays as it is. Each move and
/// each copy counts its steps of 3D geometry first ([`placing_work`]), and none is made past those left.
/// An object that is to be moved without copies, and whose move is refused, is marked as left as it
/// was ([`holds_kept`]). Returns how many are.
fn copy_placed(n: &mut Node, m: Affine, copies: usize, scaling: vectorcraft_doc::Scaling, room: &Cell<isize>) -> usize {
    let mut stayed = 0;
    let Some(children) = n.children_mut() else { return stayed };
    for c in children.iter_mut().filter(|c| copies == 0 || !is_whole_object(c)) {
        if !is_placed(c) {
            stayed += copy_placed(Arc::make_mut(c), m, copies, scaling, room);
            continue;
        }
        let mut src = (**c).clone();
        let freed = if copies > 0 {
            // The group that holds the copies has the attributes.
            drop_attributes(&mut src);
            without_empty_subpaths(&mut src)
        } else {
            0
        };
        let one = src.count_with_masks();
        // The first copy comes with the group that holds the copies.
        if copies > 0 && room_for(one) >= room.get() + room_for(freed) {
            continue;
        }
        let reserved = vectorcraft_doc::live::reserve_placement_work(|| one.saturating_add(usize::from(copies > 0)));
        let steps = placing_work(&src);
        if copies == 0 && !(reserved && spend_geometry_work(steps)) {
            Arc::make_mut(c).extras_mut().kept_shape = true;
            stayed += 1;
            continue;
        }
        // Once refused, nothing more is reserved.
        if !reserved {
            return stayed;
        }
        let placed = |xf: Affine| {
            let mut one = src.clone();
            // Gradients fitted to it are fixed to their fit first when a refit would not match.
            if crate::geometry::fixes_fit(xf) {
                one.pin_gradients();
            }
            match &mut one.kind {
                NodeKind::Image(im) => im.xf = xf * im.xf,
                NodeKind::SymbolInstance { xf: at, .. } => *at = xf * *at,
                _ => {}
            }
            // The plane of an instance in perspective moves with it, as under Object › Transform.
            if xf != Affine::IDENTITY {
                one.transform_projection(xf);
            }
            // A distorted image's corners move with it.
            if let Some(q) = one.extras_if_any().and_then(|e| e.image_quad.as_mut()) {
                for p in q.iter_mut() {
                    *p = xf * *p;
                }
            }
            // The placed gradients of its own fills and strokes move with it, as a path's do.
            if xf != Affine::IDENTITY && one.appearance.has_positioned_gradient() {
                one.appearance.transform_gradients(xf);
            }
            one
        };
        // So does the art of its linked opacity mask, which no bounds take in.
        let with_mask = |mut one: Node, xf: Affine| {
            if xf != Affine::IDENTITY
                && let Some(m) = one.extras_if_any().and_then(|x| x.mask.as_mut()).filter(|m| m.linked)
            {
                #[cfg(test)]
                crate::distort::MASKS_MOVED.with(|n| n.set(n.get() + 1));
                Arc::make_mut(&mut m.art).transform(xf, scaling);
            }
            one
        };
        if copies == 0 {
            *c = Arc::new(with_mask(placed(m), m));
            continue;
        }
        // The copies become nodes of their own, under a group with the object's id, name and place
        // in the art (as the runs an outlined text gets).
        let mut placements: Vec<Arc<Node>> = vec![Arc::new(src.clone())];
        // The art of its opacity mask is copied with it.
        let held = vectorcraft_doc::live::drawn_anchors(&src, &HashSet::new());
        let mut xf = Affine::IDENTITY;
        room.set(room.get() + room_for(freed) - 1);
        let mut taken = vectorcraft_doc::live::EffectCopies::default();
        for _ in 0..copies.min(usize::try_from(room.get()).unwrap_or(0) / one.max(1)) {
            if vectorcraft_doc::live::copies_left_out() || !vectorcraft_doc::live::reserve_placement_work(|| one) || !spend_geometry_work(steps) {
                break;
            }
            xf *= m;
            #[cfg(test)]
            crate::distort::COPIES_MADE.with(|n| n.set(n.get() + 1));
            let copy = placed(xf);
            if !copy.geometric_bounds().is_some_and(crate::distort::within_reach) || !taken.take(held) {
                break;
            }
            // Only a copy that there is room for gets the art of its mask.
            placements.push(Arc::new(with_mask(copy, xf)));
        }
        room.set(room.get() - room_for((placements.len() - 1) * one));
        // The object stays on top of its copies, as a path does.
        placements.reverse();
        let mut g = Node::group(src.id, placements);
        g.name = src.name.clone();
        *c = Arc::new(with_attributes(g, c));
    }
    stayed
}

/// How many images and symbol instances `n` holds below itself.
fn placed_count(n: &Node) -> usize {
    placed_outside(n, false)
}

/// [`placed_count`] that, with `objects`, leaves out those in the objects copied whole
/// ([`is_whole_object`]).
fn placed_outside(n: &Node, objects: bool) -> usize {
    let members = n.children().into_iter().flatten().filter(|c| !(objects && is_whole_object(c)));
    members.map(|c| usize::from(is_placed(c)) + placed_outside(c, objects)).sum()
}

/// `n` with type anywhere inside it outlined and live objects evaluated, those inside it with
/// their own effects ([`evaluated`]), so geometry effects on it reach every member.
pub(crate) fn outlined_members(doc: Option<&Document>, n: &Node) -> Node {
    outlined_members_with(doc, doc, n, &outline_text, &SymbolNodes::default())
}

/// [`outlined_members`] with the geometry effects of the live objects in `n` still to apply
/// ([`KeptLiveEffects`]).
pub(crate) fn outlined_members_keeping_effects(doc: Option<&Document>, n: &Node) -> Node {
    let _kept = KeptLiveEffects::set(true);
    outlined_members(doc, n)
}

/// [`outlined_members`] with live objects and symbol instances given as art through `outline`
/// ([`evaluated_with`]), with the symbols of the art from `symbols` and the swatches and patterns
/// of painted pieces looked up in `paint_doc`.
pub(crate) fn outlined_members_with(
    symbols: Option<&Document>,
    paint_doc: Option<&Document>,
    n: &Node,
    outline: OutlineHook,
    nodes: &SymbolNodes,
) -> Node {
    let mut art = evaluated_with(symbols, paint_doc, n, outline, nodes);
    let keep_marked_frames = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
    outline_nested_text_in(paint_doc, &mut art, false, keep_marked_frames);
    art
}

/// Run `f` on every path and compound path under `n` (guides skipped). What `f` makes of a clipping
/// path in its place (a group of its copies or of the pieces a live effect paints, a compound
/// path) stays the clipping path: it keeps the mark ([`Node::is_clipping_path`]).
pub(crate) fn for_each_leaf(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    match &mut n.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } => {
            let marked = n.is_clipping_path();
            f(n);
            if marked && !n.is_clipping_path() {
                n.set_clipping_path(true);
            }
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children.iter_mut() {
                for_each_leaf(Arc::make_mut(c), f);
            }
        }
        _ => {}
    }
}

/// What the paths under `n` that [`for_each_leaf`] visits cost together, as [`leaf_geometry`]
/// gives them.
pub(crate) fn art_cost(n: &Node) -> Budget {
    let none = Budget { anchors: 0, lines: 0 };
    match &n.kind {
        NodeKind::Path { guide: false, path, .. } => Budget::of(path),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).map(Budget::of).fold(none, Budget::plus),
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().map(|c| art_cost(c)).fold(none, Budget::plus),
        _ => none,
    }
}

pub(crate) fn leaf_geometry(n: &Node) -> Option<(PathData, FillRule)> {
    match &n.kind {
        NodeKind::Path { path, rule, .. } => Some((path.clone(), *rule)),
        NodeKind::Compound { children, rule } => {
            Some((PathData::new(children.iter().filter_map(|c| c.path_data()).flat_map(|p| p.subpaths.iter().cloned()).collect()), *rule))
        }
        _ => None,
    }
}

/// The paths that `path` has as the members of a compound path: none for a single subpath, which is a
/// path of its own.
pub(crate) fn compound_members(path: &PathData) -> usize {
    let count = path.subpaths.len();
    if count > 1 { count } else { 0 }
}

/// The path a geometry effect makes in `make`, with the members of the compound path it becomes
/// charged to the placement limit as far as making its copies did not reserve them. `None` as well
/// when the limit refuses them.
fn charging_members(make: impl FnOnce() -> Option<PathData>) -> Option<PathData> {
    vectorcraft_doc::live::charging_unreserved(make, |out| out.as_ref().map_or(0, compound_members)).flatten()
}

/// Replace the geometry of path or compound `n` (a compound when `path` has several subpaths). A
/// clipping path stays its clip's clipping path ([`Node::is_clipping_path`]) as either.
fn set_geometry(n: &mut Node, path: PathData, rule: FillRule) {
    let marked = n.is_clipping_path();
    let clipping = matches!(n.kind, NodeKind::Path { clipping: true, .. });
    n.kind = if compound_members(&path) > 0 {
        let id = n.id;
        let children = path.subpaths.into_iter().map(|sp| Arc::new(Node::path(id, PathData::single(sp), Appearance::default()))).collect();
        NodeKind::Compound { children, rule }
    } else {
        NodeKind::Path { path, rule, live: None, clipping, guide: false }
    };
    if marked && !n.is_clipping_path() {
        n.set_clipping_path(true);
    }
}

#[cfg(test)]
mod review11_marks {
    use super::*;

    /// A 40 pt image with key `k` and id 1, drawn with its own effects: in the frame `frame`, if any,
    /// with the shape `fill` that its fill paints, if any, below it.
    fn image_drawn_in(frame: Option<PathData>, fill: Option<PathData>) -> Node {
        let pixels =
            ImageObject { key: "k".into(), width: 40, height: 40, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut image = Node::new(NodeId(1), NodeKind::Image(Box::new(pixels)));
        if let Some(frame) = frame {
            let mut frame = Node::path(NodeId(1), frame, Appearance::default());
            if let NodeKind::Path { clipping, .. } = &mut frame.kind {
                *clipping = true;
            }
            image = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(frame), Arc::new(image)], clip: true });
        }
        let fill = fill.map(|fill| Node::path(NodeId(1), fill, Appearance::default()));
        let mut drawn = Node::group(NodeId(1), fill.into_iter().chain([image]).map(Arc::new).collect());
        drawn.extras_mut().drawn_object = true;
        drawn
    }

    /// The paths of nested symbol instances are taken while they have room for their anchors. An
    /// instance past that room and those after it count by their boxes, also one whose own anchors
    /// would fit, and the box of all of them stays the same.
    #[test]
    fn nested_symbol_instances_past_the_anchor_limit_count_by_their_boxes() {
        let each = MEASURED_SYMBOL_ANCHORS / 2 + 1;
        let mut doc = Document::new(200.0, 200.0);
        for (name, anchors, step) in [("Dense", each, 1e-3), ("Small", 3, 10.0)] {
            let zigzag = (0..anchors).map(|i| craft_geom::Anchor::corner(Point::new(i as f64 * step, (i % 2) as f64))).collect();
            let path = Node::path(NodeId(1), PathData::single(craft_geom::SubPath::new(zigzag, false)), Appearance::default());
            doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(path) });
        }
        let instance = |symbol: &str, y: f64| {
            let xf = Affine::translate((0.0, y));
            Arc::new(Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
        };
        // The anchors of the paths, and 4 for each box.
        let cases = [
            (vec![instance("Dense", 0.0), instance("Small", 20.0)], each + 3),
            (vec![instance("Dense", 0.0), instance("Dense", 20.0), instance("Small", 40.0)], each + 8),
        ];
        for (members, anchors) in cases {
            let art = Node::group(NodeId(3), members);
            let paths = MeasuredPaths::of(Some(&doc), &art);
            assert_eq!(paths.anchor_count(), anchors);
            assert_eq!(paths.bounds(), art.geometric_bounds_in(Some(&doc)));
        }
    }

    /// An image drawn in a frame, or with the shape its fill paints, that a Transform effect cannot
    /// scale within the budget stays as it was, with both; with room, they all take the effect.
    #[test]
    fn an_image_stays_in_its_frame_past_the_budget() {
        let square = || shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let ellipse = || shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0));
        let path = Node::path(NodeId(2), square(), Appearance::default());
        let grow = Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 1000, "scaleV": 1000}), visible: true };
        for (what, frame, fill) in
            [("frame", Some(ellipse()), None), ("fill", None, Some(ellipse())), ("square frame and fill", Some(square()), Some(ellipse()))]
        {
            let parts = 1 + usize::from(frame.is_some()) + usize::from(fill.is_some());
            let drawn = image_drawn_in(frame, fill);
            for (budget, size) in [(Budget { anchors: 0, lines: 0 }, 40.0), (Budget::EFFECTS, 400.0)] {
                let mut art = Node::group(NodeId(3), vec![Arc::new(path.clone()), Arc::new(drawn.clone())]);
                reshape_leaves_checked(&mut art, &[&grow], &[], budget, (false, false, ArtOf::Object), None, None);
                let mut sizes = vec![];
                art.walk(&mut |c| match &c.kind {
                    NodeKind::Path { .. } => sizes.push(c.geometric_bounds().unwrap().width().round()),
                    NodeKind::Image(im) => sizes.push((im.xf.as_coeffs()[0] * 40.0).round()),
                    _ => {}
                });
                let mut want = vec![400.0];
                want.resize(1 + parts, size);
                assert_eq!(sizes, want, "{what}, {budget:?}: the path, then the image with its frame and fill");
                // On its own, an image that stays leaves the effect out of the pass.
                let fx = [grow.clone()];
                let mut alone = Node::group(NodeId(3), vec![Arc::new(drawn.clone())]);
                let carry = reshape_leaves_checked(&mut alone, &[&fx[0]], &fx, budget, (false, false, ArtOf::Object), None, None);
                assert_eq!(carry.skipped(), size == 40.0, "{what}, {budget:?}: alone");
            }
        }
    }

    /// The art of an instance: a square with a 7 pt Drop Shadow and, with `masked`, a square in its
    /// linked mask, a curve with `curved`, and an image with `image`, under an SVG Filter. The ids are
    /// the same each time, as in the art of two instances of one symbol.
    fn instance_drawn_with(curved: bool, image: bool, masked: bool) -> Node {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut shadowed = square(2);
        shadowed.appearance.effects = vec![effect("stylize.dropShadow", serde_json::json!({"x": 7, "y": 7}))];
        shadowed.extras_mut().mask = masked.then(|| Box::new(vectorcraft_doc::OpacityMask::new(square(9), true)));
        let curve = || Node::path(NodeId(5), shapes::ellipse(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        let pixels =
            ImageObject { key: "k".into(), width: 40, height: 40, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = image.then(|| Node::new(NodeId(4), NodeKind::Image(Box::new(pixels))));
        let mut drawn = Node::group(NodeId(6), [shadowed].into_iter().chain(curved.then(curve)).chain(image).map(Arc::new).collect());
        drawn.appearance.effects = vec![effect(crate::SVG_FILTER, serde_json::json!({"scale": 1.0, "origin": [10.0, 10.0]}))];
        (drawn.extras_mut().drawn_object, drawn.extras_mut().drawn_instance) = (true, true);
        drawn
    }

    /// When a Transform effect cannot scale a curve in the art of an instance with an image, all of the
    /// art stays as it was, with the shadow of the square beside the curve. Another instance, whose
    /// objects have the same ids, still takes the effect with its shadow. When the square has a linked
    /// mask, which has to stay with it, nothing in the group takes the effect.
    #[test]
    fn an_instance_put_back_keeps_the_shadow_and_the_mask_beside_its_curve() {
        let grow = Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 1000, "scaleV": 1000}), visible: true };
        for (masked, second) in [(false, (400.0, 70.0)), (true, (40.0, 7.0))] {
            let mut art = Node::group(NodeId(3), [true, false].map(|curved| Arc::new(instance_drawn_with(curved, true, masked))).to_vec());
            reshape_leaves_checked(&mut art, &[&grow], &[], Budget { anchors: 0, lines: 0 }, (false, false, ArtOf::Object), None, None);
            let width = |n: &Node| n.geometric_bounds().unwrap().width().round();
            let mut found = vec![];
            for instance in art.children().unwrap() {
                let square = &instance.children().unwrap()[0];
                found.push((width(square), square.appearance.effects[0].params["x"].as_f64().unwrap().round()));
                if let Some(mask) = &square.extras().mask {
                    assert_eq!(width(&mask.art), width(square), "the mask and its square");
                }
            }
            assert_eq!(found, [(40.0, 7.0), second], "masked: {masked}: each square and its shadow");
            assert!(!holds_kept(&art), "masked: {masked}: the marks of the run are off");
        }
    }

    /// The SVG Filter of an instance without an image stays when a curve in its art cannot take a
    /// Transform effect that scales strokes, and moves for another instance whose art takes it whole.
    #[test]
    fn an_instance_with_a_path_that_stays_keeps_its_svg_filter() {
        let params = serde_json::json!({"scaleH": 1000, "scaleV": 1000, "moveH": 300, "strokes": true});
        let grow = Effect { id: "distort.transform".into(), params, visible: true };
        let mut art = Node::group(NodeId(3), [true, false].map(|curved| Arc::new(instance_drawn_with(curved, false, false))).to_vec());
        reshape_leaves_checked(&mut art, &[&grow], &[], Budget { anchors: 0, lines: 0 }, (false, false, ArtOf::Object), None, None);
        let stays = art.children().unwrap().iter().map(|instance| {
            let filter = &instance.appearance.effects[0].params;
            (filter["origin"] == serde_json::json!([10.0, 10.0]), filter["scale"] == serde_json::json!(1.0))
        });
        assert_eq!(stays.collect::<Vec<_>>(), [(true, true), (false, false)], "the origin and the scale of each filter");
    }

    /// An image in a clip group whose clipping path a Warp effect cannot bend within the budget stays
    /// whole: its own frame, which the effect can bend, stays with its pixels. With room, all bend.
    #[test]
    fn an_image_stays_whole_in_a_clip_past_the_budget() {
        // Sides of points 0.1 pt apart, which bend without costing more.
        let side = |from: Point, step: craft_geom::Vec2| (0..400).map(move |i| from + step * f64::from(i));
        let corners = [(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
        let steps = [(0.1, 0.0), (0.0, 0.1), (-0.1, 0.0), (0.0, -0.1)].map(|(x, y)| craft_geom::Vec2::new(x, y));
        let points: Vec<Point> = corners.into_iter().zip(steps).flat_map(|(from, step)| side(from, step)).collect();
        let frame = PathData::single(craft_geom::SubPath::polyline(&points, true));
        let mut clip = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default());
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let members = vec![Arc::new(clip), Arc::new(image_drawn_in(Some(frame.clone()), None))];
        let clipped = Node::new(NodeId(4), NodeKind::Group { children: members, clip: true });
        let arc = Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 50, "version": 1}), visible: true };
        for (budget, images) in [(Budget { anchors: 0, lines: 0 }, 1), (Budget::EFFECTS, 200)] {
            let mut art = Node::group(NodeId(3), vec![Arc::new(clipped.clone())]);
            reshape_leaves_checked(&mut art, &[&arc], &[], budget, (false, false, ArtOf::Object), None, None);
            let (mut paths, mut found) = (vec![], 0);
            art.walk(&mut |c| match &c.kind {
                NodeKind::Path { path, .. } => paths.push(path.clone()),
                NodeKind::Image(_) => found += 1,
                _ => {}
            });
            assert_eq!(found, images, "{budget:?}");
            assert_eq!(paths[0].anchor_count() == 4, images == 1, "{budget:?}: the clipping path");
            assert_eq!(paths[1] == frame, images == 1, "{budget:?}: the image's frame");
        }
    }

    /// Images drawn with their own effects stay whole, frames included, under a Warp effect whose
    /// pieces of them would pass the limit on objects. Two images bend with their frames, and so does
    /// the path beside the images either way.
    #[test]
    fn images_whose_pieces_pass_the_object_limit_keep_their_frames() {
        let square = || shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let image = Arc::new(image_drawn_in(Some(square()), None));
        let arc = Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 50, "version": 1}), visible: true };
        let past = crate::distort::MAX_COPY_OBJECTS / vectorcraft_doc::live::mesh_warp_cost(WARP_IMAGE_CELLS) + 1;
        for (images, pieces) in [(2, 200), (past, 1)] {
            let path = Node::path(NodeId(2), square(), Appearance::default());
            let mut members = vec![image.clone(); images];
            members.push(Arc::new(path));
            let mut art = Node::group(NodeId(3), members);
            reshape_leaves_checked(&mut art, &[&arc], &[], Budget::EFFECTS, (false, false, ArtOf::Object), None, None);
            let (mut found, mut frames) = (0, 0);
            art.walk(&mut |c| match &c.kind {
                NodeKind::Image(_) => found += 1,
                NodeKind::Path { path, .. } if *path == square() => frames += 1,
                _ => {}
            });
            assert_eq!(found, images * pieces, "{images} images");
            assert_eq!(frames, if pieces == 1 { images } else { 0 }, "{images} images: the frames that stay square");
        }
    }

    /// An image put back whole costs the budget of a pass what it did before the effect.
    #[test]
    fn an_image_put_back_costs_what_it_did() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let drawn = image_drawn_in(Some(square.clone()), Some(square));
        let mut art = Node::group(NodeId(3), vec![Arc::new(drawn)]);
        let before = art_cost(&art);
        let images = drawn_images(&art, false);
        // The first of its two paths grows; the second keeps its shape.
        let mut leaf = 0;
        for_each_leaf(&mut art, &mut |n| {
            if leaf == 0 {
                set_geometry(n, shapes::ellipse(Rect::new(0.0, 0.0, 4000.0, 4000.0)), FillRule::NonZero);
            }
            leaf += 1;
        });
        let mut used = art_cost(&art);
        assert!(used.lines > before.lines);
        let mut kept = HashSet::from([1]);
        assert_eq!(put_back_kept_images(&mut art, images, false, &mut kept, &mut used), 1);
        assert_eq!((used, art_cost(&art)), (before, before));
        assert_eq!(kept, HashSet::from([0, 1]));
        assert!(art.children().unwrap()[0].extras().kept_shape && !art.extras().kept_shape);
        unmark_kept(&mut art);
        assert!(!holds_kept(&art));
    }

    /// An image drawn in a frame stays whole when a Transform effect has steps left to scale the frame
    /// but not to move the pixels.
    #[test]
    fn an_image_that_is_not_moved_keeps_its_frame() {
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let was = Node::group(NodeId(3), vec![Arc::new(image_drawn_in(Some(square), None))]);
        let grow = Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200, "scaleV": 200}), visible: true };
        let run = || {
            let (mut art, mut complete) = (was.clone(), true);
            reshape_leaves_checked(&mut art, &[&grow], &[], Budget::EFFECTS, (false, false, ArtOf::Object), None, Some(&mut complete));
            (art, complete)
        };
        let before = vectorcraft_three_d::geometry_work();
        let (whole, complete) = run();
        let all = vectorcraft_three_d::geometry_work() - before;
        assert!(complete && whole != was);
        // The image is placed last.
        assert_eq!(vectorcraft_three_d::within_geometry_work(all - 1, run), (was.clone(), false));
    }

    /// An image whose fill paints a shape that a Warp effect cannot bend within the budget is not cut
    /// into pieces; with room, both bend.
    #[test]
    fn an_image_keeps_its_pixels_beside_a_fill_shape_past_the_budget() {
        let drawn = image_drawn_in(None, Some(shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0))));
        let arc = Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 50, "version": 1}), visible: true };
        for (budget, images) in [(Budget { anchors: 0, lines: 0 }, 1), (Budget::EFFECTS, 200)] {
            let mut art = Node::group(NodeId(3), vec![Arc::new(drawn.clone())]);
            reshape_leaves_checked(&mut art, &[&arc], &[], budget, (false, false, ArtOf::Object), None, None);
            let mut keys = vec![];
            let mut bent = None;
            art.walk(&mut |c| match &c.kind {
                NodeKind::Image(im) => keys.push(im.key.clone()),
                // The fill's shape is the first path of the art.
                NodeKind::Path { path, .. } if bent.is_none() => bent = Some(path.anchor_count() > 4),
                _ => {}
            });
            assert_eq!(keys, vec!["k".to_string(); images], "{budget:?}");
            assert_eq!(bent, Some(images > 1), "{budget:?}");
        }
    }

    /// The copies that a Transform effect makes of images drawn with their own effects, of images
    /// without effects, of the images in an opacity mask, of a path whose mask holds images and of a
    /// compound path with such a member keep to one total of nodes, the groups that hold the copies
    /// included, also when the effects are stacked. The copies of a path without a mask before them
    /// take from the total too. Each node counts once: a path's copies leave room for those of the
    /// image beside it.
    #[test]
    fn the_copies_of_drawn_images_keep_to_one_total_of_nodes() {
        let image = |id| {
            let pixels =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            Node::new(NodeId(id), NodeKind::Image(Box::new(pixels)))
        };
        let drawn = |id| {
            let mut drawn = Node::group(NodeId(id), vec![Arc::new(image(id))]);
            drawn.extras_mut().drawn_object = true;
            drawn
        };
        let mut masked = Node::group(NodeId(4), vec![Arc::new(image(5))]);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(drawn(6), true)));
        let images = |n: u64| (20..20 + n).map(image);
        // A path of `n` and 2 nodes: itself and the group of `n` images in its mask.
        let masked_path = |n| {
            let mut path = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            let mask = Node::group(NodeId(8), images(n).map(Arc::new).collect());
            path.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            path
        };
        // A compound path of 10 nodes, whose member has a mask of 7 images.
        let kind = NodeKind::Compound { children: vec![Arc::new(masked_path(7))], rule: FillRule::NonZero };
        let mut compound = Node::new(NodeId(11), kind);
        compound.appearance = Appearance::default_art().into();
        let copies = |n: usize| serde_json::json!({"moveH": 1, "copies": n});
        let scaled = serde_json::json!({"moveH": 1, "copies": 1000, "strokes": true});
        let (max, wholes, doc) = (100, HashMap::new(), None);
        // How many nodes the first effect leaves at least.
        let half = max / 2;
        // 34 nodes, 33 for the copy of the path and its group, and 2 for those of the image.
        let both = 69;
        // 12 nodes, 51 for the 50 copies of the plain path, and 11 for a copy of the path with the
        // mask and its group.
        let beside = 74;
        // A Transform effect's copies of a path are subpaths of it when it paints nothing, and
        // objects when it has a fill and a stroke.
        let plain = |appearance| Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
        // The copies of a path without a mask have no limit on nodes, so only one effect runs on them.
        for (what, effects, params, least, objects) in [
            ("drawn", 3, copies(1000), half, vec![drawn(1), drawn(2)]),
            ("drawn and plain", 3, copies(1000), half, vec![drawn(1), image(3)]),
            ("masked", 3, copies(1000), half, vec![masked, drawn(1)]),
            ("many plain", 3, copies(1), half, images(45).collect()),
            ("path with a mask", 3, copies(1000), half, vec![masked_path(8)]),
            ("path with a mask and scaled strokes", 3, scaled, half, vec![masked_path(8)]),
            ("compound path with a mask on its member", 3, copies(1000), half, vec![compound]),
            ("path with a mask and image", 3, copies(1), both, vec![masked_path(30), image(3)]),
            ("plain path and path with a mask", 1, copies(50), beside, vec![plain(Appearance::default()), masked_path(8)]),
            ("painted path and path with a mask", 1, copies(50), beside, vec![plain(Appearance::default_art()), masked_path(8)]),
        ] {
            let e = Effect { id: "distort.transform".into(), params, visible: true };
            let params = merged_params(&e.id, &e.params);
            let mut art = Node::group(NodeId(10), objects.into_iter().map(Arc::new).collect());
            let mut counts = vec![];
            for _ in 0..effects {
                let (bounds, room) = (Rect::new(0.0, 0.0, 10.0, 10.0), Cell::new(room_for(max) - room_for(art.count_with_masks())));
                let (e, params, wholes, effect, no) = (&e, &params, &wholes, None, false);
                let step = Step {
                    e,
                    params,
                    bounds,
                    seed: 10,
                    effect,
                    apart: no,
                    rows: no,
                    of: Cell::new(ArtOf::MEMBERS),
                    pieces: no,
                    doc,
                    wholes,
                    held: no,
                    strict: no,
                    room,
                    offset_later: no,
                };
                step.run(&mut art, Budget::EFFECTS, &mut Budget { anchors: 0, lines: 0 }, false, None, None, 0);
                counts.push(art.count_with_masks());
            }
            assert!(counts[0] >= least, "{what}: {counts:?}");
            for n in &counts {
                assert!(*n <= max, "{what}: {counts:?}");
            }
        }
    }

    /// The copies that two stacked Transform effects make of a path or compound path, on its own, in
    /// a group with another object or in an opacity mask, and of its fill, are without the subpaths
    /// that have no anchors, as the original is among them: each has the rectangle alone.
    #[test]
    fn transform_copies_leave_out_subpaths_without_anchors() {
        use vectorcraft_doc::LiveShape;
        let rectangle = || shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let path = |appearance: Appearance| {
            let mut subpaths = vec![craft_geom::SubPath::default(); 8];
            subpaths.extend(rectangle().subpaths);
            Node::path(NodeId(1), PathData::new(subpaths), appearance)
        };
        // A rectangle, 7 members with an empty subpath and one without a subpath.
        let compound = |appearance: Appearance| {
            let mut paths = vec![rectangle()];
            paths.extend(vec![PathData::single(craft_geom::SubPath::default()); 7]);
            paths.push(PathData::default());
            let members = (2..).zip(paths).map(|(id, path)| Arc::new(Node::path(NodeId(id), path, Appearance::default()))).collect();
            let mut compound = Node::new(NodeId(1), NodeKind::Compound { children: members, rule: FillRule::NonZero });
            compound.appearance = appearance.into();
            compound
        };
        let image = || {
            let pixels =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            Node::new(NodeId(20), NodeKind::Image(Box::new(pixels)))
        };
        let masked_image = || {
            let mut image = image();
            let mask = Node::group(NodeId(21), vec![Arc::new(path(Appearance::default_art()))]);
            image.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            image
        };
        let transform = |strokes: bool| Effect {
            id: "distort.transform".into(),
            params: serde_json::json!({"moveH": 1, "copies": 3, "strokes": strokes}),
            visible: true,
        };
        let fill = |effects: Vec<Effect>| {
            let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK));
            fill.effects = effects;
            Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() }
        };
        // The subpaths without anchors, with the paths without a subpath, and the subpaths with some.
        let subpaths = |art: &Node| {
            let (mut empty, mut drawn) = (0, 0);
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |c| {
                if let NodeKind::Path { path, .. } = &c.kind {
                    let some = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count();
                    empty += (path.subpaths.len() - some).max(usize::from(path.subpaths.is_empty()));
                    drawn += some;
                }
            });
            (empty, drawn)
        };
        // One fill draws a path's copies as one path, and a fill with a stroke draws each by itself.
        let (one, several) = (fill(vec![]), Appearance::default_art());
        for (what, strokes, objects) in [
            ("path", false, vec![path(one.clone())]),
            ("path, copies apart", false, vec![path(several.clone())]),
            ("path, scaled strokes", true, vec![path(one.clone())]),
            ("compound path", false, vec![compound(one.clone())]),
            ("compound path, copies apart", false, vec![compound(several.clone())]),
            ("compound path, scaled strokes", true, vec![compound(one.clone())]),
            ("path beside an image", false, vec![path(one), image()]),
            ("compound path beside an image", false, vec![compound(several), image()]),
            ("path in the mask of an image", false, vec![masked_image()]),
        ] {
            let mut art = Node::group(NodeId(10), objects.into_iter().map(Arc::new).collect());
            assert_eq!(subpaths(&art), (8, 1), "{what}");
            let e = transform(strokes);
            reshape_leaves_checked(&mut art, &[&e, &e], &[], Budget::EFFECTS, (false, false, ArtOf::Object), None, None);
            assert_eq!(subpaths(&art), (0, 16), "{what}");
        }
        // A path with Live Corners is cut again from its uncut outline when the copies turn.
        let mut cornered = path(Appearance::default_art());
        if let NodeKind::Path { path, live, .. } = &mut cornered.kind {
            *live = Some(Box::new(LiveShape::Path { base: path.clone(), radii: vec![2.0; 4], kinds: vec![], radii_relative: false }));
        }
        let mut art = Node::group(NodeId(10), vec![Arc::new(cornered)]);
        let turn = Effect { params: serde_json::json!({"rotate": 30, "copies": 3}), ..transform(false) };
        reshape_leaves_checked(&mut art, &[&turn], &[], Budget::EFFECTS, (false, false, ArtOf::Object), None, None);
        assert_eq!(subpaths(&art), (0, 4), "Live Corners");
        let mut outlines = vec![];
        art.walk(&mut |c| {
            if let Some(LiveShape::Path { base, .. }) = c.live_shape() {
                outlines.push(base.subpaths.len());
            }
        });
        assert_eq!(outlines, [1; 4]);
        let effects = || fill(vec![transform(true); 2]);
        for (what, mut leaf) in [("path", path(effects())), ("compound path", compound(effects()))] {
            let mut used = Budget::of(&rectangle());
            transform_item_leaf(&mut leaf, Budget::EFFECTS, &mut used, None);
            assert_eq!(subpaths(&leaf), (0, 16), "a fill of a {what}");
        }
    }

    /// The limit on nodes counts what each copy of an image holds: the members without a subpath of a
    /// compound path in its mask, which the copies leave out, take no room from them.
    #[test]
    fn members_without_a_subpath_take_no_room_from_the_copies_of_an_image() {
        let pixels =
            ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(1), NodeKind::Image(Box::new(pixels)));
        // 32 nodes, of which a copy holds 2.
        let mut paths = vec![shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))];
        paths.extend(vec![PathData::default(); 30]);
        let members = (3..).zip(paths).map(|(id, path)| Arc::new(Node::path(NodeId(id), path, Appearance::default()))).collect();
        let mut mask = Node::new(NodeId(2), NodeKind::Compound { children: members, rule: FillRule::NonZero });
        mask.appearance = Appearance::default_art().into();
        let mask = Box::new(vectorcraft_doc::OpacityMask::new(mask, true));
        let m = Affine::translate((1.0, 0.0));

        let mut masked = image.clone();
        masked.extras_mut().mask = Some(mask.clone());
        let mut art = Node::group(NodeId(40), vec![Arc::new(masked)]);
        transform_placed_within(&mut art, m, 10, 100);
        assert_eq!(placed_count(&art), 11);

        // An image drawn with its own effects, copied whole.
        let mut drawn = Node::group(NodeId(1), vec![Arc::new(image)]);
        drawn.extras_mut().drawn_object = true;
        drawn.extras_mut().mask = Some(mask);
        let room = Cell::new(20);
        let (_, count) = copy_object(&mut drawn, m, 3, vectorcraft_doc::Scaling::default(), Budget::EFFECTS, &room);
        assert_eq!((count, placed_count(&drawn)), (3, 4));
    }

    /// The copies of an object that is copied whole take the room of the nodes they add: those of the
    /// copies and one for the group around them all.
    #[test]
    fn copies_of_a_whole_object_take_only_the_nodes_they_add() {
        let pixels =
            ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(1), NodeKind::Image(Box::new(pixels)));
        // An image drawn with its own effects: 3 nodes.
        let mut drawn = Node::group(NodeId(1), vec![Arc::new(Node::group(NodeId(1), vec![Arc::new(image)]))]);
        drawn.extras_mut().drawn_object = true;
        assert_eq!(drawn.count_with_masks(), 3);
        for (nodes, kept) in [(3, 0), (4, 1), (6, 1), (7, 2), (10, 3), (100, 3)] {
            let (mut art, room) = (drawn.clone(), Cell::new(nodes));
            let (_, count) = copy_object(&mut art, Affine::translate((1.0, 0.0)), 3, vectorcraft_doc::Scaling::default(), Budget::EFFECTS, &room);
            assert_eq!((count, placed_count(&art)), (kept, kept + 1), "room for {nodes}");
            assert_eq!(nodes - room.get(), room_for(art.count_with_masks()) - 3, "what the copies take of room for {nodes}");
        }
    }

    /// The room for copies says by how many nodes art passes the limit already.
    #[test]
    fn the_room_for_copies_keeps_what_art_holds_past_the_limit() {
        let max = crate::distort::MAX_COPY_OBJECTS;
        let empty = Arc::new(Node::group(NodeId(3), vec![]));
        let part = Arc::new(Node::group(NodeId(2), vec![empty; max / 1000 - 1]));
        // The group and 1,000 parts of 2,000 nodes.
        let art = Node::group(NodeId(1), vec![part; 1000]);
        assert_eq!(art.count_with_masks(), max + 1);
        assert_eq!(copy_room(&art).get(), -1);
    }

    /// The members without a subpath that the original leaves out as its copies do give their room to
    /// the copies, for an image, an object that is copied whole and a path. In art that is past the limit
    /// they make up for that first.
    #[test]
    fn members_without_a_subpath_give_their_room_to_the_copies() {
        // 32 nodes, of which 2 are left.
        let mut paths = vec![shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0))];
        paths.extend(vec![PathData::default(); 30]);
        let members = (3..).zip(paths).map(|(id, path)| Arc::new(Node::path(NodeId(id), path, Appearance::default()))).collect();
        let mut mask = Node::new(NodeId(2), NodeKind::Compound { children: members, rule: FillRule::NonZero });
        mask.appearance = Appearance::default_art().into();
        let mask = Box::new(vectorcraft_doc::OpacityMask::new(mask, true));
        let masked = |mut n: Node| {
            n.extras_mut().mask = Some(mask.clone());
            n
        };
        let pixels =
            ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(1), NodeKind::Image(Box::new(pixels)));
        let (m, scaling) = (Affine::translate((1.0, 0.0)), vectorcraft_doc::Scaling::default());

        // A group of the image: 34 nodes, and 35 with 10 copies of 3 nodes.
        // Art past the limit has room for copies only once enough members are left out.
        for (max, kept) in [(35, 10), (34, 9), (11, 2), (8, 1)] {
            let mut art = Node::group(NodeId(40), vec![Arc::new(masked(image.clone()))]);
            transform_placed_within(&mut art, m, 10, max);
            assert_eq!((placed_count(&art), art.count_with_masks()), (kept + 1, 35 - 3 * (10 - kept)), "an image within {max} nodes");
        }

        // An image drawn with its own effects: 34 nodes, and 45 with 10 copies of 4 nodes.
        let mut drawn = masked(Node::group(NodeId(1), vec![Arc::new(image)]));
        drawn.extras_mut().drawn_object = true;
        for (nodes, kept) in [(11, 10), (10, 9)] {
            let (mut art, room) = (drawn.clone(), Cell::new(nodes));
            let (_, count) = copy_object(&mut art, m, 10, scaling, Budget::EFFECTS, &room);
            assert_eq!((count, art.count_with_masks()), (kept, 45 - 4 * (10 - kept)), "an object with room for {nodes} nodes");
        }

        // A path: 33 nodes, and 34 with 10 copies of 3 nodes.
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let leaf = masked(Node::path(NodeId(1), path.clone(), Appearance::default_art()));
        for (nodes, kept) in [(1, 10), (0, 9)] {
            let (mut art, room) = (leaf.clone(), Cell::new(nodes));
            copy_leaf(&mut art, &path, m, 10, scaling, (Budget::EFFECTS, &room), None);
            assert_eq!(art.count_with_masks(), 34 - 3 * (10 - kept), "a path with room for {nodes} nodes");
        }
    }

    #[test]
    fn unmark_inlines_clears_marks_in_opacity_mask_art() {
        let mut inline = Node::group(NodeId(4), vec![]);
        inline.extras_mut().inline_art = true;
        let outlines = Node::group(NodeId(3), vec![Arc::new(inline)]);
        let mut masked = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(outlines, true)));
        let mut art = Node::group(NodeId(1), vec![Arc::new(masked)]);

        unmark_inlines(&mut art);

        let mask = art.children().unwrap()[0].extras().mask.as_ref().unwrap();
        assert!(!mask.art.children().unwrap()[0].extras().inline_art);
    }

    #[test]
    fn painted_plugin_work_counts_all_compound_members() {
        let single = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
        let mut compound = single.clone();
        compound.subpaths.extend(shapes::rectangle(Rect::new(10.0, 0.0, 15.0, 5.0)).subpaths);
        assert_eq!(painted_piece_nodes(std::iter::once(&single)), 1, "a single path still needs only its prepaid root");
        let paths = [single, compound];
        let reserved = painted_piece_nodes(paths.iter());
        let made: usize = paths
            .into_iter()
            .map(|path| {
                let mut piece = Node::group(NodeId(1), vec![]);
                set_geometry(&mut piece, path, FillRule::NonZero);
                piece.count()
            })
            .sum();
        assert_eq!(reserved, 4);
        assert_eq!(reserved, made, "each painted piece reserves its actual output");
    }

    #[test]
    fn blend_wrappers_charge_only_when_both_blends_apply() {
        use vectorcraft_doc::color::BlendMode;
        let shape = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
        let look = vectorcraft_plugins::painted::Look { blend: Some(BlendMode::Screen), ..Default::default() };
        for (base, allowance, expected) in [(BlendMode::Normal, 0, Some(1)), (BlendMode::Multiply, 0, None), (BlendMode::Multiply, 1, Some(2))] {
            let mut leaf = Node::path(NodeId(1), shape.clone(), Appearance::default_art());
            leaf.blend = base;
            let mut left = allowance;
            let dressed = vectorcraft_doc::live::with_placement_work(&mut left, || {
                let result = dress_piece(&mut leaf, &look, Budget::EFFECTS, None);
                (result.map(|_| leaf.count()), 0)
            });
            assert_eq!(dressed.and_then(|(count, _)| count), expected);
            if expected.is_none() {
                assert_eq!(leaf.blend, base);
                assert_eq!(leaf.count(), 1);
            }
            assert_eq!(left, 0);
        }
    }

    #[test]
    fn row_transform_reserves_compound_members_before_building() {
        for (members, allowance, expanded) in [(1, 2, true), (3, 2, false), (3, 5, true)] {
            let single = shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
            let mut path = single.clone();
            for index in 1..members {
                path.subpaths.extend(single.transformed(Affine::translate((f64::from(index) * 10.0, 0.0))).subpaths);
            }
            let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK));
            fill.effects.push(Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"patterns":true,"copies":0,"moveH":2.0}),
                visible: true,
            });
            let appearance = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            let mut leaf = Node::path(NodeId(1), single, appearance);
            set_geometry(&mut leaf, path.clone(), FillRule::NonZero);
            let original = leaf.clone();
            let cost = Budget::of(&path);
            let mut used = cost;
            let mut left = allowance;
            let result = vectorcraft_doc::live::with_placement_work(&mut left, || {
                transform_item_leaf(&mut leaf, Budget::EFFECTS, &mut used, None);
                ((), 0)
            });
            assert_eq!(result.is_some(), expanded, "{members} subpaths with {allowance} slots");
            assert_eq!(left, 0);
            if expanded {
                assert!(matches!(leaf.kind, NodeKind::Group { .. }));
            } else {
                assert_eq!(leaf, original);
                assert_eq!(used, cost);
            }
        }
    }

    #[test]
    fn geometry_effects_reserve_members_of_their_compound_output() {
        let bounds = Rect::new(0.0, 0.0, 5.0, 5.0);
        let effect = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH":10.0,"copies":2}), visible: true };
        let at = PieceStage {
            j: 0,
            from: 0,
            outer: 0,
            seed: 1,
            bounds,
            turned: vec![],
            doc: None,
            stage: vectorcraft_plugins::deferred::Stage { object: 1, effect: 0, item: Some(0) },
            places: None,
            took: Cell::new(false),
        };
        for row in [false, true] {
            for allowance in [0, 3] {
                let mut leaf = Node::path(
                    NodeId(1),
                    shapes::rectangle(bounds),
                    Appearance::basic(
                        vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK),
                        vectorcraft_doc::color::Paint::None,
                        0.0,
                    ),
                );
                let appearance = leaf.appearance.clone();
                let mut left = allowance;
                let result = vectorcraft_doc::live::with_placement_work(&mut left, || {
                    if row {
                        let _ = piece_stage(&mut leaf, &effect, &at, (&appearance, 0), Budget::EFFECTS);
                    } else {
                        let flags = (false, false, ArtOf::Object);
                        reshape_leaves_checked(&mut leaf, &[&effect], std::slice::from_ref(&effect), Budget::EFFECTS, flags, None, None);
                    }
                    ((), 0)
                });
                assert_eq!(result.is_some(), allowance == 3, "row effect: {row}");
                assert_eq!(leaf.children().map(Vec::len), (allowance == 3).then_some(3));
                assert_eq!(left, 0);
            }
        }
    }

    /// Two fills, the first with a shadow 10 pt to the right, a doubling and a reflection: with room
    /// for the doubled circle but not for the second fill's circle beside it, the doubling is left
    /// out, and the reflection measures the shadow at its own distance.
    #[test]
    fn a_transform_result_that_is_not_placed_does_not_move_the_next_reference_point() {
        let fx = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let circle = shapes::ellipse(Rect::new(0.0, 0.0, 100.0, 100.0));
        let (one, doubled) = (piece_cost(&circle), piece_cost(&circle.transformed(Affine::scale(2.0))));
        assert!(doubled.lines > one.lines);
        let both = doubled.plus(one);
        // Room for two plain circles, and one line too few for the doubled circle and a plain one.
        let short = Budget { lines: both.lines - 1, ..both };
        // Left out, the doubling leaves the circle at 0..100 and its shadow to 110: reflected about
        // 55. Doubled about (55, 50), they go to -55..145 and 165: reflected about 55 again.
        for (max, want) in [(short, Rect::new(10.0, 0.0, 110.0, 100.0)), (both.plus(one), Rect::new(-35.0, -50.0, 165.0, 150.0))] {
            let black = || vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
            let mut first = AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(black()));
            *first.effects_mut() = vec![
                fx("stylize.dropShadow", serde_json::json!({"x": 10, "y": 0, "blur": 0})),
                fx("distort.transform", serde_json::json!({"scaleH": 200, "scaleV": 200})),
                fx("distort.transform", serde_json::json!({"reflectX": true})),
            ];
            crate::raster::pin_list(first.effects_mut());
            let second = AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(black()));
            let look = Appearance { items: vec![first, second], ..Appearance::default() };
            let mut piece = Node::path(NodeId(1), circle.clone(), look);
            let mut used = Budget::of(&circle);
            transform_piece(&mut piece, (1, 0, &[0, 1, 2]), (0, None), false, max, &mut used, None);
            let art = piece.children().and_then(|c| c.first()).and_then(|c| c.geometric_bounds()).unwrap();
            let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
            assert!(near(art.x0, want.x0) && near(art.x1, want.x1) && near(art.y0, want.y0) && near(art.y1, want.y1), "{art:?}, not {want:?}");
        }
    }

    /// Wrapper and ancestor gradients measure the inner clip even when the frame comes first.
    #[test]
    fn review11_wrapper_gradient_bounds() {
        let shape = |id, r| Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(r), Appearance::default_art()));
        let frame = shape(1, Rect::new(0.0, 0.0, 200.0, 100.0));
        let glyphs = shape(1, Rect::new(20.0, 20.0, 40.0, 60.0));
        let mut inner = Node::group(NodeId(2), vec![glyphs]);
        inner.set_clips(true);
        let wrapper = Node::group(NodeId(2), vec![frame, Arc::new(inner)]);
        let ancestor = Node::group(NodeId(3), vec![Arc::new(wrapper)]);
        let actual = group_marks(None, &ancestor, None, &mut vec![]).0;
        assert_eq!(actual, clip_bounds(None, &ancestor));
        assert!(actual.unwrap().width() < 200.0);
        let empty = Node::group(NodeId(4), vec![]);
        assert!(group_marks(None, &empty, None, &mut vec![]).0.is_none());

        let mut frame = Node::group(NodeId(5), vec![shape(10, Rect::new(0.0, 0.0, 200.0, 100.0))]);
        frame.set_clips(true);
        let frame = Arc::new(frame);
        let paint = Arc::new(Node::group(NodeId(11), vec![Arc::clone(&frame)]));
        let glyphs = shape(6, Rect::new(20.0, 20.0, 40.0, 60.0));
        let mut inner = Node::group(NodeId(7), vec![glyphs]);
        inner.set_clips(true);
        let later_art = shape(8, Rect::new(50.0, 10.0, 80.0, 25.0));
        let mut wrapper = Node::group(NodeId(9), vec![paint, Arc::new(inner), later_art]);
        wrapper.extras_mut().clip_paint_bounds = Some(Box::new(vectorcraft_doc::ClipPaintBounds { clip: NodeId(7), paint: vec![NodeId(11)] }));
        let expected = Some(Rect::new(20.0, 10.0, 80.0, 60.0));
        assert_eq!(clip_bounds(None, &wrapper), expected);
        wrapper.children_mut().unwrap()[0] = frame;
        wrapper.extras_mut().clip_paint_bounds.as_mut().unwrap().paint[0] = NodeId(5);
        assert_eq!(clip_bounds(None, &wrapper), expected);
        assert_eq!(group_marks(None, &wrapper, None, &mut vec![]).0, expected);
        let shapes = crate::group::member_shapes(None, &wrapper);
        assert_eq!(shapes.len(), 2);
        assert_eq!(shapes.iter().fold(None, |bounds, (path, _)| craft_geom::union_opt(bounds, path.bounds())), expected);

        let separated = Arc::clone(&wrapper.children().unwrap()[0]);
        wrapper.children_mut().unwrap()[0] = Arc::new(Node::group(NodeId(12), vec![separated]));
        assert_eq!(clip_bounds(None, &wrapper), expected, "a group containing only separated paint still contributes no bounds");
        assert_eq!(group_marks(None, &wrapper, None, &mut vec![]).0, expected);
        let new_art = shape(13, Rect::new(250.0, 150.0, 270.0, 160.0));
        Arc::make_mut(&mut wrapper.children_mut().unwrap()[0]).children_mut().unwrap().push(new_art);
        let mixed = Some(Rect::new(0.0, 0.0, 270.0, 160.0));
        assert_eq!(clip_bounds(None, &wrapper), mixed, "ordinary artwork added to the group contributes to the effect bounds");
        assert_eq!(group_marks(None, &wrapper, None, &mut vec![]).0, mixed);
        let shapes = crate::group::member_shapes(None, &wrapper);
        assert_eq!(shapes.iter().fold(None, |bounds, (path, _)| craft_geom::union_opt(bounds, path.bounds())), mixed);
    }

    /// Clip group `id` that clips a 90 pt square to a 40 pt one with a stroke of `stroke` points, or none
    /// at 0. Both squares have the id `parts`.
    fn clipped(id: u64, parts: u64, stroke: f64) -> Node {
        use vectorcraft_doc::color::{Color, Paint};
        let mask = Appearance::basic(Paint::None, if stroke > 0.0 { Paint::solid(Color::BLACK) } else { Paint::None }, stroke);
        let square = |side: f64, look| Arc::new(Node::path(NodeId(parts), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, side, side)), look));
        let mut group = Node::group(NodeId(id), vec![square(40.0, mask), square(90.0, Appearance::default_art())]);
        group.set_clips(true);
        group
    }

    /// The objects that a live object makes all have the id 0. A clip group among them does not stand for
    /// the group it is in, so the art beside it counts.
    #[test]
    fn art_beside_a_clip_group_counts_when_every_id_is_zero() {
        let beside = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(100.0, 0.0, 120.0, 30.0)), Appearance::default_art());
        let step = Node::group(NodeId(0), vec![Arc::new(clipped(0, 0, 0.0)), Arc::new(beside)]);
        assert!(painted_clip_inner(&step).is_none());
        let whole = Some(Rect::new(0.0, 0.0, 120.0, 40.0));
        assert_eq!(clip_bounds(None, &step), whole);
        assert_eq!(group_marks(None, &step, None, &mut vec![]).0, whole);
        let shapes = crate::group::member_shapes(None, &step);
        assert_eq!(shapes.iter().fold(None, |bounds, (path, _)| craft_geom::union_opt(bounds, path.bounds())), whole);
    }

    /// The group that takes the stroke of a clipping path apart still tells its clip group with the id 0,
    /// and once print gives the pieces ids of their own.
    #[test]
    fn a_clip_group_taken_apart_is_found_with_the_id_zero() {
        for (id, parts) in [(7, 8), (0, 0)] {
            let mut apart = separate_clip(&clipped(id, parts, 6.0)).unwrap();
            assert_eq!(painted_clip_inner_at(&apart), Some(0), "id {id}: the clip group is below the stroke");
            let members = apart.children().unwrap();
            let beside: Vec<bool> = members.iter().map(|part| paints_beside(&members[0], part)).collect();
            assert_eq!(beside, [false, true], "id {id}: the stroke is beside the clip group");
            keep_pieces_told(&mut apart);
            apart.id = NodeId(20);
            for (child, id) in apart.children_mut().unwrap().iter_mut().zip(21..) {
                Arc::make_mut(child).id = NodeId(id);
            }
            assert_eq!(painted_clip_inner_at(&apart), Some(0), "id {id}: with ids of their own");
        }
    }

    /// Copies of a clip group whose stroke is taken apart, with the id 0: each copy is told apart by its
    /// own clip group, and the group around the copies is not.
    #[test]
    fn copies_of_a_clip_group_taken_apart_each_find_their_clip_group() {
        let mut art = separate_clip(&clipped(0, 0, 6.0)).unwrap();
        let room = copy_room(&art);
        copy_art(&mut art, Affine::translate((100.0, 0.0)), 2, vectorcraft_doc::Scaling::default(), Budget::EFFECTS, &room);
        assert!(!art.extras().clip_apart, "the group around the copies");
        let inner: Vec<_> = art.children().unwrap().iter().map(|copy| (copy.extras().clip_apart, painted_clip_inner_at(copy))).collect();
        assert_eq!(inner, [(true, Some(0)); 3], "two copies and the original");
        // Each is measured by its 40 pt clipping square, the last one 200 pt to the right.
        assert_eq!(clip_bounds(None, &art), Some(Rect::new(0.0, 0.0, 240.0, 40.0)));
    }

    /// The fill of a clip group whose stroke is taken apart paints inside that clip group, also when an
    /// unrelated clip group with the same id 0 is below it.
    #[test]
    fn the_fill_of_a_clip_group_taken_apart_paints_inside_its_own_clip_group() {
        use vectorcraft_doc::color::{Color, Paint};
        let mut apart = separate_clip(&clipped(0, 0, 6.0)).unwrap();
        apart.children_mut().unwrap().insert(0, Arc::new(clipped(0, 0, 0.0)));
        apart.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let drawn = crate::group::evaluate_container(None, &apart).unwrap();
        let members: Vec<usize> = drawn.children().unwrap().iter().map(|c| c.children().map_or(0, Vec::len)).collect();
        assert_eq!(members, [2, 3, 0], "the unrelated clip group, the clip group with the fill in it, and the stroke");
    }

    /// Clip group 7 taken apart ([`separate_clip`]), with ids of its own for the pieces, as print gives them.
    fn told_apart_with_new_ids() -> Node {
        let mut apart = separate_clip(&clipped(7, 8, 6.0)).unwrap();
        keep_pieces_told(&mut apart);
        apart.id = NodeId(20);
        for (child, id) in apart.children_mut().unwrap().iter_mut().zip(21..) {
            Arc::make_mut(child).id = NodeId(id);
        }
        apart
    }

    /// A ruler guide in the group around a clip group told by a flag is no paint of its clipping path.
    #[test]
    fn a_ruler_guide_does_not_paint_beside_a_clip_group() {
        let with_id_zero = separate_clip(&clipped(0, 0, 6.0)).unwrap();
        for (what, mut apart) in [("the id 0", with_id_zero), ("ids of their own", told_apart_with_new_ids())] {
            let guide = NodeKind::RulerGuide { vertical: true, pos: 20.0, angle: 0.0, artboard: None };
            apart.children_mut().unwrap().push(Arc::new(Node::new(NodeId(0), guide)));
            let members = apart.children().unwrap();
            let beside: Vec<bool> = members.iter().map(|part| paints_beside(&members[0], part)).collect();
            assert_eq!(beside, [false, true, false], "pieces with {what}: the clip group, the stroke and the guide");
        }
    }

    /// Only pieces that share an id of their own are kept told. Unrelated objects that a live object makes
    /// all have the id 0. The marks of a type frame are told without an id.
    #[test]
    fn pieces_with_the_id_zero_are_not_kept_told() {
        let square = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)), Appearance::default_art()));
        let told = |mut n: Node| {
            keep_pieces_told(&mut n);
            n.extras().told_pieces
        };
        let clip_and_paint = |id, part| Node::group(NodeId(id), vec![Arc::new(clipped(id, part, 0.0)), square(part)]);
        assert_eq!([clip_and_paint(7, 8), clip_and_paint(0, 0)].map(told), [true, false], "a clip group and what is beside it");
        let framed = |id| crate::marks::with_frame_marks(Node::clone(&square(id)), square(id));
        assert_eq!([framed(7), framed(0)].map(told), [true, true], "characters and the marks of their frame");
        let marked = |id| {
            let mut copy = framed(id);
            copy.extras_mut().carries_marks = false;
            copy
        };
        assert_eq!([marked(7), marked(0)].map(told), [true, false], "a copy and its marks");
    }

    /// Each copy of a clip group taken apart tells its clip group with the flag that the group had, and
    /// the group of the copies does not have it.
    #[test]
    fn copies_of_a_clip_group_taken_apart_are_told_each() {
        let mut art = told_apart_with_new_ids();
        let room = Cell::new(1000);
        let scaling = vectorcraft_doc::Scaling::default();
        copy_art(&mut art, Affine::translate((200.0, 0.0)), 2, scaling, Budget::EFFECTS, &room);
        let found: Vec<Option<usize>> = art.children().unwrap().iter().map(|copy| painted_clip_inner_at(copy)).collect();
        assert_eq!(found, [Some(0); 3], "the original and two copies");
        assert!(!art.extras().told_pieces, "the group of the copies");
    }

    /// An object with an id of its own in a document keeps no flag of the art it was made from.
    #[test]
    fn a_clip_group_taken_apart_loses_its_flag_with_an_id_of_its_own() {
        let mut d = Document::new(200.0, 200.0);
        let apart = separate_clip(&clipped(0, 0, 6.0)).unwrap();
        assert!(apart.extras().clip_apart && apart.children().unwrap()[0].extras().clip_apart);
        let mut named = apart.clone();
        crate::fresh_ids(&mut d, &mut named, &mut std::collections::HashSet::from([NodeId(0)]));
        for copy in [d.reid(&apart), named] {
            assert!(!copy.extras().clip_apart && !copy.children().unwrap()[0].extras().clip_apart);
        }
    }
}

#[cfg(test)]
mod inline_frame_tests {
    use super::*;
    use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextRun};

    /// A probe leaves the enclosing graphic's allowance and completeness intact.
    #[test]
    fn a_probe_returns_inline_art_room_and_leaves_the_graphic_complete() {
        let art = with_complete_inlines(|| {
            let frame = InlineFrame::enter().unwrap();
            assert!(frame.take(1));
            crate::group::probing_art(|| {
                assert!(frame.take(SYMBOL_ART_MAX_NODES - 1));
                assert!(!frame.take(1));
                note_inline_art_left(|| true);
                assert!(INLINES_DROPPED.get());
            });
            assert!(frame.take(SYMBOL_ART_MAX_NODES - 1));
            assert!(!frame.take(1));
            Some(Node::group(NodeId(1), vec![]))
        });
        assert!(art.is_some());
    }

    /// Inline graphics of one type object are drawn until their objects pass the limit, and the
    /// next type object starts again.
    #[test]
    fn inline_graphics_past_the_object_limit_are_left_out() {
        let mut doc = Document::new(100.0, 100.0);
        let square = |doc: &mut Document| {
            let id = doc.alloc_id();
            Arc::new(Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()))
        };
        // Two of them have more objects than the limit.
        let many = (0..SYMBOL_ART_MAX_NODES / 2).map(|_| square(&mut doc)).collect();
        let many = Arc::new(Node::group(doc.alloc_id(), many));
        let one = square(&mut doc);
        for (name, art) in [("Many", many), ("One", one)] {
            doc.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }
        let typed = |doc: &mut Document, symbols: &[&str]| {
            let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
            text.runs.extend(symbols.iter().map(|s| TextRun::inline(InlineArt::new(*s), CharStyle::default())));
            Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
        };
        for (symbols, drawn) in [(vec!["Many", "One"], 2), (vec!["Many", "Many", "One"], 1), (vec!["One"], 1)] {
            let n = typed(&mut doc, &symbols);
            let art = outline_art(Some(&doc), &n, None).unwrap();
            let mut graphics = 0;
            each_inline(&art, &mut |_| graphics += 1);
            assert_eq!(graphics, drawn, "{symbols:?}");
        }
        // The nested graphic takes more than half the allowance. Both graphics still fit.
        let nested = typed(&mut doc, &["Many"]);
        doc.symbols.push(Symbol { name: "Nested".into(), art: Arc::new(nested), dynamic: false });
        let n = typed(&mut doc, &["Nested"]);
        let art = outline_art(Some(&doc), &n, None).unwrap();
        let outer = art.children().unwrap().iter().find(|c| c.extras().inline_art).expect("the outer graphic is drawn");
        let mut inner_drawn = false;
        each_inline(outer, &mut |inner| inner_drawn |= inner.geometric_bounds().is_some());
        assert!(inner_drawn, "the nested graphic is drawn");

        // A symbol instance in a graphic draws its symbol's art, hidden or not, as the canvas does.
        let mut hidden = (*square(&mut doc)).clone();
        hidden.visible = false;
        doc.symbols.push(Symbol { name: "Hidden".into(), art: Arc::new(hidden), dynamic: false });
        let holder = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Hidden".into(), xf: Affine::IDENTITY });
        doc.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(holder), dynamic: false });
        let mut n = typed(&mut doc, &["Holder"]);
        n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
        let art = reshape(Some(&doc), &n, None).unwrap();
        let mut graphic = None;
        each_inline(&art, &mut |g| graphic = Some(g.clone()));
        let graphic = graphic.expect("the graphic is drawn");
        let (mut paths, mut hidden) = (0, 0);
        graphic.walk(&mut |c| {
            paths += usize::from(matches!(c.kind, NodeKind::Path { .. }));
            hidden += usize::from(!c.visible);
        });
        assert_eq!((paths, hidden), (1, 0));
        // Expand Appearance leaves type whose graphics the limit cut short as it is.
        for (symbols, expands) in [(vec!["Many", "One"], true), (vec!["Many", "Many", "One"], false)] {
            let mut n = typed(&mut doc, &symbols);
            n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
            assert_eq!(expand_outlined(Some(&doc), &n, None).is_some(), expands, "{symbols:?}");
        }
        // A graphic whose symbol instances hold more art than the symbol art limit takes leaves
        // the rest of them live, out of reach of the type's effects: the type is not expanded.
        let instance = |doc: &mut Document| {
            let xf = Affine::IDENTITY;
            Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Many".into(), xf }))
        };
        let instances = (0..3).map(|_| instance(&mut doc)).collect();
        let holder = Arc::new(Node::group(doc.alloc_id(), instances));
        doc.symbols.push(Symbol { name: "Instances".into(), art: holder, dynamic: false });
        let mut n = typed(&mut doc, &["Instances"]);
        n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
        assert!(expand_outlined(Some(&doc), &n, None).is_none());
        // The graphics after it are not built.
        let n = typed(&mut doc, &["Instances", "One"]);
        let mut graphics = 0;
        each_inline(&outline_art(Some(&doc), &n, None).unwrap(), &mut |_| graphics += 1);
        assert_eq!(graphics, 0);
    }

    /// Type "H" with an inline graphic of a symbol whose art is an arc envelope of `content`, and a
    /// symbol "Wide" of a rectangle, 40 × 10 pt. The bounds of the graphics are not resolved.
    fn type_with_envelope(content: impl FnOnce(&mut Document) -> Node) -> (Document, Node) {
        let mut doc = Document::new(100.0, 100.0);
        let wide = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 10.0)), Appearance::default_art());
        doc.symbols.push(Symbol { name: "Wide".into(), art: Arc::new(wide), dynamic: false });
        let content = vec![Arc::new(content(&mut doc))];
        let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 5.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content,
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let envelope = Node::new(doc.alloc_id(), envelope);
        doc.symbols.push(Symbol { name: "Envelope".into(), art: Arc::new(envelope), dynamic: false });
        let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
        text.runs.push(TextRun::inline(InlineArt::new("Envelope"), CharStyle::default()));
        let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        (doc, n)
    }

    /// Clipping type in an envelope in an inline graphic clips to its letters, not to the inline
    /// graphics it holds, alone and in a group that clips. The letters after a graphic keep the room
    /// its symbol takes, and so do their fills, which the type paints alone and in a group marked with
    /// [`vectorcraft_doc::NodeExtras::clip_pieces`].
    #[test]
    fn clipping_type_in_an_inline_envelope_clips_to_its_letters() {
        for (grouped, paints) in [(false, true), (true, false), (true, true)] {
            let (doc, n) = type_with_envelope(|doc| {
                let mut text = TextObject::point(Point::new(0.0, 40.0), "H", CharStyle { size: 40.0, ..Default::default() });
                let last = text.runs[0].clone();
                text.runs.extend([TextRun::inline(InlineArt::new("Wide"), CharStyle::default()), last]);
                let mut clip = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
                if grouped {
                    clip = Node::group(doc.alloc_id(), vec![Arc::new(clip)]);
                    clip.extras_mut().clip_pieces = paints;
                }
                let shape = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default_art());
                let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip), Arc::new(shape)]);
                group.set_clips(true);
                group
            });
            let art = outline_art(Some(&doc), &n, None).unwrap();
            let mut clips = vec![];
            art.walk(&mut |c| {
                if c.clips() {
                    clips.push(c.children().unwrap()[0].clone());
                }
            });
            let [clip] = &clips[..] else { panic!("one clip group, not {}", clips.len()) };
            let (mut letters, mut graphics) = (vec![], 0);
            clip.walk(&mut |c| {
                if matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                    letters.push(c.geometric_bounds().unwrap());
                }
                graphics += usize::from(c.extras().inline_art);
            });
            assert_eq!((letters.len(), graphics), (2, 0), "grouped: {grouped}, paints: {paints}");
            // A graphic of unknown size would take 12 pt, less than half a letter.
            let gap = letters[1].x0 - letters[0].x1;
            assert!(gap > letters[0].width(), "grouped: {grouped}, paints: {paints}, {letters:?}");
            if !paints {
                continue;
            }
            // The fill of the letters has the same room between them.
            let envelope = &doc.symbols.iter().find(|s| s.name == "Envelope").unwrap().art;
            let art = evaluated(Some(&doc), envelope);
            let group = &art.children().unwrap()[0];
            let [clip, fill, _shape] = group.children().unwrap().as_slice() else { panic!("the letters, their fill and the shape: {group:?}") };
            let boxes = |n: &Node, filled: bool| {
                let mut letters = vec![];
                n.walk(&mut |c| {
                    if matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                        assert_eq!(c.appearance.has_drawn_fill(), filled, "grouped: {grouped}, {c:?}");
                        letters.push(c.geometric_bounds().unwrap());
                    }
                });
                letters
            };
            // The clipping path of the letters draws nothing.
            assert_eq!(boxes(clip, false).len(), 2, "grouped: {grouped}");
            assert_eq!(boxes(fill, true), boxes(clip, false), "grouped: {grouped}");
        }
    }

    /// A symbol instance in a clipping path in an inline graphic does not widen the region, in an
    /// envelope and without one, while one among the clipped art becomes its symbol's art. So it is
    /// with one in an envelope with a Transform effect of its own (`moved`) in the clipping path, where
    /// one in the linked opacity mask of a square beside it becomes art.
    #[test]
    fn an_instance_in_an_inline_clipping_path_adds_nothing_to_the_region() {
        for (enveloped, moved) in [(true, false), (false, false), (true, true), (false, true)] {
            let (mut doc, n) = type_with_envelope(|doc| {
                let square = |doc: &mut Document| {
                    let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
                    Arc::new(Node::path(doc.alloc_id(), path, Appearance::default_art()))
                };
                let wide = |doc: &mut Document| {
                    let xf = Affine::IDENTITY;
                    Arc::new(Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf }))
                };
                let mut member = wide(doc);
                if moved {
                    let mut masked = Arc::unwrap_or_clone(square(doc));
                    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Arc::unwrap_or_clone(wide(doc)), false)));
                    let kind = vectorcraft_doc::EnvelopeKind::Warp { style: "arc".into(), bend: 5.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
                    let envelope = NodeKind::Envelope {
                        content: vec![member, Arc::new(masked)],
                        kind: Box::new(kind),
                        fidelity: 50.0,
                        editing: false,
                        options: Default::default(),
                        frame: Box::new(Affine::IDENTITY),
                    };
                    let mut envelope = Node::new(doc.alloc_id(), envelope);
                    let params = serde_json::json!({"moveH": 5.0});
                    envelope.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
                    member = Arc::new(envelope);
                }
                let clip = vec![square(doc), member];
                let clip = Arc::new(Node::group(doc.alloc_id(), clip));
                let members = vec![clip, square(doc), wide(doc)];
                let mut group = Node::group(doc.alloc_id(), members);
                group.set_clips(true);
                group
            });
            if !enveloped {
                let symbol = doc.symbols.iter_mut().find(|s| s.name == "Envelope").unwrap();
                symbol.art = symbol.art.children().unwrap()[0].clone();
            }
            let art = outline_art(Some(&doc), &n, None).unwrap();
            let mut clips = vec![];
            art.walk(&mut |c| {
                if c.clips() {
                    clips.push(c.clone());
                }
            });
            let [group] = &clips[..] else { panic!("one clip group, not {}", clips.len()) };
            let paths = |n: &Node| {
                let mut found = 0;
                n.walk(&mut |c| found += usize::from(matches!(c.kind, NodeKind::Path { .. })));
                found
            };
            let [clip, square, wide] = group.children().unwrap().as_slice() else { panic!("three members: {group:?}") };
            assert!(moved || paths(clip) == 1, "enveloped: {enveloped}");
            assert_eq!([paths(square), paths(wide)], [1, 1], "enveloped: {enveloped}, moved: {moved}");
            clip.walk(&mut |c| {
                if let Some(m) = c.extras().mask.as_ref() {
                    m.art.walk(&mut |m| assert!(!matches!(m.kind, NodeKind::SymbolInstance { .. }), "the mask holds the instance's art"));
                }
            });
            let region = crate::clip_outline(clip).unwrap().0;
            let width = craft_geom::Shape::bounding_box(&region).width();
            assert!(width < 0.5 * wide.geometric_bounds().unwrap().width(), "enveloped: {enveloped}, moved: {moved}, {width} pt wide");
        }
    }

    /// A Transform effect on a placed document in a clipping path in an inline graphic moves its frame
    /// once, as it moves a path of that shape.
    #[test]
    fn the_effect_of_a_placed_document_in_an_inline_clipping_path_applies_once() {
        let region = |placed: bool| {
            let (mut doc, n) = type_with_envelope(|doc| {
                let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
                let square = |doc: &mut Document| Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(bounds), Appearance::default_art()));
                let mut member = Arc::unwrap_or_clone(square(doc));
                if placed {
                    member.kind = NodeKind::PlacedDocument(Box::new(vectorcraft_doc::PlacedDocument {
                        link: vectorcraft_doc::LinkInfo::new("/art/inline-clip.vectorcraft"),
                        key: "inline-clip".into(),
                        bounding: false,
                        page_box: Default::default(),
                        width: 10.0,
                        height: 10.0,
                        xf: Affine::IDENTITY,
                        placement: Default::default(),
                    }));
                }
                member.appearance = Appearance::default().into();
                let params = serde_json::json!({"moveH": 20.0});
                member.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
                let clip = vec![square(doc), Arc::new(member)];
                let clip = Arc::new(Node::group(doc.alloc_id(), clip));
                let members = vec![clip, square(doc)];
                let mut group = Node::group(doc.alloc_id(), members);
                group.set_clips(true);
                group
            });
            let symbol = doc.symbols.iter_mut().find(|s| s.name == "Envelope").unwrap();
            symbol.art = symbol.art.children().unwrap()[0].clone();
            let art = outline_art(Some(&doc), &n, None).unwrap();
            let mut regions = vec![];
            art.walk(&mut |c| {
                if c.clips() {
                    let (region, _) = crate::clip_outline(&c.children().unwrap()[0]).unwrap();
                    regions.push(craft_geom::Shape::bounding_box(&region));
                }
            });
            let [region] = regions[..] else { panic!("one clip group, not {}", regions.len()) };
            region
        };
        let (got, want) = (region(true), region(false));
        // The region is that of a square and of one the effect moved away from it.
        assert!(want.width() > 1.5 * want.height(), "the effect moves a path: {want:?}");
        let near = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].iter().all(|d| d.abs() < 1e-6);
        assert!(near, "the placed document gives {got:?}, a path of its frame {want:?}");
    }

    /// Instances in a group that is a clipping path stay when the unresolved instances around them
    /// go, and leave nothing out of the drawing, unlike one among the clipped art.
    #[test]
    fn unresolved_instances_in_a_clipping_path_stay_and_drop_nothing() {
        for clipped_instance in [false, true] {
            let instance = |id: u64| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::IDENTITY }));
            let square = |id: u64| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
            let region = Node::group(NodeId(1), vec![square(2), instance(3)]);
            let mut group = Node::group(NodeId(4), vec![Arc::new(region), if clipped_instance { instance(5) } else { square(5) }]);
            group.set_clips(true);
            let mut art = Node::group(NodeId(6), vec![Arc::new(group)]);
            assert_eq!(has_visible_non_cycle_instance(&art, &[]), clipped_instance);

            INLINES_DROPPED.set(false);
            remove_unresolved_instances(&mut art, &[], true, true);
            let mut left = vec![];
            art.walk(&mut |n| left.extend(matches!(n.kind, NodeKind::SymbolInstance { .. }).then_some(n.id)));
            assert_eq!(left, [NodeId(3)], "clipped instance: {clipped_instance}");
            assert_eq!(INLINES_DROPPED.replace(false), clipped_instance);
        }
    }

    /// Clipping type in an envelope in the art of an opacity mask clips to its letters, and its frame
    /// is drawn beside the clip group, with a budget for the art and without one.
    #[test]
    fn clipping_type_in_an_envelope_in_mask_art_keeps_its_frame() {
        let yellow = || vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::rgb(1.0, 1.0, 0.0));
        let (doc, _) = type_with_envelope(|doc| {
            let mut text = TextObject::point(Point::ZERO, "H", CharStyle::default());
            text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)) };
            text.type_path_paint = Some(Box::new(Appearance::basic(yellow(), vectorcraft_doc::color::Paint::None, 0.0)));
            let clip = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            let shape = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 60.0)), Appearance::default_art());
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clip), Arc::new(shape)]);
            group.set_clips(true);
            group
        });
        let envelope = doc.symbols.iter().find(|s| s.name == "Envelope").unwrap().art.clone();
        let mask = Node::group(NodeId(900), vec![envelope]);
        for reserve in [None, Some(&(|_| true) as ReserveArtwork)] {
            let art = outlined_mask_art(Some(&doc), &mask, reserve);
            let (mut frames, mut letters) = (0, vec![]);
            art.walk(&mut |n| {
                frames += n.appearance.items.iter().filter(|i| *i.paint() == yellow()).count();
                if n.clips() {
                    letters.push(n.children().unwrap()[0].geometric_bounds().unwrap().width());
                }
            });
            assert_eq!(frames, 1);
            assert!(matches!(letters[..], [width] if width < 30.0), "the frame does not widen the region: {letters:?}");
        }
    }

    /// A live object in an inline graphic that makes more objects than live evaluation takes is left
    /// out, so the art is not complete.
    #[test]
    fn inline_live_art_past_the_generation_limit_is_incomplete() {
        let (doc, mut n) =
            type_with_envelope(|doc| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
        n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
        complete_within_the_generation_limit(&doc, &n, "envelope");
    }

    /// An instance in an inline graphic whose copies carry crop marks draws the effects of the live
    /// objects in its symbol, so the art is complete.
    #[test]
    fn an_inline_instance_whose_copies_carry_crop_marks_keeps_its_live_effects() {
        let square = |doc: &mut Document| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let (mut doc, mut n) = type_with_envelope(square);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        Arc::make_mut(&mut doc.symbols[1].art).appearance.effects.push(effect("distort.zigZag", serde_json::json!({"size": 1})));
        let mut holder = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Envelope".into(), xf: Affine::IDENTITY });
        holder.appearance.effects =
            vec![effect(crate::CROP_MARKS, serde_json::json!({})), effect("distort.transform", serde_json::json!({"moveH": 90, "copies": 1}))];
        doc.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(holder), dynamic: false });
        let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
        t.runs[1] = TextRun::inline(InlineArt::new("Holder"), CharStyle::default());
        n.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 5})));
        let art = reshape_with_complete_inlines(Some(&doc), &n, None).expect("nothing is left out");
        let mut marks = 0;
        art.walk(&mut |c| marks += usize::from(c.name.as_deref() == Some(vectorcraft_doc::marks::TrimMarks::GROUP_NAME)));
        assert_eq!(marks, 2, "marks around each copy");
    }

    /// An instance in an inline graphic whose symbol's 9-slice guides would cut its art into more
    /// than [`vectorcraft_doc::MAX_SYMBOL_NODES`] objects is not placed, so the art is not complete.
    #[test]
    fn an_inline_instance_past_the_nine_slice_limit_is_incomplete() {
        use vectorcraft_doc::color::{Gradient, GradientPaint, Paint};
        // Drawn in nine cells, each with its own copy of the mask's `side * side` squares.
        for (side, complete) in [(1, true), (1_400, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let square =
                |doc: &mut Document| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            let leaf = Arc::new(square(&mut doc));
            let row = Arc::new(Node::group(doc.alloc_id(), vec![leaf; side]));
            let mut mask = vectorcraft_doc::OpacityMask::new(Node::group(doc.alloc_id(), vec![row; side]), true);
            mask.linked = false;
            let mut sliced = square(&mut doc);
            let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            sliced.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
            sliced.extras_mut().mask = Some(Box::new(mask));
            doc.symbols.push(Symbol { name: "Sliced".into(), art: Arc::new(sliced), dynamic: false });
            doc.set_symbol_nine_slice("Sliced", Some(vectorcraft_doc::SymbolNineSlice::default()));
            let xf = Affine::scale_non_uniform(2.0, 1.5);
            assert_eq!(doc.place_symbol_art("Sliced", &doc.symbols[0].art, xf).is_some(), complete, "side {side}");
            let holder = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf });
            doc.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(holder), dynamic: false });
            let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
            text.runs.push(TextRun::inline(InlineArt::new("Holder"), CharStyle::default()));
            let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
            assert!(reshape(Some(&doc), &n, None).is_some(), "side {side}");
            assert_eq!(reshape_with_complete_inlines(Some(&doc), &n, None).is_some(), complete, "side {side}");
            // Leaving the instance out does not use up a placement limit, so the rest is still drawn.
            let mut left = 16_000_000;
            let drawn = vectorcraft_doc::live::with_placement_work(&mut left, || (outline_art(Some(&doc), &n, None).is_some(), 0));
            assert!(drawn.is_some_and(|(drawn, _)| drawn), "side {side}, {left} left");
        }
    }

    /// The pieces that 9-slice guides cut an instance in an inline graphic into are reserved before
    /// the art is cut, so a graphic whose art fits in the placement limit but whose pieces do not is
    /// left out. For a writer that does not clip, each object of the art stays one piece.
    #[test]
    fn nine_slice_pieces_in_an_inline_graphic_are_reserved_before_they_are_made() {
        use vectorcraft_doc::color::{Gradient, GradientPaint, Paint};
        for (guides, clips, limit, graphics) in [(false, true, 500, 1), (true, true, 500, 0), (true, true, 65_536, 1), (true, false, 500, 1)] {
            let mut doc = Document::new(100.0, 100.0);
            // The guides cut a square with a gradient into nine clip groups.
            let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let square = Arc::new(Node::path(doc.alloc_id(), square, Appearance::basic(gradient, Paint::None, 0.0)));
            let many = Node::group(doc.alloc_id(), vec![square; 120]);
            doc.symbols.push(Symbol { name: "Many".into(), art: Arc::new(many), dynamic: false });
            doc.set_symbol_nine_slice("Many", guides.then(vectorcraft_doc::SymbolNineSlice::default));
            let xf = Affine::scale_non_uniform(2.0, 1.5);
            if guides {
                let most = doc.symbol_slice_map("Many", xf).unwrap().most_placed(&doc.symbols[0].art, &doc);
                assert!((501..60_000).contains(&most), "{most} pieces");
            }
            let holder = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Many".into(), xf });
            doc.symbols.push(Symbol { name: "Holder".into(), art: Arc::new(holder), dynamic: false });
            let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
            text.runs.push(TextRun::inline(InlineArt::new("Holder"), CharStyle::default()));
            let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            let (mut left, mut placed) = (limit, 0);
            let outlined = || outline_art(Some(&doc), &n, None).unwrap();
            vectorcraft_doc::live::with_placement_work(&mut left, || {
                let art = if clips { outlined() } else { crate::without_slice_clips(outlined) };
                each_inline(&art, &mut |_| placed += 1);
                ((), 0)
            });
            assert_eq!(placed, graphics, "guides: {guides}, clips: {clips}, limit: {limit}, {left} left");
        }
    }

    /// Symbols nested past [`vectorcraft_doc::depth::MAX_DEPTH`] in an inline graphic leave a live
    /// instance that the type's effects do not reshape, so the art is not complete.
    #[test]
    fn an_inline_instance_past_the_symbol_depth_limit_is_incomplete() {
        let depth = vectorcraft_doc::depth::MAX_DEPTH;
        for (nested, complete) in [(depth, true), (depth + 1, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            doc.symbols.push(Symbol { name: "S0".into(), art: Arc::new(square), dynamic: false });
            for i in 0..nested {
                let kind = NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY };
                let art = Arc::new(Node::new(doc.alloc_id(), kind));
                doc.symbols.push(Symbol { name: format!("S{}", i + 1), art, dynamic: false });
            }
            let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
            text.runs.push(TextRun::inline(InlineArt::new(format!("S{nested}")), CharStyle::default()));
            let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
            let mut live = 0;
            reshape(Some(&doc), &n, None).unwrap().walk(&mut |c| live += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
            assert_eq!(live, usize::from(!complete), "{nested} nested");
            assert_eq!(reshape_with_complete_inlines(Some(&doc), &n, None).is_some(), complete, "{nested} nested");
            assert_eq!(expand_outlined(Some(&doc), &n, None).is_some(), complete, "{nested} nested");
        }
    }

    /// An object in an inline graphic nested too deep for its geometry effect to be applied before
    /// the type's makes the art incomplete.
    #[test]
    fn an_inline_effect_past_the_nesting_limit_is_incomplete() {
        // The graphic and each instance in it are a group, so the last depth leaves the square out.
        let depth = vectorcraft_doc::depth::MAX_DEPTH;
        for (nested, turned, complete) in [(depth - 1, true, true), (depth, false, true), (depth, true, false)] {
            let mut doc = Document::new(100.0, 100.0);
            let mut square = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            if turned {
                square.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 30.0}), visible: true });
            }
            doc.symbols.push(Symbol { name: "S0".into(), art: Arc::new(square), dynamic: false });
            for i in 0..nested {
                let kind = NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY };
                let art = Arc::new(Node::new(doc.alloc_id(), kind));
                doc.symbols.push(Symbol { name: format!("S{}", i + 1), art, dynamic: false });
            }
            let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
            text.runs.push(TextRun::inline(InlineArt::new(format!("S{nested}")), CharStyle::default()));
            let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
            assert!(reshape(Some(&doc), &n, None).is_some(), "{nested} nested, turned: {turned}");
            assert_eq!(reshape_with_complete_inlines(Some(&doc), &n, None).is_some(), complete, "{nested} nested, turned: {turned}");
            assert_eq!(expand_outlined(Some(&doc), &n, None).is_some(), complete, "{nested} nested, turned: {turned}");
        }
    }

    /// An object in an inline graphic, or in a clipping path in it, that the member limit leaves with
    /// its geometry effect makes the art incomplete; one without an effect, a hidden one or a guide
    /// does not.
    #[test]
    fn an_inline_effect_past_the_member_limit_is_incomplete() {
        let turn = || Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 30.0}), visible: true };
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        for turned in [false, true] {
            for (case, clips, skipped) in
                [("member", false, false), ("clipping path", true, false), ("hidden member", false, true), ("guide in a clipping path", true, true)]
            {
                let mut changed = square(1);
                match &mut changed.kind {
                    NodeKind::Path { guide, .. } if clips => *guide = skipped,
                    _ => changed.visible = !skipped,
                }
                if turned {
                    changed.appearance.effects.push(turn());
                }
                // The limit stops the walk at the member before `changed`.
                let mut art = if clips {
                    let clip = Node::group(NodeId(2), vec![Arc::new(square(3)), Arc::new(changed)]);
                    let mut clipped = Node::group(NodeId(4), vec![Arc::new(clip), Arc::new(square(5))]);
                    clipped.set_clips(true);
                    clipped
                } else {
                    Node::group(NodeId(4), vec![Arc::new(square(3)), Arc::new(changed)])
                };
                let mut spent = |inline: bool| {
                    let _frame = inline.then(|| InlineFrame::enter().unwrap());
                    with_complete_inlines(|| {
                        crate::group::with_members_spent(|| crate::group::members_as_drawn(None, &mut art));
                        Some(square(6))
                    })
                    .is_some()
                };
                assert_eq!(spent(true), !turned || skipped, "{case}, turned: {turned}");
                assert!(spent(false), "{case}, turned: {turned}, outside an inline graphic");
            }
        }
    }

    /// The member limit leaves the linked mask of an object in an inline graphic as it was. The art
    /// is incomplete when the mask holds a geometry effect or live art that would be applied, and
    /// complete when only a hidden member or an unlinked mask in it holds one. The root of the mask's
    /// art draws, shown or hidden.
    #[test]
    fn an_inline_mask_past_the_member_limit_is_incomplete_only_with_art_it_draws() {
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let turned = |id| {
            let mut n = square(id);
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"rotate": 30.0}), visible: true });
            n
        };
        let repeat = |id| Node::new(NodeId(id), NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(square(id + 1))], 0.0, 0.0)));
        let hidden = |mut n: Node| {
            n.visible = false;
            n
        };
        let group = |n: Node| Node::group(NodeId(20), vec![Arc::new(n), Arc::new(square(21))]);
        let clipping = |n: Node| {
            let mut g = group(n);
            g.set_clips(true);
            g
        };
        let masked = |art: Node, linked: bool| {
            let mut n = square(30);
            let mut mask = vectorcraft_doc::OpacityMask::new(art, true);
            mask.linked = linked;
            n.extras_mut().mask = Some(Box::new(mask));
            n
        };
        for (case, art, complete) in [
            ("no effect", group(square(1)), true),
            ("effect", group(turned(1)), false),
            ("hidden effect", group(hidden(turned(1))), true),
            ("effect in a hidden group", group(hidden(Node::group(NodeId(2), vec![Arc::new(turned(1))]))), true),
            ("effect on hidden mask art", hidden(turned(1)), false),
            ("effect in hidden mask art", hidden(group(turned(1))), false),
            ("effect on a hidden clipping path", clipping(hidden(turned(1))), false),
            ("live art", group(repeat(1)), false),
            ("hidden live art", group(hidden(repeat(1))), true),
            ("hidden live clipping path", clipping(hidden(repeat(1))), false),
            ("effect in a linked mask", group(masked(turned(1), true)), false),
            ("effect in an unlinked mask", group(masked(turned(1), false)), true),
            ("hidden effect in a linked mask", group(masked(group(hidden(turned(1))), true)), true),
        ] {
            let mut art = Node::group(NodeId(40), vec![Arc::new(masked(art, true))]);
            let _frame = InlineFrame::enter().unwrap();
            let kept = with_complete_inlines(|| {
                crate::group::with_members_spent(|| crate::group::members_as_drawn(None, &mut art));
                Some(square(41))
            });
            assert_eq!(kept.is_some(), complete, "{case}");
        }
    }

    /// The art of type `n` is made whatever the generation limit, and is complete only when the limit
    /// takes its live art.
    fn complete_within_the_generation_limit(doc: &Document, n: &Node, case: &str) {
        for (limit, complete) in [(1, false), (1000, true)] {
            let within = |build: &dyn Fn() -> Option<Node>| vectorcraft_doc::live::with_generation_budget(limit, build).is_some();
            assert!(within(&|| reshape(Some(doc), n, None)), "{case}, limit {limit}");
            assert_eq!(within(&|| reshape_with_complete_inlines(Some(doc), n, None)), complete, "{case}, limit {limit}");
            // Type in perspective without effects or paint of its own does not expand.
            let expands = complete && !geometry_effects(n).is_empty();
            assert_eq!(within(&|| expand_outlined(Some(doc), n, None)), expands, "{case}, limit {limit}");
        }
    }

    /// A live object in the linked opacity mask of a path or image in an inline graphic that makes
    /// more objects than live evaluation takes is left out when the type's effect or perspective
    /// reshapes the mask, so the art is not complete.
    #[test]
    fn inline_live_mask_past_the_generation_limit_is_incomplete() {
        for (case, image, projected) in [("path, effect", false, false), ("path, perspective", false, true), ("image, perspective", true, true)] {
            let square =
                |doc: &mut Document| Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
            let (mut doc, mut n) = type_with_envelope(square);
            let mut masked = square(&mut doc);
            if image {
                masked.kind = NodeKind::Image(Box::new(vectorcraft_doc::ImageObject {
                    key: "k".into(),
                    width: 10,
                    height: 10,
                    xf: Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                }));
            }
            let symbol = doc.symbols.iter_mut().find(|s| s.name == "Envelope").unwrap();
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*symbol.art).clone(), true)));
            symbol.art = Arc::new(masked);
            if projected {
                let projection = [1.0, 0.2, 3.0, 0.1, 1.0, 2.0, 0.001, 0.002, 1.0];
                n.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(projection), ..Default::default() }));
            } else {
                n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 20}), visible: true });
            }
            complete_within_the_generation_limit(&doc, &n, case);
        }
    }
}

#[cfg(test)]
mod inline_member_tests {
    use super::*;
    use vectorcraft_doc::{CharStyle, InlineArt, OpacityMask, Symbol, TextRun};

    fn square(doc: &mut Document, left: f64) -> Arc<Node> {
        Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(left, 0.0, left + 10.0, 10.0)), Appearance::default_art()))
    }

    fn add_symbol(doc: &mut Document, name: &str, art: Node) {
        doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }

    fn instance(doc: &mut Document, symbol: &str) -> Node {
        Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    /// Point type `text` followed by the inline graphics `inlines`.
    fn typed(doc: &mut Document, text: &str, inlines: Vec<InlineArt>) -> Node {
        let mut t = TextObject::point(Point::new(10.0, 28.0), text, CharStyle::default());
        t.runs.extend(inlines.into_iter().map(|inline| TextRun::inline(inline, CharStyle::default())));
        Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)))
    }

    fn arc() -> Effect {
        Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 50}), visible: true }
    }

    /// The art of the only inline graphic in `art`, type's outlines.
    fn graphic(art: &Node) -> Node {
        let mut found = None;
        each_inline(art, &mut |g| found = Some(g.clone()));
        found.expect("the graphic is drawn")
    }

    /// The most anchors of one path in `n`.
    fn most_anchors(n: &Node) -> usize {
        let mut most = 0;
        n.walk(&mut |c| {
            if let NodeKind::Path { path, .. } = &c.kind {
                most = most.max(path.anchor_count());
            }
        });
        most
    }

    /// A Warp effect on type bends its letters and the graphics it can bend. A graphic with an
    /// image whose linked mask the Warp cannot bend keeps its shape and its mask, and Expand
    /// Appearance leaves that type as it is. A linked mask, clipping path, or fill on an
    /// ancestor keeps the whole art in its original shape.
    #[test]
    fn a_graphic_with_a_masked_image_keeps_its_shape_while_the_letters_warp() {
        let mut doc = Document::new(100.0, 100.0);
        let pixels =
            ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(pixels)));
        let mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        image.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let masked = Node::group(doc.alloc_id(), vec![Arc::new(image)]);
        add_symbol(&mut doc, "Masked", masked);
        let plain = (*square(&mut doc, 0.0)).clone();
        add_symbol(&mut doc, "Plain", plain);
        for (symbol, expands) in [("Plain", true), ("Masked", false)] {
            let mut n = typed(&mut doc, "O", vec![InlineArt::new(symbol)]);
            let flat = outline_art(Some(&doc), &n, None).unwrap();
            n.appearance.effects.push(arc());
            let art = reshape(Some(&doc), &n, None).unwrap();
            let letters = |art: &Node| letter_bounds(art, Node::geometric_bounds);
            assert!(letters(&flat).is_some());
            assert_ne!(letters(&art), letters(&flat), "{symbol}: the letters warp");
            assert_eq!(expand_outlined(Some(&doc), &n, None).is_some(), expands, "{symbol}");
            assert_eq!(reshape_with_complete_inlines(Some(&doc), &n, None).is_some(), expands, "{symbol}");
            if !expands {
                let (kept, was) = (graphic(&art), graphic(&flat));
                assert_eq!(kept.geometric_bounds(), was.geometric_bounds());
                let mut masks = 0;
                kept.walk(&mut |c| masks += usize::from(c.extras().mask.as_ref().is_some_and(|m| m.linked)));
                assert_eq!(masks, 1, "the image keeps its mask");
                // Under a linked mask of a group around the type, which the Warp would bend, the
                // whole art keeps its shape, so the mask stays on the graphic.
                let mut masked = flat.clone();
                let mask = square(&mut doc, 0.0);
                masked.extras_mut().mask = Some(Box::new(OpacityMask::new((*mask).clone(), true)));
                let mut outlines = Node::group(doc.alloc_id(), vec![Arc::new(masked)]);
                let warp = arc();
                INLINES_DROPPED.set(false);
                reshape_leaves_checked(&mut outlines, &[&warp], &[], Budget::EFFECTS, (false, false, ArtOf::Type), Some(&doc), None);
                assert!(INLINES_DROPPED.get(), "the graphic is reported as left as it was");
                assert_eq!(letters(&outlines), letters(&flat), "the letters keep their shape");
                assert_eq!(graphic(&outlines).geometric_bounds(), was.geometric_bounds());
                let kept_mask = &outlines.children().unwrap()[0].extras().mask.as_ref().unwrap().art;
                assert_eq!(kept_mask.geometric_bounds(), mask.geometric_bounds());

                let mut painted = flat.clone();
                painted.appearance = Appearance::default_art().into();
                let wrapped = Node::group(doc.alloc_id(), vec![Arc::new(painted.clone())]);
                for mut outlines in [painted, wrapped] {
                    INLINES_DROPPED.set(false);
                    reshape_leaves_checked(&mut outlines, &[&warp], &[], Budget::EFFECTS, (false, false, ArtOf::Type), Some(&doc), None);
                    assert!(INLINES_DROPPED.get(), "the graphic is reported as left as it was");
                    assert_eq!(letters(&outlines), letters(&flat), "the letters under a painted group keep their shape");
                    assert_eq!(graphic(&outlines).geometric_bounds(), was.geometric_bounds());
                }

                let mut clip = square(&mut doc, 0.0);
                Arc::make_mut(&mut clip).set_clipping_path(true);
                let mut outlines = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![clip.clone(), Arc::new(flat)], clip: true });
                INLINES_DROPPED.set(false);
                reshape_leaves_checked(&mut outlines, &[&warp], &[], Budget::EFFECTS, (false, false, ArtOf::Type), Some(&doc), None);
                assert!(INLINES_DROPPED.get(), "the graphic is reported as left as it was");
                assert_eq!(graphic(&outlines).geometric_bounds(), was.geometric_bounds(), "the graphic keeps its shape");
                let kept_clip = &outlines.children().unwrap()[0];
                assert_eq!(most_anchors(kept_clip), most_anchors(&clip), "the clipping path keeps its shape");
                assert_eq!(kept_clip.geometric_bounds(), clip.geometric_bounds());
            }
        }
    }

    /// A live object in an inline graphic keeps the geometry effects of its own when the graphic
    /// is drawn with the type.
    #[test]
    fn a_live_object_in_a_graphic_keeps_its_own_effects() {
        let mut doc = Document::new(100.0, 100.0);
        let keys = vec![square(&mut doc, 0.0), square(&mut doc, 30.0)];
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Default::default() });
        let mut bent = blend.clone();
        bent.appearance.effects.push(arc());
        add_symbol(&mut doc, "Blend", blend);
        add_symbol(&mut doc, "Bent blend", bent);
        let anchors = |doc: &mut Document, symbol: &str| {
            let n = typed(doc, "H", vec![InlineArt::new(symbol)]);
            most_anchors(&graphic(&outline_art(Some(doc), &n, None).unwrap()))
        };
        let (plain, bent) = (anchors(&mut doc, "Blend"), anchors(&mut doc, "Bent blend"));
        assert!(plain > 0);
        assert!(bent > plain, "the Warp bends the blend's paths: {bent} anchors, {plain} without it");

        // So it does in an instance whose Transform effect's copies carry the shadow of its fill,
        // also with a Transform effect without copies before that effect.
        let effect = |id: &str, params: serde_json::Value| Effect { id: id.into(), params, visible: true };
        let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
        let moved = effect("distort.transform", serde_json::json!({"moveH": 5}));
        for (name, before) in [("Copies", vec![]), ("Moved copies", vec![moved])] {
            let mut copied = instance(&mut doc, "Bent blend");
            let at = before.len();
            copied.appearance.effects = before;
            copied.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveV": 40, "copies": 1})));
            let fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::None);
            copied.appearance.items.push(AppearanceItem::Fill(vectorcraft_doc::FillLayer { effects: vec![shadow()], ..fill }));
            assert_eq!(copied_raster_at(&copied), Some(at), "{name}");
            add_symbol(&mut doc, name, copied);
            assert_eq!(anchors(&mut doc, name), bent, "{name}: each copy keeps the blend's Warp");

            let n = typed(&mut doc, "H", vec![InlineArt::new(name)]);
            let whole = with_complete_inlines(|| outline_art(Some(&doc), &n, None));
            let art = graphic(&whole.unwrap_or_else(|| panic!("{name}: nothing is left out of the graphic")));
            let (mut fills, mut shadows) = (0, 0);
            art.walk(&mut |c| {
                for item in c.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_)) && crate::paints(i)) {
                    fills += 1;
                    shadows += usize::from(item.effects().iter().any(|e| e.visible && e.id == "stylize.dropShadow"));
                }
            });
            assert!(fills > 0 && shadows == fills, "{name}: {shadows} of {fills} fills carry the shadow");
        }
    }

    /// The geometry effects of a symbol instance in an inline graphic reshape the art of the
    /// instances in its symbol as they reshape the symbol's own paths.
    #[test]
    fn an_instance_effect_in_a_graphic_reaches_nested_instances() {
        let mut doc = Document::new(100.0, 100.0);
        let inner = (*square(&mut doc, 0.0)).clone();
        add_symbol(&mut doc, "Inner", inner);
        let nested = instance(&mut doc, "Inner");
        let nested = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
        add_symbol(&mut doc, "Outer nested", nested);
        // A symbol whose art is an instance of another, with no group around it.
        let root = instance(&mut doc, "Inner");
        add_symbol(&mut doc, "Outer root", root);
        let flat = Node::group(doc.alloc_id(), vec![square(&mut doc, 0.0)]);
        add_symbol(&mut doc, "Outer flat", flat);
        for (holder, outer) in [("Holder nested", "Outer nested"), ("Holder root", "Outer root"), ("Holder flat", "Outer flat")] {
            let mut bent = instance(&mut doc, outer);
            bent.appearance.effects.push(arc());
            add_symbol(&mut doc, holder, bent);
        }
        let drawn = |doc: &mut Document, symbol: &str| {
            let n = typed(doc, "H", vec![InlineArt::new(symbol)]);
            graphic(&outline_art(Some(doc), &n, None).unwrap())
        };
        let flat = drawn(&mut doc, "Holder flat");
        assert!(most_anchors(&flat) > 4, "the Warp bends the square");
        for holder in ["Holder nested", "Holder root"] {
            let nested = drawn(&mut doc, holder);
            assert_eq!(most_anchors(&nested), most_anchors(&flat), "{holder}");
            assert_eq!(nested.geometric_bounds(), flat.geometric_bounds(), "{holder}");
            let mut instances = 0;
            nested.walk(&mut |c| instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
            assert_eq!(instances, 0, "{holder}");
        }
    }

    /// A nested symbol taking just over half the symbol art allowance still draws through a
    /// wrapper with a Warp effect on its instance.
    #[test]
    fn nested_symbol_art_in_a_graphic_counts_once() {
        let mut doc = Document::new(100.0, 100.0);
        let squares = SYMBOL_ART_MAX_NODES as usize / 2 + 1;
        let many = (0..squares).map(|_| square(&mut doc, 0.0)).collect();
        let many = Node::group(doc.alloc_id(), many);
        add_symbol(&mut doc, "Many", many);
        let nested = instance(&mut doc, "Many");
        let wrapper = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
        add_symbol(&mut doc, "Wrapper", wrapper);
        let mut holder = instance(&mut doc, "Wrapper");
        holder.appearance.effects.push(arc());
        add_symbol(&mut doc, "Holder", holder);

        let n = typed(&mut doc, "H", vec![InlineArt::new("Holder")]);
        let art = outline_art(Some(&doc), &n, None).unwrap();
        let mut graphics = 0;
        each_inline(&art, &mut |_| graphics += 1);
        assert_eq!(graphics, 1);
        let mut instances = 0;
        art.walk(&mut |c| instances += usize::from(matches!(c.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(instances, 0);
        let mut paths = 0;
        graphic(&art).walk(&mut |c| paths += usize::from(matches!(c.kind, NodeKind::Path { .. })));
        assert_eq!(paths, squares);
    }

    /// The art of an image with an effect of its own in a live object of a graphic counts once toward the
    /// total around the type, also when the live object is drawn a second time because its Warp cannot
    /// bend the mask of the image beside it.
    #[test]
    fn placed_art_in_a_live_object_of_a_graphic_that_is_drawn_again_counts_once() {
        let mut doc = Document::new(100.0, 100.0);
        let image = |doc: &mut Document| {
            let pixels =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            Node::new(doc.alloc_id(), NodeKind::Image(Box::new(pixels)))
        };
        let mut masked = image(&mut doc);
        let mask = (*square(&mut doc, 0.0)).clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        let mut offset = image(&mut doc);
        offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true });
        let made = own_effects_art(Some(&doc), &offset).unwrap().count_with_masks() as u64;
        assert!(made > 0);
        let members = Node::group(doc.alloc_id(), vec![Arc::new(masked), Arc::new(offset)]);
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(members)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        // A Repeater whose boundary's effects distort its copies takes those effects before its Warp.
        let mut distorted = vectorcraft_doc::RepeatSpec::repeater(grid.source.clone(), square(&mut doc, 0.0));
        let vectorcraft_doc::RepeatKind::Repeater(spec) = &mut distorted.kind else { panic!("a Repeater") };
        spec.distorted = true;
        let moved = Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 20}), visible: true };
        spec.boundary_distortion = Some(Box::new(vectorcraft_doc::repeater::BoundaryDistortion { outline: None, effects: vec![moved] }));

        for (what, spec) in [("grid", grid), ("distorted Repeater", distorted)] {
            let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            // Each copy holds both images.
            let mut images = 0_u64;
            crate::expanded_live_group(Some(&doc), &repeat).walk(&mut |c| images += u64::from(matches!(c.kind, NodeKind::Image(_))));
            assert!(images >= 2, "{what}: {images} images");
            repeat.appearance.effects.push(arc());

            let frame = InlineFrame::enter().unwrap();
            INLINES_DROPPED.set(false);
            let _total = crate::group::PlacedTotal::enter();
            let (before, _) = crate::group::PlacedTotal::placed();
            assert!(live_effects_as_drawn(Some(&doc), &mut repeat, &outline_text, &SymbolNodes::default(), &frame, true), "{what}");
            assert!(INLINES_DROPPED.replace(false), "{what}: the Warp cannot bend the mask");
            assert_eq!(crate::group::PlacedTotal::placed().0 - before, images / 2 * made, "{what}");
        }
    }

    /// The images in the repeats with effects of an inline graphic share one total, whether a group or a
    /// repeat without effects holds the repeats: with room for the art of one image, the other keeps its
    /// own effect and the graphic is reported as incomplete.
    #[test]
    fn the_images_in_the_live_objects_of_a_graphic_share_one_total() {
        let mut doc = Document::new(100.0, 100.0);
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let one_cell = |doc: &mut Document, source: Node| {
            let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 0.0, 0.0);
            if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
                (*rows, *cols) = (1, 1);
            }
            Node::new(doc.alloc_id(), NodeKind::Repeat(grid))
        };
        let image = |doc: &mut Document| {
            let pixels =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            let mut n = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(pixels)));
            n.appearance.effects.push(effect("path.offsetPath", serde_json::json!({"offset": 2})));
            n
        };
        let mut repeats = vec![];
        for _ in 0..2 {
            let image = image(&mut doc);
            let mut repeat = one_cell(&mut doc, image);
            repeat.appearance.effects.push(effect("distort.transform", serde_json::json!({"scaleH": 50, "scaleV": 50})));
            repeats.push(Arc::new(repeat));
        }
        let one = image(&mut doc);
        let nodes = image_art_nodes(&one);
        let made = own_effects_art(Some(&doc), &one).unwrap().count_with_masks() as u64;
        assert!(nodes > 0);
        let group = Node::group(doc.alloc_id(), repeats);
        let plain = one_cell(&mut doc, group.clone());
        add_symbol(&mut doc, "Group", group);
        add_symbol(&mut doc, "Repeat", plain);
        for symbol in ["Group", "Repeat"] {
            let n = typed(&mut doc, "H", vec![InlineArt::new(symbol)]);
            // How many images are drawn, and how many geometry effects are left on objects.
            let left = |room: u64| {
                let art = graphic(&crate::group::starting_with_placed_room(room, || outline_art(Some(&doc), &n, None)).unwrap());
                let (mut images, mut effects) = (0, 0);
                art.walk(&mut |c| {
                    images += usize::from(matches!(c.kind, NodeKind::Image(_)));
                    effects += geometry_effects(c).len();
                });
                (images, effects)
            };
            assert_eq!(left(SYMBOL_ART_MAX_NODES), (2, 0), "{symbol}: room for both");
            INLINES_DROPPED.set(false);
            assert_eq!(left(made.max(nodes) + nodes - 1), (2, 1), "{symbol}: room for one");
            assert!(INLINES_DROPPED.replace(false), "{symbol}: the graphic is incomplete");
        }
    }

    /// The art of an instance with an effect of its own, in a live object of a graphic in another
    /// symbol, counts once toward an export's limit on nested symbol art, also when the live object is
    /// drawn a second time because its Warp cannot bend the mask of the image beside it.
    #[test]
    fn nested_symbol_art_in_a_live_object_that_is_drawn_again_counts_once() {
        let counted = |with_mask: bool| {
            let mut doc = Document::new(100.0, 100.0);
            let inner = square(&mut doc, 0.0);
            let inner = Node::group(doc.alloc_id(), vec![inner]);
            add_symbol(&mut doc, "Inner", inner);
            let mut offset = instance(&mut doc, "Inner");
            offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 2}), visible: true });
            let pixels =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            let mut image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(pixels)));
            if with_mask {
                let mask = (*square(&mut doc, 0.0)).clone();
                image.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            }
            let members = Node::group(doc.alloc_id(), vec![Arc::new(image), Arc::new(offset)]);
            let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(members)], 0.0, 0.0);
            if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
                (*rows, *cols) = (1, 1);
            }
            let mut repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
            repeat.appearance.effects.push(arc());

            let frame = InlineFrame::enter().unwrap();
            INLINES_DROPPED.set(false);
            let _total = crate::group::PlacedTotal::enter();
            let (drawn, counted) = crate::bake::counting_nested(|| {
                crate::group::in_symbols(&["Outer".to_string()], || {
                    live_effects_as_drawn(Some(&doc), &mut repeat, &outline_text, &SymbolNodes::default(), &frame, true)
                })
            });
            assert!(drawn);
            assert_eq!(INLINES_DROPPED.replace(false), with_mask, "the Warp cannot bend the mask");
            counted
        };
        let once = counted(false);
        assert!(once.0 > 0 && once.1 == 0, "{once:?}");
        assert_eq!(counted(true), once);
    }

    /// The opacity mask art of a nested symbol counts against the allowance of the graphic that
    /// holds it, so copies of the symbol share one limit.
    #[test]
    fn nested_mask_art_in_a_graphic_counts_against_the_graphic() {
        let mut doc = Document::new(100.0, 100.0);
        let squares = (0..3).map(|_| square(&mut doc, 0.0)).collect();
        let mask = Node::group(doc.alloc_id(), squares);
        let mut masked = (*square(&mut doc, 0.0)).clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        add_symbol(&mut doc, "Masked", masked);
        let nested = instance(&mut doc, "Masked");
        let holder = Node::group(doc.alloc_id(), vec![Arc::new(nested)]);
        add_symbol(&mut doc, "Holder", holder);
        let holder = instance(&mut doc, "Holder");

        let symbols = doc.symbol_boxes();
        let (nodes, shown) = (SymbolNodes::default(), RefCell::new(vec![]));
        let frame = InlineFrame::enter().unwrap();
        let member = |m: &Node| inline_member_art(&symbols, m, &nodes, &shown, &frame);
        let art = art_of(Some(&doc), Some(&doc), &holder, &member, (&nodes, &[]), InstanceEffects::InArt).unwrap();
        let masks = art.count_with_masks() - art.count();
        assert!(masks >= 4, "the group and its three squares are in the drawn mask, not {masks} objects");
        assert_eq!(nodes.count(), art.count_with_masks() as u64);
    }

    /// Expand Appearance leaves type as it is when a nested symbol in an inline graphic cannot
    /// be resolved before the enclosing instance's effects run.
    #[test]
    fn a_missing_nested_symbol_in_a_graphic_prevents_expansion() {
        let mut doc = Document::new(100.0, 100.0);
        let missing = instance(&mut doc, "Missing");
        let children = vec![square(&mut doc, 0.0), Arc::new(missing)];
        let outer = Node::group(doc.alloc_id(), children);
        add_symbol(&mut doc, "Outer", outer);
        let mut holder = instance(&mut doc, "Outer");
        holder.appearance.effects.push(arc());
        add_symbol(&mut doc, "Holder", holder);
        let mut n = typed(&mut doc, "H", vec![InlineArt::new("Holder")]);
        n.appearance.effects.push(arc());
        let art = reshape(Some(&doc), &n, None).unwrap();
        assert!(graphic(&art).geometric_bounds().is_some(), "the available artwork is drawn");
        assert!(expand_outlined(Some(&doc), &n, None).is_none());
        assert!(reshape_with_complete_inlines(Some(&doc), &n, None).is_none());
    }

    /// A symbol whose art is a live object with geometry effects of its own that holds an instance
    /// of the same symbol is drawn once in an inline graphic, with the recursive instance removed.
    #[test]
    fn a_live_object_holding_its_own_symbol_in_a_graphic_is_drawn_once() {
        let mut doc = Document::new(100.0, 100.0);
        let square = square(&mut doc, 30.0);
        let square_id = square.id;
        let keys = vec![Arc::new(instance(&mut doc, "Loop")), square];
        let mut blend = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Default::default() });
        blend.appearance.effects.push(arc());
        add_symbol(&mut doc, "Loop", blend);
        let looped = instance(&mut doc, "Loop");
        add_symbol(&mut doc, "Holder", looped);
        for symbol in ["Holder", "Loop"] {
            let n = typed(&mut doc, "H", vec![InlineArt::new(symbol)]);
            let art = outline_art(Some(&doc), &n, None).unwrap();
            let graphic = graphic(&art);
            assert!(graphic.geometric_bounds().is_some(), "{symbol}: the available artwork is drawn");
            let (mut instances, mut paths) = (0, 0);
            graphic.walk(&mut |c| {
                instances += usize::from(matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Loop"));
                paths += usize::from(c.id == square_id && matches!(c.kind, NodeKind::Path { .. }));
            });
            assert_eq!(instances, 0, "{symbol}: the recursive instance is removed");
            assert_eq!(paths, 1, "{symbol}: the square is drawn once");
        }
    }

    /// Projecting type's outlines splits the letters' curves by the letters' size, however large or
    /// raised its inline graphics are.
    #[test]
    fn a_raised_graphic_does_not_coarsen_projected_letters() {
        let mut doc = Document::new(100.0, 100.0);
        let plain = (*square(&mut doc, 0.0)).clone();
        add_symbol(&mut doc, "Plain", plain);
        let h = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.002, 0.0, 1.0]]);
        let letter_anchors = |doc: &mut Document, inline: InlineArt| {
            let n = typed(doc, "O", vec![inline]);
            let mut art = outline_art(Some(doc), &n, None).unwrap();
            project_leaves(&mut art, &h, None);
            let mut anchors = 0;
            for_each_letter(&mut art, &mut |leaf| anchors += leaf_geometry(leaf).map_or(0, |(path, _)| path.anchor_count()));
            anchors
        };
        let low = letter_anchors(&mut doc, InlineArt::new("Plain"));
        let raised = letter_anchors(&mut doc, InlineArt { baseline_shift: 2000.0, ..InlineArt::new("Plain") });
        assert!(low > 0);
        assert_eq!(raised, low);
    }
}

#[cfg(test)]
mod copy_measure_tests {
    use super::*;

    /// Art evaluated apart goes on with the steps taken to compare raised copies and with the size of the
    /// art given to them, and what it adds or refuses holds after it.
    #[test]
    fn art_evaluated_apart_shares_the_limits_on_raised_copies() {
        let nodes = SymbolNodes::default();
        nodes.compared.set(5);
        assert!(nodes.charge_copies(SYMBOL_ART_MAX_NODES - 1));
        nodes.apart(|inner| {
            assert_eq!(inner.compared.replace(7), 5);
            assert!(inner.charge_copies(1));
        });
        assert_eq!((nodes.compared.get(), nodes.copied.get(), nodes.refused_copies()), (7, SYMBOL_ART_MAX_NODES, false));
        assert!(!nodes.apart(|inner| inner.charge_copies(1)));
        assert!(nodes.refused_copies());
    }

    /// The symbol art made to count the anchors of a blend's steps stays within one limit for all of
    /// them, and blends whose steps fit are drawn as they are without a limit on copies.
    #[test]
    fn counting_the_copies_of_symbols_has_one_limit() {
        // Art without anchors, so that the room for anchors never stops the steps.
        let symbol = Node::group(NodeId(1), (2..11).map(|id| Arc::new(Node::group(NodeId(id), vec![]))).collect());
        let objects = symbol.count_with_masks() as u64;
        let made = Cell::new(0_u64);
        let outline = |n: &Node| {
            matches!(n.kind, NodeKind::SymbolInstance { .. }).then(|| {
                made.set(made.get() + 1);
                symbol.clone()
            })
        };
        let key = |id: u64, x: f64| Arc::new(Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((x, 0.0)) }));
        let blend = |steps: u32| {
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(steps), ..Default::default() };
            Arc::new(Node::new(NodeId(20), NodeKind::Blend { children: vec![key(21, 0.0), key(22, 300.0)], spec: Box::new(spec) }))
        };
        // How many times the symbol's art is made, and whether copies are left out, with room for the
        // art of `most` instances.
        let drawn = |art: &Arc<Node>, most: u64| {
            let nodes = SymbolNodes::default();
            nodes.restart_with(most * objects);
            made.set(0);
            let group = Node::group(NodeId(30), vec![art.clone()]);
            let (out, copies) = vectorcraft_doc::live::with_copy_room(1_000_000, || evaluated_with(None, None, &group, &outline, &nodes));
            (made.get(), copies.cut, out.count())
        };
        // Two keys and two steps, each step made once to count it and once to draw it.
        let (times, cut, count) = drawn(&blend(2), 1000);
        assert_eq!((times, cut), (6, false));
        let free = evaluated_with(None, None, &Node::group(NodeId(30), vec![blend(2)]), &outline, &SymbolNodes::default());
        assert_eq!(count, free.count());
        // GUARDS: the art of every step was made to count it, however many there were. In a repeat, the
        // blends in all instances share the limit.
        let square = Node::path(NodeId(41), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![blend(200), Arc::new(square)], 0.0, 0.0));
        for art in [blend(200), Arc::new(Node::new(NodeId(40), repeat))] {
            let (times, cut, _) = drawn(&art, 10);
            assert!(cut && times < 100, "the symbol's art was made {times} times");
        }
    }
}

#[cfg(test)]
mod row_effect_transfer_tests {
    use super::*;

    #[test]
    fn print_row_art_keeps_art_clipped_by_outlined_members_of_a_type_mask() {
        use vectorcraft_doc::EnvelopeKind;

        let doc = Document::new(100.0, 100.0);
        let square = |id, size| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), Appearance::default_art()));
        let text = TextObject::point(Point::ZERO, "", Default::default());
        let text = Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))));
        let mut mask = Node::group(NodeId(3), vec![square(1, 10.0), text]);
        mask.extras_mut().clip_pieces = true;
        let clipped = square(4, 20.0);
        let mut art = Node::group(NodeId(5), vec![Arc::new(mask), clipped.clone()]);
        art.set_clips(true);
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 5.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = Node::new(
            NodeId(6),
            NodeKind::Envelope {
                content: vec![Arc::new(art)],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: Default::default(),
                frame: Box::new(Affine::IDENTITY),
            },
        );
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        let outline = |n: &Node, _, _, _| Some(Node::group(n.id, vec![]));
        let result = evaluate_row_art(&envelope, transfer.print_transfer(&|_| true, &outline)).unwrap();
        let mut kept = false;
        result.walk(&mut |n| kept |= n.clips() && n.children().unwrap().iter().skip(1).any(|c| c.id == clipped.id));
        assert!(kept);
    }

    #[test]
    fn print_clip_preflight_outlines_only_type_needed_to_check_the_region() {
        let text = |id| Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "", Default::default())))));
        let mut hidden = text(1);
        Arc::make_mut(&mut hidden).visible = false;
        let mut nested = Node::group(NodeId(4), vec![text(2), text(3)]);
        nested.set_clips(true);
        let mut mask = Node::group(NodeId(7), vec![hidden, Arc::new(nested), text(5), text(6)]);
        mask.extras_mut().clip_pieces = true;

        let outlined = RefCell::new(vec![]);
        let outline = |n: &Node| {
            outlined.borrow_mut().push(n.id);
            if n.id == NodeId(2) {
                Some(Node::group(n.id, vec![]))
            } else {
                Some(Node::path(n.id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default()))
            }
        };
        assert_eq!(type_reveals_clip(&mask, &outline), Some(true));
        assert_eq!(outlined.borrow().as_slice(), &[NodeId(2), NodeId(5)]);

        let source = Node::new(NodeId(8), NodeKind::Text(Box::new(TextObject::point(Point::ZERO, "A", Default::default()))));
        let repeat = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(source)], 5.0, 5.0);
        let repeat = Arc::new(Node::new(NodeId(9), NodeKind::Repeat(repeat)));
        let mut mask = Node::group(NodeId(10), vec![text(2), repeat]);
        mask.extras_mut().clip_pieces = true;

        outlined.borrow_mut().clear();
        assert_eq!(type_reveals_clip(&mask, &outline), Some(true));
        assert_eq!(outlined.borrow().as_slice(), &[NodeId(2), NodeId(8)], "the type in the repeat counts");
    }

    #[test]
    fn print_row_art_reserves_live_clipping_geometry() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let doc = Document::new(100.0, 100.0);
        let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(8), ..Default::default() });
        let mut clip = Node::new(NodeId(3), NodeKind::Blend { children: vec![key(1, 0.0), key(2, 20.0)], spec });
        clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
        let art = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clip), key(4, 5.0)], clip: true });
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);

        // Two keys, eight steps and one resulting clipping path fit in the larger allowance.
        for budget in [2_usize, 11] {
            let remaining = Cell::new(budget);
            let reserve = |nodes| {
                let Some(left) = remaining.get().checked_sub(nodes) else { return false };
                remaining.set(left);
                true
            };
            let result = evaluate_row_art(&art, transfer.print_transfer(&reserve, &|_, _, _, _| None));
            if budget == 2 {
                assert!(result.is_none(), "the intermediate blend steps exceed the print allowance");
            } else {
                let result = result.unwrap();
                let path = result.children().unwrap()[0].path_data().unwrap();
                assert!(!path.is_empty(), "affordable live clipping geometry becomes a path");
                assert_eq!(remaining.get(), 0, "each blend member and the resulting path consume the allowance once");
            }
        }
    }

    #[test]
    fn print_row_art_reserves_live_members_under_clipping_group_effects() {
        use craft_geom::Shape;
        use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

        let doc = Document::new(100.0, 100.0);
        let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(32), ..Default::default() });
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![key(1, 0.0), key(2, 20.0)], spec });
        let mut group = Node::group(NodeId(4), vec![Arc::new(blend)]);
        group.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
        let mut repeat = RepeatSpec::grid(vec![Arc::new(group)], 20.0, 20.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 1);
        let clip = Node::new(NodeId(5), NodeKind::Repeat(repeat));
        let (expected, _) = crate::clip_outline(&clip).unwrap();
        let art = Node::new(NodeId(7), NodeKind::Group { children: vec![Arc::new(clip), key(6, 5.0)], clip: true });
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);

        // The smaller allowance holds the repeat's source but not the generated blend steps.
        for budget in [16_usize, 1000] {
            let remaining = Cell::new(budget);
            let reserve = |nodes| {
                let Some(left) = remaining.get().checked_sub(nodes) else { return false };
                remaining.set(left);
                true
            };
            let result = evaluate_row_art(&art, transfer.print_transfer(&reserve, &|_, _, _, _| None));
            if budget == 16 {
                assert!(result.is_none(), "blend steps under the group effect exceed the print allowance");
            } else {
                let result = result.unwrap();
                let clip = &result.children().unwrap()[0];
                assert!(clip.path_data().is_some(), "affordable live clipping geometry becomes a path");
                let (actual, _) = crate::clip_outline(clip).unwrap();
                let (p, q) = (actual.bounding_box(), expected.bounding_box());
                assert!([p.x0 - q.x0, p.y0 - q.y0, p.x1 - q.x1, p.y1 - q.y1].iter().all(|d| d.abs() < 1e-3));
                assert!((actual.area().abs() - expected.area().abs()).abs() < 0.1);
            }
        }
    }

    #[test]
    fn print_row_art_skips_art_behind_nested_clipping_members_under_group_effects() {
        use craft_geom::Shape;
        use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

        let doc = Document::new(100.0, 100.0);
        let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() });
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![key(1, 0.0), key(2, 20.0)], spec });
        let nested = Node::new(NodeId(5), NodeKind::Group { children: vec![key(4, 0.0), Arc::new(blend)], clip: true });
        let single_copy = |id, source| {
            let mut repeat = RepeatSpec::grid(vec![Arc::new(source)], 20.0, 20.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
            (*rows, *cols) = (1, 1);
            Node::new(NodeId(id), NodeKind::Repeat(repeat))
        };
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        // Unite takes the art behind the clipping path too, so that art stays under it.
        let clipped = Node::new(NodeId(11), NodeKind::Group { children: vec![key(4, 0.0), key(12, 5.0)], clip: true });
        let mut united = Node::group(NodeId(13), vec![Arc::new(clipped)]);
        united.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        let members = [(nested.clone(), 10.0), (single_copy(6, nested), 10.0), (united.clone(), 15.0), (single_copy(6, united), 15.0)];
        for (member, width) in members {
            let mut group = Node::group(NodeId(7), vec![Arc::new(member)]);
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
            let clip = single_copy(8, group);
            let (expected, _) = crate::clip_outline(&clip).unwrap();
            let art = Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(clip), key(9, 5.0)], clip: true });
            let remaining = Cell::new(100_usize);
            let reserve = |nodes| {
                let Some(left) = remaining.get().checked_sub(nodes) else { return false };
                remaining.set(left);
                true
            };
            let result = evaluate_row_art(&art, transfer.print_transfer(&reserve, &|_, _, _, _| None)).unwrap();
            let clip = &result.children().unwrap()[0];
            assert!(clip.path_data().is_some());
            let (actual, _) = crate::clip_outline(clip).unwrap();
            let (p, q) = (actual.bounding_box(), expected.bounding_box());
            for d in [p.x0 - q.x0, p.y0 - q.y0, p.x1 - q.x1, p.y1 - q.y1, q.width() - width] {
                assert!(d.abs() < 1e-3, "{p:?} and {q:?}");
            }
            assert!((actual.area().abs() - expected.area().abs()).abs() < 0.1);
        }
    }

    #[test]
    fn print_row_art_reserves_unvisited_live_members_under_group_effects() {
        use craft_geom::Shape;
        use vectorcraft_doc::{BlendSpacing, BlendSpec, RepeatKind, RepeatSpec};

        let doc = Document::new(100.0, 100.0);
        let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1000), ..Default::default() });
        let blend = Node::new(NodeId(3), NodeKind::Blend { children: vec![key(1, 0.0), key(2, 20.0)], spec });
        let mut hidden = blend.clone();
        hidden.visible = false;
        let members = vec![key(4, 0.0), Arc::new(hidden)];
        let single_copy = |id, source| {
            let mut repeat = RepeatSpec::grid(vec![Arc::new(source)], 20.0, 20.0);
            let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
            (*rows, *cols) = (1, 1);
            Node::new(NodeId(id), NodeKind::Repeat(repeat))
        };
        let nested = single_copy(6, Node::group(NodeId(5), members.clone()));
        let clipped = Node::new(NodeId(7), NodeKind::Group { children: vec![key(4, 0.0), Arc::new(blend)], clip: true });
        let mut united = Node::group(NodeId(8), vec![Arc::new(clipped)]);
        united.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true });
        // Unite leaves out hidden members, so their art is not made.
        let mut united_hidden = Node::group(NodeId(13), members.clone());
        united_hidden.appearance.effects = united.appearance.effects.clone();
        // A hidden member of a group with its own effect counts in the box that effect scales about.
        let mut far = (*key(14, 40.0)).clone();
        far.visible = false;
        let mut scaled = Node::group(NodeId(15), vec![key(4, 0.0), Arc::new(far)]);
        scaled.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 50}), visible: true });
        let mut united_scaled = Node::group(NodeId(16), vec![Arc::new(scaled)]);
        united_scaled.appearance.effects = united.appearance.effects.clone();
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);

        for (case, members, fits) in [
            ("hidden", members, false),
            ("repeated hidden", vec![Arc::new(nested)], false),
            ("combined clipped", vec![Arc::new(united)], false),
            ("combined hidden", vec![Arc::new(united_hidden)], true),
            ("combined hidden bounds", vec![Arc::new(united_scaled)], true),
        ] {
            let mut group = Node::group(NodeId(9), members);
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 5}), visible: true });
            let clip = single_copy(10, group);
            let (expected, _) = crate::clip_outline(&clip).unwrap();
            let art = Node::new(NodeId(12), NodeKind::Group { children: vec![Arc::new(clip), key(11, 5.0)], clip: true });
            for budget in [100_usize, 100000] {
                let remaining = Cell::new(budget);
                let reserve = |nodes| {
                    let Some(left) = remaining.get().checked_sub(nodes) else { return false };
                    remaining.set(left);
                    true
                };
                let result = evaluate_row_art(&art, transfer.print_transfer(&reserve, &|_, _, _, _| None));
                if budget == 100 && !fits {
                    assert!(result.is_none(), "{case}: blend steps exceed the print allowance");
                } else {
                    let result = result.unwrap();
                    let clip = &result.children().unwrap()[0];
                    assert!(clip.path_data().is_some(), "{case}");
                    let (actual, _) = crate::clip_outline(clip).unwrap();
                    let (p, q) = (actual.bounding_box(), expected.bounding_box());
                    for d in [p.x0 - q.x0, p.y0 - q.y0, p.x1 - q.x1, p.y1 - q.y1] {
                        assert!(d.abs() < 1e-3, "{case}: {p:?} and {q:?}");
                    }
                    assert!((actual.area().abs() - expected.area().abs()).abs() < 0.1, "{case}");
                }
            }
        }
    }

    #[test]
    fn an_instances_rasterize_effects_can_push_out_a_mask_that_empties_a_stroke() {
        use serde_json::json;
        use vectorcraft_doc::color::{Color, Paint};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.0);
        appearance.stroke_mut().unwrap().effects = vec![
            effect(crate::SVG_FILTER, json!({"xml": r#"<filter id="f"><feFlood flood-color="red"/></filter>"#})),
            effect(crate::RASTERIZE, json!({"clippingMask": true})),
        ];
        let mut art = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), appearance);
        assert!(!art.appearance.items.iter().any(crate::draws));

        let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::None, 0.0);
        stroke.effects = vec![effect(crate::RASTERIZE, json!({})); vectorcraft_doc::appearance::MAX_RASTERIZE];
        instance.appearance.items.push(AppearanceItem::Stroke(stroke));
        add_instance_row_effects(None, &instance, &mut art);

        assert!(art.appearance.items.iter().any(crate::draws));
    }

    #[test]
    fn pattern_row_geometry_respects_transform_order() {
        use craft_geom::Shape;
        use serde_json::json;

        let mut clip = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let tile = Node::path(NodeId(3), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
        let mut group = Node::new(NodeId(1), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(tile)], clip: true });
        group.extras_mut().pattern_tiles = true;
        let scale = Effect { id: "distort.transform".into(), params: json!({"scaleH": 200, "scaleV": 200}), visible: true };
        let offset = Effect { id: "path.offsetPath".into(), params: json!({"offset": 2}), visible: true };
        for (row, width) in [([scale.clone(), offset.clone()], 100.0 * 2.0 + 4.0), ([offset.clone(), scale.clone()], (100.0 + 4.0) * 2.0)] {
            let mut art = group.clone();
            assert!(add_pattern_row_effects(None, &mut art, &row, None));
            let art = crate::group::evaluate_container(None, &art).unwrap_or(art);
            assert!(art.extras().pattern_tiles);
            let NodeKind::Group { children, clip: true } = &art.kind else { panic!("expected a clip group") };
            assert_eq!(children.len(), 2);
            let region = crate::clip_outline(&children[0]).unwrap().0.bounding_box();
            assert!((region.width() - width).abs() < 0.5, "{region:?}, expected width {width}");
            let tile_width = children[1].geometric_bounds().unwrap().width();
            assert!((tile_width - 40.0).abs() < 0.5, "tile width {tile_width}");
        }

        let copies = Effect { params: json!({"scaleH": 200, "scaleV": 200, "copies": 1, "moveH": 500}), ..scale };
        let row = [copies, offset];
        let mut hidden = group.clone();
        let hidden_row = [row[0].clone(), Effect { visible: false, ..row[1].clone() }];
        assert!(add_pattern_row_effects(None, &mut hidden, &hidden_row, Some(&|_| false)));
        assert!(geometry_makes_copies(&hidden.appearance.effects));
        for raster in [false, true] {
            let mut art = group.clone();
            if raster {
                art.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
            }
            let mut refused = art.clone();
            let reserve = |nodes| {
                assert_eq!(nodes, group.count_with_masks() * 2);
                false
            };
            assert!(!add_pattern_row_effects(None, &mut refused, &row, Some(&reserve)));
            assert!(add_pattern_row_effects(None, &mut art, &row, None));
            let art = crate::group::evaluate_container(None, &art).unwrap_or(art);
            let mut widths = vec![];
            art.walk(&mut |n| {
                if let NodeKind::Group { children, clip: true } = &n.kind {
                    let region = crate::clip_outline(&children[0]).unwrap().0;
                    for subpath in PathData::from_bezpath(&region).subpaths {
                        widths.push(PathData::single(subpath).to_bezpath().bounding_box().width());
                    }
                }
            });
            widths.sort_by(f64::total_cmp);
            assert_eq!(widths.len(), 2, "{widths:?}");
            for (width, expected) in widths.into_iter().zip([104.0, 204.0]) {
                assert!((width - expected).abs() < 0.5, "{width}, expected {expected}");
            }
        }

        // The copies that an effect of a tile's own makes are charged before they are made.
        let mut copying = group.clone();
        let spread = Effect { id: "distort.transform".into(), params: json!({"copies": 3, "moveH": 40}), visible: true };
        Arc::make_mut(&mut copying.children_mut().unwrap()[1]).appearance.effects.push(spread);
        let moved = [Effect { params: json!({"moveH": 5}), ..row[0].clone() }, row[1].clone()];
        let nodes = group.count_with_masks();
        for (mut art, copies) in [(group, 0), (copying, 3)] {
            let charged = Cell::new(0);
            let reserve = |more: usize| {
                charged.set(charged.get() + more);
                charged.get() <= nodes
            };
            assert_eq!(add_pattern_row_effects(None, &mut art, &moved, Some(&reserve)), copies == 0);
            assert_eq!(charged.get(), nodes + copies);
        }
    }

    #[test]
    fn print_outline_refuses_run_paths_before_placing_later_inline_art() {
        use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextRun};

        let mut doc = Document::new(100.0, 100.0);
        let art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        doc.symbols.push(Symbol { name: "Inline".into(), art: Arc::new(art), dynamic: false });
        let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
        text.runs.push(text.runs[0].clone());
        text.runs.push(TextRun::inline(InlineArt::new("Inline"), CharStyle::default()));
        let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        let symbols = doc.symbol_boxes().quick();
        let bounds = doc.inline_bounds();
        let inlines = Cell::new(0);
        for budget in [2_usize, 4] {
            let remaining = Cell::new(budget);
            let result = outline_text_with_inlines(
                &symbols,
                &bounds,
                &node,
                &InstanceRowEffects::default(),
                |count| -> Result<(), ()> {
                    remaining.set(remaining.get().checked_sub(count).ok_or(())?);
                    Ok(())
                },
                |_, _| {
                    inlines.set(inlines.get() + 1);
                    Ok(None)
                },
            );
            if budget == 2 {
                assert!(result.is_err() && inlines.get() == 0, "the second run is refused before the inline placement");
            } else {
                assert!(result.is_ok() && inlines.get() == 1, "affordable runs reach the inline placement");
            }
        }
    }

    /// Print's outliner makes the outlines of type in a live object with Offset Path, and charges the
    /// type's inline graphic before it places one. One object too few leaves the graphic out and refuses
    /// the art. Type that the outliner leaves out, as past the drawing depth, draws nothing.
    #[test]
    fn print_outlines_type_in_a_live_object_with_effects_through_its_outliner() {
        use vectorcraft_doc::{CharStyle, InlineArt, Symbol, TextRun};

        fn drawn_paths(n: &Node) -> usize {
            if !n.visible {
                return 0;
            }
            usize::from(n.path_data().is_some()) + n.children().into_iter().flatten().map(|c| drawn_paths(c)).sum::<usize>()
        }

        let mut doc = Document::new(100.0, 100.0);
        let mut chip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        chip.name = Some("Chip".into());
        doc.symbols.push(Symbol { name: "Inline".into(), art: Arc::new(chip), dynamic: false });
        let mut text = TextObject::point(Point::new(10.0, 28.0), "H", CharStyle::default());
        text.runs.push(TextRun::inline(InlineArt::new("Inline"), CharStyle::default()));
        let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
        // The print outliner only receives visible type.
        let hidden = Node { id: doc.alloc_id(), visible: false, ..text.clone() };
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(text), Arc::new(hidden)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let mut live = Node::new(doc.alloc_id(), NodeKind::Repeat(grid));
        live.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({ "offset": 2 }), visible: true });
        doc.symbols.push(Symbol { name: "S".into(), art: Arc::new(live.clone()), dynamic: false });
        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::None);
        fill.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": 3 }), visible: true });
        let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        instance.appearance.items.push(AppearanceItem::Fill(fill));

        let (symbols, bounds) = (doc.symbol_boxes().quick(), doc.inline_bounds());
        // The art, the objects charged before the graphic, the widths the graphic is placed with, and
        // the levels the outliner is called at.
        let printed = |budget: usize, in_depth: bool| {
            let (left, before) = (Cell::new(Some(budget)), Cell::new(0));
            let (widths, levels) = (RefCell::new(vec![]), RefCell::new(vec![]));
            // A refusal lasts.
            let reserve = |nodes: usize| {
                left.set(left.get().and_then(|left| left.checked_sub(nodes)));
                left.get().is_some()
            };
            let charge = |nodes: usize| reserve(nodes).then_some(()).ok_or(());
            let outline = |n: &Node, level: usize, _: usize, _: bool| {
                levels.borrow_mut().push(level);
                if !in_depth {
                    return None;
                }
                let place = |art: &Node, placement: InlinePlacement| {
                    before.set(budget - left.get().ok_or(())?);
                    charge(art.count_with_masks())?;
                    let mut placed = art.clone();
                    placement.place(&mut placed);
                    widths.borrow_mut().push(placed.path_data().and_then(PathData::bounds).unwrap().width());
                    Ok(Some(Arc::new(placed)))
                };
                outline_text_with_inlines(&symbols, &bounds, n, &InstanceRowEffects::default(), charge, place).ok().flatten()
            };
            let mut art = live.clone();
            let kept = InstanceEffectTransfer::new(&symbols).transfer_instance(&instance, &mut art, &reserve, &outline, &HashSet::new());
            (kept.map(|_| art), before.get(), widths.into_inner(), levels.into_inner())
        };

        let (art, before, placed, levels) = printed(10_000, true);
        assert_eq!((placed.len(), levels), (1, vec![2]), "the outliner places the graphic, in the group of the repeat's copy");
        let mut widths = vec![];
        art.expect("print takes the art").walk(&mut |n| {
            if n.name.as_deref() == Some("Chip") {
                widths.push(n.path_data().and_then(PathData::bounds).unwrap().width());
            }
        });
        assert_eq!(widths.len(), 1);
        assert!((widths[0] - placed[0] - 4.0).abs() < 1e-6, "Offset Path grows the graphic: {widths:?}, from {placed:?}");

        let (refused, _, placed, _) = printed(before, true);
        assert!(refused.is_none() && placed.is_empty(), "one object too few refuses the graphic before it is placed");

        let (art, _, placed, levels) = printed(10_000, false);
        let painted = drawn_paths(&art.expect("print takes the art"));
        assert_eq!((painted, placed.len(), levels.len()), (0, 0, 1), "type past the drawing depth draws nothing");
    }

    #[test]
    fn print_outlining_keeps_hidden_compound_contours_in_live_art() {
        let doc = Document::new(100.0, 100.0);
        let path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let hidden = Arc::new(Node { visible: false, ..path });
        let compound = Node::new(NodeId(2), NodeKind::Compound { children: vec![hidden], rule: FillRule::NonZero });
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(compound)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let live = Node::new(NodeId(3), NodeKind::Repeat(grid));
        let symbols = doc.symbol_boxes().quick();
        let instance = InstanceEffectTransfer::new(&symbols);
        let transfer = instance.print_transfer(&|_| true, &|_, _, _, _| None);
        let mut art = evaluate_row_art(&live, transfer).unwrap();
        assert!(outline_printed_type(&mut art, transfer, MarkedFrames::Members));
        let mut kept = false;
        art.walk(&mut |n| {
            if let NodeKind::Compound { children, .. } = &n.kind {
                kept |= children.iter().any(|c| !c.visible && c.path_data().is_some());
            }
        });
        assert!(kept, "the compound path keeps its hidden contour");
    }

    /// Hidden area type keeps the frame that only Crop Marks draw for the bounds of effects, beside its
    /// outlines, or as the marks they carry in a group with its own fill. Under a Pathfinder effect it
    /// keeps none.
    #[test]
    fn print_outlining_keeps_the_marked_frame_of_hidden_type() {
        let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({}), visible: true };
        let mut text = TextObject::point(Point::ZERO, "H", vectorcraft_doc::CharStyle::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)) };
        text.type_path_paint = Some(Box::new(Appearance { effects: vec![effect(crate::marks::CROP_MARKS)], ..Default::default() }));
        let mut hidden = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        hidden.visible = false;
        let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
        let filled = Appearance::basic(black, vectorcraft_doc::color::Paint::None, 0.0);
        let pathfinder = Appearance { effects: vec![effect("pathfinder.add")], ..Default::default() };
        let doc = Document::new(100.0, 100.0);
        let symbols = doc.symbol_boxes().quick();
        let instance = InstanceEffectTransfer::new(&symbols);
        let transfer = instance.print_transfer(&|_| true, &|_, _, _, _| None);
        // The frames in the art, and the copies that carry one.
        for (what, look, want) in [("plain", Appearance::default(), (1, 0)), ("filled", filled, (1, 1)), ("Pathfinder", pathfinder, (0, 0))] {
            let mut art = Node::group(NodeId(3), vec![Arc::new(hidden.clone())]);
            art.appearance = look.into();
            assert!(outline_printed_type(&mut art, transfer, MarkedFrames::Members));
            assert!(!art.children().unwrap()[0].visible, "{what}: the type stays hidden");
            let (mut frames, mut carried, mut letters) = (0, 0, 0);
            art.walk(&mut |n| {
                carried += usize::from(crate::is_marked_copy(n));
                if n.path_data().is_some() {
                    let marked = crate::has_crop_marks(n);
                    frames += usize::from(marked);
                    letters += usize::from(!marked);
                }
            });
            assert_eq!((frames, carried), want, "{what}");
            assert!(letters > 0, "{what}: the letters keep their shapes");
        }
    }

    /// Area type `label` whose frame only Crop Marks draw.
    fn crop_marked_type(label: &str) -> Node {
        let mut text = TextObject::point(Point::ZERO, label, vectorcraft_doc::CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)) };
        let marks = Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true };
        text.type_path_paint = Some(Box::new(Appearance { effects: vec![marks], ..Default::default() }));
        Node::new(NodeId(2), NodeKind::Text(Box::new(text)))
    }

    /// `n` with a Transform effect that makes `copies` copies, each with a shadow of its own.
    fn with_shadowed_copies(mut n: Node, copies: u32) -> Node {
        n.appearance.effects = vec![
            Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true },
            Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 1, "copies": copies}), visible: true },
        ];
        n
    }

    /// Framed type with copies prints when its finished art just fits. With far too many copies it is
    /// refused after a part of them.
    #[test]
    fn copies_of_framed_type_stop_once_print_cannot_take_them() {
        let print = |copies: u32, left: usize| {
            let text = with_shadowed_copies(crop_marked_type("H"), copies);
            let group = framed_type_group(None, &text, MarkedFrames::Carried).expect("only Crop Marks draw the frame");
            let nodes = group.count_with_masks();
            crate::distort::COPIES_MADE.set(0);
            let art = framed_group_art_within(None, group, MarkedFrames::Carried, left);
            (art.map(|art| art.count_with_masks() - nodes), crate::distort::COPIES_MADE.get())
        };
        let (added, made) = print(3, 1000);
        assert!(made >= 3, "{made} copies made");
        let added = added.expect("print takes three copies");
        assert_eq!(print(3, added).0, Some(added), "art that just fits");
        let (refused, made) = print(1000, 100);
        assert_eq!(refused, None);
        assert!(made < 500, "{made} of 1,000 copies made");
    }

    /// The effects of type, framed or not, shown or hidden, those of a live object and those of a member of
    /// an inline graphic stop making copies once print cannot take them.
    #[test]
    fn copies_in_printed_live_art_stop_once_print_cannot_take_them() {
        let doc = Document::new(2000.0, 200.0);
        let symbols = doc.symbol_boxes().quick();
        // Whether print takes the art that `work` makes with `allowed` objects left, and the copies made.
        let print = |allowed: usize, work: &dyn Fn(RowTransfer<'_>) -> bool| {
            let left = Cell::new(allowed);
            let reserve = |nodes: usize| {
                let rest = left.get().checked_sub(nodes);
                left.set(rest.unwrap_or(0));
                rest.is_some()
            };
            let outline = |n: &Node, _: usize, _: usize, _: bool| outline_text(n);
            let instance = InstanceEffectTransfer::new(&symbols).with_allowance(&left);
            crate::distort::COPIES_MADE.set(0);
            let fits = work(instance.print_transfer(&reserve, &outline));
            (fits, crate::distort::COPIES_MADE.get())
        };
        let check = |what: &str, work: &dyn Fn(RowTransfer<'_>, u32) -> bool| {
            let (fits, made) = print(1000, &|transfer| work(transfer, 3));
            assert!(fits && made >= 3, "{what}: print takes three copies, {made} made");
            let (fits, made) = print(100, &|transfer| work(transfer, 1000));
            assert!(!fits && made < 500, "{what}: taken: {fits}, {made} of 1,000 copies made");
        };

        let mut plain = crop_marked_type("H");
        if let NodeKind::Text(t) = &mut plain.kind {
            t.type_path_paint = None;
        }
        for (what, text) in [("type", plain), ("framed type", crop_marked_type("H"))] {
            for visible in [true, false] {
                check(&format!("{what}, visible: {visible}"), &|transfer, copies| {
                    let member = Node { visible, ..with_shadowed_copies(text.clone(), copies) };
                    let mut art = Node::group(NodeId(20), vec![Arc::new(member)]);
                    outline_printed_type(&mut art, transfer, MarkedFrames::Members)
                });
            }
        }

        let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let mut grid = RepeatSpec::grid(vec![Arc::new(square.clone())], 0.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let live = Node::new(NodeId(3), NodeKind::Repeat(grid));
        check("a live object", &|transfer, copies| row_member_art_fits(&with_shadowed_copies(live.clone(), copies), transfer));

        let member = Node::group(NodeId(4), vec![Arc::new(square)]);
        check("an inline graphic", &|transfer, copies| {
            let mut art = Node::group(NodeId(5), vec![Arc::new(with_shadowed_copies(member.clone(), copies))]);
            printed_graphics_as_drawn(&mut art, NodeId(5), transfer)
        });
        check("an instance in perspective", &|transfer, copies| {
            let mut flat = with_shadowed_copies(member.clone(), copies);
            flat.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
            draw_printed_flat_art(&mut Node::group(NodeId(5), vec![Arc::new(flat)]), transfer)
        });

        // Type in the opacity mask of a member, longer than the objects left.
        let mut words = crop_marked_type(&" ".repeat(3000));
        if let NodeKind::Text(t) = &mut words.kind {
            t.type_path_paint = None;
        }
        let mut masked = member.clone();
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(Node::group(NodeId(6), vec![Arc::new(words)]), true)));
        let mut flat = with_shadowed_copies(Node::group(NodeId(7), vec![Arc::new(masked)]), 3);
        flat.extras_mut().flat_of = Some(Box::new(craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]])));
        assert_eq!(typed_room_on_planes(None, &flat), 5 * 3000, "the effects reserve the type once and the plane in all four places");
        let (fits, made) = print(1000, &|transfer| draw_printed_flat_art(&mut Node::group(NodeId(5), vec![Arc::new(flat.clone())]), transfer));
        assert!(fits && made >= 3, "print takes three copies with type in a mask, {made} made");
    }

    /// The room for the work of effects grows with the effects that make art one after another, those in the
    /// art of a symbol included, and not with shadows. A symbol that holds itself counts once.
    #[test]
    fn the_work_room_counts_the_effects_that_make_art() {
        let effect = |id: &str| Effect { id: id.into(), params: serde_json::json!({}), visible: true };
        let with = |mut n: Node, effects: &[&str]| {
            n.appearance.effects = effects.iter().map(|id| effect(id)).collect();
            n
        };
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        let instance = |id| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let moved = |id| with(square(id), &["distort.transform", "distort.transform"]);
        let mut doc = Document::new(100.0, 100.0);
        let art = Node::group(NodeId(1), vec![Arc::new(moved(2)), Arc::new(instance(3))]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
        let cases = [
            ("no effects", square(4), 1),
            ("shadows", with(square(4), &["stylize.dropShadow", "stylize.dropShadow"]), 1),
            ("two members", Node::group(NodeId(5), vec![Arc::new(moved(6)), Arc::new(moved(7))]), 2),
            ("a member in a moved group", with(Node::group(NodeId(5), vec![Arc::new(moved(6))]), &["distort.transform"]), 3),
            ("a symbol that holds itself", instance(8), 3),
        ];
        for (what, n, stages) in cases {
            let room = effect_work_room(Some(&doc), &n, 10);
            assert_eq!(room, 10 * (2 * stages + 1), "{what}");
        }

        // An instance passes the effects of a fill without paint on to its art. The art of the symbol has
        // no fills or strokes.
        let mut filled = instance(8);
        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_color::Paint::None);
        fill.effects.push(effect("distort.transform"));
        filled.appearance.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
        assert_eq!(effect_work_room(Some(&doc), &filled, 10), 10 * (2 * 4 + 1) + 1);

        // A fill or stroke of a member takes room, also when it has nothing to paint.
        let mut empty = Node::group(NodeId(13), vec![]);
        empty.appearance = Appearance::default_art().into();
        let rows = empty.appearance.items.len();
        assert!(rows > 0);
        assert_eq!(effect_work_room(Some(&doc), &Node::group(NodeId(14), vec![Arc::new(empty)]), 10), 30 + rows);

        // Combining the shapes of the members makes less art than the members hold.
        let united = |member: Node| with(Node::group(NodeId(9), vec![Arc::new(member)]), &["pathfinder.add"]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "United".into(), art: Arc::new(united(square(10))), dynamic: false });
        let shows_united = Node::new(NodeId(11), NodeKind::SymbolInstance { symbol: "United".into(), xf: Affine::IDENTITY });
        let hidden = Node { visible: false, ..united(moved(10)) };
        let plain = Node::group(NodeId(12), vec![Arc::new(hidden)]);
        let rooms = [united(square(10)), united(moved(10)), shows_united, plain].map(|n| effect_work_room(Some(&doc), &n, 10));
        let copy_limit = crate::distort::max_copy_objects();
        assert_eq!(rooms, [30, copy_limit, copy_limit, 30], "existing shapes, shapes to make, shapes in a symbol, and hidden shapes");
    }

    /// Does print take the art of live object `n` with its own effects?
    fn row_member_art_fits(n: &Node, transfer: RowTransfer<'_>) -> bool {
        let Some((_, reserve, _)) = transfer.print else { return false };
        printed_own_effects(n, transfer, reserve).is_some()
    }

    /// Clipping type that is a group of pieces loses its Crop Marks in a filled group only when it has no
    /// characters to clip by.
    #[test]
    fn grouped_clipping_type_without_characters_has_no_marks_in_a_filled_group() {
        let cases = [("H", MarkedFrames::Carried, true), ("", MarkedFrames::Carried, false), ("", MarkedFrames::Members, true)];
        for (label, frames, marked) in cases {
            let mut pieces = Node::group(NodeId(3), vec![Arc::new(crop_marked_type(label))]);
            pieces.extras_mut().clip_pieces = true;
            let clipped = Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
            let mut clip = Node::group(NodeId(5), vec![Arc::new(pieces), Arc::new(clipped)]);
            clip.set_clips(true);
            let mut clip = Arc::new(clip);
            unmark_empty_type_clip(&mut clip, frames);
            let path = clip.clipping_path().expect("the group still clips");
            assert_eq!(holds_marked_type(path), marked, "type {label:?}, in a filled group: {}", frames == MarkedFrames::Carried);
        }
    }

    /// The copies that a Transform effect makes of type with a marked frame are counted before they are made:
    /// at least those made, and none without copies.
    #[test]
    fn the_copies_of_marked_type_are_counted_before_they_are_made() {
        let square = |id| {
            let path = shapes::rectangle(Rect::new(20.0, 20.0, 50.0, 50.0));
            let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
            Arc::new(Node::path(NodeId(id), path, Appearance::basic(black, vectorcraft_doc::color::Paint::None, 0.0)))
        };
        for (what, frames) in [("a frame", MarkedFrames::Members), ("carried marks", MarkedFrames::Carried)] {
            // The objects counted for the copies, and all objects of the art.
            let art = |copies: usize| {
                let mut group = framed_type_group(None, &crop_marked_type("H"), frames).expect("only Crop Marks draw the frame");
                // Outlined characters, as print has them here.
                group.children_mut().unwrap()[1] = Arc::new(Node::group(NodeId(20), vec![square(21), square(22)]));
                let params = serde_json::json!({"moveH": 5, "copies": copies});
                group.appearance.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
                (framed_group_copies(&group, frames), framed_group_art(None, group, frames).count_with_masks())
            };
            let ((none, plain), (counted, copied)) = (art(0), art(5));
            assert_eq!(none, 0, "{what}: no copies are asked for");
            let added = copied - plain;
            assert!((15..=counted).contains(&added), "{what}: each copy has at least three objects, {added} added, {counted} counted");
        }
    }

    /// The art that a group's fill makes counts toward the print limit, for a group in mask art too, and a
    /// refusal leaves the group as it is. A hidden root of an enabled mask is painted and stays hidden, and
    /// that of a disabled mask is left alone.
    #[test]
    fn painting_a_group_of_marked_type_is_charged() {
        let framed = framed_type_group(None, &crop_marked_type("H"), MarkedFrames::Carried).expect("only Crop Marks draw the frame");
        let mut filled = Node::group(NodeId(6), vec![Arc::new(framed_group_art(None, framed, MarkedFrames::Carried))]);
        let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
        filled.appearance = Appearance::basic(black, vectorcraft_doc::color::Paint::None, 0.0).into();
        let square = Node::path(NodeId(7), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
        let masked = |art: Node, disabled: bool| {
            let mask = vectorcraft_doc::OpacityMask { disabled, ..vectorcraft_doc::OpacityMask::new(art, true) };
            square.clone().with_mask(Some(Box::new(mask)))
        };
        let hidden = Node { visible: false, ..filled.clone() };

        let source = Arc::new(masked(hidden.clone(), true));
        let (mut left, mut kept) = (1000, Arc::clone(&source));
        assert!(paint_groups_of_shared_ids(None, &mut kept, &mut left));
        assert_eq!((left, kept == source), (1000, true), "the hidden root of a disabled mask draws nothing");

        /// The art of the innermost mask on `n`, or `n` itself without one.
        fn innermost(n: &Node) -> &Node {
            n.extras().mask.as_ref().map_or(n, |mask| innermost(&mask.art))
        }
        let (shown, hidden) = (masked(filled.clone(), false), masked(hidden, false));
        let nested = masked(shown.clone(), false);
        let cases =
            [("a group", filled), ("a group in mask art", shown), ("a hidden root of mask art", hidden), ("a group in the mask of mask art", nested)];
        for (what, source) in cases {
            let source = Arc::new(source);
            let mut left = 1000;
            let mut painted = Arc::clone(&source);
            assert!(paint_groups_of_shared_ids(None, &mut painted, &mut left), "{what}: print takes the art");
            let group = innermost(&painted);
            assert!(group.appearance.items.is_empty(), "{what}: the fill is art");
            assert_eq!(group.visible, innermost(&source).visible, "{what}: the root is as visible as before");
            let charged = 1000 - left;
            assert!(charged > 0, "{what}: the art of the fill is charged");
            assert_eq!(painted.count_with_masks(), source.count_with_masks() + charged, "{what}: the charge is what the fill adds");

            let mut fitted = Arc::clone(&source);
            left = charged;
            assert!(paint_groups_of_shared_ids(None, &mut fitted, &mut left), "{what}: print takes art that just fits");

            let mut refused = Arc::clone(&source);
            left = charged - 1;
            assert!(!paint_groups_of_shared_ids(None, &mut refused, &mut left), "{what}: print refuses the art");
            assert!(refused == source, "{what}: the refused group is unchanged");
        }
    }

    /// A filled group whose copies each carry a shadow is painted when the finished art just fits, though
    /// making it reserves the painted original twice. So is one whose copy is made and then discarded,
    /// because it would lie past the largest coordinate.
    #[test]
    fn painting_a_copied_group_of_marked_type_uses_the_exact_budget() {
        for (what, x, members) in [("a kept copy", 100.0, 2), ("a discarded copy", crate::distort::MAX_REACH - 100.0, 1)] {
            check_exact_budget(what, x, members);
        }
    }

    /// Paint a filled group with a copying Transform effect, one of whose squares is at `x`: `members`
    /// members are finished, and room for exactly the art they add is enough.
    fn check_exact_budget(what: &str, x: f64, members: usize) {
        let framed = framed_type_group(None, &crop_marked_type("H"), MarkedFrames::Carried).expect("only Crop Marks draw the frame");
        let marked = Arc::new(framed_group_art(None, framed, MarkedFrames::Carried));
        let square = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), Appearance::default_art()));
        let mut source = Node::group(NodeId(6), vec![marked, square(7, x), square(8, x + 30.0)]);
        let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
        source.appearance = Appearance::basic(black, vectorcraft_doc::color::Paint::None, 0.0).into();
        source.appearance.effects = vec![
            Effect { id: "stylize.dropShadow".into(), params: serde_json::json!({}), visible: true },
            Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 200, "copies": 1}), visible: true },
        ];
        assert_eq!(copied_container_raster_at(&source), Some(1));

        let source = Arc::new(source);
        let mut painted = Arc::clone(&source);
        let mut left = 1000;
        assert!(paint_groups_of_shared_ids(None, &mut painted, &mut left), "{what}");
        let charged = 1000 - left;
        assert!(charged > 0, "{what}");
        assert_eq!(painted.count_with_masks(), source.count_with_masks() + charged, "{what}");
        assert_eq!(painted.children().map(Vec::len), Some(members), "{what}");

        let mut fitted = source;
        left = charged;
        assert!(paint_groups_of_shared_ids(None, &mut fitted, &mut left), "{what}: art that just fits");
        assert_eq!(left, 0, "{what}");
    }

    /// A group with crop-marked type, 40 triangles, closed ones or open ones, and 20 fills.
    fn marked_group_with_many_fills(closed: bool) -> Node {
        let framed = framed_type_group(None, &crop_marked_type("H"), MarkedFrames::Carried).expect("only Crop Marks draw the frame");
        let mut members = vec![Arc::new(framed_group_art(None, framed, MarkedFrames::Carried))];
        for i in 0..40_u32 {
            let x = 100.0 + 30.0 * f64::from(i);
            let corner = craft_geom::SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 20.0, 0.0), Point::new(x, 20.0)], closed);
            members.push(Arc::new(Node::path(NodeId(u64::from(i) + 10), PathData::single(corner), Appearance::default_art())));
        }
        let mut group = Node::group(NodeId(6), members);
        let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
        let filled = Appearance::basic(black, vectorcraft_doc::color::Paint::None, 0.0);
        group.appearance.items = (0..20).flat_map(|_| filled.items.clone()).collect();
        group
    }

    /// Fills that leave open paths out are painted when the finished art just fits, though an effect of the
    /// group closes those paths, also one after copies that each carry a shadow. No fill makes art of an
    /// open path.
    #[test]
    fn painting_fills_that_leave_open_paths_out_uses_the_exact_budget() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let close = effect("addon.path.close", serde_json::json!({}));
        let shadow = effect("stylize.dropShadow", serde_json::json!({}));
        let copies = effect("distort.transform", serde_json::json!({"moveV": 200, "copies": 1}));
        let mut doc = Document::new(2000.0, 1000.0);
        doc.setup.dont_fill_open_paths = true;
        for (what, effects) in [("closed", vec![close.clone()]), ("closed after copies", vec![shadow, copies, close])] {
            let mut source = marked_group_with_many_fills(false);
            source.appearance.effects = effects;
            let source = Arc::new(doc.with_open_fills_hidden_in(&source).into_owned());

            let mut painted = Arc::clone(&source);
            let mut left = 10_000;
            crate::group::SHAPES_PAINTED.with(|n| n.set(0));
            assert!(paint_groups_of_shared_ids(Some(&doc), &mut painted, &mut left), "{what}");
            let shapes = crate::group::SHAPES_PAINTED.with(Cell::get);
            assert!(shapes > 0 && shapes < 20 * 40, "{what}: the fills leave the open paths out: {shapes}");

            let charged = 10_000 - left;
            let mut fitted = source;
            left = charged;
            assert!(paint_groups_of_shared_ids(Some(&doc), &mut fitted, &mut left), "{what}: art that just fits");
            assert_eq!(left, 0, "{what}");
        }
    }

    /// Many fills on many shapes are refused before any of their art is made when it is far past the limit.
    #[test]
    fn many_fills_past_the_limit_are_refused_before_they_paint() {
        let source = Arc::new(marked_group_with_many_fills(true));
        let paint = |source: &Arc<Node>, mut left: usize| {
            let mut painted = Arc::clone(source);
            crate::group::SHAPES_PAINTED.with(|n| n.set(0));
            let fits = paint_groups_of_shared_ids(None, &mut painted, &mut left);
            (fits, painted == *source, crate::group::SHAPES_PAINTED.with(Cell::get))
        };
        let (fits, unchanged, shapes) = paint(&source, 10_000);
        assert!(fits && !unchanged && shapes >= 20 * 40, "each fill paints each shape: {shapes}");
        assert_eq!(paint(&source, 100), (false, true, 0), "refused, unchanged, and nothing painted");

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut moved = Node::path(NodeId(50), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        moved.appearance.effects.push(effect("distort.transform", serde_json::json!({"moveH": 5})));
        let mut member = Node::group(NodeId(51), vec![Arc::new(moved)]);
        member.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        for visible in [false, true] {
            let mut source = Arc::clone(&source);
            let member = Node { visible, ..member.clone() };
            Arc::make_mut(&mut source).children_mut().unwrap().push(Arc::new(member));
            assert_eq!(paint(&source, 50), (false, true, 0), "refused before painting with Pathfinder member visibility {visible}");
        }
    }

    /// The type in the copies of a repeat in mask art keeps its marked frame while a group with a fill
    /// around the masked object is evaluated.
    #[test]
    fn mask_art_keeps_marked_type_frames_inside_a_filled_group() {
        let mut text = TextObject::point(Point::ZERO, "H", vectorcraft_doc::CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)) };
        let marks = Effect { id: crate::marks::CROP_MARKS.into(), params: serde_json::json!({}), visible: true };
        text.type_path_paint = Some(Box::new(Appearance { effects: vec![marks], ..Default::default() }));
        let mut grid = RepeatSpec::grid(vec![Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))))], 0.0, 0.0);
        if let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let art = Node::group(NodeId(4), vec![Arc::new(Node::new(NodeId(3), NodeKind::Repeat(grid)))]);
        let _around = CarriedFrames::enter();
        let mut frames = 0;
        outlined_mask_art(None, &art, None).walk(&mut |n| frames += usize::from(n.path_data().is_some() && crate::has_crop_marks(n)));
        assert_eq!(frames, 1);
        assert!(CARRIED_FRAMES.get(), "the art after the mask is still in the filled group");
    }

    #[test]
    fn print_outlining_keeps_hidden_path_and_type_in_a_repeat() {
        let doc = Document::new(100.0, 100.0);
        let path = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let hidden_path = Node { id: NodeId(4), name: Some("Hidden path".into()), visible: false, ..path.clone() };
        let text = TextObject::point(Point::new(10.0, 28.0), "H", vectorcraft_doc::CharStyle::default());
        let mut hidden_type = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        hidden_type.name = Some("Hidden type".into());
        hidden_type.visible = false;
        let source = vec![Arc::new(path), Arc::new(hidden_path), Arc::new(hidden_type)];
        let mut grid = vectorcraft_doc::RepeatSpec::grid(source, 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let live = Node::new(NodeId(3), NodeKind::Repeat(grid));
        let symbols = doc.symbol_boxes().quick();
        let instance = InstanceEffectTransfer::new(&symbols);
        let calls = Cell::new(0);
        let outline = |_: &Node, _: usize, _: usize, _: bool| {
            calls.set(calls.get() + 1);
            None
        };
        let transfer = instance.print_transfer(&|_| true, &outline);
        let mut art = evaluate_row_art(&live, transfer).unwrap();
        assert!(outline_printed_type(&mut art, transfer, MarkedFrames::Members));
        let (mut kept_path, mut kept_type) = (false, false);
        art.walk(&mut |n| {
            if !n.visible {
                kept_path |= n.name.as_deref() == Some("Hidden path") && n.path_data().is_some();
                if n.name.as_deref() == Some("Hidden type") {
                    n.walk(&mut |piece| kept_type |= piece.path_data().is_some());
                }
            }
        });
        assert!(kept_path && kept_type, "the hidden path and type keep their geometry");
        assert_eq!(calls.get(), 0, "hidden type does not reach the print outliner");
    }

    #[test]
    fn projected_symbol_keeps_nested_instance_on_its_plane() {
        let child = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "inner".into(), xf: Affine::IDENTITY });
        let art = Node::group(NodeId(3), vec![Arc::new(child)]);
        let mut outer = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "outer".into(), xf: Affine::IDENTITY });
        let projection = [1.0, 0.2, 3.0, 0.1, 1.0, 2.0, 0.01, 0.02, 1.0];
        outer.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(projection), ..Default::default() }));
        let result = reshape(None, &outer, Some(&art)).unwrap();
        let mut nested = Vec::new();
        result.walk(&mut |node| {
            if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                nested.push(node.projection().map(|h| h.to_array()));
            }
        });
        assert_eq!(nested, vec![Some(projection)]);
    }

    /// The art of a blend in a symbol has the blend's link and its mode in a compound shape when the
    /// fill of the symbol's instance has an effect.
    #[test]
    fn live_objects_in_symbol_art_with_row_effects_keep_their_attributes_and_shape_mode() {
        let mut doc = Document::new(100.0, 100.0);
        let key = |id, x| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0)), Appearance::default_art()));
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let mut blend = Node::new(NodeId(2), NodeKind::Blend { children: vec![key(3, 0.0), key(4, 40.0)], spec: Box::new(spec) });
        blend.edit_attrs(|a| a.url = "https://example.com/blend".into());
        blend.extras_mut().shape_mode = vectorcraft_doc::ShapeMode::Subtract;
        let mut art = Node::group(NodeId(1), vec![Arc::new(blend)]);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
        let mut instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::None);
        fill.effects.push(Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 3}), visible: true });
        instance.appearance.items.push(AppearanceItem::Fill(fill));

        add_instance_row_effects(Some(&doc), &instance, &mut art);

        let [member] = art.children().unwrap().as_slice() else { panic!("one member") };
        assert_eq!(member.children().map(|c| c.len()), Some(3), "the keys and the step: {member:?}");
        assert_eq!(member.url(), Some("https://example.com/blend"));
        assert_eq!(member.extras().shape_mode, vectorcraft_doc::ShapeMode::Subtract);
    }

    /// A blend with Offset Path inside a repeat in symbol art draws with the offset when its instance's
    /// fill has an effect, and in print as on the canvas. Print stops when the blend's art is refused.
    #[test]
    fn print_transfer_gives_nested_live_objects_their_own_effects() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut doc = Document::new(500.0, 500.0);
        let key = |id, x| {
            let square = shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0));
            Arc::new(Node::path(NodeId(id), square, Appearance::default_art()))
        };
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let mut blend = Node::new(NodeId(20), NodeKind::Blend { children: vec![key(21, 100.0), key(22, 300.0)], spec: Box::new(spec) });
        blend.appearance.effects.push(effect("path.offsetPath", serde_json::json!({ "offset": 10 })));
        let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(blend)], 0.0, 0.0);
        if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
            (*rows, *cols) = (1, 1);
        }
        let source = Node::new(NodeId(30), NodeKind::Repeat(grid));
        doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(source.clone()), dynamic: false });
        let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let mut fill = vectorcraft_doc::FillLayer::new(vectorcraft_doc::color::Paint::None);
        fill.effects.push(effect("distort.transform", serde_json::json!({ "moveH": 3 })));
        instance.appearance.items.push(AppearanceItem::Fill(fill));

        let mut canvas = source.clone();
        add_instance_row_effects(Some(&doc), &instance, &mut canvas);
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        // The transferred art and the number of objects charged, when `allowed` objects fit.
        let print = |allowed: usize| {
            let left = Cell::new(allowed);
            let reserve = |nodes: usize| {
                let rest = left.get().checked_sub(nodes);
                left.set(rest.unwrap_or(left.get()));
                rest.is_some()
            };
            let outline = |_: &Node, _: usize, _: usize, _: bool| None;
            let mut art = source.clone();
            let complete = transfer.transfer_instance(&instance, &mut art, &reserve, &outline, &HashSet::new()).is_some();
            (complete.then_some(art), allowed - left.get())
        };
        let (printed, charged) = print(1000);
        let printed = printed.unwrap();
        let paths = |art: &Node| {
            let mut paths = vec![];
            art.walk(&mut |n| paths.extend(n.path_data().map(|path| (path.clone(), n.appearance.clone()))));
            paths
        };
        assert_eq!(paths(&canvas).len(), 3);
        assert_eq!(paths(&printed), paths(&canvas));
        for (what, art) in [("canvas", &canvas), ("print", &printed)] {
            let width = art.geometric_bounds().unwrap().width();
            assert!((width - 320.0).abs() < 1e-6, "{what}: {width}");
        }
        assert!(charged > 0);
        assert!(print(charged).0.is_some());
        assert!(print(charged - 1).0.is_none(), "one object too few refuses the transfer");
    }

    /// An envelope or a repeat in symbol art never knocks out its parts when its instance's fill has
    /// a geometry or a raster effect, on the canvas and in print. The group around it keeps its
    /// setting.
    #[test]
    fn an_instances_row_effects_never_make_live_art_knock_itself_out() {
        use vectorcraft_doc::Knockout;
        use vectorcraft_doc::color::{Color, Paint};
        use vectorcraft_doc::live::EnvelopeKind;

        let square = |id, x| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let path = shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0));
            Arc::new(Node { opacity: 0.5, ..Node::path(NodeId(id), path, look) })
        };
        let squares = || vec![square(21, 100.0), square(22, 150.0)];
        let envelope = NodeKind::Envelope {
            content: squares(),
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
            frame: Box::new(Affine::IDENTITY),
            options: Default::default(),
            fidelity: 50.0,
            editing: false,
        };
        let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(squares(), 10.0, 10.0));
        for (what, kind) in [("envelope", envelope), ("repeat", repeat)] {
            for (own, around) in [(Knockout::On, Knockout::Off), (Knockout::Neutral, Knockout::On)] {
                let live = Arc::new(Node { knockout: own, ..Node::new(NodeId(20), kind.clone()) });
                let art = Node { knockout: around, ..Node::group(NodeId(30), vec![live]) };
                let mut doc = Document::new(500.0, 500.0);
                doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
                for (id, params) in [("distort.transform", serde_json::json!({ "moveH": 3 })), ("stylize.dropShadow", serde_json::json!({}))] {
                    let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
                    let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
                    fill.effects.push(Effect { id: id.into(), params, visible: true });
                    instance.appearance.items.push(AppearanceItem::Fill(fill));

                    let mut canvas = art.clone();
                    add_instance_row_effects(Some(&doc), &instance, &mut canvas);
                    let symbols = doc.symbol_boxes().quick();
                    let transfer = InstanceEffectTransfer::new(&symbols);
                    let mut print = art.clone();
                    assert!(transfer.transfer_instance(&instance, &mut print, &|_| true, &|_, _, _, _| None, &HashSet::new()).is_some());
                    for (output, art) in [("canvas", canvas), ("print", print)] {
                        let what = format!("{what} with {own:?} in a group with {around:?}, {id}, {output}");
                        assert_eq!(art.knockout, around, "{what}: the group keeps its setting");
                        let drawn = &art.children().unwrap()[0];
                        assert!(matches!(drawn.kind, NodeKind::Group { .. }), "{what}: {:?}", drawn.kind);
                        assert_eq!(drawn.knockout, Knockout::Off, "{what}");
                        let mut fills = 0;
                        drawn.walk(&mut |n| {
                            for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                                assert!(item.effects().iter().any(|e| e.id == id), "{what}: a fill without the effect");
                                fills += 1;
                            }
                        });
                        assert!(fills >= 2, "{what}: {fills} fills");
                    }
                }
            }
        }
    }

    /// A blend placed right in symbol art keeps its own Offset Path, shadow and opacity, once each, when
    /// the fill of its instance has an effect, on the canvas and in print: it draws as the same art in
    /// plain paths does. A blend without effects draws its steps. Print stops when the art is refused.
    #[test]
    fn a_blend_in_symbol_art_keeps_its_own_effects_under_those_of_an_instances_fill() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec, FillLayer, color::Paint};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let key = |id, x| {
            let square = shapes::rectangle(Rect::new(x, 100.0, x + 100.0, 200.0));
            Arc::new(Node::path(NodeId(id), square, Appearance::default_art()))
        };
        let blend = |effects: Vec<Effect>| {
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
            let mut n = Node::new(NodeId(20), NodeKind::Blend { children: vec![key(21, 100.0), key(22, 300.0)], spec });
            n.appearance.effects = effects;
            n.opacity = 0.5;
            n
        };
        let doc = Document::new(500.0, 500.0);
        let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let mut fill = FillLayer::new(Paint::None);
        fill.effects.push(effect("distort.transform", serde_json::json!({ "moveH": 3 })));
        instance.appearance.items.push(AppearanceItem::Fill(fill));
        let on_canvas = |source: &Node| {
            let mut art = source.clone();
            add_instance_row_effects(Some(&doc), &instance, &mut art);
            art
        };
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        // The art in print and the number of objects charged, when `allowed` objects fit.
        let in_print = |source: &Node, allowed: usize| {
            let left = Cell::new(allowed);
            let reserve = |nodes: usize| {
                let rest = left.get().checked_sub(nodes);
                left.set(rest.unwrap_or(left.get()));
                rest.is_some()
            };
            let outline = |_: &Node, _: usize, _: usize, _: bool| None;
            let mut art = source.clone();
            let complete = transfer.transfer_instance(&instance, &mut art, &reserve, &outline, &HashSet::new()).is_some();
            (complete.then_some(art), allowed - left.get())
        };
        let paths = |art: &Node| {
            let mut paths = vec![];
            art.walk(&mut |n| paths.extend(n.path_data().map(|path| (path.clone(), n.appearance.clone()))));
            paths
        };
        let offset = || effect("path.offsetPath", serde_json::json!({ "offset": 10 }));
        let shadow = || effect("stylize.dropShadow", serde_json::json!({}));
        for (what, effects, width, shadows) in [
            ("no effects", vec![], 300.0, 0),
            ("Offset Path", vec![offset()], 320.0, 0),
            ("a shadow", vec![shadow()], 300.0, 1),
            ("both", vec![offset(), shadow()], 320.0, 1),
        ] {
            let source = blend(effects);
            // The steps of the blend as plain paths, reshaped by its own effect.
            let plain = reshape(Some(&doc), &source, None).unwrap_or_else(|| evaluated(Some(&doc), &source));
            let want = paths(&on_canvas(&plain));
            assert_eq!(want.len(), 3, "{what}");
            let (printed, charged) = in_print(&source, 1000);
            for (place, art) in [("canvas", on_canvas(&source)), ("print", printed.unwrap())] {
                assert_eq!(paths(&art), want, "{what}, {place}");
                let drawn = art.geometric_bounds().unwrap().width();
                assert!((drawn - width).abs() < 1e-6, "{what}, {place}: {drawn}");
                assert_eq!(art.appearance.effects.iter().filter(|e| e.visible && crate::is_raster(&e.id)).count(), shadows, "{what}, {place}");
                assert!((art.opacity - 0.5).abs() < 1e-6, "{what}, {place}: {}", art.opacity);
            }
            assert!(charged > 0, "{what}");
            assert!(in_print(&source, charged).0.is_some(), "{what}");
            assert!(in_print(&source, charged - 1).0.is_none(), "{what}: one object too few refuses the transfer");
        }
    }

    /// In print, the character stroke that a stretched type's outlines turn into a filled path takes
    /// the instance's stroke effects also inside a live object with geometry effects of its own.
    #[test]
    fn print_gives_outlined_character_strokes_in_live_members_the_stroke_effects() {
        use vectorcraft_doc::color::{Color, Paint};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let one = |n: Node| {
            let mut grid = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0);
            if let vectorcraft_doc::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind {
                (*rows, *cols) = (1, 1);
            }
            NodeKind::Repeat(grid)
        };
        let style = vectorcraft_doc::CharStyle {
            fill: Paint::solid(Color::BLACK),
            stroke: Paint::solid(Color::WHITE),
            stroke_width: 2.0,
            ..Default::default()
        };
        let mut text = TextObject::point(Point::new(10.0, 28.0), "H", style);
        text.xf = Affine::scale_non_uniform(2.0, 1.0);
        let mut inner = Node::new(NodeId(20), one(Node::new(NodeId(21), NodeKind::Text(Box::new(text)))));
        inner.appearance.effects.push(effect("distort.transform", serde_json::json!({ "moveH": 10 })));
        let mut art = Node::new(NodeId(30), one(inner));
        let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
        fill.effects.push(effect("distort.transform", serde_json::json!({ "moveH": 3 })));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::None, 1.0);
        stroke.effects.push(effect("distort.transform", serde_json::json!({ "moveH": 7 })));
        instance.appearance.items.extend([AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);

        let mut doc = Document::new(500.0, 500.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        let outline = |n: &Node, _: usize, _: usize, _: bool| outline_text(n);
        assert!(transfer.transfer_instance(&instance, &mut art, &|_| true, &outline, &HashSet::new()).is_some());
        let mut moves = vec![];
        art.walk(&mut |n| {
            for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                let by: Vec<f64> = item.effects().iter().filter_map(|e| e.params["moveH"].as_f64()).collect();
                moves.push((n.extras().outlined_text_stroke, by));
            }
        });
        assert_eq!(moves, [(false, vec![3.0]), (true, vec![7.0])], "the letter's fill, then its stroke");
    }

    /// The stroke that an envelope with Distort Appearance in symbol art outlines takes the
    /// instance's stroke effects, not its fill effects, on the canvas and in print. Its pattern fill
    /// takes the fill effects as one fill: a pattern on the canvas, and the group of its bent tiles
    /// in print.
    #[test]
    fn strokes_an_envelope_outlines_take_the_instances_stroke_effects() {
        use vectorcraft_doc::color::{Color, Paint};
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

        let look = Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Dot"), Paint::solid(Color::BLACK), 10.0);
        let square = Node::path(NodeId(21), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), look);
        let art = Node::new(
            NodeId(20),
            NodeKind::Envelope {
                content: vec![Arc::new(square)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() },
                fidelity: 50.0,
                editing: false,
            },
        );
        let mut doc = Document::new(500.0, 500.0);
        let tile = Rect::new(0.0, 0.0, 400.0, 400.0);
        let dot = Node::path(NodeId(9), shapes::rectangle(tile), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
        let mut pattern = vectorcraft_doc::PatternDef::new("Dot", vec![Arc::new(dot)]);
        pattern.tile = tile;
        doc.patterns.push(pattern);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
        let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let transform = |by: f64| Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": by }), visible: true };
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
        fill.effects.push(transform(3.0));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::None, 1.0);
        stroke.effects.push(transform(7.0));
        instance.appearance.items.extend([AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);

        let mut canvas = art.clone();
        add_instance_row_effects(Some(&doc), &instance, &mut canvas);
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        let outline = |_: &Node, _: usize, _: usize, _: bool| None;
        let mut print = art;
        assert!(transfer.transfer_instance(&instance, &mut print, &|_| true, &outline, &HashSet::new()).is_some());
        let printed = vec![("tiles", vec![3.0]), ("fill", vec![]), ("fill", vec![7.0])];
        for (what, art, expected) in [("canvas", canvas, vec![("pattern", vec![3.0]), ("fill", vec![7.0])]), ("print", print, printed)] {
            // Whether each painted row is a fill with a pattern, a plain fill or a stroke, or a
            // group of tiles, and the moves of its effects.
            let mut rows = vec![];
            let moves = |effects: &[Effect]| effects.iter().filter_map(|e| e.params["moveH"].as_f64()).collect::<Vec<f64>>();
            art.walk(&mut |n| {
                if n.extras().pattern_tiles {
                    rows.push(("tiles", moves(&n.appearance.effects)));
                }
                for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                    let by = moves(item.effects());
                    let kind = match item {
                        AppearanceItem::Fill(f) if matches!(f.paint, Paint::Pattern { .. }) => "pattern",
                        AppearanceItem::Fill(_) => "fill",
                        AppearanceItem::Stroke(_) => "stroke",
                    };
                    rows.push((kind, by));
                }
            });
            assert_eq!(rows, expected, "{what}: the fill, then the outlined stroke");
        }
    }

    /// Kept gradients move with the fill or stroke that carries them.
    #[test]
    fn kept_gradients_follow_their_paint_boxes() {
        use vectorcraft_doc::color::{Gradient, GradientGeom, GradientKind, GradientPaint, Paint};

        let from = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut gradient = GradientPaint::new(Gradient::default());
        gradient.geom = Some(GradientGeom::fit(GradientKind::Linear, from, 0.0));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::Gradient(Box::new(gradient.clone())), 0.0);
        stroke.plate_source = Some(Box::new(Paint::Gradient(Box::new(gradient.clone()))));
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
        fill.plate_source = Some(Box::new(Paint::Gradient(Box::new(gradient))));
        let mut ap = Appearance { items: vec![AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)], ..Default::default() };
        follow_boxes(&mut ap, from, Rect::new(100.0, 0.0, 120.0, 10.0));
        let stroke = ap.stroke().unwrap();
        let fill = ap.fill().unwrap();
        for paint in [&stroke.paint, stroke.plate_source.as_deref().unwrap(), fill.plate_source.as_deref().unwrap()] {
            let Paint::Gradient(g) = paint else { panic!("the paint stays a gradient") };
            let geom = g.geom.unwrap();
            assert!((geom.start.x - 100.0).abs() < 1e-6 && (geom.end.x - 120.0).abs() < 1e-6, "{geom:?}");
        }
    }

    /// A stroke with a gradient along it stays a stroke in an envelope that effects then reshape, and
    /// takes the instance's stroke effects, on the canvas and in print.
    #[test]
    fn a_stroke_with_a_gradient_along_it_in_an_envelope_takes_the_instances_stroke_effects() {
        use vectorcraft_doc::color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let mut square = Node::path(NodeId(21), shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default());
        let mut stroke = vectorcraft_doc::StrokeLayer::new(gradient, 10.0);
        stroke.gradient_mode = vectorcraft_doc::StrokeGradientMode::Along;
        square.appearance.items.push(AppearanceItem::Stroke(stroke));
        let art = Node::new(
            NodeId(20),
            NodeKind::Envelope {
                content: vec![Arc::new(square)],
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: EnvelopeOptions { distort_appearance: true, ..Default::default() },
                fidelity: 50.0,
                editing: false,
            },
        );
        let mut doc = Document::new(500.0, 500.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
        let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let transform = |by: f64| Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": by }), visible: true };
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
        fill.effects.push(transform(3.0));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::None, 1.0);
        stroke.effects.push(transform(7.0));
        instance.appearance.items.extend([AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);

        let mut canvas = art.clone();
        add_instance_row_effects(Some(&doc), &instance, &mut canvas);
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        let mut print = art;
        assert!(transfer.transfer_instance(&instance, &mut print, &|_| true, &|_, _, _, _| None, &HashSet::new()).is_some());
        for (what, art) in [("canvas", canvas), ("print", print)] {
            let (mut strokes, mut meshes) = (vec![], 0);
            art.walk(&mut |n| {
                meshes += usize::from(matches!(n.kind, NodeKind::Mesh(_)));
                for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                    let by: Vec<f64> = item.effects().iter().filter_map(|e| e.params["moveH"].as_f64()).collect();
                    strokes.push((matches!(item, AppearanceItem::Stroke(_)), by));
                }
            });
            assert_eq!((strokes, meshes), (vec![(true, vec![7.0])], 0), "{what}");
        }
    }

    /// On the canvas, the letters that a placed document in symbol art shows take the instance's fill
    /// and stroke effects, also when the placement stretches them, which makes their stroke a filled
    /// path.
    #[test]
    fn type_in_a_placed_document_in_symbol_art_takes_the_instances_row_effects() {
        use vectorcraft_doc::color::{Color, Paint};

        let style = vectorcraft_doc::CharStyle {
            fill: Paint::solid(Color::BLACK),
            stroke: Paint::solid(Color::WHITE),
            stroke_width: 2.0,
            ..Default::default()
        };
        let text = TextObject::point(Point::new(10.0, 28.0), "H", style);
        let file = Node::group(NodeId(0), vec![Arc::new(Node::new(NodeId(0), NodeKind::Text(Box::new(text))))]);
        let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut instance = Node::new(NodeId(40), NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::IDENTITY });
        let transform = |by: f64| Effect { id: "distort.transform".into(), params: serde_json::json!({ "moveH": by }), visible: true };
        let mut fill = vectorcraft_doc::FillLayer::new(Paint::None);
        fill.effects.push(transform(3.0));
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::None, 1.0);
        stroke.effects.push(transform(7.0));
        instance.appearance.items.extend([AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)]);

        for (width, outlined, nested) in [(100.0, false, false), (200.0, true, false), (200.0, true, true)] {
            let placed = vectorcraft_doc::PlacedDocument {
                link: vectorcraft_doc::LinkInfo::new("/art/row-effects.vectorcraft"),
                key: format!("row-effects-on-placed-type-{width}"),
                bounding: false,
                page_box: Default::default(),
                width,
                height: 100.0,
                xf: Affine::IDENTITY,
                placement: Default::default(),
            };
            vectorcraft_doc::placed_document::prime(&placed, Default::default(), (Document::new(0.0, 0.0), file.clone(), frame));
            let mut art = Node::new(NodeId(30), NodeKind::PlacedDocument(Box::new(placed)));
            let mut doc = Document::new(500.0, 500.0);
            doc.symbols.push(vectorcraft_doc::Symbol { name: "S".into(), art: Arc::new(art.clone()), dynamic: false });
            crate::tests::store_empty_files(&mut doc);

            let marks = nested.then(MarkedStrokes::enter);
            add_instance_row_effects(Some(&doc), &instance, &mut art);
            drop(marks);
            // Whether each painted row is a fill, and the moves of its effects.
            let mut rows = vec![];
            art.walk(&mut |n| {
                assert!(!matches!(n.kind, NodeKind::Text(_)), "the type is outlined at a width of {width}");
                for item in n.appearance.items.iter().filter(|item| crate::paints(item)) {
                    let by: Vec<f64> = item.effects().iter().filter_map(|e| e.params["moveH"].as_f64()).collect();
                    rows.push((matches!(item, AppearanceItem::Fill(_)), by, n.extras().outlined_text_stroke));
                }
            });
            assert_eq!(rows, [(true, vec![3.0], false), (outlined, vec![7.0], nested)], "the fill, then the stroke, at a width of {width}");
        }
    }

    #[test]
    fn instance_effect_transfer_reuses_dependency_results_and_retries_interrupted_scans() {
        let mut doc = Document::new(100.0, 100.0);
        for (name, target) in [("First", "Second"), ("Second", "First")] {
            let art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: target.into(), xf: Affine::IDENTITY });
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let symbols = doc.symbol_boxes().quick();
        let transfer = InstanceEffectTransfer::new(&symbols);
        for (target, reaches) in [("Second", true), ("Missing", false)] {
            assert_eq!(transfer.places_symbol("First", target, &|_| false), None);
            let visited = Cell::new(0);
            let reserve = |_| {
                visited.set(visited.get() + 1);
                true
            };
            assert_eq!(transfer.places_symbol("First", target, &reserve), Some(reaches));
            assert!(visited.get() > 0);
            visited.set(0);
            assert_eq!(transfer.places_symbol("First", target, &reserve), Some(reaches));
            assert_eq!(visited.get(), 0, "repeated placement reuses its dependency result");
        }
        assert_eq!(transfer.places_symbol("Missing", "First", &|_| true), Some(false));
    }

    /// A geometry effect of a group counts its steps of 3D geometry on each member before it is
    /// applied, and leaves the members when they are more than a check of a 3D effect has left.
    #[test]
    fn a_groups_geometry_effect_counts_its_steps_on_each_member() {
        let anchor = |i: u32| {
            let x = f64::from(i);
            craft_geom::Anchor::corner(Point::new(x, (x / 63.0 * std::f64::consts::PI).sin() * 3.0))
        };
        let member = |id: u64| {
            let path = PathData::single(craft_geom::SubPath::new((0..64).map(anchor).collect(), false));
            Arc::new(Node::path(NodeId(id), path, Appearance::default_art()))
        };
        let group = Node::group(NodeId(1), vec![member(2), member(3)]);
        let simplify = Effect { id: crate::addons::path::SIMPLIFY.into(), params: serde_json::json!({"tolerance": 200}), visible: true };
        let anchors = || {
            let mut art = group.clone();
            reshape_leaves(&mut art, &[&simplify], &[], ArtOf::MEMBERS, None);
            let mut anchors = 0;
            art.walk(&mut |n| anchors += n.path_data().map_or(0, PathData::anchor_count));
            anchors
        };
        let before = vectorcraft_three_d::geometry_work();
        assert!(anchors() < 64);
        // Seven passes over the 64 anchors of each member, of 256 steps each.
        let passes = 7 * 64 * 256;
        assert!(vectorcraft_three_d::geometry_work() - before >= 2 * passes);
        assert_eq!(vectorcraft_three_d::within_geometry_work(passes, anchors), 2 * 64);
    }

    /// A Transform effect that moves or copies paths, whole objects, whole art and images as objects
    /// counts each move and each copy before it is made, and makes none past the steps left.
    #[test]
    fn a_transform_effect_counts_each_object_it_moves_or_copies() {
        use vectorcraft_three_d::{geometry_work, within_geometry_work};
        let corner = |i: u32| Point::new(f64::from(i), f64::from(i % 2));
        let path = PathData::single(craft_geom::SubPath::polyline(&(0..64).map(corner).collect::<Vec<_>>(), false));
        let leaf = |id: u64| Node::path(NodeId(id), path.clone(), Appearance::default_art());
        let pair = Node::group(NodeId(1), vec![Arc::new(leaf(2)), Arc::new(leaf(3))]);
        let (anchors, object) = (64 * 16, 32);

        // Scale Strokes & Effects moves each path as an object.
        let params = serde_json::json!({"moveH": 100, "strokes": true});
        let effect = Effect { id: "distort.transform".into(), params, visible: true };
        let left = || {
            let mut art = pair.clone();
            reshape_leaves(&mut art, &[&effect], &[], ArtOf::MEMBERS, None);
            art.children().unwrap().iter().map(|c| c.path_data().unwrap().bounds().unwrap().x0).collect::<Vec<_>>()
        };
        let before = geometry_work();
        assert_eq!(left(), [100.0; 2]);
        assert!(geometry_work() - before >= 2 * (anchors + object));
        assert_eq!(within_geometry_work(anchors + object - 1, left), [0.0; 2]);

        // Of three copies asked for, two fit twice the steps of one, and the third is not made.
        let (m, scaling) = (Affine::translate((1.0, 0.0)), vectorcraft_doc::Scaling::default());
        let of_path = || {
            let mut art = leaf(2);
            let room = copy_room(&art);
            copy_leaf(&mut art, &path, m, 3, scaling, (Budget::EFFECTS, &room), None);
            art.children().map_or(0, Vec::len) - 1
        };
        let of_object = || {
            let mut art = leaf(2);
            let room = copy_room(&art);
            copy_object(&mut art, m, 3, scaling, Budget::EFFECTS, &room).1
        };
        let of_art = || {
            let mut art = pair.clone();
            let room = copy_room(&art);
            copy_art(&mut art, m, 3, scaling, Budget::EFFECTS, &room);
            art.children().map_or(0, Vec::len) - 1
        };
        let pixels =
            ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::group(NodeId(1), vec![Arc::new(Node::new(NodeId(2), NodeKind::Image(Box::new(pixels))))]);
        let of_image = || {
            let mut art = image.clone();
            transform_placed_within(&mut art, m, 3, 100);
            placed_count(&art) - 1
        };
        // A whole object and whole art are copied with the group around them.
        let cases: [(&str, u64, &dyn Fn() -> usize); 4] = [
            ("path", anchors + object, &of_path),
            ("whole object", anchors + 2 * object, &of_object),
            ("whole art", 2 * anchors + 3 * object, &of_art),
            ("image", object, &of_image),
        ];
        for (what, one, copies) in cases {
            assert_eq!(copies(), 3, "{what}");
            assert_eq!(within_geometry_work(2 * one, copies), 2, "{what}");
        }

        // The points of a gradient mesh and the art of a linked mask count, and that of an unlinked
        // mask, which the copies share, does not.
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let color = |_: Point| (vectorcraft_doc::color::Color::BLACK, 1.0);
        let mesh = vectorcraft_doc::GradientMesh::for_path_with(&square, 4, 4, &color).unwrap();
        let points = mesh.points.len();
        assert_eq!(points, 25);
        assert_eq!(placing_work(&Node::new(NodeId(2), NodeKind::Mesh(mesh))), points * 16 + 32);
        for (linked, work) in [(true, 2 * (64 * 16 + 32)), (false, 64 * 16 + 32)] {
            let mut masked = leaf(2);
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(leaf(3), true)));
            masked.extras_mut().mask.as_mut().unwrap().linked = linked;
            assert_eq!(placing_work(&masked), work, "linked: {linked}");
        }
        // The areas where a member of an Intertwine group is drawn over the others move with it.
        let mut raised = leaf(2);
        raised.extras_mut().intertwine = Some(Box::new(square.clone()));
        raised.extras_mut().intertwine_tiers = vec![square.clone(), square];
        assert_eq!(placing_work(&raised), (64 + 3 * 4) * 16 + 32);

        // An image that is moved, not copied, stays where it is past the steps left.
        let moved = || {
            let mut art = image.clone();
            transform_placed_within(&mut art, m, 0, 100);
            art.geometric_bounds().unwrap().x0
        };
        assert_eq!((moved(), within_geometry_work(object - 1, moved)), (1.0, 0.0));
    }

    /// An image whose move by a Transform effect is refused stays as it was, with the effects on its
    /// fill, and the effect is reported as incomplete. One moved before it is scaled with its own.
    #[test]
    fn an_image_that_is_not_moved_leaves_its_transform_effect_incomplete() {
        use vectorcraft_doc::color::{Color, Paint};

        let image = |id: u64| {
            let pixels =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(pixels)));
            let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
            let params = serde_json::json!({"x": 5, "y": 5, "blur": 2});
            fill.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
            n.appearance.items.push(AppearanceItem::Fill(fill));
            Arc::new(n)
        };
        let was = Node::group(NodeId(1), vec![image(2), image(3)]);
        let grow = Effect { id: "distort.transform".into(), params: serde_json::json!({"scaleH": 200, "scaleV": 200}), visible: true };
        let run = || {
            let (mut art, mut complete) = (was.clone(), true);
            reshape_leaves_checked(&mut art, &[&grow], &[], Budget::EFFECTS, (false, false, ArtOf::Object), None, Some(&mut complete));
            (art, complete)
        };
        let (whole, complete) = run();
        assert!(complete);
        let (before, after) = (was.children().unwrap(), whole.children().unwrap());
        assert_eq!((before.len(), after.len()), (2, 2));
        assert!(before.iter().zip(after).all(|(a, b)| a.kind != b.kind && a.appearance != b.appearance), "the images and their shadows grow");
        let one = placing_work(&before[0]) as u64;
        let limited = |steps: u64| vectorcraft_three_d::within_geometry_work(steps, run);
        assert_eq!(limited(2 * one), (whole.clone(), true));
        assert_eq!(limited(one), (Node::group(NodeId(1), vec![after[0].clone(), before[1].clone()]), false), "the second image stays");
        assert_eq!(limited(one - 1), (was.clone(), false), "both stay");
    }

    /// A live-effect plug-in that paints its pieces counts its run before it starts, whether it runs
    /// on a whole object or on a fill's own piece.
    #[test]
    fn a_painting_plug_in_counts_its_run() {
        let params = serde_json::json!({});
        let bounds = Rect::new(0.0, 0.0, 10.0, 10.0);
        let appearance = Appearance::default_art();
        let mut leaf = Node::path(NodeId(1), shapes::rectangle(bounds), appearance.clone());
        let before = vectorcraft_three_d::geometry_work();
        // Not installed, so the path stays as it is.
        assert!(paint_leaf(&mut leaf, "test.absent", &params, bounds, Budget::EFFECTS, None, None).is_none());
        let one = vectorcraft_three_d::geometry_work() - before;
        assert!(one >= 25_000_000);
        let item = &appearance.items[0];
        assert!(paint_piece(&mut leaf, item, (&appearance, 0), ("test.absent", &params), bounds, Budget::EFFECTS, None, None).is_none());
        assert_eq!(vectorcraft_three_d::geometry_work() - before - one, one);
    }

    /// A symbol holds itself when its art shows it through other symbols or an opacity mask, and not
    /// when its art shows another symbol twice.
    #[test]
    fn a_symbol_that_holds_itself_is_told_from_one_shown_twice() {
        let instance = |name: &str| Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        let group = |names: &[&str]| Node::group(NodeId(2), names.iter().map(|name| Arc::new(instance(name))).collect());
        let mut masked = group(&[]);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(instance("Masked"), true)));
        let mut doc = Document::new(100.0, 100.0);
        for (name, art) in [
            ("Leaf", group(&[])),
            ("Twice", group(&["Leaf", "Leaf"])),
            ("First", group(&["Second"])),
            ("Second", group(&["First"])),
            ("Masked", masked),
        ] {
            doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        for (name, itself) in [("Leaf", false), ("Twice", false), ("First", true), ("Second", true), ("Masked", true), ("Missing", false)] {
            assert_eq!(places_itself(&doc, &instance(name), &mut vec![], &mut HashSet::new()), itself, "{name}");
        }
        assert!(!places_itself(&doc, &group(&["Twice", "Leaf"]), &mut vec![], &mut HashSet::new()));
    }
}

#[cfg(test)]
mod type_frame_tests {
    use super::*;

    /// A Warp or Twist that measures the strokes of type finds them on the path it reshapes.
    #[test]
    fn type_whose_strokes_an_effect_measures_stays_on_one_path() {
        let measuring = |id: &str| Effect { id: id.into(), params: serde_json::json!({"bend": 20.0, crate::STROKE_BOUNDS: true}), visible: true };
        for (effects, one_path) in [(vec![], false), (vec![measuring("warp.arc")], true), (vec![measuring("distort.twist")], true)] {
            assert_eq!(keeps_strokes(&effects), one_path, "{effects:?}");
            let text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "a", Default::default());
            let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
            n.appearance.effects = effects;
            assert_eq!(crate::outlines_as_one_path(&n), one_path, "{:?}", n.appearance.effects);
        }
    }

    /// Frame queries borrow the stored appearance and leave geometry construction to insertion.
    #[test]
    fn type_frame_queries_borrow_the_stored_appearance() {
        let mut text = TextObject::point(Point::ZERO, "H", vectorcraft_doc::CharStyle::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)) };
        text.xf = Affine::scale(2.0);
        text.type_path_paint = Some(Box::new(Appearance {
            effects: vec![Effect { id: "rasterize".into(), params: serde_json::json!({"background": "white"}), visible: true }],
            ..Default::default()
        }));
        let node = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        let NodeKind::Text(text) = &node.kind else { panic!("expected text") };
        assert!(std::ptr::eq(type_frame_appearance(&node).unwrap(), text.type_path_paint.as_deref().unwrap()));
        assert!(has_painted_type_frame(&node));
        let frame = node.type_path_shape().unwrap();
        assert!(frame.geometric_bounds().unwrap().width() > 100.0, "inserted frame uses document space");
    }
}

#[cfg(test)]
mod type_count_tests {
    use super::*;

    fn instance(symbol: &str) -> Arc<Node> {
        Arc::new(Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }))
    }

    /// A symbol of type of `count` characters and an instance of each of `holds`.
    fn symbol(name: &str, count: usize, holds: &[String]) -> vectorcraft_doc::Symbol {
        let text = TextObject::point(Point::ZERO, &"x".repeat(count), Default::default());
        let mut members = vec![Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))))];
        members.extend(holds.iter().map(|symbol| instance(symbol)));
        vectorcraft_doc::Symbol { name: name.into(), art: Arc::new(Node::group(NodeId(3), members)), dynamic: false }
    }

    /// An Offset Path effect counts the type in instances it reaches, including nested instances.
    #[test]
    fn a_reshaping_effect_counts_only_the_type_in_its_branch() {
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(symbol("Words", 7, &[]));
        doc.symbols.push(symbol("Nested", 3, &["Words".into()]));
        let inner = Node::group(NodeId(4), vec![instance("Nested")]);
        let mut offset = Node::group(NodeId(5), vec![Arc::new(inner)]);
        offset.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: serde_json::json!({ "offset": 1 }), visible: true });
        let art = Node::group(NodeId(6), vec![Arc::new(offset), instance("Nested")]);
        for effects in [false, true] {
            assert_eq!(TypeCount::combined(Some(&doc), &art, effects), Typed { art: 10, masks: 0 });
        }
    }

    /// `B` holds `A`, whose own `B` draws nothing in it. In `A`, `B` draws only its own type, and in
    /// `C`, as deep, that of `A` too.
    #[test]
    fn a_symbol_counts_what_it_draws_under_the_symbols_around_it() {
        let mut doc = Document::new(100.0, 100.0);
        for (name, count, holds) in [("A", 100, "B"), ("B", 10, "A"), ("C", 1, "B")] {
            doc.symbols.push(symbol(name, count, &[holds.to_string()]));
        }
        let count = |symbols: &[&str]| {
            let n = Node::group(NodeId(4), symbols.iter().map(|symbol| instance(symbol)).collect());
            TypeCount::new(Some(&doc), true, false).count(&n).total()
        };
        assert_eq!((count(&["A"]), count(&["C"])), (110, 111));
        assert_eq!(count(&["A", "C"]), 221, "the count of B in A is not that of B in C");
        assert_eq!(count(&["C", "A"]), 221);
        // One that holds only itself counts the same wherever it is, so it is never counted again.
        doc.symbols.push(symbol("D", 2000, &["D".to_string()]));
        let n = Node::group(NodeId(4), (0..200).map(|_| instance("D")).collect());
        assert_eq!(TypeCount::new(Some(&doc), true, false).count(&n).total(), 400_000);
    }

    /// A ruby reading is outlined with the type it is over, so it counts in each copy of the type.
    /// Type on a path draws none, and neither does type with a reading over no characters.
    #[test]
    fn ruby_readings_count_with_the_type_they_are_over() {
        use vectorcraft_doc::RubySpan;

        let mut text = TextObject::point(Point::ZERO, "\u{6f22}\u{5b57}", Default::default());
        text.ruby = vec![RubySpan::new(0, 6, "\u{304b}\u{3093}\u{3058}"), RubySpan::new(3, 3, "x")];
        let mut on_path = text.clone();
        on_path.kind = TextKind::OnPath { path: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), start: 0.0, end: None };
        let node = |t: TextObject| Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(t))));
        assert_eq!((characters(&node(text.clone())), characters(&node(on_path))), (5, 2));

        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(vectorcraft_doc::Symbol { name: "Read".into(), art: node(text), dynamic: false });
        let mut grid = RepeatSpec::grid(vec![instance("Read")], 1.0, 1.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
        (*rows, *cols) = (2, 5);
        let grid = Node::new(NodeId(3), NodeKind::Repeat(grid));
        assert_eq!(TypeCount::new(Some(&doc), true, false).count(&grid), Typed { art: 50, masks: 0 });
    }

    /// A step of a blend of groups draws a member for each pair of theirs, so type that blends to several
    /// paths counts for each of them, and type with no counterpart counts beside the type of the other
    /// group. A group and a clip group do not pair, so a step has the type of one of them.
    #[test]
    fn a_blend_counts_the_members_that_each_step_draws() {
        use vectorcraft_doc::color::{Color, Paint};

        let text = |count: usize| {
            let text = TextObject::point(Point::ZERO, &"x".repeat(count), Default::default());
            Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))))
        };
        let path = |i: u32| {
            let x = f64::from(i) * 20.0;
            Arc::new(Node::path(NodeId(3), shapes::rectangle(Rect::new(x, 50.0, x + 10.0, 60.0)), Appearance::default_art()))
        };
        let paths = || Node::group(NodeId(4), (0..10).map(path).collect());
        let nested = |n: Node| Node::group(NodeId(5), vec![Arc::new(n)]);
        let one = || Node::group(NodeId(6), vec![text(100)]);
        let mut clipped = paths();
        if let NodeKind::Group { clip, .. } = &mut clipped.kind {
            *clip = true;
        }
        let spec = || BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        // The first of three steps is nearer the first key. The others take their type from the second.
        let cases = [
            ("type and ten paths", one(), paths(), 1100),
            ("ten paths and type", paths(), one(), 2100),
            ("groups in groups", nested(one()), nested(paths()), 1100),
            ("a clip group", one(), clipped, 200),
            ("type with no counterpart", nested(one()), Node::group(NodeId(8), vec![path(0), text(9)]), 236),
        ];
        for (what, a, b, art) in cases {
            let children = vec![Arc::new(a), Arc::new(b)];
            let drawn: usize = vectorcraft_doc::blend::blend_expand(&children, &spec()).iter().map(characters).sum();
            assert_eq!(drawn, art, "{what}: the characters in the keys and the steps");
            let blend = Node::new(NodeId(9), NodeKind::Blend { children, spec: Box::new(spec()) });
            assert_eq!(TypeCount::new(None, true, false).count(&blend), Typed { art, masks: 0 }, "{what}");
        }
        // An envelope bends clipping type as the region, the fill and the stroke. The first step has the
        // type of the first key and a stroke that grows to that of the second.
        let clipping = |stroked: bool| {
            let mut type_ = Arc::unwrap_or_clone(text(10));
            let NodeKind::Text(t) = &mut type_.kind else { panic!("type") };
            for run in &mut t.runs {
                run.style.fill = Paint::solid(Color::BLACK);
                run.style.stroke = if stroked { Paint::solid(Color::BLACK) } else { Paint::None };
                run.style.stroke_width = 1.0;
            }
            Arc::new(Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(type_), path(0)], clip: true }))
        };
        let blend = Node::new(NodeId(9), NodeKind::Blend { children: vec![clipping(false), clipping(true)], spec: Box::new(spec()) });
        let mut bent = TypeCount::new(None, true, false);
        bent.masks = Some(MovingMasks { bends: true, ..Default::default() });
        assert_eq!(bent.count(&blend), Typed { art: 20 + 30 + 3 * 30, masks: 0 });
        // Only the effect of the second instance outlines the type of the symbol, and each step can take it.
        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(symbol("Words", 100, &[]));
        let mut offset = Arc::unwrap_or_clone(instance("Words"));
        let effect = Effect { id: "path.offsetPath".into(), params: serde_json::json!({ "offset": 1 }), visible: true };
        offset.appearance.effects.push(effect);
        let blend = Node::new(NodeId(9), NodeKind::Blend { children: vec![instance("Words"), Arc::new(offset)], spec: Box::new(spec()) });
        assert_eq!(TypeCount::new(Some(&doc), false, true).count(&blend), Typed { art: 100 + 3 * 100, masks: 0 });
    }

    /// Symbols that all hold each other draw their art in every order, too often to count each.
    #[test]
    fn symbols_that_hold_each_other_too_often_are_past_every_limit() {
        let mut doc = Document::new(100.0, 100.0);
        let names: Vec<String> = (0..16).map(|i| format!("S{i}")).collect();
        for name in &names {
            let others: Vec<String> = names.iter().filter(|other| *other != name).cloned().collect();
            doc.symbols.push(symbol(name, 1, &others));
        }
        assert_eq!(TypeCount::new(Some(&doc), true, false).count(&instance("S0")), Typed::MAX);
    }

    /// Type in masks counts apart. Effects leave the mask of an image, which a plane takes later, but take
    /// that of type, in which an instance stays, as one in an instance with effects does. An envelope takes
    /// both, but leaves an instance with effects of its own. An instance in perspective counts where
    /// instances give their art.
    #[test]
    fn type_in_a_mask_counts_where_evaluation_outlines_it() {
        use vectorcraft_doc::OpacityMask;
        use vectorcraft_doc::live::EnvelopeKind;

        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(symbol("Words", 7, &[]));
        doc.symbols.push(symbol("Around", 1, &["Words".to_string()]));
        let text = |count: usize| {
            let text = TextObject::point(Point::ZERO, &"x".repeat(count), Default::default());
            Node::new(NodeId(2), NodeKind::Text(Box::new(text)))
        };
        let image =
            ImageObject { key: "k".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut plain = Node::new(NodeId(5), NodeKind::Image(Box::new(image)));
        let mut image = plain.clone();
        image.extras_mut().mask = Some(Box::new(OpacityMask::new(text(100), true)));
        let mut moved = Arc::unwrap_or_clone(instance("Around"));
        moved.appearance.effects.push(crate::new_effect("path.offsetPath", &serde_json::json!({"offset": 1})).unwrap());
        let mut masked = text(3);
        let art = Node::group(NodeId(8), vec![Arc::new(text(20)), instance("Words")]);
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        let members = vec![Arc::new(masked), Arc::new(image), Arc::new(moved)];
        let envelope = |content: Vec<Arc<Node>>| {
            let kind = NodeKind::Envelope {
                content,
                kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
                frame: Box::new(Affine::IDENTITY),
                options: Default::default(),
                fidelity: 50.0,
                editing: false,
            };
            Node::new(NodeId(7), kind)
        };
        let count = |n: &Node, effects: bool| TypeCount::new(Some(&doc), false, effects).count(n);
        let group = Node::group(NodeId(6), members.clone());
        assert_eq!(count(&group, false), Typed { art: 3, masks: 0 });
        assert_eq!(count(&group, true), Typed { art: 4, masks: 20 });
        assert_eq!(count(&envelope(members), false), Typed { art: 3, masks: 120 });
        // A clipping path is bent as its fill and its stroke, each with the mask.
        let mut both = Node::path(NodeId(9), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        both.extras_mut().mask = Some(Box::new(OpacityMask::new(text(5), true)));
        let mut fill = both.clone();
        fill.appearance.items.retain(AppearanceItem::is_fill);
        for (clip, masks) in [(both.clone(), 10), (fill, 5)] {
            let clipped = Node::new(NodeId(10), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(text(3))], clip: true });
            assert_eq!(count(&envelope(vec![Arc::new(clipped)]), false), Typed { art: 3, masks });
        }
        // The boundary of a clipped Repeater clips all instances once, with its mask.
        let boundary = Node::path(NodeId(13), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut masked = boundary.clone();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(text(7), true)));
        let repeated = |boundary: Node, clipped: bool| {
            let mut spec = RepeatSpec::repeater(vec![Arc::new(both.clone())], Arc::new(boundary));
            let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
            grid.clipped = clipped;
            count(&envelope(vec![Arc::new(Node::new(NodeId(11), NodeKind::Repeat(spec)))]), false).masks
        };
        for (clipped, added) in [(true, 7), (false, 0)] {
            let copies = repeated(boundary.clone(), clipped);
            assert!(copies > 0);
            assert_eq!(repeated(masked.clone(), clipped), copies + added, "clipped: {clipped}");
        }
        // Effects around an instance in perspective leave it, and those around an image with an effect of
        // its own leave it for an image in its mask.
        let mut tilted = Arc::unwrap_or_clone(instance("Words"));
        let plane = craft_geom::Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.001, 0.0, 1.0]]);
        tilted.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection: Some(plane.to_array()), ..Default::default() }));
        assert_eq!(count(&tilted, true), Typed::default());
        assert_eq!(TypeCount::new(Some(&doc), true, false).count(&tilted), Typed { art: 7, masks: 0 });
        plain.appearance.effects.push(crate::new_effect("path.offsetPath", &serde_json::json!({"offset": 1})).unwrap());
        let mask = |art: Vec<Arc<Node>>| Some(Box::new(OpacityMask::new(Node::group(NodeId(12), art), true)));
        let mut offset = plain.clone();
        offset.extras_mut().mask = mask(vec![Arc::new(text(100))]);
        assert_eq!(count(&offset, true), Typed { art: 0, masks: 100 });
        let placed = mask(vec![Arc::new(text(100)), Arc::new(plain)]);
        offset.extras_mut().mask = placed.clone();
        assert_eq!(count(&offset, true), Typed::default());
        // An envelope evaluates such a mask first, and bends the solid of the instances in a group.
        let mut moved = Arc::unwrap_or_clone(instance("Words"));
        moved.appearance.effects.push(crate::new_effect("path.offsetPath", &serde_json::json!({"offset": 1})).unwrap());
        moved.extras_mut().mask = placed;
        assert_eq!(count(&moved, true), Typed::default());
        // The steps of a blend have the effects of its keys and not their masks.
        let spec = BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        let keys = vec![Arc::new(moved.clone()), Arc::new(moved.clone())];
        let blend = Node::new(NodeId(15), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        assert_eq!(count(&blend, true), Typed { art: 35, masks: 0 });
        assert_eq!(count(&envelope(vec![Arc::new(moved)]), true), Typed { art: 7, masks: 100 });
        let mut solid = Node::group(NodeId(14), vec![instance("Words")]);
        solid.appearance.effects.push(crate::new_effect("threeD.extrude", &serde_json::json!({})).unwrap());
        assert_eq!(count(&solid, true), Typed::default());
        assert_eq!(count(&envelope(vec![Arc::new(solid)]), true), Typed { art: 7, masks: 0 });
    }
}
