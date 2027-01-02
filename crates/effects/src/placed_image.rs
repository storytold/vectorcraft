//! The Rasterize image that Transform effects of a path place, taken apart for the commands that replace
//! the art in it, such as Outline Stroke and Expand.

use std::sync::Arc;

use craft_geom::{Affine, PathData};
use serde_json::Value;
use vectorcraft_doc::color::BlendMode;
use vectorcraft_doc::random_transform::settle_own;
use vectorcraft_doc::{Document, Effect, Knockout, Node, NodeKind};

use crate::{Carry, GeomContext, distort, raster, reshape};

/// The image that a Rasterize effect makes of a path or compound path when Transform effects listed after
/// it place that image ([`crate::rasterize_stage`]).
pub struct PlacedImage {
    /// The path whose art is in the image: without those Transform effects and what is listed after them,
    /// and without its name, visibility, lock, transparency and opacity mask.
    pub art: Node,
    /// The raster effects listed after the Transform effects, which paint around the placed image.
    around: Vec<Effect>,
    /// The places of the image, the lowest first ([`crate::stage_maps`]).
    maps: Vec<Affine>,
    /// The Transform effects, those with Random on with the values they take on the path and Random off.
    transforms: Vec<Effect>,
    /// The map each Transform effect applies to make its next copy or move the image.
    steps: Vec<Affine>,
}

impl PlacedImage {
    /// The image that the Transform effects of `n` itself place. `None` when they place none, for other
    /// kinds of objects and clipping paths, and past the limits on placed images.
    pub fn of(n: &Node) -> Option<Self> {
        let path = matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. });
        if !path || n.projection().is_some() || reshape::places_no_image(n) {
            return None;
        }
        let group = reshape::own_image_group(n);
        let image = group.as_ref().and_then(|g| g.children()?.first()).map_or(n, |c| &**c);
        let at = crate::rasterize_stage(image)?;
        let mut art = crate::staged(image, &at);
        // An image of the copies of several objects is not made of one path.
        let copies = reshape::copies_in_image_end(&art).is_some();
        let whole = !crate::has_transform_art(&art) || crate::images_transform_art(&art) || crate::placed_image_group(&art).is_some();
        if copies || !raster::moves_art(&art).is_empty() || !whole {
            return None;
        }
        let effects = &image.appearance.effects;
        let mut steps = vec![];
        let mut each = |_: &mut Value, step: Affine| {
            steps.push(step);
            Some(())
        };
        let maps = with_geometry(image, |geometry| raster::stage_maps_with(image, &at, geometry, &mut each))?;
        // The effects take their random values from the id.
        let mut own = Node::group(image.id, vec![]);
        own.appearance.effects = at.iter().filter_map(|&i| effects.get(i)).cloned().collect();
        settle_own(&mut own);
        let mut transforms = own.appearance.effects.clone();
        transforms.iter_mut().for_each(distort::forget_measured);
        art.appearance.effects = effects.iter().enumerate().filter(|(i, _)| !at.contains(i)).map(|(_, e)| e.clone()).collect();
        (art.name, art.visible, art.locked) = (None, true, false);
        (art.opacity, art.blend, art.isolate) = (1.0, BlendMode::Normal, false);
        (art.knockout, art.knockout_shape) = (Knockout::default(), false);
        art.extras_mut().mask = None;
        let around = group.as_ref().map(|g| g.appearance.effects.clone()).unwrap_or_default();
        Some(Self { art, around, maps, transforms, steps })
    }

    /// The images of single fills and strokes of path `n` that Transform effects of the fill or stroke, or
    /// those of `n`, place ([`crate::item_image_group`]), each with the index of its fill or stroke. The
    /// effects of `n` that are drawn around all its fills and strokes are not part of them.
    pub fn of_items(n: &Node) -> Vec<(usize, Self)> {
        reshape::item_images(n).iter().filter_map(|(at, image)| Some((*at, Self::of(image)?))).collect()
    }

    /// The indices of the fills and strokes of path `n` that the canvas draws as such an image
    /// ([`Self::of_items`]).
    pub fn item_indices(n: &Node) -> Vec<usize> {
        reshape::item_images(n).iter().map(|(at, _)| *at).collect()
    }

    /// `art`, what a command made of [`Self::art`] with the effects of it that make the image, as the
    /// Transform effects place the image of it. The command made the objects in `art` with ids from `first` on
    /// ([`Document::reid_made`]).
    ///
    /// A path keeps the Transform effects live, each with the move that gives it the reference point it had
    /// on the object. Other art is transformed once for each place the canvas draws, with the room and
    /// pixel size of its Rasterize effects scaled by the mean scale. Returns `None` when no place draws
    /// an image. If the transformed art exceeds the object limit or a Rasterize option falls outside
    /// its range, reports an incomplete effect and returns `None`.
    pub fn placed(&self, d: &mut Document, mut art: Node, first: u64, limit: usize) -> Option<Node> {
        clear_image_marks(&mut art);
        let maps: Vec<_> = self
            .maps
            .iter()
            .filter(|map| {
                let det = map.determinant();
                det.is_finite() && det.abs() > 1e-12
            })
            .collect();
        if maps.is_empty() {
            return None;
        }
        if let Some(mut path) = self.with_transforms(&art) {
            path.appearance.effects.extend(self.around.iter().cloned());
            return Some(path);
        }
        let objects = art.count_with_masks().saturating_mul(maps.len()).saturating_add(usize::from(maps.len() > 1));
        if objects > limit.min(distort::max_copy_objects()) {
            crate::note_incomplete_effect();
            return None;
        }
        let ppi = d.raster_effects_ppi;
        let mut places = Vec::with_capacity(maps.len());
        for map in maps {
            let mut place = d.reid_made(first, art.clone(), Document::reid_drawn);
            if scale_pixels(&mut place, map.determinant().abs().sqrt(), ppi).is_none() {
                crate::note_incomplete_effect();
                return None;
            }
            crate::placed::place_drawn(&mut place, *map);
            d.release_moved_connector_ends(&mut place);
            places.push(Arc::new(place));
        }
        let mut placed = if places.len() == 1 {
            Arc::unwrap_or_clone(places.pop()?)
        } else {
            let mut group = Node::group(d.alloc_id(), places);
            group.knockout = Knockout::Off;
            group
        };
        placed.appearance.effects.extend(self.around.iter().cloned());
        Some(placed)
    }

    /// `art` with the Transform effects at the end of its own, when it is a path that they place the image
    /// of as [`Self::steps`] do.
    fn with_transforms(&self, art: &Node) -> Option<Node> {
        let path = matches!(art.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. });
        if !path || art.opacity < 1.0 || art.blend != BlendMode::Normal || art.extras().mask.is_some() {
            return None;
        }
        let mut placed = art.clone();
        let first = placed.appearance.effects.len();
        placed.appearance.effects.extend(self.transforms.iter().cloned());
        let at: Vec<usize> = (first..placed.appearance.effects.len()).collect();
        let (mut steps, mut moves) = (self.steps.iter(), vec![]);
        let mut each = |p: &mut Value, now: Affine| {
            let by = steps.next()?.translation() - now.translation();
            moves.push(by);
            distort::add_move(p, by)
        };
        with_geometry(art, |geometry| raster::stage_maps_with(&placed, &at, geometry, &mut each))?;
        for (e, by) in placed.appearance.effects.iter_mut().skip(first).zip(moves) {
            distort::add_move(&mut e.params, by)?;
        }
        reshape::places_own_image(&placed).then_some(placed)
    }
}

fn has_image_marks(n: &Node) -> bool {
    let extras = n.extras();
    extras.image_marks.is_some()
        || extras.mask.as_ref().is_some_and(|mask| has_image_marks(&mask.art))
        || n.children().into_iter().flatten().any(|c| has_image_marks(c))
}

/// Clears the image counts on the art, its members and its opacity masks before it enters the document.
fn clear_image_marks(n: &mut Node) {
    if let Some(extras) = n.extras_if_any() {
        extras.image_marks = None;
        if let Some(mask) = extras.mask.as_mut().filter(|mask| has_image_marks(&mask.art)) {
            clear_image_marks(Arc::make_mut(&mut mask.art));
        }
    }
    for c in n.children_mut().into_iter().flatten().filter(|c| has_image_marks(c)) {
        clear_image_marks(Arc::make_mut(c));
    }
}

/// Gives the Rasterize effects in `n`, its opacity masks included, pixels `k` times as large
/// ([`raster::scale_pixels`]).
fn scale_pixels(n: &mut Node, k: f64, ppi: f64) -> Option<()> {
    let visible = |e: &Effect| e.visible && e.id == crate::RASTERIZE;
    if n.appearance.effects.iter().any(visible) {
        raster::scale_pixels(&mut n.appearance.effects, k, ppi)?;
    }
    if n.appearance.items.iter().any(|i| i.effects().iter().any(visible)) {
        for item in &mut n.appearance.items {
            if item.effects().iter().any(visible) {
                raster::scale_pixels(item.effects_mut(), k, ppi)?;
            }
        }
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        scale_pixels(Arc::make_mut(&mut mask.art), k, ppi)?;
    }
    for c in n.children_mut().into_iter().flatten() {
        scale_pixels(Arc::make_mut(c), k, ppi)?;
    }
    Some(())
}

/// `f` of what lists of geometry effects make of the path of `n`, a path or compound path. `None` when the
/// path is empty.
fn with_geometry<T>(n: &Node, f: impl FnOnce(&dyn Fn(&[Effect]) -> (PathData, Carry)) -> Option<T>) -> Option<T> {
    let (path, _) = reshape::leaf_geometry(n)?;
    let (bounds, ctx) = (path.bounds()?, GeomContext::of(n));
    f(&|fx| crate::apply_geometry_carrying(fx, &path, bounds, &ctx))
}
