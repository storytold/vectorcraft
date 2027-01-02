//! Gradients: definitions (swatch-able) and their placement on an object.

use std::borrow::Cow;

use kurbo::{Affine, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};

use crate::freeform::Freeform;
use crate::{Color, ContourGradient};

mod image;
pub use image::{image_area, shown_area};
mod inks;
mod links;
mod midpoints;
pub use midpoints::{MAX_SMOOTH_MIDPOINTS, MidpointCurve};
mod pieces;
pub use pieces::cut_stops;
mod premultiplied;
pub use premultiplied::{ExpandedStop, PremultipliedStops, premultiplied_stops};
mod spot;
pub use spot::SpotMix;
mod spread;
pub use spread::{MAX_SPREAD_LEVEL, MAX_SPREAD_RUNS, MAX_SPREAD_STOPS, Padded, RunColors};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GradientKind {
    #[default]
    Linear,
    Radial,
    /// Freeform gradients: colour points and lines (see [`crate::freeform`]).
    Freeform,
    /// Conic (angle) gradients: the stops sweep once around the center (`start`), clockwise on
    /// the page from the vector, with a seam where the last stop meets the first. A negative
    /// `aspect` mirrors the sweep (see [`GradientGeom::transform`]).
    Conic,
    /// Diamond gradients: the stops run from the center (`start`) out to a square whose
    /// half-diagonal is the vector (a diamond when the vector is level), stretched across the
    /// vector by `aspect` (see [`GradientGeom::diamond_frame`]).
    Diamond,
    /// Stops run a fixed distance in or out from the outline of the painted geometry.
    Contour,
}

impl GradientKind {
    /// Every kind, in the order the Gradient panel lists them.
    pub const ALL: [GradientKind; 6] =
        [GradientKind::Linear, GradientKind::Radial, GradientKind::Conic, GradientKind::Diamond, GradientKind::Freeform, GradientKind::Contour];
    /// Parse a kind name (`linear`, `radial`, `conic`, `diamond`, `freeform`, `contour`; any case). `angle`
    /// and `conical` also mean conic.
    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("angle") || s.eq_ignore_ascii_case("conical") {
            return Some(GradientKind::Conic);
        }
        Self::ALL.into_iter().find(|k| k.label().eq_ignore_ascii_case(s))
    }
    pub fn label(self) -> &'static str {
        match self {
            GradientKind::Linear => "Linear",
            GradientKind::Radial => "Radial",
            GradientKind::Freeform => "Freeform",
            GradientKind::Conic => "Conic",
            GradientKind::Diamond => "Diamond",
            GradientKind::Contour => "Contour",
        }
    }
    /// Is it placed by a center (`start`) and an extent around it (radial, conic and diamond),
    /// rather than by a line?
    pub fn is_centered(self) -> bool {
        matches!(self, GradientKind::Radial | GradientKind::Conic | GradientKind::Diamond)
    }
}

/// How a gradient mixes the colours between its stops (the Gradient panel's Method).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GradientMethod {
    /// Mixed in display RGB, as gradients always were.
    #[default]
    Classic,
    /// Mixed in a perceptual colour space (OKLab), so the steps look even to the eye: blue to
    /// yellow passes through a light blue-grey rather than a dull mid grey.
    Perceptual,
    /// Mixed around the hue wheel, clockwise as the color wheels draw it: the hue angle falls
    /// from each stop to the next (red, magenta, blue, cyan, green, yellow, red), and saturation
    /// and brightness change evenly ([`hue_mix`]).
    HueClockwise,
    /// Mixed around the hue wheel the other way: the hue angle rises from each stop to the next
    /// (red, yellow, green, cyan, blue, magenta, red).
    HueCounterclockwise,
}

impl GradientMethod {
    /// Every method, in the order the Gradient panel lists them.
    pub const ALL: [GradientMethod; 4] = [Self::Classic, Self::Perceptual, Self::HueClockwise, Self::HueCounterclockwise];
    /// Parse a method name (`classic`, `perceptual`, `hue-clockwise`, `hue-counterclockwise`;
    /// any case, and the hyphen may be a space or an underscore, or left out). Any other text,
    /// one with a separator elsewhere included, is `None`.
    pub fn parse(s: &str) -> Option<Self> {
        let name = s.to_ascii_lowercase();
        Self::ALL.into_iter().find(|m| ["-", " ", "_", ""].iter().any(|sep| m.id().replace('-', sep) == name))
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Perceptual => "Perceptual",
            Self::HueClockwise => "Hue Clockwise",
            Self::HueCounterclockwise => "Hue Counterclockwise",
        }
    }
    /// The method's name in command params (`classic`, `perceptual`, `hue-clockwise`,
    /// `hue-counterclockwise`).
    pub fn id(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Perceptual => "perceptual",
            Self::HueClockwise => "hue-clockwise",
            Self::HueCounterclockwise => "hue-counterclockwise",
        }
    }
    pub fn is_classic(&self) -> bool {
        *self == Self::Classic
    }
    /// Does it mix around the hue wheel (Hue Clockwise or Hue Counterclockwise)? The colors
    /// between two stops then are not mixes of the stops' inks.
    pub fn is_hue(&self) -> bool {
        matches!(self, Self::HueClockwise | Self::HueCounterclockwise)
    }
    /// The method that mixes `b` to `a` through the colors this one mixes `a` to `b` through: a
    /// hue method turned the other way, Classic and Perceptual as they are.
    pub fn mirrored(self) -> Self {
        match self {
            Self::HueClockwise => Self::HueCounterclockwise,
            Self::HueCounterclockwise => Self::HueClockwise,
            m => m,
        }
    }
    /// `a` and `b` mixed at `t` (0..1): in display RGB (Classic), in OKLab (Perceptual: an
    /// RGB colour between the two), or around the hue wheel ([`hue_mix`]: an RGB colour). The
    /// result is in the working RGB space, so it shows as the mix ([`Color::from_display_rgb`]);
    /// between two RGB colors, the ends and a mix of two equal colors are the colors as they are.
    pub fn mix(self, a: &Color, b: &Color, t: f32) -> Color {
        match self {
            Self::Classic => Color::lerp(a, b, t),
            Self::Perceptual => {
                if let Some(c) = a.unmixed(b, t) {
                    return c;
                }
                Color::from_display_rgb(perceptual_mix_display(a, b, t))
            }
            Self::HueClockwise => hue_mix(a, b, t, false),
            Self::HueCounterclockwise => hue_mix(a, b, t, true),
        }
    }
}

/// A stop of [`Gradient::expanded_with_stops`]: offset, color, opacity, the midpoint it stands
/// for, the index of the gradient's own stop it is, and, between two stops of a Perceptual or hue
/// curve, the index of the first of them and the mix position.
type CurveStop = (f32, Color, f32, Option<f32>, Option<usize>, Option<(usize, f32)>);

/// The OKLab mix of `a` and `b` at `t` in display RGB, before conversion to the working RGB space.
fn perceptual_mix_display(a: &Color, b: &Color, t: f32) -> [f32; 3] {
    use crate::libraries::{oklab_to_srgb, srgb_to_oklab};
    let (p, q, t) = (srgb_to_oklab(a.to_rgb()), srgb_to_oklab(b.to_rgb()), f64::from(t));
    let mixed = oklab_to_srgb(p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, p[2] + (q[2] - p[2]) * t);
    mixed.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) as f32 } else { 0.0 })
}

/// The brightness (0..1) at or below which a color is black for [`hue_mix`], and the spread
/// between its largest and smallest RGB numbers (saturation × brightness) at or below which it
/// has no hue of its own: under half a color level.
const NO_HUE: f32 = 0.4 / 255.0;

/// The hue difference (degrees) that moves an RGB number by half a color level in a color whose
/// largest and smallest RGB numbers are 1 apart; a color with a smaller spread takes
/// proportionally more degrees. [`hue_mix`] counts two hues closer than this as one hue.
const SAME_HUE: f32 = 60.0 * 0.5 / 255.0;

/// `a` and `b` mixed at `t` (0..1) around the hue wheel of their display colors, as the RGB color
/// that shows as the mix ([`Color::from_display_rgb`]): hue (degrees), saturation and brightness
/// each change evenly from `a`'s to `b`'s. The hue angle only rises
/// (`rising`) or only falls, by the fixed-direction rules of
/// <https://www.w3.org/TR/css-color-4/#hue-interpolation>, and two equal hues stay where they are.
/// Two hues that differ by less than half a color level ([`SAME_HUE`]) count as equal and take the
/// short way, so a color and a tint or shade of it, whose computed hues differ by rounding, do
/// not turn the whole wheel. A color whose RGB numbers are less than half a color level apart
/// ([`NO_HUE`]) has no hue and takes the other color's; black has no saturation either and takes
/// the other color's too. Two colors without a hue mix as grays. A `t` that is not a number
/// counts as 0. Between two RGB colors, the ends and a mix of two equal colors are the colors as
/// they are.
pub fn hue_mix(a: &Color, b: &Color, t: f32, rising: bool) -> Color {
    let t = if t.is_nan() { 0.0 } else { t.clamp(0.0, 1.0) };
    if let Some(c) = a.unmixed(b, t) {
        return c;
    }
    let ([mut h0, mut s0, v0], [mut h1, mut s1, v1]) = (a.to_hsb(), b.to_hsb());
    let (black0, black1) = (v0 <= NO_HUE, v1 <= NO_HUE);
    // The spread between each color's own largest and smallest RGB numbers.
    let (spread0, spread1) = (s0 * v0, s1 * v1);
    // Black takes the other color's saturation, so it darkens that color rather than graying it.
    if black0 && !black1 {
        s0 = s1;
    } else if black1 && !black0 {
        s1 = s0;
    }
    let (gray0, gray1) = (black0 || spread0 <= NO_HUE, black1 || spread1 <= NO_HUE);
    match (gray0, gray1) {
        (true, _) => h0 = h1,
        (false, true) => h1 = h0,
        (false, false) => {
            // The short way from the first hue to the second, -180..180.
            let short = (h1 - h0 + 180.0).rem_euclid(360.0) - 180.0;
            h1 = if short.abs() * spread0.min(spread1) <= SAME_HUE {
                h0 + short
            } else if rising {
                h0 + short.rem_euclid(360.0)
            } else {
                h0 + short.rem_euclid(360.0) - 360.0
            };
        }
    }
    let at = |p: f32, q: f32| p + (q - p) * t;
    let (h, s, v) = (at(h0, h1), at(s0, s1), at(v0, v1));
    if !(h.is_finite() && s.is_finite() && v.is_finite()) {
        return Color::BLACK;
    }
    Color::from_display_rgb(crate::hsb_to_rgb([h, s.clamp(0.0, 1.0), v.clamp(0.0, 1.0)]))
}

/// What a linear, radial, conic or diamond gradient paints past the ends of its stops (the
/// Gradient panel's Spread). With Repeat and Reflect, the stops run [`Gradient::repeats`] times
/// along the vector (around the circle, for a conic), and keep going past both of its ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum GradientSpread {
    /// The first and last stops' colors carry on past the ends, as gradients always did.
    #[default]
    Pad,
    /// The stops start again at each end.
    Repeat,
    /// The stops run back the other way at each end, so every other run is mirrored.
    Reflect,
}

impl GradientSpread {
    /// Every spread, in the order the Gradient panel lists them.
    pub const ALL: [GradientSpread; 3] = [GradientSpread::Pad, GradientSpread::Repeat, GradientSpread::Reflect];
    /// Parse a spread name (`pad`, `repeat`, `reflect`; any case).
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.label().eq_ignore_ascii_case(s))
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Pad => "Pad",
            Self::Repeat => "Repeat",
            Self::Reflect => "Reflect",
        }
    }
    pub fn is_pad(&self) -> bool {
        *self == Self::Pad
    }
}

impl<'de> Deserialize<'de> for GradientSpread {
    /// A spread name; a file's unknown name or other value reads as Pad.
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Name(String),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Raw::deserialize(d)? {
            Raw::Name(s) => Self::parse(&s).unwrap_or_default(),
            Raw::Other(_) => Self::Pad,
        })
    }
}

/// Most times a gradient's stops run along its vector ([`Gradient::repeats`]): VectorCraft's own
/// limit.
pub const MAX_REPEATS: u32 = 100;

fn one_repeat() -> u32 {
    1
}

fn is_one_repeat(n: &u32) -> bool {
    *n == 1
}

/// A file's repeat count: a number, rounded and kept within 1 to [`MAX_REPEATS`]; anything else
/// reads as 1.
fn lenient_repeats<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Number(f64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Raw::deserialize(d)? {
        Raw::Number(n) if n.is_finite() => n.round().clamp(1.0, f64::from(MAX_REPEATS)) as u32,
        _ => 1,
    })
}

/// How far (display RGB, 0..1) the straight line between a Perceptual gradient's neighbouring
/// expanded stops may stray from the perceptual mix: under half a colour level.
const PERCEPTUAL_TOLERANCE: f32 = 0.4 / 255.0;
/// How far (0..1) rounding an expanded stop's offset may change its mix, on the curve of the
/// midpoint, before [`curve_stops`] places it by the rounded offset.
const ROUNDED_MIX: f32 = 1e-4;
/// Most times each half of a Perceptual gradient's segment (either side of its midpoint) is
/// halved to keep within [`PERCEPTUAL_TOLERANCE`].
const PERCEPTUAL_DEPTH: u32 = 10;
/// How many times [`Gradient::ink_tints`] halves the range of tints it searches: to within
/// 1/65536 of a tint.
const TINT_STEPS: u32 = 16;
/// The least OKLab lightness by which an ink at 100% must differ from paper white for
/// [`Gradient::ink_tints`] to tell its tints apart by lightness.
const MIN_INK_LIGHTNESS_SPAN: f64 = 1.0 / 255.0;
/// Most stops on a gradient's curve that [`Gradient::ink_tints`] finds tints for.
pub const MAX_INK_TINTS: usize = 4096;
/// Most stops on the curve of a gradient that is written as an image in its inks ([`InkRamp`]).
pub const MAX_INK_IMAGE_STOPS: usize = 65_536;
/// How many even steps [`Gradient::ink_mixes`] checks the lightness of two stops' display RGB mix
/// at, to tell whether it moves steadily from one stop's lightness to the other's.
const INK_MIX_STEPS: u32 = 64;

/// The mix positions (0..1, after `v0`, before `v1`) between which a straight line stays within
/// [`PERCEPTUAL_TOLERANCE`] of the mix `at` gives, in each of its channels: the span halved where a
/// straight line strays, until `depth` (1 for the first span) is `most`, in order.
fn curve_steps<const N: usize>(at: &impl Fn(f32) -> [f32; N], (v0, v1): (f32, f32), depth: u32, most: u32, out: &mut Vec<f32>) {
    let (c0, c1) = (at(v0), at(v1));
    let stray = [0.25, 0.5, 0.75]
        .into_iter()
        .flat_map(|u: f32| {
            let c = at(v0 + (v1 - v0) * u);
            (0..N).map(move |i| (c0[i] + (c1[i] - c0[i]) * u - c[i]).abs())
        })
        .fold(0.0, f32::max);
    if depth < most && stray > PERCEPTUAL_TOLERANCE {
        let m = (v0 + v1) / 2.0;
        curve_steps(at, (v0, m), depth + 1, most, out);
        out.push(m);
        curve_steps(at, (m, v1), depth + 1, most, out);
    }
}

/// The mix positions (`v`, 0..1) of the stops the mix `at` has between two stops, in order:
/// [`curve_steps`] on either side of the midpoint, and the midpoint (½).
fn curve_mixes<const N: usize>(at: &impl Fn(f32) -> [f32; N], most: u32) -> Vec<f32> {
    let mut vs = Vec::new();
    curve_steps(at, (0.0, 0.5), 1, most, &mut vs);
    vs.push(0.5);
    curve_steps(at, (0.5, 1.0), 1, most, &mut vs);
    vs
}

/// [`curve_mixes`] of a gradient mixed by `method` (Perceptual, or around the hue wheel) between
/// stops `a` and `b`, with its midpoints on `curve`. A Perceptual mix is followed both as it shows
/// and before conversion to the working RGB space, which the ink curves ([`Gradient::ink_tints`],
/// [`Gradient::ink_mixes`]) take, and the mix itself is followed, which the opacity takes.
fn perceptual_mixes(method: GradientMethod, curve: MidpointCurve, a: &GradientStop, b: &GradientStop) -> Vec<f32> {
    let converted = method == GradientMethod::Perceptual && !crate::cms::rgb_is_srgb();
    let at = |w: f32| {
        let v = curve.shape(a, w);
        let shown = method.mix(&a.color, &b.color, v).to_rgb();
        let [r, g, bl] = if converted { perceptual_mix_display(&a.color, &b.color, v) } else { shown };
        [shown[0], shown[1], shown[2], r, g, bl, v]
    };
    curve_mixes(&at, PERCEPTUAL_DEPTH)
}

/// The offset of mix position `v` between stops `a` and `b`, placed through `a`'s midpoint
/// (`v` = ½ at the midpoint) as [`Gradient::sample`] maps it.
fn curve_offset(a: &GradientStop, b: &GradientStop, v: f32) -> f32 {
    let m = a.half_mix();
    let u = if v < 0.5 { 2.0 * v * m } else { m + (v - 0.5) * 2.0 * (1.0 - m) };
    a.offset + (b.offset - a.offset) * u
}

/// Whether a stop added at `t` between stops `a` and `b` leaves both stops their own offsets.
/// Between stops a few float steps apart, [`curve_offset`] can round to one of theirs, and
/// [`Gradient::sample`] would give the added stop's color there. Stops that share an offset or run
/// backwards have no room between them, so any `t` does.
fn apart_from_ends(a: &GradientStop, b: &GradientStop, t: f32) -> bool {
    a.offset >= b.offset || (a.offset < t && t < b.offset)
}

/// The stops at mix positions `mixes` (in order) between stops `a` and `b`: the offset, the mix
/// position there and whether the stop stands for the midpoint (½). Between stops so close that
/// rounding an offset changes the mix on `curve` by more than [`ROUNDED_MIX`], a position gives the
/// offsets on either side of it, each with the mix position [`Gradient::sample`] has there, so
/// straight lines between the stops follow the curve at every offset. The midpoint alone gives one
/// stop when it is centered or `a` and `b` have the same color and opacity: the mix is one
/// straight line then. No two stops share an offset or have one of `a`'s or `b`'s
/// ([`apart_from_ends`]). `mixes` are those of straight lines through the midpoint; the mix
/// positions returned are `curve`'s there.
fn curve_stops(a: &GradientStop, b: &GradientStop, mixes: Vec<f32>, curve: MidpointCurve) -> Vec<(f32, f32, bool)> {
    if a.offset >= b.offset {
        return mixes.into_iter().map(|v| (curve_offset(a, b, v), curve.shape(a, v), v == 0.5)).collect();
    }
    let one = mixes.len() == 1 && (a.half_mix() == 0.5 || (a.color == b.color && a.opacity == b.opacity));
    let mut stops: Vec<(f32, f32, bool)> = Vec::with_capacity(mixes.len());
    let mut add = |t: f32, v: f32, mid: bool| {
        if !apart_from_ends(a, b, t) {
            return;
        }
        if stops.last().is_none_or(|s| s.0 < t) {
            stops.push((t, v, mid));
        } else if mid && let Some(s) = stops.iter_mut().rev().find(|s| s.0 == t) {
            s.2 = true;
        }
    };
    for v in mixes {
        let (t, mid) = (curve_offset(a, b, v), v == 0.5);
        let there = mix_position(a, b, t);
        // Beside a midpoint near a stop, a Smooth curve is many times as steep as the straight lines.
        if (curve.shape(a, there) - curve.shape(a, v)).abs() <= ROUNDED_MIX {
            add(t, v, mid);
        } else if one {
            add(t, there, mid);
        } else if there < v {
            add(t, there, mid);
            add(t.next_up(), mix_position(a, b, t.next_up()), false);
        } else {
            add(t.next_down(), mix_position(a, b, t.next_down()), false);
            add(t, there, mid);
        }
    }
    for s in &mut stops {
        s.1 = curve.shape(a, s.1);
    }
    stops
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    /// 0..=1 along the gradient.
    pub offset: f32,
    pub color: Color,
    #[serde(default = "one")]
    pub opacity: f32,
    /// Midpoint to the next stop, 0.13..=0.87 (Illustrator's diamond), default 0.5.
    #[serde(default = "half")]
    pub midpoint: f32,
    /// The global or spot swatch this stop's colour is linked to (edits to the swatch recolour it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swatch: Option<String>,
    /// Tint of the linked swatch (0..1; 1 without a link), as on a solid paint.
    #[serde(default = "crate::full_tint", skip_serializing_if = "crate::is_full_tint")]
    pub tint: f32,
    /// Process inks (C, M, Y, K, 0..1) printed together with the linked spot swatch's tint: a
    /// DeviceN colour of a file that mixes a spot ink with process plates. `color` is how the mix
    /// looks; separations print the spot ink at `tint` and these plates. `None`: the ink alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plates: Option<[f32; 4]>,
    /// What the tints of the linked spot ink are mixed from, when that isn't the ink's color
    /// ([`Self::tint_source`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tints: Option<TintSource>,
}

/// The RGB color of a spot ink that a CMYK document shows in other CMYK values at 100%, as `.ai` files
/// define one. Its tints are the RGB color mixed with white. A gradient stop keeps one
/// ([`GradientStop::tints`]), and so does the document for each such spot swatch.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TintSource {
    /// The color of the stop or swatch that the source goes with. One given another color has no source.
    pub shown: Color,
    /// The RGB color of the ink at 100%.
    pub ink: Color,
}

impl GradientStop {
    /// An opaque, unlinked stop of `color` at `offset` with a centred midpoint.
    pub fn new(offset: f32, color: Color) -> Self {
        Self { offset, color, opacity: 1.0, midpoint: 0.5, swatch: None, tint: 1.0, plates: None, tints: None }
    }
    /// The color at 100% that the tints of the linked spot ink are mixed from, for a linked stop that
    /// still has the color it was given one with ([`TintSource`]). A change of [`Self::swatch`] alone
    /// keeps the source: [`Self::set_color`] takes it off.
    pub fn tint_source(&self) -> Option<Color> {
        self.tints.filter(|t| self.swatch.is_some() && t.shown == self.color && matches!(t.ink, Color::Rgb { .. })).map(|t| t.ink)
    }
    /// Give the stop `color`, linked to `link` (a global swatch and tint) or unlinked, without
    /// process plates or a [`TintSource`].
    pub fn set_color(&mut self, color: Color, link: Option<(String, f32)>) {
        self.color = color;
        self.plates = None;
        self.tints = None;
        (self.swatch, self.tint) = match link {
            Some((n, t)) => (Some(n), t),
            None => (None, 1.0),
        };
    }
    /// How far to the next stop (as a fraction of the way) the two stops mix half and half: the
    /// [`Self::midpoint`], held to 0.01..=0.99 so that a value outside it, which a file can store,
    /// still leaves room for the mix on both sides. A midpoint that is not a number is centered.
    pub fn half_mix(&self) -> f32 {
        if self.midpoint.is_nan() { 0.5 } else { self.midpoint.clamp(0.01, 0.99) }
    }
    /// The offset at which this stop and `next`, the stop after it, mix half and half
    /// ([`Self::half_mix`]).
    pub fn half_mix_offset(&self, next: &GradientStop) -> f32 {
        self.offset + (next.offset - self.offset) * self.half_mix()
    }
}

/// The mix position (`v`, 0..1) at `t` between stops `a` and `b`, through `a`'s midpoint (`u` =
/// midpoint maps to `v` = ½).
fn mix_position(a: &GradientStop, b: &GradientStop, t: f32) -> f32 {
    let span = b.offset - a.offset;
    let span = if span > 0.0 { span } else { 1e-6 };
    let u = (t - a.offset) / span;
    let m = a.half_mix();
    if u < m { 0.5 * u / m } else { 0.5 + 0.5 * (u - m) / (1.0 - m) }
}

/// The colour and opacity at `t` between stops `a` and `b` ([`MidpointCurve::mix_at`]), mixed by
/// `mix`.
fn between(a: &GradientStop, b: &GradientStop, t: f32, curve: MidpointCurve, mix: &impl Fn(&Color, &Color, f32) -> Color) -> (Color, f32) {
    let v = curve.mix_at(a, b, t);
    (mix(&a.color, &b.color, v), a.opacity + (b.opacity - a.opacity) * v)
}

/// For each pair of neighbouring stops (`k`, `k + 1`), the largest offset among stops `1..=k + 1`.
/// [`Gradient::sample_with`] picks the first pair whose end offset `t` doesn't pass; that is the
/// first pair whose reach `t` doesn't pass, and the reaches never decrease, so the pair is found by
/// binary search whether or not the stops are in order.
struct StopReach(Vec<f32>);

impl StopReach {
    fn new(stops: &[GradientStop]) -> Self {
        // `f32::max` skips a NaN offset, which `t <= offset` never chooses either.
        let reach = stops.iter().skip(1).scan(f32::NEG_INFINITY, |m, s| {
            *m = m.max(s.offset);
            Some(*m)
        });
        Self(reach.collect())
    }

    /// What [`Gradient::sample_with`] gives at `t` for `stops`, the stops this was built from,
    /// with their midpoints on `curve`.
    fn sample_with(&self, stops: &[GradientStop], t: f32, curve: MidpointCurve, mix: &impl Fn(&Color, &Color, f32) -> Color) -> (Color, f32) {
        let Some(first) = stops.first() else { return (Color::BLACK, 1.0) };
        if t <= first.offset {
            return (first.color, first.opacity);
        }
        let last = || stops.last().map_or((Color::BLACK, 1.0), |l| (l.color, l.opacity));
        if t.is_nan() {
            return last();
        }
        let k = self.0.partition_point(|r| *r < t);
        match (stops.get(k), stops.get(k + 1)) {
            (Some(a), Some(b)) => between(a, b, t, curve, mix),
            _ => last(),
        }
    }
}

fn one() -> f32 {
    1.0
}
fn half() -> f32 {
    0.5
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gradient {
    pub kind: GradientKind,
    pub stops: Vec<GradientStop>,
    /// Dither: a fill of this gradient is drawn as pixels with fine noise of up to a colour level
    /// added, which hides the steps (banding) between the levels 8-bit colour has.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dither: bool,
    /// How the colours between the stops are mixed (Classic unless set; written only when not).
    #[serde(default, skip_serializing_if = "GradientMethod::is_classic")]
    pub method: GradientMethod,
    /// What it paints past the ends of its stops (Pad unless set; written only when not). A
    /// freeform gradient has no ends and ignores it.
    #[serde(default, skip_serializing_if = "GradientSpread::is_pad")]
    pub spread: GradientSpread,
    /// How many times the stops run along the vector with Repeat and Reflect, 1 to
    /// [`MAX_REPEATS`] (use [`Self::repeat_count`]: a value set in code may be out of range); Pad
    /// ignores it. Written only when it is not 1.
    #[serde(default = "one_repeat", skip_serializing_if = "is_one_repeat", deserialize_with = "lenient_repeats")]
    pub repeats: u32,
    /// How the mix passes through midpoints off center (Straight unless set; written only when
    /// not).
    #[serde(default, skip_serializing_if = "MidpointCurve::is_straight")]
    pub midpoints: MidpointCurve,
}

impl Default for Gradient {
    /// Illustrator's default "White, Black" gradient.
    fn default() -> Self {
        Self::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)])
    }
}

impl Gradient {
    /// A gradient of `kind` through `stops`, with the default options.
    pub fn new(kind: GradientKind, stops: Vec<GradientStop>) -> Self {
        Self {
            kind,
            stops,
            dither: false,
            method: GradientMethod::Classic,
            spread: GradientSpread::Pad,
            repeats: 1,
            midpoints: MidpointCurve::Straight,
        }
    }
    /// [`Self::repeats`] kept within 1 to [`MAX_REPEATS`].
    pub fn repeat_count(&self) -> u32 {
        self.repeats.clamp(1, MAX_REPEATS)
    }
    /// Does it paint something other than its end colors past the ends of its stops, or run its
    /// stops more than once: a linear, radial, conic or diamond gradient with stops that repeats or
    /// reflects? One without stops paints as one that pads.
    pub fn is_spread(&self) -> bool {
        !self.spread.is_pad() && !matches!(self.kind, GradientKind::Freeform | GradientKind::Contour) && !self.stops.is_empty()
    }
    /// The spread and count as the gradient paints them: Pad and 1 for one that pads (whatever
    /// count it keeps) and for a freeform one, else its spread and [`Self::repeat_count`]. Equal
    /// for two gradients whose spreads paint alike.
    pub fn painted_spread(&self) -> (GradientSpread, u32) {
        if self.is_spread() { (self.spread, self.repeat_count()) } else { (GradientSpread::Pad, 1) }
    }
    /// The position (0..1) along the stops that gradient parameter `t` (0 at the start of the
    /// vector, 1 at its end; [`GradientGeom::param_at`]) samples: `t` itself with Pad (the stops
    /// clamp it), else `t` × [`Self::repeat_count`] wrapped back into 0..1, every other run
    /// mirrored with Reflect. A `t` that is not finite is returned as it is.
    pub fn spread_param(&self, t: f64) -> f64 {
        self.spreader()(t)
    }
    /// How many wedges a conic gradient is written as ([`GradientGeom::conic_wedges`]) where
    /// `per_turn` would do for stops that run once around: that many for each time the stops run
    /// around, at most [`MAX_CONIC_WEDGES`]. Sample each wedge at [`Self::spread_param`] of its
    /// turn.
    pub fn conic_wedge_count(&self, per_turn: usize) -> usize {
        let runs = if self.is_spread() { self.repeat_count() as usize } else { 1 };
        per_turn.saturating_mul(runs).clamp(1, MAX_CONIC_WEDGES)
    }
    /// [`Self::spread_param`] as a function that holds no borrow of the gradient.
    pub fn spreader(&self) -> impl Fn(f64) -> f64 + Copy + use<> {
        let spread = if self.is_spread() { self.spread } else { GradientSpread::Pad };
        let n = f64::from(self.repeat_count());
        move |t: f64| {
            if !t.is_finite() {
                return t;
            }
            match spread {
                GradientSpread::Pad => t,
                GradientSpread::Repeat => (t * n).rem_euclid(1.0),
                GradientSpread::Reflect => {
                    let w = (t * n).rem_euclid(2.0);
                    if w > 1.0 { 2.0 - w } else { w }
                }
            }
        }
    }
    /// Colour and opacity at `t` (honours midpoints and the method).
    pub fn sample(&self, t: f32) -> (Color, f32) {
        self.sample_with(t, |a, b, v| self.method.mix(a, b, v))
    }
    /// [`Self::sample`] for many points in no order (a gradient drawn pixel by pixel): the stops
    /// are prepared once, so each sample costs a binary search rather than a scan of the stops.
    pub fn sampler(&self) -> impl Fn(f32) -> (Color, f32) + '_ {
        let (reach, curve) = (StopReach::new(&self.stops), self.painted_midpoints());
        move |t| reach.sample_with(&self.stops, t, curve, &|a, b, v| self.method.mix(a, b, v))
    }
    /// [`Self::sample`], a Classic gradient's neighbouring stop colours of one model mixed in it
    /// (CMYK stays CMYK; [`Color::lerp_keep_model`]) rather than in display RGB, a Perceptual
    /// gradient's as [`Self::sample`] mixes them.
    pub fn sample_keep_model(&self, t: f32) -> (Color, f32) {
        match self.method {
            GradientMethod::Classic => self.sample_with(t, Color::lerp_keep_model),
            m => self.sample_with(t, |a, b, v| m.mix(a, b, v)),
        }
    }
    /// [`Self::sample_keep_model`] for many points in no order, as [`Self::sampler`] prepares the
    /// stops once.
    pub fn sampler_keep_model(&self) -> impl Fn(f32) -> (Color, f32) + '_ {
        let (reach, curve) = (StopReach::new(&self.stops), self.painted_midpoints());
        move |t| {
            reach.sample_with(&self.stops, t, curve, &|a, b, v| match self.method {
                GradientMethod::Classic => a.lerp_keep_model(b, v),
                m => m.mix(a, b, v),
            })
        }
    }
    /// [`Gradient::sample`] with neighbouring stop colours mixed by `mix` (e.g. in their own colour
    /// model rather than display RGB).
    pub fn sample_with(&self, t: f32, mix: impl Fn(&Color, &Color, f32) -> Color) -> (Color, f32) {
        let stops = &self.stops;
        if stops.is_empty() {
            return (Color::BLACK, 1.0);
        }
        if t <= stops[0].offset {
            return (stops[0].color, stops[0].opacity);
        }
        for w in stops.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            if t <= b.offset {
                return between(a, b, t, self.painted_midpoints(), &mix);
            }
        }
        match stops.last() {
            Some(l) => (l.color, l.opacity),
            None => (Color::BLACK, 1.0),
        }
    }
    /// Which of its stops color some part of it that draws, by the stretches [`Self::sample`]
    /// mixes in, for stops in any order: the pair of stop `k` and stop `k + 1` covers the offsets
    /// above every offset of stops `0..=k` up to stop `k + 1`'s, and both its stops count when that
    /// stretch has positive width and either stop is above opacity 0. The first stop also counts
    /// when it is above opacity 0, since it colors the offsets up to its own, and so does the last
    /// stop, since it colors the offsets above every stop's. Any other stop, opaque or not, counts
    /// only through a pair: a stop out of order whose pairs have no width (another stop before it
    /// reaches past both ends) colors nothing. A freeform gradient draws from its points, so each of
    /// its stops counts while any stop is above opacity 0.
    pub fn drawn_stops(&self) -> Vec<bool> {
        self.stops_with_color(|s| s.opacity > 0.0)
    }
    /// [`Self::drawn_stops`] with every stop taken as opaque, for output that leaves stop opacity
    /// out: the stops that color a stretch of positive width, and the first and last stops.
    pub fn reached_stops(&self) -> Vec<bool> {
        self.stops_with_color(|_| true)
    }
    /// [`Self::drawn_stops`] with `shows` telling whether a stop's opacity shows its color.
    fn stops_with_color(&self, shows: impl Fn(&GradientStop) -> bool) -> Vec<bool> {
        let stops = &self.stops;
        if self.kind == GradientKind::Freeform {
            let any = stops.iter().any(&shows);
            return vec![any; stops.len()];
        }
        let mut drawn = vec![false; stops.len()];
        if let (Some(first), Some(d)) = (stops.first(), drawn.first_mut()) {
            *d = shows(first);
        }
        if let (Some(last), Some(d)) = (stops.last(), drawn.last_mut()) {
            *d |= shows(last);
        }
        // `f32::max` skips a NaN offset, which the sampler never picks either.
        let mut reach = f32::NEG_INFINITY;
        for k in 0..stops.len().saturating_sub(1) {
            reach = reach.max(stops[k].offset);
            let (a, b) = (&stops[k], &stops[k + 1]);
            if b.offset > reach && (shows(a) || shows(b)) {
                drawn[k] = true;
                drawn[k + 1] = true;
            }
        }
        drawn
    }
    /// [`Self::sample_with`] at each of `ts`, which must not decrease. Each search starts where
    /// the one before it stopped, so the work is the samples plus the stops, not their product.
    pub fn sample_increasing_with(&self, ts: impl IntoIterator<Item = f32>, mix: impl Fn(&Color, &Color, f32) -> Color) -> Vec<(Color, f32)> {
        let (stops, curve) = (&self.stops, self.painted_midpoints());
        // The shared cursor assumes ordered stops; others (a file's, unsorted) look each sample up
        // in a [`StopReach`], so they cost a binary search each rather than a scan of the stops.
        if stops.windows(2).any(|w| w[1].offset < w[0].offset) {
            let reach = StopReach::new(stops);
            return ts.into_iter().map(|t| reach.sample_with(stops, t, curve, &mix)).collect();
        }
        let mut j = 0;
        ts.into_iter()
            .map(|t| {
                let Some(first) = stops.first() else { return (Color::BLACK, 1.0) };
                if t <= first.offset {
                    return (first.color, first.opacity);
                }
                // The first pair whose end `t` doesn't pass, as `sample_with` finds it: one that a
                // smaller `t` passed, this one passes too.
                while j + 1 < stops.len() && t > stops[j + 1].offset {
                    j += 1;
                }
                match (stops.get(j), stops.get(j + 1)) {
                    (Some(a), Some(b)) => between(a, b, t, curve, &mix),
                    _ => stops.last().map_or((Color::BLACK, 1.0), |l| (l.color, l.opacity)),
                }
            })
            .collect()
    }
    /// Stops expanded so that midpoints are represented as explicit stops (for renderers without
    /// midpoints), and a Perceptual gradient's segments, or those with a Smooth midpoint off
    /// center, as stops on their curve (for renderers that mix linearly; within
    /// [`PERCEPTUAL_TOLERANCE`] of it). A stop between two stops of the same
    /// color is that color, as it is, so paper white or a tint stays exact.
    pub fn expanded_stops(&self) -> Vec<(f32, Color, f32)> {
        self.expanded().map(|(t, c, o, _)| (t, c, o)).collect()
    }
    /// A Classic gradient that moves a midpoint between two different colors given in inks (CMYK
    /// or gray), for output in inks: the midpoints as stops of their own, as
    /// [`Self::expanded_stops`] gives them, except that the ones between two such colors mix their
    /// inks (half of each at the midpoint), as the gradient does with its midpoint in the center.
    /// A display color would separate into other amounts. The gradient's own stops keep their links.
    /// `None` for any other gradient, which [`Self::expanded_stops`] gives as it is.
    pub fn with_ink_midpoints(&self) -> Option<Gradient> {
        let moved = |w: &[GradientStop]| w[0].color != w[1].color && w[0].has_moved_midpoint() && w[0].color.lerp_inks(&w[1].color, 0.5).is_some();
        if self.kind == GradientKind::Freeform || !self.method.is_classic() || !self.stops.windows(2).any(moved) {
            return None;
        }
        let method = self.method;
        let mix = move |a: &Color, b: &Color, v: f32| a.lerp_inks(b, v).unwrap_or_else(|| method.mix(a, b, v));
        let stops = self
            .expanded_mixed(mix)
            .map(|(t, color, opacity, _, source, _)| {
                source
                    .and_then(|i| self.stops.get(i))
                    .map_or_else(|| GradientStop { opacity, ..GradientStop::new(t, color) }, |s| GradientStop { midpoint: 0.5, ..s.clone() })
            })
            .collect();
        Some(Gradient { stops, ..self.clone() })
    }
    /// Whether [`Self::sample_keep_model`] already mixes the stops as ink planes draw them,
    /// linearly in their inks: a Classic gradient whose expanded stops (including generated
    /// midpoint colors, [`Self::with_ink_midpoints`]) are all CMYK or all gray, and a gradient
    /// without stops.
    pub fn mixes_as_inks(&self) -> bool {
        use crate::cms::Model;
        let Some(first) = self.stops.first() else { return true };
        let model = first.color.model();
        if !self.method.is_classic() || !matches!(model, Model::Cmyk | Model::Gray) {
            return false;
        }
        let inked = self.with_ink_midpoints();
        inked.as_ref().unwrap_or(self).expanded().all(|(_, color, _, _)| color.model() == model)
    }
    /// The gradient as ink planes draw it: [`Self::as_classic_curve`], its midpoints between colors in
    /// inks as [`Self::with_ink_midpoints`] gives them, with each stop separated into CMYK inks
    /// by `inks`, so [`Self::sample_keep_model`] mixes the inks linearly between them. `None` when
    /// its stops already mix that way ([`Self::mixes_as_inks`]).
    pub fn in_inks(&self, inks: impl Fn(&Color) -> [f32; 4]) -> Option<Gradient> {
        if self.mixes_as_inks() {
            return None;
        }
        let inked = self.with_ink_midpoints();
        let mut g = inked.as_ref().unwrap_or(self).as_classic_curve();
        for s in &mut g.stops {
            let [c, m, y, k] = inks(&s.color);
            s.color = Color::cmyk(c, m, y, k);
        }
        Some(g)
    }
    /// [`Self::expanded_stops`], each stop that stands for a midpoint with that midpoint (`None`
    /// on the gradient's own stops and the other in-between stops of a curve).
    pub fn expanded(&self) -> impl Iterator<Item = (f32, Color, f32, Option<f32>)> + '_ {
        self.expanded_with_stops().map(|(t, c, o, mid, _, _)| (t, c, o, mid))
    }
    /// [`Self::expanded`], each stop a midpoint of a Classic gradient adds with that midpoint, those
    /// along a Smooth one's curve too: left out and the midpoint put back on the stop before them,
    /// they give the gradient's own stops. `None` on every stop of the other methods.
    pub fn expanded_with_midpoints(&self) -> impl Iterator<Item = (f32, Color, f32, Option<f32>)> + '_ {
        self.expanded_with_stops().map(|(t, c, o, mid, _, along)| {
            let mid = mid.or_else(|| along.and_then(|(i, _)| self.stops.get(i)).map(|s| s.midpoint));
            (t, c, o, mid.filter(|_| self.method.is_classic()))
        })
    }
    /// [`Self::expanded`], each of the gradient's own stops with its index in [`Self::stops`]
    /// (`None` on the stops in between), and each stop of a curve in between (Perceptual, hue or
    /// Smooth) with the index of the stop before it and its mix position.
    fn expanded_with_stops(&self) -> impl Iterator<Item = CurveStop> + '_ {
        self.expanded_mixed(move |a, b, v| self.method.mix(a, b, v))
    }
    /// [`Self::expanded_with_stops`], with `mix` giving the colors in between two stops of
    /// different colors.
    fn expanded_mixed<'a>(&'a self, mix: impl Fn(&Color, &Color, f32) -> Color + Copy + 'a) -> impl Iterator<Item = CurveStop> + 'a {
        // Direct interpolation matches `sample` only for strictly increasing offsets.
        let increasing = self.stops.windows(2).all(|w| w[0].offset < w[1].offset);
        // Otherwise (repeated or unsorted offsets) each midpoint is looked up as `sample` would
        // find it, but by binary search: a scan of all the stops per midpoint cost their square.
        let reach = if increasing || !self.method.is_classic() { None } else { Some(StopReach::new(&self.stops)) };
        // Two stops of the same color mix to that color, as it is: a mix through display RGB or
        // OKLab would change its model or round its numbers.
        let mix = move |a: &Color, b: &Color, v| if a == b { *a } else { mix(a, b, v) };
        let smooth = self.painted_midpoints();
        self.stops.iter().enumerate().flat_map(move |(i, s)| {
            let next = self.stops.get(i + 1);
            let off_centre = s.has_moved_midpoint();
            // A mix that curves: Perceptual, the hue methods, and Classic through a Smooth midpoint
            // between two stops that differ.
            let curves = !self.method.is_classic()
                || (off_centre
                    && !smooth.is_straight()
                    && next.is_some_and(|n| s.offset < n.offset && (s.color != n.color || s.opacity != n.opacity)));
            // Classic: a stop at the midpoint, when it is off-centre.
            let classic = next.filter(|_| off_centre && !curves).map(|n| {
                let t = s.half_mix_offset(n);
                // Mixed from the two stops it lies between, as `sample` would: searching all the
                // stops again for each midpoint made many stops cost their square.
                let (c, o) = match &reach {
                    Some(reach) => reach.sample_with(&self.stops, t, smooth, &mix),
                    None => between(s, n, t, smooth, &mix),
                };
                (t, c, o, Some(s.midpoint), None, None)
            });
            // Stops along the mix (`v`) where a straight line would stray from it, the midpoint
            // (v = ½) among them, placed through the midpoint as [`Self::sample`] maps them.
            let curve: Vec<CurveStop> = next
                .filter(|_| curves)
                .map(|n| {
                    let stop = |(t, v, mid): (f32, f32, bool)| {
                        let (c, o) = match &reach {
                            Some(reach) => reach.sample_with(&self.stops, t, smooth, &mix),
                            None => (mix(&s.color, &n.color, v), s.opacity + (n.opacity - s.opacity) * v),
                        };
                        (t, c, o, (mid && off_centre).then_some(s.midpoint), None, Some((i, v)))
                    };
                    // Two stops that look the same throughout need no stop but the midpoint, whatever
                    // its curve.
                    let shown = if s.color == n.color && s.opacity == n.opacity { MidpointCurve::Straight } else { smooth };
                    curve_stops(s, n, perceptual_mixes(self.method, shown, s, n), smooth).into_iter().map(stop).collect()
                })
                .unwrap_or_default();
            std::iter::once((s.offset, s.color, s.opacity, None, Some(i), None)).chain(classic).chain(curve)
        })
    }
    /// A gradient of tints of one ink `ink` (its color at 100%; paper white is 0% of it) as
    /// (offset, tint, opacity) at each of [`Self::expanded_stops`]: the tint (0..1) whose OKLab
    /// lightness is the lightness of the color there (for a Perceptual mix, before conversion to
    /// the working RGB space), found to [`TINT_STEPS`] halvings, except at
    /// the gradient's own stops, which take their tints from `stop_tints` (one per stop, in
    /// order) where it has one. Mixed linearly between them, the tints follow a Perceptual
    /// gradient's curve. `None` when the ink's lightness is within [`MIN_INK_LIGHTNESS_SPAN`] of
    /// paper white's (a white or nearly white ink), so lightness does not tell its tints apart,
    /// and when the curve has more than [`MAX_INK_TINTS`] stops ([`Self::fits_ink_tints`]).
    pub fn ink_tints(&self, ink: &Color, stop_tints: &[f32]) -> Option<Vec<(f32, f32, f32)>> {
        self.ink_tints_within(ink, stop_tints, MAX_INK_TINTS)
    }
    /// [`Self::ink_tints`] of a curve of at most `most` stops.
    /// The tint is exactly zero between two zero-tint stops or when the search's lower bound stays at zero.
    pub fn ink_tints_within(&self, ink: &Color, stop_tints: &[f32], most: usize) -> Option<Vec<(f32, f32, f32)>> {
        use crate::libraries::srgb_to_oklab;
        let lightness = |c: &Color| srgb_to_oklab(c.to_rgb())[0];
        if lightness(&ink.tinted(0.0)) - lightness(ink) < MIN_INK_LIGHTNESS_SPAN {
            return None;
        }
        let curve: Vec<_> = self.expanded_with_stops().take(most.saturating_add(1)).collect();
        if curve.len() > most {
            return None;
        }
        let tint = |want| {
            let (mut lo, mut hi) = (0.0f32, 1.0f32);
            for _ in 0..TINT_STEPS {
                let mid = (lo + hi) / 2.0;
                if lightness(&ink.tinted(mid)) > want {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            if lo == 0.0 { 0.0 } else { (lo + hi) / 2.0 }
        };
        Some(
            curve
                .into_iter()
                .map(|(t, c, o, _, i, mix)| {
                    let tint = i.and_then(|i| stop_tints.get(i).copied()).unwrap_or_else(|| {
                        let want = match mix {
                            Some((i, _)) if stop_tints.get(i..i + 2).is_some_and(|tints| tints == [0.0, 0.0]) => return 0.0,
                            Some((i, v)) if self.method == GradientMethod::Perceptual && self.stops[i].color != self.stops[i + 1].color => {
                                srgb_to_oklab(perceptual_mix_display(&self.stops[i].color, &self.stops[i + 1].color, v))[0]
                            }
                            _ => lightness(&c),
                        };
                        tint(want)
                    });
                    (t, tint, o)
                })
                .collect(),
        )
    }
    /// Does the gradient's curve ([`Self::expanded`]) have at most [`MAX_INK_TINTS`] stops, so
    /// [`Self::ink_tints`] finds tints for it?
    pub fn fits_ink_tints(&self) -> bool {
        self.curve_fits(MAX_INK_TINTS)
    }
    /// Does the gradient's curve ([`Self::expanded`]) have at most `most` stops?
    pub fn curve_fits(&self, most: usize) -> bool {
        self.expanded().nth(most).is_none()
    }
    /// A Perceptual gradient's curve ([`Self::expanded_stops`]) as mixes of its stops' inks:
    /// (offset, `i`, weight, opacity) at each stop on it, where the inks there are those of stop
    /// `i` and stop `i + 1` mixed linearly at the weight (0..1; 0 on the gradient's own stops).
    /// The weight is the one at which the two stops' colors mixed in display RGB have the OKLab
    /// lightness of the OKLab mix before conversion to the working RGB space, found to
    /// [`TINT_STEPS`] halvings, or the mix position itself when the two colors' lightness differs
    /// by less than [`MIN_INK_LIGHTNESS_SPAN`], or when the display RGB mix's lightness turns back
    /// somewhere on the way from one color's lightness to the other's (checked at
    /// [`INK_MIX_STEPS`] even steps), as from red to blue. `None` for a Classic gradient, for one mixed around the hue
    /// wheel (its colors between two stops are not mixes of the stops' inks), and when the curve
    /// has more than [`MAX_INK_TINTS`] stops ([`Self::fits_ink_tints`]).
    pub fn ink_mixes(&self) -> Option<Vec<(f32, usize, f32, f32)>> {
        self.ink_mixes_within(MAX_INK_TINTS)
    }
    /// [`Self::ink_mixes`] of a curve of at most `most` stops.
    pub fn ink_mixes_within(&self, most: usize) -> Option<Vec<(f32, usize, f32, f32)>> {
        use crate::libraries::srgb_to_oklab;
        if self.method != GradientMethod::Perceptual || !self.curve_fits(most) {
            return None;
        }
        let lightness = |rgb: [f32; 3]| srgb_to_oklab(rgb)[0];
        let curve = self.painted_midpoints();
        let mut out = Vec::new();
        for (i, s) in self.stops.iter().enumerate() {
            out.push((s.offset, i, 0.0, s.opacity));
            let Some(n) = self.stops.get(i + 1) else { continue };
            let (l0, l1) = (lightness(s.color.to_rgb()), lightness(n.color.to_rgb()));
            let mixed_lightness = |w: f32| lightness(s.color.lerp_display(&n.color, w));
            // The mix position itself when the lightness doesn't tell the mixes apart.
            let by_position = (l1 - l0).abs() < MIN_INK_LIGHTNESS_SPAN || {
                let mut previous = mixed_lightness(0.0);
                !(1..=INK_MIX_STEPS).all(|k| {
                    let current = mixed_lightness(k as f32 / INK_MIX_STEPS as f32);
                    let monotonic = (current - previous) * (l1 - l0) >= 0.0;
                    previous = current;
                    monotonic
                })
            };
            // Two stops that look the same may still hold different inks, whose amounts follow the curve.
            let same = GradientStop { offset: n.offset, midpoint: n.midpoint, ..s.clone() } == *n;
            let shaped = if same { MidpointCurve::Straight } else { curve };
            for (t, v, _) in curve_stops(s, n, perceptual_mixes(self.method, shaped, s, n), curve) {
                let weight = if by_position {
                    v
                } else {
                    let want = lightness(perceptual_mix_display(&s.color, &n.color, v));
                    let (mut lo, mut hi) = (0.0f32, 1.0f32);
                    for _ in 0..TINT_STEPS {
                        let mid = (lo + hi) / 2.0;
                        // The mix at `mid` has not yet gone from stop `i`'s lightness to the wanted one.
                        if (mixed_lightness(mid) - want) * (l1 - l0) < 0.0 {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    (lo + hi) / 2.0
                };
                out.push((t, i, weight, s.opacity + (n.opacity - s.opacity) * v));
            }
        }
        Some(out)
    }
    /// A gradient whose stops are all CMYK as a ramp of C, M, Y, K and opacity: the stops' own
    /// inks, the stops an off-center midpoint adds mixed from its two stops' inks
    /// ([`MidpointCurve::stops_between`]), and a Perceptual gradient's curve as
    /// [`Self::ink_mixes`] mixes the inks. `None` when a stop is in another
    /// model, there are no stops, or [`Self::ink_mixes`] gives none for the curve.
    fn ink_ramp(&self) -> Option<Ramp<5>> {
        let inks: Vec<[f32; 4]> = self
            .stops
            .iter()
            .map(|s| match s.color {
                Color::Cmyk { c, m, y, k } => Some([c, m, y, k]),
                _ => None,
            })
            .collect::<Option<_>>()?;
        if inks.is_empty() {
            return None;
        }
        let entry = |i: usize, w: f32, o: f32| {
            let (a, b) = (inks[i], inks.get(i + 1).copied().unwrap_or(inks[i]));
            let [c, m, y, k]: [f32; 4] = std::array::from_fn(|n| a[n] + (b[n] - a[n]) * w);
            [c, m, y, k, o]
        };
        if !self.method.is_classic() {
            return Some(Ramp::from_stops(self.ink_mixes()?.into_iter().map(|(t, i, w, o)| (t, entry(i, w, o))).collect()));
        }
        let curve = self.painted_midpoints();
        let mut stops = Vec::with_capacity(inks.len());
        for (i, s) in self.stops.iter().enumerate() {
            stops.push((s.offset, entry(i, 0.0, s.opacity)));
            if let Some(n) = self.stops.get(i + 1) {
                stops.extend(curve.stops_between(s, n).into_iter().map(|(t, v)| (t, entry(i, v, s.opacity + (n.opacity - s.opacity) * v))));
            }
        }
        Some(Ramp::from_stops(stops))
    }
    /// The same ramp the other way round: the stops in reverse order at mirrored offsets, each
    /// segment's midpoint mirrored with it, and a hue method turned the other way (red to blue
    /// through magenta, reversed, is blue to red through magenta).
    pub fn reverse(&mut self) {
        self.method = self.method.mirrored();
        self.stops.reverse();
        for i in 0..self.stops.len() {
            // A midpoint belongs to the segment after its stop: reversed, stop i's segment is the
            // one the next stop (not yet mirrored) had, measured from the other end.
            let mid = self.stops.get(i + 1).map_or(0.5, |n| 1.0 - n.midpoint);
            if let Some(s) = self.stops.get_mut(i) {
                s.offset = 1.0 - s.offset;
                s.midpoint = mid;
            }
        }
    }
    pub fn sort(&mut self) {
        self.stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    }
    /// The gradient's colors as a Classic gradient: its curve's stops ([`Self::expanded_stops`]) as
    /// stops of their own, mixed in display RGB, within [`PERCEPTUAL_TOLERANCE`] of it. The stops
    /// keep no swatch links, tints or process plates.
    pub fn as_classic_curve(&self) -> Gradient {
        let stops = self.expanded().map(|(t, color, opacity, _)| GradientStop { opacity, ..GradientStop::new(t, color) }).collect();
        Gradient { stops, method: GradientMethod::Classic, midpoints: MidpointCurve::Straight, ..self.clone() }
    }
    /// The part of the gradient from `from` to `to` (0..1, either way round) as a linear gradient
    /// of its own running 0 → 1: the same colours (midpoints become stops, as in
    /// [`Self::expanded_stops`]). One colour throughout when `from == to`.
    pub fn span(&self, from: f32, to: f32) -> Gradient {
        self.span_mixed(from, to, &|a, b, v| self.method.mix(a, b, v))
    }
    /// [`Self::span`] for ink planes: where an end or a midpoint is between two CMYK or two gray
    /// stops of a Classic gradient, its color keeps the amounts of ink the gradient has there.
    pub fn span_in_inks(&self, from: f32, to: f32) -> Gradient {
        self.span_mixed(from, to, &|a, b, v| match (a, b) {
            (Color::Cmyk { .. }, Color::Cmyk { .. }) | (Color::Gray { .. }, Color::Gray { .. }) if self.method.is_classic() => {
                a.lerp_keep_model(b, v)
            }
            _ => self.method.mix(a, b, v),
        })
    }
    /// [`Self::span`], with `mix` giving the colors at its ends and midpoints that are between two
    /// stops.
    fn span_mixed(&self, from: f32, to: f32, mix: &dyn Fn(&Color, &Color, f32) -> Color) -> Gradient {
        if to < from {
            let mut g = self.span_mixed(to, from, mix);
            g.reverse();
            return g;
        }
        // Expanded stops retain their source indices, so even coincident source stops with
        // identical colors keep distinct ink identities. Derived midpoint colors have no index.
        let copied = |offset: f32, color: Color, opacity: f32, source: Option<usize>| {
            source.and_then(|i| self.stops.get(i)).map_or_else(
                || GradientStop { opacity, ..GradientStop::new(offset, color) },
                |s| GradientStop { offset, color, opacity, midpoint: 0.5, ..s.clone() },
            )
        };
        let stop = |offset: f32, t: f32| {
            let (color, opacity) = self.sample_with(t, mix);
            let source = match self.stops.iter().enumerate().find(|(_, s)| t <= s.offset) {
                Some((i, s)) if i == 0 || t == s.offset => Some(i),
                Some(_) => None,
                None => self.stops.len().checked_sub(1),
            };
            copied(offset, color, opacity, source)
        };
        let d = to - from;
        let expanded: Vec<_> = self.expanded_mixed(mix).collect();
        // Where stops share the offset `from` (a sharp step, as where the runs of a repeating
        // gradient meet), the piece starts with the color after the step; sampling gives the one
        // before it.
        let first = match expanded.iter().rev().find(|(t, ..)| *t == from) {
            Some(&(_, color, opacity, _, source, _)) if d > 0.0 => copied(0.0, color, opacity, source),
            _ => stop(0.0, from),
        };
        let mut stops = vec![first];
        if d > 0.0 {
            stops.extend(
                expanded
                    .into_iter()
                    .filter(|(t, ..)| *t > from && *t < to)
                    .map(|(t, color, opacity, _, source, _)| copied((t - from) / d, color, opacity, source)),
            );
        }
        stops.push(stop(1.0, to));
        Gradient::new(GradientKind::Linear, stops)
    }
}

// ---------- stop editing (the Gradient panel, the annotator and agents share these) ----------

/// Fewest stops a gradient keeps: deleting a stop never goes below this.
pub const MIN_STOPS: usize = 2;

/// Put `s` among `stops` (sorted by offset, after stops at the same offset). Returns its index.
fn place_stop(stops: &mut Vec<GradientStop>, s: GradientStop) -> usize {
    let i = stops.iter().position(|o| o.offset > s.offset).unwrap_or(stops.len());
    stops.insert(i, s);
    i
}

/// Insert a stop into `g` at `offset`, sampling color and opacity from `shown` when supplied
/// or from `g` otherwise. The `cmyk` flag selects ink mixing for a shown gradient in a CMYK document.
/// Returns the new stops and the new stop's index.
pub fn insert_stop(g: &Gradient, offset: f32, shown: Option<&Gradient>, cmyk: bool) -> (Vec<GradientStop>, usize) {
    let offset = offset.clamp(0.0, 1.0);
    let (color, opacity) = match shown {
        Some(shown) if cmyk => shown.sample_keep_model(offset),
        _ => shown.unwrap_or(g).sample(offset),
    };
    let mut stops = g.stops.clone();
    let i = place_stop(&mut stops, GradientStop { opacity, ..GradientStop::new(offset, color) });
    (stops, i)
}

/// Remove stop `i`; `None` when that would leave fewer than [`MIN_STOPS`].
pub fn remove_stop(stops: &[GradientStop], i: usize) -> Option<Vec<GradientStop>> {
    if stops.len() <= MIN_STOPS || i >= stops.len() {
        return None;
    }
    let mut v = stops.to_vec();
    v.remove(i);
    Some(v)
}

/// Move stop `i` to `offset`, keeping the list sorted. It keeps to the side it came from among the stops at its new
/// offset, so a stop that only reaches a neighbor's offset does not swap with it. Returns the stops and the stop's new
/// index.
pub fn move_stop(stops: &[GradientStop], i: usize, offset: f32) -> (Vec<GradientStop>, usize) {
    let mut v = stops.to_vec();
    if i >= v.len() {
        return (v, i);
    }
    let mut s = v.remove(i);
    let from = s.offset;
    s.offset = offset.clamp(0.0, 1.0);
    let ni = if s.offset > from {
        let to = v.iter().position(|o| o.offset >= s.offset).unwrap_or(v.len());
        v.insert(to, s);
        to
    } else if s.offset < from {
        place_stop(&mut v, s)
    } else {
        v.insert(i, s);
        i
    };
    (v, ni)
}

/// Add a copy of stop `i` at `offset` (Alt-drag). Returns the stops and the copy's index.
pub fn duplicate_stop(stops: &[GradientStop], i: usize, offset: f32) -> (Vec<GradientStop>, usize) {
    let mut v = stops.to_vec();
    let Some(s) = v.get(i).cloned() else { return (v, i) };
    let ni = place_stop(&mut v, GradientStop { offset: offset.clamp(0.0, 1.0), ..s });
    (v, ni)
}

/// The range a midpoint edit keeps a stop's [`GradientStop::midpoint`] in, as a fraction of the span to the next stop:
/// [`midpoint_from_pos`] and the Gradient panel hold edits to it.
pub const MIDPOINT_RANGE: std::ops::RangeInclusive<f32> = 0.13..=0.87;

/// Absolute position (0..1) of the midpoint diamond after stop `i`.
pub fn midpoint_pos(stops: &[GradientStop], i: usize) -> Option<f32> {
    let (a, b) = (stops.get(i)?, stops.get(i + 1)?);
    Some(a.half_mix_offset(b))
}

/// Inverse of [`midpoint_pos`]: the relative midpoint for an absolute position.
pub fn midpoint_from_pos(stops: &[GradientStop], i: usize, pos: f32) -> Option<f32> {
    let (a, b) = (stops.get(i)?, stops.get(i + 1)?);
    let span = b.offset - a.offset;
    let span = if span > 0.0 { span } else { 1e-6 };
    Some(((pos - a.offset) / span).clamp(*MIDPOINT_RANGE.start(), *MIDPOINT_RANGE.end()))
}

/// Where the gradient sits on an object, in document coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientGeom {
    pub start: Point,
    pub end: Point,
    /// Radial aspect ratio (height / width), 1 = circle.
    #[serde(default = "one64")]
    pub aspect: f64,
    /// A radial gradient's focal point, where its first stop sits (an off-centre radial), in the
    /// same space; inside the extent ellipse. None: the centre (`start`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focal: Option<Point>,
}

/// How far out a focal point may sit, as a fraction of the extent ellipse.
const FOCAL_MAX: f64 = 0.99;

/// Most wedges [`GradientGeom::conic_wedges`] draws a conic gradient as.
pub const MAX_CONIC_WEDGES: usize = 4096;

fn one64() -> f64 {
    1.0
}

/// The exponent of the power of two next to `v`'s size, within the range [`pow2`] gives exactly.
fn exponent(v: f64) -> i32 {
    v.abs().log2().floor().clamp(-1022.0, 1023.0) as i32
}

/// 2 to the power `e`, `e` held to the exponents of the normal numbers of an `f64`. Multiplying or
/// dividing by it changes no digit of a result in that range.
fn pow2(e: i32) -> f64 {
    2f64.powi(e.clamp(-1022, 1023))
}

/// `v` · 2^`e`. The power is applied in three parts, so that a result an `f64` holds is not rounded to
/// 0 or infinity on the way.
fn times_pow2(v: f64, e: i32) -> f64 {
    let top = exponent(v);
    let e = e + top;
    v / pow2(top) * pow2(e / 3) * pow2(e / 3) * pow2(e - 2 * (e / 3))
}

/// The size of `v`'s larger coordinate.
fn vec_size(v: Vec2) -> f64 {
    v.x.abs().max(v.y.abs())
}

/// The coordinates of `m` · `v` for the matrix with the columns (`m0`, `m1`) and (`m2`, `m3`), each as
/// `d` and `e` of `d` · 2^`e`, with `d` about 1 or 0. The powers of two of the coefficients and of the
/// coordinates are added apart from their digits, so that no product is rounded to 0 or infinity.
fn mapped_coords(m: [f64; 4], v: Vec2) -> [(f64, i32); 2] {
    // A value of 0 counts as smaller than any other.
    let split = |v: f64, e: i32| if v == 0.0 { (0.0, -4096) } else { (v / pow2(exponent(v)), e + exponent(v)) };
    let product = |a: f64, b: f64| {
        let ((a, i), (b, j)) = (split(a, 0), split(b, 0));
        split(a * b, i + j)
    };
    let row = |a: (f64, i32), b: (f64, i32)| {
        let e = a.1.max(b.1);
        split(times_pow2(a.0, a.1 - e) + times_pow2(b.0, b.1 - e), e)
    };
    [row(product(m[0], v.x), product(m[2], v.y)), row(product(m[1], v.x), product(m[3], v.y))]
}

/// `m` · `v` as [`mapped_coords`] gives it, as `d` and `e` of `d` · 2^`e`, with the larger coordinate
/// of `d` about 1. A coordinate far smaller than the other can be rounded to 0.
fn mapped(m: [f64; 4], v: Vec2) -> (Vec2, i32) {
    let [x, y] = mapped_coords(m, v);
    let e = x.1.max(y.1);
    (Vec2::new(times_pow2(x.0, x.1 - e), times_pow2(y.0, y.1 - e)), e)
}

/// `v` · 2^`e`, as [`times_pow2`] gives each coordinate.
fn vec_times_pow2(v: Vec2, e: i32) -> Vec2 {
    Vec2::new(times_pow2(v.x, e), times_pow2(v.y, e))
}

/// The determinant of the matrix with the columns (`m0`, `m1`) and (`m2`, `m3`), as `d` and `e` of
/// `d` · 2^`e`. Each column and then each row is divided by the power of two next to its largest
/// coefficient, so that the larger product is about 1 however small, large or far apart the
/// coefficients are. `mul_add` adds back what rounding a product drops, which is all that is left
/// of the determinant of a nearly flat matrix.
fn determinant(m: [f64; 4]) -> (f64, i32) {
    // A coefficient of 0 counts as smaller than any other, however its column is scaled.
    let [e0, e1, e2, e3] = m.map(|v| if v == 0.0 { -4096 } else { exponent(v) });
    let (c0, c1) = (e0.max(e1), e2.max(e3));
    let (r0, r1) = ((e0 - c0).max(e2 - c1), (e1 - c0).max(e3 - c1));
    let [n0, n1, n2, n3] = [m[0] / pow2(c0 + r0), m[1] / pow2(c0 + r1), m[2] / pow2(c1 + r0), m[3] / pow2(c1 + r1)];
    let n12 = n1 * n2;
    (n0.mul_add(n3, -n12) - n1.mul_add(n2, -n12), c0 + c1 + r0 + r1)
}

impl GradientGeom {
    /// The aspect ratios an edit of a gradient or a plug-in may set, by size (a conic's may be negative).
    /// A transform can take a placement's aspect past them, and a gradient that is given whole keeps the
    /// one it has, within [`Self::clamp_drawn_aspect`].
    pub const ASPECT_RANGE: std::ops::RangeInclusive<f64> = 0.005..=327.67;

    /// The aspect ratios, by size, whose extent is drawn from finite numbers and is not flat.
    pub const DRAWN_ASPECT_RANGE: std::ops::RangeInclusive<f64> = 1e-12..=1e12;

    /// The aspect ratios with which the circle of a radial gradient is squashed ([`Self::radial_squash`]). The
    /// single-precision numbers of a PDF file and of the canvas still hold such a squash at any angle.
    pub const SQUASH_RANGE: std::ops::RangeInclusive<f64> = 1e-3..=1e4;

    /// Aspect `a` with its size held to [`Self::ASPECT_RANGE`] and its sign kept.
    pub fn clamp_aspect(a: f64) -> f64 {
        Self::hold_aspect(a, &Self::ASPECT_RANGE)
    }

    /// Aspect `a` with its size held to the ratios that a gradient of `kind` is drawn with and its sign kept: to
    /// [`Self::SQUASH_RANGE`] for a radial one and to [`Self::DRAWN_ASPECT_RANGE`] for the others.
    pub fn clamp_drawn_aspect(kind: GradientKind, a: f64) -> f64 {
        Self::hold_aspect(a, if kind == GradientKind::Radial { &Self::SQUASH_RANGE } else { &Self::DRAWN_ASPECT_RANGE })
    }

    /// Aspect `a` with its size held to `range` and its sign kept.
    fn hold_aspect(a: f64, range: &std::ops::RangeInclusive<f64>) -> f64 {
        a.abs().clamp(*range.start(), *range.end()).copysign(a)
    }

    /// This placement as a gradient of `kind` keeps it. A negative aspect mirrors a conic's sweep.
    /// For the other kinds, which a file can hold with one, it gives the same extent as its size.
    pub fn kept_as(mut self, kind: GradientKind) -> Self {
        if kind != GradientKind::Conic {
            self.aspect = self.aspect.abs();
        }
        self
    }

    /// This placement as a gradient of `kind` is drawn: [`Self::kept_as`], where a radial's aspect outside
    /// [`Self::SQUASH_RANGE`] is the nearest end of that range, with the focal point at its place in the
    /// extent ellipse.
    pub fn drawn_as(self, kind: GradientKind) -> Self {
        let kept = self.kept_as(kind);
        if kind != GradientKind::Radial || kept.aspect.is_nan() || Self::SQUASH_RANGE.contains(&kept.aspect) {
            return kept;
        }
        let mut drawn = Self { aspect: Self::clamp_drawn_aspect(kind, kept.aspect), ..kept };
        // The focal point of a flat ellipse has no place in it to keep.
        let stretch = if kept.unit_frame().is_some() { drawn.aspect / kept.aspect } else { 1.0 };
        let along = kept.end - kept.start;
        let across = Vec2::new(-along.y, along.x);
        drawn.set_focal(kept.focal.map(|focal| {
            let from = focal - kept.start;
            kept.start + along * (from.dot(along) / along.hypot2()) + across * (from.dot(across) / along.hypot2() * stretch)
        }));
        drawn
    }

    /// Default placement for a bounding box: linear spans the box through the centre at `angle_deg`,
    /// radial and conic are centered with radius = half the larger dimension and their vector at
    /// `angle_deg`, and diamond is centered with its vector at `angle_deg`, its square's edge
    /// running through the box's farthest corner (at 0 or 90 degrees, through all four).
    pub fn fit(kind: GradientKind, b: Rect, angle_deg: f64) -> Self {
        let c = b.center();
        let a = angle_deg.to_radians();
        let d = Vec2::new(a.cos(), -a.sin());
        match kind {
            GradientKind::Radial | GradientKind::Conic => Self { start: c, end: c + d * (b.width().max(b.height()) / 2.0), aspect: 1.0, focal: None },
            GradientKind::Diamond => {
                // The square through the box's farthest corner: the largest reach along the vector
                // plus across it, at one corner.
                let (w, h) = (b.width() / 2.0, b.height() / 2.0);
                let level = |x: f64, y: f64| (x * d.x + y * d.y).abs() + (y * d.x - x * d.y).abs();
                let half = level(w, h).max(level(w, -h));
                Self { start: c, end: c + d * half, aspect: 1.0, focal: None }
            }
            _ => {
                // Project the box corners onto the direction to cover the whole box.
                let half = (b.width() * d.x.abs() + b.height() * d.y.abs()) / 2.0;
                Self { start: c - d * half, end: c + d * half, aspect: 1.0, focal: None }
            }
        }
    }

    /// Map the placement through `a` so the gradient follows its object exactly.
    ///
    /// Linear (and freeform) gradients keep their isolines: the new vector is the normal to the
    /// mapped isolines, reaching the line the old end maps onto. Radial gradients map their ellipse
    /// (the radius along the vector, `aspect` × the radius across it); its principal axes give the
    /// new end (on the axis nearest the mapped vector) and aspect. Conic gradients keep their
    /// vector exactly (where the sweep starts, so the seam stays in place) and take the mapped
    /// extent across it as their aspect, its sign flipping under a mirror so the sweep turns the
    /// other way: exact for moves, rotations, uniform scales and mirrors, and the nearest frame
    /// that keeps the seam under a shear or a non-uniform scale. A conic whose vector has no
    /// length, or whose aspect is 0, still has the sign of its aspect flipped by a mirror.
    /// Diamond gradients keep their vector (a corner of the square) the same way, with the size
    /// of the mapped extent across it as their aspect: exact for moves, rotations, scales along or
    /// across the vector and mirrors, and the nearest square stretched across its vector under a
    /// shear or another scale.
    pub fn transform(&mut self, a: Affine, kind: GradientKind) {
        let [m0, m1, m2, m3, _, _] = a.as_coeffs();
        let m = [m0, m1, m2, m3];
        // The two products of a coordinate can be past the largest `f64` when their sum is not.
        let lin = |v: Vec2| {
            let [x, y] = mapped_coords(m, v).map(|(d, e)| times_pow2(d, e));
            Vec2::new(x, y)
        };
        let place = |p: Point| (lin(p.to_vec2()) + a.translation()).to_point();
        // The focal point is a point like any other.
        self.focal = self.focal.map(place);
        let perp = |v: Vec2| Vec2::new(-v.y, v.x);
        let start = place(self.start);
        let u = self.end - self.start;
        let (det, det_exp) = determinant(m);
        let mirror = det < 0.0;
        // The determinant of the mapped vector and the mapped extent across it, divided by
        // `len2` · 2^(2 `exp`), a squared length, as `d` and `e` of `d` · 2^`e`. The determinant is
        // that of `a` times the vector's squared length times the aspect. The digits of every
        // factor, the aspect's included, are multiplied apart from their powers of two, so that
        // nothing is rounded to 0 or infinity on the way.
        let (before, size) = (self.aspect / pow2(exponent(self.aspect)), exponent(self.aspect));
        let det_over = |len2: f64, exp: i32| {
            let along = exponent(vec_size(u));
            (before * (det * (u / pow2(along)).hypot2() / len2), det_exp + 2 * (along - exp) + size)
        };
        // The mapped extent across `lu`, the mapped vector, as a fraction of the length of `lu`.
        let across = |lu: Vec2| {
            let exp = exponent(vec_size(lu));
            let (digits, e) = det_over((lu / pow2(exp)).hypot2(), exp);
            times_pow2(digits, e)
        };
        if u.hypot2() < 1e-18 {
            self.start = start;
            self.end = start;
            if kind == GradientKind::Conic && mirror {
                self.aspect = -self.aspect;
            }
            return;
        }
        if kind == GradientKind::Conic {
            let lu = lin(u);
            self.start = start;
            self.end = start + lu;
            let aspect = across(lu);
            self.aspect = match (lu.hypot2() > 1e-18 && aspect.is_finite(), aspect == 0.0) {
                (false, _) => 1.0,
                // A flat extent keeps its sign, so a mirror still turns the sweep the other way.
                (true, true) => 0.0f64.copysign(if self.aspect.is_sign_negative() != mirror { -1.0 } else { 1.0 }),
                (true, false) => aspect,
            };
            return;
        }
        if kind == GradientKind::Diamond {
            let lu = lin(u);
            self.start = start;
            self.end = start + lu;
            let aspect = across(lu).abs();
            self.aspect = if lu.hypot2() > 1e-18 && aspect.is_finite() { aspect } else { 1.0 };
            return;
        }
        if kind != GradientKind::Radial {
            let far = place(self.end);
            // The mapped extent across the vector can be past the largest `f64` when the end is not.
            // Only its direction is used.
            let (across, exp) = mapped(m, perp(u));
            let n = perp(across);
            self.start = start;
            self.end = if times_pow2(n.hypot(), exp) > 1e-9 {
                let reach = far - start;
                let size = pow2(exponent(vec_size(reach)));
                start + n * ((reach / size).dot(n) / n.hypot2()) * size
            } else {
                far
            };
            return;
        }
        // Both axes over the power of two next to their largest coordinate, so that no square below
        // is past the largest `f64`. The aspect's power of two is added to that of the axis across
        // the vector, which can be past the largest `f64` when the end and the aspect are not.
        let ((along, lu_exp), (lw, lw_exp)) = (mapped(m, u), mapped(m, perp(u)));
        // A flat ellipse has no axis across the vector to scale by.
        let lw_exp = if before == 0.0 { lu_exp } else { lw_exp + size };
        let scale = lu_exp.max(lw_exp);
        let (lu, lw) = (vec_times_pow2(along, lu_exp - scale), vec_times_pow2(lw * before, lw_exp - scale));
        // Eigen-decomposition of M·Mᵀ with M = [lu lw]: the mapped ellipse's axes and squared radii.
        let p = lu.x * lu.x + lw.x * lw.x;
        let q = lu.y * lu.y + lw.y * lw.y;
        let r = lu.x * lu.y + lw.x * lw.y;
        let disc = ((p - q).powi(2) + 4.0 * r * r).sqrt();
        let s1 = ((p + q + disc) / 2.0).max(0.0).sqrt();
        // The new vector's length is `len` · 2^`len_exp`. Its direction is compared with `along`, the
        // mapped vector before `scale`, which can round `lu` to 0.
        let (axis, len, len_exp, aspect) = if disc <= 1e-12 * (p + q) {
            // A circle: every direction is an axis, so keep the mapped vector's.
            (along / along.hypot().max(1e-300), s1, scale, 1.0)
        } else {
            // The radii multiply to |det M|, 0 when `a` is flat, so the smaller one over the larger
            // is |det M| / s1². `p + q - disc` would round a thin ellipse's smaller radius to 0.
            let (ratio, e) = det_over(s1 * s1, scale);
            let ratio = ratio.abs();
            let th = 0.5 * (2.0 * r).atan2(p - q);
            let e1 = Vec2::new(th.cos(), th.sin());
            let e2 = perp(e1);
            if e1.dot(along).abs() >= e2.dot(along).abs() {
                (e1, s1, scale, times_pow2(ratio, e))
            } else {
                (e2, ratio * s1, scale + e, times_pow2(1.0 / ratio, -e))
            }
        };
        let axis = if axis.dot(along) < 0.0 { -axis } else { axis };
        self.start = start;
        self.end = start + vec_times_pow2(axis * len, len_exp);
        self.aspect = if times_pow2(len, len_exp) > 1e-12 && aspect.is_finite() { aspect } else { 1.0 };
    }

    /// Move the placement from box `from` to box `to`: the start and end keep their position
    /// relative to the box (along a side `from` has no extent on, their offset from its centre).
    /// The aspect ratio is kept.
    pub fn rebase(&mut self, from: Rect, to: Rect) {
        self.start = rebase_point(self.start, from, to);
        self.end = rebase_point(self.end, from, to);
        self.focal = self.focal.map(|f| rebase_point(f, from, to));
    }

    /// The middle of a `kind` gradient's placement: the start of a centered one, else the middle
    /// of the vector.
    fn middle(&self, kind: GradientKind) -> Point {
        if kind.is_centered() { self.start } else { self.start.midpoint(self.end) }
    }

    /// This placement with its middle at `middle` and its vector `vector`, its aspect kept.
    fn with_vector(&self, kind: GradientKind, middle: Point, vector: Vec2) -> Self {
        let start = if kind.is_centered() { middle } else { middle - vector / 2.0 };
        Self { start, end: start + vector, aspect: self.aspect, focal: None }
    }

    /// Move the placement from box `from` to box `to` as a gradient fitted to the box moves: its
    /// middle keeps its position relative to the box (as [`Self::rebase`] moves a point), its
    /// angle and aspect stay, and its length keeps its ratio to the length [`Self::fit`] gives at
    /// that angle. The focal point keeps its place in the extent ellipse.
    pub fn refit(&mut self, kind: GradientKind, from: Rect, to: Rect) {
        let before = *self;
        let angle = self.angle_deg();
        let fitted = Self::fit(kind, from, angle).length();
        let scale = if fitted > 1e-9 { Self::fit(kind, to, angle).length() / fitted } else { 1.0 };
        *self = self.with_vector(kind, rebase_point(self.middle(kind), from, to), (self.end - self.start) * scale);
        self.keep_focal_from(&before);
    }

    /// The shorter turn from gradient angle `from` to `to`, with angles in counterclockwise degrees.
    /// Within a thousandth of a degree of a half turn, it takes the way whose halfway direction
    /// points upward, or rightward when both halfway directions are level (a sine of at most 1e-4),
    /// even if that way is slightly longer.
    pub fn shorter_turn(from: f64, to: f64) -> f64 {
        const HALF_TURN: f64 = 180.0 - 1e-3;
        let turn = (to - from + 180.0).rem_euclid(360.0) - 180.0;
        if turn.abs() < HALF_TURN {
            return turn;
        }
        // The direction halfway. The other way round passes through the opposite one.
        let (rise, run) = (from + turn / 2.0).to_radians().sin_cos();
        let keep = if rise.abs() > 1e-4 { rise > 0.0 } else { run > 0.0 };
        if keep { turn } else { turn - 360.0_f64.copysign(turn) }
    }

    /// The placement of a `kind` gradient at `t` between this one (0) and `other` (1): the middle,
    /// length and aspect between theirs, the vector turned by [`Self::shorter_turn`], and the focal
    /// point between their places in the extent ellipses. A vector without length takes the other's
    /// direction. Between a conic and a mirrored one, the sweep turns over halfway.
    pub fn lerp(&self, other: &Self, kind: GradientKind, t: f64) -> Self {
        if self == other && self.aspect.is_sign_negative() == other.aspect.is_sign_negative() {
            return *self;
        }
        let (one, other) = (self.kept_as(kind), other.kept_as(kind));
        let mix = |a: f64, b: f64| a + (b - a) * t;
        let (u, v) = (one.end - one.start, other.end - other.start);
        let (from, to) = match (u.hypot() > 1e-9, v.hypot() > 1e-9) {
            (true, false) => (u.atan2(), u.atan2()),
            (false, true) => (v.atan2(), v.atan2()),
            _ => (u.atan2(), v.atan2()),
        };
        // Vector angles run clockwise on the page, gradient angles counterclockwise.
        let turn = -Self::shorter_turn(-from.to_degrees(), -to.to_degrees()).to_radians();
        let vector = Vec2::from_angle(from + turn * t) * mix(u.hypot(), v.hypot());
        let mut out = one.with_vector(kind, one.middle(kind).lerp(other.middle(kind), t), vector);
        out.aspect = mix(one.aspect.abs(), other.aspect.abs()).copysign(if t < 0.5 { one.aspect } else { other.aspect });
        if one.focal.is_some() || other.focal.is_some() {
            let place = |g: &Self| g.unit_frame().map(|m| m.inverse() * g.focal_point());
            let (a, b) = (place(&one), place(&other));
            if let (Some(a), Some(b), Some(m)) = (a.or(b), b.or(a), out.unit_frame()) {
                out.set_focal(Some(m * a.lerp(b, t)));
            }
        }
        out
    }

    /// The gradient parameter (0 at the start, 1 at the end) at document point `p`: the projection
    /// onto the vector for linear gradients, the elliptical radius (honouring `aspect`) for radial,
    /// measured from the focal point (each level is the ellipse scaled about the line from the
    /// focal point to the centre). For conic gradients it is the turn from the vector in
    /// [`Self::conic_frame`], clockwise on the page (counterclockwise when mirrored), in 0..=1.
    /// For diamond gradients it is the size of the square through `p`, as a fraction of the one
    /// [`Self::diamond_frame`] gives (1 everywhere for a diamond without a frame).
    pub fn param_at(&self, kind: GradientKind, p: Point) -> f64 {
        if kind == GradientKind::Conic {
            let q = (self.conic_frame().inverse() * p).to_vec2();
            let t = q.y.atan2(q.x) / std::f64::consts::TAU;
            let t = if t < 0.0 { t + 1.0 } else { t };
            return if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        }
        if kind == GradientKind::Diamond {
            // Without a frame the square has no inside: every point is past its edge.
            let Some(m) = self.diamond_frame() else { return 1.0 };
            let q = (m.inverse() * p).to_vec2();
            let t = q.x.abs() + q.y.abs();
            return if t.is_nan() { 1.0 } else { t };
        }
        let u = self.end - self.start;
        if u.hypot2() < 1e-18 {
            return 0.0;
        }
        if kind != GradientKind::Radial {
            return (p - self.start).dot(u) / u.hypot2();
        }
        let Some(to_unit) = self.unit_frame().map(|m| m.inverse()) else { return 0.0 };
        let q = (to_unit * p).to_vec2();
        let Some(f) = self.focal.map(|f| (to_unit * f).to_vec2()) else { return q.hypot() };
        // The level t through q: |q - f(1 - t)| = t, the root at t >= 0 (|f| < 1).
        let d = q - f;
        let a = f.hypot2() - 1.0;
        if a.abs() < 1e-12 {
            return q.hypot();
        }
        let b = d.dot(f);
        (-b - (b * b - a * d.hypot2()).max(0.0).sqrt()) / a
    }

    /// The map from the unit circle onto a radial's (or conic's) extent ellipse: (1, 0) to the
    /// end, (0, 1) to `aspect` × the radius across the vector (a conic's negative aspect mirrors
    /// it). None when the ellipse is flat (no inverse).
    pub fn unit_frame(&self) -> Option<Affine> {
        let u = self.end - self.start;
        (u.hypot2() * self.aspect.abs() > 1e-18).then(|| Affine::new([u.x, u.y, -u.y * self.aspect, u.x * self.aspect, self.start.x, self.start.y]))
    }

    /// The frame a conic gradient sweeps in: its [`Self::unit_frame`], or, when the extent
    /// ellipse is flat or not finite (a vector without length, an aspect of 0, or a file's
    /// out-of-range numbers), the unit circle about the start turning from the vector's direction
    /// (from the right when the vector has none), mirrored by a negative aspect. The canvas,
    /// Expand and every export draw a conic in this frame.
    pub fn conic_frame(&self) -> Affine {
        if let Some(m) = self.unit_frame().filter(|m| m.is_finite() && m.determinant().abs() > 1e-18) {
            return m;
        }
        if !self.start.is_finite() {
            return Affine::IDENTITY;
        }
        let u = self.end - self.start;
        let len = u.hypot();
        let d = if len.is_finite() && len > 1e-9 { u / len } else { Vec2::new(1.0, 0.0) };
        let s = if self.aspect.is_sign_negative() && !self.aspect.is_nan() { -1.0 } else { 1.0 };
        Affine::new([d.x, d.y, -d.y * s, d.x * s, self.start.x, self.start.y])
    }

    /// Is the sweep mirrored (counterclockwise on the page): a conic's negative aspect?
    pub fn is_mirrored(&self) -> bool {
        self.conic_frame().determinant() < 0.0
    }

    /// A conic gradient as `n` solid wedges around its center (at most [`MAX_CONIC_WEDGES`]), for
    /// formats without conic gradients: each wedge's outline (the center, then an arc that
    /// reaches past every corner of `b`) and the turn its color is sampled at (its middle). With
    /// `overlap` (opaque stops), each wedge runs on to the seam and the next is drawn over it, so
    /// no hairline of what lies below shows between neighbors and the seam stays sharp.
    pub fn conic_wedges(&self, b: Rect, n: usize, overlap: bool) -> Vec<(Vec<Point>, f64)> {
        self.conic_wedges_until(b, n, |k, n| if overlap { n as f64 } else { (k + 1) as f64 })
    }

    /// [`Self::conic_wedges`], where wedge `k` of `n` ends at `end(k, n)`, counted in wedges.
    /// It covers its own part of the turn at least. NaN and negative infinity end at the wedge's
    /// own edge. Positive infinity extends to the seam.
    pub fn conic_wedges_until(&self, b: Rect, n: usize, end: impl Fn(usize, usize) -> f64) -> Vec<(Vec<Point>, f64)> {
        let n = n.clamp(1, MAX_CONIC_WEDGES);
        let frame = self.conic_frame();
        let r = fan_radius(frame, b);
        (0..n)
            .map(|k| {
                let from = k as f64 / n as f64;
                let to = end(k, n).max((k + 1) as f64).min(n as f64) / n as f64;
                (fan(frame, r, from, to), (k as f64 + 0.5) / n as f64)
            })
            .collect()
    }

    /// The frame a diamond gradient is drawn in: its [`Self::unit_frame`], which maps the square
    /// with corners (±1, 0) and (0, ±1) onto the diamond (its first corner at the end of the
    /// vector). `None` when the square is flat or not finite (a vector without length, an aspect
    /// of 0, or a file's out-of-range numbers): such a diamond has no inside, and every point
    /// takes its last stop.
    pub fn diamond_frame(&self) -> Option<Affine> {
        self.unit_frame().filter(|m| m.is_finite() && m.determinant().abs() > 1e-18)
    }

    /// A diamond gradient as four linear gradients, one for each quadrant of its
    /// [`Self::diamond_frame`], for formats without diamond gradients: each quadrant's outline (the
    /// center, then an arc that reaches past every corner of `b`) and the linear gradient that
    /// equals the diamond there (its stops run across the square's edge in that quadrant), in the
    /// order they are drawn. Each of the first three runs on past its last edge under the next,
    /// and the first also back past its first edge under the last, so every edge drawn lies on
    /// the quadrant before it and no hairline of what lies below shows between them; where they
    /// overlap, translucent stops would add up, so the stops must be opaque. `None` for a diamond
    /// without a frame.
    pub fn diamond_quadrants(&self, b: Rect) -> Option<[(Vec<Point>, GradientGeom); 4]> {
        let frame = self.diamond_frame()?;
        let r = fan_radius(frame, b);
        Some(std::array::from_fn(|k| {
            let first = k as f64 / 4.0;
            let (from, to) = match k {
                0 => (-0.125, 0.375),
                3 => (0.75, 1.0),
                _ => (first, first + 0.375),
            };
            // The quadrant's corner of the square, halfway along whose edge t is 1/2.
            let (sx, sy) = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)][k];
            let mut geom = GradientGeom { start: Point::ORIGIN, end: Point::new(sx / 2.0, sy / 2.0), aspect: 1.0, focal: None };
            geom.transform(frame, GradientKind::Linear);
            (fan(frame, r, from, to), geom)
        }))
    }

    /// The linear gradient closest to a file's shading between two circles (center and radius, the
    /// start circle first) on a narrow cone, for one that extends (`extend`: before the start, past
    /// the end) past the smaller circle, on to the tip of the cone. A radial gradient's focal point
    /// stays inside its extent, so it would give that tip the color of the larger circle. This one
    /// runs between the points where the circles' trailing edges cross the line through their
    /// centers: on that line its colors are the shading's, and away from it they are the further
    /// off the wider the cone. `None` for any other shading, among them one that doesn't extend
    /// past its end circle and has the smaller circle at its start: inside the end circle it shows
    /// the circles' leading edges.
    pub fn along_cone(start: (Point, f64), end: (Point, f64), extend: [bool; 2]) -> Option<GradientGeom> {
        // The most the radii may differ, as a part of the distance between the centers: the sides
        // of the cone then meet at 60 degrees or less.
        const NARROW: f64 = 0.5;
        let ((c0, r0), (c1, r1)) = (start, end);
        let tip = extend[1] && (r0 > r1 || extend[0]);
        let d = (c1 - c0).hypot();
        if !tip || r0.min(r1) <= 1e-9 || !d.is_finite() || d < 1e-9 || (r1 - r0).abs() > d * NARROW {
            return None;
        }
        let u = (c1 - c0) / d;
        Some(GradientGeom { start: c0 - u * r0, end: c1 - u * r1, aspect: 1.0, focal: None })
    }

    /// The map that squashes a radial gradient's circle (centre `start`, radius the vector's
    /// length) into its extent ellipse: by `aspect` across the vector, about the centre. An aspect outside
    /// [`Self::SQUASH_RANGE`] counts as the nearest end of that range.
    pub fn radial_squash(&self) -> Affine {
        let angle = (self.end - self.start).atan2();
        let c = self.start.to_vec2();
        let across = self.aspect.max(*Self::SQUASH_RANGE.start()).min(*Self::SQUASH_RANGE.end());
        Affine::translate(c) * Affine::rotate(angle) * Affine::scale_non_uniform(1.0, across) * Affine::rotate(-angle) * Affine::translate(-c)
    }

    /// Where a radial gradient's first stop sits: its focal point, else its centre.
    pub fn focal_point(&self) -> Point {
        self.focal.unwrap_or(self.start)
    }

    /// Set the focal point, pulled inside the extent ellipse; one on the centre (or a gradient
    /// with no extent) has none.
    pub fn set_focal(&mut self, f: Option<Point>) {
        self.focal = f.and_then(|f| {
            let m = self.unit_frame()?;
            let q = (m.inverse() * f).to_vec2();
            let r = q.hypot();
            (r > 1e-6).then(|| if r > FOCAL_MAX { m * (q * (FOCAL_MAX / r)).to_point() } else { f })
        });
    }

    /// After a change of the vector or aspect from `before`, put the focal point back where it
    /// was relative to the extent ellipse.
    pub fn keep_focal_from(&mut self, before: &GradientGeom) {
        let rel = before.focal.zip(before.unit_frame()).map(|(f, m)| m.inverse() * f);
        self.focal = None;
        if let (Some(q), Some(m)) = (rel, self.unit_frame()) {
            self.set_focal(Some(m * q));
        }
    }
    /// The placement whose level `t` is this one's level `k`·`t` (`k` > 0), for a linear, radial or
    /// diamond gradient: the vector `k` times as long from the same start, and for an off-center
    /// radial the extent ellipse scaled `k` times about the focal point, which stays. A conic keeps
    /// its placement (its level is a turn).
    pub fn levels_scaled(&self, kind: GradientKind, k: f64) -> GradientGeom {
        if kind == GradientKind::Conic || !(k.is_finite() && k > 0.0) {
            return *self;
        }
        let u = self.end - self.start;
        let mut out = *self;
        if kind == GradientKind::Radial
            && let (Some(f), Some(frame)) = (self.focal, self.unit_frame())
        {
            // Level t of an off-center radial is the extent ellipse scaled by t about the line
            // from the focal point to the center: the new center sits on that line, `k` times as
            // far from the focal point.
            let f = (frame.inverse() * f).to_vec2();
            out.start = frame * (f * (1.0 - k)).to_point();
        }
        out.end = out.start + u * k;
        out
    }

    /// The placement over which one run of the stops of a gradient that repeats `n` times along
    /// its vector lies ([`Self::levels_scaled`] by 1/`n`).
    pub fn period(&self, kind: GradientKind, n: u32) -> GradientGeom {
        self.levels_scaled(kind, 1.0 / f64::from(n.max(1)))
    }

    pub fn angle_deg(&self) -> f64 {
        let v = self.end - self.start;
        (-v.y).atan2(v.x).to_degrees()
    }
    pub fn length(&self) -> f64 {
        (self.end - self.start).hypot()
    }
}

/// Arc points of [`fan`] are at most this much of a turn apart.
const FAN_ARC: f64 = 1.0 / 32.0;

/// The radius of the unit circle of `frame` at which the chords of [`fan`]'s arcs stay outside
/// every corner of `b`.
fn fan_radius(frame: Affine, b: Rect) -> f64 {
    let to_unit = frame.inverse();
    let corners = [b.origin(), Point::new(b.x1, b.y0), Point::new(b.x1, b.y1), Point::new(b.x0, b.y1)];
    let reach = corners.iter().map(|&c| (to_unit * c).to_vec2().hypot()).fold(0.0f64, f64::max).max(1e-6);
    let reach = if reach.is_finite() { reach * 1.01 } else { 1.0 };
    reach / (std::f64::consts::PI * FAN_ARC).cos()
}

/// The sector of `frame`'s unit circle, scaled to radius `r`, from turn `from` to turn `to`
/// (counted from the frame's x axis toward its y axis) as an outline: the center, then points on
/// the arc at most [`FAN_ARC`] of a turn apart.
fn fan(frame: Affine, r: f64, from: f64, to: f64) -> Vec<Point> {
    let at = |turn: f64| {
        let a = turn * std::f64::consts::TAU;
        frame * Point::new(r * a.cos(), r * a.sin())
    };
    let steps = ((to - from) / FAN_ARC).ceil().max(1.0) as usize;
    let mut pts = Vec::with_capacity(steps + 2);
    pts.push(frame * Point::ORIGIN);
    pts.extend((0..=steps).map(|i| at(from + (to - from) * i as f64 / steps as f64)));
    pts
}

/// `p` moved from box `from` to box `to`, keeping its position relative to the box (along a side
/// `from` has no extent on, its offset from the centre).
fn rebase_point(p: Point, from: Rect, to: Rect) -> Point {
    let axis = |v: f64, a0: f64, a1: f64, b0: f64, b1: f64| {
        if (a1 - a0).abs() > 1e-12 { b0 + (v - a0) / (a1 - a0) * (b1 - b0) } else { v - (a0 + a1) / 2.0 + (b0 + b1) / 2.0 }
    };
    Point::new(axis(p.x, from.x0, from.x1, to.x0, to.x1), axis(p.y, from.y0, from.y1, to.y0, to.y1))
}

/// A gradient applied to a fill or stroke.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientPaint {
    pub gradient: Gradient,
    /// None = fit to the object's bounds at `angle` each render (fresh gradients behave like this).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geom: Option<GradientGeom>,
    #[serde(default)]
    pub angle: f64,
    /// Name of the gradient swatch, if linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swatch: Option<String>,
    /// A freeform gradient's points, in the same space as `geom` (None: placed automatically on
    /// the object's box each render, coloured along the stops).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freeform: Option<Freeform>,
    /// Distance and direction for a contour gradient, independent of any gradient vector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contour: Option<ContourGradient>,
    /// The aspect ratio and focal point that a radial, conic or diamond gradient without a `geom`
    /// has on each box it is fitted to: those of this placement, the focal point relative to its
    /// ellipse. Its vector is not used. None: an aspect ratio of 1 and a centered focal point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<GradientGeom>,
}

impl GradientPaint {
    pub fn new(gradient: Gradient) -> Self {
        Self { gradient, geom: None, angle: 0.0, swatch: None, freeform: None, contour: None, shape: None }
    }
    /// The [`Self::shape`] that gives this gradient without its `geom` the aspect ratio and focal
    /// point it has now. `None` for a kind that has neither, and for a round, centered gradient.
    pub fn own_shape(&self) -> Option<GradientGeom> {
        let kind = self.gradient.kind;
        if !kind.is_centered() {
            return None;
        }
        let Some(geom) = self.geom.filter(|geom| geom.aspect.is_finite()) else { return self.shape.map(|shape| shape.kept_as(kind)) };
        let shape = Self::on_unit_box(kind, Some(geom));
        (shape.aspect != 1.0 || shape.focal.is_some()).then_some(shape)
    }

    /// The fit of a `kind` gradient to the unit box at 0 degrees, with the aspect ratio and focal point of `shape`.
    fn on_unit_box(kind: GradientKind, shape: Option<GradientGeom>) -> GradientGeom {
        let mut geom = GradientGeom::fit(kind, Rect::new(0.0, 0.0, 1.0, 1.0), 0.0);
        if let Some(shape) = shape.filter(|shape| kind.is_centered() && shape.aspect.is_finite()) {
            let shape = shape.kept_as(kind);
            geom.aspect = shape.aspect;
            geom.keep_focal_from(&shape);
        }
        geom
    }

    /// The [`Self::shape`] at `t` between this gradient (0) and `other` (1), which is of the same kind and is fitted to its
    /// box too: the aspect ratio and focal point between theirs, as [`GradientGeom::lerp`] gives them.
    pub fn shape_between(&self, other: &Self, t: f64) -> Option<GradientGeom> {
        // A conic gradient sweeps by the sign of its aspect ratio, that of a zero too.
        let mirrored = |shape: Option<GradientGeom>| shape.is_some_and(|shape| shape.aspect.is_sign_negative());
        if self.shape == other.shape && mirrored(self.shape) == mirrored(other.shape) {
            return self.shape;
        }
        let kind = self.gradient.kind;
        let geom = Self::on_unit_box(kind, self.shape).lerp(&Self::on_unit_box(kind, other.shape), kind, t);
        Self { geom: Some(geom), ..Self::new(Gradient { kind, ..Gradient::default() }) }.own_shape()
    }

    /// Does an axial or radial gradient change color within `near` of its start, and of its end,
    /// where it pads? A radial one doesn't pad at its start.
    fn hard_padding(&self, near: f64) -> (bool, bool) {
        let g = &self.gradient;
        if g.is_spread() || !matches!(g.kind, GradientKind::Linear | GradientKind::Radial) {
            return (false, false);
        }
        let stops = g.stops.as_slice();
        let first = matches!(stops, [a, b, ..] if a.offset == 0.0 && f64::from(b.offset) <= near);
        let last = matches!(stops, [.., a, b] if b.offset == 1.0 && f64::from(a.offset) >= 1.0 - near);
        (g.kind == GradientKind::Linear && first, last)
    }

    /// Represent a hard padded end as an explicit constant span for a shading that skips
    /// zero-width intervals. The original transitions stay in place, and the outside color
    /// keeps its opacity, swatch link and ink amounts. This is for drawing or export only.
    pub fn with_hard_padding(&self, bounds: Rect, padding: f64) -> Option<Self> {
        self.padded_ends(bounds, padding, 0.0)
    }

    /// [`Self::with_hard_padding`] for a lookup table whose cells are `cell` wide, which also misses
    /// the color at an end whose interval is narrower than a cell.
    pub fn with_drawn_padding(&self, bounds: Rect, cell: f64) -> Option<Self> {
        self.padded_ends(bounds, cell, cell)
    }

    /// The ends that change color within `near` ([`Self::hard_padding`]) with a constant span of
    /// `padding` before them.
    fn padded_ends(&self, bounds: Rect, padding: f64, near: f64) -> Option<Self> {
        let (at_start, at_end) = self.hard_padding(near);
        if !(at_start || at_end) || !padding.is_finite() || padding <= 0.0 {
            return None;
        }
        let g = &self.gradient;
        let geom = self.resolve(bounds);
        if !geom.length().is_finite() || geom.length() < 1e-9 {
            return None;
        }
        let (first, last) = (g.stops.first()?, g.stops.last()?);
        let lo = if at_start { -padding } else { 0.0 };
        let hi = if at_end { 1.0 + padding } else { 1.0 };
        let span = hi - lo;
        let geom = match g.kind {
            GradientKind::Linear => GradientGeom { start: geom.start.lerp(geom.end, lo), end: geom.start.lerp(geom.end, hi), ..geom },
            _ => geom.levels_scaled(g.kind, hi),
        };
        let mut out = self.clone();
        for stop in &mut out.gradient.stops {
            stop.offset = ((f64::from(stop.offset) - lo) / span) as f32;
        }
        if lo < 0.0 {
            out.gradient.stops.insert(0, GradientStop { offset: 0.0, midpoint: half(), ..first.clone() });
        }
        if hi > 1.0 {
            out.gradient.stops.push(GradientStop { offset: 1.0, ..last.clone() });
        }
        out.geom = Some(geom);
        Some(out)
    }

    /// The contour settings of a contour paint, with defaults for a swatch or an unplaced paint.
    pub fn contour(&self) -> Option<ContourGradient> {
        (self.gradient.kind == GradientKind::Contour).then(|| self.contour.unwrap_or_default())
    }
    /// Whether configured stops are all transparent. A missing ramp is left to the caller's
    /// missing-stop handling.
    pub fn has_only_transparent_stops(&self) -> bool {
        !self.gradient.stops.is_empty() && !self.gradient.stops.iter().any(|stop| stop.opacity > 0.0)
    }
    /// The freeform gradient drawn on box `bounds`: its own points, else the automatic ones
    /// (fitted to the box: [`Freeform::auto`] without a shape to keep them inside).
    pub fn freeform_on(&self, bounds: Rect) -> Cow<'_, Freeform> {
        match &self.freeform {
            Some(f) if !f.points.is_empty() => Cow::Borrowed(f),
            f => Cow::Owned(Freeform {
                mode: f.as_ref().map_or_else(Default::default, |f| f.mode),
                clears_paper: self.clears_paper(),
                ..Freeform::auto(bounds, &self.gradient, &|_| true)
            }),
        }
    }
    /// Does it carry its own freeform points (rather than placing them on each render)?
    pub fn has_freeform_points(&self) -> bool {
        self.freeform.as_ref().is_some_and(|f| !f.points.is_empty())
    }
    /// Is it a freeform gradient that paints nothing where it is paper white
    /// ([`Freeform::clears_paper`])?
    pub fn clears_paper(&self) -> bool {
        self.gradient.kind == GradientKind::Freeform && self.freeform.as_ref().is_some_and(|f| f.clears_paper)
    }
    /// Give a freeform gradient without points its automatic ones on `bounds`, kept `inside` the
    /// shape (the Draw mode stays).
    pub fn seed_freeform(&mut self, bounds: Rect, inside: &dyn Fn(Point) -> bool) {
        if self.gradient.kind == GradientKind::Freeform && !self.has_freeform_points() {
            let mode = self.freeform.as_ref().map_or_else(Default::default, |f| f.mode);
            let clears_paper = self.clears_paper();
            self.set_freeform(Freeform { mode, clears_paper, ..Freeform::auto(bounds, &self.gradient, inside) });
        }
    }
    /// Set the freeform points, with the stops following their colours (what swatch chips,
    /// exports without freeform shading and re-seeding on other art show).
    pub fn set_freeform(&mut self, f: Freeform) {
        self.gradient.stops = f.stops();
        self.freeform = Some(f);
    }
    /// The placement the gradient draws with on box `bounds`: [`Self::placed_on`] as it is drawn
    /// ([`GradientGeom::drawn_as`]).
    pub fn resolve(&self, bounds: Rect) -> GradientGeom {
        self.placed_on(bounds).drawn_as(self.gradient.kind)
    }

    /// The placement the gradient keeps on box `bounds` ([`GradientGeom::kept_as`]): its own, or a fit to
    /// the box at `angle` with the aspect ratio and focal point of `shape`.
    pub fn placed_on(&self, bounds: Rect) -> GradientGeom {
        let kind = self.gradient.kind;
        if let Some(geom) = self.geom {
            return geom.kept_as(kind);
        }
        let mut geom = GradientGeom::fit(kind, bounds, self.angle);
        if let Some(shape) = self.shape.filter(|shape| kind.is_centered() && shape.aspect.is_finite()) {
            let shape = shape.kept_as(kind);
            geom.aspect = shape.aspect;
            geom.keep_focal_from(&shape);
        }
        geom
    }
    /// Is the gradient placed in its paint's space (its vector, and a freeform gradient's points),
    /// rather than fitted to the object's box on each render?
    pub fn is_placed(&self) -> bool {
        self.geom.is_some()
            && self.gradient.kind != GradientKind::Contour
            && (self.gradient.kind != GradientKind::Freeform || self.has_freeform_points())
    }
    /// Fix an unplaced gradient (geom None) to its fit on `bounds`, so it can follow transforms
    /// that refitting wouldn't reproduce (rotation, shear, non-uniform scale, warps).
    /// Freeform gradients get their automatic points.
    pub fn pin(&mut self, bounds: Rect) {
        if self.gradient.kind == GradientKind::Contour {
            return;
        }
        if self.geom.is_none() {
            self.geom = Some(self.placed_on(bounds));
            self.shape = None;
        }
        self.seed_freeform(bounds, &|_| true);
    }
    /// Move a placed gradient from box `from` to box `to` (see [`GradientGeom::rebase`]).
    pub fn rebase(&mut self, from: Rect, to: Rect) {
        if let Some(g) = &mut self.geom {
            g.rebase(from, to);
        }
        if let Some(f) = &mut self.freeform {
            f.map_points(|p| rebase_point(p, from, to));
        }
    }
    /// Does it draw at a place of its own in its paint's space: a placed gradient, or a freeform
    /// one with points whose vector is fitted to the box?
    pub fn is_positioned(&self) -> bool {
        self.is_placed() || (self.gradient.kind == GradientKind::Freeform && self.has_freeform_points())
    }
    /// Move a placed gradient from box `from` to box `to`, keeping its angle (see
    /// [`GradientGeom::refit`]); freeform points keep their position relative to the box.
    pub fn refit(&mut self, from: Rect, to: Rect) {
        if let Some(g) = &mut self.geom {
            g.refit(self.gradient.kind, from, to);
        }
        if let Some(f) = &mut self.freeform {
            f.map_points(|p| rebase_point(p, from, to));
        }
    }
    /// The color and opacity a linear, radial, conic or diamond gradient on box `bounds` paints at
    /// each of `points`, mixed as [`Gradient::sample_keep_model`] mixes them. `None` for a freeform
    /// or contour gradient, and for one without stops.
    pub fn colors_at(&self, bounds: Rect, points: &[Point]) -> Option<Vec<(Color, f32)>> {
        let g = &self.gradient;
        if matches!(g.kind, GradientKind::Freeform | GradientKind::Contour) || g.stops.is_empty() {
            return None;
        }
        let geom = self.resolve(bounds);
        let sample = g.sampler_keep_model();
        Some(points.iter().map(|p| sample(g.spread_param(geom.param_at(g.kind, *p)) as f32)).collect())
    }
    /// Map a placed gradient (and freeform points) through `a` (see [`GradientGeom::transform`]).
    pub fn transform(&mut self, a: Affine) {
        if let Some(g) = &mut self.geom {
            g.transform(a, self.gradient.kind);
        }
        if let Some(f) = &mut self.freeform {
            f.transform(a);
        }
    }
    /// Is this gradient drawn as pixels rather than as a vector gradient when it paints a fill
    /// (`fill`) or a stroke (SVG and PDF draw such gradients as images): a freeform gradient, a
    /// dithered fill (dither applies to fills only), or a Perceptual one or one mixed around the
    /// hue wheel (its colours don't mix linearly between the stops, as SVG's and PDF's gradients
    /// do)?
    pub fn draws_as_pixels(&self, fill: bool) -> bool {
        matches!(self.gradient.kind, GradientKind::Freeform | GradientKind::Contour)
            || (fill && self.gradient.dither)
            || !self.gradient.method.is_classic()
    }
    /// A linear, radial, conic or diamond gradient placed on box `bounds` as a `cols` × `rows` grid of
    /// unpremultiplied RGBA8 pixels over `area`, row by row, each sampled at its centre (colours
    /// as `rgb` gives them, mixed as the renderer mixes them: [`Ramp`]). Dithered and painting a
    /// fill (`fill`; dither applies to fills only), each colour channel of pixel (column, row) gets
    /// [`dither_noise`] before it is rounded to a level, except where it is 1: white and the full
    /// channels of other colors have no noise.
    pub fn pixels(
        &self,
        bounds: Rect,
        area: Rect,
        cols: u16,
        rows: u16,
        fill: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> impl Iterator<Item = [u8; 4]> + use<> {
        self.pixels_within(bounds, area, cols, rows, [0..cols, 0..rows], fill, rgb)
    }
    /// [`Self::pixels`] for the cells in columns `cells[0]` and rows `cells[1]` of the grid only,
    /// row by row: the same pixels, noise and all, the whole grid has there.
    #[allow(clippy::too_many_arguments)]
    pub fn pixels_within(
        &self,
        bounds: Rect,
        area: Rect,
        cols: u16,
        rows: u16,
        cells: [std::ops::Range<u16>; 2],
        fill: bool,
        rgb: &dyn Fn(&Color) -> [f32; 3],
    ) -> impl Iterator<Item = [u8; 4]> + use<> {
        self.grid(Ramp::new(&self.gradient, rgb), bounds, area, cols, rows, cells, fill, 1.0)
    }
    /// [`Self::pixels`] of a linear, radial, conic or diamond gradient whose stops are all CMYK, as C, M, Y, K
    /// and opacity levels mixed from the stops' inks; `None` when a stop is in another model,
    /// there are no stops, or a Perceptual curve has too many stops for [`Gradient::ink_mixes`].
    /// Dither's noise adds no ink where the ramp has none.
    pub fn ink_pixels(&self, bounds: Rect, area: Rect, cols: u16, rows: u16, fill: bool) -> Option<impl Iterator<Item = [u8; 5]> + use<>> {
        let ramp = self.gradient.ink_ramp()?;
        Some(self.grid(ramp, bounds, area, cols, rows, [0..cols, 0..rows], fill, 0.0))
    }
    /// `ramp` sampled at each cell's center in columns `cells[0]` and rows `cells[1]` of the grid,
    /// its last channel (opacity) rounded and each other channel with dither's noise, except
    /// where that channel is `paper`, its value without ink ([`dither_noise`]).
    #[allow(clippy::too_many_arguments)]
    fn grid<const N: usize>(
        &self,
        ramp: Ramp<N>,
        bounds: Rect,
        area: Rect,
        cols: u16,
        rows: u16,
        cells: [std::ops::Range<u16>; 2],
        fill: bool,
        paper: f32,
    ) -> impl Iterator<Item = [u8; N]> + use<N> {
        let dither = fill && self.gradient.dither;
        self.positions(bounds, area, cols, rows, cells).map(move |(i, j, t)| {
            let c = ramp.at(t);
            std::array::from_fn(|k| {
                let noise = if k + 1 < N && dither { dither_noise(c[k], paper, (i, j), k as u32) } else { 0.0 };
                level(c[k], noise)
            })
        })
    }
    /// The columns `cells[0]` and rows `cells[1]` of a `cols` × `rows` grid over `area`, row by row,
    /// each cell with the offset at its center on the gradient placed on box `bounds`.
    fn positions(
        &self,
        bounds: Rect,
        area: Rect,
        cols: u16,
        rows: u16,
        cells: [std::ops::Range<u16>; 2],
    ) -> impl Iterator<Item = (u32, u32, f32)> + use<> {
        let (kind, geom) = (self.gradient.kind, self.resolve(bounds));
        let spread = self.gradient.spreader();
        let (cw, ch) = (area.width() / f64::from(cols.max(1)), area.height() / f64::from(rows.max(1)));
        let (x0, y0) = (area.x0, area.y0);
        let [across, down] = cells.map(|r| u32::from(r.start)..u32::from(r.end));
        down.flat_map(move |j| across.clone().map(move |i| (i, j))).map(move |(i, j)| {
            let p = Point::new(x0 + (f64::from(i) + 0.5) * cw, y0 + (f64::from(j) + 0.5) * ch);
            (i, j, spread(geom.param_at(kind, p)) as f32)
        })
    }
    /// The plates of [`Self::pixels`] for a gradient that prints the inks of `ramp`: a level of
    /// each ink's tint for each cell of the grid, ink by ink within a cell, and a level of opacity
    /// for each cell. Dithered and painting a fill (`fill`), each tint gets [`dither_noise`] of its
    /// ink's own, and none where the ink's tint is 0, so noise prints no ink a cell doesn't have.
    pub fn tint_pixels(&self, ramp: &InkRamp, bounds: Rect, area: Rect, cols: u16, rows: u16, fill: bool) -> (Vec<u8>, Vec<u8>) {
        let dither = fill && self.gradient.dither;
        let cells = usize::from(cols) * usize::from(rows);
        let (mut tints, mut alpha) = (Vec::with_capacity(cells.saturating_mul(ramp.inks)), Vec::with_capacity(cells));
        for (i, j, t) in self.positions(bounds, area, cols, rows, [0..cols, 0..rows]) {
            // A ramp has a stop.
            let (a, b, u) = ramp.stops.place(t).unwrap_or_default();
            let [opacity] = ramp.stops.mix((a, b, u));
            alpha.push(level(opacity, 0.0));
            tints.extend(ramp.stop(a).iter().zip(ramp.stop(b)).zip(0..).map(|((a, b), ink)| {
                let tint = a + (b - a) * u;
                level(tint, if dither { dither_noise(tint, 0.0, (i, j), ink) } else { 0.0 })
            }));
        }
        (tints, alpha)
    }
}

/// A gradient's colours ready to be sampled pixel by pixel, in a colour space of the caller's
/// (display RGB, or an ink's coverage): its stops, midpoints and a Perceptual gradient's
/// in-between colours as stops (as [`Gradient::expanded_stops`]), each turned into that space
/// once, with colour and opacity mixed linearly between them, each on its own (as the renderer's
/// vector gradients mix them). `N` counts the channels, with opacity last.
pub struct Ramp<const N: usize = 4> {
    stops: Vec<(f32, [f32; N])>,
    // Record-high span ends, with their original stop indices. Binary search preserves the
    // first matching window even for unsorted offsets; NaN never ends a matching window.
    ends: Vec<(f32, usize)>,
}

impl Ramp {
    pub fn new(g: &Gradient, rgb: &dyn Fn(&Color) -> [f32; 3]) -> Self {
        let stops = g
            .expanded()
            .map(|(t, c, o, _)| {
                let [r, gr, b] = rgb(&c);
                (t, [r, gr, b, o])
            })
            .collect();
        Self::from_stops(stops)
    }
}

impl<const N: usize> Ramp<N> {
    fn from_stops(stops: Vec<(f32, [f32; N])>) -> Self {
        let mut ends: Vec<(f32, usize)> = vec![];
        for (i, (t, _)) in stops.iter().enumerate().skip(1) {
            if !t.is_nan() && ends.last().is_none_or(|(last, _)| t > last) {
                ends.push((*t, i));
            }
        }
        Self { stops, ends }
    }

    /// The bytes the ramp holds outside its own struct.
    pub fn heap_bytes(&self) -> usize {
        self.stops.capacity() * std::mem::size_of::<(f32, [f32; N])>() + self.ends.capacity() * std::mem::size_of::<(f32, usize)>()
    }

    /// Unpremultiplied colour and opacity at `t`, padded past the ends (transparent black
    /// without stops).
    pub fn at(&self, t: f32) -> [f32; N] {
        self.place(t).map_or([0.0; N], |place| self.mix(place))
    }

    /// The color and opacity `u` of the way from stop `i` to stop `j`.
    fn mix(&self, (i, j, u): (usize, usize, f32)) -> [f32; N] {
        let (a, b) = (self.stops[i].1, self.stops[j].1);
        if i == j { a } else { std::array::from_fn(|k| a[k] + (b[k] - a[k]) * u) }
    }

    /// The indices of the two stops `t` lies between, and how far (0..1) it is from the first to
    /// the second: the same stop twice past the ends. `None` without stops.
    fn place(&self, t: f32) -> Option<(usize, usize, f32)> {
        let &(t0, _) = self.stops.first()?;
        // Not after the first stop (or not a number): its colour.
        if t.partial_cmp(&t0) != Some(std::cmp::Ordering::Greater) {
            return Some((0, 0, 0.0));
        }
        let span = self.ends.partition_point(|(end, _)| {
            #[cfg(test)]
            RAMP_COMPARISONS.with(|n| n.set(n.get() + 1));
            *end < t
        });
        let last = self.stops.len() - 1;
        Some(self.ends.get(span).map_or((last, last, 0.0), |&(_, i)| {
            let (a, b) = (self.stops[i - 1].0, self.stops[i].0);
            (i - 1, i, if b > a { (t - a) / (b - a) } else { 1.0 })
        }))
    }
}

/// The tints of the inks a gradient prints, ready to be sampled pixel by pixel
/// ([`GradientPaint::tint_pixels`]) for as many inks as it has: the tints and the opacity at each
/// stop on its curve, mixed linearly between them as [`Ramp`] mixes colors.
pub struct InkRamp {
    /// The stops, each with its opacity.
    stops: Ramp<1>,
    /// `inks` tints a stop.
    tints: Vec<f32>,
    inks: usize,
}

impl InkRamp {
    /// A ramp of `inks` inks through `stops`: (offset, a tint for each ink, opacity). `None` when a
    /// stop has another number of tints, and without inks or stops.
    pub fn new(inks: usize, stops: impl IntoIterator<Item = (f32, Vec<f32>, f32)>) -> Option<Self> {
        let (mut places, mut tints) = (vec![], vec![]);
        for (offset, stop, opacity) in stops {
            if stop.len() != inks {
                return None;
            }
            places.push((offset, [opacity]));
            tints.extend(stop);
        }
        (!tints.is_empty()).then(|| Self { stops: Ramp::from_stops(places), tints, inks })
    }

    /// The tints of stop `i`.
    fn stop(&self, i: usize) -> &[f32] {
        self.tints.get(i * self.inks..(i + 1) * self.inks).unwrap_or_default()
    }
}

/// `v` (0..1) as a level of 0 to 255, with `noise` in levels.
fn level(v: f32, noise: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + noise).round().clamp(0.0, 255.0) as u8
}

/// Seed of [`dither_noise`]: fixed, so a dithered gradient draws and exports the same pixels on
/// every run.
const DITHER_SEED: u32 = 0x5eed_d17e;

/// An integer hash that mixes every input bit into every output bit (the "lowbias32" mix).
fn mix32(mut v: u32) -> u32 {
    v ^= v >> 16;
    v = v.wrapping_mul(0x7feb_352d);
    v ^= v >> 15;
    v = v.wrapping_mul(0x846c_a68b);
    v ^ (v >> 16)
}

/// Dither noise for color channel `channel` of pixel (`x`, `y`), in color levels: -1..1,
/// densest around 0 (the sum of two uniform values: noise that hides steps between levels without
/// a pattern of its own), the same for the same pixel on every run. None for a channel whose value
/// `v` (0..1) is `paper`, the value without ink: 0 for an ink amount, and 1 for a color's red, green
/// or blue and for a complemented ink.
pub fn dither_noise(v: f32, paper: f32, (x, y): (u32, u32), channel: u32) -> f32 {
    // Converted colors can miss the paper value by a rounding error.
    if (v.clamp(0.0, 1.0) - paper).abs() < 1e-4 {
        return 0.0;
    }
    let h = mix32(x ^ mix32(y ^ mix32(channel ^ DITHER_SEED)));
    ((h & 0xffff) as f32 + (h >> 16) as f32) / 65535.0 - 1.0
}

#[cfg(test)]
thread_local! {
    static RAMP_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
mod tests;
