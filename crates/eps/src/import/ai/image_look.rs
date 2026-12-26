//! Images with live effects that change their shape or place, a Warp or Transforms: whether such an
//! image draws as the drawn look a file has for it. The reader takes an image's art style where it
//! does (`read::ops`' `style_marker`), and the writer writes one where the reader will take it
//! ([`image_draws_as`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Appearance, Effect, ImageBlob, Node, NodeId, NodeKind, PatternDef};
use vectorcraft_effects::EffectWork;

use super::envelope::{Shared, Spent, copied_alike, copies, warped_alike};

/// `object`, an image, with `appearance` as its drawn look shows it: with its geometry effects and
/// without its opacity mask and its shadows, glows, feathers and blurs, which a drawn look doesn't
/// hold. Its Transform effects keep the reference points they have with those effects.
pub(super) fn without_raster_effects(object: &Node, appearance: &Appearance) -> Node {
    let mut n = object.clone();
    n.appearance = appearance.clone().into();
    if n.extras().mask.is_some() {
        n.extras_mut().mask = None;
    }
    vectorcraft_effects::pin_transforms(&mut n);
    n.appearance.effects.retain(|e| vectorcraft_effects::is_geometry(&e.id));
    n
}

/// The most effects that the Transform effects of an image may store together when its shadows, glows,
/// feathers and blurs are taken off ([`without_raster_effects`]): about 180 Transforms after one of
/// those.
const MAX_STORED_EFFECTS: usize = 1 << 14;

/// The effects that the Transform effects of `effects` store when the raster effects are taken off
/// ([`vectorcraft_effects::pin_transforms`]), at most: each one after a visible raster effect stores
/// every visible raster effect and Transform before it.
fn stored_effects(effects: &[Effect]) -> usize {
    let (mut stored, mut before, mut raster) = (0_usize, 0_usize, false);
    for e in effects {
        let transform = e.id == "distort.transform";
        let rastered = !vectorcraft_effects::is_geometry(&e.id);
        if transform && raster {
            stored = stored.saturating_add(before);
        }
        before += usize::from(e.visible && (transform || rastered));
        raster |= e.visible && rastered;
    }
    stored
}

/// Do the Transform effects of `appearance` store more than [`MAX_STORED_EFFECTS`]? An image with it is
/// then compared with no drawn look and takes no check.
pub(crate) fn stores_too_many(appearance: &Appearance) -> bool {
    stored_effects(&appearance.effects) > MAX_STORED_EFFECTS
}

/// May the image of drawn look `look` be compared with it under `appearance`? The look holds an image
/// for each one that the Transform effects make of an image, the image itself and its copies: one that
/// holds fewer isn't what they draw, which is told here before any copy is made. Without copies, a
/// look of any art may be what they draw. The Transforms also store no more than
/// [`MAX_STORED_EFFECTS`] of the effects before them, which is told before any is stored.
pub(super) fn can_compare(appearance: &Appearance, look: &Node) -> bool {
    if stores_too_many(appearance) {
        return false;
    }
    let copying = appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform" && e.params["objects"].as_bool() != Some(false));
    let asked = copying.fold(1_u64, |n, e| n.saturating_mul(e.params["copies"].as_u64().unwrap_or(0).saturating_add(1)));
    asked <= 1 || asked <= images_in(look)
}

/// The images `n` is or holds.
fn images_in(n: &Node) -> u64 {
    let own = u64::from(matches!(n.kind, NodeKind::Image(_)));
    n.children().into_iter().flatten().fold(own, |sum, c| sum.saturating_add(images_in(c)))
}

/// What the comparison of an image with its drawn look finds ([`image_draws_as`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageLook {
    /// The image draws as the look.
    Alike,
    /// It doesn't.
    Unlike,
    /// Its geometry effects need more than is left for the comparisons of the file, so the comparison
    /// wasn't made or finished. The reader takes a check for it, as for the others compared.
    NoWork,
    /// They can't be compared ([`can_compare`]): the reader keeps the look without taking a check.
    NotCompared,
}

/// Does `object`, an image, with the effects of `appearance`, as the reader reads them, draw as `look`,
/// its art as baking left it? `look` is taken as a file's drawn look holds it: without its opacity
/// mask and its shadows, glows, feathers and blurs, shown, opaque and in the Normal mode. The
/// comparison is the reader's, apart from the pages the reader weighs it on. What geometry effects make
/// for it is taken from `work`.
pub(crate) fn image_draws_as(
    object: &Node,
    appearance: &Appearance,
    look: &Node,
    patterns: &[PatternDef],
    images: &BTreeMap<String, ImageBlob>,
    work: &mut EffectWork,
) -> ImageLook {
    if !can_compare(appearance, look) {
        return ImageLook::NotCompared;
    }
    let mut live = without_raster_effects(object, appearance);
    let mut drawn = look.clone();
    clear_effects(&mut drawn);
    if drawn.extras().mask.is_some() {
        drawn.extras_mut().mask = None;
    }
    for n in [&mut live, &mut drawn] {
        (n.visible, n.opacity, n.blend) = (true, 1.0, BlendMode::Normal);
    }
    let shared = Shared { patterns, images, brushes: &[] };
    let mut spent = Spent::with_work(*work);
    let alike = match copies(appearance) {
        0 => warped_alike(&live, &drawn, None, NodeId(0), &shared, &[], &mut spent),
        made => copied_alike(&live, &drawn, made, None, NodeId(0), &shared, &mut spent),
    };
    *work = spent.work;
    match alike {
        true => ImageLook::Alike,
        false if spent.refused => ImageLook::NoWork,
        false => ImageLook::Unlike,
    }
}

/// Take the effects off `n` and everything in it.
fn clear_effects(n: &mut Node) {
    if !n.appearance.effects.is_empty() {
        n.appearance.effects.clear();
    }
    for c in n.children_mut().into_iter().flatten() {
        clear_effects(Arc::make_mut(c));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(id: &str, visible: bool) -> Effect {
        Effect { id: id.into(), params: serde_json::json!({}), visible }
    }

    /// `first`, then `transforms` Transform effects that make no copies.
    fn then_transforms(first: Vec<Effect>, transforms: usize) -> Appearance {
        let transforms = (0..transforms).map(|_| effect("distort.transform", true));
        Appearance { effects: first.into_iter().chain(transforms).collect(), ..Appearance::default() }
    }

    /// The effects counted as stored are those that taking the raster effects off stores, with hidden
    /// effects among them.
    #[test]
    fn stored_effects_counts_what_the_transforms_store() {
        let (glow, moved) = ("stylize.outerGlow", "distort.transform");
        let list = |ids: &[(&str, bool)]| ids.iter().map(|(id, visible)| effect(id, *visible)).collect::<Vec<_>>();
        for (effects, want) in [
            (list(&[(moved, true), (moved, true)]), 0),
            (list(&[(glow, false), (moved, true)]), 0),
            (list(&[(glow, true), (moved, true), (moved, false), (moved, true)]), 5),
            (list(&[(moved, true), (glow, true), (moved, true)]), 2),
        ] {
            assert_eq!(stored_effects(&effects), want, "{effects:?}");
            let mut n = Node::group(NodeId(1), vec![]);
            n.appearance = Appearance { effects, ..Appearance::default() }.into();
            vectorcraft_effects::pin_transforms(&mut n);
            let stored = n.appearance.effects.iter().map(|e| e.params["_rasterEffects"].as_array().map_or(0, Vec::len));
            assert_eq!(stored.sum::<usize>(), want, "{:?}", n.appearance.effects);
        }
    }

    /// A long list of Transforms after a glow isn't compared, and so stores nothing: 4,000 of them would
    /// store 8,002,000 effects. A list within the limit is compared, and so is a long one with no visible
    /// raster effect before its Transforms.
    #[test]
    fn a_long_list_of_transforms_after_a_glow_is_not_compared() {
        let look = Node::group(NodeId(1), vec![]);
        let glow = |visible| vec![effect("stylize.outerGlow", visible)];
        assert_eq!(stored_effects(&then_transforms(glow(true), 4_000).effects), 8_002_000);
        assert!(!can_compare(&then_transforms(glow(true), 4_000), &look));
        assert!(can_compare(&then_transforms(glow(true), 100), &look));
        assert!(can_compare(&then_transforms(glow(false), 4_000), &look));
        assert!(can_compare(&then_transforms(vec![], 4_000), &look));
    }
}
