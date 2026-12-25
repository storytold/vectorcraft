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

/// The images `n` is or holds.
fn images_in(n: &Node) -> u64 {
    let own = u64::from(matches!(n.kind, NodeKind::Image(_)));
    n.children().into_iter().flatten().fold(own, |sum, c| sum.saturating_add(images_in(c)))
}

/// Does `object`, an image, with the effects of `appearance`, as the reader reads them, draw as `look`,
/// its art as baking left it? `look` is taken as a file's drawn look holds it: without its opacity
/// mask and its shadows, glows, feathers and blurs, shown, opaque and in the Normal mode. The
/// comparison is the reader's, apart from the pages the reader weighs it on.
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
