//! The images that Transform effects place of the paths in a group or layer with geometry effects.
//!
//! The geometry effects of a group reshape the paths that its members draw, with the members' own
//! geometry effects applied. A Rasterize effect listed before a Transform effect makes its image of the
//! path before that Transform effect, on a pixel grid that the Transform effect turns and scales with it
//! ([`crate::rasterize_stage`]). [`drawn_container`] keeps that map with each such path while the
//! group's effects run, and then gives the path back in the coordinates of its image, with the map as
//! Transform effects after the Rasterize effect. If those places cannot be applied, it evaluates
//! the container again without places.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use serde_json::json;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::live::undoing_failed_work;
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeId, NodeKind};

use crate::GeomContext;
use crate::distort::TransformOptions;
use crate::geometry::Budget;
use crate::reshape::{
    applied_own_effects, art_cost, has_own_effects_art, has_transform_art, image_alone, keep_outlined_stroke, leaf_geometry, only_path,
    places_no_image, places_own_image, reshape_path_alone,
};

/// The hidden effect that holds a path's image map and the index of its image in [`Placement`]. No pass
/// draws it or takes it for an effect it knows.
const PLACED: &str = "image.placed";

/// The most images that one object places this way, including copies made by groups around it. If the
/// evaluated art exceeds this limit for any object, the container is evaluated again without places.
const MAX_IMAGES: usize = 64;

/// The map and appearance of a placed path's image.
struct Place {
    /// The map from the coordinates of the image to those of the group.
    map: Affine,
    look: Rc<Look>,
}

/// The raster effects and the fills and strokes of a path in the coordinates of its image.
struct Look {
    effects: Vec<Effect>,
    items: Vec<AppearanceItem>,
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
/// made of, with Transform effects after its raster effects that take it to its place. Text, images, live
/// objects, the pieces of a Pathfinder effect and opacity masks are as in [`crate::evaluate_container`],
/// and so are paths with a geometry effect on a fill or stroke that they do not place an image of, paths
/// whose image holds another placed image, strokes whose own effects are cut to their outline, and objects
/// whose own placement flattens a path or exceeds [`MAX_IMAGES`].
/// The whole container is evaluated without places if its effects prevent a placement, a place is
/// missing, or any object ends up with more than [`MAX_IMAGES`] placed paths.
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

/// Keep the work and image entries and report incomplete effects only when the placement succeeds.
fn try_placement<T>(evaluate: impl FnOnce() -> Result<T, ()>) -> Result<T, ()> {
    let entries = PLACES.with_borrow(|places| places.as_ref().map_or(0, |places| places.list.len()));
    let nested = crate::bake::nested_counts();
    let (attempt, incomplete) = crate::trial_effects(|| undoing_failed_work(evaluate));
    if attempt.is_err() {
        crate::bake::restore_nested(nested);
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

/// Count the paths that name a place by their object's ID, stopping when an object exceeds the limit.
fn exceeds_image_limit(n: &Node, counts: &mut HashMap<NodeId, usize>) -> bool {
    if has_place(n) {
        let count = counts.entry(n.id).or_default();
        *count += 1;
        if *count > MAX_IMAGES {
            return true;
        }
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

/// Does `leaf`, a path, name the place of its image ([`named`])?
pub(crate) fn has_place(leaf: &Node) -> bool {
    leaf.appearance.effects.iter().any(|e| e.id == PLACED)
}

/// Run `f` on each path under `n` that names a place ([`named`]), except what an effect left as it was.
fn each_named(n: &mut Node, f: &mut dyn FnMut(&mut Node)) {
    if n.extras().kept_shape {
        return;
    }
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        if has_place(n) {
            f(n);
        }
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
                    if changes_placed_appearance(leaf, scale, moves_patterns) {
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
            scaled.params != e.params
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

/// Give `leaf`, a path that names a place, the shape its image is made of, and the Transform effects that
/// take the image to its place. Return whether the place was found and its map could be applied.
fn put_in_place(leaf: &mut Node) -> bool {
    let Some(effect) = leaf.appearance.effects.iter().find(|e| e.id == PLACED) else { return false };
    let Some(place) = place_of(leaf.id, effect) else { return false };
    let Some(transforms) = crate::distort::pinned_transforms(place.map, false) else { return false };
    leaf.appearance.effects.retain(|e| e.id != PLACED);
    leaf.transform(place.map.inverse(), true);
    let items = &mut leaf.appearance.items;
    let made = &place.look.items;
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
    leaf.appearance.effects = place.look.effects.iter().cloned().chain(transforms).collect();
    true
}

/// The art of path or compound path `n` ([`crate::reshape::own_effects_art`]) for a [`drawn_container`],
/// when Transform effects place an image of it or of one of its fills and strokes: a group of those
/// images and of what else `n` draws ([`crate::placed_image_group`]), each image a path that names its
/// place. `None` when they place none, or one of an object that [`drawn_container`] leaves out.
pub(crate) fn placed_images_art(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let leaf = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. });
    if !leaf || !keeps_places() || n.projection().is_some() {
        return None;
    }
    let mut left = Room { images: MAX_IMAGES, geometry: Budget::EFFECTS };
    let art = try_placement(|| images_in(doc, n, &mut left).ok_or(())).ok()?;
    count_places([(n.id, MAX_IMAGES - left.images)]);
    Some(art)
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
        } else {
            made.push(c.clone());
        }
    }
    *group.children_mut()? = made;
    keep_outlined_stroke(&n.appearance, &mut group);
    Some(group)
}

/// `n`, whose Transform effects at `at` place an image of it ([`crate::rasterize_stage`]), as a path in
/// each place, the lowest first. `None` when any placement flattens the path, so the group takes the
/// object's art with its flattened geometry. Also `None` when the image is not of one path, when it
/// holds other placed images, and past `left`.
fn images_of(doc: Option<&Document>, n: &Node, at: &[usize], left: &mut Room) -> Option<Vec<Arc<Node>>> {
    if left.images == 0 {
        return None;
    }
    let stage = crate::staged(n, at);
    let nested = crate::rasterize_stage(&stage).is_some() || crate::placed_image_group(&stage).is_some();
    let reshaped_items = stage.appearance.items.iter().any(|i| crate::draws(i) && crate::has_geometry(i.effects()));
    if nested || reshaped_items || places_no_image(&stage) || has_transform_art(&stage) {
        return None;
    }
    let (path, _) = leaf_geometry(&stage)?;
    let ctx = GeomContext { doc, ..GeomContext::of(&stage) };
    let geometry = |fx: &[Effect]| crate::apply_geometry_carrying(fx, &path, path.bounds().unwrap_or_default(), &ctx);
    let maps = crate::raster::stage_maps_within(n, at, &geometry, left.images)?;
    if maps.iter().any(|m| m.determinant().abs() <= 1e-12) {
        return None;
    }
    if !places_fit([(n.id, MAX_IMAGES - left.images + maps.len())]) {
        return None;
    }

    let mut art = applied_own_effects(doc, &stage)?;
    // Reshaping raises the budget to fit the input path.
    let budget = left.take(maps.len(), art_cost(&art))?;
    let one = maps.len() == 1;
    let effects = std::mem::take(&mut art.appearance.effects);
    let mut leaf = only_path(art)?;
    // Placement maps the current outline without rebuilding live shapes.
    match &mut leaf.kind {
        NodeKind::Path { live, .. } => *live = None,
        NodeKind::Compound { children, .. } => {
            for child in children.iter_mut().filter(|child| child.live_shape().is_some()) {
                if let NodeKind::Path { live, .. } = &mut Arc::make_mut(child).kind {
                    *live = None;
                }
            }
        }
        _ => {}
    }
    leaf.extras_mut().image_marks = None;
    let look = Rc::new(Look { effects, items: leaf.appearance.items.clone() });
    let place = |map: Affine| {
        if !keeps_places() {
            return None;
        }
        // The strokes of the image scale with it.
        let transforms = crate::distort::pinned_transforms(map, true)?;
        let mut placed = reshape_path_alone(leaf.clone(), &transforms, budget, doc)?;
        left.spend(art_cost(&placed))?;
        placed.appearance.effects = look.effects.clone();
        if one {
            let turn = map.with_translation(Vec2::ZERO);
            crate::raster::follow_contents(&mut placed.appearance.effects, turn, Affine::IDENTITY, n.id.0);
        }
        placed.appearance.effects.push(named(placed.id, Rc::clone(&look), map)?);
        Some(Arc::new(placed))
    };
    maps.into_iter().map(place).collect()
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
}
