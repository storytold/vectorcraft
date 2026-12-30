use super::bounds::{drawn_bounds, outlined_for_rows};
use super::brush_reach::brush_art_bounds_before_raster;
use super::{Affine, AppearanceItem, Effect, Frame, Node, NodeKind, Rect, SymbolBoxes, Vec2, effects};
use crate::view_items::ViewItems;

fn visible(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible)
}

/// Does `n` have effects of its own, on the object, on one of its own fills and strokes, or on the
/// paint of its type path (an area-type frame or a type-on-a-path line)?
pub(crate) fn has_own_effects(n: &Node) -> bool {
    let in_appearance = |ap: &vectorcraft_doc::Appearance| !ap.effects.is_empty() || ap.items.iter().any(|i| !i.effects().is_empty());
    in_appearance(&n.appearance) || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(in_appearance))
}

/// A copy of `n` without its own effects, those on the object, on its own fills and strokes and on
/// the paint of its type path, as Outline view draws and measures it. Its members keep theirs.
/// `None` when `n` has none.
pub(crate) fn without_own_effects(n: &Node) -> Option<Node> {
    if !has_own_effects(n) {
        return None;
    }
    let mut plain = n.clone();
    plain.appearance.effects.clear();
    for item in &mut plain.appearance.items {
        item.effects_mut().clear();
    }
    if let NodeKind::Text(t) = &mut plain.kind
        && let Some(ap) = t.type_path_paint.as_deref_mut()
    {
        ap.effects.clear();
        for item in &mut ap.items {
            item.effects_mut().clear();
        }
    }
    Some(plain)
}

/// A copy of `n` whose members, at every depth, are without their own effects
/// ([`without_own_effects`]), as Outline view evaluates the sources of a live object such as an
/// envelope or a blend. `n` keeps its own, and a template layer, which stays in Preview, keeps its
/// members'. `None` when no member has any.
pub(crate) fn without_member_effects(n: &Node) -> Option<Node> {
    let children = n.children()?;
    let mut changed = false;
    let plain: Vec<_> = children
        .iter()
        .map(|c| {
            if c.is_template() {
                return c.clone();
            }
            let inner = without_member_effects(c);
            let own = without_own_effects(inner.as_ref().unwrap_or(c));
            match own.or(inner) {
                Some(p) => {
                    changed = true;
                    std::sync::Arc::new(p)
                }
                None => c.clone(),
            }
        })
        .collect();
    if !changed {
        return None;
    }
    let mut copy = n.clone();
    if let Some(members) = copy.children_mut() {
        *members = plain;
    }
    Some(copy)
}

/// `n` as the frame being drawn or measured on this thread shows it: in Outline view
/// ([`crate::placed_document::LayerMode::now`]) without its own effects ([`without_own_effects`]),
/// and a live object also without its sources' ([`without_member_effects`]), else `None`.
pub(crate) fn plain_in_outline(n: &Node) -> Option<Node> {
    if !crate::placed_document::LayerMode::now().is_some_and(|m| m.outline) {
        return None;
    }
    let own = without_own_effects(n);
    // A live object is evaluated there from its sources without their effects
    // ([`crate::Renderer::sources_plain_in`]).
    if !vectorcraft_doc::live::is_live(n) {
        return own;
    }
    let sources = without_member_effects(own.as_ref().unwrap_or(n));
    sources.or(own)
}

/// `n` with every object in it as the frame being measured on this thread draws it: an object that
/// draws in outline, there or in a layer whose Preview is off
/// ([`crate::placed_document::LayerMode::inside`]), is without its own effects
/// ([`without_own_effects`]). A template layer keeps them. An object that draws in Preview by its
/// evaluated art, a live object, one with object effects or one with a Pathfinder effect, is left as
/// it is: evaluating it can bake the effects of its members into the paths it draws, whatever the
/// layers in it are set to. A group or layer whose own effects only paint around its members
/// ([`paints_around_members`]) draws those as they are.
pub(super) fn as_layers_draw(n: &Node) -> std::borrow::Cow<'_, Node> {
    fn plain(n: &Node, mode: crate::placed_document::LayerMode) -> Option<Node> {
        let mode = mode.inside(n).unwrap_or(mode);
        if !mode.outline && !paints_around_members(n) && (vectorcraft_doc::live::is_live(n) || has_object_fx(n) || effects::has_pathfinder(n)) {
            return None;
        }
        let own = if mode.outline { without_own_effects(n) } else { None };
        let members: Vec<_> = n.children().into_iter().flatten().map(|c| plain(c, mode)).collect();
        if members.iter().all(Option::is_none) {
            return own;
        }
        let mut copy = own.unwrap_or_else(|| n.clone());
        for (c, p) in copy.children_mut().into_iter().flatten().zip(members) {
            if let Some(p) = p {
                *c = std::sync::Arc::new(p);
            }
        }
        Some(copy)
    }
    let drawn = crate::placed_document::LayerMode::now().and_then(|mode| plain(n, mode));
    drawn.map_or(std::borrow::Cow::Borrowed(n), std::borrow::Cow::Owned)
}

/// Is `n` a group or layer that draws its members as they are, with no effects of its own but raster
/// effects painted around them, such as a drop shadow? One with a fill or stroke that draws, or with
/// a geometry, Pathfinder or 3D effect, draws the art that [`effects::evaluate_container`] makes of
/// its members.
fn paints_around_members(n: &Node) -> bool {
    is_container(n)
        && !n.is_compound_shape()
        && !effects::has_pathfinder(n)
        && !effects::has_geometry(&n.appearance.effects)
        && !has_non_container_art_fx(n)
        && !n.appearance.items.iter().any(effects::draws)
}

/// Does this node need the effects path (a path or compound path with visible effects)?
pub(crate) fn has_fx(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
        return false;
    }
    visible(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| match i {
            AppearanceItem::Fill(f) => visible(&f.effects),
            AppearanceItem::Stroke(s) => visible(&s.effects),
        })
}

/// Does a node's own appearance draw effects that count against the frame's limit?
pub(crate) fn has_drawn_fx(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) {
        return has_object_fx(n);
    }
    let reshapes = |e: &Effect| {
        e.visible
            && ((effects::is_geometry(&e.id) && effects::transform_translation(e).is_none_or(|(by, copies)| by != Vec2::ZERO || copies != 0))
                || effects::is_adjustment(&e.id)
                || effects::is_three_d(&e.id))
    };
    let draws = |fx: &[Effect]| {
        fx.iter().any(reshapes)
            || (fx.iter().any(|e| e.visible && effects::is_raster(&e.id))
                && effects::raster_effects_of(fx, n.id.0).iter().any(|fx| effects::changes_pixels(fx) || effects::paints_with_mode(fx)))
    };
    draws(&n.appearance.effects)
        || effects::has_crop_marks(n)
        || effects::has_vector_bevel(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::has_pathfinder(n)
        || n.appearance.items.iter().any(|i| {
            !i.effects().is_empty() && effects::draws(i) && (i.opacity() > 0.0 || effects::item_paints_without_input(i)) && draws(i.effects())
        })
}

/// Does `n` carry visible object-level effects that only apply through its art (type, images,
/// symbol instances, live objects; Crop Marks and colour adjustments on anything), is it type with
/// a geometry or raster effect on a fill or stroke of its own ([`effects::has_type_row_raster`]) or an
/// image with a fill or stroke of its own that paints a shape ([`effects::has_item_geometry`]), a
/// symbol instance whose active fill or stroke has a raster effect
/// ([`effects::has_instance_row_raster`]), is it a path whose Transform
/// effect copies it with a gradient or changes its fills and strokes ([`effects::has_transform_art`]),
/// or is it a group or layer with an appearance of its own (see [`Renderer::draw_object_fx`])?
pub(crate) fn has_object_fx(n: &Node) -> bool {
    object_fx(n, true)
}

/// Does the measure of `n` keep the hidden objects, guides and template layers in it, which its own
/// effects read? That of a Shaper group does, and that of an object with a visible geometry,
/// Pathfinder, Crop Marks or 3D effect, or with a visible effect on one of its own visible fills or
/// strokes, other than the one by which Document Setup › Don't Fill Open Paths leaves open subpaths
/// out of a fill ([`vectorcraft_doc::open_fills::CLOSED_PARTS`]).
pub(crate) fn keeps_undrawn(n: &Node) -> bool {
    use vectorcraft_doc::open_fills::is_part_effect;
    n.extras().shaper.is_some()
        || effects::has_geometry(&n.appearance.effects)
        || effects::has_pathfinder(n)
        || effects::has_crop_marks(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
        || n.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible && !is_part_effect(&e.id)))
}

/// The alternate-art dispatches other than a group or layer's own container appearance.
pub(super) fn has_non_container_art_fx(n: &Node) -> bool {
    object_fx(n, false)
}

fn object_fx(n: &Node, containers: bool) -> bool {
    (effects::needs_outline(n) && (visible(&n.appearance.effects) || n.projection().is_some()))
        || effects::has_item_geometry(n)
        || effects::has_instance_row_raster(n)
        || effects::has_type_row_raster(n)
        || effects::has_transform_art(n)
        || (containers && effects::has_container_appearance(n))
        || effects::has_crop_marks(n)
        || effects::has_vector_bevel(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::has_adjustment(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
}

/// Is the art of `n` the outlines of type where its glyphs are, made for the raster effects on its
/// own fills and strokes ([`outlined_for_rows`])? Crop Marks, Vector Bevel and Vector Halftone make
/// other art.
pub(crate) fn draws_type_rows(n: &Node) -> bool {
    outlined_for_rows(n) && !effects::has_crop_marks(n) && !effects::has_vector_bevel(n) && !effects::addons::halftone::has_halftone(n)
}

/// Does a drawing with the view and edge smoothing `grid` put the outlines of `n` on whole pixels, when
/// they are those of type ([`draws_type_rows`])?
pub(crate) fn snaps_type_rows(n: &Node, grid: (Affine, crate::AntiAlias)) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    draws_type_rows(n) && crate::frame::text_snap(grid, t).is_some_and(|xf| vectorcraft_text::snaps_to_pixels(t, xf))
}

/// Can [`crate::RenderOptions::shadows_only`] draw the drop shadows and outer glows that `n` paints
/// below its art, its own and those of its lowest `rows` fills and strokes? Not when its Crop
/// Marks, Vector Halftone or copies paint its own, and not when one of those fills and strokes with
/// raster effects paints through art made from `n` rather than on its path, as a fill or stroke does
/// when Transform effects move the image of its Rasterize effect ([`effects::item_image_group`]).
/// Type paints those below its characters on one path of its outline, the lowest piece of its art
/// unless its frame or path paints under it or its Vector Bevel makes other art.
pub fn casts_alone(n: &Node, rows: usize) -> bool {
    if effects::has_crop_marks(n)
        || effects::addons::halftone::has_halftone(n)
        || effects::copies_carry_raster(n)
        || effects::solids_may_carry_raster(n)
    {
        return false;
    }
    let on_path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !has_object_fx(n) && effects::item_image_group(n).is_none();
    let under_type = draws_type_rows(n) && !effects::has_painted_type_frame(n);
    let lowest = if under_type { n.appearance.contents_at() } else { 0 };
    on_path
        || n.appearance.items.iter().take(rows).skip(lowest).all(|i| !effects::draws_effects(n, i) || effects::raster_effects(i.effects()).is_empty())
}

/// Is `n` a group or layer (whose evaluated art keeps its knockout setting)?
pub(super) fn is_container(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
}

/// Can the art [`Renderer::fx_art`] makes for `n` be made from live objects it evaluates? It can
/// when `n` is a live object, and when `n` is a group or layer without a Pathfinder effect that
/// holds live objects and whose geometry effects reshape them or whose own fills and strokes paint
/// their evaluated outlines ([`effects::evaluate_container`]).
pub(super) fn evaluates_live(n: &Node) -> bool {
    use vectorcraft_doc::live::{is_live, subtree_has_live};
    let to_members = effects::has_geometry(&n.appearance.effects) || n.appearance.items.iter().any(effects::draws);
    is_live(n) || (is_container(n) && to_members && !effects::has_pathfinder(n) && subtree_has_live(n))
}

/// Can the art [`Renderer::fx_art`] makes for `n` change while `n` stays the same, other than
/// through live objects it evaluates? It can when `n` holds type (laid out in the fonts installed),
/// a symbol instance (made from its symbol's art), an object with a 3D effect or a color
/// adjustment (shaded or recolored through the color settings), one with Vector Halftone (its
/// dots sampled from everything it draws), one with a live-effect plug-in that paints its pieces
/// (drawn only while the swatches and patterns they name are in the document), or an image with a
/// fill or stroke that follows the outline of its pixels ([`effects::follows_image_pixels`]: the
/// document's pixels for it can change), or a placed document (its file read, or in some Outline
/// frames its crossed box, [`vectorcraft_doc::placed_document::Crossed`]), in it or in the opacity
/// masks of the objects in it.
pub(super) fn reads_outside(n: &Node) -> bool {
    let mut reads = false;
    n.walk(&mut |c| {
        reads |= matches!(c.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || effects::follows_image_pixels(c)
            || effects::has_revolve(c)
            || effects::has_solid(c)
            || effects::has_adjustment(c)
            || effects::has_vector_bevel(c)
            || effects::addons::halftone::has_halftone(c)
            || effects::has_painted_plugin_effect(c)
            || c.extras().mask.as_ref().is_some_and(|m| reads_outside(&m.art))
    });
    reads
}

/// The [`Content::bounds`] of `n`, drawn through its art, under a Rasterize effect: its
/// [`drawn_bounds`] and the brush art of the objects in it. The image is as large as this box, so
/// symbol instances are measured as they place their art ([`SymbolBoxes::unmeasured`]). The boxes a
/// frame culls with ([`SymbolBoxes::quick`]) only estimate a scaled or turned instance, with room for
/// the miter limit around the strokes in its art. Brush art is measured as it is made, without the room
/// that culling leaves for that of an instance, and that of an object at 0% opacity adds nothing. The
/// image has room for the letters it draws on whole pixels ([`effects::with_letters_room`]).
pub(super) fn rasterize_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let drawn = crate::brush_fx::without_brush_art(|| drawn_bounds(&symbols.unmeasured(), n));
    let b = craft_geom::union_opt(drawn, brush_art_bounds_before_raster(symbols, n))?;
    Some(effects::with_letters_room(symbols, n, b, &ViewItems::leave_out))
}

/// `b`, the [`drawn_bounds`] of `n`, with the room that the image of its Rasterize effect has for the
/// letters it draws on whole pixels, as [`rasterize_bounds`] gives it. `b` itself when they need none.
pub(super) fn with_letters_room(symbols: &SymbolBoxes, n: &Node, b: Rect) -> Rect {
    if !effects::fits_letters(n) {
        return b;
    }
    let image = brush_art_bounds_before_raster(symbols, n).map_or(b, |brushed| b.union(brushed));
    let grown = effects::with_letters_room(symbols, n, image, &ViewItems::leave_out);
    if grown == image { b } else { grown }
}

/// `f` with the content moved by (`dx`, `dy`) document units (a shadow's offset), as an exact
/// frame ([`Frame::exact_pans`]).
pub(super) fn shifted<'a>(f: &Frame<'a>, dx: f64, dy: f64) -> Frame<'a> {
    let moved = Affine::translate((dx, dy));
    Frame { exact_pans: true, view: f.view * moved, visible: f.visible - Vec2::new(dx, dy), output: f.output * moved, ..*f }
}
