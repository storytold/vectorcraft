//! Images with live effects that change their shape or place, Warps and Transforms: whether such an
//! image draws as the drawn look a file has for it. The reader takes an image's art style where it
//! does (`read::ops`' `style_marker`), and the writer writes one where the reader will take it
//! ([`image_draws_as`]).

use std::collections::BTreeMap;
use std::sync::Arc;

use craft_geom::{Affine, Point};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::random_transform::{self, flag, num};
use vectorcraft_doc::{Appearance, Effect, ImageBlob, Node, NodeId, NodeKind, PatternDef};
use vectorcraft_effects::EffectWork;

use super::envelope::{Shared, Spent, copied_alike, copies, warped_alike};

/// `object`, an image, with `appearance` as its drawn look shows it: with its geometry effects and
/// without its opacity mask and its shadows, glows, feathers and blurs, which a drawn look doesn't
/// hold. Its Transform effects keep the reference points they have with those effects.
pub fn without_raster_effects(object: &Node, appearance: &Appearance) -> Node {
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
pub fn stores_too_many(appearance: &Appearance) -> bool {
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
    let transforms = appearance.effects.iter().filter(|e| e.visible && e.id == "distort.transform");
    let asked = transforms.fold(1_u64, |n, e| n.saturating_mul(random_transform::copies(&e.params) as u64 + 1));
    asked <= 1 || asked <= images_in(look)
}

/// The most checks one image with a Warp may take ([`checks_needed`]): an eighth of those that one
/// import shares between envelopes and images.
const MAX_IMAGE_CHECKS: usize = super::envelope::MAX_CHECKED / 8;

/// How many of an import's checks ([`super::envelope::MAX_CHECKED`]) comparing an image with
/// `appearance` with its drawn look takes, told before anything is drawn. A Warp cuts an image into
/// pieces, and with a Warp the pieces of each copy that the Transforms make are cut again to measure
/// the art for each effect that reshapes it: such an image takes a check for each copy, the image
/// itself counted, and each visible Warp and Transform. An image with one Warp takes one check, and
/// so does one without a Warp, whatever its Transforms. An image that would take more than
/// [`MAX_IMAGE_CHECKS`] gets more than any import has left ([`usize::MAX`]), so it isn't compared and
/// leaves the checks to the other objects.
pub fn checks_needed(appearance: &Appearance) -> usize {
    let shown = |e: &&Effect| e.visible;
    let warps = appearance.effects.iter().filter(shown).filter(|e| e.id.starts_with("warp.")).count();
    if warps == 0 {
        return 1;
    }
    let transforms = appearance.effects.iter().filter(shown).filter(|e| e.id == "distort.transform").count();
    let needed = copies(appearance).saturating_add(1).saturating_mul(warps + transforms);
    if needed > MAX_IMAGE_CHECKS { usize::MAX } else { needed }
}

/// What the Transforms listed after an effect do to a direction, such as a shadow's offset.
struct LaterTransforms {
    /// Without copies, the map they make together.
    map: Affine,
    /// With copies, how many times its length along x and along y a direction can get at most.
    reach: [f64; 2],
    /// One of them makes copies.
    copied: bool,
    /// One of them turns by another angle than a right one.
    turned: bool,
}

impl Default for LaterTransforms {
    fn default() -> Self {
        Self { map: Affine::IDENTITY, reach: [1.0; 2], copied: false, turned: false }
    }
}

impl LaterTransforms {
    /// Puts a Transform that scales by `scales` along x and y, turns by `rotate` degrees and makes
    /// `copies` before the others.
    fn add(&mut self, scales: [f64; 2], rotate: f64, copies: i32) {
        self.copied |= copies > 0;
        self.turned |= rotate.rem_euclid(90.0) != 0.0;
        self.map = self.map * craft_geom::rotate_deg(-rotate) * Affine::scale_non_uniform(scales[0], scales[1]);
        let largest = |s: f64| if copies > 0 { s.abs().max(1.0).powi(copies) } else { s.abs() };
        let [across, down] = scales.map(largest);
        self.reach = if rotate.rem_euclid(180.0) == 0.0 {
            [self.reach[0] * across, self.reach[1] * down]
        } else if copies <= 0 && rotate.rem_euclid(180.0) == 90.0 {
            // One right turn takes each axis to the other.
            [self.reach[1] * across, self.reach[0] * down]
        } else if rotate.rem_euclid(180.0) == 90.0 {
            // The right turns of copies take each axis to the other in turn.
            let [x, y] = [(scales[0].abs(), self.reach[0]), (scales[1].abs(), self.reach[1])];
            [reach_in_turns(x, y, copies), reach_in_turns(y, x, copies)]
        } else {
            // Any other turn can point it along either.
            [self.reach[0].max(self.reach[1]) * across.max(down); 2]
        };
    }

    /// How long `offset` gets along x and along y at most.
    fn longest_offset(&self, offset: Point) -> [f64; 2] {
        if !self.copied {
            let placed = self.map * offset;
            return [placed.x.abs(), placed.y.abs()];
        }
        if self.turned {
            // The offsets of turned copies point in many directions, so one can be along an axis.
            return [offset.to_vec2().hypot() * self.reach[0].max(self.reach[1]); 2];
        }
        [offset.x.abs() * self.reach[0], offset.y.abs() * self.reach[1]]
    }
}

/// How many times its length a direction gets at most in the art and its `copies`, each of which is the one
/// before it scaled and then turned a right turn. `along` is the axis that the direction points along at first
/// and `across` the other one, each with its scale and how many times longer later Transforms make what points
/// along it.
fn reach_in_turns(mut along: (f64, f64), mut across: (f64, f64), copies: i32) -> f64 {
    let (mut scale, mut longest) = (1.0, along.1);
    for _ in 0..copies {
        scale *= along.0;
        std::mem::swap(&mut along, &mut across);
        longest = longest.max(scale * along.1);
    }
    longest
}

/// Does VectorCraft draw each Gaussian Blur, shadow, glow and Feather of `appearance` on `object`, an
/// image, moved, turned and scaled with the art by the Transforms listed after it, as the file does? It
/// doesn't for a blur before a Transform that makes copies when the image has a linked opacity mask, one
/// that is turned off too, as it then blurs the copies together, each by the same radius, or for an effect
/// whose lengths the Transforms scale past the largest ones drawn. The style's reader checks that each
/// Transform after a Gaussian Blur scales by one factor in every direction (`style`'s `scales_evenly`).
pub fn blurs_follow(object: &Node, appearance: &Appearance) -> bool {
    /// The longest blur of a shadow or glow and the largest radius of a Feather drawn.
    const MAX_BLUR: f64 = 1000.0;
    const MAX_SHADOW_OFFSET: f64 = 1e4;
    let masked = object.extras().mask.as_ref().is_some_and(|m| m.linked);
    // How much larger the Transforms after the effect at hand make its largest copy.
    let mut grown = 1.0_f64;
    let mut later = LaterTransforms::default();
    for e in appearance.effects.iter().rev().filter(|e| e.visible) {
        let number = |key: &str, default: f64| num(&e.params, key, default);
        // The file rounds a length, so one read back can pass its limit by a little.
        let fits = |key: &str, largest: f64| grown <= 1.0 || number(key, 0.0).abs() * grown <= largest * (1.0 + 1e-4);
        let follows = match e.id.as_str() {
            "distort.transform" if flag(&e.params, "objects", true) => {
                let scale = (number("scaleH", 100.0) * number("scaleV", 100.0)).abs().sqrt() / 100.0;
                let copies = number("copies", 0.0).clamp(0.0, 1000.0) as i32;
                grown *= if copies > 0 { scale.max(1.0).powi(copies) } else { scale };
                let flip = |key: &str| if flag(&e.params, key, false) { -0.01 } else { 0.01 };
                let scales = [number("scaleH", 100.0) * flip("reflectX"), number("scaleV", 100.0) * flip("reflectY")];
                later.add(scales, number("rotate", 0.0), copies);
                true
            }
            "blur.gaussian" => !(masked && later.copied) && fits("radius", vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS),
            "stylize.feather" => fits("radius", MAX_BLUR),
            "stylize.innerGlow" | "stylize.outerGlow" => fits("blur", MAX_BLUR),
            "stylize.dropShadow" => {
                let offset = Point::new(number("x", 0.0), number("y", 0.0));
                let [across, down] = later.longest_offset(offset);
                let within = |x: f64, y: f64| across <= x.abs() && down <= y.abs();
                // One past the limit draws as it is when no Transform makes a part of it longer. Right
                // turns can swap the parts.
                let as_listed = !later.turned && (within(offset.x, offset.y) || within(offset.y, offset.x));
                let largest = MAX_SHADOW_OFFSET * (1.0 + 1e-4);
                fits("blur", MAX_BLUR) && (as_listed || within(largest, largest))
            }
            _ => true,
        };
        if !follows {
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

/// What the comparison of an image with its drawn look finds ([`image_draws_as`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageLook {
    /// The image draws as the look.
    Alike,
    /// It doesn't.
    Unlike,
    /// Its geometry effects need more than is left for the comparisons of the file, so the comparison
    /// wasn't made or finished. The reader takes its checks for it, as for the others compared.
    NoWork,
    /// They can't be compared ([`can_compare`]): the reader keeps the look without taking a check.
    NotCompared,
}

/// Does `object`, an image, with the effects of `appearance`, as the reader reads them, draw as `look`,
/// its art as baking left it? `look` is taken as a file's drawn look holds it: without its opacity
/// mask and its shadows, glows, feathers and blurs, shown, opaque and in the Normal mode. The
/// comparison is the reader's (`read::ops`' `look_alike`): with Transform's copies, the last one must
/// show ([`copied_alike`]). Two things are apart from it: how an image without copies differs from its
/// look on the pages the reader compares it with, and the order the image's blurs draw in
/// ([`blurs_follow`]), which the caller checks first. What geometry effects make for the comparison is
/// taken from `work`, what a save has for all of them. The reader has four times as much and draws the
/// image `more` times after this comparison, once for each page it is on among them, so `work` gives as
/// much again for each four drawings after the first four.
pub fn image_draws_as(
    object: &Node,
    appearance: &Appearance,
    look: &Node,
    patterns: &[PatternDef],
    images: &BTreeMap<String, ImageBlob>,
    ppi: f64,
    (work, more): (&mut EffectWork, usize),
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
    let shared = Shared { patterns, images, brushes: &[], ppi };
    let mut spent = Spent::with_work(*work);
    let alike = match copies(appearance) {
        0 => warped_alike(&live, &drawn, None, NodeId(0), &shared, &[], &mut spent),
        made => copied_alike(&live, &drawn, made, None, NodeId(0), &shared, &mut spent),
    };
    let extra = more / 4;
    let alike = if alike && extra > 0 {
        // Charge all extra drawings at once using the work spent on the first comparison.
        let anchors = work.anchors() - spent.work.anchors();
        let lines = work.lines() - spent.work.lines();
        spent.again(EffectWork::new(anchors.saturating_mul(extra), lines.saturating_mul(extra)))
    } else {
        alike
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
    use serde_json::{Value, json};
    use vectorcraft_doc::{ImageObject, OpacityMask};

    use super::*;

    /// A blur follows the Transforms after it, unless they copy an image under a linked opacity mask
    /// or make the largest copy's radius larger than the largest one drawn, as they can the lengths of a
    /// shadow, a glow or a Feather. A hidden effect, a Transform before the blur and one with Transform
    /// Objects off don't keep a blur from following, nor does a radius past the largest one that no
    /// Transform makes larger.
    #[test]
    fn a_blur_follows_the_transforms_after_it() {
        let effect = |id: &str, params: Value| Effect { id: id.into(), params, visible: true };
        let blur = |radius: f64| effect("blur.gaussian", json!({"radius": radius}));
        let feather = |radius: f64| effect("stylize.feather", json!({"radius": radius}));
        let shadow = |blur: f64, x: f64, y: f64| effect("stylize.dropShadow", json!({"blur": blur, "x": x, "y": y}));
        let glow = |id: &str| effect(id, json!({"blur": 501.0}));
        let scaled = |percent: f64, copies: i64| effect("distort.transform", json!({"scaleH": percent, "scaleV": -percent, "copies": copies}));
        let rotated = |angle: f64, percent: f64| effect("distort.transform", json!({"rotate": angle, "scaleH": percent, "scaleV": percent}));
        let stretched = |h: f64, v: f64, copies: i64| effect("distort.transform", json!({"scaleH": h, "scaleV": v, "copies": copies}));
        let turned = |h: f64, v: f64, copies: i64| effect("distort.transform", json!({"rotate": 90.0, "scaleH": h, "scaleV": v, "copies": copies}));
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
            // A mask with copies keeps only a blur from following, and a length over its limit keeps any.
            (vec![blur(1.0), feather(600.0), scaled(200.0, 0)], (false, false, false)),
            (vec![blur(1.0), feather(500.0), scaled(200.0, 0)], (true, true, true)),
            (vec![feather(5.0), scaled(200.0, 1)], (true, true, true)),
            (vec![feather(1500.0), scaled(100.0, 0)], (true, true, true)),
            (vec![shadow(501.0, 0.0, 0.0), scaled(200.0, 0)], (false, false, false)),
            (vec![shadow(0.0, 5001.0, 0.0), scaled(200.0, 0)], (false, false, false)),
            (vec![shadow(0.0, 0.0, -5001.0), scaled(200.0, 0)], (false, false, false)),
            (vec![shadow(500.0, 5000.0, -5000.0), scaled(200.0, 0)], (true, true, true)),
            // An offset of 8485 pt that is turned onto one axis.
            (vec![shadow(5.0, 6000.0, 6000.0), rotated(45.0, 150.0)], (false, false, false)),
            (vec![shadow(5.0, 6000.0, 6000.0), rotated(90.0, 150.0)], (true, true, true)),
            (vec![shadow(5.0, 6000.0, 6000.0), rotated(45.0, 100.0)], (true, true, true)),
            (vec![shadow(5.0, 8000.0, 8000.0), rotated(45.0, 100.0)], (false, false, false)),
            // One of 12,728 pt whose parts stay under the limit, turned a little, and one along an axis turned off it.
            (vec![shadow(5.0, 9000.0, 9000.0), rotated(1.0, 100.0)], (true, true, true)),
            (vec![shadow(5.0, 8000.0, 0.0), rotated(45.0, 150.0)], (true, true, true)),
            (vec![shadow(5.0, 8000.0, 8000.0), rotated(30.0, 100.0), rotated(-30.0, 100.0)], (true, true, true)),
            // A turned copy can have it along an axis.
            (vec![shadow(5.0, 8000.0, 8000.0), rotated(1.0, 100.0), scaled(100.0, 1)], (false, false, false)),
            // Each part of an offset has the scale of its own axis: 4 and 0.5 times, with a mean of 1.41.
            (vec![shadow(0.0, 0.0, 9000.0), stretched(400.0, 50.0, 0)], (true, true, true)),
            (vec![shadow(0.0, 3000.0, 0.0), stretched(400.0, 50.0, 0)], (false, false, false)),
            (vec![shadow(0.0, 0.0, 9000.0), stretched(400.0, 50.0, 1)], (true, true, true)),
            (vec![shadow(0.0, 3000.0, 0.0), stretched(400.0, 50.0, 1)], (false, false, false)),
            // A mean scale under 1 does not keep one axis from passing the limit.
            (vec![shadow(0.0, 9000.0, 0.0), stretched(400.0, 5.0, 0)], (false, false, false)),
            // A right turn before the copies takes each part to the other axis.
            (vec![shadow(0.0, 9000.0, 0.0), rotated(90.0, 100.0), stretched(200.0, 50.0, 1)], (true, true, true)),
            (vec![shadow(0.0, 0.0, 9000.0), rotated(90.0, 100.0), stretched(200.0, 50.0, 1)], (false, false, false)),
            // Right turns of copies scale it along each axis in turn: by 0.5, then 2, then 0.5 again.
            (vec![shadow(0.0, 8000.0, 0.0), turned(50.0, 200.0, 1)], (true, true, true)),
            (vec![shadow(0.0, 8000.0, 0.0), turned(50.0, 200.0, 3)], (true, true, true)),
            (vec![shadow(0.0, 0.0, 8000.0), turned(50.0, 200.0, 1)], (false, false, false)),
            (vec![shadow(0.0, 0.0, 4000.0), turned(50.0, 200.0, 3)], (true, true, true)),
            // The second copy is 1.5 times longer, the first one shorter.
            (vec![shadow(0.0, 8000.0, 0.0), turned(50.0, 300.0, 1)], (true, true, true)),
            (vec![shadow(0.0, 8000.0, 0.0), turned(50.0, 300.0, 2)], (false, false, false)),
            // A later Transform makes what the turn points down longer.
            (vec![shadow(0.0, 8000.0, 0.0), turned(100.0, 100.0, 1), stretched(100.0, 200.0, 0)], (false, false, false)),
            // One past the limit that nothing makes longer.
            (vec![shadow(0.0, 12_000.0, 0.0), stretched(100.0, 50.0, 1)], (true, true, true)),
            // One whose shorter part passes the limit, while its longer part shrinks below it.
            (vec![shadow(0.0, 12_000.0, 5000.0), stretched(50.0, 220.0, 0)], (false, false, false)),
            (vec![glow("stylize.innerGlow"), scaled(200.0, 0)], (false, false, false)),
            (vec![glow("stylize.outerGlow"), scaled(200.0, 0)], (false, false, false)),
            // The same lengths and scales as text, and a switch as a number.
            (vec![effect("blur.gaussian", json!({"radius": "501 px"})), scaled(200.0, 0)], (false, false, false)),
            (vec![blur(501.0), effect("distort.transform", json!({"scaleH": "200 %", "scaleV": "200 %"}))], (false, false, false)),
            (vec![blur(501.0), effect("distort.transform", json!({"scaleH": 200.0, "scaleV": 200.0, "objects": 0}))], (true, true, true)),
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
        let off = under(OpacityMask { disabled: true, ..mask() });
        for (effects, want) in cases {
            let ap = Appearance { effects, ..Appearance::default() };
            assert_eq!(blurs_follow(&off, &ap), want.1, "a linked mask turned off, {:?}", ap.effects);
            assert_eq!((blurs_follow(&plain, &ap), blurs_follow(&linked, &ap), blurs_follow(&apart, &ap)), want, "{:?}", ap.effects);
        }
    }

    fn effect(id: &str, visible: bool) -> Effect {
        Effect { id: id.into(), params: json!({}), visible }
    }

    /// An image with a Warp takes a check for each image drawn under each visible Warp and Transform, one
    /// without a Warp takes one, and one that would take more than 32 gets more than there are, however
    /// many copies or effects it has.
    #[test]
    fn checks_needed_counts_copies_and_effects_with_a_warp() {
        let arc = || effect("warp.arc", true);
        let copied = |copies: u64| Effect { params: json!({"copies": copies}), ..effect("distort.transform", true) };
        for (effects, want) in [
            (vec![arc()], 1),
            (vec![arc(), effect("stylize.feather", true)], 1),
            (vec![copied(1000), copied(1000)], 1),
            (vec![effect("warp.arc", false), copied(9)], 1),
            (vec![arc(), effect("warp.flag", true)], 2),
            (vec![arc(), effect("distort.transform", false)], 1),
            (vec![arc(), copied(0)], 2),
            (vec![copied(3), arc()], 8),
            (vec![copied(3), arc(), copied(1), arc()], 32),
            (vec![copied(15), arc()], 32),
            (vec![copied(16), arc()], usize::MAX),
            (vec![arc(); 33], usize::MAX),
            (vec![copied(u64::MAX), arc(), copied(u64::MAX)], usize::MAX),
        ] {
            let appearance = Appearance { effects, ..Appearance::default() };
            assert_eq!(checks_needed(&appearance), want, "{:?}", appearance.effects);
        }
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

    /// Copies count as the Transform makes them, whichever way the file stores their number: a look without
    /// an image is not what an image with copies draws.
    #[test]
    fn copies_stored_as_text_count_in_what_is_compared() {
        let look = Node::group(NodeId(1), vec![]);
        for (params, compared) in [
            (json!({"copies": 0}), true),
            (json!({"copies": 2.0}), false),
            (json!({"copies": "2"}), false),
            (json!({"copies": "2", "objects": 0}), true),
        ] {
            let ap = Appearance { effects: vec![Effect { params, ..effect("distort.transform", true) }], ..Appearance::default() };
            assert_eq!(can_compare(&ap, &look), compared, "{:?}", ap.effects);
        }
    }
}
