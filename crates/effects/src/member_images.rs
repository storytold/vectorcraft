//! The images that Transform effects place of the paths in a group or layer with geometry effects.
//!
//! The geometry effects of a group reshape the paths that its members draw, with the members' own
//! geometry effects applied. A Rasterize effect listed before a Transform effect makes its image of the
//! path before that Transform effect, on a pixel grid that the Transform effect turns and scales with it
//! ([`crate::rasterize_stage`]). [`drawn_container`] keeps that map with each such path while the
//! group's effects run, and then gives the path back in the coordinates of its image, with the map as
//! Transform effects after the Rasterize effect. Type whose outlines make one path is such a path too
//! ([`place_type_members`]). Other type, placed images and symbol instances keep the map as well: they are
//! given back whole when the group has Transform effects only ([`name_own_images`]), and otherwise as
//! groups of their reshaped art, in the coordinates of its image ([`reshaped_images_art`]). If those
//! places cannot be applied, it evaluates the container again without places.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use serde_json::json;
use vectorcraft_doc::color::{BlendMode, Paint};
use vectorcraft_doc::live::{has_work_room, reserve_placement_work, undoing_failed_work};
use vectorcraft_doc::{AppearanceItem, Document, Effect, ImageMarks, Node, NodeId, NodeKind};

use crate::GeomContext;
use crate::distort::TransformOptions;
use crate::geometry::Budget;
use crate::reshape::{
    ReshapedInstances, applied_own_effects, art_cost, art_stage_maps_within, as_art, copied_container_raster_at, flag_pieces, has_own_effects_art,
    has_painted_type_frame, has_transform_art, image_alone, images_copies, keep_outlined_stroke, later_effects_of, leaf_geometry, only_path,
    own_image_group, places_art_images, places_member_images, places_no_image, places_own_image, reshape_path_alone, with_attributes,
};

/// The hidden effect that holds a path's image map and the index of its image in [`Placement`]. No pass
/// draws it or takes it for an effect it knows.
const PLACED: &str = "image.placed";

/// The most images that one object places this way, including copies made by groups around it. If the
/// evaluated art exceeds this limit for any object, the container is evaluated again without places.
const MAX_IMAGES: usize = 64;

/// The map and appearance of an image of a placed path or of placed art.
struct Place {
    /// The map from the coordinates of the image to those of the group.
    map: Affine,
    look: Rc<Look>,
}

/// The raster effects and the fills and strokes of a path or of art in the coordinates of its image, or an
/// object that places its own image.
#[derive(Default)]
struct Look {
    /// The type, placed image or symbol instance whose art takes the place's map
    /// ([`name_own_images`]). The other fields are empty for one.
    source: Option<Node>,
    /// The images inside this one, the innermost first: the raster effects of each, and the map from
    /// its coordinates to those of the next.
    inner: Vec<(Vec<Effect>, Affine)>,
    effects: Vec<Effect>,
    /// The path or the art that the innermost image is made of, without effects.
    made: Option<Node>,
}

impl Look {
    /// The map from the coordinates of the innermost image to those of the outermost one.
    fn inside(&self) -> Affine {
        self.inner.iter().fold(Affine::IDENTITY, |map, (_, next)| *next * map)
    }

    /// The raster effects of all the images, in the order they are listed.
    fn raster_effects(&self) -> Vec<Effect> {
        self.inner.iter().flat_map(|(effects, _)| effects).chain(&self.effects).cloned().collect()
    }

    /// The effects that make the images and take the outermost one to its place, where `map` takes the
    /// path or the art of the innermost one. `strokes` is Scale Strokes & Effects of the Transform effects
    /// that do. `None` when a map cannot be applied.
    fn placed_effects(&self, map: Affine, strokes: bool) -> Option<Vec<Effect>> {
        let mut effects = vec![];
        for (own, next) in &self.inner {
            effects.extend(own.iter().cloned());
            effects.extend(crate::distort::pinned_transforms(*next, strokes)?);
        }
        effects.extend(self.effects.iter().cloned());
        effects.extend(crate::distort::pinned_transforms(map * self.inside().inverse(), strokes)?);
        Some(effects)
    }
}

/// The images shared by placed paths and their copies during container evaluation.
#[derive(Default)]
struct Placement {
    /// One entry per image made by [`images_of`], with its object's ID and appearance.
    list: Vec<(NodeId, Rc<Look>)>,
    /// How many placed paths each object has, including copies.
    counts: HashMap<NodeId, usize>,
    /// The additions to `counts`, in order, for [`uncount_places`].
    counted: Vec<(NodeId, usize)>,
    /// How many objects [`place_type_members`] has made of type, each type it tried counted as one more.
    type_objects: u64,
    refused: bool,
}

thread_local! {
    /// The placement state of the running [`drawn_container`], `None` when places are disabled.
    static PLACES: RefCell<Option<Placement>> = const { RefCell::new(None) };
    #[cfg(test)]
    static ENTRIES_ADDED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Until it is dropped, [`PLACES`] holds what it was made with; then what it held before.
struct Places(Option<Placement>);

impl Places {
    fn enter(places: Option<Placement>) -> Self {
        Self(PLACES.replace(places))
    }
}

impl Drop for Places {
    fn drop(&mut self) {
        PLACES.set(self.0.take());
    }
}

fn keeps_places() -> bool {
    PLACES.with_borrow(|places| places.as_ref().is_some_and(|places| !places.refused))
}

/// Require the container to be evaluated without places.
fn refuse_placement() {
    PLACES.with_borrow_mut(|places| {
        if let Some(places) = places {
            places.refused = true;
        }
    });
}

/// Store the image's object ID and appearance and return the effect that holds its index and map.
fn named(id: NodeId, look: Rc<Look>, map: Affine) -> Option<Effect> {
    let index = PLACES.with_borrow_mut(|places| {
        let places = places.as_mut()?;
        if places.refused {
            return None;
        }
        places.list.push((id, look));
        #[cfg(test)]
        ENTRIES_ADDED.with(|n| n.set(n.get() + 1));
        Some(places.list.len() - 1)
    })?;
    Some(Effect { id: PLACED.into(), params: json!({"index": index, "map": map.as_coeffs()}), visible: false })
}

/// Read the place that `e` names for the object `id`.
fn place_of(id: NodeId, e: &Effect) -> Option<Place> {
    let index = usize::try_from(e.params.get("index")?.as_u64()?).ok()?;
    let values = e.params.get("map")?.as_array()?;
    let mut coeffs = [0.0; 6];
    if values.len() != coeffs.len() {
        return None;
    }
    for (coeff, value) in coeffs.iter_mut().zip(values) {
        *coeff = value.as_f64().filter(|value| value.is_finite())?;
    }
    PLACES.with_borrow(|places| {
        let (owner, look) = places.as_ref()?.list.get(index)?;
        (*owner == id).then(|| Place { map: Affine::new(coeffs), look: Rc::clone(look) })
    })
}

/// The result of `attempt`. When it fails, the places are what they were before it.
pub(crate) fn undoing_places<T, E>(attempt: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let before = PLACES.with_borrow(|places| places.as_ref().map(|p| (p.list.len(), p.counted.len(), p.type_objects, p.refused)));
    let out = attempt();
    if out.is_err()
        && let Some((entries, counted, type_objects, refused)) = before
    {
        uncount_places(counted);
        PLACES.with_borrow_mut(|places| {
            if let Some(places) = places {
                places.list.truncate(entries);
                (places.type_objects, places.refused) = (type_objects, refused);
            }
        });
    }
    out
}

/// Run `f` without keeping places: what it makes is not drawn as the paths it is made of.
pub(crate) fn without_places<T>(f: impl FnOnce() -> T) -> T {
    let _off = Places::enter(None);
    f()
}

/// [`crate::evaluate_container`] as the canvas draws `n`: a Transform effect after a Rasterize effect of a
/// path in it, in the list of the path or of one of its fills and strokes, turns and scales the image that
/// the Rasterize effect makes, as it does for the path outside the group. The Transform effects of the
/// groups around the path then move that image too, and their other geometry effects reshape the path that
/// the image is made of, on the pixel grid of its place. In the art such a path is the one the image is
/// made of, with Transform effects after its raster effects that take it to its place. When that image is
/// made of one that an earlier Transform effect places once, the path has the effects of both. Type whose
/// outlines make one path ([`type_path`]) is drawn as that path. Other type, placed images and symbol
/// instances without an opacity mask are drawn as themselves, with Transform effects after their own, when
/// the groups around them have Transform effects only ([`own_images`]). Under other effects each image of
/// theirs is a group of the art that it is made of, reshaped as a path is, with the raster and Transform
/// effects that place it ([`reshaped_images_art`]). Raster effects that they list after their own
/// Transform effects are on a group around them. Live objects are as in [`crate::evaluate_container`], and
/// so are the pieces of a Pathfinder effect, opacity masks, paths with a geometry effect on a fill or
/// stroke that they do not place an image of, objects whose image holds several others or, under other
/// effects, is of art with raster effects or opacity masks in it, and objects whose own placement flattens
/// them or exceeds [`MAX_IMAGES`]. The whole container is evaluated without places if its effects prevent a
/// placement, a place is missing, or any object ends up with more than [`MAX_IMAGES`] placed images.
pub fn drawn_container(doc: Option<&Document>, n: &Node) -> Option<Node> {
    placing_images(|| crate::evaluate_container(doc, n))
}

/// The art that `evaluate` makes of a group or layer, with the images of its members placed as in
/// [`drawn_container`]. `evaluate` runs a second time, without places, when they cannot be kept.
pub(crate) fn placing_images(evaluate: impl Fn() -> Option<Node>) -> Option<Node> {
    let _places = Places::enter(Some(Placement::default()));
    let placed = || {
        let art = evaluate();
        if PLACES.with_borrow(|places| places.as_ref().is_some_and(|places| places.refused)) {
            return Err(());
        }
        let Some(mut art) = art else { return Ok(None) };
        if exceeds_image_limit(&art, &mut HashMap::new()) {
            return Err(());
        }
        let mut found = true;
        each_named(&mut art, &mut |leaf| found &= put_in_place(leaf));
        if !found {
            return Err(());
        }
        Ok(Some(art))
    };
    try_placement(placed).unwrap_or_else(|()| without_places(&evaluate))
}

/// Keep the work, image entries, place counts and loss reports only when the placement succeeds.
pub(crate) fn try_placement<T>(evaluate: impl FnOnce() -> Result<T, ()>) -> Result<T, ()> {
    let entries = PLACES.with_borrow(|places| places.as_ref().map_or(0, |places| places.list.len()));
    let counted = places_counted();
    let nested = crate::bake::nested_counts();
    let inlines = crate::reshape::inline_counts();
    let (attempt, incomplete) = crate::trial_effects(|| crate::bake::keeping_retained_losses(|| undoing_failed_work(evaluate)));
    if attempt.is_err() {
        uncount_places(counted);
        crate::bake::restore_nested(nested);
        crate::reshape::set_inline_counts(inlines);
        PLACES.with_borrow_mut(|places| {
            if let Some(places) = places {
                places.list.truncate(entries);
            }
        });
    } else if incomplete {
        crate::note_incomplete_effect();
    }
    attempt
}

/// How many images the place that `n` names draws: one, or for an object that places its own images as
/// many as it does ([`name_own_images`]). `None` when `n` names none.
fn images_named(n: &Node) -> Option<usize> {
    let e = n.appearance.effects.iter().find(|e| e.id == PLACED)?;
    let own = e.params.get("images").and_then(serde_json::Value::as_u64).and_then(|images| usize::try_from(images).ok());
    Some(own.unwrap_or(1))
}

/// Count the images of the places named under `n` by their object's ID, stopping when an object exceeds
/// the limit.
fn exceeds_image_limit(n: &Node, counts: &mut HashMap<NodeId, usize>) -> bool {
    if let Some(images) = images_named(n) {
        let count = counts.entry(n.id).or_default();
        *count = count.saturating_add(images);
        return *count > MAX_IMAGES;
    }
    n.children().into_iter().flatten().any(|c| exceeds_image_limit(c, counts))
}

/// Count the places that a copy adds, without counting another map for a path that only moves.
pub(crate) fn copy_counts(n: &Node) -> HashMap<NodeId, usize> {
    let mut counts = HashMap::new();
    if keeps_places() {
        exceeds_image_limit(n, &mut counts);
    }
    counts
}

/// Can the current evaluation keep these additional places?
pub(crate) fn places_fit(counts: impl IntoIterator<Item = (NodeId, usize)>) -> bool {
    PLACES.with_borrow_mut(|places| {
        let Some(places) = places else { return true };
        if !places.refused {
            places.refused = counts.into_iter().any(|(id, count)| places.counts.get(&id).copied().unwrap_or(0) + count > MAX_IMAGES);
        }
        !places.refused
    })
}

/// Count the places of art that the evaluation accepts.
pub(crate) fn count_places(counts: impl IntoIterator<Item = (NodeId, usize)>) {
    PLACES.with_borrow_mut(|places| {
        if let Some(places) = places {
            for (id, count) in counts {
                *places.counts.entry(id).or_default() += count;
                places.counted.push((id, count));
            }
        }
    });
}

/// How many additions [`count_places`] has made, for [`uncount_places`].
pub(crate) fn places_counted() -> usize {
    PLACES.with_borrow(|places| places.as_ref().map_or(0, |places| places.counted.len()))
}

/// Take back what [`count_places`] added since [`places_counted`] gave `counted`: the art with those
/// places was discarded.
pub(crate) fn uncount_places(counted: usize) {
    PLACES.with_borrow_mut(|places| {
        if let Some(places) = places {
            let from = counted.min(places.counted.len());
            for (id, count) in places.counted.drain(from..) {
                if let Some(total) = places.counts.get_mut(&id) {
                    *total -= count;
                }
            }
        }
    });
}

/// Does `n` or anything under it name a place?
fn holds_named(n: &Node) -> bool {
    has_place(n) || n.children().into_iter().flatten().any(|c| holds_named(c))
}

/// Does `n`, a path or the art of an object that places its own images ([`name_own_images`]), name a
/// place ([`named`])?
pub(crate) fn has_place(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.id == PLACED)
}

/// Is `n` the group around the images of type, a placed image or a symbol instance, whose art names places:
/// the one with the raster effects around them ([`group_around_image`]), or the one with an image for each
/// place ([`reshaped_images_art`])?
pub(crate) fn is_around_own_images(n: &Node) -> bool {
    let Some(images) = n.children().filter(|images| !images.is_empty()) else { return false };
    images.iter().all(|image| image.id == n.id && !is_path(image) && has_place(image))
}

/// Is `n` a path or compound path?
fn is_path(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
}

/// Did an effect leave `n` or something under it as it was?
fn holds_kept_shape(n: &Node) -> bool {
    n.extras().kept_shape || n.children().into_iter().flatten().any(|c| holds_kept_shape(c))
}

/// Run `f` on each object under `n` that names a place ([`named`]), except what an effect left as it was.
/// An effect that left only a part of an object's art as it was requires evaluation without places.
fn each_named(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    if n.extras().kept_shape {
        return;
    }
    if has_place(n) {
        if !is_path(n) && holds_kept_shape(n) {
            refuse_placement();
        }
        f(n);
        return;
    }
    if is_path(n) {
        return;
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| holds_named(c)) {
        each_named(Arc::make_mut(c), f);
    }
}

/// Move the images of the paths under `n` as a Transform effect with its map, its number of copies and its
/// options did the paths. Copies move theirs when they are made ([`follow`]). With Transform Objects
/// off, changes to a placed path's strokes, effects or patterns require evaluation without places.
pub(crate) fn follow_transform(n: &mut Node, transform: Option<(Affine, usize, TransformOptions, Affine)>) {
    match transform {
        Some((_, _, options, map)) if !options.objects => {
            let scale = vectorcraft_doc::Scaling::factor(map).filter(|k| options.strokes && (k - 1.0).abs() > 1e-12);
            let moves_patterns = options.patterns && map != Affine::IDENTITY;
            if keeps_places() && (scale.is_some() || moves_patterns) {
                each_named(n, &mut |leaf| {
                    if !is_path(leaf) || changes_placed_appearance(leaf, scale, moves_patterns) {
                        refuse_placement();
                    }
                });
            }
        }
        Some((map, 0, _, _)) => follow(n, map),
        _ => {}
    }
}

/// Does the transform change what the path's placed image draws?
fn changes_placed_appearance(leaf: &Node, scale: Option<f64>, moves_patterns: bool) -> bool {
    let a = &leaf.appearance;
    let scales_effects = scale.is_some_and(|factor| {
        a.effects.iter().filter(|e| e.visible && crate::is_raster(&e.id)).any(|e| {
            if e.id == crate::RASTERIZE && crate::util::num(&crate::merged_params(&e.id, &e.params), "addAround", 0.0) == 0.0 {
                return false;
            }
            let mut scaled = e.clone();
            crate::scale_effect(&mut scaled, factor);
            !scaled.same_settings(e)
        })
    });
    scales_effects
        || a.items.iter().filter(|i| crate::draws(i)).any(|i| {
            (scale.is_some() && (!i.is_fill() || i.effects().iter().any(|e| e.visible)))
                || (moves_patterns && matches!(i.paint(), Paint::Pattern { .. }))
        })
}

/// Require evaluation without places if an affected path under `n` names a place.
pub(crate) fn refuse(n: &mut Node) {
    if keeps_places() {
        each_named(n, &mut |_| refuse_placement());
    }
}

/// Move the images of the paths under `n` by `map`, which moved the paths.
pub(crate) fn follow(n: &mut Node, map: Affine) {
    if map == Affine::IDENTITY || !keeps_places() {
        return;
    }
    each_named(n, &mut |leaf| {
        let Some(effect) = leaf.appearance.effects.iter_mut().find(|e| e.id == PLACED) else {
            refuse_placement();
            return;
        };
        let Some(place) = place_of(leaf.id, effect) else {
            refuse_placement();
            return;
        };
        effect.params["map"] = json!((map * place.map).as_coeffs());
    });
}

/// Give `leaf`, a path or art that names a place, the shape its image is made of, and the Transform effects
/// that take the image to its place. Return whether the place was found and its map could be applied.
fn put_in_place(leaf: &mut Node) -> bool {
    let Some(effect) = leaf.appearance.effects.iter().find(|e| e.id == PLACED) else { return false };
    let Some(place) = place_of(leaf.id, effect) else { return false };
    if let Some(source) = &place.look.source {
        return put_source_in_place(leaf, source, place.map);
    }
    let Some(made) = &place.look.made else { return false };
    // The strokes of art scale with it where only the Transform effects are applied.
    let art = !is_path(leaf);
    let Some(effects) = place.look.placed_effects(place.map, art) else { return false };
    leaf.transform(place.map.inverse(), true);
    restore_items(leaf, made);
    leaf.appearance.effects = effects;
    if art {
        leaf.extras_mut().image_marks.get_or_insert_default().placed_art = true;
    }
    true
}

/// Give `now` and the objects in it the fills and strokes that those of `made` have, where the group's
/// effects left them the same kinds. `now` is `made` as the effects reshaped it, in the coordinates of its
/// image.
fn restore_items(now: &mut Node, made: &Node) {
    if now.id != made.id || is_path(now) != is_path(made) {
        return;
    }
    if !is_path(now)
        && let (Some(now), Some(made)) = (now.children_mut(), made.children())
        && now.len() == made.len()
    {
        for (now, made) in now.iter_mut().zip(made) {
            restore_items(Arc::make_mut(now), made);
        }
    }
    let (items, made) = (&mut now.appearance.items, &made.appearance.items);
    // Drop the stroke that supplies settings to the group's Outline Stroke effect.
    if items.len() == made.len() + 1
        && made.iter().all(AppearanceItem::is_fill)
        && matches!(items.last(), Some(AppearanceItem::Stroke(s)) if !s.visible && s.effects.is_empty())
    {
        let _ = items.pop();
    }
    if items.len() == made.len() && items.iter().zip(made).all(|(now, was)| now.is_fill() == was.is_fill()) {
        for (now, was) in items.iter_mut().zip(made) {
            // Gradients follow the geometry effects of the group; the rest is as the image is made with.
            let paint = now.paint().clone();
            *now = was.clone();
            if matches!(paint, Paint::Gradient(_)) {
                *now.paint_mut() = paint;
            }
        }
    }
}

/// Replace `art`, the art of `source` that `map` moved, by `source` with Transform effects after its own
/// that apply `map`. A copy has the name and attributes of its art. Return whether the map could be
/// applied and still moves the image, and no effect left a part of the art as it was.
fn put_source_in_place(art: &mut Node, source: &Node, map: Affine) -> bool {
    if holds_kept_shape(art) {
        return false;
    }
    let mut n = source.clone();
    if map != Affine::IDENTITY {
        let Some(moves) = crate::distort::pinned_transforms(map, false) else { return false };
        n.appearance.effects.extend(moves);
        if crate::rasterize_stage(&n).is_none() {
            return false;
        }
    }
    n.name.clone_from(&art.name);
    let (of_art, own) = (art.extras(), source.extras());
    if of_art.attrs != own.attrs || of_art.slice.is_none() && own.slice.is_some() {
        let mut extras = n.extras_mut();
        (extras.attrs, extras.slice) = (of_art.attrs.clone(), of_art.slice.clone());
    }
    *art = n;
    true
}

/// How many images type, placed image or symbol instance `n` places with its own Transform effects
/// ([`crate::rasterize_stage`]), when the effects around it only move them ([`name_own_images`]).
/// `None` when places are not kept, for other objects, under an effect other than Transform, for an
/// object in perspective or with an opacity mask, past [`MAX_IMAGES`], and when a map flattens an image.
/// `None` too without `room` for the art of `n`, asked before that art is made to measure it.
pub(crate) fn own_images(doc: Option<&Document>, n: &Node, room: impl FnOnce() -> bool) -> Option<usize> {
    if !keeps_places() || ReshapedInstances::on() || !places_member_images(n) || n.extras().mask.is_some() {
        return None;
    }
    let at = crate::rasterize_stage(n).filter(|_| room())?;
    let maps = crate::group::probing_art(|| art_stage_maps_within(doc, &crate::staged(n, &at), n, &at, MAX_IMAGES, || {}))?;
    (!maps.is_empty() && maps_are_invertible(&maps)).then_some(maps.len())
}

/// For type, placed image or symbol instance `n` with raster effects after the Transform effects that place
/// its Rasterize image, the group that has those raster effects ([`own_image_group`]) and the member of it
/// that places the image: `n` with the effects before them. `None` when `n` has no such raster effects, and
/// where [`own_images`] places none for it.
pub(crate) fn group_around_image(n: &Node) -> Option<(Node, Arc<Node>)> {
    if !keeps_places() || ReshapedInstances::on() || !places_member_images(n) || n.extras().mask.is_some() {
        return None;
    }
    let group = own_image_group(n)?;
    let [image] = group.children()?.as_slice() else { return None };
    let image = image.clone();
    Some((group, image))
}

/// How many places Transform effects give an object, before the limits on copies, and how much of its area
/// the smallest of them keeps.
#[derive(Clone, Copy)]
pub(crate) struct Spread {
    places: u64,
    smallest: f64,
}

impl Spread {
    /// An object in its own place alone.
    pub(crate) const ONE: Spread = Spread { places: 1, smallest: 1.0 };

    /// Too many places for any image to be placed ([`MAX_IMAGES`]).
    pub(crate) const MANY: Spread = Spread { places: u64::MAX, smallest: 1.0 };

    /// The places that the visible Transform effects of group or layer `n` give what is in it, when `n` has
    /// these places.
    pub(crate) fn in_group(self, n: &Node) -> Spread {
        self.moved_by(n.appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform"), n.id.0)
    }

    /// These places, each moved and copied by the Transform effects `effects` of the object with this `seed`.
    fn moved_by<'a>(mut self, effects: impl Iterator<Item = &'a Effect>, seed: u64) -> Spread {
        for e in effects {
            let (map, copies) = crate::distort::transform_map(craft_geom::Rect::ZERO, &crate::merged_params(&e.id, &e.params), seed);
            self.places = self.places.saturating_mul(copies as u64 + 1);
            let area = map.determinant().abs();
            // With copies, the first place is the object where it was.
            self.smallest *= if copies == 0 { area } else { area.powf(copies as f64).min(1.0) };
        }
        self
    }
}

/// Can type, placed image or symbol instance `n` stay in a [`drawn_container`], as an object that places
/// its own images ([`own_images`]), when the groups around it, with Transform effects only, give it the
/// places `around`? Not when it is drawn through other art, past [`MAX_IMAGES`], or when a map flattens an
/// image. Found from the effects alone. When they ask for more copies than fit, those that `n` keeps within
/// reach are counted as [`own_images`] counts them, with the art in `doc`.
pub(crate) fn may_place_own_images(doc: Option<&Document>, n: &Node, around: Spread) -> bool {
    if !places_member_images(n) || n.extras().mask.is_some() || n.projection().is_some() {
        return false;
    }
    let Some(at) = crate::rasterize_stage(n) else { return false };
    let images = around.moved_by(at.iter().filter_map(|&i| n.appearance.effects.get(i)), n.id.0);
    let stage = crate::staged(n, &at);
    if images.smallest <= 1e-12 || places_no_image(&stage) {
        return false;
    }
    let most = MAX_IMAGES as u64;
    if images.places <= most {
        return true;
    }
    if doc.is_none() || around.places > most {
        return false;
    }
    let maps = crate::group::probing_art(|| art_stage_maps_within(doc, &stage, n, &at, MAX_IMAGES, || {}));
    maps.is_some_and(|maps| !maps.is_empty() && maps_are_invertible(&maps) && around.places.saturating_mul(maps.len() as u64) <= most)
}

/// Name a place for `art`, the art of `n` with its own effects, made without places, when `n` places
/// `images` images ([`own_images`]). The Transform effects around it move that art, and
/// [`drawn_container`] then gives `n` itself, with Transform effects that take its images as far.
pub(crate) fn name_own_images(n: &Node, images: usize, art: &mut Node) {
    if !matches!(art.kind, NodeKind::Group { .. }) || holds_kept_shape(art) || !places_fit([(art.id, images)]) {
        return;
    }
    let look = Look { source: Some(n.clone()), ..Default::default() };
    if let Some(mut effect) = named(art.id, Rc::new(look), Affine::IDENTITY) {
        effect.params["images"] = json!(images);
        art.appearance.effects.push(effect);
        count_places([(art.id, images)]);
    }
}

/// The art of path or compound path `n` ([`crate::reshape::own_effects_art`]) for a [`drawn_container`],
/// when Transform effects place an image of it or of one of its fills and strokes: a group of those
/// images and of what else `n` draws ([`crate::placed_image_group`]), each image a path that names its
/// place. `None` when they place none, or one of an object that [`drawn_container`] leaves out.
pub(crate) fn placed_images_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return None;
    }
    counted_images(n, |left| images_in(doc, n, left))
}

/// What `make` makes of the images of `n` with the room it is given, those images counted. `None`, with
/// the work of `make` taken back, when places are not kept, for an object in perspective, and when
/// `make` gives nothing.
fn counted_images(n: &Node, make: impl FnOnce(&mut Room) -> Option<Node>) -> Option<Node> {
    if !keeps_places() || n.projection().is_some() {
        return None;
    }
    let mut left = Room { images: MAX_IMAGES, geometry: Budget::EFFECTS };
    let art = try_placement(|| make(&mut left).ok_or(())).ok()?;
    count_places([(n.id, MAX_IMAGES - left.images)]);
    Some(art)
}

/// How [`reshaped_images_art`] makes the art of an object, within the limits on that art.
pub(crate) struct MemberArt<'a> {
    /// Is there room to measure the art of the object given?
    pub room: &'a dyn Fn(&Node) -> bool,
    /// The art of the object given with its effects. It counts toward the limits when it is made.
    pub art: &'a dyn Fn(&Node) -> Option<Node>,
    /// Count that many more objects, those of the copies of the art. `false` when they do not fit.
    pub takes: &'a dyn Fn(u64) -> bool,
}

/// The images that the Transform effects of type, placed image or symbol instance `n` place, for a
/// [`drawn_container`] whose effects reshape its art: a group of them, with the raster effects listed after
/// those Transform effects, each image a group of the art it is made of that names its place. `member` makes
/// that art of `n` with the effects before the image is placed. The group's effects then reshape the art in
/// each place, and [`put_in_place`] gives it in the coordinates of its image, with `n`'s raster effects and
/// Transform effects that take the image to its place. `None` when places are not kept, for other objects,
/// when the effects around `n` only move its images ([`own_images`]), for an object in perspective or with
/// an opacity mask, past [`MAX_IMAGES`], and when the art cannot be placed ([`whole_art`]).
pub(crate) fn reshaped_images_art(doc: Option<&Document>, n: &Node, member: &MemberArt<'_>) -> Option<Node> {
    if !ReshapedInstances::on() || !places_member_images(n) || n.extras().mask.is_some() {
        return None;
    }
    counted_images(n, |left| {
        let mut group = own_image_group(n).or_else(|| places_own_image(n).then(|| with_attributes(image_alone(n), n)))?;
        let [image] = group.children()?.as_slice() else { return None };
        let images = reshaped_images_of(doc, image, left, member)?;
        *group.children_mut()? = images;
        flag_pieces(&mut group);
        Some(group)
    })
}

/// The art of `n` in each place that its Transform effects put its image in, the lowest first, as
/// [`images_of`] gives a path. `None` when a map flattens the image, when the art cannot be placed
/// ([`whole_art`]), and past `left` or the limits of `member`, which are checked before the art is measured
/// and before it is copied.
fn reshaped_images_of(doc: Option<&Document>, n: &Node, left: &mut Room, member: &MemberArt<'_>) -> Option<Vec<Arc<Node>>> {
    let at = crate::rasterize_stage(n)?;
    let stage = crate::staged(n, &at);
    if !(member.room)(&stage) {
        return None;
    }
    // Keep the report from the final maps separate from reports made while measuring their art.
    let mut omitted = false;
    let maps = crate::group::probing_art(|| art_stage_maps_within(doc, &stage, n, &at, left.images, || omitted = true))?;
    if maps.is_empty() || !maps_are_invertible(&maps) || !places_fit([(n.id, MAX_IMAGES - left.images + maps.len())]) {
        return None;
    }

    let ImageArt { mut art, inner, effects } = image_art(doc, &stage, &|stage| whole_art(stage, member.art))?;
    let nodes = art.count_with_masks();
    if nodes.saturating_mul(maps.len()) > crate::distort::max_copy_objects() {
        return None;
    }
    left.take(maps.len(), art_cost(&art))?;
    // The first place is counted when the art is made.
    let copies = nodes.saturating_mul(maps.len() - 1);
    if copies > 0 && !(has_work_room(copies) && (member.takes)(copies as u64) && reserve_placement_work(|| copies)) {
        return None;
    }
    let one = maps.len() == 1;
    freeze_live_outlines(&mut art);
    let look = Rc::new(Look { source: None, inner, effects, made: Some(art.clone()) });
    let inside = look.inside();
    let place = |map: Affine| {
        let map = map * inside;
        look.placed_effects(map, true)?;
        let mut placed = art.clone();
        // The strokes of the image scale with it.
        placed.transform(map, true);
        left.spend(art_cost(&placed))?;
        placed.extras_mut().image_marks = None;
        placed.appearance.effects = look.raster_effects();
        if one {
            let turn = map.with_translation(Vec2::ZERO);
            crate::raster::follow_contents(&mut placed.appearance.effects, turn, Affine::IDENTITY, n.id.0);
        }
        placed.appearance.effects.push(named(placed.id, Rc::clone(&look), map)?);
        Some(Arc::new(placed))
    };
    let images = maps.into_iter().map(place).collect::<Option<Vec<_>>>()?;
    if omitted {
        crate::note_incomplete_effect();
    }
    Some(images)
}

/// The art that `art_of` makes of `stage`, type, a placed image or a symbol instance without the Transform
/// effects that place its image, apart from its raster effects. `None` when `stage` has other Transform
/// effects that place an image of it or is drawn through other art, when an effect left a part of the art
/// as it was, and when an object in the art has raster effects or an opacity mask of its own, or a fill or
/// stroke with effects: those would be drawn at the size of the place.
fn whole_art(stage: &Node, art_of: &dyn Fn(&Node) -> Option<Node>) -> Option<(Node, Vec<Effect>)> {
    if crate::rasterize_stage(stage).is_some() || places_no_image(stage) {
        return None;
    }
    // A Transform effect that moves nothing makes an image or a symbol instance the paths that it shows.
    let mut unplaced = stage.clone();
    unplaced.appearance.effects.extend(crate::distort::pinned_transforms(Affine::IDENTITY, true)?);
    let mut art = without_places(|| art_of(&unplaced))?;
    let effects = std::mem::take(&mut art.appearance.effects);
    let placeable = matches!(art.kind, NodeKind::Group { .. }) && !holds_kept_shape(&art) && !holds_own_effects(&art);
    placeable.then_some((art, effects))
}

/// Does `n` or an object in it have effects that draw, itself or on a fill or stroke, or an opacity mask?
fn holds_own_effects(n: &Node) -> bool {
    let draws = |effects: &[Effect]| effects.iter().any(|e| e.visible && !vectorcraft_doc::open_fills::is_part_effect(&e.id));
    draws(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| draws(i.effects()))
        || n.extras().mask.is_some()
        || n.children().into_iter().flatten().any(|c| holds_own_effects(c))
}

/// Can type `n` place an image of one path: does it have one run of characters, without inline graphics or
/// a painted frame, which are drawn beside its characters?
fn may_place_type(n: &Node) -> bool {
    let NodeKind::Text(t) = &n.kind else { return false };
    t.runs.iter().all(|r| r.inline.is_none()) && t.runs.iter().filter(|r| !r.text.is_empty()).count() == 1 && !has_painted_type_frame(n)
}

/// Is the group or layer `n` evaluated as a whole, so that [`place_type_members`] leaves it as it is:
/// live objects, 3D effects, Pathfinder effects, compound shapes, Shaper groups, and containers whose
/// copies carry raster effects?
fn drawn_whole(n: &Node) -> bool {
    vectorcraft_doc::live::is_live(n)
        || crate::has_solid(n)
        || crate::has_revolve(n)
        || crate::has_pathfinder(n)
        || n.extras().compound_shape
        || n.extras().shaper.is_some()
        || copied_container_raster_at(n).is_some()
}

/// Make the type among the members of `n`, a container being evaluated for [`drawn_container`], and of the
/// groups and layers in it the paths of the images that its Transform effects place ([`type_images_art`]),
/// before the other type is outlined. A clipping path stays as it is, and so does the type left once
/// [`crate::SYMBOL_ART_MAX_NODES`] objects are made.
pub(crate) fn place_type_members(doc: Option<&Document>, n: &mut Node) {
    if !keeps_places() {
        return;
    }
    if let (Some(members), Some(children)) = (members_with_placed_type(doc, n), n.children_mut()) {
        *children = members;
    }
}

/// The members of `n` with the type that [`place_type_members`] replaces, `None` when there is none.
fn members_with_placed_type(doc: Option<&Document>, n: &Node) -> Option<Vec<Arc<Node>>> {
    let children = n.children()?;
    let mut members = None;
    let clip_at = n.clipping_path_index();
    for (i, c) in children.iter().enumerate().filter(|(i, _)| clip_at != Some(*i)) {
        if let Some(art) = with_placed_type(doc, c) {
            members.get_or_insert_with(|| children.clone())[i] = Arc::new(art);
        }
    }
    members
}

/// The member `n` as [`place_type_members`] draws it, `None` when it stays as it is.
fn with_placed_type(doc: Option<&Document>, n: &Node) -> Option<Node> {
    if !n.visible {
        return None;
    }
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        let rasterizes = || n.appearance.effects.iter().any(|e| e.visible && e.id == crate::RASTERIZE);
        if !matches!(n.kind, NodeKind::Text(_)) || !rasterizes() || !has_type_room() {
            return None;
        }
        let one_path = if may_place_type(n) { type_images_art(doc, n) } else { None };
        let art = one_path.or_else(|| own_images_type_art(doc, n)).or_else(|| reshaped_images_type_art(doc, n));
        let made = art.as_ref().map_or(0, Node::count_with_masks);
        PLACES.with_borrow_mut(|places| {
            if let Some(places) = places {
                places.type_objects = places.type_objects.saturating_add(made as u64 + 1);
            }
        });
        return art;
    }
    if drawn_whole(n) {
        return None;
    }
    let _later = later_effects_of(n);
    let members = members_with_placed_type(doc, n)?;
    let mut n = n.clone();
    *n.children_mut()? = members;
    Some(n)
}

/// Can [`place_type_members`] make more objects?
fn has_type_room() -> bool {
    PLACES.with_borrow(|places| places.as_ref().is_some_and(|places| places.type_objects < crate::SYMBOL_ART_MAX_NODES))
}

/// [`placed_images_art`] for type `n`, a group marked as its outlines. Also `None` when its outlines do
/// not make one path ([`type_path`]).
fn type_images_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let mut art = counted_images(n, |left| {
        if !vectorcraft_doc::live::counts_work() {
            return images_in(doc, n, left);
        }
        let added = |art: &Option<Node>| art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(n.count_with_masks()));
        vectorcraft_doc::live::charging_unreserved(|| images_in(doc, n, left), added).flatten()
    })?;
    mark_type_art(&mut art, n);
    Some(art)
}

/// Mark `art` as the outlines of type `n`.
fn mark_type_art(art: &mut Node, n: &Node) {
    art.extras_mut().type_outlines = true;
    raise_with(art, n);
}

/// Raise `art`, the art of `n`, in an Intertwine group where `n` is raised.
fn raise_with(art: &mut Node, n: &Node) {
    let mut extras = art.extras_mut();
    (extras.intertwine, extras.intertwine_tiers) = (n.extras().intertwine.clone(), n.extras().intertwine_tiers.clone());
}

/// The outlines of type `n` with its own effects, which name a place for the type itself
/// ([`name_own_images`]). `None` when `n` places no image that the effects around it only move
/// ([`own_images`]). When raster effects are listed after the Transform effects that place it, those
/// outlines are in a group that has these raster effects ([`group_around_image`]).
fn own_images_type_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let around = group_around_image(n);
    let source = around.as_ref().map_or(n, |(_, image)| &**image);
    let images = own_images(doc, source, || true)?;
    charged_type_art(n, || {
        let mut art = without_places(|| as_art(doc, source, None))?;
        mark_type_art(&mut art, source);
        name_own_images(source, images, &mut art);
        if !has_place(&art) {
            return None;
        }
        let Some((group, _)) = &around else { return Some(art) };
        let mut group = group.clone();
        *group.children_mut()? = vec![Arc::new(art)];
        raise_with(&mut group, n);
        Some(group)
    })
}

/// The art that `make` gives for type `n`. In a placement limit, the objects that it has beyond those of `n`
/// are charged. `None` when they do not fit or `make` gives none: the work and the counts of `make` are then
/// taken back, so that the art drawn in its stead has the same room.
fn charged_type_art(n: &Node, make: impl FnOnce() -> Option<Node>) -> Option<Node> {
    if !vectorcraft_doc::live::counts_work() {
        return make();
    }
    let before = n.count_with_masks();
    let added = |art: &Option<Node>| art.as_ref().map_or(0, |art| art.count_with_masks().saturating_sub(before));
    let charged = || vectorcraft_doc::live::charging_unreserved(make, added).flatten().ok_or(());
    try_placement(|| crate::group::undoing_failed_member_work(charged)).ok()
}

/// [`reshaped_images_art`] for type `n`, each image a group marked as its outlines.
fn reshaped_images_type_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let outlines = |stage: &Node| {
        let mut art = as_art(doc, stage, None)?;
        mark_type_art(&mut art, stage);
        Some(art)
    };
    let member = MemberArt { room: &|_| true, art: &outlines, takes: &|_| true };
    let mut art = charged_type_art(n, || reshaped_images_art(doc, n, &member))?;
    raise_with(&mut art, n);
    Some(art)
}

/// The art of type, a group whose pieces all have one outline, as one path. One drawn piece keeps its
/// fills and strokes. The fills of several drawn pieces are in their paint order, and `None` when one
/// of them draws a stroke. Pieces that draw nothing are left out. `None` for other art, such as that of
/// several runs, which group effects reshape one by one.
fn type_path(art: &Node) -> Option<Node> {
    let mut pieces = art.children()?.iter();
    let first = pieces.next()?;
    let shape = leaf_geometry(first)?;
    if !pieces.all(|c| leaf_geometry(c).is_some_and(|other| other == shape)) {
        return None;
    }
    let mut drawn = vec![];
    for c in art.children()? {
        if c.extras().mask.is_some() || !c.appearance.effects.is_empty() || c.opacity < 1.0 || c.blend != BlendMode::Normal {
            return None;
        }
        if c.appearance.items.iter().any(crate::draws) {
            drawn.push(c);
        }
    }
    let (first, rest) = drawn.split_first()?;
    if !rest.is_empty() && drawn.iter().any(|c| c.appearance.items.iter().any(|i| !i.is_fill() && crate::draws(i))) {
        return None;
    }
    let mut leaf = Node::clone(first);
    leaf.appearance.items.extend(rest.iter().flat_map(|c| c.appearance.items.iter().cloned()));
    Some(leaf)
}

/// What is left for the images of all the fills and strokes of one path.
struct Room {
    images: usize,
    /// What the paths in all their places may cost together.
    geometry: Budget,
}

impl Room {
    /// Take `places` images of a path that costs `cost`. Gives what the path may cost in each place, or
    /// `None` when the images or the path in all the places do not fit.
    fn take(&mut self, places: usize, cost: Budget) -> Option<Budget> {
        let share = self.geometry.shared_by(places);
        if !share.fits(cost) {
            return None;
        }
        self.images = self.images.checked_sub(places)?;
        Some(share)
    }

    /// Count `cost`, that of the path of an image in its place. `None` when it does not fit.
    fn spend(&mut self, cost: Budget) -> Option<()> {
        if !self.geometry.fits(cost) {
            return None;
        }
        self.geometry = self.geometry.minus(cost);
        Some(())
    }
}

/// See [`placed_images_art`]. Each image is taken from `left`.
fn images_in(doc: Option<&Document>, n: &Node, left: &mut Room) -> Option<Node> {
    let mut group = crate::placed_image_group(n).or_else(|| places_own_image(n).then(|| image_alone(n)))?;
    let mut made = vec![];
    for c in group.children()? {
        if !keeps_places() {
            return None;
        }
        if let Some(at) = crate::rasterize_stage(c) {
            made.extend(images_of(doc, c, &at, left)?);
        } else if crate::placed_image_group(c).is_some() {
            made.push(Arc::new(images_in(doc, c, left)?));
        } else if has_own_effects_art(c) {
            made.push(Arc::new(applied_own_effects(doc, c)?));
        } else if matches!(c.kind, NodeKind::Text(_)) {
            return None;
        } else {
            made.push(c.clone());
        }
    }
    *group.children_mut()? = made;
    flag_pieces(&mut group);
    keep_outlined_stroke(&n.appearance, &mut group);
    Some(group)
}

/// `n`, whose Transform effects at `at` place an image of it ([`crate::rasterize_stage`]), as a path in
/// each place, the lowest first. `None` when any placement flattens the path, so the group takes the
/// object's art with its flattened geometry. Also `None` when the image is not of one path
/// ([`image_art`]), and past `left`.
fn images_of(doc: Option<&Document>, n: &Node, at: &[usize], left: &mut Room) -> Option<Vec<Arc<Node>>> {
    if left.images == 0 {
        return None;
    }
    let stage = crate::staged(n, at);
    if !may_place(&stage) {
        return None;
    }
    let maps = image_maps(doc, &stage, n, at, left.images)?;
    if !places_fit([(n.id, MAX_IMAGES - left.images + maps.len())]) {
        return None;
    }

    let ImageArt { art: mut leaf, inner, effects } = image_art(doc, &stage, &|stage| path_art(doc, stage))?;
    // Reshaping raises the budget to fit the input path.
    let budget = left.take(maps.len(), art_cost(&leaf))?;
    let one = maps.len() == 1;
    freeze_live_outlines(&mut leaf);
    // The raster effects of a stroke still cut to the outline of what it paints.
    let cuts_to_stroke = crate::cuts_to_stroke(n);
    leaf.extras_mut().image_marks = cuts_to_stroke.then(|| Box::new(ImageMarks { cuts_to_stroke, ..Default::default() }));
    let look = Rc::new(Look { source: None, inner, effects, made: Some(leaf.clone()) });
    let inside = look.inside();
    let place = |map: Affine| {
        if !keeps_places() {
            return None;
        }
        let map = map * inside;
        // The strokes of the image scale with it.
        let transforms = crate::distort::pinned_transforms(map, true)?;
        let mut placed = reshape_path_alone(leaf.clone(), &transforms, budget, doc)?;
        left.spend(art_cost(&placed))?;
        placed.appearance.effects = look.raster_effects();
        if one {
            let turn = map.with_translation(Vec2::ZERO);
            crate::raster::follow_contents(&mut placed.appearance.effects, turn, Affine::IDENTITY, n.id.0);
        }
        placed.appearance.effects.push(named(placed.id, Rc::clone(&look), map)?);
        Some(Arc::new(placed))
    };
    maps.into_iter().map(place).collect()
}

/// The path or the group of art that an image is made of and the images inside that image ([`Look`]).
struct ImageArt {
    art: Node,
    inner: Vec<(Vec<Effect>, Affine)>,
    effects: Vec<Effect>,
}

/// Makes the art of an object that places no image: a path ([`path_art`]) or a group ([`whole_art`]), and
/// the raster effects of its image.
type MakeArt<'a> = &'a dyn Fn(&Node) -> Option<(Node, Vec<Effect>)>;

/// Can `stage`, an object without the Transform effects that place its image ([`crate::staged`]), give
/// the one path of [`image_art`]? Checked before anything is made of it.
fn may_place(stage: &Node) -> bool {
    if crate::placed_image_group(stage).is_some() {
        return true;
    }
    let reshaped_items = stage.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()));
    // The copies in an image of copies are several objects.
    let one_object = !has_transform_art(stage) && !images_copies(stage);
    crate::rasterize_stage(stage).is_none() && !reshaped_items && !places_no_image(stage) && one_object
}

/// Does an object or character stroke need a glyph boundary different from its fill path?
fn type_stroke_differs(stage: &Node, text: &vectorcraft_doc::TextObject) -> bool {
    let object_stroke = stage.appearance.has_drawn_stroke();
    let run_strokes = text.runs.iter().any(|r| r.style.has_stroke());
    if !object_stroke && !run_strokes {
        return false;
    }
    let layout = vectorcraft_text::laid_out(text);
    layout.glyphs.iter().filter(|g| !g.off_path).chain(&layout.ruby).any(|g| {
        (object_stroke || text.runs.get(g.run).is_some_and(|r| r.style.has_stroke()))
            && g.outline.iter().filter(|el| matches!(el, kurbo::PathEl::MoveTo(_))).nth(1).is_some()
            && crate::stroke_boundary(&g.outline).is_some_and(|boundary| boundary != g.outline)
    })
}

/// Removes live shape data so placement transforms the current outlines.
fn freeze_live_outlines(n: &mut Node) {
    if let NodeKind::Path { live, .. } = &mut n.kind {
        *live = None;
    }
    for child in n.children_mut().into_iter().flatten().filter(|child| child.live_shape().is_some() || child.children().is_some()) {
        freeze_live_outlines(Arc::make_mut(child));
    }
}

/// The art that `make` gives of `stage`, an object without the Transform effects that place its image, with
/// the raster effects of the image. When `stage` places another image inside that one, once and alone,
/// the art is in the coordinates of the innermost image. `None` when `make` gives none or when an inner
/// map is identity and cannot separate the raster stages.
fn image_art(doc: Option<&Document>, stage: &Node, make: MakeArt<'_>) -> Option<ImageArt> {
    if let Some(group) = crate::placed_image_group(stage) {
        let [image] = &group.children()?[..] else { return None };
        let at = crate::rasterize_stage(image)?;
        let inside = crate::staged(image, &at);
        let maps = image_maps(doc, &inside, image, &at, 1)?;
        let [map] = maps[..] else { return None };
        // An identity Transform does not separate raster stages.
        if map == Affine::IDENTITY {
            return None;
        }
        let mut art = image_art(doc, &inside, make)?;
        let own = std::mem::replace(&mut art.effects, group.appearance.effects.clone());
        art.inner.push((own, map));
        return Some(art);
    }
    let (art, effects) = make(stage)?;
    Some(ImageArt { art, inner: vec![], effects })
}

/// The art of `stage`, an object without the Transform effects that place its image, as one path, and the
/// raster effects of the image. `None` for other art.
fn path_art(doc: Option<&Document>, stage: &Node) -> Option<(Node, Vec<Effect>)> {
    if !may_place(stage) {
        return None;
    }
    if let NodeKind::Text(text) = &stage.kind {
        if type_stroke_differs(stage, text) {
            return None;
        }
        let art = as_art(doc, stage, None)?;
        return Some((type_path(&art)?, art.appearance.effects.clone()));
    }
    let mut art = applied_own_effects(doc, stage)?;
    let effects = std::mem::take(&mut art.appearance.effects);
    Some((only_path(art)?, effects))
}

/// The maps by which the Transform effects at `at` of `n` place its image, at most `most`, the lowest
/// first. `stage` is `n` without them. `None` past `most`, when a map flattens the image, and for an
/// object that is neither a path nor one that [`places_art_images`] finds.
fn image_maps(doc: Option<&Document>, stage: &Node, n: &Node, at: &[usize], most: usize) -> Option<Vec<Affine>> {
    let maps = if matches!(stage.kind, NodeKind::Text(_)) {
        art_stage_maps_within(doc, stage, n, at, most, crate::note_incomplete_effect)?
    } else if places_art_images(stage) {
        crate::group::probing_art(|| art_stage_maps_within(doc, stage, n, at, most, || {}))?
    } else {
        let (path, _) = leaf_geometry(stage)?;
        let ctx = GeomContext { doc, ..GeomContext::of(stage) };
        let geometry = |fx: &[Effect]| crate::apply_geometry_carrying(fx, &path, path.bounds().unwrap_or_default(), &ctx);
        crate::raster::stage_maps_within(n, at, &geometry, most)?
    };
    maps_are_invertible(&maps).then_some(maps)
}

/// Whether each map keeps the image from flattening.
fn maps_are_invertible(maps: &[Affine]) -> bool {
    maps.iter().all(|m| m.determinant().abs() > 1e-12)
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use serde_json::Value;
    use vectorcraft_doc::color::Color;
    use vectorcraft_doc::{Appearance, LiveShape, StrokeLayer};

    use super::*;

    fn fx(id: &str, params: Value) -> Effect {
        Effect { id: id.into(), params, visible: true }
    }

    fn transform(params: Value) -> Effect {
        fx("distort.transform", params)
    }

    /// A group with a Transform effect with the params `own` around a rectangle over 10..30 × 10..26 pt
    /// with the effects `effects` and one fill or stroke with the effects `on_item`.
    fn group(own: Value, effects: Vec<Effect>, mut item: AppearanceItem, on_item: Vec<Effect>) -> Node {
        *item.effects_mut() = on_item;
        let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 26.0)), Appearance::default());
        n.appearance.items = vec![item];
        n.appearance.effects = effects;
        let mut g = Node::group(NodeId(2), vec![Arc::new(n)]);
        g.appearance.effects = vec![transform(own)];
        g
    }

    fn fill() -> AppearanceItem {
        AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))))
    }

    fn stroke() -> AppearanceItem {
        AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 2.0))
    }

    /// The paths in `n`, in paint order.
    fn paths(n: &Node) -> Vec<&Node> {
        let mut out = vec![];
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Path { .. }) {
                out.push(c);
            }
        });
        out
    }

    fn ids(n: &Node) -> Vec<&str> {
        n.appearance.effects.iter().map(|e| e.id.as_str()).collect()
    }

    /// The objects in `n` with the effect `id` of their own, in paint order.
    fn carrying<'a>(n: &'a Node, id: &str) -> Vec<&'a Node> {
        let mut out = vec![];
        n.walk(&mut |c| {
            if ids(c).contains(&id) {
                out.push(c);
            }
        });
        out
    }

    /// The nested symbol art that a placement counts stays counted only when the placement succeeds.
    #[test]
    fn a_failed_placement_takes_back_the_nested_art_it_counted() {
        use crate::bake::{nested_counts, restore_nested};

        for (result, counts) in [(Err(()), (3, 4)), (Ok(()), (7, 8))] {
            restore_nested((3, 4));
            let made = try_placement(|| {
                restore_nested((7, 8));
                result
            });
            assert_eq!((made, nested_counts()), (result, counts));
        }
        restore_nested((0, 0));
    }

    /// Export losses from a refused placement are discarded, and losses from a retained one count.
    #[test]
    fn a_placement_reports_only_retained_export_losses() {
        use crate::bake::{nested_has_room, raster_staging_losses};

        let cleanup: Result<(), ()> = try_placement(|| {
            assert!(!nested_has_room(u64::MAX));
            let (groups, art, refused) = raster_staging_losses();
            for result in [Err(()), Ok(())] {
                assert_eq!(
                    try_placement(|| {
                        assert!(!nested_has_room(u64::MAX));
                        result
                    }),
                    result
                );
                assert_eq!(raster_staging_losses(), (groups, art, refused.wrapping_add(u64::from(result.is_ok()))));
            }
            Err(())
        });
        assert_eq!(cleanup, Err(()));
    }

    /// An attempt that fails leaves the places, their counts and the refusal as they were before it, and one
    /// that succeeds keeps what it adds. The places before it are not copied for the attempt.
    #[test]
    fn a_failed_attempt_takes_back_only_its_own_places() {
        let look = Rc::new(Look::default());
        let _places = Places::enter(Some(Placement::default()));
        let place = || {
            assert!(named(NodeId(1), Rc::clone(&look), Affine::IDENTITY).is_some());
            count_places([(NodeId(1), 2)]);
            PLACES.with_borrow_mut(|places| places.as_mut().unwrap().type_objects += 5);
        };
        let state = || {
            PLACES.with_borrow(|places| {
                let places = places.as_ref().unwrap();
                (places.list.len(), places.counts[&NodeId(1)], places.counted.len(), places.type_objects, places.refused)
            })
        };
        place();
        let failed = undoing_places(|| {
            assert_eq!(Rc::strong_count(&look), 2, "one here and one in the list");
            place();
            refuse_placement();
            Err::<(), ()>(())
        });
        assert_eq!((failed, state()), (Err(()), (1, 2, 1, 5, false)));
        let made = undoing_places(|| {
            place();
            Ok::<(), ()>(())
        });
        assert_eq!((made, state()), (Ok(()), (2, 4, 2, 10, false)));
    }

    /// The path or compound path that `art` draws of the member of [`group`] when its image is made of its
    /// reshaped shape: the one member of a group with the id of that member and the Rasterize effect.
    fn reshaped_member(art: &Node) -> &Node {
        let made = carrying(art, crate::RASTERIZE);
        let [image] = made.as_slice() else { panic!("{} images", made.len()) };
        assert!(matches!(image.kind, NodeKind::Group { .. }), "the image is of a group");
        assert_eq!((image.id, ids(image)), (NodeId(1), vec![crate::RASTERIZE]));
        assert_eq!(carrying(art, "distort.transform").len(), 0, "no Transform effect places the image");
        let Some([path]) = image.children().map(Vec::as_slice) else { panic!("one path in the image") };
        assert_eq!(ids(path), [""; 0]);
        path
    }

    /// The composed map of the Transform effects of `n`.
    fn placement_map(n: &Node) -> Affine {
        n.appearance
            .effects
            .iter()
            .filter(|e| e.id == "distort.transform")
            .fold(Affine::IDENTITY, |map, e| crate::distort::transform_affine(Rect::ZERO, &crate::merged_params(&e.id, &e.params), n.id.0) * map)
    }

    fn placed(n: &Node, at: (f64, f64)) -> craft_geom::Point {
        placement_map(n) * craft_geom::Point::from(at)
    }

    fn assert_near(at: craft_geom::Point, want: (f64, f64), what: &str) {
        assert!(at.distance(want.into()) < 1e-9, "{what}: {at:?}, not {want:?}");
    }

    /// The Transform effects reproduce the map's point placements and determinant.
    #[test]
    fn transform_effects_reproduce_a_map() {
        let maps = [
            ("move", Affine::translate((4.0, -3.0))),
            ("turn", Affine::translate((5.0, 6.0)) * Affine::rotate(0.7)),
            ("stretch", Affine::rotate(-2.0) * Affine::scale_non_uniform(3.0, 0.5)),
            ("reflection", Affine::rotate(1.0) * Affine::scale_non_uniform(-1.0, 2.0)),
            ("skew", Affine::new([1.0, 0.4, -0.9, 2.0, 7.0, 8.0])),
            ("reflected skew", Affine::new([-1.0, 0.4, 0.9, 2.0, 7.0, 8.0])),
            ("strongly uneven scales", Affine::rotate(0.0001) * Affine::scale_non_uniform(1e6, 2e-8) * Affine::rotate(0.5)),
            ("two of the largest scales", Affine::translate((-25_000.0, 9.0)) * Affine::scale(1600.0)),
        ];
        for (name, map) in maps {
            let mut n = Node::group(NodeId(1), vec![]);
            n.appearance.effects = crate::distort::pinned_transforms(map, false).unwrap();
            let composed = placement_map(&n);
            let relative_error = (composed.determinant() / map.determinant() - 1.0).abs();
            assert!(relative_error < 1e-3, "{name}: determinant relative error {relative_error}");
            for at in [(0.0, 0.0), (10.0, 0.0), (3.0, 20.0)] {
                let point = craft_geom::Point::from(at);
                let want = map * point;
                assert!((composed * point).distance(want) < 1e-9 * want.to_vec2().hypot().max(1.0), "{name}");
            }
        }
        assert!(crate::distort::pinned_transforms(Affine::scale_non_uniform(1.0, 0.0), false).is_none());
        let map = Affine::scale_non_uniform(1e6, 1e-14);
        assert!(map.determinant().abs() > 1e-12);
        assert!(crate::distort::pinned_transforms(map, false).is_none());
    }

    /// In a group with a geometry effect, a path whose Rasterize image a Transform effect turns keeps
    /// its shape, its stroke weight and the raster effects in the image, and the Transform effects after
    /// them turn the image about the center of the path and then as the group's Transform effect says.
    #[test]
    fn an_image_in_a_group_is_made_before_the_transform_effects() {
        // The shadow reaches as far on each side, so the center of what is drawn stays that of the path.
        let shadow = fx("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 2}));
        let list = || vec![shadow.clone(), fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90, "scaleH": 200}))];
        for (name, item) in [("fill", fill()), ("stroke", stroke())] {
            for (whose, own, on_item) in [("its own", vec![], list()), ("the object's", list(), vec![])] {
                let what = format!("{name}, {whose}");
                let g = group(json!({"moveH": 5}), own, item.clone(), on_item);
                let art = drawn_container(None, &g).unwrap();
                let made = paths(&art);
                let [image] = made.as_slice() else { panic!("{what}: {} paths", made.len()) };
                assert_eq!(ids(image), ["stylize.dropShadow", crate::RASTERIZE, "distort.transform"], "{what}");
                assert_eq!(image.appearance.effects[0], shadow, "{what}");
                let b = image.geometric_bounds().unwrap();
                assert_near(b.origin(), (10.0, 10.0), &what);
                assert_near((b.x1, b.y1).into(), (30.0, 26.0), &what);
                if let AppearanceItem::Stroke(s) = &image.appearance.items[0] {
                    assert_eq!(s.width, 2.0, "{what}");
                }
                // The center of the path moves with the group. The middle of its right side is 10 pt from the
                // center, 20 pt once stretched, and above it once turned.
                assert_near(placed(image, (20.0, 18.0)), (25.0, 18.0), &what);
                assert_near(placed(image, (30.0, 18.0)), (25.0, -2.0), &what);

                // The art that other passes take has the shape of the turned path.
                let plain = crate::evaluate_container(None, &g).unwrap();
                let b = plain.geometric_bounds().unwrap();
                assert_near(b.origin(), (17.0, -2.0), &what);
                assert_near((b.x1, b.y1).into(), (33.0, 38.0), &what);
                plain.walk(&mut |c| assert!(!ids(c).contains(&PLACED) && !ids(c).contains(&"distort.transform"), "{what}"));
            }
        }
    }

    #[test]
    fn a_group_move_preserves_the_outline_of_a_stretched_rounded_rectangles_image() {
        let live = LiveShape::Rectangle {
            w: 20.0,
            h: 16.0,
            radii: [4.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((10.0, 10.0)),
        };
        let outline = live.to_path();
        let mut member = Node::path(NodeId(1), outline.clone(), Appearance::default());
        let NodeKind::Path { live: shape, .. } = &mut member.kind else { panic!("a path") };
        *shape = Some(Box::new(live));
        member.appearance.items = vec![fill()];
        member.appearance.effects = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 200}))];
        let mut g = Node::group(NodeId(2), vec![Arc::new(member)]);
        g.appearance.effects = vec![transform(json!({"moveH": 5}))];

        let art = drawn_container(None, &g).unwrap();
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
        assert_near(placed(image, (20.0, 18.0)), (25.0, 18.0), "moved center");
        assert_near(placed(image, (30.0, 18.0)), (45.0, 18.0), "stretched right edge");

        let actual = image.path_data().unwrap();
        assert_eq!(actual.subpaths.len(), outline.subpaths.len());
        for (actual, expected) in actual.subpaths.iter().zip(&outline.subpaths) {
            assert_eq!(actual.closed, expected.closed);
            assert_eq!(actual.anchors.len(), expected.anchors.len());
            for (actual, expected) in actual.anchors.iter().zip(&expected.anchors) {
                let points = [(actual.p, expected.p), (actual.h_in, expected.h_in), (actual.h_out, expected.h_out)];
                let off = points.into_iter().map(|(a, b)| a.distance(b)).fold(0.0, f64::max);
                assert!(off < 1e-9, "{actual:?}, expected {expected:?}");
            }
        }
    }

    /// A member flattened after Rasterize contributes its flattened geometry to the group's effects.
    #[test]
    fn a_flattened_member_keeps_its_geometry_in_a_group() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 0}))];
        let g = group(json!({"rotate": 45}), list, fill(), vec![]);
        let art = drawn_container(None, &g).unwrap();
        let plain = crate::evaluate_container(None, &g).unwrap();
        assert_eq!(art.geometric_bounds().unwrap(), plain.geometric_bounds().unwrap());
        let made = paths(&art);
        assert!(!made.is_empty());
        assert!(made.iter().all(|p| !ids(p).contains(&"distort.transform")));
    }

    /// A group that flattens a placed image rasterizes the reshaped member at its own stroke weight.
    #[test]
    fn a_group_that_flattens_a_members_image_keeps_the_members_stroke_weight() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 200, "scaleV": 200}))];
        let g = group(json!({"scaleH": 0}), list, stroke(), vec![]);
        let art = drawn_container(None, &g).unwrap();
        let AppearanceItem::Stroke(s) = &reshaped_member(&art).appearance.items[0] else { panic!("a stroke") };
        assert_eq!(s.width, 2.0);
    }

    /// The group's own Transform effect turns the images of its members as well. A raster
    /// effect listed after the Transform effect of the member paints around the placed image.
    #[test]
    fn a_groups_transform_turns_the_images_of_its_members() {
        let shadow = fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}));
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90})), shadow];
        let g = group(json!({"rotate": 90}), vec![], fill(), list);
        let art = drawn_container(None, &g).unwrap();
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
        // Half a turn about the center.
        assert_near(placed(image, (30.0, 26.0)), (10.0, 10.0), "turned twice");
        let mut around = 0;
        art.walk(&mut |c| around += usize::from(ids(c) == ["stylize.dropShadow"]));
        assert_eq!(around, 1);
    }

    /// The image of a stroke whose Rasterize effect makes a clipping mask is cut to the outline of the
    /// stroke in a group with geometry effects too. That of a fill is cut to the path.
    #[test]
    fn a_groups_transform_keeps_the_image_of_a_stroke_cut_to_the_stroke() {
        for (item, cut) in [(stroke(), true), (fill(), false)] {
            let list = vec![fx(crate::RASTERIZE, json!({"clippingMask": true})), transform(json!({"rotate": 90}))];
            let art = drawn_container(None, &group(json!({"rotate": 90}), vec![], item, list)).unwrap();
            let made = paths(&art);
            let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
            assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
            assert_eq!(crate::cuts_to_stroke(image), cut);
        }
    }

    /// Each copy that the group's Transform effect makes of a member has the member's image, turned with it.
    #[test]
    fn copies_of_a_member_turn_its_image_with_them() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let art = drawn_container(None, &group(json!({"rotate": 90, "copies": 1}), vec![], fill(), list)).unwrap();
        let made = paths(&art);
        let [copy, original] = made.as_slice() else { panic!("{} paths", made.len()) };
        for (image, at, what) in [(original, (28.0, 8.0), "the original"), (copy, (10.0, 10.0), "the copy")] {
            assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"], "{what}");
            assert_near(placed(image, (30.0, 26.0)), at, what);
        }
    }

    #[test]
    fn group_moves_share_one_placement_entry() {
        const MOVES: usize = 100;
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 3}))];
        let step = json!({"moveH": 2, "moveV": -1});
        let mut g = group(step.clone(), list, fill(), vec![]);
        g.appearance.effects = vec![transform(step); MOVES];

        ENTRIES_ADDED.set(0);
        let art = drawn_container(None, &g).unwrap();
        assert_eq!(ENTRIES_ADDED.get(), 1);
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
        let origin = image.geometric_bounds().unwrap().origin();
        assert_near(origin, (10.0, 10.0), "image origin");
        assert_near(placement_map(image) * origin, (213.0, -90.0), "image after all moves");
    }

    /// Scaling stores a radius of 0 given as a whole number as a float, which draws the same image. A
    /// larger radius makes another one.
    #[test]
    fn a_scaled_radius_of_zero_does_not_change_the_placed_image() {
        for (radius, changes) in [(json!(0), false), (json!(0.0), false), (json!(5), true)] {
            let g = group(json!({}), vec![fx("stylize.feather", json!({"radius": radius}))], fill(), vec![]);
            let leaf = &g.children().unwrap()[0];
            assert_eq!(changes_placed_appearance(leaf, Some(2.0), false), changes, "radius {radius}");
        }
    }

    /// A Transform effect of the group with Transform Objects off scales the strokes of its members, and
    /// their images are made of the scaled strokes.
    #[test]
    fn a_groups_transform_of_strokes_alone_scales_them_in_the_images() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let scale = json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true});
        let art = drawn_container(None, &group(scale, vec![], stroke(), list)).unwrap();
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        // The stroke's own Rasterize effect stays with the stroke, and no Transform effect places its image.
        assert_eq!(ids(image), [""; 0]);
        let AppearanceItem::Stroke(s) = &image.appearance.items[0] else { panic!("a stroke") };
        assert_eq!(s.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), [crate::RASTERIZE]);
        assert!((s.width - 4.0).abs() < 1e-9, "{}", s.width);
        assert_near(image.geometric_bounds().unwrap().origin(), (12.0, 8.0), "turned");
    }

    #[test]
    fn a_groups_scale_with_objects_off_remakes_an_image_with_rasterize_padding() {
        let scale = json!({"scaleH": 200, "scaleV": 200, "objects": false, "strokes": true});
        for room in [4, 0] {
            let list = vec![fx(crate::RASTERIZE, json!({"addAround": room})), transform(json!({"rotate": 90}))];
            let mut g = group(scale.clone(), list, fill(), vec![]);
            if room == 0 {
                let AppearanceItem::Stroke(mut hidden) = stroke() else { panic!("a stroke") };
                hidden.visible = false;
                let member = Arc::make_mut(&mut g.children_mut().unwrap()[0]);
                member.appearance.items.push(AppearanceItem::Stroke(hidden));
            }
            let art = drawn_container(None, &g).unwrap();
            if room == 0 {
                let made = paths(&art);
                let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
                assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"], "the image stays where it is placed");
            } else {
                assert_near(reshaped_member(&art).geometric_bounds().unwrap().origin(), (12.0, 8.0), "turned");
            }
        }
    }

    /// A translation with only Scale Strokes & Effects on leaves a stroked member's image in place.
    #[test]
    fn a_groups_translation_of_strokes_alone_keeps_the_image() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let g = group(json!({"moveH": 5, "objects": false, "strokes": true}), list, stroke(), vec![]);
        let art = drawn_container(None, &g).unwrap();
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
    }

    /// Transform Patterns alone leaves a solid-filled member's image in place.
    #[test]
    fn a_groups_transform_of_patterns_alone_keeps_a_solid_fills_image() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let g = group(json!({"moveH": 5, "objects": false, "patterns": true}), list, fill(), vec![]);
        let art = drawn_container(None, &g).unwrap();
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
    }

    /// Past the image limit, Rasterize makes one image of the reshaped path with all its copies.
    #[test]
    fn group_copies_past_the_image_limit_rasterize_the_reshaped_path() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let g = group(json!({"moveH": 5, "copies": MAX_IMAGES}), list, fill(), vec![]);
        let art = drawn_container(None, &g).unwrap();
        assert_eq!(leaf_geometry(reshaped_member(&art)).unwrap().0.subpaths.len(), MAX_IMAGES + 1);
    }

    /// Group copies of a member with its own copies count toward the member's image limit.
    #[test]
    fn group_copies_of_members_with_copies_fit_the_image_limit() {
        for (copies, images) in [(8, 0), (7, 64)] {
            let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 10, "copies": 7}))];
            let g = group(json!({"moveH": 5, "copies": copies}), list, fill(), vec![]);
            let art = drawn_container(None, &g).unwrap();
            let made = paths(&art);
            assert!(!made.is_empty());
            let turned = made.into_iter().filter(|p| ids(p).contains(&"distort.transform")).count();
            assert_eq!(turned, images, "{copies} group copies");
        }
    }

    /// The copies of a member that each carry its shadow keep the image that the member's fill turns, as the
    /// group reshapes them: with a Transform effect of the group and with Offset Path.
    #[test]
    fn copies_of_a_member_that_carry_a_shadow_turn_the_image_of_its_fill() {
        let shadow = fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}));
        let own = vec![shadow, transform(json!({"moveH": 50, "copies": 1}))];
        let turned = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        for (what, around, x) in [("moved", transform(json!({"moveH": 5})), 5.0), ("offset", fx("path.offsetPath", json!({"offset": 2})), 0.0)] {
            let mut g = group(json!({}), own.clone(), fill(), turned.clone());
            g.appearance.effects = vec![around];
            let art = drawn_container(None, &g).unwrap();
            let made = paths(&art);
            let [copy, original] = made.as_slice() else { panic!("{what}: {} paths", made.len()) };
            for (image, right) in [(original, 0.0), (copy, 50.0)] {
                assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"], "{what}");
                // A quarter turn about the center of the copy, (20, 18) or (70, 18).
                assert_near(placed(image, (30.0 + right, 26.0)), (28.0 + right + x, 8.0), what);
            }
            assert_eq!(carrying(&art, "stylize.dropShadow").len(), 2, "{what}: one shadow for each copy");
        }
    }

    /// A path beside type in a group with a fill of its own keeps the place of its image in each copy that a
    /// Transform effect makes of a group around that one, also when the copies carry a raster effect.
    #[test]
    fn copies_of_a_painted_group_of_type_turn_the_images_beside_the_type() {
        let list = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 30}))];
        let copies = || transform(json!({"moveH": 300, "copies": 1}));
        let shadow = fx("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 2}));
        for (what, effects) in [("plain copies", vec![copies()]), ("copies with a shadow", vec![shadow, copies()])] {
            let mut painted = group(json!({}), list(), fill(), vec![]);
            painted.appearance.effects = vec![];
            painted.appearance.items = vec![fill()];
            let mut text = typed(&[("HI", Paint::solid(Color::rgb(0.0, 0.0, 1.0)))], vec![]);
            text.id = NodeId(4);
            painted.children_mut().unwrap().push(Arc::new(text));
            let mut around = Node::group(NodeId(3), vec![Arc::new(painted)]);
            around.appearance.effects = effects;
            let art = drawn_container(None, &around).unwrap();
            let images: Vec<_> = carrying(&art, crate::RASTERIZE).into_iter().map(|p| (p.id, ids(p))).collect();
            let image = (NodeId(1), vec![crate::RASTERIZE, "distort.transform"]);
            assert_eq!(images, [image.clone(), image], "{what}");
        }
    }

    #[test]
    fn a_groups_closed_fill_keeps_its_members_images_placed_at_the_image_limit() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 10, "copies": 7}))];
        let mut g = group(json!({"moveH": 5, "copies": 7}), list, fill(), vec![]);
        let mut closed = fill();
        closed.effects_mut().push(fx(vectorcraft_doc::open_fills::CLOSED_PARTS, json!({})));
        g.appearance.items.push(closed);
        g.appearance.effects.push(fx("path.offsetPath", json!({"offset": 2})));

        let art = drawn_container(None, &g).unwrap();
        let placed = carrying(&art, crate::RASTERIZE).into_iter().filter(|p| ids(p).contains(&"distort.transform")).count();
        assert_eq!(placed, MAX_IMAGES);
    }

    #[test]
    fn a_group_copy_out_of_reach_keeps_its_members_images_placed_at_the_image_limit() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": 7}))];
        let step = crate::distort::MAX_MOVE;
        let mut g = group(json!({"moveH": step, "copies": 8}), list, fill(), vec![]);
        // Seven steps stay within reach, and the eighth takes the member past it.
        let x = crate::distort::MAX_REACH - 7.5 * step;
        Arc::make_mut(&mut g.children_mut().unwrap()[0]).transform(Affine::translate((x, 0.0)), false);

        let art = drawn_container(None, &g).unwrap();
        let placed = carrying(&art, crate::RASTERIZE).into_iter().filter(|p| ids(p).contains(&"distort.transform")).count();
        assert_eq!(placed, MAX_IMAGES);
    }

    /// Copies under a linked mask that stop short are taken back, and leave the image limit to the copies
    /// of the next effect.
    #[test]
    fn copies_taken_back_under_a_linked_mask_leave_room_for_later_copies() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 20}))];
        let step = crate::distort::MAX_MOVE;
        let mut g = group(json!({"moveH": step, "copies": 40}), list, fill(), vec![]);
        g.appearance.effects.push(transform(json!({"moveH": 5, "copies": 30})));
        let member = g.children_mut().unwrap().remove(0);
        let mut masked = Node::group(NodeId(3), vec![member]);
        let shade =
            Node::path(NodeId(4), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::basic(fill().paint().clone(), Paint::None, 0.0));
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shade, true)));
        // Of the 40 copies the last one is past reach, so none of them stay.
        masked.transform(Affine::translate((crate::distort::MAX_REACH - 39.5 * step, 0.0)), false);
        g.children_mut().unwrap().push(Arc::new(masked));

        let art = drawn_container(None, &g).unwrap();
        let placed = carrying(&art, crate::RASTERIZE).into_iter().filter(|p| ids(p).contains(&"distort.transform")).count();
        assert_eq!(placed, 31);
    }

    #[test]
    fn a_groups_outline_stroke_uses_the_stroke_beside_a_placed_fill() {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 20}))];
        let mut g = group(json!({"moveH": 0}), vec![], fill(), list);
        g.appearance.effects = vec![fx("path.outlineStroke", json!({}))];
        Arc::make_mut(&mut g.children_mut().unwrap()[0]).appearance.items.push(stroke());

        let art = drawn_container(None, &g).unwrap();
        let made = carrying(&art, crate::RASTERIZE);
        let [image] = made.as_slice() else { panic!("{} images", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
        assert!(matches!(image.appearance.items.as_slice(), [AppearanceItem::Fill(_)]));
        let bounds = placement_map(image).transform_rect_bbox(image.geometric_bounds().unwrap());
        assert!((bounds.x0 - 29.0).abs() < 0.01 && (bounds.x1 - 51.0).abs() < 0.01, "{bounds:?}");
    }

    #[test]
    fn a_group_stops_copying_placed_images_at_the_image_limit() {
        use crate::distort::COPIES_MADE;
        use std::cell::Cell;

        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 10, "copies": 7}))];
        let mut g = group(json!({"moveH": 5, "copies": 7}), list, fill(), vec![]);
        COPIES_MADE.set(0);
        let full = drawn_container(None, &g).unwrap();
        let at_limit = COPIES_MADE.with(Cell::get);
        assert_eq!(paths(&full).len(), MAX_IMAGES);

        g.appearance.effects[0].params["copies"] = json!(20);
        COPIES_MADE.set(0);
        let plain = crate::evaluate_container(None, &g).unwrap();
        let fallback = COPIES_MADE.with(Cell::get);
        COPIES_MADE.set(0);
        let art = drawn_container(None, &g).unwrap();
        assert_eq!(COPIES_MADE.with(Cell::get), at_limit + 1 + fallback);
        let path = leaf_geometry(reshaped_member(&art)).unwrap().0;
        let expected = leaf_geometry(reshaped_member(&plain)).unwrap().0;
        assert_eq!(path, expected);
    }

    /// Each copy that the Transform effect makes is an image, the original on top. Past
    /// [`MAX_IMAGES`] the copies stay one shape.
    #[test]
    fn copies_of_an_image_are_images_up_to_a_limit() {
        for (copies, images) in [(2, 3), (MAX_IMAGES - 1, MAX_IMAGES), (MAX_IMAGES, 0)] {
            let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 10, "copies": copies}))];
            let art = drawn_container(None, &group(json!({"moveH": 0}), list, fill(), vec![])).unwrap();
            let made = paths(&art);
            let turned: Vec<&Node> = made.into_iter().filter(|p| ids(p).contains(&"distort.transform")).collect();
            assert_eq!(turned.len(), images, "{copies} copies");
            if let Some(top) = turned.last() {
                assert_near(placed(top, (30.0, 18.0)), (30.0, 18.0), "the original");
            }
        }
    }

    /// The image that a Transform effect makes of a placed image keeps both pixel grids in a group: the path
    /// has the effects of both images, and the Transform effects take it to its place together.
    #[test]
    fn an_image_of_a_placed_image_keeps_the_place_of_both() {
        let shadow = fx("stylize.dropShadow", json!({"x": 0, "y": 0, "blur": 2}));
        let list = |copies: usize| {
            let turn = transform(json!({"rotate": 90, "copies": copies}));
            vec![fx(crate::RASTERIZE, json!({})), turn, shadow.clone(), fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 200}))]
        };
        for (what, own, on_item) in [("the object's", list(0), vec![]), ("its own", vec![], list(0))] {
            let g = group(json!({"moveH": 5}), own, fill(), on_item);
            let art = drawn_container(None, &g).unwrap();
            let made = paths(&art);
            let [image] = made.as_slice() else { panic!("{what}: {} paths", made.len()) };
            let want = [crate::RASTERIZE, "distort.transform", "stylize.dropShadow", crate::RASTERIZE, "distort.transform"];
            assert_eq!(ids(image), want, "{what}");
            assert_near(image.geometric_bounds().unwrap().origin(), (10.0, 10.0), what);
            // The right side of the path is its top once turned, and its top its left side, which the second
            // Transform effect takes twice as far from the center.
            assert_near(placed(image, (30.0, 18.0)), (25.0, 8.0), what);
            assert_near(placed(image, (20.0, 10.0)), (9.0, 18.0), what);
        }
        // An image that holds several places of another one is made of the reshaped path.
        let art = drawn_container(None, &group(json!({"moveH": 5}), list(1), fill(), vec![])).unwrap();
        assert_eq!(images_placed(&art), 0);
        assert!(!paths(&art).is_empty());
    }

    #[test]
    fn canceling_inner_transforms_decline_nested_image_placement() {
        for (second_move, can_place) in [(-20, false), (-10, true)] {
            let effects = vec![
                fx(crate::RASTERIZE, json!({})),
                transform(json!({"moveH": 20})),
                transform(json!({"moveH": second_move})),
                fx(crate::RASTERIZE, json!({})),
            ];
            let g = group(json!({"moveH": 5}), effects, fill(), vec![]);
            let stage = &g.children().unwrap()[0];
            assert!(crate::placed_image_group(stage).is_some());
            assert_eq!(image_art(None, stage, &|stage| path_art(None, stage)).is_some(), can_place, "{second_move}");
        }
    }

    /// Type with the effects `effects` whose runs are the letters `runs` with their fills.
    fn typed(runs: &[(&str, Paint)], effects: Vec<Effect>) -> Node {
        use vectorcraft_doc::{CharStyle, TextObject, TextRun};

        let style = |fill: &Paint| CharStyle { size: 40.0, fill: fill.clone(), stroke: Paint::None, ..Default::default() };
        let mut t = TextObject::point(craft_geom::Point::new(10.0, 60.0), "", CharStyle::default());
        t.runs = runs.iter().map(|(text, fill)| TextRun::new(*text, style(fill))).collect();
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        n.appearance.effects = effects;
        n
    }

    /// Type whose characters make one path keeps the place of its image, in a group in the group too: the
    /// path has the outline of the type, its fills and its Rasterize effect.
    #[test]
    fn type_with_one_look_keeps_the_place_of_its_image() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let list = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let one = typed(&[("HI", red)], list());
        let mut filled = one.clone();
        filled.appearance.items = vec![AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(Color::rgb(0.0, 0.0, 1.0))))];
        let cases = [("one run", one, 1), ("a fill of its own", filled, 2)];
        for (what, n, fills) in cases {
            let outlines = crate::outline_text(&n).unwrap();
            let b = outlines.geometric_bounds().unwrap();
            for nested in [false, true] {
                let member = if nested { Node::group(NodeId(3), vec![Arc::new(n.clone())]) } else { n.clone() };
                let mut g = Node::group(NodeId(2), vec![Arc::new(member)]);
                g.appearance.effects = vec![transform(json!({"moveH": 5}))];
                let art = drawn_container(None, &g).unwrap();
                // The outlines of two letters are one compound path.
                let made = carrying(&art, crate::RASTERIZE);
                let [image] = made.as_slice() else { panic!("{what}: {} images", made.len()) };
                assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"], "{what}");
                assert_eq!(image.appearance.items.iter().filter(|i| crate::draws(i)).count(), fills, "{what}");
                let made = image.geometric_bounds().unwrap();
                assert_near(made.origin(), (b.x0, b.y0), what);
                assert_near((made.x1, made.y1).into(), (b.x1, b.y1), what);
                let center = b.center();
                assert_near(placed(image, (center.x, center.y)), (center.x + 5.0, center.y), what);
                // Its right side is above the center once turned.
                assert_near(placed(image, (b.x1, center.y)), (center.x + 5.0, center.y - b.width() / 2.0), what);
            }
        }
    }

    /// The Transform effects of `n` after those of `source`, the object it was, as one map.
    fn moved_since(n: &Node, source: &Node) -> Affine {
        let (own, more) = n.appearance.effects.split_at(source.appearance.effects.len());
        assert_eq!(own, source.appearance.effects.as_slice(), "its own effects stay first");
        let mut after = Node::group(n.id, vec![]);
        after.appearance.effects = more.to_vec();
        placement_map(&after)
    }

    /// A placed image and a symbol instance over 10..30 × 10..26 pt, each with a Rasterize effect and then
    /// the Transform effect `own`, and the document they are in.
    fn image_and_instance(own: &Value) -> (Document, [Node; 2]) {
        let mut art = Node::path(NodeId(50), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 26.0)), Appearance::default());
        art.appearance.items = vec![fill()];
        let mut doc = Document::new(400.0, 400.0);
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: true, name: "s".into(), art: Arc::new(art) });
        let image = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 20,
            height: 16,
            xf: Affine::translate((10.0, 10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let instance = NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY };
        let members = [NodeKind::Image(Box::new(image)), instance].map(|kind| {
            let mut n = Node::new(NodeId(1), kind);
            n.appearance.effects = vec![fx(crate::RASTERIZE, json!({})), transform(own.clone())];
            n
        });
        (doc, members)
    }

    /// In groups with Transform effects only, a placed image and a symbol instance whose own Transform
    /// effect turns their Rasterize image stay what they are, with that image moved as the groups move
    /// it, and each copy that a group makes has its own. A shadow listed after the own Transform effect is on
    /// a group around the image.
    #[test]
    fn placed_images_and_instances_keep_the_place_of_their_image_in_a_moving_group() {
        let (doc, members) = image_and_instance(&json!({"rotate": 30}));
        let shadow = fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}));
        for (member, shadowed) in members.iter().flat_map(|member| [(member, false), (member, true)]) {
            for (own, nested, want) in [
                (json!({"moveH": 5}), false, vec![5.0]),
                (json!({"moveH": 5}), true, vec![7.0]),
                (json!({"moveH": 5, "copies": 2}), false, vec![10.0, 5.0, 0.0]),
            ] {
                let mut n = member.clone();
                n.appearance.effects.extend(shadowed.then(|| shadow.clone()));
                if nested {
                    n = Node::group(NodeId(3), vec![Arc::new(n)]);
                    n.appearance.effects = vec![transform(json!({"moveH": 2}))];
                }
                let mut g = Node::group(NodeId(2), vec![Arc::new(n)]);
                g.appearance.effects = vec![transform(own.clone())];
                let art = drawn_container(Some(&doc), &g).unwrap();
                let made = carrying(&art, crate::RASTERIZE);
                assert_eq!(made.len(), want.len(), "{own}, nested {nested}, shadow {shadowed}");
                let around = carrying(&art, "stylize.dropShadow");
                assert_eq!(around.len(), if shadowed { want.len() } else { 0 }, "{own}, nested {nested}");
                for group in around {
                    assert_eq!((ids(group), carrying(group, crate::RASTERIZE).len()), (vec!["stylize.dropShadow"], 1), "{own}, nested {nested}");
                }
                for (made, want) in made.iter().zip(want) {
                    assert_eq!(made.kind, member.kind, "{own}, nested {nested}");
                    assert_near(moved_since(made, member) * craft_geom::Point::ORIGIN, (want, 0.0), "the move of the groups");
                }
                assert_eq!(carrying(&art, PLACED).len(), 0, "{own}, nested {nested}: no place is left named");
            }
        }
    }

    /// Checks that `image` is a group of the art of [`image_and_instance`] that an Offset Path effect of 2 pt
    /// reshaped, in the coordinates of its image, with the effects that make the image and place it.
    fn assert_placed_art(image: &Node, what: &str) {
        assert!(matches!(image.kind, NodeKind::Group { .. }), "{what}");
        assert_eq!((image.id, ids(image)), (NodeId(1), vec![crate::RASTERIZE, "distort.transform"]), "{what}");
        assert!(image.extras().image_marks.as_ref().is_some_and(|marks| marks.placed_art), "{what}");
        assert!(crate::reshape::places_art_images(image), "{what}: the image is made of the group");
        let paths = paths(image);
        let [path] = paths.as_slice() else { panic!("{what}: {} paths", paths.len()) };
        let b = path.path_data().and_then(|path| path.bounds()).unwrap();
        let off = [b.x0 - 8.0, b.y0 - 8.0, b.x1 - 32.0, b.y1 - 28.0].into_iter().map(f64::abs).fold(0.0, f64::max);
        assert!(off < 0.01, "{what}: {b:?}");
    }

    /// Under a group effect that reshapes art, a placed image and a symbol instance whose own Transform
    /// effect turns their Rasterize image are drawn as their reshaped art in the coordinates of that image,
    /// which turns and then moves as the Transform effects of the groups move it. Each copy that a group
    /// makes has its own image. A shadow listed after the own Transform effect is on a group around it.
    #[test]
    fn placed_images_and_instances_under_other_effects_keep_the_place_of_their_image() {
        let (doc, members) = image_and_instance(&json!({"rotate": 30}));
        let shadow = fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}));
        let offset = || fx("path.offsetPath", json!({"offset": 2}));
        // Where the turn about the center (20, 18) takes the middle of the right side (30, 18).
        let turned = craft_geom::Point::new(20.0 + 75f64.sqrt(), 13.0);
        for (member, shadowed) in members.iter().flat_map(|member| [(member, false), (member, true)]) {
            for (effects, nested, want) in [
                (vec![offset()], false, vec![0.0]),
                (vec![offset()], true, vec![2.0]),
                (vec![offset(), transform(json!({"moveH": 5}))], false, vec![5.0]),
                (vec![transform(json!({"moveH": 5})), offset()], false, vec![5.0]),
                (vec![offset(), transform(json!({"moveH": 5, "copies": 2}))], false, vec![10.0, 5.0, 0.0]),
            ] {
                let mut n = member.clone();
                n.appearance.effects.extend(shadowed.then(|| shadow.clone()));
                if nested {
                    n = Node::group(NodeId(3), vec![Arc::new(n)]);
                    n.appearance.effects = vec![transform(json!({"moveH": 2}))];
                }
                let mut g = Node::group(NodeId(2), vec![Arc::new(n)]);
                let what = format!("{:?}, nested {nested}, shadow {shadowed}", effects.iter().map(|e| (&e.id, &e.params)).collect::<Vec<_>>());
                g.appearance.effects = effects;
                let art = drawn_container(Some(&doc), &g).unwrap();
                let made = carrying(&art, crate::RASTERIZE);
                assert_eq!(made.len(), want.len(), "{what}");
                let around = carrying(&art, "stylize.dropShadow");
                assert_eq!(around.len(), if shadowed { want.len() } else { 0 }, "{what}");
                for group in around {
                    assert_eq!((ids(group), carrying(group, crate::RASTERIZE).len()), (vec!["stylize.dropShadow"], 1), "{what}");
                }
                for (image, by) in made.into_iter().zip(want) {
                    assert_placed_art(image, &what);
                    let mut images = 0;
                    image.walk(&mut |c| images += usize::from(matches!(c.kind, NodeKind::Image(_))));
                    assert_eq!(images, usize::from(matches!(member.kind, NodeKind::Image(_))), "{what}");
                    let at = placed(image, (20.0, 18.0));
                    assert!(at.distance((20.0 + by, 18.0).into()) < 1e-6, "{what}: the center is at {at:?}");
                    let at = placed(image, (30.0, 18.0));
                    assert!(at.distance((turned.x + by, turned.y).into()) < 1e-6, "{what}: the side is at {at:?}");
                }
                assert_eq!(carrying(&art, PLACED).len(), 0, "{what}: no place is left named");
            }
        }
    }

    /// Offset Path of a group takes the outline of a live rounded rectangle in a symbol as the Transform
    /// effect that stretches its image does: with the corners stretched.
    #[test]
    fn offset_path_reshapes_the_stretched_outline_of_a_symbols_image() {
        use craft_geom::{FillRule, Shape};

        let live = LiveShape::Rectangle {
            w: 20.0,
            h: 16.0,
            radii: [4.0; 4],
            kinds: Default::default(),
            radii_relative: false,
            xf: Affine::translate((10.0, 10.0)),
        };
        let mut outline = live.to_path();
        let mut symbol = Node::path(NodeId(50), outline.clone(), Appearance::default());
        let NodeKind::Path { live: shape, .. } = &mut symbol.kind else { panic!("a path") };
        *shape = Some(Box::new(live));
        symbol.appearance.items = vec![fill()];

        let (mut doc, [_, instance]) = image_and_instance(&json!({"scaleH": 200}));
        doc.symbols[0].art = Arc::new(symbol);
        let mut g = Node::group(NodeId(2), vec![Arc::new(instance)]);
        g.appearance.effects = vec![fx("path.offsetPath", json!({"offset": 2, "joins": "miter"}))];

        let art = drawn_container(Some(&doc), &g).unwrap();
        let images = carrying(&art, crate::RASTERIZE);
        let [image] = images.as_slice() else { panic!("{} images", images.len()) };
        assert!(image.extras().image_marks.as_ref().is_some_and(|marks| marks.placed_art));
        assert_near(placed(image, (30.0, 18.0)), (40.0, 18.0), "stretched right edge");
        let paths = paths(image);
        let [path] = paths.as_slice() else { panic!("{} paths", paths.len()) };
        let actual = path.path_data().unwrap().to_bezpath().area().abs();

        // The reference outline takes the offset in page coordinates and returns to the image grid.
        let stretch = Affine::translate((-20.0, 0.0)) * Affine::scale_non_uniform(2.0, 1.0);
        outline.transform(stretch);
        let mut expected = crate::offset_filled(&outline, FillRule::NonZero, 2.0, craft_pathops::Join::Miter, 4.0).unwrap();
        expected.transform(stretch.inverse());
        let expected = expected.to_bezpath().area().abs();
        assert!((actual - expected).abs() < 0.05, "image outline area {actual}, expected {expected}");
    }

    /// Each copy that the own Transform effect of a placed image or a symbol instance makes keeps its pixel
    /// grid under a group effect that reshapes art.
    #[test]
    fn the_copies_of_placed_images_and_instances_keep_their_grids_under_other_effects() {
        let (doc, members) = image_and_instance(&json!({"rotate": 30, "copies": 2}));
        for member in &members {
            let mut g = Node::group(NodeId(2), vec![Arc::new(member.clone())]);
            g.appearance.effects = vec![fx("path.offsetPath", json!({"offset": 2})), transform(json!({"moveH": 100, "copies": 1}))];
            let art = drawn_container(Some(&doc), &g).unwrap();
            let made = carrying(&art, crate::RASTERIZE);
            let mut grids = vec![];
            for image in made {
                assert_placed_art(image, "a copy");
                let [a, b, ..] = placement_map(image).as_coeffs();
                let at = placed(image, (20.0, 18.0));
                grids.push((b.atan2(a).to_degrees().abs().round() as i32, at.x.round() as i32, at.y.round() as i32));
            }
            // The whole object is copied, the last copy lowest.
            assert_eq!(grids, [(60, 120, 18), (30, 120, 18), (0, 120, 18), (60, 20, 18), (30, 20, 18), (0, 20, 18)]);
        }
    }

    /// A Transform effect of the group that leaves strokes as they are still scales the image that the
    /// strokes in a symbol's art are in, as it scales that of a path. The stroke is on a path of the symbol
    /// or on a group.
    #[test]
    fn a_groups_transform_scales_the_image_with_the_strokes_in_it() {
        for on_group in [false, true] {
            let (mut doc, [_, instance]) = image_and_instance(&json!({"rotate": 30}));
            let mut art = (*doc.symbols[0].art).clone();
            if on_group {
                art.appearance.items.clear();
                art = Node::group(NodeId(60), vec![Arc::new(art)]);
            }
            art.appearance.items = vec![stroke()];
            doc.symbols[0].art = Arc::new(art);
            let mut g = Node::group(NodeId(2), vec![Arc::new(instance)]);
            let scale = transform(json!({"scaleH": 200, "scaleV": 200, "strokes": false}));
            g.appearance.effects = vec![fx("path.offsetPath", json!({"offset": 2})), scale];
            let art = drawn_container(Some(&doc), &g).unwrap();
            let made = carrying(&art, crate::RASTERIZE);
            let [image] = made.as_slice() else { panic!("on a group {on_group}: {} images", made.len()) };
            if !on_group {
                assert_placed_art(image, "scaled");
            }
            assert!((placement_map(image).determinant() - 4.0).abs() < 1e-9, "on a group {on_group}");
            let mut widths = vec![];
            image.walk(&mut |c| {
                widths.extend(c.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.width) } else { None }));
            });
            assert_eq!(widths, [2.0], "on a group {on_group}");
        }
    }

    /// The copies of the reshaped art of an instance are made only where the limit on the work around them
    /// has room for all of them, and none are made without room to measure the art.
    #[test]
    fn the_places_of_reshaped_art_are_made_within_the_limits_on_them() {
        let (doc, [_, instance]) = image_and_instance(&json!({"moveH": 30, "copies": 4}));
        let drawn = Node::group(NodeId(1), vec![doc.symbols[0].art.clone()]);
        let nodes = drawn.count_with_masks();
        let places = |work: usize, room: bool| {
            let made = std::cell::Cell::new(0);
            let mut left = work;
            let member = MemberArt { room: &|_| room, art: &|_| Some(drawn.clone()), takes: &|copies| made.replace(copies) == 0 };
            let build = || {
                let art = placing_images(|| {
                    let _reshaping = ReshapedInstances::enter(&[fx("path.offsetPath", json!({"offset": 2}))]);
                    reshaped_images_art(Some(&doc), &instance, &member)
                });
                (art.map(|art| art.children().map_or(0, Vec::len)), 0)
            };
            let images = vectorcraft_doc::live::with_inner_placement_work(&mut left, build).and_then(|(images, _)| images);
            (images, made.get(), work - left)
        };
        let copies = 4 * nodes;
        assert_eq!(places(copies, true), (Some(5), copies as u64, copies));
        assert_eq!(places(copies - 1, true), (None, 0, 0), "one object too few");
        assert_eq!(places(copies, false), (None, 0, 0), "no room to measure the art");
    }

    /// A retained placement reports a Transform copy that extends beyond the coordinate limit.
    #[test]
    fn reshaped_places_report_a_copy_past_the_coordinate_limit() {
        let (doc, [_, instance]) = image_and_instance(&json!({"scaleH": 100_000, "scaleV": 100_000, "copies": 3}));
        let drawn = Node::group(instance.id, vec![doc.symbols[0].art.clone()]);
        let member = MemberArt { room: &|_| true, art: &|_| Some(drawn.clone()), takes: &|_| true };
        let _places = Places::enter(Some(Placement::default()));
        let _reshaping = ReshapedInstances::enter(&[fx("path.offsetPath", json!({"offset": 2}))]);
        let whole = crate::try_whole_effects(|| {
            let art = reshaped_images_art(Some(&doc), &instance, &member).unwrap();
            assert_eq!(art.children().unwrap().len(), 3);
        });
        assert_eq!(whole, Err(crate::IncompleteEffect));
    }

    /// Where the limit on the work takes the reshaped art of a placed image and not the group that names its
    /// place, the image is drawn as that art, and the attempt with places takes nothing from the limit.
    #[test]
    fn a_reshaped_member_is_drawn_when_its_places_do_not_fit() {
        use vectorcraft_doc::live::with_inner_placement_work;

        let (doc, [image, _]) = image_and_instance(&json!({"rotate": 30}));
        let mut group = Node::group(NodeId(2), vec![Arc::new(image)]);
        group.appearance.effects = vec![fx("path.offsetPath", json!({"offset": 2}))];
        let draw = |work: usize, keep_places: bool| {
            let mut left = work;
            let art = with_inner_placement_work(&mut left, || {
                let _places = Places::enter(keep_places.then(Placement::default));
                let _reshaping = ReshapedInstances::enter(&group.appearance.effects);
                let mut art = group.clone();
                crate::group::members_as_drawn(Some(&doc), &mut art);
                (art, 0)
            });
            (art.map(|(art, _)| art), work - left)
        };

        let (plain, work) = draw(64, false);
        let plain = plain.unwrap();
        assert!(!paths(&plain).is_empty(), "the ordinary art draws the image");
        let (placed, with_places) = draw(64, true);
        assert!(holds_named(&placed.unwrap()));
        assert!(with_places > work);
        assert_eq!(draw(work, true), (Some(plain), work));
    }

    /// Past the limit on the images of one object, and under an effect that reshapes art when that art has a
    /// raster effect or an opacity mask in it, a group draws a placed image and a symbol instance without
    /// their places.
    #[test]
    fn placed_images_and_instances_that_cannot_keep_their_places_are_drawn_without_them() {
        let offset = || fx("path.offsetPath", json!({"offset": 2}));
        let move_on = || transform(json!({"moveH": 5}));
        let many = json!({"moveH": 1, "copies": MAX_IMAGES});
        let check = |doc: &Document, member: &Node, effect: Effect, what: &str| {
            let mut g = Node::group(NodeId(2), vec![Arc::new(member.clone())]);
            g.appearance.effects = vec![effect];
            let art = drawn_container(Some(doc), &g).unwrap();
            assert_ne!(carrying(&art, crate::RASTERIZE).len(), 0, "{what}: the image is drawn");
            assert_eq!(Some(art), crate::evaluate_container(Some(doc), &g), "{what}");
        };
        let (doc, members) = image_and_instance(&many);
        for member in &members {
            check(&doc, member, move_on(), "too many copies, moved");
            check(&doc, member, offset(), "too many copies, offset");
        }
        for masked in [false, true] {
            let (mut doc, [_, instance]) = image_and_instance(&json!({"rotate": 30}));
            let art = Arc::make_mut(&mut doc.symbols[0].art);
            if masked {
                let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
                let shape = Node::path(NodeId(51), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), white);
                art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(shape, true)));
            } else {
                art.appearance.effects = vec![fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}))];
            }
            check(&doc, &instance, offset(), if masked { "a mask in the art" } else { "a shadow in the art" });
        }
    }

    /// Type whose outlines do not make one path stays type in a group with Transform effects only, with its
    /// image moved as the group moves it. Under another effect its image is of its reshaped outlines, in the
    /// same place. Past the image limit it rasterizes those outlines where they are. A path beside it keeps
    /// the place of its image.
    #[test]
    fn type_with_several_looks_keeps_the_place_of_its_image_in_a_moving_group() {
        let [red, blue] = [(1.0, 0.0), (0.0, 1.0)].map(|(r, b)| Paint::solid(Color::rgb(r, 0.0, b)));
        let list = |copies: usize| vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90, "copies": copies}))];
        // The stroke of stretched type is a filled path with an outline of its own.
        let mut stretched = typed(&[("H", red.clone())], list(0));
        let NodeKind::Text(text) = &mut stretched.kind else { panic!("type") };
        text.xf = Affine::scale_non_uniform(2.0, 1.0);
        text.runs[0].style.stroke = blue.clone();
        text.runs[0].style.stroke_width = 2.0;
        let shadowed = list(0).into_iter().chain([fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}))]).collect();
        let cases = [
            ("a stroke of stretched type", stretched),
            ("a shadow after the Transform effect", typed(&[("H", red.clone()), ("I", blue.clone())], shadowed)),
            ("two fills", typed(&[("H", red.clone()), ("I", blue)], list(0))),
            ("two runs with one fill", typed(&[("H", red.clone()), ("I", red.clone())], list(0))),
            ("an unpainted letter between two", typed(&[("H", red.clone()), ("I", Paint::None), ("H", red.clone())], list(0))),
            ("too many copies", typed(&[("H", red)], list(MAX_IMAGES))),
        ];
        for (what, n) in cases {
            for moves in [true, false] {
                let mut g = group(json!({"moveH": 5}), list(0), fill(), vec![]);
                Arc::make_mut(&mut g.children_mut().unwrap()[0]).id = NodeId(4);
                g.children_mut().unwrap().push(Arc::new(n.clone()));
                if !moves {
                    g.appearance.effects.push(fx("path.offsetPath", json!({"offset": 1})));
                }
                let art = drawn_container(None, &g).unwrap();
                let images = carrying(&art, crate::RASTERIZE);
                let [path, letters] = images.as_slice() else { panic!("{what}: {} images", images.len()) };
                assert_eq!((path.id, ids(path)), (NodeId(4), vec![crate::RASTERIZE, "distort.transform"]), "{what}");
                assert_eq!(letters.id, NodeId(1), "{what}");
                // The raster effects after the Transform effect: around the image, or with it in one list.
                let after = ids(&n).split_off(2);
                assert_eq!(carrying(&art, "stylize.dropShadow").len(), after.len(), "{what}: moves {moves}");
                if moves && what != "too many copies" {
                    let mut placing = n.clone();
                    placing.appearance.effects.truncate(2);
                    assert_eq!(letters.kind, n.kind, "{what}");
                    assert_near(moved_since(letters, &placing) * craft_geom::Point::ORIGIN, (5.0, 0.0), what);
                } else if what != "too many copies" {
                    assert_eq!(ids(letters), [crate::RASTERIZE, "distort.transform"], "{what}");
                    assert!(letters.extras().image_marks.as_ref().is_some_and(|marks| marks.placed_art), "{what}");
                    // The letters stand upright in the image, 1 pt larger, and the image is a quarter turn
                    // about their center, moved.
                    let was = crate::outline_text(&n).unwrap().geometric_bounds().unwrap();
                    let b = letters.geometric_bounds().unwrap();
                    let off = [b.x0 - was.x0 + 1.0, b.y0 - was.y0 + 1.0, b.x1 - was.x1 - 1.0, b.y1 - was.y1 - 1.0];
                    let most = off.into_iter().map(f64::abs).fold(0.0, f64::max);
                    assert!(most < 0.05, "{what}: {b:?}, not {was:?} with 1 pt around it");
                    let [a, b, c, d, ..] = placement_map(letters).as_coeffs();
                    assert!(a.abs() + (b + 1.0).abs() + (c - 1.0).abs() + d.abs() < 1e-9, "{what}: a quarter turn");
                } else {
                    assert!(matches!(letters.kind, NodeKind::Group { .. }), "{what}: moves {moves}");
                    assert_eq!(ids(letters), [vec![crate::RASTERIZE], after].concat(), "{what}: moves {moves}");
                }
            }
        }
    }

    /// Each copy that a group with a fill of its own makes of type has the shadow that the type lists after
    /// the Transform effect of its image, around an image of its own.
    #[test]
    fn copies_of_type_have_the_shadow_around_their_image() {
        let [red, blue] = [(1.0, 0.0), (0.0, 1.0)].map(|(r, b)| Paint::solid(Color::rgb(r, 0.0, b)));
        let shadow = fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}));
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90})), shadow];
        let mut g = Node::group(NodeId(2), vec![Arc::new(typed(&[("H", red), ("I", blue)], list))]);
        g.appearance.items = vec![fill()];
        g.appearance.effects = vec![transform(json!({"moveH": 5, "copies": 1}))];
        let art = drawn_container(None, &g).unwrap();
        let around = carrying(&art, "stylize.dropShadow");
        assert_eq!(around.len(), 2);
        for group in around {
            let made = carrying(group, crate::RASTERIZE);
            let [image] = made.as_slice() else { panic!("{} images", made.len()) };
            assert!(matches!(image.kind, NodeKind::Text(_)));
        }
    }

    #[test]
    fn type_pieces_with_a_drawn_stroke_do_not_merge() {
        let mut run = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
        run.appearance.items = vec![fill()];
        let object_fill = Arc::new(run.clone());
        run.appearance.items.push(stroke());
        let run = Arc::new(run);
        let art = Node::group(NodeId(2), vec![run.clone()]);
        assert_eq!(type_path(&art).unwrap().appearance.items, run.appearance.items);
        for pieces in [vec![run.clone(), object_fill.clone()], vec![object_fill, run]] {
            assert!(type_path(&Node::group(NodeId(2), pieces)).is_none());
        }
    }

    #[test]
    fn type_with_a_separate_stroke_boundary_declines_image_placement() {
        use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

        let family = "Member Image Stroke Boundary";
        let mut glyph = shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 600.0));
        glyph.subpaths.extend(shapes::rectangle(Rect::new(200.0, 200.0, 600.0, 500.0)).subpaths);
        let info = FileFontInfo {
            family: family.into(),
            style: "Regular".into(),
            postscript: "MemberImageStrokeBoundary-Regular".into(),
            ascent: 800.0,
            descent: -200.0,
            ..Default::default()
        };
        let font = build_file_font(&info, &[FileGlyph { ch: 'H', outline: glyph.to_bezpath(), advance: 700.0 }]).unwrap();
        assert!(FontDb::global().add_font(font) > 0);

        let mut stage = typed(&[("H", Paint::solid(Color::BLACK))], vec![]);
        let NodeKind::Text(text) = &mut stage.kind else { panic!("type") };
        text.runs[0].style.font_family = family.into();
        assert!(path_art(None, &stage).is_some());

        // The object's stroke is all that is drawn, so a letter without overlapping contours places its image.
        let mut plain = typed(&[("H", Paint::None)], vec![]);
        plain.appearance.items.push(stroke());
        assert!(path_art(None, &plain).is_some());
        let mut object_stroke = plain;
        let NodeKind::Text(text) = &mut object_stroke.kind else { panic!("type") };
        text.runs[0].style.font_family = family.into();
        assert!(path_art(None, &object_stroke).is_none());

        let NodeKind::Text(text) = &mut stage.kind else { panic!("type") };
        text.runs[0].style.stroke = Paint::solid(Color::BLACK);
        text.runs[0].style.stroke_width = 2.0;
        assert!(path_art(None, &stage).is_none());
    }

    /// The images under `n` that a Transform effect places.
    fn images_placed(n: &Node) -> usize {
        carrying(n, crate::RASTERIZE).into_iter().filter(|p| ids(p).contains(&"distort.transform")).count()
    }

    /// [`group`] around a path with two strokes, each with a Rasterize effect and a Transform effect that
    /// makes `copies` copies.
    fn two_strokes(copies: usize) -> Node {
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 1, "copies": copies}))];
        let mut g = group(json!({"moveH": 5}), vec![], stroke(), list);
        let items = &mut Arc::make_mut(&mut g.children_mut().unwrap()[0]).appearance.items;
        items.push(items[0].clone());
        g
    }

    /// A click takes a member of a clip group where its image is drawn, with the Transform effect that moves
    /// the member and the clip on the clip group or on a group around it.
    #[test]
    fn a_click_takes_the_placed_image_of_a_clipped_member() {
        use craft_geom::Point;
        use vectorcraft_doc::hit::{hit_test, set_drawn_art};

        set_drawn_art(crate::preview::drawn_art);
        let effects = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 100}))];
        for nested in [false, true] {
            let mut g = group(json!({"moveH": 5}), effects(), fill(), vec![]);
            g.id = NodeId(102);
            let mut mask = Node::path(NodeId(103), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 40.0)), Appearance::default());
            if let NodeKind::Path { clipping, .. } = &mut mask.kind {
                *clipping = true;
            }
            let NodeKind::Group { children, clip } = &mut g.kind else { panic!("a group") };
            Arc::make_mut(&mut children[0]).id = NodeId(101);
            children.insert(0, Arc::new(mask));
            *clip = true;
            if nested {
                let moves = std::mem::take(&mut g.appearance.effects);
                g = Node::group(NodeId(104), vec![Arc::new(g)]);
                g.appearance.effects = moves;
            }
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, g).unwrap();
            d.fix_next_id();
            let taken = |x: f64| hit_test(&d, Point::new(x, 18.0), Default::default()).map(|h| h.leaf);
            // The member is drawn over 115..135 pt.
            assert_eq!(taken(125.0), Some(NodeId(101)), "nested {nested}: on the image");
            assert_ne!(taken(20.0), Some(NodeId(101)), "nested {nested}: where the path is stored");
        }
    }

    /// A click takes the stroke of a member as wide as it is in the member's smaller image, in a clip
    /// group as outside one, with the Transform effect that moves the member on that group or on a group
    /// around it.
    #[test]
    fn a_click_takes_the_stroke_of_a_clipped_member_as_wide_as_in_its_image() {
        use craft_geom::Point;
        use vectorcraft_doc::hit::{hit_test, set_drawn_art};

        set_drawn_art(crate::preview::drawn_art);
        let effects = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 25, "scaleV": 25}))];
        for (clipped, nested) in [(false, false), (true, false), (true, true)] {
            let mut wide = stroke();
            let AppearanceItem::Stroke(line) = &mut wide else { panic!("a stroke") };
            line.width = 40.0;
            let mut g = group(json!({"moveH": 5}), effects(), wide, vec![]);
            g.id = NodeId(102);
            let NodeKind::Group { children, clip } = &mut g.kind else { panic!("a group") };
            Arc::make_mut(&mut children[0]).id = NodeId(101);
            if clipped {
                let mut mask = Node::path(NodeId(103), shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 40.0)), Appearance::default());
                mask.set_clipping_path(true);
                children.insert(0, Arc::new(mask));
                *clip = true;
            }
            if nested {
                let moves = std::mem::take(&mut g.appearance.effects);
                g = Node::group(NodeId(104), vec![Arc::new(g)]);
                g.appearance.effects = moves;
            }
            let mut d = Document::new(400.0, 400.0);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, g).unwrap();
            d.fix_next_id();
            let taken = |x: f64| hit_test(&d, Point::new(x, 18.0), Default::default()).map(|h| h.leaf);
            // The image of the path is drawn over 22.5..27.5 pt, and its stroke reaches 5 pt past it.
            let what = format!("clipped {clipped}, nested {nested}");
            assert_eq!(taken(30.0), Some(NodeId(101)), "{what}: on the stroke in the image");
            assert_ne!(taken(40.0), Some(NodeId(101)), "{what}: as far as the stroke reaches without the image");
        }
    }

    /// The images of all the strokes of a member count toward one limit, and the places of a stroke past
    /// it are not made.
    #[test]
    fn the_strokes_of_a_member_share_the_image_limit_before_their_places_are_made() {
        use crate::raster::COPY_MAPS_MADE;

        // The copies that each stroke asks for, the images placed, and the places made for copies: past the
        // limit those of the first stroke when it alone is within it.
        for (copies, images, made) in [(31, 64, 62), (32, 0, 32), (63, 0, 63), (64, 0, 0), (900, 0, 0)] {
            let g = two_strokes(copies);
            COPY_MAPS_MADE.set(0);
            let art = drawn_container(None, &g).unwrap();
            assert_eq!(COPY_MAPS_MADE.get(), made, "{copies} copies");
            assert_eq!(images_placed(&art), images, "{copies} copies");
            if images == 0 {
                assert_eq!(Some(art), crate::evaluate_container(None, &g), "{copies} copies");
            }
        }
    }

    /// The images of all the strokes of a member count toward one geometry budget.
    #[test]
    fn the_strokes_of_a_member_share_one_geometry_budget() {
        let most = Budget::EFFECTS.shared_by(8).anchors;
        for (anchors, images) in [(most, 8), (most + 1, 0)] {
            let mut g = two_strokes(3);
            *Arc::make_mut(&mut g.children_mut().unwrap()[0]).path_data_mut().unwrap() = outline_of(anchors);
            let art = drawn_container(None, &g).unwrap();
            assert_eq!(images_placed(&art), images, "{anchors} anchors");
        }
    }

    /// The rectangle of [`group`] with `anchors` anchors, most of them on its left side.
    fn outline_of(anchors: usize) -> craft_geom::PathData {
        use craft_geom::{PathData, Point, SubPath};

        let side = (0..(anchors - 2)).map(|i| Point::new(10.0, 10.0 + 16.0 * i as f64 / (anchors - 3) as f64));
        let points: Vec<_> = side.chain([Point::new(30.0, 26.0), Point::new(30.0, 10.0)]).collect();
        PathData::single(SubPath::polyline(&points, true))
    }

    #[test]
    fn a_member_past_its_shared_geometry_budget_rasterizes_the_reshaped_path() {
        let anchors = Budget::EFFECTS.shared_by(MAX_IMAGES).anchors + 1;
        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 25, "copies": MAX_IMAGES - 1}))];
        let mut g = group(json!({"moveH": 5}), list, fill(), vec![]);
        let member = Arc::make_mut(&mut g.children_mut().unwrap()[0]);
        *member.path_data_mut().unwrap() = outline_of(anchors);

        let art = drawn_container(None, &g).unwrap();
        let path = reshaped_member(&art);
        assert_eq!(leaf_geometry(path).unwrap().0.subpaths.len(), Budget::EFFECTS.anchors / anchors);
        drop(art);

        Arc::make_mut(&mut g.children_mut().unwrap()[0]).appearance.effects[1].params["copies"] = json!(0);
        let art = drawn_container(None, &g).unwrap();
        let made = paths(&art);
        let [image] = made.as_slice() else { panic!("{} paths", made.len()) };
        assert_eq!(ids(image), [crate::RASTERIZE, "distort.transform"]);
        assert_eq!(image.path_data().unwrap().anchor_count(), anchors);
    }

    #[test]
    fn a_members_fills_share_its_placed_image_geometry_budget() {
        let images_per_fill = 30;
        let anchors = Budget::EFFECTS.shared_by(2 * images_per_fill).anchors + 1;
        let mut item = fill();
        *item.effects_mut() = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 25, "copies": images_per_fill - 1}))];
        let mut member = Node::path(NodeId(1), outline_of(anchors), Appearance::default());
        member.appearance.items = vec![item.clone(), item];

        let _places = Places::enter(Some(Placement::default()));
        ENTRIES_ADDED.set(0);
        assert!(placed_images_art(None, &member).is_none(), "the two fills together exceed the geometry budget");
        assert_eq!(ENTRIES_ADDED.get(), images_per_fill, "only the first fill fits");
    }

    /// The images of a member cost what their paths do in their places: the curves of two fills, each scaled
    /// 40 times, are drawn with more lines than the budget has, and those of one fill are not.
    #[test]
    fn a_members_scaled_images_cost_what_they_do_in_their_places() {
        use craft_geom::{Anchor, PathData, Point, SubPath};

        // Around the origin, so that the scale moves nothing.
        let curves = 50_000;
        let anchors = (0..=curves).map(|i| {
            let x = f64::from(2 * i - curves);
            Anchor::with_handles(Point::new(x, 0.0), Point::new(x - 0.5, -20.0), Point::new(x + 0.5, 20.0))
        });
        let path = PathData::single(SubPath::new(anchors.collect(), true));
        let mut scaled = Node::path(NodeId(2), path.clone(), Appearance::default());
        scaled.transform(Affine::scale(40.0), true);
        let (stored, placed) = (Budget::of(&path), art_cost(&scaled));
        let (most, both) = (Budget::EFFECTS, placed.plus(placed));
        assert!(most.fits(placed) && !most.fits(both), "{placed:?}");
        assert!(most.minus(placed).fits(stored) && most.minus(stored).fits(placed), "{stored:?}");

        let mut item = fill();
        *item.effects_mut() = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"scaleH": 4000, "scaleV": 4000}))];
        for fills in [1, 2] {
            let mut member = Node::path(NodeId(1), path.clone(), Appearance::default());
            member.appearance.items = vec![item.clone(); fills];
            let _places = Places::enter(Some(Placement::default()));
            ENTRIES_ADDED.set(0);
            assert_eq!(placed_images_art(None, &member).is_some(), fills == 1, "{fills} fills");
            assert_eq!(ENTRIES_ADDED.get(), 1, "{fills} fills: the images placed");
        }
    }

    /// One image in one place counts toward the geometry budget as more images do.
    #[test]
    fn a_single_image_keeps_to_the_geometry_budget() {
        let most = Budget::EFFECTS;
        let past = Budget { anchors: most.anchors + 1, ..most };
        for (cost, share, images) in [(most, Some(most), MAX_IMAGES - 1), (past, None, MAX_IMAGES)] {
            let mut left = Room { images: MAX_IMAGES, geometry: Budget::EFFECTS };
            assert_eq!(left.take(1, cost), share, "{cost:?}");
            assert_eq!(left.images, images, "{cost:?}");
        }
    }

    #[test]
    fn a_member_past_the_image_limit_keeps_all_copies_with_room_for_its_fallback() {
        use vectorcraft_doc::live::with_inner_placement_work;

        let list = vec![fx(crate::RASTERIZE, json!({})), transform(json!({"moveH": 25, "copies": MAX_IMAGES}))];
        let g = group(json!({"moveH": 5}), list, fill(), vec![]);
        let within = |mut room: usize, draw: fn(Option<&Document>, &Node) -> Option<Node>| {
            with_inner_placement_work(&mut room, || (draw(None, &g), 0)).and_then(|(art, _)| art)
        };
        // The least room that takes the reshaped member with all its copies.
        let (room, plain) = (1..4096).find_map(|room| Some((room, within(room, crate::evaluate_container)?))).unwrap();
        assert_eq!(leaf_geometry(reshaped_member(&plain)).unwrap().0.subpaths.len(), MAX_IMAGES + 1);
        assert_eq!(within(room, drawn_container), Some(plain));
    }

    /// Type whose art does not fit in a placement limit with the place of its image is drawn without that
    /// place where the limit has room for it.
    #[test]
    fn type_past_the_placement_limit_leaves_its_room_to_the_art_without_places() {
        use vectorcraft_doc::live::with_inner_placement_work;

        let [red, blue] = [(1.0, 0.0), (0.0, 1.0)].map(|(r, b)| Paint::solid(Color::rgb(r, 0.0, b)));
        let list = || vec![fx(crate::RASTERIZE, json!({})), transform(json!({"rotate": 90}))];
        let shadowed = list().into_iter().chain([fx("stylize.dropShadow", json!({"x": 3, "y": 1, "blur": 2}))]).collect();
        for (what, effects) in [("an image", list()), ("a shadow after the Transform effect", shadowed)] {
            let mut g = Node::group(NodeId(2), vec![Arc::new(typed(&[("H", red.clone()), ("I", blue.clone())], effects))]);
            g.appearance.effects = vec![transform(json!({"moveH": 5}))];
            let within = |mut room: usize, draw: fn(Option<&Document>, &Node) -> Option<Node>| {
                with_inner_placement_work(&mut room, || (draw(None, &g), 0)).and_then(|(art, _)| art)
            };
            let placed = |room: &usize| within(*room, drawn_container).is_some_and(|art| !carrying(&art, "distort.transform").is_empty());
            let (least, plain) = (1..4096).find_map(|room| Some((room, within(room, crate::evaluate_container)?))).unwrap();
            let most = (least..4096).find(placed).unwrap();
            assert!(least < most, "{what}: the art with a place needs more room than {least} objects");
            for room in least..most {
                assert_eq!(within(room, drawn_container).as_ref(), Some(&plain), "{what}: room for {room} objects");
            }
        }
    }
}
