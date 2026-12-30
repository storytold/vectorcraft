//! Pattern fills as the tiles they paint, and live art with what it draws baked in.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Rect};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::appearance::{AppearanceItem, FillLayer, StrokeLayer};
use vectorcraft_doc::pattern::{MAX_TILE_DEPTH, MAX_TILE_WORK, PatternDef, art_size, place_art};
use vectorcraft_doc::random_transform::settle_own;
use vectorcraft_doc::{Appearance, Document, Node, NodeId, NodeKind, Scaling};
use vectorcraft_engine_base::{EngineError, Result};
use vectorcraft_render::effects::{PlacedImage, is_id_seeded as seeded};

use crate::clipping::as_clipping_path;
use crate::outline::{
    assemble, node_path, outlinable, replace_leaves, stand_in, stand_in_once, stroke_brush, styled_copy, try_outline_strokes, with_transparency,
    without_paint,
};
use crate::own_paint::PaintScope;
pub use crate::tile_depth::Definitions;
use crate::tile_depth::{StandIns, keep_depth};

/// The definition and placement of a visible pattern fill whose pattern `d` defines.
pub fn pattern_fill<'a, 'd>(d: &'d Document, i: &'a AppearanceItem) -> Option<(&'a FillLayer, &'d PatternDef, Affine)> {
    match i {
        AppearanceItem::Fill(f) if f.visible => match &f.paint {
            Paint::Pattern { pattern, xf } => Some((f, d.pattern(pattern)?, *xf)),
            _ => None,
        },
        _ => None,
    }
}

/// Refuse clipboard expansion when retained fills or strokes would paint different shapes in a group.
pub fn refuse_painted(painted: bool) -> Result<()> {
    if painted {
        return Err(EngineError::Other("Expand: a group's own fill or stroke would paint other shapes".into()));
    }
    Ok(())
}

/// Clears the paint rows and the contents position of `n`.
pub fn clear_own_paint(n: &mut Node) {
    n.appearance.items.clear();
    n.appearance.contents_index = None;
}

/// Has `n` own fills or strokes, and an effect that its group keeps and that can read them: Outline
/// Stroke, which reads a stroke, or a live-effect plug-in, which can read each? On a live object such an
/// effect reads those of the paths it draws, but in the faces of a 3D effect those of the object
/// ([`reads_own_paint`]).
pub(crate) fn may_read_own_paint(n: &Node) -> bool {
    if n.appearance.items.is_empty() {
        return false;
    }
    let strokes = n.appearance.stroke().is_some();
    let reads = |id: &str| (strokes && id == "path.outlineStroke") || vectorcraft_plugins::effect::installed(id).is_some();
    n.effects_as_group().iter().any(|e| e.visible && reads(&e.id))
}

/// [`clear_own_paint`] for `n`, a live object with `scope`, which does not draw its own paint. Clipboard
/// expansion falls back to an image when the object shows and the faces of a 3D effect can follow that
/// paint ([`PaintScope::reads_own_paint`]).
pub fn discard_own_paint(n: &mut Node, scope: PaintScope) -> Result<()> {
    refuse_painted(scope.shows(n) && scope.reads_own_paint(n))?;
    clear_own_paint(n);
    Ok(())
}

/// Do the own fills or strokes of live object `n` shape faces that a 3D effect on it or around it
/// builds? The effects before the 3D effect read them there, and a group with the same fills and
/// strokes in place of `n` does not draw them. `solid` tells that a 3D effect around `n`, a copy that
/// `d` does not hold, builds faces from it.
pub(crate) fn reads_own_paint(d: &Document, n: &Node, solid: bool) -> bool {
    use vectorcraft_render::effects::{builds_faces, in_faces};
    may_read_own_paint(n) && (solid || builds_faces(d, n) || in_faces(d, n.id))
}

/// [`clear_own_paint`] for `n`, a blend or Intertwine group of `d` about to become a group, which would
/// paint its members, unless the faces of a 3D effect follow that paint ([`reads_own_paint`]).
pub fn drop_unused_paint(d: &Document, n: &mut Node) {
    if !reads_own_paint(d, n, false) {
        clear_own_paint(n);
    }
}

/// Makes the live shapes in `n` plain paths, and the flares and generated art objects plain groups
/// of their parts.
pub fn drop_live(n: &mut Node) {
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = None;
    }
    if n.extras().flare.is_some() {
        n.extras_mut().flare = None;
    }
    if n.extras().generated.is_some() {
        n.extras_mut().generated = None;
    }
    if let Some(ch) = n.children_mut() {
        for c in ch.iter_mut() {
            drop_live(Arc::make_mut(c));
        }
    }
}

/// What replaces the fills of a path: it gets a path and how many objects that may become, and `None`
/// keeps the path with its own paints.
pub type ExpandPiece<'a> = dyn FnMut(&mut Document, &Node, usize) -> Option<Node> + 'a;

/// What `expand` makes of path `l`, some of whose fills `picked` picks, as the canvas draws the path. Art
/// of separate objects, such as copies that each paint a gradient by themselves
/// ([`has_transform_art`](vectorcraft_render::effects::has_transform_art)), is expanded object by object
/// ([`expand_pieces`]). When Transform effects place Rasterize images of single fills and strokes of such
/// a path, those stay images beside the art ([`expand_beside_images`]). `expand` places the image of the
/// whole path itself ([`PlacedImage::of`]). `None` when it makes nothing, or more than `budget` objects.
/// If the expanded pieces together pass the generated object limit, expansion stops, the path stays,
/// and the command reports an incomplete effect.
pub fn expand_drawn(
    d: &mut Document,
    l: &Node,
    budget: usize,
    picked: &dyn Fn(&Document, &AppearanceItem) -> bool,
    expand: &mut ExpandPiece<'_>,
) -> Option<Node> {
    // A plug-in can paint a fill that `l` does not have.
    let plugin = vectorcraft_render::effects::has_painted_effects(l);
    if !plugin {
        if !l.appearance.items.iter().any(|i| picked(d, i)) {
            return None;
        }
        if !draws_pieces(l) {
            return expand(d, l, budget);
        }
    }
    let limit = vectorcraft_doc::live::max_generated();
    let mut count = 0usize;
    let mut expand = |d: &mut Document, piece: &Node, room: usize| {
        if count > limit {
            return None;
        }
        let made = expand(d, piece, room)?;
        count = count.saturating_add(made.count_with_masks());
        (count <= limit).then_some(made)
    };
    let art = if plugin {
        expand_pieces(d, l, budget, &mut expand)
    } else {
        let images = PlacedImage::item_indices(l);
        if images.is_empty() { expand_pieces(d, l, budget, &mut expand) } else { expand_beside_images(d, l, budget, &images, picked, &mut expand) }
    };
    // The finished art also counts every placement of an expanded image.
    if count > limit || art.as_ref().is_some_and(|art| art.count_with_masks() > limit) {
        vectorcraft_render::effects::note_incomplete_effect();
        return None;
    }
    art
}

/// Is path `l` drawn through art of separate objects
/// ([`has_transform_art`](vectorcraft_render::effects::has_transform_art)) that no Transform effect places
/// as one Rasterize image ([`PlacedImage::of`])? A clipping path stays one path.
pub fn draws_pieces(l: &Node) -> bool {
    vectorcraft_render::effects::has_transform_art(l) && !l.is_clipping_path() && PlacedImage::of(l).is_none()
}

/// [`expand_drawn`] of path `l`, when Transform effects place Rasterize images of its fills and strokes at
/// the indices `images`. The picked ones among them are expanded in their images ([`expanded_image`]), and
/// the others stay on copies of the path ([`unexpanded_copy`]). Each run of the fills and strokes without
/// an image becomes the art that a path with only them makes. What does not fit in `budget` stays.
fn expand_beside_images(
    d: &mut Document,
    l: &Node,
    budget: usize,
    images: &[usize],
    picked: &dyn Fn(&Document, &AppearanceItem) -> bool,
    expand: &mut ExpandPiece<'_>,
) -> Option<Node> {
    use vectorcraft_render::effects::{draws, has_transform_art};
    let taken_apart = item_images(l, |i| picked(d, i));
    let reshaped = reshaped(d, l);
    let placing = reshaped.as_ref().and_then(|_| placing_images(d, l));
    let shown = reshaped.as_ref().unwrap_or(l);
    let (mut others, items) = without_paint(l);
    let drawn: Vec<usize> = items.iter().enumerate().filter(|(_, i)| draws(i)).map(|(at, _)| at).collect();
    // What stays when nothing expands: each picked image, each run of other images and each run of the
    // fills and strokes without one.
    let kind = |at: usize| (images.contains(&at), image_at(&taken_apart, at).map(|_| at));
    let runs: Vec<&[usize]> = drawn.chunk_by(|a, b| kind(*a) == kind(*b)).collect();
    let mut parts = Vec::with_capacity(runs.len());
    for run in &runs {
        let imaged = run.iter().any(|at| images.contains(at));
        others.appearance.items = run.iter().filter_map(|at| items.get(*at)).cloned().collect();
        let art = if !imaged && has_transform_art(&others) { drawn_pieces(d, &others) } else { None };
        let placing = placing.as_ref().filter(|_| imaged);
        parts.push(art.unwrap_or_else(|| unexpanded_copy(d, shown, placing, run)));
    }
    // The opacity mask of the path, and the group of the parts.
    let around = l.count_with_masks().saturating_sub(l.count()) + 1;
    let mut left = parts.iter().try_fold(budget.checked_sub(around)?, |left, part| left.checked_sub(part.count_with_masks()))?;
    let mut expanded = false;
    // What the expanded parts may still hold: an image past it is refused before its places are made.
    let mut generated = vectorcraft_doc::live::max_generated();
    for (run, part) in runs.iter().zip(&mut parts) {
        let room = left.saturating_add(part.count_with_masks());
        let image = run.first().and_then(|at| image_at(&taken_apart, *at));
        let definitions = Definitions::of(d);
        let made = if let Some(image) = image {
            expanded_image_within(d, image, (room, room.min(generated)), &mut *expand)
        } else if run.iter().any(|at| images.contains(at)) {
            None
        } else {
            others.appearance.items = run.iter().filter_map(|at| items.get(*at)).cloned().collect();
            if !others.appearance.items.iter().any(|i| picked(d, i)) {
                None
            } else if has_transform_art(&others) {
                expand_pieces(d, &others, room, &mut *expand)
            } else {
                expand(d, &others, room)
            }
        };
        let Some(made) = made.filter(|made| made.count_with_masks() <= room) else {
            definitions.restore(d);
            continue;
        };
        let count = made.count_with_masks();
        left = room.saturating_sub(count);
        generated = generated.saturating_sub(count);
        *part = made;
        expanded = true;
    }
    if expanded { assemble(d, shown, parts) } else { None }
}

/// The art the canvas draws for path `l` through separate objects
/// ([`reshape`](vectorcraft_render::effects::reshape)), with ids of its own ([`with_own_ids`]).
pub(crate) fn drawn_pieces(d: &mut Document, l: &Node) -> Option<Node> {
    let art = vectorcraft_render::effects::reshape(Some(d), l, None)?;
    Some(with_own_ids(d, art))
}

/// `art`, which the canvas draws for a path or compound shape, with new ids so that it can take the
/// place of that object. Random in a Transform effect takes its seed from the id, so the ones in the
/// paths of `art` get the values they have there, with Random off. The opacity mask of `art` moves to
/// the new art as it is, with the ids and the Random of its objects.
pub(crate) fn with_own_ids(d: &mut Document, mut art: Node) -> Node {
    fn settle(n: &mut Node) {
        settle_own(n);
        // The members of a compound path draw nothing of their own.
        if !matches!(n.kind, NodeKind::Compound { .. }) {
            n.children_mut().into_iter().flatten().for_each(|c| settle(Arc::make_mut(c)));
        }
    }
    let mask = art.extras_if_any().and_then(|e| e.mask.take());
    settle(&mut art);
    let mut own = d.reid(&art);
    if mask.is_some() {
        own.extras_mut().mask = mask;
    }
    own
}

/// Path `l`, which its effects make into separate objects, as the art the canvas draws
/// ([`drawn_pieces`]), each piece of the art replaced by what `expand` makes of it (`expand` gets the
/// piece and how many objects it may become; `None` keeps the piece with its own paints). The art has the
/// attributes and compound shape mode of `l` once ([`stand_in_once`]). `None` when the art would hold more
/// than `budget` objects or no piece expands.
pub fn expand_pieces(d: &mut Document, l: &Node, budget: usize, mut expand: impl FnMut(&mut Document, &Node, usize) -> Option<Node>) -> Option<Node> {
    let mut art = drawn_pieces(d, l)?;
    art.locked = l.locked;
    stand_in_once(&mut art, l);
    let mut left = budget.checked_sub(art.count_with_masks())?;
    let mut expanded = false;
    expand_piece_leaves(d, &mut art, &mut left, &mut expanded, &mut expand);
    expanded.then_some(art)
}

/// Replace each path and compound path under `n` (`n` included) by what `expand` makes of it, in
/// paint order. `left` is how many more objects the art may hold, and `expanded` is set when a path
/// is replaced.
fn expand_piece_leaves(
    d: &mut Document,
    n: &mut Node,
    left: &mut usize,
    expanded: &mut bool,
    expand: &mut impl FnMut(&mut Document, &Node, usize) -> Option<Node>,
) {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        let room = *left + n.count_with_masks();
        if let Some(new) = expand(d, n, room) {
            *left = room.saturating_sub(new.count_with_masks());
            *n = new;
            *expanded = true;
        }
        return;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
        expand_piece_leaves(d, Arc::make_mut(c), left, expanded, expand);
    }
}

/// Path `l` as the canvas paints its fills and strokes: its visible geometry effects applied to its
/// path (a plain path then), and every geometry effect of its own removed, with each raster effect
/// following the Transform effects after it
/// ([`without_geometry`](vectorcraft_render::effects::without_geometry)) and those of its fills and
/// strokes following its Transform effects
/// ([`follow_items`](vectorcraft_render::effects::follow_items)). `None` when it has no
/// visible geometry effect. The swatches and patterns that live-effect plug-ins painting their
/// pieces name are looked up in `doc`. This merges the pieces of such a plug-in, and the copies of a
/// Transform effect, into one path, so a path drawn through art of separate objects goes through
/// [`expand_drawn`] instead.
pub fn reshaped(doc: &Document, l: &Node) -> Option<Node> {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_carrying, has_geometry, without_geometry};
    if !has_geometry(&l.appearance.effects) {
        return None;
    }
    let (path, _) = node_path(l)?;
    let (g, carry) = apply_geometry_carrying(&l.appearance.effects, &path, path.bounds()?, &GeomContext { doc: Some(doc), ..GeomContext::of(l) });
    let mut m = with_path(l, g);
    // A fill that paints only the closed subpaths goes by those the path had before its effects.
    vectorcraft_render::effects::keep_parts(l, &mut m, Some(doc));
    // Its gradients move with the outline, as the canvas paints them.
    if carry.moves(&m.appearance) {
        carry.apply(&mut m.appearance);
    }
    // So do the raster effects of it and of its fills and strokes, by the Transform effects that
    // moved it.
    carry.hide_skipped(&mut m.appearance.effects);
    vectorcraft_render::effects::follow_items(&mut m);
    m.appearance.effects = without_geometry(&m.appearance.effects, l.id.0);
    Some(m)
}

/// Path `l` (outline `path`, box `bounds`) as its fill `item` paints it on the canvas, with its
/// outline, box and fill: when the fill has visible geometry effects, `l` with the outline they
/// make of `path` as a plain path, that outline's box, and the fill with its gradient moved along
/// with the outline.
pub fn fill_shape(doc: &Document, l: &Node, item: &AppearanceItem, path: &PathData, bounds: Rect) -> Option<(Node, PathData, Rect, AppearanceItem)> {
    use vectorcraft_render::effects::{GeomContext, apply_geometry_carrying, has_geometry};
    if !has_geometry(item.effects()) {
        return Some((l.clone(), path.clone(), bounds, item.clone()));
    }
    // In the fill's context, as drawing runs them: a plug-in effect is told which fill it is on.
    let (outline, carry) = apply_geometry_carrying(item.effects(), path, bounds, &GeomContext { doc: Some(doc), ..GeomContext::of(l) }.item(item));
    let b = outline.bounds()?;
    let mut one = Appearance { items: vec![item.clone()], ..Default::default() };
    if carry.moves(&one) {
        carry.apply(&mut one);
    }
    let mut moved = one.items.pop().unwrap_or_else(|| item.clone());
    carry.hide_skipped(moved.effects_mut());
    Some((with_path(l, outline.clone()), outline, b, moved))
}

/// Path or compound path `l` with `path` as its path, a plain path.
pub fn with_path(l: &Node, path: PathData) -> Node {
    let mut m = l.clone();
    m.kind = match &l.kind {
        NodeKind::Path { rule, clipping, guide, .. } => NodeKind::Path { path, rule: *rule, live: None, clipping: *clipping, guide: *guide },
        NodeKind::Compound { rule, .. } => NodeKind::Path { path, rule: *rule, live: None, clipping: false, guide: false },
        k => k.clone(),
    };
    m.set_clipping_path(l.is_clipping_path());
    m
}

/// A fill or stroke of a path by its index in the path's appearance, with the Rasterize image that
/// Transform effects place of it.
pub type ItemImage = (usize, PlacedImage);

/// The images that Transform effects place of the fills and strokes of path `l` that `taken_apart` picks
/// ([`PlacedImage::of_items`]).
pub fn item_images(l: &Node, taken_apart: impl Fn(&AppearanceItem) -> bool) -> Vec<ItemImage> {
    let mut images = PlacedImage::of_items(l);
    images.retain(|(at, _)| l.appearance.items.get(*at).is_some_and(&taken_apart));
    images
}

/// The image among `images` of the fill or stroke at index `at`.
pub fn image_at(images: &[ItemImage], at: usize) -> Option<&PlacedImage> {
    images.iter().find(|(i, _)| *i == at).map(|(_, image)| image)
}

/// What `expand` makes of the art in `image`, where the Transform effects place the image
/// ([`PlacedImage::placed`]). Art of separate objects, such as copies that each paint a gradient by
/// themselves ([`images_transform_art`](vectorcraft_render::effects::images_transform_art)), is expanded
/// object by object ([`expand_pieces`]). `expand` gets a path and how many objects it may become. `None`
/// when it makes nothing, or more than `limit` objects once placed.
pub fn expanded_image(
    d: &mut Document,
    image: &PlacedImage,
    limit: usize,
    expand: impl FnMut(&mut Document, &Node, usize) -> Option<Node>,
) -> Option<Node> {
    expanded_image_within(d, image, (limit, limit), expand)
}

/// [`expanded_image`] with `limit` objects for the art in the image and `placed` for all its places. Past
/// `placed` it reports an incomplete effect.
fn expanded_image_within(
    d: &mut Document,
    image: &PlacedImage,
    (limit, placed): (usize, usize),
    mut expand: impl FnMut(&mut Document, &Node, usize) -> Option<Node>,
) -> Option<Node> {
    let art = if vectorcraft_render::effects::images_transform_art(&image.art) {
        expand_pieces(d, &image.art, limit, expand)?
    } else {
        expand(d, &image.art, limit)?
    };
    image.placed(d, art, placed)
}

/// Path `l` for the copies of it whose Rasterize images its own Transform effects place
/// ([`places_item_images`](vectorcraft_render::effects::places_item_images)): a plain path reshaped by
/// its visible geometry effects before the Transform effects at their end, with those Transform
/// effects as its only effects. `None` when they place no such image.
pub fn placing_images(doc: &Document, l: &Node) -> Option<Node> {
    use vectorcraft_render::effects::{is_geometry, pin_transforms, places_item_images};
    if !places_item_images(l) {
        return None;
    }
    let mut own = l.clone();
    // Its own Transform effects keep the reference points that its raster effects give them.
    let items = std::mem::take(&mut own.appearance.items);
    pin_transforms(&mut own);
    own.appearance.items = items;
    own.appearance.effects.retain(|e| e.visible && is_geometry(&e.id));
    let end = own.appearance.effects.iter().rposition(|e| e.id != "distort.transform").map_or(0, |last| last + 1);
    let transforms = own.appearance.effects.split_off(end);
    if transforms.is_empty() {
        return None;
    }
    let mut placing = match reshaped(doc, &own) {
        Some(reshaped) => reshaped,
        None => with_path(&own, node_path(&own)?.0),
    };
    placing.appearance.effects = transforms;
    Some(placing)
}

/// The indices of the fills of path `l`, and of the strokes that Outline Stroke does not outline
/// ([`outlinable`]), whose Rasterize image a Transform effect of theirs or of the path places
/// ([`PlacedImage::item_indices`]).
pub fn placed_image_items(l: &Node) -> Vec<usize> {
    let stays = |item: &AppearanceItem| !matches!(item, AppearanceItem::Stroke(st) if outlinable(st));
    let mut images = PlacedImage::item_indices(l);
    images.retain(|at| l.appearance.items.get(*at).is_some_and(stays));
    images
}

/// The fills and strokes of path `l` at the indices `items`, which stay beside its expanded fills or
/// outlined strokes, on a copy of the path ([`styled_copy`]) with their own effects. When the Transform
/// effects of the path place an image of theirs, the copy is one of `placing` ([`placing_images`]) and
/// has those Transform effects. The Transform effects with Random on get the values that they take by
/// the id of `l`, with Random off: the copy has another id.
pub fn unexpanded_copy(d: &mut Document, l: &Node, placing: Option<&Node>, items: &[usize]) -> Node {
    let painted = |n: &Node| {
        let mut own = n.clone();
        own.appearance.items = items.iter().filter_map(|i| n.appearance.items.get(*i)).cloned().collect();
        vectorcraft_doc::random_transform::settle_own(&mut own);
        own
    };
    let placing = placing.map(painted).filter(vectorcraft_render::effects::places_item_images);
    let effects = placing.as_ref().map(|p| p.appearance.effects.clone()).unwrap_or_default();
    let mut own = placing.unwrap_or_else(|| painted(l));
    let items = std::mem::take(&mut own.appearance.items);
    let mut copy = styled_copy(d, &own, items);
    copy.appearance.effects = effects;
    copy
}

/// The effects of fill `f` of path `l` that stay on its expanded art: all but its geometry effects,
/// which shape the outline it paints ([`fill_shape`]), with each raster effect following the
/// Transform effects after it ([`without_geometry`](vectorcraft_render::effects::without_geometry)).
pub fn fill_effects(l: &Node, f: &FillLayer) -> Vec<vectorcraft_doc::Effect> {
    vectorcraft_render::effects::without_geometry(&f.effects, l.id.0)
}

/// Expand the pattern fills under `root` that paint a transparent or colorized image, or a shape, mesh or
/// type with transparency, into the tiles they paint ([`expand_patterns_where`]), so each object of a tile
/// becomes an object of its own; the other pattern fills stay. A tile image counts when its key is in
/// `see_through` (it has see-through pixels), or when it has a colorize paint that `colorize` counts. Any of
/// this art counts when it, a group in the tile art, the fill, the shape or a group the shape is in has
/// opacity or a blending mode. Blends, envelopes, repeats and Intertwine groups that hold such a fill are
/// expanded first ([`expand_live_with_transparent_image_patterns`]). Hidden shapes and shapes in hidden
/// groups or layers and in template layers stay as they are. Clipping paths stay too, as do members
/// of compound paths and shapes ([`only_shapes`]). A pattern fill in tile art counts
/// too, down to the [`MAX_TILE_DEPTH`] tiles the canvas draws one inside another, and the tile art
/// the expansion makes is expanded again for it. The patterns inside that many tiles stay in one
/// paint ([`PatternDef::stand_in_paint`]). A pattern fill stays, and a live object stays live, when
/// its art would take the expanded art past [`MAX_GENERATED`](vectorcraft_doc::live::MAX_GENERATED) objects, and a
/// pattern fill whose tiles make more copies than a page can hold ([`copies_in_tiles_fit`]) stays too.
/// Returns how many objects changed.
pub fn expand_transparent_image_patterns(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
) -> Result<usize> {
    expand_transparent_image_patterns_within(d, root, see_through, colorize, vectorcraft_doc::live::max_generated())
}

/// [`expand_transparent_image_patterns`] with the expanded art held to `budget` objects.
pub fn expand_transparent_image_patterns_within(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    budget: usize,
) -> Result<usize> {
    expand_transparent_image_patterns_noting(d, root, see_through, colorize, budget, &mut HashSet::new())
}

/// [`expand_transparent_image_patterns_within`], with the ids of the art that takes the place of the
/// shapes whose pattern fills it expands added to `expanded`.
pub(crate) fn expand_transparent_image_patterns_noting(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    budget: usize,
    expanded: &mut HashSet<NodeId>,
) -> Result<usize> {
    let mut changed = 0;
    let made = std::cell::Cell::new(0usize);
    // Each pass brings the patterns in the expanded tiles' art up one level.
    for levels in (1..=MAX_TILE_DEPTH).rev() {
        let live = expand_live_with_transparent_image_patterns(d, root, see_through, colorize, levels, &made, budget)?;
        let (_, n) = replace_leaves(d, root, |d, l| {
            // Past the budget, and for most leaves, which have no pattern fill, skip the ancestry walk.
            if made.get() >= budget || !l.appearance.items.iter().any(|i| pattern_fill(d, i).is_some()) {
                return Ok(None);
            }
            if l.is_clipping_path() || d.parent_of(l.id).and_then(|id| d.node(id)).is_some_and(|parent| parent.clips_by(l)) || only_shapes(d, l) {
                return Ok(None);
            }
            // The expanded art would be shown.
            if !d.ancestry(l.id).unwrap_or_default().iter().filter_map(|a| d.node(*a)).all(drawn) {
                return Ok(None);
            }
            let which = |d: &Document, i: &AppearanceItem| transparent_pattern_paint(d, l, i, see_through, colorize, levels, false);
            let definitions = Definitions::of(d);
            // The writer of a fill that stays warns about what it writes for it.
            let Some(art) = expand_patterns_where(d, l, which, budget - made.get(), &mut PatternsKept::default()) else { return Ok(None) };
            // The copies of the shape's other items count too.
            let count = art.count_with_masks();
            if count > budget - made.get() || !copies_in_tiles_fit(&art) {
                definitions.restore(d);
                return Ok(None);
            }
            made.set(made.get() + count);
            expanded.insert(art.id);
            Ok(Some(art))
        })?;
        if live + n == 0 {
            break;
        }
        changed += live + n;
    }
    Ok(changed)
}

/// Can a page hold the tiles in `art`, which a pattern fill was expanded to, with the copies that
/// the effects in them make? The limit is that of the writers on the tiles of a page
/// ([`TileWork`](vectorcraft_render::effects::TileWork)). Past it, flattening the tiles would hold every
/// copy, and the writer of a fill that stays says what it draws in place of the tiles. Tiles without such
/// effects have no limit here.
fn copies_in_tiles_fit(art: &Node) -> bool {
    use vectorcraft_render::effects::{TileWork, copied_size, holds_copying_effects};

    !holds_copying_effects(art) || copied_size(art) <= TileWork::default().left()
}

/// Whether a layer of `d` holds a pattern fill that [`expand_transparent_image_patterns`] would
/// expand with `see_through` and `colorize` ([`holds_transparent_image_patterns`]).
pub fn has_transparent_image_patterns(d: &Document, see_through: &BTreeSet<String>, colorize: &dyn Fn(&Document, &Node) -> bool) -> bool {
    d.layers.iter().any(|l| holds_transparent_image_patterns(d, l, see_through, colorize, false))
}

/// Whether `n`, art of `d`, is or holds a shown path or compound path (in groups, blends,
/// envelopes, repeats and Intertwine groups) with a pattern fill that
/// [`transparent_pattern_paint`] counts. With `painted_clips`, include patterns painted by clipping
/// paths when checking entire groups for flattening. Guides and template layers do not count.
pub fn holds_transparent_image_patterns(
    d: &Document,
    n: &Node,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    painted_clips: bool,
) -> bool {
    holds_transparent_image_patterns_within(d, n, see_through, colorize, MAX_TILE_DEPTH, painted_clips, false)
}

/// [`holds_transparent_image_patterns`] counting the patterns in tile art down to `levels`.
fn holds_transparent_image_patterns_within(
    d: &Document,
    n: &Node,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    levels: u32,
    painted_clips: bool,
    clip_child: bool,
) -> bool {
    if !drawn(n) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } => false,
        _ if !painted_clips && (clip_child || n.is_clipping_path()) => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let include_stroke = painted_clips && (clip_child || n.is_clipping_path());
            n.appearance.items.iter().any(|i| transparent_pattern_paint(d, n, i, see_through, colorize, levels, include_stroke))
        }
        _ => {
            let clip_at = n.clipping_path_index();
            n.children().into_iter().flatten().enumerate().any(|(index, child)| {
                holds_transparent_image_patterns_within(d, child, see_through, colorize, levels, painted_clips, clip_at == Some(index))
            })
        }
    }
}

/// Whether `n`, art of `d` with its transparent pattern fills expanded as far as they can be
/// ([`expand_transparent_image_patterns`]), is or holds a path or compound path that still draws such a
/// fill as tiles, as `written` says: one whose tiles cannot be placed ([`pattern_tiles`]) or make too
/// many objects. Clipping paths and the members of compound paths and shapes are never expanded and do
/// not count.
pub(crate) fn keeps_transparent_tiles(
    d: &Document,
    n: &Node,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    written: TilesWritten<'_>,
) -> bool {
    if !drawn(n) {
        return false;
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } => false,
        _ if n.is_clipping_path() => false,
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let keeps = |i: &AppearanceItem| {
                pattern_fill(d, i).is_some()
                    && transparent_pattern_paint(d, n, i, see_through, colorize, MAX_TILE_DEPTH, false)
                    && lays_tiles(d, n, i, written)
            };
            n.appearance.items.iter().any(keeps) && !only_shapes(d, n)
        }
        _ => {
            // Fills drawn at another size than their own can fit there.
            let written = if members_keep_size(n) { written } else { TilesWritten::All };
            let clip_at = n.clipping_path_index();
            n.children()
                .into_iter()
                .flatten()
                .enumerate()
                .any(|(index, child)| clip_at != Some(index) && keeps_transparent_tiles(d, child, see_through, colorize, written))
        }
    }
}

/// Whether `n` is a group or layer that draws its members at their own size: one without geometry effects.
/// The other containers are live objects, which can draw theirs at another size.
fn members_keep_size(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && !vectorcraft_render::effects::has_geometry(&n.appearance.effects)
}

/// Whether `shows` finds something in `d` when nothing shows in the tiles of the pattern fills that a writer
/// with limits on the tiles of a page draws in one paint ([`TilesWritten::WithinLimits`] of `pages`).
pub(crate) fn shows_past_one_paint_fills(d: &Document, pages: &[Rect], shows: &dyn Fn(&Document) -> bool) -> bool {
    if !shows(d) {
        return false;
    }
    // Measuring the tiles takes longer than the search, so it waits until the answer depends on them.
    let Some(bare) = without_fills(d, &|_, _| true) else { return true };
    let one_paint = |n: &Node, i: &AppearanceItem| !lays_tiles(d, n, i, TilesWritten::WithinLimits(pages));
    shows(&bare) || without_fills(d, &one_paint).is_none_or(|d| shows(&d))
}

/// `d` without the pattern fills that `left_out` picks, or `None` when it picks none. Fills in live objects,
/// and in groups and layers with geometry effects, stay: they are drawn at other sizes than their own. So
/// do those of clipping paths.
fn without_fills(d: &Document, left_out: &dyn Fn(&Node, &AppearanceItem) -> bool) -> Option<Document> {
    let mut found = vec![];
    for layer in &d.layers {
        collect_fills(d, layer, left_out, &mut found);
    }
    if found.is_empty() {
        return None;
    }
    let mut stripped = d.clone();
    for (id, rows) in found {
        let items = &mut stripped.node_mut(id)?.appearance.items;
        let mut at = 0..;
        items.retain(|_| at.next().is_none_or(|at| !rows.contains(&at)));
    }
    Some(stripped)
}

/// Add the paths under `n` with a fill that [`without_fills`] leaves out to `found`, each with the places of
/// those fills in its appearance.
fn collect_fills(d: &Document, n: &Node, left_out: &dyn Fn(&Node, &AppearanceItem) -> bool, found: &mut Vec<(NodeId, Vec<usize>)>) {
    if !drawn(n) || n.is_clipping_path() {
        return;
    }
    match &n.kind {
        NodeKind::Path { guide: true, .. } => {}
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            let picked = |i: &AppearanceItem| pattern_fill(d, i).is_some() && left_out(n, i);
            let rows: Vec<usize> = n.appearance.items.iter().enumerate().filter(|(_, i)| picked(i)).map(|(at, _)| at).collect();
            if !rows.is_empty() {
                found.push((n.id, rows));
            }
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if members_keep_size(n) => {
            let clip_at = n.clipping_path_index();
            for (_, child) in children.iter().enumerate().filter(|(index, _)| clip_at != Some(*index)) {
                collect_fills(d, child, left_out, found);
            }
        }
        _ => {}
    }
}

/// Which pattern fills a writer draws as their tiles. It draws the others in one paint, with a warning.
#[derive(Clone, Copy)]
pub(crate) enum TilesWritten<'a> {
    /// Every fill, as a pattern of the file, also one of more tiles than a fill places.
    All,
    /// Those of no more tiles than a fill places, when the tiles over the whole shape, or those over one of
    /// these pages, hold no more than a page can ([`TileWork`](vectorcraft_render::effects::TileWork)).
    WithinLimits(&'a [Rect]),
}

/// Whether pattern fill `item` of path `l` lays tiles over the shape it paints that `written` says are
/// written. The copies that the effects of the tiles make count. A fill whose pattern an effect of `l` or of
/// the fill moves is not measured, as the writers draw its tiles where the effect puts them.
fn lays_tiles(d: &Document, l: &Node, item: &AppearanceItem, written: TilesWritten<'_>) -> bool {
    use vectorcraft_brush::BrushLookup;
    use vectorcraft_render::effects::{TileWork, TileWriter, TypeStrokes, copied_size, moves_patterns};

    let moved = moves_patterns(&l.appearance.effects) || moves_patterns(item.effects());
    let written = if moved { TilesWritten::All } else { written };
    let reshaped = reshaped(d, l);
    let l = reshaped.as_ref().unwrap_or(l);
    let bounds = node_path(l).and_then(|(path, _)| {
        let bounds = path.bounds()?;
        fill_shape(d, l, item, &path, bounds).map(|(_, _, bounds, _)| bounds)
    });
    let (Some((_, def, xf)), Some(bounds)) = (pattern_fill(d, item), bounds) else { return false };
    let too_many = def.exceeds_tile_limit(xf, bounds);
    let TilesWritten::WithinLimits(pages) = written else {
        return too_many || !def.offsets_covering(xf.inverse().transform_rect_bbox(bounds)).is_empty();
    };
    if too_many {
        return false;
    }
    let mut work = TileWork::default();
    let room = work.left();
    let copied = def.art.iter().filter_map(|a| without_undrawn(a)).map(|a| copied_size(&a)).fold(0, usize::saturating_add);
    // Print jobs can write type as text, which holds less than its outlines.
    let writer = TileWriter {
        type_strokes: TypeStrokes::InType,
        trimmed_outlines: true,
        clipped_strokes: true,
        diamond_quadrants: true,
        ..TileWriter::default()
    }
    .drawn_under(xf);
    let brushes = BrushLookup::default();
    let mut brush_art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
        let (brush, path) = (brushes.stroke(d, st)?, path?);
        Some(vectorcraft_brush::stroke_pieces_within(d, &brush, path, st, left))
    };
    let mut fit = |area: Rect| {
        let count = def.offsets_covering(xf.inverse().transform_rect_bbox(area)).len();
        count > 0 && copied.saturating_mul(count) <= room && work.reserve(d, def, count, writer, &mut brush_art)
    };
    fit(bounds) || pages.iter().map(|page| bounds.intersect(*page)).any(|area| area.area() > 0.0 && fit(area))
}

/// Tile art `n` without guides or hidden or clear objects and paint rows. Blend members stay for the steps.
fn without_undrawn(n: &Node) -> Option<Node> {
    let mut n = (n.visible && n.opacity > 0.0 && !matches!(n.kind, NodeKind::Path { guide: true, .. })).then(|| n.clone())?;
    // An overprinting row without a paint is written on separation plates.
    let written = |i: &AppearanceItem| {
        let wide = !matches!(i, AppearanceItem::Stroke(st) if st.width <= 0.0);
        wide && i.visible() && i.opacity() > 0.0 && (!i.paint().is_none() || i.overprint())
    };
    n.appearance.items.retain(written);
    if !matches!(n.kind, NodeKind::Blend { .. })
        && let Some(children) = n.children_mut()
    {
        *children = children.iter().filter_map(|c| without_undrawn(c)).map(Arc::new).collect();
    }
    // A compound path is written as one path of its members' outlines, without their paint and effects.
    if matches!(n.kind, NodeKind::Compound { .. })
        && let Some((path, _)) = node_path(&n)
    {
        n = with_path(&n, path);
    }
    Some(n)
}

/// Whether `n` is shown and isn't a template layer.
fn drawn(n: &Node) -> bool {
    n.visible && !matches!(n.kind, NodeKind::Layer { template: true, .. })
}

/// Fresh ids for everything under `n`: copies of the same art share theirs.
pub fn fresh_ids(d: &mut Document, n: &mut Node) {
    n.remap_blend_child_ids(|n| {
        for c in n.children_mut().into_iter().flatten() {
            let c = Arc::make_mut(c);
            d.set_fresh_id(c);
            fresh_ids(d, c);
        }
    });
}

/// Whether `l` is inside a compound path or shape that paints its area with the compound's appearance
/// ([`Document::appearance_owner`]). The clipped art a gradient or pattern fill expands to can
/// reach outside the path, so it would change that area.
pub fn only_shapes(d: &Document, l: &Node) -> bool {
    d.appearance_owner(l).id != l.id
}

/// Live object `n` of `d` as the art its geometry effects make, with its other effects live
/// ([`reshape`](vectorcraft_render::effects::reshape)), so the tiles of the pattern fills in it cover
/// the shapes as they are drawn. `None` when it has no visible geometry effect, when one cannot be
/// applied in full, and with a 3D effect, which builds its faces from the art between them.
fn reshaped_live(d: &Document, n: &Node) -> Option<Node> {
    use vectorcraft_render::effects::{is_three_d, reshape, try_whole_effects};
    if n.appearance.effects.iter().any(|e| e.visible && is_three_d(&e.id)) {
        return None;
    }
    try_whole_effects(|| reshape(Some(d), n, None)).ok().flatten()
}

/// Expand the shown blends, envelopes, repeats and Intertwine groups under `root` that hold a
/// pattern fill [`holds_transparent_image_patterns_within`] counts with `levels` into the art the exporters write for
/// them ([`expand_live_deep`](vectorcraft_render::effects::expand_live_deep), under one budget for
/// everything nested in each), so the shapes they draw are leaves. Members of compound paths and
/// shapes stay live ([`only_shapes`]). The art has the object's
/// attributes, its mode in a compound shape ([`Node::stand_in_for`]) and its effects: the geometry
/// effects applied ([`reshaped_live`]) and the others live, or all of them live
/// ([`take_live_effects`](vectorcraft_render::effects::take_live_effects)). The objects that art holds
/// count in `made`, and an object whose art would take `made` past `budget` stays live. Returns how
/// many were expanded.
fn expand_live_with_transparent_image_patterns(
    d: &mut Document,
    root: NodeId,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    levels: u32,
    made: &std::cell::Cell<usize>,
    budget: usize,
) -> Result<usize> {
    use vectorcraft_render::effects;

    fn outermost(
        d: &Document,
        n: &Node,
        see_through: &BTreeSet<String>,
        colorize: &dyn Fn(&Document, &Node) -> bool,
        levels: u32,
        out: &mut Vec<NodeId>,
    ) {
        if !drawn(n) {
            return;
        }
        match &n.kind {
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
                if !only_shapes(d, n) && holds_transparent_image_patterns_within(d, n, see_through, colorize, levels, false, false) {
                    out.push(n.id);
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                children.iter().for_each(|c| outermost(d, c, see_through, colorize, levels, out));
            }
            _ => {}
        }
    }
    let mut live = vec![];
    if let Some(n) = d.node(root) {
        outermost(d, n, see_through, colorize, levels, &mut live);
    }
    let mut count = 0;
    for id in &live {
        if made.get() >= budget {
            break;
        }
        let Some(n) = d.node(*id) else { continue };
        let _marks = crate::intertwine::marks_around(d, *id);
        // Random Transform effects take their seed from the ids: bake them first ([`bake_seeded`]),
        // and leave the object live when that can't be done.
        let clipping = crate::analysis::in_clipping_path(d, *id);
        let mut applied = false;
        let art = crate::intertwine::evaluated_for(d, *id, || {
            let reshaped = if clipping { None } else { reshaped_live(d, n) };
            applied = reshaped.is_some();
            Ok(reshaped.unwrap_or_else(|| effects::expand_live_deep(Some(d), n)))
        })?;
        let Some(mut g) = bake_seeded(d, &art) else { continue };
        // An object whose art would take the expanded art past the budget stays live.
        let size = g.count_with_masks();
        if size > budget - made.get() {
            continue;
        }
        made.set(made.get() + size);
        g.id = *id;
        if vectorcraft_doc::live::draws_as_one_element(n) {
            g.knockout = vectorcraft_doc::live::group_knockout(n, crate::envelope::in_knockout_group(d, *id));
        }
        g.stand_in_for(n);
        if applied {
            effects::settle_object_pieces(d, &mut g, clipping);
        } else {
            effects::take_live_effects(d, &mut g, n, clipping);
        }
        fresh_ids(d, &mut g);
        *d.node_mut(*id).ok_or(EngineError::NoNode(*id))? = g;
        count += 1;
    }
    Ok(count)
}

/// Whether a pattern painted by `i` holds transparency, including the paint and shape opacity
/// and blending mode. With `include_stroke`, also check a clipping path's painted stroke.
fn transparent_pattern_paint(
    d: &Document,
    l: &Node,
    i: &AppearanceItem,
    see_through: &BTreeSet<String>,
    colorize: &dyn Fn(&Document, &Node) -> bool,
    levels: u32,
    include_stroke: bool,
) -> bool {
    let shape = d.ancestry(l.id).unwrap_or_default().iter().filter_map(|a| d.node(*a)).any(blended);
    TileSearch { d, keys: see_through, colorize, stand_ins: Default::default(), seen: Default::default() }.paint(i, shape, levels, include_stroke)
}

/// A search of pattern tiles for art that needs flattening.
struct TileSearch<'a> {
    d: &'a Document,
    /// The keys of the images with see-through pixels.
    keys: &'a BTreeSet<String>,
    /// Which colorize paints count.
    colorize: &'a dyn Fn(&Document, &Node) -> bool,
    stand_ins: StandIns,
    /// The answers for the patterns looked at, by name, transparency around the fill and levels, so that
    /// each is walked once.
    seen: std::cell::RefCell<std::collections::HashMap<(&'a str, bool, u32), bool>>,
}

impl<'a> TileSearch<'a> {
    /// Whether `i` paints pattern tiles with transparency down to `levels` patterns. A pattern
    /// inside the last tile is drawn in one paint, which counts when it is see-through.
    fn paint(&self, i: &AppearanceItem, on: bool, levels: u32, include_stroke: bool) -> bool {
        if !i.visible() || matches!(i, AppearanceItem::Stroke(stroke) if !include_stroke || stroke.width <= 0.0) {
            return false;
        }
        let Paint::Pattern { pattern, xf } = i.paint() else { return false };
        if !xf.inverse().is_finite() {
            return false;
        }
        let Some(def) = self.d.pattern(pattern) else { return false };
        if levels == 0 {
            return !def.art.is_empty() && self.one_paint_shows_through(def);
        }
        self.tiles(def, on || i.opacity() < 1.0 || i.blend() != BlendMode::Normal, levels)
    }

    /// Whether the one paint of `def` is see-through.
    fn one_paint_shows_through(&self, def: &PatternDef) -> bool {
        let found = self.stand_ins.of(self.d, def);
        !found.paint.is_none() && found.opacity < 1.0
    }

    /// Whether the tiles of `def` hold transparency down to `levels` patterns, them included.
    fn tiles(&self, def: &'a PatternDef, on: bool, levels: u32) -> bool {
        let key = (def.name.as_str(), on, levels);
        if let Some(&known) = self.seen.borrow().get(&key) {
            return known;
        }
        let found = def.art.iter().any(|a| self.art(a, on, levels - 1));
        self.seen.borrow_mut().insert(key, found);
        found
    }

    /// Whether visible tile art `n` needs flattening: image pixel alpha or colorization, transparent
    /// painted shapes or type, or patterns containing such art down to `levels` patterns. Pattern strokes
    /// are checked only at `levels == 0`, where their pattern is drawn in one paint. `on` carries
    /// object and group opacity, blending and opacity masks into visible art. The art of symbols,
    /// inline graphics, placed documents and brushes, and the patterns that characters are painted with,
    /// are left to [`symbol_art_shows_transparency`](crate::symbol_art_shows_transparency),
    /// [`placed_art_shows_transparency`](crate::placed_art_shows_transparency) and
    /// [`brush_art_shows_transparency`](crate::brush_art_shows_transparency).
    fn art(&self, n: &Node, on: bool, levels: u32) -> bool {
        let (d, colorize) = (self.d, self.colorize);
        if !n.visible || matches!(n.kind, NodeKind::Path { guide: true, .. }) {
            return false;
        }
        let on = on || blended(n) || n.extras().mask.as_ref().is_some_and(|m| !m.disabled);
        match &n.kind {
            NodeKind::Image(im) => {
                let shown = d.shown_image(n, im);
                let colorized = n.extras().colorize.is_some() && d.image_blob(&shown).is_none_or(vectorcraft_doc::ImageBlob::takes_colorize);
                let counted = n.extras().colorize.is_some() && colorize(d, n);
                // A colorized image that `colorize` leaves out is written in its color.
                on || counted || (!colorized && (self.keys.contains(&im.key) || self.keys.contains(&shown.key)))
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                (draws_shape(n) && (on || n.shows_transparency_with(&|c| colorize(d, c))))
                    || n.appearance.items.iter().any(|i| self.paint(i, on, levels, levels == 0))
            }
            NodeKind::Mesh(mesh) => on || mesh.points.iter().any(|p| p.opacity < 1.0),
            NodeKind::Text(t) => {
                // Characters count whatever their paint is, as color glyphs draw without one, but not
                // when their measured ink is empty.
                let inked = t.ink() != Some(None);
                let characters = t.runs.iter().any(|run| (inked && !run.text.is_empty()) || run.inline.is_some());
                (characters && (on || n.shows_transparency_with(&|c| colorize(d, c))))
                    // The effects of the type draw its frame too.
                    || n.type_path_shape().is_some_and(|shape| self.art(&shape, on || n.appearance.effects.iter().any(|e| e.visible), levels))
            }
            _ => n.children().is_some_and(|ch| ch.iter().any(|c| self.art(c, on, levels))),
        }
    }
}

/// Whether path or compound path `n` draws anything: a fill or stroke that does, or an effect that
/// draws without them.
fn draws_shape(n: &Node) -> bool {
    use vectorcraft_render::effects;

    let look = &n.appearance;
    look.items.iter().any(effects::draws) || effects::paints_without_input(&look.effects) || look.has_crop_marks() || effects::has_painted_effects(n)
}

/// Whether `n` has opacity or a blending mode of its own.
fn blended(n: &Node) -> bool {
    n.opacity < 1.0 || n.blend != BlendMode::Normal
}

/// Why the tiles of a pattern fill aren't made ([`pattern_tiles`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoTiles {
    /// They would hold more objects than the caller has room for.
    Budget,
    /// There are too many tile positions, the tiles are too far from the pattern's origin to number
    /// ([`PatternDef::exceeds_tile_limit`]), or their art exceeds [`MAX_TILE_WORK`].
    Limit,
    /// They hold art that can't be placed as the canvas draws it.
    Art,
}

/// Why pattern fills stay that [`expand_patterns_where`] was to expand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PatternsKept {
    /// A fill has too many tile positions, tiles too far from the pattern's origin to number,
    /// or tile art that exceeds [`MAX_TILE_WORK`].
    pub over_limit: bool,
    /// The tiles of one hold art that can't be placed as the canvas draws it, such as a symbol instance in a
    /// scaled pattern.
    pub unplaced_art: bool,
}

impl PatternsKept {
    /// Take the reason into account, and give it back.
    fn note(&mut self, reason: NoTiles) -> NoTiles {
        self.over_limit |= reason == NoTiles::Limit;
        self.unplaced_art |= reason == NoTiles::Art;
        reason
    }

    fn has_reason(self) -> bool {
        self.over_limit || self.unplaced_art
    }

    /// These reasons and those of `other`.
    pub fn union(self, other: Self) -> Self {
        Self { over_limit: self.over_limit || other.over_limit, unplaced_art: self.unplaced_art || other.unplaced_art }
    }
}

/// The engine's `expand_patterns` for only the pattern fills `which` picks: the others stay like the other
/// items, as does a pattern fill whose tiles would take the tiles of `l` past `budget` objects or
/// whose tiles have a stroke that cannot be outlined for placement. When Transform effects place the
/// Rasterize image of the path or of a pattern fill, the fill expands in that image
/// ([`expanded_image`]), and `l` or the fill stays when its copies do not fit. A
/// path drawn through art of separate objects is expanded object by object ([`expand_drawn`]).
/// Adds patterns and swatches to `d` that the returned art names, and removes them on `None`.
/// Callers that discard the art can remove them with [`Definitions`]. `kept` records tile limits and
/// tile art that can't be placed for the selected fills.
pub fn expand_patterns_where(
    d: &mut Document,
    l: &Node,
    which: impl Fn(&Document, &AppearanceItem) -> bool,
    budget: usize,
    kept: &mut PatternsKept,
) -> Option<Node> {
    let definitions = Definitions::of(d);
    let picked = |d: &Document, i: &AppearanceItem| pattern_fill(d, i).is_some() && which(d, i);
    let art = expand_drawn(d, l, budget, &picked, &mut |d, piece, room| expand_or_restore(d, piece, &which, room, kept));
    if art.is_none() {
        definitions.restore(d);
    }
    art
}

/// [`expand_piece_patterns`] of a piece that can stay beside pieces that expand: the patterns and
/// swatches it adds to `d` are removed when it stays.
fn expand_or_restore(
    d: &mut Document,
    piece: &Node,
    which: &dyn Fn(&Document, &AppearanceItem) -> bool,
    room: usize,
    kept: &mut PatternsKept,
) -> Option<Node> {
    let definitions = Definitions::of(d);
    let art = expand_piece_patterns(d, piece, which, room, kept);
    if art.is_none() {
        definitions.restore(d);
    }
    art
}

/// [`expand_patterns_where`] of a path that is not drawn through art of separate objects.
fn expand_piece_patterns(
    d: &mut Document,
    l: &Node,
    which: &dyn Fn(&Document, &AppearanceItem) -> bool,
    budget: usize,
    kept: &mut PatternsKept,
) -> Option<Node> {
    if !matches!(l.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        || !l.appearance.items.iter().any(|i| pattern_fill(d, i).is_some() && which(d, i))
    {
        return None;
    }
    if let Some(image) = PlacedImage::of(l) {
        // The opacity mask of `l`, and the group that its transparency can need.
        let around = l.count_with_masks().saturating_sub(l.count()) + usize::from(blended(l));
        let room = budget.saturating_sub(around);
        let placed = expanded_image(d, &image, room, |d, art, room| expand_or_restore(d, art, which, room, kept))?;
        return Some(stand_in(d, l, placed));
    }
    let images = item_images(l, |i| pattern_fill(d, i).is_some() && which(d, i));
    let reshaped = reshaped(d, l);
    let placing = reshaped.as_ref().and_then(|_| placing_images(d, l));
    let l = reshaped.as_ref().unwrap_or(l);
    let (path, _) = node_path(l)?;
    let bounds = path.bounds()?;
    let mut parts = vec![];
    let mut rest = vec![];
    let mut expanded = false;
    // What `assemble` adds around the tiles when every picked fill expands: a copy of the path for
    // each run of other items, a group around the parts and one for the path's transparency, and
    // the path's opacity mask.
    let (mut copies, mut run, mut picked) = (0usize, false, vec![]);
    for i in &l.appearance.items {
        if let Some((f, _, _)) = pattern_fill(d, i).filter(|_| which(d, i)) {
            run = false;
            picked.push(f.opacity < 1.0 || f.blend != BlendMode::Normal);
        } else if i.visible() && !i.paint().is_none() && !run {
            (copies, run) = (copies + 1, true);
        }
    }
    let group = copies + picked.len() > 1 || !l.appearance.effects.is_empty();
    // A lone tile group with transparency of its own goes in a group for the path's.
    let transparency = blended(l) && !group && picked.first().is_some_and(|b| *b);
    let around = copies.saturating_mul(l.count()) + usize::from(group) + usize::from(transparency) + l.count_with_masks().saturating_sub(l.count());
    let mut left = budget.saturating_sub(around);
    // A fill that expands while others follow leaves room for the copy and group that those take
    // if they don't fit, and once one doesn't fit, the ones after it stay too.
    let (mut later, mut full) = (picked.len(), false);
    for (at, item) in l.appearance.items.iter().enumerate() {
        let fill = pattern_fill(d, item).filter(|_| which(d, item)).map(|(f, def, xf)| (f, def.clone(), xf));
        let is_picked = fill.is_some();
        later -= usize::from(is_picked);
        let room = if later > 0 { left.saturating_sub(l.count() + 1) } else { left };
        let image = image_at(&images, at).filter(|_| !full);
        let definitions = Definitions::of(d);
        let mut image_kept = PatternsKept::default();
        let placed =
            image.and_then(|image| expanded_image(d, image, room, |d, art, room| expand_or_restore(d, art, which, room, &mut image_kept)));
        *kept = kept.union(image_kept);
        // A tile limit or unplaced tile art leaves the budget available for later fills.
        full |= image.is_some() && placed.is_none() && budget < usize::MAX && !image_kept.has_reason();
        let tiles = fill.filter(|_| !full && image.is_none()).and_then(|(f, def, xf)| {
            let (fl, _, bounds, _) = fill_shape(d, l, item, &path, bounds)?;
            let t = pattern_tiles(d, &def, xf, bounds, room).map_err(|reason| kept.note(reason));
            full |= matches!(t, Err(NoTiles::Budget));
            t.ok().filter(|t| !t.is_empty()).map(|t| (f, fl, t, def))
        });
        let art = placed.or_else(|| tiles.and_then(|(f, fl, t, def)| tile_art(d, &fl, f, &t, &def)));
        full |= art.as_ref().is_some_and(|a| a.count_with_masks() > room);
        let Some(art) = art.filter(|a| a.count_with_masks() <= room) else {
            definitions.restore(d);
            // Reserve the path copy for a picked fill that stays.
            if is_picked {
                left = left.saturating_sub(l.count());
            }
            if item.visible() && !item.paint().is_none() {
                rest.push(at);
            }
            continue;
        };
        left -= art.count_with_masks();
        if !rest.is_empty() {
            parts.push(unexpanded_copy(d, l, placing.as_ref(), &std::mem::take(&mut rest)));
        }
        parts.push(art);
        expanded = true;
    }
    if !expanded {
        return None;
    }
    if !rest.is_empty() {
        parts.push(unexpanded_copy(d, l, placing.as_ref(), &rest));
    }
    assemble(d, l, parts)
}

/// The tiles pattern `def` placed by `xf` lays over `bounds` in document `d`, as the canvas draws
/// them: their stroke weights and effects scale with the pattern, and when it also turns, flips,
/// stretches or shears them, the strokes (brushed ones included) and geometry effects of their
/// paths and opacity masks become filled art and their live shapes become plain paths first. The
/// same happens when it scales art with geometry effects (Roughen's detail, for one, is per inch
/// and does not scale). [`NoTiles::Art`] when it turns, flips, stretches or shears art with raster or 3D
/// effects or with a geometry effect on a group or type, or scales art with a geometry effect on a
/// group or type, which the canvas draws turned or scaled with the tile and live effects would
/// not, and when it does more than move art that holds a symbol instance, whose strokes the canvas
/// draws scaled with the tile and an instance does not scale. Random Transform effects and brushes
/// that vary at random in the art are baked first ([`seeds_baked`], [`random_brushes_baked`]).
/// A stroke that cannot be outlined for placement gives [`NoTiles::Art`] too. The patterns in the art that
/// are drawn in one paint for their depth keep it ([`tile_depth::keep_depth`](crate::tile_depth::keep_depth)).
/// [`NoTiles::Budget`] when the tiles would hold more than `budget` objects, and [`NoTiles::Limit`]
/// when the tile positions or artwork exceed their limits. An empty result is valid, for example
/// when `xf` can't be inverted.
fn pattern_tiles(d: &mut Document, def: &PatternDef, xf: Affine, bounds: Rect, budget: usize) -> std::result::Result<Vec<Node>, NoTiles> {
    if !xf.inverse().is_finite() {
        return Ok(vec![]);
    }
    if !moves_only(xf) && def.art.iter().any(|a| has_instances(a)) {
        return Err(no_art(def, xf, bounds));
    }
    let stored = def;
    let def = seeds_baked(d, stored).ok_or_else(|| no_art(stored, xf, bounds))?;
    let brushes = vectorcraft_brush::library(d);
    let def = random_brushes_baked(d, &brushes, def).ok_or_else(|| no_art(stored, xf, bounds))?;
    let def = &*def;
    let per_tile = def.art.iter().map(|a| a.count_with_masks()).sum::<usize>();
    let count = def.offsets_covering(xf.inverse().transform_rect_bbox(bounds)).len();
    if count.saturating_mul(per_tile) > budget {
        return Err(NoTiles::Budget);
    }
    if !def.copies_fit(count) || (count == 0 && def.exceeds_tile_limit(xf, bounds)) {
        return Err(NoTiles::Limit);
    }
    let scaling = Scaling {
        strokes: true,
        effects: Some(vectorcraft_render::effects::scale_effect),
        patterns: true,
        stretch_corners: true,
        ..Scaling::default()
    };
    if scales_evenly(xf) && (moves_only(xf) || !def.art.iter().any(|a| has_geometry_effects(a))) {
        let mut tiles = def.instances_in_with(xf, bounds, scaling);
        keep_depth(d, &mut tiles);
        return Ok(tiles);
    }
    if def.art.iter().any(|a| has_unbakeable_effects(a)) {
        return Err(NoTiles::Art);
    }
    let placed = Scaling { patterns: true, ..Scaling::default() };
    let mut tiles = def.instances_in_with(Affine::IDENTITY, xf.inverse().transform_rect_bbox(bounds), placed);
    // Outlined strokes and effects can make more objects than the art had.
    let (mut left, mut work) = (budget, MAX_TILE_WORK);
    for t in &mut tiles {
        *t = prepared(d, &brushes, t).ok_or(NoTiles::Art)?;
        left = left.checked_sub(t.count_with_masks()).ok_or(NoTiles::Budget)?;
        work = work.checked_sub(art_size(t)).ok_or(NoTiles::Limit)?;
        place_art(t, xf, scaling);
    }
    keep_depth(d, &mut tiles);
    Ok(tiles)
}

/// Classify a failure to place tile art by checking the coverage ranges without enumerating offsets.
/// An exceeded tile position limit takes precedence over [`NoTiles::Art`].
fn no_art(def: &PatternDef, xf: Affine, bounds: Rect) -> NoTiles {
    if def.exceeds_tile_limit(xf, bounds) { NoTiles::Limit } else { NoTiles::Art }
}

/// Pattern `def` with each path in its art (opacity masks included) that has a random Transform
/// effect baked into filled art ([`try_bake_appearance`](vectorcraft_render::effects::try_bake_appearance))
/// while it keeps its own id: the effect takes its seed from the id, and the canvas draws the art
/// with those ids for every tile, while the tiles get ids of their own. `None` when something
/// other than a path has such an effect or a stroke cannot be outlined. The swatches and patterns
/// that live-effect plug-ins painting their pieces name are looked up in `d`.
fn seeds_baked<'a>(d: &Document, def: &'a PatternDef) -> Option<std::borrow::Cow<'a, PatternDef>> {
    if !def.art.iter().any(|a| has_seeded(a)) {
        return Some(std::borrow::Cow::Borrowed(def));
    }
    let mut def = def.clone();
    def.art = def.art.iter().map(|a| bake_seeded(d, a).map(Arc::new)).collect::<Option<_>>()?;
    Some(std::borrow::Cow::Owned(def))
}

/// Pattern `def` with each path in its art (opacity masks included) whose stroke has a brush that
/// varies at random ([`draws_random_art`]) [`prepared`] where the pattern defines it: the brush
/// takes its seed from the path's points, and the canvas draws the art there for every tile.
/// `None` when a stroke cannot be outlined.
fn random_brushes_baked<'a>(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    def: std::borrow::Cow<'a, PatternDef>,
) -> Option<std::borrow::Cow<'a, PatternDef>> {
    if !def.art.iter().any(|a| has_random_brush(d, brushes, a)) {
        return Some(def);
    }
    let mut def = def.into_owned();
    def.art = def.art.iter().map(|a| bake_random_brushes(d, brushes, a).map(Arc::new)).collect::<Option<_>>()?;
    Some(std::borrow::Cow::Owned(def))
}

/// Does the brush of `st` ([`stroke_brush`]), with the stroke's own brush settings, draw different
/// art for different points: a calligraphic or scatter brush with Random variation, or a bristle
/// brush?
fn draws_random_art(d: &Document, brushes: &[vectorcraft_brush::Brush], st: &StrokeLayer) -> bool {
    use vectorcraft_brush::{BrushKind, Variation};
    let Some((brush, _)) = stroke_brush(d, brushes, st) else { return false };
    let edited = if st.brush_options.is_empty() { None } else { brush.with_stroke_options(&st.brush_options).ok() };
    let b = edited.as_ref().unwrap_or(&brush);
    match &b.kind {
        BrushKind::Calligraphic(c) => c.modes().contains(&Variation::Random),
        BrushKind::Scatter(s) => s.modes().contains(&Variation::Random),
        BrushKind::Bristle(_) => true,
        BrushKind::Art(_) | BrushKind::Pattern(_) => false,
    }
}

/// Is `n` a path with a visible stroke whose brush varies at random ([`draws_random_art`])?
fn random_brushed(d: &Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> bool {
    let random = |st: &StrokeLayer| st.visible && draws_random_art(d, brushes, st);
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if random(st)))
}

/// Does `n`, something in it or one of their opacity masks have a stroke whose brush varies at
/// random ([`random_brushed`])?
fn has_random_brush(d: &Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> bool {
    random_brushed(d, brushes, n)
        || n.extras().mask.as_ref().is_some_and(|m| has_random_brush(d, brushes, &m.art))
        || (!matches!(n.kind, NodeKind::Compound { .. }) && n.children().is_some_and(|c| c.iter().any(|c| has_random_brush(d, brushes, c))))
}

/// `n` with the paths in it whose brush varies at random [`prepared`] ([`random_brushes_baked`]).
/// `None` when a stroke cannot be outlined.
fn bake_random_brushes(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> Option<Node> {
    if !has_random_brush(d, brushes, n) {
        return Some(n.clone());
    }
    if random_brushed(d, brushes, n) {
        return prepared(d, brushes, n);
    }
    let mut n = n.clone();
    if !matches!(n.kind, NodeKind::Compound { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            *c = Arc::new(bake_random_brushes(d, brushes, c)?);
        }
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.art = Arc::new(bake_random_brushes(d, brushes, &m.art)?);
    }
    Some(n)
}

/// Does `n`, something in it or one of their opacity masks have a visible geometry effect?
fn has_geometry_effects(n: &Node) -> bool {
    let geometry = |e: &vectorcraft_doc::Effect| e.visible && vectorcraft_render::effects::is_geometry(&e.id);
    n.appearance.effects.iter().any(geometry)
        || n.appearance.items.iter().any(|i| i.effects().iter().any(geometry))
        || n.extras().mask.as_ref().is_some_and(|m| has_geometry_effects(&m.art))
        || n.children().is_some_and(|c| c.iter().any(|c| has_geometry_effects(c)))
}

/// Does `n`, something in it or one of their opacity masks hold a symbol instance?
fn has_instances(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. })
        || n.extras().mask.as_ref().is_some_and(|m| has_instances(&m.art))
        || n.children().is_some_and(|c| c.iter().any(|c| has_instances(c)))
}

/// Does `a` only move (no scale, turn, flip, stretch or shear)?
fn moves_only(a: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    let eps = 1e-9;
    (m0 - 1.0).abs() <= eps && m1.abs() <= eps && m2.abs() <= eps && (m3 - 1.0).abs() <= eps
}

/// Does `n` have a visible Transform effect with Random on, its own or a fill's or stroke's?
pub(crate) fn seeded_here(n: &Node) -> bool {
    n.appearance.effects.iter().any(seeded) || n.appearance.items.iter().any(|i| i.effects().iter().any(seeded))
}

/// Does `n`, something in it or one of their opacity masks have a random Transform effect
/// ([`seeded_here`])?
pub fn has_seeded(n: &Node) -> bool {
    seeded_here(n)
        || n.extras().mask.as_ref().is_some_and(|m| has_seeded(&m.art))
        || (!matches!(n.kind, NodeKind::Compound { .. }) && n.children().is_some_and(|c| c.iter().any(|c| has_seeded(c))))
}

/// `n` with the paths in it that have a random Transform effect baked ([`seeds_baked`]). `None`
/// when something else has one or a stroke cannot be outlined. The swatches and patterns that
/// live-effect plug-ins painting their pieces name are looked up in `d`.
pub fn bake_seeded(d: &Document, n: &Node) -> Option<Node> {
    if !has_seeded(n) {
        return Some(n.clone());
    }
    let mut n = if seeded_here(n) {
        if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            return None;
        }
        vectorcraft_render::effects::try_bake_appearance(Some(d), n).ok()??
    } else {
        n.clone()
    };
    if !matches!(n.kind, NodeKind::Compound { .. }) {
        for c in n.children_mut().into_iter().flatten() {
            *c = Arc::new(bake_seeded(d, c)?);
        }
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.art = Arc::new(bake_seeded(d, &m.art)?);
    }
    Some(n)
}

/// Does `n`, something in it or one of their opacity masks have a visible effect that [`prepared`]
/// cannot bake: a raster or 3D effect, or a geometry effect on something other than a path?
fn has_unbakeable_effects(n: &Node) -> bool {
    use vectorcraft_render::effects::{is_geometry, is_raster, is_three_d};
    let path = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    let unbakeable = |e: &vectorcraft_doc::Effect| e.visible && (is_raster(&e.id) || is_three_d(&e.id) || (!path && is_geometry(&e.id)));
    n.appearance.effects.iter().any(unbakeable)
        || n.appearance.items.iter().any(|i| i.effects().iter().any(unbakeable))
        || n.extras().mask.as_ref().is_some_and(|m| has_unbakeable_effects(&m.art))
        || n.children().is_some_and(|c| c.iter().any(|c| has_unbakeable_effects(c)))
}

/// Tile art `n` ready for a turn, flip, stretch or shear: the strokes and geometry effects of its
/// paths baked ([`baked`], [`outline_brushed`]) and its live shapes turned into plain paths (a
/// stretch would rebuild their corners round), in its opacity masks too.
/// `None` when a stroke cannot be outlined.
fn prepared(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &Node) -> Option<Node> {
    let mut t = baked(d, n)?;
    outline_brushed(d, brushes, &mut t)?;
    drop_live(&mut t);
    prepare_masks(d, brushes, &mut t)?;
    Some(t)
}

/// Prepare the opacity masks of `n` and of everything in it ([`prepared`]).
/// Returns `None` when a stroke in a mask cannot be outlined. Earlier masks are already
/// prepared, and the caller drops the copy.
fn prepare_masks(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &mut Node) -> Option<()> {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        m.art = Arc::new(prepared(d, brushes, &m.art)?);
    }
    for c in n.children_mut().into_iter().flatten() {
        prepare_masks(d, brushes, Arc::make_mut(c))?;
    }
    Some(())
}

/// `n` with each path in it that has a brushed stroke turned into filled art and brush art
/// ([`try_outline_strokes`]). Returns `None` if outlining fails.
fn outline_brushed(d: &mut Document, brushes: &[vectorcraft_brush::Brush], n: &mut Node) -> Option<()> {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        let brushed = n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some()));
        if brushed && let Some(o) = try_outline_strokes(d, brushes, n).ok()? {
            *n = o;
        }
        return Some(());
    }
    for c in n.children_mut().into_iter().flatten() {
        outline_brushed(d, brushes, Arc::make_mut(c))?;
    }
    Some(())
}

/// Is `a` a move and a positive uniform scale (which brush nibs, strokes and effects follow by
/// scaling alone)?
fn scales_evenly(a: Affine) -> bool {
    let [m0, m1, m2, m3, _, _] = a.as_coeffs();
    let eps = 1e-9 * m0.abs().max(m3.abs());
    m0 > 0.0 && m1.abs() <= eps && m2.abs() <= eps && (m0 - m3).abs() <= eps
}

/// `n` with the strokes and geometry effects of each path in it baked into filled art
/// ([`try_bake_appearance`](vectorcraft_render::effects::try_bake_appearance)), with the swatches and
/// patterns that live-effect plug-ins painting their pieces name looked up in `d`. `None` if outlining fails.
fn baked(d: &Document, n: &Node) -> Option<Node> {
    if let Some(b) = vectorcraft_render::effects::try_bake_appearance(Some(d), n).ok()? {
        return Some(b);
    }
    let mut n = n.clone();
    for c in n.children_mut().into_iter().flatten() {
        *c = Arc::new(baked(d, c)?);
    }
    Some(n)
}

/// Pattern tiles `tiles` of fill `f` of path `l` as a clip group shaped like `l` that isolates
/// their blending (as the canvas draws a tile on its own), with the fill's opacity, blend mode and
/// effects other than geometry effects ([`fill_effects`]). `def`: their pattern. The tiles of an
/// overprinting fill overprint in a group that is not isolated, as an isolated group knocks out
/// ([`overprint_tiles`]), unless art in them could blend with what is under the object.
fn tile_art(d: &mut Document, l: &Node, f: &FillLayer, tiles: &[Node], def: &PatternDef) -> Option<Node> {
    let mut clip = styled_copy(d, l, vec![]);
    as_clipping_path(&mut clip).ok()?;
    let mut tiles: Vec<Node> = tiles.iter().map(|t| d.reid(t)).collect();
    let overprints = f.overprint && f.blend == BlendMode::Normal && !tiles.iter().take(def.art.len()).any(may_blend_through);
    if overprints {
        overprint_tiles(&mut tiles, def);
    }
    let children = std::iter::once(clip).chain(tiles).map(Arc::new).collect();
    let mut art = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
    art.isolate = !overprints;
    let mut art = with_transparency(d, art, f.opacity, f.blend);
    art.appearance.effects = fill_effects(l, f);
    Some(art)
}

/// Can tile art `n` blend with the art under the object: with a blend mode of its own, or one that
/// a symbol, a placed document, a brush or a visible effect in it can have?
fn may_blend_through(n: &Node) -> bool {
    if !n.visible {
        return false;
    }
    let mut may = false;
    n.walk(&mut |c| {
        let shown = |e: &[vectorcraft_doc::Effect]| e.iter().any(|e| e.visible);
        let frame = match &c.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref(),
            _ => None,
        };
        let mut items = c.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items)).filter(|i| i.visible());
        may = may
            || matches!(c.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
            || shown(&c.appearance.effects)
            || frame.is_some_and(|a| shown(&a.effects))
            || items.any(|i| {
                let brushed = matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some());
                shown(i.effects()) || (!i.paint().is_none() && (brushed || i.blend() != BlendMode::Normal))
            });
    });
    may || n.blend != BlendMode::Normal || (!n.isolate && n.blends_through())
}

/// Make `tiles`, the placed art of pattern `def`, overprint what is under them as the pattern fill
/// does. A fill overprints as one, so the colors of the tiles don't mix with each other: a paint
/// over a different paint of its tile keeps knocking out, unless it would look the same ([`hides`]).
/// Where the art of a tile can reach the next tile, so does each paint that differs from another one
/// of the tile. Every tile gets the same overprints.
fn overprint_tiles(tiles: &mut [Node], def: &PatternDef) {
    let (first, others) = tiles.split_at_mut(def.art.len().min(tiles.len()));
    if first.is_empty() {
        return;
    }
    let mut under = vec![];
    // The instance at no offset draws the art moved by the tile's origin. Brushes and effects, which
    // can be plain art in `tiles` already, reach past the box of what they are on.
    let art = def.art.iter().filter_map(|a| a.visual_bounds()).reduce(|a, b| a.union(b)).map(|b| b - def.tile.origin().to_vec2());
    if def.art.iter().any(|a| may_blend_through(a)) || art.is_none_or(|art| def.offsets_covering(art).len() != 1) {
        for n in first.iter() {
            overprint_art(&mut n.clone(), &mut under);
        }
        let anywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
        under.iter_mut().for_each(|(b, _)| *b = anywhere);
    }
    for n in first.iter_mut() {
        overprint_art(n, &mut under);
    }
    for tile in others.chunks_mut(first.len()) {
        tile.iter_mut().zip(first.iter()).for_each(|(n, marked)| copy_overprints(marked, n));
    }
}

/// [`overprint_tiles`] for `n`, art over the paints `under`, to which its own are added: the box of
/// each and its color, `None` for one that is not a flat opaque color.
fn overprint_art(n: &mut Node, under: &mut Vec<(Rect, Option<Paint>)>) {
    if !n.visible {
        return;
    }
    let Some(b) = n.visual_bounds() else { return };
    if !n.has_default_transparency() {
        under.push((b, None));
        return;
    }
    let below = n.appearance.contents_at();
    overprint_items(&mut n.appearance.items[..below], b, under);
    match &mut n.kind {
        // A compound path paints its outline with its own fills and strokes alone.
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for c in children {
                overprint_art(Arc::make_mut(c), under);
            }
        }
        NodeKind::Text(t) => {
            if let Some(frame) = t.type_path_paint.as_deref_mut() {
                overprint_items(&mut frame.items, b, under);
            }
            let mut own = vec![];
            for style in t.runs.iter_mut().map(|r| &mut r.style) {
                let (fills, strokes) = (!style.fill.is_none(), style.has_stroke());
                style.overprint_fill |= fills && overprints_over(&style.fill, b, under);
                style.overprint_stroke |= strokes && overprints_over(&style.stroke, b, under) && (!fills || hides(&style.stroke, &style.fill));
                for paint in [fills.then_some(&style.fill), strokes.then_some(&style.stroke)].into_iter().flatten() {
                    if !own.contains(paint) {
                        own.push(paint.clone());
                    }
                }
            }
            under.extend(own.into_iter().map(|p| (b, flat_color(&p))));
        }
        NodeKind::Image(_) => {
            // The color fades with the pixels: it hides nothing, and no color over it is known to hide it.
            if n.extras().colorize.as_deref().is_some_and(|p| !p.is_none()) && !under.iter().any(|(r, _)| overlap(*r, b)) {
                n.extras_mut().colorize_overprint = true;
            }
            under.push((b, None));
        }
        _ => under.push((b, None)),
    }
    overprint_items(&mut n.appearance.items[below..], b, under);
}

/// `paint` when it is one color everywhere.
fn flat_color(paint: &Paint) -> Option<Paint> {
    matches!(paint, Paint::Solid { .. }).then(|| paint.clone())
}

/// [`overprint_art`] for the fills and strokes `items` of an object that paints inside `b`.
fn overprint_items(items: &mut [AppearanceItem], b: Rect, under: &mut Vec<(Rect, Option<Paint>)>) {
    for i in items {
        if !i.visible() || i.paint().is_none() || matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0) {
            continue;
        }
        if overprints_over(i.paint(), b, under) {
            *i.overprint_mut() = true;
        }
        under.push((b, flat_color(i.paint()).filter(|_| i.opacity() >= 1.0)));
    }
}

/// Does `paint`, drawn inside `b`, look the same over the paints `under` when it overprints them?
fn overprints_over(paint: &Paint, b: Rect, under: &[(Rect, Option<Paint>)]) -> bool {
    under.iter().all(|(r, p)| !overlap(*r, b) || p.as_ref().is_some_and(|p| hides(paint, p)))
}

/// Do `a` and `b` share an area?
fn overlap(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

/// Does flat color `top` cover all of flat color `under` when it overprints it: the same paint, or
/// colors without a swatch of which `top` has at least as much of every ink? The inks of different
/// RGB colors depend on the color settings.
fn hides(top: &Paint, under: &Paint) -> bool {
    if top == under {
        return true;
    }
    let (Paint::Solid { color: top, swatch: None, .. }, Paint::Solid { color: under, swatch: None, .. }) = (top, under) else { return false };
    match (*top, *under) {
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => c >= c2 && m >= m2 && y >= y2 && k >= k2,
        (Color::Gray { k }, Color::Gray { k: k2 }) => k >= k2,
        _ => false,
    }
}

/// Give the paints of `to` and of the art in it the overprint of those of `from`, another copy of
/// the same art.
fn copy_overprints(from: &Node, to: &mut Node) {
    for (i, marked) in to.appearance.items.iter_mut().zip(&from.appearance.items) {
        *i.overprint_mut() = marked.overprint();
    }
    if from.extras().colorize_overprint && !to.extras().colorize_overprint {
        to.extras_mut().colorize_overprint = true;
    }
    if let (NodeKind::Text(marked), NodeKind::Text(t)) = (&from.kind, &mut to.kind) {
        if let (Some(marked), Some(frame)) = (&marked.type_path_paint, t.type_path_paint.as_deref_mut()) {
            for (i, marked) in frame.items.iter_mut().zip(&marked.items) {
                *i.overprint_mut() = marked.overprint();
            }
        }
        for (r, marked) in t.runs.iter_mut().zip(&marked.runs) {
            (r.style.overprint_fill, r.style.overprint_stroke) = (marked.style.overprint_fill, marked.style.overprint_stroke);
        }
    }
    for (c, marked) in to.children_mut().into_iter().flatten().zip(from.children().into_iter().flatten()) {
        copy_overprints(marked, Arc::make_mut(c));
    }
}
