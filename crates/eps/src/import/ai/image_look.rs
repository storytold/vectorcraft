//! Images with live effects that change their shape or place, a Warp or Transforms: whether such an
//! image draws as the drawn look a file has for it. The reader takes an image's art style where it
//! does (`read::ops`' `style_marker`), and the writer writes one where the reader will take it
//! ([`image_draws_as`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Appearance, ImageBlob, Node, NodeId, NodeKind, PatternDef};

use super::envelope::{Shared, Spent, warped_alike};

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

/// Does drawn look `look` hold an image for each one that the Transform effects of `appearance` make
/// of an image, the image itself and its copies? One that holds fewer isn't what they draw, which is
/// told here before any copy is made. Without copies, a look of any art may be what they draw.
pub(super) fn copies_fit(appearance: &Appearance, look: &Node) -> bool {
    let copying = appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform" && e.params["objects"].as_bool() != Some(false));
    let asked = copying.fold(1_u64, |n, e| n.saturating_mul(e.params["copies"].as_u64().unwrap_or(0).saturating_add(1)));
    asked <= 1 || asked <= images_in(look)
}

/// Does VectorCraft draw each Gaussian Blur of `appearance` on `object`, an image, moved, turned and
/// scaled with the art by the Transforms listed after it, as the file does? It doesn't for a blur
/// before a Transform that makes copies when the image has a linked opacity mask, as it then blurs
/// the copies together, each by the same radius, or for a blur that the Transforms scale past the
/// largest radius drawn. The style's reader checks that each Transform scales by one factor in every
/// direction (`style`'s `scales_evenly`).
pub(crate) fn blurs_follow(object: &Node, appearance: &Appearance) -> bool {
    let masked = object.extras().mask.as_ref().is_some_and(|m| m.linked);
    // How much larger the Transforms after the effect at hand make its largest copy, and whether one
    // of them makes copies.
    let (mut grown, mut copied) = (1.0_f64, false);
    // The file rounds a radius, so one read back can pass the limit by a little.
    let largest = vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS * (1.0 + 1e-4);
    for e in appearance.effects.iter().rev().filter(|e| e.visible) {
        let number = |key: &str, default: f64| e.params[key].as_f64().unwrap_or(default);
        if e.id == "distort.transform" && e.params["objects"].as_bool() != Some(false) {
            let scale = (number("scaleH", 100.0) * number("scaleV", 100.0)).abs().sqrt() / 100.0;
            let copies = number("copies", 0.0).clamp(0.0, 1000.0) as i32;
            grown *= if copies > 0 { scale.max(1.0).powi(copies) } else { scale };
            copied |= copies > 0;
        } else if e.id == "blur.gaussian" && ((masked && copied) || (grown > 1.0 && number("radius", 0.0) * grown > largest)) {
            return false;
        }
    }
    true
}

/// The images `n` is or holds.
fn images_in(n: &Node) -> u64 {
    let own = u64::from(matches!(n.kind, NodeKind::Image(_)));
    n.children().into_iter().flatten().fold(own, |sum, c| sum.saturating_add(images_in(c)))
}

/// Does `object`, an image, with the effects of `appearance`, as the reader reads them, draw as `look`,
/// its art as baking left it? `look` is taken as a file's drawn look holds it: without its opacity
/// mask and its shadows, glows, feathers and blurs, shown, opaque and in the Normal mode. The
/// comparison is the reader's, apart from the pages the reader weighs it on and the order its blurs
/// draw in ([`blurs_follow`]), which the caller checks first.
pub(crate) fn image_draws_as(
    object: &Node,
    appearance: &Appearance,
    look: &Node,
    patterns: &[PatternDef],
    images: &BTreeMap<String, ImageBlob>,
) -> bool {
    if !copies_fit(appearance, look) {
        return false;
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
    warped_alike(&live, &drawn, None, NodeId(0), &Shared { patterns, images }, &[], &mut Spent::default())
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
    use craft_geom::Affine;
    use serde_json::{Value, json};
    use vectorcraft_doc::{Effect, ImageObject, OpacityMask};

    use super::*;

    /// A blur follows the Transforms after it, unless they copy an image under a linked opacity mask
    /// or make the largest copy's radius larger than the largest one drawn. A hidden effect, a
    /// Transform before the blur and one with Transform Objects off don't keep a blur from following,
    /// nor does a radius past the largest one that no Transform makes larger.
    #[test]
    fn a_blur_follows_the_transforms_after_it() {
        let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
        let blur = |radius: f64| effect("blur.gaussian", json!({"radius": radius}));
        let scaled = |percent: f64, copies: i64| effect("distort.transform", json!({"scaleH": percent, "scaleV": -percent, "copies": copies}));
        let off = effect("distort.transform", json!({"scaleH": 300.0, "scaleV": 300.0, "copies": 2, "objects": false}));
        let hidden = Effect { visible: false, ..blur(600.0) };
        let unlinked = |mut mask: OpacityMask| {
            mask.linked = false;
            mask
        };
        // The effects, and whether they follow without a mask, under a linked one and under another.
        let cases = [
            (vec![blur(5.0), scaled(50.0, 0)], (true, true, true)),
            (vec![blur(5.0), scaled(100.0, 1)], (true, false, true)),
            (vec![blur(5.0), scaled(100.0, 1), scaled(50.0, 0)], (true, false, true)),
            (vec![scaled(100.0, 1), blur(5.0)], (true, true, true)),
            (vec![blur(5.0), off], (true, true, true)),
            (vec![blur(500.0), scaled(200.0, 0)], (true, true, true)),
            (vec![blur(501.0), scaled(200.0, 0)], (false, false, false)),
            (vec![blur(300.0), scaled(200.0, 2)], (false, false, false)),
            (vec![blur(600.0), scaled(50.0, 2)], (true, false, true)),
            (vec![blur(600.0), scaled(200.0, 0), scaled(50.0, 0)], (true, true, true)),
            (vec![scaled(200.0, 0), blur(600.0)], (true, true, true)),
            (vec![blur(500.000_016), scaled(200.0, 0)], (true, true, true)),
            (vec![scaled(200.0, 0), blur(1500.0)], (true, true, true)),
            (vec![blur(1500.0), scaled(100.0, 0)], (true, true, true)),
            (vec![effect("warp.arc", json!({"bend": 40.0})), blur(1500.0)], (true, true, true)),
            (vec![hidden, scaled(200.0, 1)], (true, true, true)),
        ];
        let image =
            ImageObject { key: "a".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let plain = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        let under = |mask: OpacityMask| {
            let mut n = plain.clone();
            n.extras_mut().mask = Some(Box::new(mask));
            n
        };
        let mask = || OpacityMask::new(Node::group(NodeId(2), vec![]), true);
        let (linked, apart) = (under(mask()), under(unlinked(mask())));
        for (effects, want) in cases {
            let ap = Appearance { effects, ..Appearance::default() };
            assert_eq!((blurs_follow(&plain, &ap), blurs_follow(&linked, &ap), blurs_follow(&apart, &ap)), want, "{:?}", ap.effects);
        }
    }
}
