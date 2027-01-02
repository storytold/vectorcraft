//! Colour adjustment effects (Effect → Color Adjustments): Brightness/Contrast, Curves, Levels,
//! Hue/Saturation, Shift to Color and Temperature/Tint.
//!
//! They recolour what an object paints with, non-destructively: its fills and strokes (solid
//! colours and gradient stops), type, gradient meshes, images (linked ones too) and, on a group or layer,
//! every member — through the colour visitor the Edit Colors commands use
//! ([`vectorcraft_doc::recolor`]). Each colour keeps its colour model. An effect on one fill or
//! stroke recolours that paint only. [`adjust`] evaluates them, innermost first and each list in
//! stack order; the renderer draws the result (caching recoloured copies of images) and
//! [`crate::bake_document`] writes it for export, recoloured images as new embedded images.
//! Pattern tiles, and the shadows and glows of raster effects, keep their colours.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use serde_json::Value;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::recolor::{ColorVisitor, Reach, recolor_node, replace_links};
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, Node, NodeKind};

use crate::addons::duotone::{Duotone, SwatchKinds};
use crate::member_images::Spread;
use crate::merged_params;
use crate::raster::color_param;
use crate::util::{flag, num, text};

/// The colour adjustment effects, in menu order.
pub const ADJUSTMENTS: [&str; 6] =
    ["adjust.brightnessContrast", "adjust.curves", "adjust.hueSaturation", "adjust.levels", "adjust.shiftToColor", "adjust.temperatureTint"];

/// Is `id` a colour adjustment effect?
pub fn is_adjustment(id: &str) -> bool {
    ADJUSTMENTS.contains(&id) || crate::addons::color::is_color_effect(id)
}

fn visible_adjustment(e: &Effect) -> bool {
    e.visible && is_adjustment(&e.id)
}

/// Does `n` carry a visible colour adjustment, on the object or on one of its fills or strokes?
pub fn has_adjustment(n: &Node) -> bool {
    n.appearance.effects.iter().any(visible_adjustment) || holds_adjusted_rows(n)
}

/// The channels a tone curve (Curves, Levels) applies to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Channel {
    All,
    One(usize),
}

impl Channel {
    fn of(p: &Value) -> Self {
        Self::parse(text(p, "channel", "rgb")).unwrap_or(Channel::All)
    }

    fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "rgb" => Some(Channel::All),
            "red" | "r" => Some(Channel::One(0)),
            "green" | "g" => Some(Channel::One(1)),
            "blue" | "b" => Some(Channel::One(2)),
            _ => None,
        }
    }
}

/// The channels Curves and Levels apply to (`channel`), as their parameters list them.
pub const CHANNELS: [&str; 4] = ["rgb", "red", "green", "blue"];

/// Do Curves and Levels read `s` as their `channel`: one of [`CHANNELS`], or r, g or b, in any
/// case? They draw any other value on all three channels, as RGB.
pub fn is_channel(s: &str) -> bool {
    Channel::parse(s).is_some()
}

/// Entries of a sampled tone curve.
pub(crate) const LUT: usize = 256;

/// One adjustment, its parameters normalised.
#[derive(Clone, Debug, PartialEq)]
enum Adjust {
    /// Brightness and contrast, -1..1 each.
    BrightnessContrast { brightness: f32, contrast: f32 },
    /// A tone curve (Curves, Levels) sampled at [`LUT`] inputs, on `channel`.
    Tone { channel: Channel, lut: Arc<[f32]> },
    /// Hue shift in degrees, saturation and lightness -1..1; `colorize` sets the hue instead.
    HueSaturation { hue: f32, saturation: f32, lightness: f32, colorize: bool },
    /// Move colours `amount` (0..1) of the way to `target` (sRGB), keeping their lightness when
    /// `preserve`.
    ShiftToColor { target: [f32; 3], amount: f32, preserve: bool },
    /// Warm/cool and magenta/green shifts, -1..1.
    TemperatureTint { temperature: f32, tint: f32 },
    /// One of the Color Effects add-on's.
    Addon(crate::addons::color::Adjust),
}

impl Adjust {
    /// Duotone, which maps a colour with its swatch link ([`ColorMap::apply_link`]).
    fn duotone(&self) -> Option<&Duotone> {
        match self {
            Adjust::Addon(crate::addons::color::Adjust::Duotone(d)) => Some(d),
            _ => None,
        }
    }
}

/// The colour adjustments of an effect list, composed in order.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorMap(Vec<Adjust>);

impl ColorMap {
    /// `self`, then `next`.
    pub fn then(&self, next: &ColorMap) -> ColorMap {
        ColorMap(self.0.iter().chain(&next.0).cloned().collect())
    }

    /// Is each adjustment at the values that leave every color as it is? An add-on's counts as one that
    /// changes some.
    pub fn changes_nothing(&self) -> bool {
        self.0.iter().all(Adjust::changes_nothing)
    }

    /// Adjust display (sRGB) components 0..1.
    pub fn apply_rgb(&self, rgb: [f32; 3]) -> [f32; 3] {
        apply_rgb(&self.0, rgb)
    }

    /// Adjust a colour, keeping its colour model (unchanged when the adjustments leave it as is).
    /// Duotone gives its inks' colour instead ([`Duotone`]).
    pub fn apply(&self, c: Color) -> Color {
        let (mut c, mut link, mut tint) = (c, None, 1.0);
        self.apply_link(&mut c, &mut link, &mut tint, &|_| None);
        c
    }

    /// Adjust a color with its swatch link and tint (`link`, `tint`) and return whether it changed.
    /// A color that changes loses its link, except when Duotone uses one tone of a document swatch
    /// (`swatches`, [`SwatchKinds`]). In that case, link to the swatch at the tone's tint.
    /// Each run between Duotones adjusts the display RGB values and converts the result back to
    /// the color's model, using the active CMYK profile for CMYK colors ([`Color::changed_as`]).
    pub fn apply_link(&self, c: &mut Color, link: &mut Option<String>, tint: &mut f32, swatches: &SwatchKinds) -> bool {
        let mut changed = false;
        let mut rest: &[Adjust] = &self.0;
        while !rest.is_empty() {
            let (run, after) = rest.split_at(rest.iter().position(|a| a.duotone().is_some()).unwrap_or(rest.len()));
            if !run.is_empty() {
                let rgb = c.to_rgb();
                let out = apply_rgb(run, rgb);
                let same = out.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 1e-6);
                let new = if same { *c } else { c.changed_as(rgb, out, |probe| apply_rgb(run, probe)) };
                // Keep the swatch link when the converted color is unchanged.
                if new != *c {
                    *c = new;
                    *link = None;
                    *tint = 1.0;
                    changed = true;
                }
            }
            let Some((duotone, tail)) = after.split_first() else { break };
            if let Some(d) = duotone.duotone() {
                changed |= d.map_link(c, link, tint, swatches);
            }
            rest = tail;
        }
        changed
    }

    /// Adjust an 8-bit sRGB pixel.
    pub fn apply_rgb8(&self, [r, g, b]: [u8; 3]) -> [u8; 3] {
        let out = self.apply_rgb([r, g, b].map(|v| v as f32 / 255.0));
        out.map(|v| (v * 255.0).round() as u8)
    }
}

/// Display (sRGB) components 0..1 through `adjustments`, in order.
fn apply_rgb(adjustments: &[Adjust], rgb: [f32; 3]) -> [f32; 3] {
    adjustments.iter().fold(rgb, |c, a| a.apply(c).map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }))
}

/// The visible colour adjustments of `effects` as one map, `None` when there are none.
pub fn color_map(effects: &[Effect]) -> Option<ColorMap> {
    let v: Vec<Adjust> =
        effects.iter().filter(|e| visible_adjustment(e)).filter_map(|e| Adjust::parse(&e.id, &merged_params(&e.id, &e.params))).collect();
    (!v.is_empty()).then_some(ColorMap(v))
}

/// A parameter in -100..100 as -1..1.
fn amount(p: &Value, key: &str) -> f32 {
    (num(p, key, 0.0).clamp(-100.0, 100.0) / 100.0) as f32
}

/// A level 0..255 as 0..1.
fn level(p: &Value, key: &str, default: f64) -> f32 {
    (num(p, key, default).clamp(0.0, 255.0) / 255.0) as f32
}

impl Adjust {
    /// [`ColorMap::changes_nothing`] for one adjustment.
    fn changes_nothing(&self) -> bool {
        match self {
            Adjust::BrightnessContrast { brightness, contrast } => *brightness == 0.0 && *contrast == 0.0,
            Adjust::Tone { lut, .. } => lut.iter().enumerate().all(|(i, v)| (v - i as f32 / (LUT - 1) as f32).abs() < 1e-6),
            Adjust::HueSaturation { hue, saturation, lightness, colorize } => {
                !colorize && hue.rem_euclid(360.0) == 0.0 && *saturation == 0.0 && *lightness == 0.0
            }
            Adjust::ShiftToColor { amount, .. } => *amount == 0.0,
            Adjust::TemperatureTint { temperature, tint } => *temperature == 0.0 && *tint == 0.0,
            Adjust::Addon(_) => false,
        }
    }

    fn parse(id: &str, p: &Value) -> Option<Self> {
        Some(match id {
            "adjust.brightnessContrast" => Adjust::BrightnessContrast { brightness: amount(p, "brightness"), contrast: amount(p, "contrast") },
            "adjust.levels" => {
                let (ib, iw) = (level(p, "inputBlack", 0.0), level(p, "inputWhite", 255.0));
                let (ob, ow) = (level(p, "outputBlack", 0.0), level(p, "outputWhite", 255.0));
                let gamma = num(p, "gamma", 1.0).clamp(0.1, 10.0) as f32;
                let f = |x: f32| {
                    let t = if iw > ib {
                        ((x - ib) / (iw - ib)).clamp(0.0, 1.0)
                    } else if x >= ib {
                        1.0
                    } else {
                        0.0
                    };
                    ob + t.powf(1.0 / gamma) * (ow - ob)
                };
                Adjust::Tone { channel: Channel::of(p), lut: sample(f) }
            }
            "adjust.curves" => {
                let pts = curve_points(p.get("points"));
                Adjust::Tone { channel: Channel::of(p), lut: sample(|x| curve_at(&pts, x)) }
            }
            "adjust.hueSaturation" => Adjust::HueSaturation {
                hue: num(p, "hue", 0.0).clamp(-360.0, 360.0) as f32,
                saturation: amount(p, "saturation"),
                lightness: amount(p, "lightness"),
                colorize: flag(p, "colorize", false),
            },
            "adjust.shiftToColor" => Adjust::ShiftToColor {
                target: color_param(p, Color::rgb(1.0, 0.5, 0.0)).to_rgb(),
                amount: (num(p, "amount", 50.0).clamp(0.0, 100.0) / 100.0) as f32,
                preserve: flag(p, "preserveLightness", true),
            },
            "adjust.temperatureTint" => Adjust::TemperatureTint { temperature: amount(p, "temperature"), tint: amount(p, "tint") },
            _ => Adjust::Addon(crate::addons::color::Adjust::parse(id, p)?),
        })
    }

    fn apply(&self, [r, g, b]: [f32; 3]) -> [f32; 3] {
        match self {
            Adjust::BrightnessContrast { brightness, contrast } => {
                // Brightness bends the tones (black and white stay), contrast spreads them from the middle.
                let gamma = 2f32.powf(-brightness);
                let k = if *contrast >= 0.0 { 1.0 / (1.0 - contrast * 0.99) } else { 1.0 + contrast };
                [r, g, b].map(|v| (v.clamp(0.0, 1.0).powf(gamma) - 0.5) * k + 0.5)
            }
            Adjust::Tone { channel, lut } => {
                let f = |v: f32| lookup(lut, v);
                match channel {
                    Channel::All => [f(r), f(g), f(b)],
                    Channel::One(i) => {
                        let mut c = [r, g, b];
                        if let Some(v) = c.get_mut(*i) {
                            *v = f(*v);
                        }
                        c
                    }
                }
            }
            Adjust::HueSaturation { hue, saturation, lightness, colorize } => {
                let [h, s, l] = to_hsl([r, g, b]);
                let (h, s) = if *colorize {
                    (hue.rem_euclid(360.0), (saturation + 1.0) / 2.0)
                } else {
                    let s = if *saturation >= 0.0 { s / (1.0 - saturation * 0.99) } else { s * (1.0 + saturation) };
                    ((h + hue).rem_euclid(360.0), s)
                };
                let l = if *lightness >= 0.0 { l + (1.0 - l) * lightness } else { l * (1.0 + lightness) };
                from_hsl([h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)])
            }
            Adjust::ShiftToColor { target, amount, preserve } => {
                let to = if *preserve {
                    let [th, ts, _] = to_hsl(*target);
                    from_hsl([th, ts, to_hsl([r, g, b])[2]])
                } else {
                    *target
                };
                let mix = |a: f32, b: f32| a + (b - a) * amount;
                [mix(r, to[0]), mix(g, to[1]), mix(b, to[2])]
            }
            Adjust::TemperatureTint { temperature, tint } => {
                let (t, m) = (temperature * 0.3, tint * 0.3);
                [r * (1.0 + t), g * (1.0 - m), b * (1.0 - t)]
            }
            Adjust::Addon(a) => a.apply([r, g, b]),
        }
    }
}

/// `f` sampled at [`LUT`] inputs 0..1.
pub(crate) fn sample(f: impl Fn(f32) -> f32) -> Arc<[f32]> {
    (0..LUT).map(|i| f(i as f32 / (LUT - 1) as f32).clamp(0.0, 1.0)).collect()
}

/// The tone curve `lut` at `v` (linear between samples).
pub(crate) fn lookup(lut: &[f32], v: f32) -> f32 {
    let x = v.clamp(0.0, 1.0) * (LUT - 1) as f32;
    let i = (x.floor() as usize).min(LUT - 2);
    let (a, b) = (lut.get(i).copied().unwrap_or(v), lut.get(i + 1).copied().unwrap_or(v));
    a + (b - a) * (x - i as f32)
}

/// The maximum number of points read from the Curves parameter.
pub const CURVE_POINT_LIMIT: usize = 256;

/// Curves' points (0..1 each, sorted by input, one per input) from its `points` parameter:
/// `"x,y x,y …"` or `[[x, y], …]` in 0..255. Fewer than two normalized points give the identity line.
pub fn curve_points(v: Option<&Value>) -> Vec<(f32, f32)> {
    curve_points_on(v, 255.0, CURVE_POINT_LIMIT)
}

/// [`curve_points`] on a scale of 0..`max`, reading at most `cap` points.
pub fn curve_points_on(v: Option<&Value>, max: f64, cap: usize) -> Vec<(f32, f32)> {
    let pts = normalized_curve_points(v, max, cap);
    if pts.len() < 2 { vec![(0.0, 0.0), (1.0, 1.0)] } else { pts }
}

/// Reads up to `cap` finite points on the given scale, clamps them to 0..1, and sorts and deduplicates by input.
/// The scale maximum `max` must be positive and finite.
pub fn normalized_curve_points(v: Option<&Value>, max: f64, cap: usize) -> Vec<(f32, f32)> {
    let mut pts: Vec<(f64, f64)> = match v {
        Some(Value::String(s)) => s
            .split(|c: char| c.is_whitespace() || c == ';')
            .filter_map(|pair| {
                let (x, y) = pair.split_once(',')?;
                Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
            })
            .collect(),
        Some(Value::Array(a)) => a.iter().filter_map(|xy| Some((xy.get(0)?.as_f64()?, xy.get(1)?.as_f64()?))).collect(),
        _ => vec![],
    };
    pts.retain(|(x, y)| x.is_finite() && y.is_finite());
    pts.truncate(cap);
    let unit = |v: f64| (v.clamp(0.0, max) / max) as f32;
    let mut pts: Vec<(f32, f32)> = pts.into_iter().map(|(x, y)| (unit(x), unit(y))).collect();
    pts.sort_by(|a, b| a.0.total_cmp(&b.0));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
    pts
}

/// Curves' curve through `pts` ([`curve_points`]) at `x` (0..1): a monotone cubic, flat beyond
/// the end points.
pub fn curve_at(pts: &[(f32, f32)], x: f32) -> f32 {
    let (Some(&first), Some(&last)) = (pts.first(), pts.last()) else { return x };
    if x <= first.0 {
        return first.1;
    }
    if x >= last.0 {
        return last.1;
    }
    let n = pts.len();
    let slope = |i: usize| -> f32 {
        match (pts.get(i), pts.get(i + 1)) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1 - a.1) / (b.0 - a.0),
            _ => 0.0,
        }
    };
    // Tangents: the harmonic mean of the neighbouring slopes, zero at extrema, so the curve never
    // overshoots its points.
    let tangent = |i: usize| -> f32 {
        if i == 0 {
            return slope(0);
        }
        if i + 1 >= n {
            return slope(n - 2);
        }
        let (a, b) = (slope(i - 1), slope(i));
        if a * b <= 0.0 { 0.0 } else { 2.0 * a * b / (a + b) }
    };
    let k = pts.windows(2).position(|w| x >= w[0].0 && x <= w[1].0).unwrap_or(0);
    let (Some(&(x0, y0)), Some(&(x1, y1))) = (pts.get(k), pts.get(k + 1)) else { return x };
    let h = x1 - x0;
    if h <= 0.0 {
        return y0;
    }
    let t = (x - x0) / h;
    let (m0, m1) = (tangent(k) * h, tangent(k + 1) * h);
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * m0 + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * m1
}

/// HSL with hue in degrees, saturation and lightness 0..1.
fn to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= 1e-6 {
        return [0.0, 0.0, l];
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h * 60.0, s, l]
}

fn from_hsl([h, s, l]: [f32; 3]) -> [f32; 3] {
    if s <= 0.0 {
        return [l; 3];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let h = h / 360.0;
    [hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0)]
}

/// Takes an image key, a color map, and the object's embedded profile flag.
/// Returns the recolored image key, or `None` to keep the image as it is.
pub type ImageHook<'a> = dyn FnMut(&str, &ColorMap, bool) -> Option<String> + 'a;

/// The live visitor: every colour through `map` (paints with their swatch links, the document's
/// swatches being `swatches`), images through the hook. With `embed`, a linked image that is recolored
/// loses its link: the new pixels are not its file's. `has_image` is as for [`adjust`].
struct Live<'a, 'b> {
    map: &'a ColorMap,
    swatches: &'a SwatchKinds<'b>,
    images: &'a mut ImageHook<'b>,
    has_image: &'a dyn Fn(&str) -> bool,
    embed: bool,
}

/// `p`'s colours through `map` with their swatch links ([`ColorMap::apply_link`]).
fn map_paint(p: &mut Paint, map: &ColorMap, swatches: &SwatchKinds) -> bool {
    replace_links(p, &|c, link, tint| map.apply_link(c, link, tint, swatches))
}

/// `p`'s colors through `map`, with the swatches of `doc`.
pub(crate) fn recolor_paint(doc: Option<&Document>, p: &mut Paint, map: &ColorMap) {
    map_paint(p, map, &|name| doc.and_then(|d| crate::addons::duotone::swatch_kind(d, name)));
}

impl ColorVisitor for Live<'_, '_> {
    fn paint(&mut self, p: &mut Paint) -> bool {
        map_paint(p, self.map, self.swatches)
    }
    fn color(&mut self, c: Color) -> Color {
        self.map.apply(c)
    }
    fn type_paths(&self) -> bool {
        true
    }
    fn image(&mut self, key: &str, embedded_profile: bool, _masked: bool) -> Option<String> {
        (self.images)(key, self.map, embedded_profile)
    }
    fn linked_image(&mut self, im: &mut vectorcraft_doc::ImageObject, embedded_profile: bool) -> Option<String> {
        let key = (self.images)(&im.key, self.map, embedded_profile)?;
        if self.embed {
            im.link = None;
        }
        Some(key)
    }
    /// The masked pixels, recolored, become the image's own, without the mask, so the colors the mask hides stay
    /// hidden. They link to no file, as [`Document::shown_image`] draws them. An image whose mask hides nothing
    /// or whose masked pixels the document does not hold is drawn from its own pixels, and recolored from those.
    /// One that keeps its colors keeps its key, its link and its mask.
    fn masked_image(&mut self, n: &mut Node) -> Option<bool> {
        let source = recolored_key(n, self.has_image)?;
        let unlink = self.embed || matches!(&n.kind, NodeKind::Image(im) if im.key != source);
        let Some(key) = (self.images)(source, self.map, n.extras().embedded_profile) else { return Some(false) };
        if let NodeKind::Image(im) = &mut n.kind {
            im.key = key;
            if unlink {
                im.link = None;
            }
        }
        n.extras_mut().color_mask = None;
        Some(true)
    }
}

/// `n` with the colour adjustments in it applied, `None` when it has none: its members' first,
/// then those of its fills and strokes on their paints, then its own followed by `outer` (the
/// adjustments of an object `n` is the art of) on everything it paints, the crop marks that copies
/// in it carry excepted ([`crate::marks::keeping_marks`]). The adjustment effects are gone from the
/// result; images take the keys `images` gives, and linked ones keep their links. `swatches` tells the document's global and
/// spot swatches apart ([`crate::addons::duotone::swatch_kind`]).
/// `has_image` tells whether the document holds an image: an image whose color mask's pixels are
/// missing is recoloured from its own pixels, as it is drawn without the adjustment.
/// The symbol instances inside `n` keep their own adjustments, and get those of the objects around them
/// after their own ([`recolor_around_instances`]): drawing or baking such an instance applies them to its
/// symbol's art. Of their colors, only the paints of fills and strokes with adjustments change. The keys
/// of a blend that holds instances keep all their adjustments and get the outer ones in the same way, so
/// that each step mixes the paints of its keys before they are adjusted.
pub fn adjust(n: &Node, outer: &[Effect], swatches: &SwatchKinds, images: &mut ImageHook<'_>, has_image: &dyn Fn(&str) -> bool) -> Option<Node> {
    adjust_keeping_places(n, outer, swatches, images, has_image, Keep::default())
}

/// What [`adjust_keeping_places`] does besides recoloring.
#[derive(Clone, Copy, Default)]
struct Keep {
    /// Keep the adjustments it applies in their lists, hidden, so that the effects after them keep their
    /// places there.
    hide: bool,
    /// Take the link off each linked image it recolors ([`Live::embed`]).
    embed: bool,
    /// The object is a member of a blend, whose steps can show hidden ones.
    in_blend: bool,
    /// The running export leaves the object out.
    left_out: bool,
}

/// [`adjust`] with the options `keep`.
fn adjust_keeping_places(
    n: &Node,
    outer: &[Effect],
    swatches: &SwatchKinds,
    images: &mut ImageHook<'_>,
    has_image: &dyn Fn(&str) -> bool,
    keep: Keep,
) -> Option<Node> {
    let Keep { hide, embed, in_blend, left_out } = keep;
    let mut m: Option<Node> = None;
    let keeps_keys = matches!(n.kind, NodeKind::Blend { .. }) && holds_instance(n);
    if !keeps_keys && let Some(ch) = n.children() {
        let in_blend = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
        for (i, c) in ch.iter().enumerate() {
            let keep = Keep { in_blend, left_out: left_out || !in_blend && crate::bake::leaves_out_member(c), ..keep };
            let new = if matches!(c.kind, NodeKind::SymbolInstance { .. }) {
                // The adjustments of its top fill change the paint that stains it.
                let mut new = None;
                adjust_rows(c, &mut new, swatches, hide);
                new
            } else {
                adjust_keeping_places(c, &[], swatches, images, has_image, keep)
            };
            if let Some(new) = new
                && let Some(slot) = m.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
            {
                *slot = Arc::new(new);
            }
        }
    }
    adjust_type_frame(n, &mut m, swatches, hide);
    adjust_rows(n, &mut m, swatches, hide);
    let adjustments: Vec<Effect> = n.appearance.effects.iter().chain(outer).filter(|e| visible_adjustment(e)).cloned().collect();
    if let Some(map) = color_map(&adjustments) {
        let mm = m.get_or_insert_with(|| n.clone());
        take_off(&mut mm.appearance.effects, hide);
        if crate::bake::baking_for_export() {
            WRITTEN.set(Some(if left_out { HashSet::new() } else { written_images(mm, in_blend, has_image) }));
        }
        crate::marks::keeping_marks(mm, |mm| {
            recolor_around_instances(mm, &adjustments, &mut Live { map: &map, swatches, images, has_image, embed });
            recolor_gradient_art_in(mm, &mut |whole| {
                recolor_node(whole, Reach::ALL, &mut Live { map: &map, swatches, images, has_image, embed });
            });
        });
        WRITTEN.set(None);
    }
    m
}

/// Recolor `n` and its members through `live`, which has the map of `adjustments`. Each symbol instance
/// inside `n`, at any depth of its members, gets `adjustments` as effects after its own: recoloring its
/// appearance would change its stain alone and leave its symbol's art. So does each key of a blend that
/// holds an instance. A step has the effects of the nearer key and mixes the paints of both, so the paints
/// of every key stay as they are. Returns whether anything changed.
fn recolor_around_instances(n: &mut Node, adjustments: &[Effect], live: &mut Live<'_, '_>) -> bool {
    if !holds_instance(n) {
        return recolor_node(n, Reach::ALL, live) > 0;
    }
    let mut members = n.children_mut().map(std::mem::take).unwrap_or_default();
    recolor_node(n, Reach::ALL, live);
    let keys = matches!(n.kind, NodeKind::Blend { .. });
    for c in &mut members {
        if keys || matches!(c.kind, NodeKind::SymbolInstance { .. }) {
            Arc::make_mut(c).appearance.effects.extend_from_slice(adjustments);
            continue;
        }
        let mut recolored = (**c).clone();
        if recolor_around_instances(&mut recolored, adjustments, live) {
            *c = Arc::new(recolored);
        }
    }
    if let Some(slot) = n.children_mut() {
        *slot = members;
    }
    true
}

/// Does `n` hold a symbol instance, at any depth of its members?
fn holds_instance(n: &Node) -> bool {
    n.children().into_iter().flatten().any(|c| matches!(c.kind, NodeKind::SymbolInstance { .. }) || holds_instance(c))
}

/// `n`, an object of `d`, with the adjustments of its fills and strokes applied to their paints.
pub(crate) fn with_adjusted_rows<'a>(d: &Document, n: &'a Node) -> std::borrow::Cow<'a, Node> {
    rows_recolored(d, n).map_or(std::borrow::Cow::Borrowed(n), std::borrow::Cow::Owned)
}

/// `n`, the art that a 3D effect builds its solids from, with the color adjustments of its fills and
/// strokes and of its members applied, and with `own` also those of the object itself. `None` when it has
/// none of them. The adjustments of its fills and strokes stay in their lists, hidden, so that the other
/// effects there keep their places, and its own stay as they are. Swatches are those of `doc`. The art
/// holds no images to recolor.
pub(crate) fn solid_source_recolored(doc: Option<&Document>, n: &Node, own: bool) -> Option<Node> {
    let own = if own { color_map(&n.appearance.effects) } else { None };
    if own.is_none() && !holds_adjusted_rows(n) && !n.children().into_iter().flatten().any(|c| holds_adjustment(c)) {
        return None;
    }
    let swatches = |name: &str| doc.and_then(|d| crate::addons::duotone::swatch_kind(d, name));
    let mut m: Option<Node> = None;
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        if let Some(new) = member_recolored(doc, c)
            && let Some(slot) = m.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = Arc::new(new);
        }
    }
    adjust_rows(n, &mut m, &swatches, true);
    if let Some(map) = own {
        let images = &mut |_: &str, _: &ColorMap, _: bool| None;
        let changed = m.get_or_insert_with(|| n.clone());
        recolor_node(changed, Reach::ALL, &mut Live { map: &map, swatches: &swatches, images, has_image: &|_| false, embed: false });
        recolor_gradient_art_in(changed, &mut |whole| {
            recolor_node(whole, Reach::ALL, &mut Live { map: &map, swatches: &swatches, images, has_image: &|_| false, embed: false });
        });
    }
    m
}

/// Take the color adjustments off `effects`, or with `hide` keep them there hidden.
fn take_off(effects: &mut Vec<Effect>, hide: bool) {
    if hide {
        effects.iter_mut().filter(|e| is_adjustment(&e.id)).for_each(|e| e.visible = false);
    } else {
        effects.retain(|e| !is_adjustment(&e.id));
    }
}

/// `n`, plain art that a 3D effect builds solids from, with the color adjustments in it applied, its own
/// included. They stay in their lists, hidden, so that the other effects there keep their places. `None`
/// when it has none. Swatches are those of `doc`.
pub(crate) fn member_recolored(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let swatches = |name: &str| doc.and_then(|d| crate::addons::duotone::swatch_kind(d, name));
    adjust_keeping_places(n, &[], &swatches, &mut |_, _, _| None, &|_| false, Keep { hide: true, ..Keep::default() })
}

/// `n` with the color adjustments of its fills and strokes applied, or `None` when they have none.
pub(crate) fn rows_recolored(doc: &Document, n: &Node) -> Option<Node> {
    let mut m = None;
    adjust_rows(n, &mut m, &|name| crate::addons::duotone::swatch_kind(doc, name), false);
    m
}

/// Does a fill or stroke of `n` have a visible color adjustment?
fn holds_adjusted_rows(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| i.effects().iter().any(visible_adjustment))
}

/// Does `n` or an object in it have a visible color adjustment?
pub fn holds_adjustment(n: &Node) -> bool {
    has_adjustment(n) || n.children().into_iter().flatten().any(|c| holds_adjustment(c))
}

/// Hide the color adjustments of `n` and of the objects in it, those of fills, strokes and the frames or
/// paths of type included: for art in the ink of a print plate, whose adjustments belong to its source
/// colors. The art of opacity masks keeps its colors on a plate, and its adjustments.
pub fn hide_adjustments(n: &mut Node) {
    fn holds(n: &Node) -> bool {
        has_adjustment(n) || frame(n).is_some_and(adjusts) || n.children().into_iter().flatten().any(|c| holds(c))
    }
    fn frame(n: &Node) -> Option<&Appearance> {
        if let NodeKind::Text(text) = &n.kind { text.type_path_paint.as_deref() } else { None }
    }
    fn adjusts(a: &Appearance) -> bool {
        a.effects.iter().chain(a.items.iter().flat_map(AppearanceItem::effects)).any(visible_adjustment)
    }
    fn hide(a: &mut Appearance) {
        take_off(&mut a.effects, true);
        a.items.iter_mut().for_each(|item| take_off(item.effects_mut(), true));
    }
    if has_adjustment(n) {
        hide(&mut n.appearance);
    }
    if frame(n).is_some_and(adjusts)
        && let NodeKind::Text(text) = &mut n.kind
        && let Some(paint) = text.type_path_paint.as_deref_mut()
    {
        hide(paint);
    }
    for c in n.children_mut().into_iter().flatten() {
        if holds(c) {
            hide_adjustments(Arc::make_mut(c));
        }
    }
}

/// Apply row adjustments to the drawn paints and the paints kept for generated art. The adjustments are
/// then taken off the rows, or with `hide` stay there hidden.
fn adjust_rows(n: &Node, m: &mut Option<Node>, swatches: &SwatchKinds, hide: bool) {
    let top_fill = n.appearance.items.iter().rposition(|i| matches!(i, AppearanceItem::Fill(_)));
    for (i, item) in n.appearance.items.iter().enumerate() {
        let Some(map) = color_map(item.effects()) else { continue };
        let changed = m.get_or_insert_with(|| n.clone());
        // The top fill stains a symbol instance, whose brushed strokes take the stain from before a plate.
        if top_fill == Some(i)
            && let Some(stain) = changed.extras_if_any().and_then(|e| e.plate_stain.as_deref_mut())
        {
            map_paint(stain, &map, swatches);
        }
        if let Some(it) = changed.appearance.items.get_mut(i) {
            map_row(it, &map, swatches);
            take_off(it.effects_mut(), hide);
        }
        // The one fill or stroke of a piece that a clipping path cut follows the whole shape with its gradient.
        recolor_gradient_art(changed, &mut |whole| {
            whole.appearance.items.iter_mut().for_each(|item| map_row(item, &map, swatches));
        });
    }
}

/// Run `recolor` on the whole shape that the gradient of `n` follows
/// ([`vectorcraft_doc::NodeExtras::gradient_art`]), when `n` is a piece with one.
fn recolor_gradient_art(n: &mut Node, recolor: &mut dyn FnMut(&mut Node)) {
    if n.extras().gradient_art.is_some()
        && let Some(whole) = n.extras_mut().gradient_art.as_mut()
    {
        recolor(Arc::make_mut(whole));
    }
}

/// Run `recolor` on the whole shapes that the gradients in `n` follow ([`recolor_gradient_art`]).
fn recolor_gradient_art_in(n: &mut Node, recolor: &mut dyn FnMut(&mut Node)) {
    fn holds(n: &Node) -> bool {
        n.extras().gradient_art.is_some() || n.children().into_iter().flatten().any(|c| holds(c))
    }
    recolor_gradient_art(n, recolor);
    for c in n.children_mut().into_iter().flatten().filter(|c| holds(c)) {
        recolor_gradient_art_in(Arc::make_mut(c), recolor);
    }
}

/// The paint of a fill or stroke through `map`, with the paint that it had before separation, which
/// generated art can use.
fn map_row(item: &mut AppearanceItem, map: &ColorMap, swatches: &SwatchKinds) {
    map_paint(item.paint_mut(), map, swatches);
    let source = match item {
        AppearanceItem::Fill(fill) => &mut fill.plate_source,
        AppearanceItem::Stroke(stroke) => &mut stroke.plate_source,
    };
    if let Some(source) = source.as_deref_mut() {
        map_paint(source, map, swatches);
    }
}

/// Apply the adjustments of the frame or path of type `n`: those of its fills and strokes, then its own.
fn adjust_type_frame(n: &Node, m: &mut Option<Node>, swatches: &SwatchKinds, hide: bool) {
    let NodeKind::Text(text) = &n.kind else { return };
    let Some(frame) = text.type_path_paint.as_deref() else { return };
    let own = color_map(&frame.effects);
    if own.is_none() && !frame.items.iter().any(|item| color_map(item.effects()).is_some()) {
        return;
    }
    let NodeKind::Text(text) = &mut m.get_or_insert_with(|| n.clone()).kind else { return };
    let Some(frame) = text.type_path_paint.as_deref_mut() else { return };
    for item in &mut frame.items {
        if let Some(map) = color_map(item.effects()) {
            map_row(item, &map, swatches);
            take_off(item.effects_mut(), hide);
        }
        if let Some(map) = &own {
            map_row(item, map, swatches);
        }
    }
    if own.is_some() {
        take_off(&mut frame.effects, hide);
    }
}

/// Does `n` show art that [`recolor_node`] leaves as it is until effects make paths of it: a symbol
/// instance, a placed document or type with inline graphics, in its opacity masks included?
fn holds_unrecolored(n: &Node) -> bool {
    let mut found = false;
    walk_with_masks(n, &mut |n| {
        found |= matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_)) || has_inline_graphics(n);
    });
    found
}

/// Is `n` type with inline graphics?
pub(crate) fn has_inline_graphics(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
}

/// Does a 3D effect of `n` make shaded faces, whose colors depend on the light as well as on the paints? In
/// rendered mode it makes an image when eligible, which [`recolor_node`] leaves as it is.
fn shades_solids(doc: Option<&Document>, n: &Node) -> bool {
    crate::exports_three_d(n) && !crate::rendered::makes_image(doc, n)
}

/// Do the color adjustments of `n` recolor the shaded paths of its own 3D effect ([`shades_solids`]) or Vector
/// Bevel? The adjustments of its fills and strokes and of its members recolor those before they are shaded
/// ([`solid_source_recolored`], [`rows_recolored`]).
fn adjusts_shaded_paths(doc: Option<&Document>, n: &Node) -> bool {
    n.appearance.effects.iter().any(visible_adjustment) && (crate::has_vector_bevel(n) || shades_solids(doc, n))
}

/// Is `n` type with inline graphics, a placed document, or a live object that shows such art or a symbol
/// instance, and do geometry effects of its own make paths of that art? Type also becomes paths in
/// perspective, with a Pathfinder effect that combines its letters, and with geometry or raster effects on
/// its fills and strokes.
pub(crate) fn outlines_unrecolored(n: &Node) -> bool {
    let becomes_paths = match n.kind {
        NodeKind::Text(_) => crate::reshape::reshapes_for_drawing(n),
        NodeKind::PlacedDocument(_) => crate::has_geometry(&n.appearance.effects),
        _ => vectorcraft_doc::live::is_live(n) && crate::has_geometry(&n.appearance.effects),
    };
    becomes_paths && holds_unrecolored(n)
}

/// Do the color adjustments of `n` recolor the art that its effects make, as the canvas draws it
/// ([`adjust_evaluated_art`])? They do for an object with a 3D effect or Vector Bevel of its own
/// ([`adjusts_shaded_paths`]), and for type, placed documents and live objects that their effects or
/// perspective make paths of, with art that [`recolor_node`] leaves as it is ([`outlines_unrecolored`]).
/// The dots of a Vector Halftone have the colors of the recolored object.
///
/// The art of the geometry and Pathfinder effects of group or layer `n` holds what the effects make of the
/// symbol instances in `n`, which [`recolor_node`] leaves as they are, and a Pathfinder effect combines the
/// members by their own colors. Transform effects alone move the recolored members, whose type can then stay
/// type. They move evaluated art, which the adjustments then recolor, when `n` holds one of these at any
/// depth: a group or layer with a Pathfinder or reshaping effect, type with inline graphics, a symbol instance
/// or placed document that its own geometry effects turn into paths, an instance, a placed document or an
/// inline graphic in an envelope, in a live object with a reshaping effect or in a distorted Repeater whose
/// boundary has one, or an object with a 3D effect showing such art. These count beside a member that makes a
/// Rendered 3D image too, whose colors then stay, as on the canvas. Shaded 3D faces also defer the
/// adjustment when no member at any depth makes a Rendered 3D image. A member with a Vector Bevel is
/// recolored first: its bevel is made after the effects around it. The members are recolored all the same
/// in a group whose copies carry Crop Marks and can keep type as type: the marks above such copies are not
/// told apart from the art, and would take the adjustments.
///
/// Without a document, only a later path-only effect identifies a Rendered fallback, and an instance whose
/// Transform effects ask for more copies than an image can have places none.
pub fn adjusts_evaluated_art(doc: Option<&Document>, n: &Node) -> bool {
    /// Is `n` a group or layer with an effect that combines its members or reshapes the instances in it?
    fn reshapes(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
            && (crate::has_pathfinder(n) || crate::group::reaches_instances(&n.appearance.effects))
    }
    /// Is `n` type with inline graphics, a placed document that its own geometry effects turn into paths, or a
    /// symbol instance that they, or those of its active fill or stroke, turn into paths when the objects
    /// around it give it the places `around`? An instance whose Transform effects place its Rasterize image
    /// stays one.
    fn becomes_paths(doc: Option<&Document>, n: &Node, around: Spread) -> bool {
        match n.kind {
            NodeKind::SymbolInstance { .. } => crate::reshape::has_own_effects_art(n) && !crate::member_images::may_place_own_images(doc, n, around),
            NodeKind::PlacedDocument(_) => crate::has_geometry(&n.appearance.effects),
            _ => has_inline_graphics(n),
        }
    }
    /// Is `n` a solid that shows art which [`recolor_node`] leaves as it is, or a live object that reshapes such art?
    fn reshapes_shown(n: &Node) -> bool {
        let reshapes_live = || {
            matches!(n.kind, NodeKind::Envelope { .. })
                || crate::group::reaches_instances(&n.appearance.effects)
                || crate::reshape::boundary_effects(n).is_some_and(crate::group::reaches_instances)
        };
        let solid = crate::has_solid(n) || crate::has_revolve(n);
        (solid || vectorcraft_doc::live::is_live(n) && reshapes_live()) && holds_unrecolored(n)
    }
    /// What the 3D effects of the members seen so far draw, until one makes a Rendered image.
    #[derive(Default)]
    struct Solids {
        shaded: bool,
        rendered: bool,
    }
    /// Does `n`, with the places `around` that the objects around it give it, hold such an object?
    /// When it does not, `solids` tells what the 3D effects in it draw, at any depth.
    fn holds_reshaped(doc: Option<&Document>, n: &Node, around: Spread, solids: &mut Solids) -> bool {
        // An instance in a live object places no images.
        let around = if vectorcraft_doc::live::is_live(n) { Spread::MANY } else { around.in_group(n) };
        n.children().into_iter().flatten().any(|c| {
            if reshapes(c) || becomes_paths(doc, c, around) || reshapes_shown(c) {
                return true;
            }
            if !solids.rendered && crate::exports_three_d(c) {
                solids.rendered = crate::rendered::makes_image(doc, c);
                solids.shaded |= !solids.rendered;
            }
            holds_reshaped(doc, c, around, solids)
        })
    }
    let moves_reshaped = || {
        let mut solids = Solids::default();
        matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
            && crate::has_geometry(&n.appearance.effects)
            && !(crate::marks::has_carried_crop_marks(n) && crate::bake::may_keep_moved_type(n))
            && (holds_reshaped(doc, n, Spread::ONE, &mut solids) || (solids.shaded && !solids.rendered))
    };
    if !has_adjustment(n) || crate::addons::halftone::has_halftone(n) {
        return false;
    }
    if crate::has_solid(n) || crate::has_revolve(n) || crate::has_vector_bevel(n) {
        return adjusts_shaded_paths(doc, n);
    }
    reshapes(n) || moves_reshaped() || outlines_unrecolored(n)
}

/// Does group or layer `n` move symbol instances whose Transform effects place their Rasterize images
/// ([`crate::member_images::may_place_own_images`])? The canvas keeps those instances and recolors what
/// they draw, so when the color adjustments of `n` recolor its evaluated art
/// ([`adjusts_evaluated_art`]), the art to recolor is that of [`crate::drawn_container`].
pub(crate) fn moves_placed_instances(doc: Option<&Document>, n: &Node) -> bool {
    /// Does `n`, with the places `around` that the objects around it give it, hold such an instance outside
    /// live objects?
    fn holds_placed(doc: Option<&Document>, n: &Node, around: Spread) -> bool {
        if vectorcraft_doc::live::is_live(n) {
            return false;
        }
        let around = around.in_group(n);
        let placed = |c: &Node| matches!(c.kind, NodeKind::SymbolInstance { .. }) && crate::member_images::may_place_own_images(doc, c, around);
        n.children().into_iter().flatten().any(|c| placed(c) || holds_placed(doc, c, around))
    }
    !crate::has_pathfinder(n) && !crate::group::reaches_instances(&n.appearance.effects) && holds_placed(doc, n, Spread::ONE)
}

/// The art that the effects of group or layer `n` make of it ([`crate::evaluate_container`]), for
/// [`adjust_evaluated_art`] when [`adjusts_evaluated_art`] is true. A symbol instance whose Transform
/// effects place its Rasterize image then stays an instance in the art, as on the canvas
/// ([`crate::drawn_container`]), and takes the color adjustments with the rest of the art.
pub fn evaluate_to_adjust(doc: Option<&Document>, n: &Node) -> Option<Node> {
    let placing = moves_placed_instances(doc, n) && adjusts_evaluated_art(doc, n);
    if placing { crate::drawn_container(doc, n) } else { crate::evaluate_container(doc, n) }
}

/// `art`, what the effects of `n` make of it, with the visible color adjustments of `n` itself in place of
/// those that evaluation left on it.
pub(crate) fn with_adjustments_of(n: &Node, mut art: Node) -> Node {
    art.appearance.effects.retain(|e| !is_adjustment(&e.id));
    let own: Vec<Effect> = n.appearance.effects.iter().filter(|e| visible_adjustment(e)).cloned().collect();
    art.appearance.effects.splice(0..0, own);
    art
}

/// `art`, what the effects of `n` make of it, recolored for a document: by the color adjustments in it and
/// then by those of `n` ([`adjusts_evaluated_art`], [`adjust_in_document`]). The copies of an image in it
/// share one recolored image.
pub fn adjust_evaluated_art(d: &mut Document, n: &Node, art: Node) -> Node {
    let art = with_adjustments_of(n, art);
    sharing_recolored_images(|| adjust_in_document(d, &art, None)).unwrap_or(art)
}

/// The keys of the masked pixels of the color masks in `n` and its members.
fn color_mask_keys<'a>(n: &'a Node, out: &mut Vec<&'a str>) {
    out.extend(Document::color_mask_of(n).map(|m| m.key.as_str()));
    for c in n.children().into_iter().flatten() {
        color_mask_keys(c, out);
    }
}

/// [`adjust`] for export and Expand Appearance: recoloured images become new embedded images in
/// `d` (named by their content). A linked image keeps its link in the document and gives its copy here
/// none. One of which only the preview is loaded keeps its colors, so that no preview takes its file's
/// place. A symbol instance stands for its symbol's art: `symbol_art`
/// when given, otherwise the symbol's art with the instance's own appearance changes, stained by
/// the instance's fill ([`vectorcraft_doc::symbol_overrides::instance_art`]).
pub fn adjust_in_document(d: &mut Document, n: &Node, symbol_art: Option<Node>) -> Option<Node> {
    adjust_noting_images(d, n, symbol_art, &mut |_| {})
}

/// `source` with `map` applied to the color each pixel is drawn in. That of a CMYK image is the one the
/// working CMYK profile gives its inks, or with `embedded` the profile in the image. `None` when nothing
/// changes or the image can't be read.
fn recolored_blob(source: &ImageBlob, map: &ColorMap, embedded: bool) -> Option<ImageBlob> {
    if !source.is_cmyk() {
        return source.map_rgb(|rgb| map.apply_rgb8(rgb));
    }
    source.map_colors(embedded, |ink| {
        let [r, g, b, _] = ink.to_rgba8(1.0);
        let shown = [r, g, b];
        let out = map.apply_rgb8(shown);
        if out == shown { ink } else { Color::from_display_rgb(out.map(|v| f32::from(v) / 255.0)) }
    })
}

/// The warning when a color adjustment was left out of a linked image output as its preview
/// ([`adjustments_left_out`]).
pub const ADJUSTMENTS_LEFT_OUT: &str =
    "color adjustments are missing from linked images output as their previews: their files aren't loaded (relink or update them)";
/// The warning when recoloring an image dropped its spot channels ([`spot_plates_recolored`]).
pub const SPOT_PLATES_RECOLORED: &str = "images with spot channels lost them to a color adjustment: their spot inks were recolored as process colors";

thread_local! {
    static ADJUSTMENTS_LOST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The images that count as written while an object is adjusted for an export ([`written_images`]). `None`
    /// otherwise: each counts.
    // Not carried: one adjustment sets it and reads it, on one thread.
    static WRITTEN: std::cell::RefCell<Option<HashSet<String>>> = const { std::cell::RefCell::new(None) };
    static SPOT_PLATES_LOST: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The counts of [`adjustments_left_out`] and [`spot_plates_recolored`].
pub fn adjusted_image_counts() -> (u64, u64) {
    (ADJUSTMENTS_LOST.get(), SPOT_PLATES_LOST.get())
}

/// Put back counts that [`adjusted_image_counts`] gave, when the art made since then is discarded.
pub fn restore_adjusted_image_counts((left_out, recolored): (u64, u64)) {
    ADJUSTMENTS_LOST.set(left_out);
    SPOT_PLATES_LOST.set(recolored);
}

/// The key of the pixels that recoloring image `n` changes ([`recolor_node`]): the masked pixels when `n` has a
/// color mask made from its own pixels, which `has_image` finds, and its own pixels otherwise. `None` for an image
/// that keeps its pixels, as a colorized one and one that holds its own do, and for any other object.
fn recolored_key<'a>(n: &'a Node, has_image: &dyn Fn(&str) -> bool) -> Option<&'a str> {
    let NodeKind::Image(im) = &n.kind else { return None };
    if n.extras().colorize.is_some() || im.pixels.is_some() {
        return None;
    }
    let masked = Document::color_mask_of(n).filter(|m| m.made_for(im) && m.key != im.key && has_image(&m.key));
    Some(masked.map_or(im.key.as_str(), |m| m.key.as_str()))
}

/// The keys of the pixels that an adjustment of `n` recolors ([`recolored_key`]), without those that only images
/// show which the running export leaves out ([`crate::bake::leaves_out_member`]). `n` itself counts. The keys of a
/// blend that holds symbol instances get the adjustment as an effect of their own ([`recolor_around_instances`]),
/// so their images don't count here. `in_blend` is as in [`Keep`], `has_image` as for [`adjust`].
fn written_images(n: &Node, in_blend: bool, has_image: &dyn Fn(&str) -> bool) -> HashSet<String> {
    fn add(n: &Node, in_blend: bool, has_image: &dyn Fn(&str) -> bool, out: &mut HashSet<String>) {
        out.extend(recolored_key(n, has_image).map(str::to_owned));
        if matches!(n.kind, NodeKind::Blend { .. }) && holds_instance(n) {
            return;
        }
        // The steps of a blend can show its hidden members.
        let in_blend = vectorcraft_doc::live::shows_hidden_members(n, in_blend);
        for c in n.children().into_iter().flatten().filter(|c| in_blend || !crate::bake::leaves_out_member(c)) {
            add(c, in_blend, has_image, out);
        }
    }
    let mut out = HashSet::new();
    add(n, in_blend, has_image, &mut out);
    out
}

/// How many times [`adjust_in_document`] has left an image of which only the preview is loaded in the
/// colors of that preview on this thread, though an adjustment changes them. The missing-file
/// placeholders, which no adjustment changes, are not counted, and neither are images that an export leaves
/// out. An output compares the count before and
/// after it bakes ([`ADJUSTMENTS_LEFT_OUT`]).
pub fn adjustments_left_out() -> u64 {
    ADJUSTMENTS_LOST.get()
}

/// How many times [`adjust_in_document`] has given an image with spot channels a recolored copy on this
/// thread, without the images that an export leaves out. The copies have no spot channels
/// ([`SPOT_PLATES_RECOLORED`]).
pub fn spot_plates_recolored() -> u64 {
    SPOT_PLATES_LOST.get()
}

/// [`adjust_in_document`] that calls `added` with the key of each image it adds to `d`: not with that
/// of a recolored copy that `d` had already.
pub(crate) fn adjust_noting_images(d: &mut Document, n: &Node, symbol_art: Option<Node>, added: &mut dyn FnMut(&str)) -> Option<Node> {
    let art;
    let src = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } if has_adjustment(n) => {
            let symbol = symbol_art
                .or_else(|| d.symbols.iter().find(|s| s.name == *symbol).map(|s| vectorcraft_doc::symbol_overrides::instance_art(&s.art, n)));
            art = crate::reshape::as_art(Some(d), n, symbol.as_ref())?;
            &art
        }
        // A Rendered solid recolors the plain art it is made from, including the art of symbol instances
        // and placed documents, using the swatches of that art.
        _ if holds_unrecolored(n) => {
            if let Some(mut source) = crate::rendered::recolored_export_source(d, n) {
                source.appearance.effects.retain(|e| !is_adjustment(&e.id));
                return Some(source);
            }
            n
        }
        _ => n,
    };
    let kinds = crate::addons::duotone::swatch_kinds(d);
    let mut masked = vec![];
    color_mask_keys(src, &mut masked);
    masked.retain(|k| d.images.contains_key(*k));
    let color_mode = d.color_mode;
    let recolored = RECOLORED.get();
    // An image that several objects show counts for those that are adjusted now and written.
    let counts = |key: &str| crate::bake::counts_losses() && WRITTEN.with_borrow(|w| w.as_ref().is_none_or(|w| w.contains(key)));
    let mut hook = |key: &str, map: &ColorMap, embedded: bool| -> Option<String> {
        let source = d.images.get(key)?;
        if source.is_proxy() {
            if !source.is_missing_placeholder() && counts(key) && changes_preview(source, key, map) {
                ADJUSTMENTS_LOST.set(ADJUSTMENTS_LOST.get().wrapping_add(1));
            }
            return None;
        }
        let from = source.bytes.clone();
        let note_plates = |source: &ImageBlob| {
            if !source.spot_plates().is_empty() && counts(key) {
                SPOT_PLATES_LOST.set(SPOT_PLATES_LOST.get().wrapping_add(1));
            }
        };
        // CMYK images use the embedded profile when requested in a non-CMYK document.
        let own_profile = embedded && color_mode != ColorMode::Cmyk && source.is_cmyk();
        if let Some((_, _, copy)) = shared_copy(&from, map, own_profile).filter(|(_, _, k)| k.as_ref().is_none_or(|k| d.images.contains_key(k))) {
            if copy.is_some() {
                note_plates(source);
            }
            return copy;
        }
        // Only an image that is made takes from the allowance.
        if crate::render_allowance::is_active() {
            let pixels = vectorcraft_doc::header_size(&source.bytes).map_or(0, |(w, h)| u64::from(w) * u64::from(h));
            if !crate::render_allowance::take_image(pixels) {
                return None;
            }
        }
        let blob = recolored_blob(source, map, own_profile);
        if blob.is_some() {
            note_plates(source);
        }
        let k = blob.as_ref().map(|b| b.content_key());
        share_copy(&from, map, own_profile, k.as_ref());
        let (blob, k) = blob.zip(k)?;
        let to = &d
            .images
            .entry(k.clone())
            .or_insert_with(|| {
                added(&k);
                blob
            })
            .bytes;
        if let Some(each) = recolored {
            each(&from, to);
        }
        Some(k)
    };
    // Placements with the same adjustments and profile choice can share a recolored copy.
    let keep = Keep { hide: false, embed: true, in_blend: crate::bake::in_blend(), left_out: false };
    sharing_recolored_images(|| adjust_keeping_places(src, &[], &|name| kinds.get(name).copied(), &mut hook, &|key| masked.contains(&key), keep))
}

/// Maximum number of recent copies cached per image.
const MAX_SHARED_COPIES_PER_IMAGE: usize = 64;

/// The adjustments, whether the embedded profile is used, and the copy's name if one was made.
type SharedCopy = (ColorMap, bool, Option<String>);

/// The encoded bytes of an embedded image and its recent copies in insertion order.
type SharedCopies = (Arc<Vec<u8>>, VecDeque<SharedCopy>);

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The cache for the outermost [`sharing_recolored_images`] call, keyed by the address of each
    /// image's encoded bytes. Each entry holds those bytes.
    static SHARED: std::cell::RefCell<Option<HashMap<*const Vec<u8>, SharedCopies>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` with a cache of recent recolorings from [`adjust_in_document`]. Nearby steps of a blend
/// can reuse copies with the same adjustments and profile choice. Evicted copies can be recolored
/// again.
pub(crate) fn sharing_recolored_images<R>(f: impl FnOnce() -> R) -> R {
    struct End(bool);
    impl Drop for End {
        fn drop(&mut self) {
            if self.0 {
                SHARED.set(None);
            }
        }
    }
    let _end = End(SHARED.with_borrow_mut(|shared| shared.is_none() && shared.insert(HashMap::new()).is_empty()));
    f()
}

/// Finds the newest cached entry for `bytes` with matching adjustments and profile choice.
fn shared_copy(bytes: &Arc<Vec<u8>>, map: &ColorMap, own_profile: bool) -> Option<SharedCopy> {
    SHARED.with_borrow(|shared| {
        shared.as_ref()?.get(&Arc::as_ptr(bytes))?.1.iter().rev().find(|(with, profile, _)| with == map && *profile == own_profile).cloned()
    })
}

/// Whether `map` changes `preview`, the preview that stands for the pixels of linked image `key`. The places of
/// an image share the answer as they share its copies, `key` itself standing for a change: a preview is a PNG
/// without a CMYK profile, so no copy is made from those bytes with that choice.
fn changes_preview(preview: &ImageBlob, key: &str, map: &ColorMap) -> bool {
    if let Some((_, _, changed)) = shared_copy(&preview.bytes, map, true) {
        return changed.is_some();
    }
    let changed = preview.map_rgb(|rgb| map.apply_rgb8(rgb)).is_some();
    share_copy(&preview.bytes, map, true, changed.then(|| key.to_owned()).as_ref());
    changed
}

/// Drops the cached copies of the image in `bytes`, which releases its bytes.
pub(crate) fn forget_shared_copies(bytes: &Arc<Vec<u8>>) {
    SHARED.with_borrow_mut(|shared| {
        if let Some(shared) = shared {
            shared.remove(&Arc::as_ptr(bytes));
        }
    });
}

/// Caches the copy of `bytes` made with `map` and the chosen profile, evicting the oldest entry
/// when the cache is full for this image.
fn share_copy(bytes: &Arc<Vec<u8>>, map: &ColorMap, own_profile: bool, copy: Option<&String>) {
    SHARED.with_borrow_mut(|shared| {
        if let Some(shared) = shared {
            let (_, copies) = shared.entry(Arc::as_ptr(bytes)).or_insert_with(|| (bytes.clone(), VecDeque::new()));
            if copies.len() == MAX_SHARED_COPIES_PER_IMAGE {
                copies.pop_front();
            }
            copies.push_back((map.clone(), own_profile, copy.cloned()));
        }
    });
}

/// What [`with_recolored_images`] calls with the encoded bytes of an embedded image and of its
/// recolored copy.
pub type RecoloredImage = fn(&Arc<Vec<u8>>, &Arc<Vec<u8>>);

thread_local! {
    static RECOLORED: std::cell::Cell<Option<RecoloredImage>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` while [`adjust_in_document`] calls `each` on this thread with the encoded bytes of
/// every embedded image it recolors and those of the recolored copy it puts in the document, once in each
/// call for an image, adjustment, and profile choice.
pub fn with_recolored_images<R>(each: RecoloredImage, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<RecoloredImage>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RECOLORED.set(self.0);
        }
    }
    let _restore = Restore(RECOLORED.replace(Some(each)));
    f()
}

/// What [`with_recolored_images`] set on this thread, for [`crate::carry`].
pub(crate) fn recolored_images() -> Option<RecoloredImage> {
    RECOLORED.get()
}

/// Calls `each` for recolored images on this thread ([`recolored_images`]).
pub(crate) fn set_recolored_images(each: Option<RecoloredImage>) {
    RECOLORED.set(each);
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Point, Rect, shapes};
    use serde_json::json;
    use vectorcraft_doc::{Appearance, CharStyle, NodeId, TextKind, TextObject};

    fn map(id: &str, params: Value) -> ColorMap {
        color_map(&[Effect { id: id.into(), params, visible: true }]).unwrap()
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.01)
    }

    #[test]
    fn shared_copies_evict_the_oldest_copy_at_the_limit() {
        let bytes = Arc::new(Vec::new());
        let adjustment = |brightness| map("adjust.brightnessContrast", json!({"brightness": brightness}));
        sharing_recolored_images(|| {
            for brightness in 0..=MAX_SHARED_COPIES_PER_IMAGE {
                share_copy(&bytes, &adjustment(brightness), false, None);
            }
            assert!(shared_copy(&bytes, &adjustment(0), false).is_none());
            for brightness in 1..=MAX_SHARED_COPIES_PER_IMAGE {
                let map = adjustment(brightness);
                assert!(shared_copy(&bytes, &map, false).is_some());
                assert!(shared_copy(&bytes, &map, true).is_none());
            }
        });
    }

    #[test]
    fn neutral_settings_change_nothing() {
        for id in ADJUSTMENTS {
            let m = color_map(&[Effect { id: id.into(), params: json!({"amount": 0}), visible: true }]).unwrap();
            for c in [[0.2, 0.4, 0.6], [1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]] {
                assert!(close(m.apply_rgb(c), c), "{id} {c:?} → {:?}", m.apply_rgb(c));
            }
        }
        let cmyk = Color::cmyk(0.1, 0.2, 0.3, 0.4);
        assert_eq!(map("adjust.levels", json!({})).apply(cmyk), cmyk, "an untouched colour keeps its exact values");
    }

    /// An adjusted CMYK color takes the inks of the adjusted display color through the CMYK
    /// profile. Black ink alone stays black ink alone unless the adjustment adds a hue.
    #[test]
    fn an_adjusted_cmyk_color_is_separated_through_the_profile() {
        use vectorcraft_color::cms;
        let settings = cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() };
        let profiles = Arc::new(cms::Cms::new(&settings).unwrap());
        cms::with_active(profiles.clone(), || {
            let ink = Color::cmyk(0.2, 0.5, 0.3, 0.1);
            let gray = Color::cmyk(0.0, 0.0, 0.0, 0.3);
            for (id, params) in [
                ("adjust.brightnessContrast", json!({"brightness": 60})),
                (crate::addons::color::INVERT, json!({})),
                (crate::addons::color::EXPOSURE, json!({"exposure": -1})),
            ] {
                let m = map(id, params);
                let [c, m_, y, k] = profiles.srgb_to_cmyk(m.apply_rgb(ink.to_rgb()), cms::Intent::RelativeColorimetric);
                assert_eq!(m.apply(ink), Color::cmyk(c, m_, y, k), "{id}");
                let changed = m.apply(gray);
                assert!(changed.black_ink().is_some_and(|k| k > 0.0 && (k - 0.3).abs() > 0.03), "{id}: {changed:?}");
            }
            let warm = map("adjust.temperatureTint", json!({"temperature": 60})).apply(gray);
            assert_eq!(warm.black_ink(), None, "{warm:?}");
            // Full black shows lighter than the darker look asked for, but holds no more ink.
            let darker = map(crate::addons::color::EXPOSURE, json!({"exposure": -1}));
            let (mut c, mut link, mut tint) = (Color::cmyk(0.0, 0.0, 0.0, 1.0), Some("Black".to_string()), 1.0);
            assert!(c.to_rgb().iter().sum::<f32>() > 0.1);
            assert!(!darker.apply_link(&mut c, &mut link, &mut tint, &|_| None), "{c:?}");
            assert_eq!((c, link.as_deref()), (Color::cmyk(0.0, 0.0, 0.0, 1.0), Some("Black")), "it keeps its swatch link");
        });
    }

    /// Under a working RGB space other than sRGB, an adjusted color shows as the adjustment of the
    /// color it showed.
    #[test]
    fn an_adjusted_color_shows_as_worked_out_under_a_wide_working_space() {
        use vectorcraft_color::cms;
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let m = map("adjust.brightnessContrast", json!({"brightness": 20}));
            for c in [Color::rgb(0.5, 0.3, 0.4), Color::lab(60.0, 30.0, 20.0)] {
                let (got, want) = (m.apply(c), m.apply_rgb(c.to_rgb()));
                assert_eq!(got.model(), c.model());
                assert!(close(got.to_rgb(), want), "{c:?}: {:?}, not {want:?}", got.to_rgb());
            }
        });
    }

    #[test]
    fn adjustments_move_colours_the_expected_way() {
        let grey = [0.5, 0.5, 0.5];
        assert!(map("adjust.brightnessContrast", json!({"brightness": 50})).apply_rgb(grey)[0] > 0.6);
        assert!(map("adjust.brightnessContrast", json!({"contrast": 50})).apply_rgb([0.7; 3])[0] > 0.8);
        assert!(close(map("adjust.levels", json!({"inputBlack": 64, "inputWhite": 192})).apply_rgb([0.25, 0.5, 0.75]), [0.0, 0.5, 1.0]));
        assert!(close(map("adjust.levels", json!({"outputWhite": 128, "channel": "red"})).apply_rgb([1.0; 3]), [0.502, 1.0, 1.0]));
        // An S curve darkens the shadows and lightens the highlights, through its points exactly.
        let s = map("adjust.curves", json!({"points": "0,0 64,32 192,224 255,255"}));
        assert!(close(s.apply_rgb([64.0 / 255.0; 3]), [32.0 / 255.0; 3]));
        assert!(s.apply_rgb([0.85; 3])[0] > 0.9);
        let arr = map("adjust.curves", json!({"points": [[0, 255], [255, 0]]}));
        assert!(close(arr.apply_rgb([0.0, 1.0, 0.25]), [1.0, 0.0, 0.75]), "an inverting curve");
        assert!(close(map("adjust.hueSaturation", json!({"hue": 120})).apply_rgb([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]));
        assert!(close(map("adjust.hueSaturation", json!({"saturation": -100})).apply_rgb([1.0, 0.0, 0.0]), [0.5; 3]));
        assert!(close(map("adjust.hueSaturation", json!({"saturation": 100})).apply_rgb(grey), grey), "greys stay grey");
        assert!(close(map("adjust.hueSaturation", json!({"colorize": true, "hue": 240, "saturation": 100})).apply_rgb(grey), [0.0, 0.0, 1.0]));
        let shift = map("adjust.shiftToColor", json!({"color": "#0000ff", "amount": 100, "preserveLightness": false}));
        assert!(close(shift.apply_rgb([1.0, 1.0, 0.0]), [0.0, 0.0, 1.0]));
        let warm = map("adjust.temperatureTint", json!({"temperature": 100})).apply_rgb(grey);
        assert!(warm[0] > grey[0] && warm[2] < grey[2]);
        // Effects compose in stack order.
        let both = map("adjust.levels", json!({"outputWhite": 128})).then(&map("adjust.brightnessContrast", json!({"brightness": 100})));
        assert!(close(both.apply_rgb([1.0; 3]), [(128.0f32 / 255.0).sqrt(); 3]));
    }

    #[test]
    fn adjust_recolours_paints_members_and_strips_the_effects() {
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let leaf = |id| Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red.clone()));
        let mut g = Node::group(NodeId(1), vec![leaf(2), leaf(3)]);
        g.appearance.effects.push(Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
        assert!(has_adjustment(&g));
        let out = adjust(&g, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();
        assert!(out.appearance.effects.is_empty());
        for c in out.children().unwrap() {
            assert_eq!(c.appearance.fill_paint().color().unwrap().to_hex(), "#00ff00");
        }
        // A hidden effect does nothing; a stroke's own effect recolours just that stroke.
        g.appearance.effects[0].visible = false;
        assert!(!has_adjustment(&g) && adjust(&g, &[], &|_| None, &mut |_, _, _| None, &|_| true).is_none());
        let mut p = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        p.appearance.items[1].effects_mut().push(Effect { id: "adjust.levels".into(), params: json!({"outputBlack": 255}), visible: true });
        let out = adjust(&p, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();
        assert_eq!(out.appearance.items[1].paint().color().unwrap().to_hex(), "#ffffff");
        assert_eq!(out.appearance.items[0].paint(), p.appearance.items[0].paint());
        assert!(out.appearance.items[1].effects().is_empty());
    }

    /// A symbol instance in an adjusted group, or in the art of an adjusted instance (`outer`), gets the
    /// adjustments of each object around it after its own, innermost first, and keeps the fill that
    /// stains its art.
    #[test]
    fn instances_take_the_adjustments_around_them_after_their_own() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        instance.appearance.effects.push(effect("adjust.temperatureTint", json!({"temperature": 50})));
        let stain = instance.appearance.fill_paint();
        let mut inner = Node::group(NodeId(2), vec![Arc::new(instance)]);
        inner.appearance.effects.push(effect("adjust.hueSaturation", json!({"hue": 120})));
        let group = Node::group(NodeId(1), vec![Arc::new(inner)]);
        let around = [
            effect("adjust.levels", json!({"outputBlack": 50})),
            Effect { visible: false, ..effect("adjust.brightnessContrast", json!({"brightness": 40})) },
            effect("stylize.dropShadow", json!({})),
        ];

        let out = adjust(&group, &around, &|_| None, &mut |_, _, _| None, &|_| true).unwrap();

        let inner = &out.children().unwrap()[0];
        assert!(inner.appearance.effects.is_empty(), "{:?}", inner.appearance.effects);
        let instance = &inner.children().unwrap()[0];
        let ids: Vec<&str> = instance.appearance.effects.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["adjust.temperatureTint", "adjust.hueSaturation", "adjust.levels"]);
        assert_eq!(instance.appearance.fill_paint(), stain);
    }

    /// An adjustment of the fill that stains a symbol instance in an adjusted group changes the stain. That
    /// of the group stays an effect of the instance.
    #[test]
    fn a_nested_instances_fill_adjustment_changes_its_stain() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let mut instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        instance.appearance.fill_mut().unwrap().effects.push(effect("adjust.hueSaturation", json!({"hue": 120})));
        let mut group = Node::group(NodeId(1), vec![Arc::new(instance)]);
        group.appearance.effects.push(effect("adjust.levels", json!({"outputBlack": 50})));

        let out = adjust(&group, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();

        let instance = &out.children().unwrap()[0].appearance;
        assert_eq!(instance.fill_paint().color().unwrap().to_hex(), "#00ff00");
        assert!(instance.fill().unwrap().effects.is_empty(), "{:?}", instance.fill());
        assert_eq!(instance.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["adjust.levels"]);
    }

    /// The keys of a blend that holds a symbol instance, here in a group that is a key, keep their paints and
    /// their own adjustments, and get those around the blend as effects. The blend's object beside them is
    /// recolored.
    #[test]
    fn the_keys_of_a_blend_with_an_instance_take_adjustments_as_effects() {
        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let red = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let square = |id| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red.clone());
        let instance = Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        let mut path = square(4);
        path.appearance.effects.push(effect("adjust.levels", json!({"outputBlack": 50})));
        let keys = vec![Arc::new(Node::group(NodeId(3), vec![Arc::new(instance)])), Arc::new(path)];
        let blend = Node::new(NodeId(5), NodeKind::Blend { children: keys, spec: Box::default() });
        let mut group = Node::group(NodeId(1), vec![Arc::new(blend), Arc::new(square(6))]);
        group.appearance.effects.push(effect("adjust.hueSaturation", json!({"hue": 120})));

        let out = adjust(&group, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();

        let [blend, beside] = out.children().unwrap().as_slice() else { panic!("two members") };
        let [grouped, path] = blend.children().unwrap().as_slice() else { panic!("two keys") };
        let ids = |n: &Node| n.appearance.effects.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(grouped), ["adjust.hueSaturation"]);
        assert_eq!(ids(&grouped.children().unwrap()[0]), [""; 0], "the instance takes them with its group");
        assert_eq!(ids(path), ["adjust.levels", "adjust.hueSaturation"]);
        let fill = |n: &Node| n.appearance.fill_paint().color().unwrap().to_hex();
        assert_eq!((fill(path), fill(beside)), ("#ff0000".into(), "#00ff00".into()));
    }

    /// The blend steps that color adjustments leave as they are ([`vectorcraft_doc::blend::only_recolors`])
    /// go by the effects that are color adjustments here. Vector Halftone is not one.
    #[test]
    fn blend_steps_know_the_color_adjustments() {
        let unknown = |id: &&str| !vectorcraft_doc::blend::only_recolors(id);
        let ids = [&ADJUSTMENTS[..], &crate::addons::color::EFFECTS[..]].concat();
        assert_eq!(ids.iter().copied().filter(unknown).collect::<Vec<_>>(), [""; 0]);
        assert!(!vectorcraft_doc::blend::only_recolors(crate::addons::halftone::HALFTONE));
    }

    /// Adjustments recolor the source paints that generated art uses on a separation plate.
    #[test]
    fn adjust_recolors_kept_fill_and_stroke_paints_on_a_plate() {
        let red = || Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let turn = || Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true };
        let mut line = Node::path(NodeId(1), shapes::line((0.0, 0.0).into(), (10.0, 0.0).into()), Appearance::basic(Paint::None, red(), 1.0));
        let stroke = line.appearance.stroke_mut().unwrap();
        (stroke.paint, stroke.plate_source) = (Paint::solid(Color::WHITE), Some(Box::new(red())));
        let source = |n: &Node| n.appearance.stroke().unwrap().plate_source.as_deref().unwrap().color().unwrap().to_hex();
        let adjusted = |n: &Node| adjust(n, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();

        let mut group = Node::group(NodeId(2), vec![Arc::new(line.clone())]);
        group.appearance.effects.push(turn());
        assert_eq!(source(&adjusted(&group).children().unwrap()[0]), "#00ff00");
        line.appearance.stroke_mut().unwrap().effects.push(turn());
        assert_eq!(source(&adjusted(&line)), "#00ff00");

        let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::WHITE));
        fill.plate_source = Some(Box::new(red()));
        fill.effects.push(turn());
        *line.appearance.fill_mut().unwrap() = fill;
        let out = adjusted(&line);
        let fill = out.appearance.fill().unwrap();
        assert_eq!(fill.plate_source.as_deref().unwrap().color().unwrap().to_hex(), "#00ff00");

        // The stain that an instance gives the brushed strokes of its symbol follows its fill.
        let mut instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY });
        instance.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0).into();
        instance.appearance.fill_mut().unwrap().effects.push(turn());
        instance.extras_mut().plate_stain = Some(Box::new(red()));
        assert_eq!(adjusted(&instance).extras().plate_stain.as_deref().unwrap().color().unwrap().to_hex(), "#00ff00");
    }

    #[test]
    fn a_group_adjustment_recolors_a_live_type_frame() {
        let mut text = TextObject::point(Point::ZERO, "Type", CharStyle::default());
        text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)) };
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut frame = Appearance::basic(red.clone(), red, 2.0);
        let invert = Effect { id: "addon.color.invert".into(), params: json!({}), visible: true };
        frame.items[1].effects_mut().push(invert.clone());
        frame.effects.push(invert);
        text.type_path_paint = Some(Box::new(frame));
        let mut group = Node::group(NodeId(1), vec![Arc::new(Node::new(NodeId(2), NodeKind::Text(Box::new(text))))]);
        let levels = json!({"outputWhite": 128});
        group.appearance.effects.push(Effect { id: "adjust.levels".into(), params: levels.clone(), visible: true });

        let out = adjust(&group, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();
        let frame = out.children().unwrap()[0].type_path_shape().unwrap();
        let invert = map("addon.color.invert", json!({}));
        let levels = map("adjust.levels", levels);
        let fill = invert.apply(Color::rgb(1.0, 0.0, 0.0));
        let stroke = invert.apply(fill);
        assert_eq!(frame.appearance.fill_paint().color(), Some(levels.apply(fill)));
        assert_eq!(frame.appearance.stroke_paint().color(), Some(levels.apply(stroke)));
        assert!(frame.appearance.effects.is_empty());
        assert!(frame.appearance.items[1].effects().is_empty());
    }

    thread_local! {
        static COPIES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// A CMYK image is recolored from the color that the working CMYK profile shows its inks in, which is not
    /// the color the inks give without a profile. Inks whose color stays keep their amounts.
    #[test]
    fn a_cmyk_image_is_recolored_from_the_color_its_inks_show() {
        use vectorcraft_doc::cmyk::Inks;

        let colors = |blob: &ImageBlob| {
            let mut seen = vec![];
            blob.map_rgb(|rgb| {
                seen.push(rgb);
                rgb
            });
            seen
        };
        let source = ImageBlob::cmyk_tiff(&Inks::new(2, 2, [0, 255, 0, 0].repeat(4)).unwrap()).unwrap();
        let [r, g, b, _] = Color::cmyk(0.0, 1.0, 0.0, 0.0).to_rgba8(1.0);
        assert_ne!(colors(&source), [[r, g, b]], "the profile shows another color");
        let hue = map("adjust.hueSaturation", json!({"hue": 120}));
        let recolored = recolored_blob(&source, &hue, false).unwrap();
        assert_eq!(colors(&recolored), [hue.apply_rgb8([r, g, b])]);

        assert!(recolored_blob(&source, &map("adjust.hueSaturation", json!({"hue": 0})), false).is_none());
    }

    /// An image marked to show its inks through the CMYK profile it embeds is recolored from those colors in
    /// an RGB document, and from the document's in a CMYK document.
    #[test]
    fn an_adjusted_cmyk_image_keeps_to_the_profile_it_shows_through() {
        use vectorcraft_doc::cmyk::Inks;
        use vectorcraft_doc::color::cms;

        let inks = Inks::new(2, 2, [0, 255, 0, 0].repeat(4)).unwrap();
        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&icc)).unwrap();
        let place = |id, embedded| {
            let image = vectorcraft_doc::ImageObject {
                key: "ink".into(),
                width: 2,
                height: 2,
                xf: kurbo::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(image)));
            n.extras_mut().embedded_profile = embedded;
            n
        };
        let recolored = |mode, mut n: Node| {
            let mut d = Document::new_with_mode(100.0, 100.0, mode);
            d.images.insert("ink".into(), blob.clone());
            n.appearance.effects.push(Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
            adjust_in_document(&mut d, &n, None).unwrap()
        };
        let image_key = |n: &Node| {
            let NodeKind::Image(im) = &n.kind else { panic!("an image") };
            im.key.clone()
        };
        let single_keys = |mode| [image_key(&recolored(mode, place(1, true))), image_key(&recolored(mode, place(2, false)))];
        let in_rgb = single_keys(ColorMode::Rgb);
        assert_ne!(in_rgb[0], in_rgb[1], "the profiles differ");
        let group = Node::group(NodeId(3), vec![Arc::new(place(1, true)), Arc::new(place(2, false))]);
        let out = recolored(ColorMode::Rgb, group);
        let group_keys: Vec<_> = out.children().unwrap().iter().map(|child| image_key(child)).collect();
        assert_eq!(group_keys, in_rgb);
        let in_cmyk = single_keys(ColorMode::Cmyk);
        assert_eq!(in_cmyk[0], in_cmyk[1]);
    }

    /// The places of one embedded image in a recolored group share one recolored copy, which is made once.
    #[test]
    fn an_image_in_several_places_is_recolored_once() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
        use vectorcraft_doc::{ImageBlob, ImageObject};

        let pixels = Image::from_raw(1, 1, ChannelLayout::Rgba, SampleType::U8, vec![255, 0, 0, 255]).unwrap();
        let png = craft_image_codecs::encode(&pixels, Format::Png, &EncodeOptions::default()).unwrap();
        let mut d = Document::new(100.0, 100.0);
        d.images.insert("pic".into(), ImageBlob::new("image/png", png));
        let place = |id| {
            let image = ImageObject {
                key: "pic".into(),
                width: 1,
                height: 1,
                xf: kurbo::Affine::translate((id as f64, 0.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(image))))
        };
        let mut g = Node::group(NodeId(1), vec![place(2), place(3), place(4)]);
        g.appearance.effects.push(Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });

        COPIES_MADE.set(0);
        let out = with_recolored_images(|_, _| COPIES_MADE.set(COPIES_MADE.get() + 1), || adjust_in_document(&mut d, &g, None)).unwrap();
        assert_eq!(COPIES_MADE.get(), 1);
        assert_eq!(d.images.len(), 2, "the image and its recolored copy");
        let mut keys = vec![];
        out.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                keys.push(im.key.clone());
            }
        });
        assert_eq!(keys.len(), 3);
        for key in &keys {
            assert!(key != "pic" && d.images.contains_key(key), "{key}");
        }
    }

    /// An adjustment counts the pixels that it recolors: the masked ones of an image with a color mask when the
    /// document holds them, and none of a colorized image, of one with pixels of its own, or of the images in a blend
    /// that holds a symbol instance, which gets the adjustment itself.
    #[test]
    fn only_the_pixels_that_an_adjustment_recolors_count_as_written() {
        use vectorcraft_doc::ImageObject;
        use vectorcraft_doc::color_mask::ColorMask;

        let image = |key: &str| {
            let image = ImageObject {
                key: key.into(),
                width: 4,
                height: 4,
                xf: kurbo::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Node::new(NodeId(2), NodeKind::Image(Box::new(image)))
        };
        let masked = |key: &str| {
            let mask = ColorMask {
                key: key.into(),
                from: "pic".into(),
                background: Default::default(),
                colors: vec![],
                contiguous: true,
                measure: Default::default(),
                tolerance: 10.0,
                softness: 10.0,
            };
            let mut n = image("pic");
            n.extras_mut().color_mask = Some(Box::new(mask));
            n
        };
        let mut colorized = image("pic");
        colorized.extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)));
        let mut own = image("pic");
        if let NodeKind::Image(im) = &mut own.kind {
            im.pixels = Some(Arc::new(ImageBlob::new("image/png", vec![])));
        }
        let blend =
            |second: Node| Node::new(NodeId(4), NodeKind::Blend { children: vec![Arc::new(image("pic")), Arc::new(second)], spec: Box::default() });
        let instance = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "Star".into(), xf: kurbo::Affine::IDENTITY });
        let held = |key: &str| key != "gone";
        for (case, n, keys) in [
            ("a blend of images", blend(image("other")), vec!["pic", "other"]),
            ("a blend with an instance", blend(instance), vec![]),
            ("plain", image("pic"), vec!["pic"]),
            ("masked", masked("masked"), vec!["masked"]),
            ("masked pixels that are gone", masked("gone"), vec!["pic"]),
            ("colorized", colorized, vec![]),
            ("own pixels", own, vec![]),
        ] {
            let group = Node::group(NodeId(1), vec![Arc::new(n)]);
            assert_eq!(written_images(&group, false, &held), keys.into_iter().map(str::to_owned).collect(), "{case}");
        }
    }

    /// The places of one linked image that shows its preview share one check of whether the adjustment
    /// changes the preview, and each place counts as left out.
    #[test]
    fn a_preview_in_several_places_is_checked_once() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
        use vectorcraft_doc::{ImageBlob, ImageObject};

        let red = [255, 0, 0, 255].repeat(1024 * 4);
        let pixels = Image::from_raw(1024, 4, ChannelLayout::Rgba, SampleType::U8, red).unwrap();
        let png = craft_image_codecs::encode(&pixels, Format::Png, &EncodeOptions::default()).unwrap();
        let mut blob = ImageBlob::new("image/png", png).with_proxy();
        blob.bytes = blob.proxy.clone().unwrap();
        assert!(blob.is_proxy());
        let bytes = blob.bytes.clone();
        let mut d = Document::new(100.0, 100.0);
        d.images.insert("pic".into(), blob);
        let place = |id| {
            let image = ImageObject {
                key: "pic".into(),
                width: 1024,
                height: 4,
                xf: kurbo::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Arc::new(Node::new(NodeId(id), NodeKind::Image(Box::new(image))))
        };
        let mut g = Node::group(NodeId(1), vec![place(2), place(3), place(4)]);
        for (hue, left_out) in [(120, 3), (0, 0)] {
            g.appearance.effects = vec![Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": hue}), visible: true }];
            let before = adjustments_left_out();
            sharing_recolored_images(|| {
                adjust_in_document(&mut d, &g, None);
                let checks = SHARED.with_borrow(|shared| shared.as_ref().unwrap().get(&Arc::as_ptr(&bytes)).map_or(0, |(_, checks)| checks.len()));
                assert_eq!(checks, 1, "hue {hue}");
            });
            assert_eq!(adjustments_left_out() - before, left_out, "hue {hue}");
            assert_eq!(d.images.len(), 1, "no copy is made");
        }
    }

    #[test]
    fn adjust_recolours_the_points_of_a_freeform_gradient() {
        use vectorcraft_doc::color::{Freeform, FreeformPoint, Gradient, GradientKind, GradientPaint};
        let mut gp = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
        let pt = |x, c| FreeformPoint::new(kurbo::Point::new(x, 5.0), c);
        gp.set_freeform(Freeform { points: vec![pt(2.0, Color::rgb(1.0, 0.0, 0.0)), pt(8.0, Color::rgb(0.0, 0.0, 1.0))], ..Default::default() });
        let fill = Appearance::basic(Paint::Gradient(Box::new(gp)), Paint::None, 0.0);
        let mut p = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), fill);
        p.appearance.effects.push(Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
        let out = adjust(&p, &[], &|_| None, &mut |_, _, _| None, &|_| true).unwrap();
        let Paint::Gradient(g) = out.appearance.fill_paint() else { panic!("a gradient fill") };
        // The points are what a freeform gradient draws from, not its stops.
        let hexes: Vec<String> = g.freeform.as_ref().unwrap().points.iter().map(|p| p.color.to_hex()).collect();
        assert_eq!(hexes, ["#00ff00", "#ff0000"]);
    }
}
