//! Recolor Artwork's colour math (our own): colour identity keys, the White/Black/Grays preserve
//! rules, the methods that map a row of current colours to its new colour, colour reduction by
//! clustering in Lab, the nearest colour of a library and the randomizers.

use std::fmt;

use crate::cms::lab::srgb_to_lab;
use crate::cms::{Lab, Model, delta_e2000, without_ink_table};
use crate::{Color, hsb_to_rgb, keep_model, rgb_to_hsb};

/// A colour's identity: its model and exact components (to a hundredth of an RGB level, a percent
/// or a Lab unit), so colours that only look alike (a CMYK red and an RGB red) stay apart and keep
/// their model. Written as `rgb 255 128 0` (0–255), `cmyk 0 100 100 0`, `gray 40` (percent) or
/// `lab 55 60 -40` (L 0–100, a and b).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ColorKey {
    model: u8,
    v: [i32; 4],
}

/// Key resolution: RGB components are kept to 1/RGB_Q, CMYK and Gray ones to 1/INK_Q and Lab ones
/// to 1/LAB_Q (hundredths of the written units).
const RGB_Q: f32 = 25_500.0;
const INK_Q: f32 = 10_000.0;
const LAB_Q: f32 = 100.0;

impl ColorKey {
    pub fn of(c: &Color) -> Self {
        let rgb = |x: f32| (x.clamp(0.0, 1.0) * RGB_Q).round() as i32;
        let ink = |x: f32| (x.clamp(0.0, 1.0) * INK_Q).round() as i32;
        match *c {
            Color::Rgb { r, g, b } => Self { model: 0, v: [rgb(r), rgb(g), rgb(b), 0] },
            Color::Cmyk { c, m, y, k } => Self { model: 1, v: [ink(c), ink(m), ink(y), ink(k)] },
            Color::Gray { k } => Self { model: 2, v: [ink(k), 0, 0, 0] },
            Color::Lab { l, a, b } => {
                let lab = |x: f32| (x * LAB_Q).round() as i32;
                Self { model: 3, v: [lab(l.clamp(0.0, 100.0)), lab(a), lab(b), 0] }
            }
        }
    }

    /// The colour this key names.
    pub fn color(&self) -> Color {
        let f = |i: usize| self.v[i] as f32 / INK_Q;
        match self.model {
            0 => Color::rgb(self.v[0] as f32 / RGB_Q, self.v[1] as f32 / RGB_Q, self.v[2] as f32 / RGB_Q),
            1 => Color::cmyk(f(0), f(1), f(2), f(3)),
            2 => Color::gray(f(0)),
            _ => Color::lab(self.v[0] as f32 / LAB_Q, self.v[1] as f32 / LAB_Q, self.v[2] as f32 / LAB_Q),
        }
    }

    /// Parse the written form (see [`ColorKey`]); extra spaces and case are ignored.
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split_whitespace();
        let model = it.next()?.to_ascii_lowercase();
        let nums: Vec<f32> = it.map(|t| t.parse::<f32>().ok().filter(|v| v.is_finite())).collect::<Option<_>>()?;
        let c = match (model.as_str(), nums.as_slice()) {
            ("rgb", [r, g, b]) => Color::rgb(r / 255.0, g / 255.0, b / 255.0),
            ("cmyk", [c, m, y, k]) => Color::cmyk(c / 100.0, m / 100.0, y / 100.0, k / 100.0),
            ("gray", [k]) => Color::gray(k / 100.0),
            ("lab", [l, a, b]) => Color::lab(*l, *a, *b),
            _ => return None,
        };
        Some(Self::of(&c))
    }

    /// Whether the two keys name the same color but for rounding: the same model, with every
    /// component at most one step apart. Two values of one color that were computed in different
    /// ways can round to neighboring steps.
    pub fn near(&self, other: &Self) -> bool {
        self.model == other.model && self.v.iter().zip(other.v).all(|(a, b)| a.abs_diff(b) <= 1)
    }
}

/// Whether `a` and `b` are one color to Recolor Artwork: the same [`ColorKey`].
pub fn same_color(a: Color, b: Color) -> bool {
    ColorKey::of(&a) == ColorKey::of(&b)
}

/// The color a swatch of color `own` is rewritten with when `new` is asked for: `own`, unrounded,
/// when `new` is the color its [`ColorKey`] names, else `new`.
pub fn unrounded(new: Color, own: Color) -> Color {
    let key = ColorKey::of(&own);
    if ColorKey::of(&new) == key && new == key.color() { own } else { new }
}

impl fmt::Display for ColorKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Components are hundredths of the written units: exact with two decimals.
        let num = |q: i32| {
            let s = format!("{}{}.{:02}", if q < 0 { "-" } else { "" }, q.unsigned_abs() / 100, q.unsigned_abs() % 100);
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        };
        let [a, b, c, k] = self.v.map(num);
        match self.model {
            0 => write!(f, "rgb {a} {b} {c}"),
            1 => write!(f, "cmyk {a} {b} {c} {k}"),
            2 => write!(f, "gray {a}"),
            _ => write!(f, "lab {a} {b} {c}"),
        }
    }
}

/// The neutral a colour is, if any: paper white, black (rich blacks included) or a grey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Neutral {
    White,
    Black,
    Gray,
}

impl Neutral {
    pub fn of(c: &Color) -> Option<Self> {
        const E: f32 = 0.005;
        match *c {
            Color::Gray { k } if k <= E => Some(Neutral::White),
            Color::Gray { k } if k >= 1.0 - E => Some(Neutral::Black),
            Color::Gray { .. } => Some(Neutral::Gray),
            Color::Cmyk { c, m, y, k } if c.max(m).max(y).max(k) <= E => Some(Neutral::White),
            Color::Cmyk { k, .. } if k >= 1.0 - E => Some(Neutral::Black),
            Color::Cmyk { c, m, y, .. } => (c.max(m).max(y) <= E).then_some(Neutral::Gray),
            // Lab: lightness at the ends, no chroma between them (to half a unit).
            Color::Lab { l, a, b } if l >= 99.5 && a.abs().max(b.abs()) <= 0.5 => Some(Neutral::White),
            Color::Lab { l, .. } if l <= 0.5 => Some(Neutral::Black),
            Color::Lab { a, b, .. } => (a.abs().max(b.abs()) <= 0.5).then_some(Neutral::Gray),
            Color::Rgb { r, g, b } => {
                let (lo, hi) = (r.min(g).min(b), r.max(g).max(b));
                if lo >= 1.0 - E {
                    Some(Neutral::White)
                } else if hi <= E {
                    Some(Neutral::Black)
                } else {
                    (hi - lo <= E).then_some(Neutral::Gray)
                }
            }
        }
    }

    /// The neutral a CMYK color of several inks is when RGB black or an RGB gray separates to its
    /// inks through the active color settings, as Convert to CMYK gives them.
    fn of_separation(c: &Color) -> Option<Self> {
        let Color::Cmyk { c: cyan, m, y, k } = *c else { return None };
        let own = [cyan, m, y, k];
        let gives = |rgb: Color| rgb.inks().iter().zip(own).all(|(a, b)| (a - b).abs() <= 0.03);
        if gives(Color::BLACK) {
            return Some(Neutral::Black);
        }
        let [r, g, b] = c.to_rgb();
        let gray = (r + g + b) / 3.0;
        // A separated gray holds all three inks, unlike a pale tint.
        (cyan.min(m).min(y) > 0.0 && [r, g, b].iter().all(|v| (v - gray).abs() <= 0.01) && gives(Color::from_display_rgb([gray; 3])))
            .then_some(Neutral::Gray)
    }
}

/// Which neutrals Recolor Artwork leaves alone (White and Black by default).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preserve {
    pub white: bool,
    pub black: bool,
    pub grays: bool,
}

impl Default for Preserve {
    fn default() -> Self {
        Self { white: true, black: true, grays: false }
    }
}

impl Preserve {
    pub const NONE: Self = Self { white: false, black: false, grays: false };

    /// Whether `c` stays as it is.
    pub fn keeps(&self, c: &Color) -> bool {
        match Neutral::of(c).or_else(|| Neutral::of_separation(c)) {
            Some(Neutral::White) => self.white,
            Some(Neutral::Black) => self.black,
            Some(Neutral::Gray) => self.grays,
            None => false,
        }
    }
}

/// How the colours of a row take its new colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// Every colour becomes the new colour.
    #[default]
    Exact,
    /// Tints of the row's darkest colour become the same tints of the new colour; other colours
    /// become the new colour.
    PreserveTints,
    /// Every colour becomes a tint of the new colour as light, relative to the row's darkest colour,
    /// as it is.
    ScaleTints,
    /// The colour of average lightness becomes the new colour; lighter and darker ones become tints
    /// and shades of it. While the new color is the row's key color, that color's lightness is
    /// measured from in place of the average.
    TintsShades,
    /// The row's most saturated colour becomes the new colour; the others turn by the same hue and
    /// keep their saturation and brightness.
    HueShift,
}

impl Method {
    pub const ALL: [Method; 5] = [Method::Exact, Method::PreserveTints, Method::ScaleTints, Method::TintsShades, Method::HueShift];

    pub fn id(self) -> &'static str {
        match self {
            Method::Exact => "exact",
            Method::PreserveTints => "preserveTints",
            Method::ScaleTints => "scaleTints",
            Method::TintsShades => "tintsShades",
            Method::HueShift => "hueShift",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Method::Exact => "Exact",
            Method::PreserveTints => "Preserve Tints",
            Method::ScaleTints => "Scale Tints",
            Method::TintsShades => "Tints and Shades",
            Method::HueShift => "Hue Shift",
        }
    }
    /// A method from its id or label (case and spaces ignored).
    pub fn parse(s: &str) -> Option<Self> {
        let key = |x: &str| x.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_ascii_lowercase();
        let want = key(s);
        Self::ALL.into_iter().find(|m| key(m.id()) == want || key(m.label()) == want)
    }

    /// The colour of `row` the new colour stands for: the most saturated for Hue Shift, the one
    /// of average lightness for Tints and Shades, else the darkest. `None` for an empty row.
    pub fn key_color(self, row: &[Color]) -> Option<Color> {
        let labs: Vec<(Color, Lab)> = row.iter().map(|c| (*c, c.to_lab())).collect();
        let pick = |score: &dyn Fn(&Lab) -> f32| labs.iter().min_by(|a, b| score(&a.1).total_cmp(&score(&b.1))).map(|x| x.0);
        match self {
            Method::HueShift => pick(&|l| -l.chroma() * 1000.0 + l.l),
            Method::TintsShades => {
                let mean = mean_l(&labs);
                pick(&|l| (l.l - mean).abs())
            }
            _ => pick(&|l| l.l * 1000.0 - l.chroma()),
        }
    }
}

fn mean_l(labs: &[(Color, Lab)]) -> f32 {
    labs.iter().map(|x| x.1.l).sum::<f32>() / labs.len().max(1) as f32
}

/// Ink of `c` in `model`'s terms: CMYK and Gray components, 1 − RGB, or Lab's distance from paper
/// white (as [`Color::tinted`] scales it).
fn ink(c: Color, model: crate::cms::Model) -> [f32; 4] {
    match c.in_model(model) {
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        Color::Gray { k } => [k, 0.0, 0.0, 0.0],
        Color::Rgb { r, g, b } => [1.0 - r, 1.0 - g, 1.0 - b, 0.0],
        Color::Lab { l, a, b } => [(100.0 - l) / 100.0, a / 100.0, b / 100.0, 0.0],
    }
}

fn dot(a: [f32; 4], b: [f32; 4]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The inks `base` can stand for beside a color of `model`. In CMYK another model's color has two:
/// those of the profile-free formula, where RGB black is black ink alone, and those of the color
/// settings, which Convert to CMYK gives.
fn inks_of(base: Color, model: Model) -> impl Iterator<Item = [f32; 4]> {
    let separated = (model == Model::Cmyk && base.model() != model).then(|| without_ink_table(|| base.inks()));
    std::iter::once(ink(base, model)).chain(separated)
}

/// The share (0..1) of the ink `base` closest to the ink `c`, and how far it is from it (squared).
fn closest_tint(c: [f32; 4], base: [f32; 4]) -> (f32, f32) {
    let bb = dot(base, base);
    let t = if bb <= 1e-9 { 1.0 } else { (dot(c, base) / bb).clamp(0.0, 1.0) };
    (t, c.iter().zip(base).map(|(x, y)| (x - y * t).powi(2)).sum())
}

/// How much of `base`'s ink `c` carries (0 = paper, 1 = `base` or darker), measured in `c`'s model:
/// the tint of `base` closest to `c`, by whichever of `base`'s inks `c` is closer to a tint of.
pub fn tint_of(c: Color, base: Color) -> f32 {
    let own = ink(c, c.model());
    let tints = inks_of(base, c.model()).map(|b| closest_tint(own, b));
    tints.min_by(|a, b| a.1.total_cmp(&b.1)).map_or(1.0, |(t, _)| t)
}

/// Whether `c` is a tint of `base` (its ink a fraction of `base`'s).
pub fn is_tint(c: Color, base: Color) -> bool {
    let (t, a) = (tint_of(c, base), ink(c, c.model()));
    inks_of(base, c.model()).any(|b| a.iter().zip(b).all(|(x, y)| (x - y * t).abs() <= 0.01))
}

/// Whether `a` and `b` carry the same ink in `a`'s model, within [`is_tint`]'s tolerance.
pub fn same_ink(a: Color, b: Color) -> bool {
    let x = ink(a, a.model());
    inks_of(b, a.model()).any(|y| x.iter().zip(y).all(|(p, q)| (p - q).abs() <= 0.01))
}

/// `c` darkened by `f` (0..1) toward black: more K for CMYK and Gray, scaled RGB and Lab.
pub fn shaded(c: Color, f: f32) -> Color {
    let f = f.clamp(0.0, 1.0);
    match c {
        Color::Cmyk { c, m, y, k } => Color::cmyk(c, m, y, k + (1.0 - k) * f),
        Color::Gray { k } => Color::gray(k + (1.0 - k) * f),
        Color::Lab { l, a, b } => Color::lab(l * (1.0 - f), a * (1.0 - f), b * (1.0 - f)),
        Color::Rgb { r, g, b } => Color::rgb(r * (1.0 - f), g * (1.0 - f), b * (1.0 - f)),
    }
}

/// Recolor Artwork's Global Adjust: the same change to every color, by four amounts from -1 to 1
/// (-100% to +100%), where 0 leaves a color as it is. The steps run in this order:
///
/// 1. Saturation multiplies HSB saturation by 1 + `saturation` (-1 gives a gray, 1 doubles it).
/// 2. Brightness moves HSB brightness that share of the way to its top (above 0) or to black
///    (below 0).
/// 3. Temperature adds 0.2 × `temperature` to display red and takes as much from blue (warmer
///    above 0, cooler below).
/// 4. Luminosity moves Lab lightness that share of the way to 100 (above 0) or to 0 (below 0),
///    with Lab a and b, and so the Lab hue, kept.
///
/// The result is in the model of the color it changes, with its components clamped to their
/// ranges. An amount that is not finite counts as 0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlobalAdjust {
    pub saturation: f32,
    pub brightness: f32,
    pub temperature: f32,
    pub luminosity: f32,
}

impl GlobalAdjust {
    /// The four amounts, in order, each finite and within -1..=1.
    fn amounts(&self) -> [f32; 4] {
        [self.saturation, self.brightness, self.temperature, self.luminosity].map(|v| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 })
    }

    /// Whether every color stays as it is (all four amounts 0).
    pub fn is_identity(&self) -> bool {
        self.amounts().iter().all(|v| *v == 0.0)
    }

    /// `c` with the adjustment, in `c`'s model; `c` itself when [`GlobalAdjust::is_identity`] or
    /// when the result is the same color as `c` but for rounding (as [`ColorKey`]s), such as a color
    /// at full brightness made brighter.
    pub fn apply(&self, c: Color) -> Color {
        if self.is_identity() {
            return c;
        }
        let new = self.adjusted(c);
        if same_color(new, c) && clamped(c) == c { c } else { new }
    }

    /// `c` after the four steps, which convert it to HSB, display RGB or Lab and back.
    fn adjusted(&self, c: Color) -> Color {
        let [sat, bri, temp, lum] = self.amounts();
        // `v` moved the share `a` of the way to `top` (a > 0) or to 0 (a < 0).
        let toward = |v: f32, a: f32, top: f32| if a >= 0.0 { v + (top - v) * a } else { v * (1.0 + a) };
        // The display color through the first three steps, which is converted once, at the end.
        let mut shown = c.to_rgb();
        if sat != 0.0 || bri != 0.0 {
            let [h, s, v] = rgb_to_hsb(shown);
            shown = hsb_to_rgb([h, (s * (1.0 + sat)).clamp(0.0, 1.0), toward(v.clamp(0.0, 1.0), bri, 1.0)]);
        }
        if temp != 0.0 {
            let [r, g, b] = shown;
            shown = [(r + 0.2 * temp).clamp(0.0, 1.0), g.clamp(0.0, 1.0), (b - 0.2 * temp).clamp(0.0, 1.0)];
        }
        if lum == 0.0 {
            return clamped(if shown == c.to_rgb() { c } else { c.changed_to(shown) });
        }
        let Lab { l, a, b } = if shown == c.to_rgb() { c.to_lab() } else { srgb_to_lab(shown) };
        let lit = Color::lab(toward(l.clamp(0.0, 100.0), lum, 100.0), a, b);
        clamped(if c.model() == Model::Cmyk { c.changed_to(lit.to_rgb()) } else { keep_model(c, lit) })
    }
}

/// `c` with its components in their ranges: RGB, CMYK and Gray 0..1, Lab lightness 0..100.
fn clamped(c: Color) -> Color {
    let u = |v: f32| v.clamp(0.0, 1.0);
    match c {
        Color::Rgb { r, g, b } => Color::rgb(u(r), u(g), u(b)),
        Color::Cmyk { c, m, y, k } => Color::cmyk(u(c), u(m), u(y), u(k)),
        Color::Gray { k } => Color::gray(u(k)),
        Color::Lab { l, a, b } => Color::lab(l.clamp(0.0, 100.0), a, b),
    }
}

/// How far (in Lab L) a color can be from the lightness Tints and Shades measures from and still
/// count as having it:
/// a color and its [`ColorKey`], which rounds, differ by less.
const MEAN_L_SLACK: f32 = 0.05;

/// One row of Recolor Artwork prepared for mapping: its current colours take `to` by `method`.
/// While the new color is the row's key color, that color keeps its color key, and its tints
/// (Preserve Tints and Scale Tints) and its other hues (Hue Shift) stay exactly as they are.
#[derive(Clone, Copy, Debug)]
pub struct RowMap {
    method: Method,
    to: Color,
    key: Color,
    /// The Lab L that Tints and Shades measures from: the row's average, or the key color's while
    /// that is the new color, which leaves the key color as it is.
    mean_l: f32,
    /// Hue turn from the key colour to the new colour (Hue Shift).
    turn: f32,
    /// Whether colours take the new colour in its own model, not in the model they had.
    own_model: bool,
}

impl RowMap {
    /// The map of a row of current colours `row` (non-empty) to the new colour `to`.
    pub fn new(method: Method, row: &[Color], to: Color) -> Self {
        let key = method.key_color(row).unwrap_or(to);
        let mean_l = match method {
            Method::TintsShades if same_color(key, to) => key.to_lab().l,
            Method::TintsShades => mean_l(&row.iter().map(|c| (*c, c.to_lab())).collect::<Vec<_>>()),
            _ => 0.0,
        };
        let turn = if same_color(key, to) { 0.0 } else { to.to_hsb()[0] - key.to_hsb()[0] };
        Self { method, to, key, mean_l, turn, own_model: false }
    }

    /// With `own`, current colours take the new colour in the new colour's model (an RGB colour
    /// replaced by a CMYK one becomes CMYK) instead of keeping the model they had.
    pub fn with_own_model(mut self, own: bool) -> Self {
        self.own_model = own;
        self
    }

    /// True when current colour `c` keeps a colour model other than the new colour's (so the new
    /// colour is converted into `c`'s model and may look different from what was asked for).
    pub fn converts(&self, c: Color) -> bool {
        !self.own_model && c.model() != self.to.model()
    }

    /// Whether every current color takes the new color in full (Exact), whatever tint it was.
    pub fn in_full(&self) -> bool {
        self.method == Method::Exact
    }

    /// The colour of the row the new colour stands for.
    pub fn key(&self) -> Color {
        self.key
    }

    /// The tint (0..1) of the new colour current colour `c` takes, when it is a tint of the new
    /// colour: what a colour linked to a global or spot swatch keeps as its tint. `None` when the
    /// method makes it something else (a shade, or another hue).
    pub fn tint(&self, c: Color) -> Option<f32> {
        match self.method {
            Method::Exact => Some(1.0),
            Method::PreserveTints if is_tint(c, self.key) => Some(self.share(c)),
            Method::PreserveTints => Some(1.0),
            Method::ScaleTints => Some(self.share(c)),
            Method::TintsShades => {
                let d = self.lighter(c);
                (d >= 0.0).then(|| 1.0 - d / (100.0 - self.mean_l).max(1e-3))
            }
            Method::HueShift => same_color(c, self.key).then_some(1.0),
        }
    }

    /// The tint of the key color `c` is: all of it for the key color itself, which `c` can hold
    /// unrounded.
    fn share(&self, c: Color) -> f32 {
        if same_color(c, self.key) { 1.0 } else { tint_of(c, self.key) }
    }

    /// How much lighter (in Lab L) `c` is than the lightness Tints and Shades measures from, below 0
    /// when it is darker.
    fn lighter(&self, c: Color) -> f32 {
        let d = c.to_lab().l - self.mean_l;
        if d.abs() <= MEAN_L_SLACK { 0.0 } else { d }
    }

    /// `c` as it is, in the new color's model when the row's colors take that.
    fn kept(&self, c: Color) -> Color {
        if self.own_model { c.in_model_separated(self.to.model()) } else { c }
    }

    /// The new colour of current colour `c`, in `c`'s model ([`Color::in_model_separated`]).
    pub fn map(&self, c: Color) -> Color {
        let to = if self.own_model { self.to } else { without_ink_table(|| self.to.in_model_separated(c.model())) };
        match self.method {
            Method::Exact => to,
            // The key color stays, and so does a tint of it: measured from the key color, which is
            // rounded, the tint is off by a step of a color key at most. A color further off becomes
            // the tint.
            Method::PreserveTints | Method::ScaleTints
                if same_color(self.key, self.to) && ColorKey::of(&to.tinted(self.share(c))).near(&ColorKey::of(&c)) =>
            {
                c
            }
            Method::PreserveTints if is_tint(c, self.key) => to.tinted(self.share(c)),
            Method::PreserveTints => to,
            Method::ScaleTints => to.tinted(self.share(c)),
            Method::TintsShades => {
                let d = self.lighter(c);
                if d >= 0.0 { to.tinted(1.0 - d / (100.0 - self.mean_l).max(1e-3)) } else { shaded(to, -d / self.mean_l.max(1e-3)) }
            }
            Method::HueShift if same_color(c, self.key) => to,
            Method::HueShift => {
                let [h, s, v] = c.to_hsb();
                // With no turn, a trip through the display color would only lose the inks.
                if s <= 0.0 || self.turn == 0.0 {
                    self.kept(c)
                } else {
                    let like = if self.own_model { self.to } else { c };
                    like.changed_to(hsb_to_rgb([h + self.turn, s, v]))
                }
            }
        }
    }
}

/// Group `colors` into at most `n` rows of similar colours, for colour reduction: k-means in Lab
/// (lightness counting half, so tints and shades of a hue stay together) weighted by `weights`,
/// seeded with the heaviest colour and then farthest-first, so the result is the same on every
/// run. Returns the rows as indices into `colors`, ordered by their first index (each in input
/// order).
pub fn cluster(colors: &[Color], weights: &[f32], n: usize) -> Vec<Vec<usize>> {
    let pts: Vec<[f32; 3]> = colors
        .iter()
        .map(|c| {
            let l = c.to_lab();
            [l.l * 0.5, l.a, l.b]
        })
        .collect();
    let w = |i: usize| weights.get(i).copied().unwrap_or(1.0).max(1e-6);
    let d2 = |a: &[f32; 3], b: &[f32; 3]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2);
    if pts.is_empty() {
        return vec![];
    }
    // No more rows than colours: each colour seeds one at most.
    let n = n.clamp(1, pts.len());
    // Seeds: the heaviest colour, then each time the one farthest from every seed so far.
    let first = (0..pts.len()).fold(0, |best, i| if w(i) > w(best) { i } else { best });
    let mut centres = vec![pts[first]];
    let mut near: Vec<f32> = pts.iter().map(|p| d2(p, &pts[first])).collect();
    while centres.len() < n {
        let (i, far) = near.iter().enumerate().fold((0, 0.0f32), |b, (i, d)| if *d > b.1 { (i, *d) } else { b });
        if far <= 1e-6 {
            break;
        }
        centres.push(pts[i]);
        // Picked: a colour whose distances aren't finite (an infinite coordinate) stays farthest.
        near[i] = 0.0;
        for (j, p) in pts.iter().enumerate() {
            near[j] = near[j].min(d2(p, &pts[i]));
        }
    }
    let nearest = |p: &[f32; 3], cs: &[[f32; 3]]| (0..cs.len()).min_by(|a, b| d2(p, &cs[*a]).total_cmp(&d2(p, &cs[*b]))).unwrap_or(0);
    let mut of: Vec<usize> = pts.iter().map(|p| nearest(p, &centres)).collect();
    for _ in 0..50 {
        let mut sum = vec![([0.0f32; 3], 0.0f32); centres.len()];
        for (i, p) in pts.iter().enumerate() {
            let s = &mut sum[of[i]];
            for (acc, v) in s.0.iter_mut().zip(p) {
                *acc += v * w(i);
            }
            s.1 += w(i);
        }
        for (c, (s, wt)) in centres.iter_mut().zip(&sum) {
            if *wt > 0.0 {
                *c = s.map(|v| v / wt);
            }
        }
        let next: Vec<usize> = pts.iter().map(|p| nearest(p, &centres)).collect();
        if next == of {
            break;
        }
        of = next;
    }
    let mut rows: Vec<Vec<usize>> = vec![vec![]; centres.len()];
    for (i, c) in of.into_iter().enumerate() {
        rows[c].push(i);
    }
    rows.retain(|r| !r.is_empty());
    rows.sort_by_key(|r| r[0]);
    rows
}

/// The distinct colors [`theme_palette`] clusters, at most.
const THEME_CANDIDATES: usize = 4096;

/// The color palette of the weighted colors `samples` (color, weight), for Recolor Artwork's Color
/// Theme Picker: at most `n` colors. The same color given twice counts once with both weights,
/// and past [`THEME_CANDIDATES`] distinct colors, colors close in Lab merge into the heaviest of
/// them first.
/// The colors are grouped as [`cluster`] groups them, each group shows its heaviest color (a color
/// of `samples`, in its own model; on a tie the one given first), and the heaviest group comes
/// first (on a tie the group whose first color was given first). Samples without a positive,
/// finite weight are left out, so no samples give no colors.
pub fn theme_palette(samples: &[(Color, f32)], n: usize) -> Vec<Color> {
    let mut index: std::collections::HashMap<ColorKey, usize> = std::collections::HashMap::new();
    let mut colors: Vec<Color> = vec![];
    let mut weights: Vec<f32> = vec![];
    for (c, w) in samples {
        if !(w.is_finite() && *w > 0.0) {
            continue;
        }
        let i = *index.entry(ColorKey::of(c)).or_insert_with(|| {
            colors.push(*c);
            weights.push(0.0);
            colors.len() - 1
        });
        weights[i] += w;
    }
    if colors.is_empty() || n == 0 {
        return vec![];
    }
    // At most THEME_CANDIDATES colors are clustered: past that, colors in the same cube of Lab
    // space merge into the heaviest of them, the cubes doubling in size until few enough remain.
    if colors.len() > THEME_CANDIDATES {
        let labs: Vec<[f32; 3]> = colors
            .iter()
            .map(|c| {
                let l = c.to_lab();
                [l.l, l.a, l.b]
            })
            .collect();
        let mut side = 2.0f32;
        loop {
            let mut cube: std::collections::HashMap<[i32; 3], usize> = std::collections::HashMap::new();
            let (mut top, mut sum): (Vec<usize>, Vec<f32>) = (vec![], vec![]);
            for (i, lab) in labs.iter().enumerate() {
                let k = lab.map(|v| (v / side).floor() as i32);
                match cube.get(&k) {
                    Some(&j) => {
                        sum[j] += weights[i];
                        if weights[i] > weights[top[j]] {
                            top[j] = i;
                        }
                    }
                    None => {
                        cube.insert(k, top.len());
                        top.push(i);
                        sum.push(weights[i]);
                    }
                }
            }
            if top.len() <= THEME_CANDIDATES {
                colors = top.iter().map(|&i| colors[i]).collect();
                weights = sum;
                break;
            }
            side *= 2.0;
        }
    }
    let mut groups: Vec<(f32, usize, Color)> = cluster(&colors, &weights, n)
        .into_iter()
        .filter_map(|g| {
            let total: f32 = g.iter().map(|&i| weights[i]).sum();
            let top = g.iter().copied().fold(None::<usize>, |best, i| match best {
                Some(b) if weights[b] >= weights[i] => Some(b),
                _ => Some(i),
            })?;
            Some((total, *g.first()?, colors[top]))
        })
        .collect();
    groups.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    groups.into_iter().map(|g| g.2).collect()
}

/// Colors that [`weigh`] moves from one row to another as one: a color they are shown by, how
/// often the art uses them and the row they are in. A fixed unit (such as the color a row is
/// shown by) stays in its row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeighUnit {
    pub color: Color,
    pub uses: f64,
    pub row: usize,
    pub fixed: bool,
}

/// The unit-by-row comparisons one [`weigh`] makes, at most.
const WEIGH_WORK: usize = 50_000_000;

/// The uses of `u` that count: a positive finite number, else 0.
fn unit_uses(u: &WeighUnit) -> f64 {
    if u.uses.is_finite() && u.uses > 0.0 { u.uses } else { 0.0 }
}

/// Each row's share of the uses of `units`, in percent (0 for every row when nothing is used).
/// Units whose row is past `rows`, or whose uses are not a positive finite number, count nothing.
pub fn row_shares(units: &[WeighUnit], rows: usize) -> Vec<f64> {
    let mut sums = vec![0.0; rows];
    for u in units {
        if let Some(s) = sums.get_mut(u.row) {
            *s += unit_uses(u);
        }
    }
    let total: f64 = sums.iter().sum();
    if total <= 0.0 {
        return vec![0.0; rows];
    }
    sums.iter().map(|s| s / total * 100.0).collect()
}

/// For Recolor Artwork's Prominent Colors (our own rule): the row each of `units` goes to so that
/// each row's share of the uses comes as near its share of `weights` as whole units allow. One
/// unit moves at a time, while a move brings the rows' shares nearer their weights (the sum of
/// every row's distance from its weight falls); of those moves, the one taken is the unit nearest
/// in Lab (CIEDE2000) to the color of the row it goes to (`anchors`), compared with the row it
/// leaves; on a tie, the move that brings the shares nearest. Fixed units, units in a row past
/// `anchors` and units used no times stay where they are. Weights that are negative or not finite
/// count as 0; when no weight is positive, every unit stays. The moves stop after
/// [`WEIGH_WORK`] comparisons of a unit with a row, and when the movable units times the rows pass
/// it, every unit stays.
pub fn weigh(units: &[WeighUnit], anchors: &[Color], weights: &[f64]) -> Vec<usize> {
    let mut row: Vec<usize> = units.iter().map(|u| u.row).collect();
    let n = anchors.len();
    let given = |r: usize| weights.get(r).copied().filter(|x| x.is_finite() && *x > 0.0).unwrap_or(0.0);
    // Scaled by the largest weight first, so the sum stays finite.
    let top = (0..n).map(given).fold(0.0, f64::max);
    let w = |r: usize| if top > 0.0 { given(r) / top } else { 0.0 };
    let sum_w: f64 = (0..n).map(w).sum();
    let movable: Vec<usize> = (0..units.len()).filter(|&i| !units[i].fixed && units[i].row < n && unit_uses(&units[i]) > 0.0).collect();
    let per_pass = movable.len().saturating_mul(n);
    if sum_w <= 0.0 || n < 2 || movable.is_empty() || per_pass > WEIGH_WORK {
        return row;
    }
    let mut sums = vec![0.0; n];
    for u in units.iter().filter(|u| u.row < n) {
        sums[u.row] += unit_uses(u);
    }
    let total: f64 = sums.iter().sum();
    let target: Vec<f64> = (0..n).map(|r| w(r) / sum_w * total).collect();
    let anchor_labs: Vec<Lab> = anchors.iter().map(|c| c.to_lab()).collect();
    // Each movable unit's distance to each row's color.
    let dist: Vec<Vec<f32>> = movable
        .iter()
        .map(|&i| {
            let l = units[i].color.to_lab();
            anchor_labs.iter().map(|a| delta_e2000(*a, l)).collect()
        })
        .collect();
    // A move must bring the shares nearer by more than rounding.
    let eps = total * 1e-9;
    for _ in 0..WEIGH_WORK / per_pass {
        let mut best: Option<(f32, f64, usize, usize)> = None;
        for (m, &i) in movable.iter().enumerate() {
            let (a, x) = (row[i], unit_uses(&units[i]));
            let before_a = (sums[a] - target[a]).abs();
            let after_a = (sums[a] - x - target[a]).abs();
            for b in (0..n).filter(|&b| b != a) {
                let gain = before_a + (sums[b] - target[b]).abs() - after_a - (sums[b] + x - target[b]).abs();
                if gain <= eps {
                    continue;
                }
                let cost = dist[m][b] - dist[m][a];
                let better = match best {
                    None => true,
                    Some((c, g, ..)) => cost < c || (cost == c && gain > g),
                };
                if better {
                    best = Some((cost, gain, m, b));
                }
            }
        }
        let Some((_, _, m, b)) = best else { break };
        let i = movable[m];
        let x = unit_uses(&units[i]);
        sums[row[i]] -= x;
        sums[b] += x;
        row[i] = b;
    }
    row
}

/// A set of colours to snap to (Limit to Library), with their Lab values cached.
#[derive(Clone, Debug, Default)]
pub struct Palette(Vec<(Color, Lab)>);

impl Palette {
    pub fn new(colors: impl IntoIterator<Item = Color>) -> Self {
        Self(colors.into_iter().map(|c| (c, c.to_lab())).collect())
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// The palette colour closest to `c` (CIEDE2000), in its own model; `c` for an empty palette.
    pub fn nearest(&self, c: Color) -> Color {
        let l = c.to_lab();
        self.0.iter().map(|(color, lab)| (*color, delta_e2000(*lab, l))).min_by(|a, b| a.1.total_cmp(&b.1)).map_or(c, |(color, _)| color)
    }
}

/// A small deterministic generator (xorshift64*) for the randomizers.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in `lo..hi`.
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * ((self.next_u64() >> 40) as f32 / (1u64 << 24) as f32)
    }
    /// Shuffle `v` in place (Fisher–Yates).
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = (self.next_u64() % (i as u64 + 1)) as usize;
            v.swap(i, j);
        }
    }
    /// `c` with a random saturation and brightness, its hue kept (greys stay grey), in its model.
    pub fn saturation_brightness(&mut self, c: Color) -> Color {
        let [h, s, _] = c.to_hsb();
        let (s2, v2) = (self.range(0.25, 1.0), self.range(0.3, 1.0));
        c.changed_to(hsb_to_rgb([h, if s <= 0.0 { 0.0 } else { s2 }, v2]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_display_survives_saturated_lab() {
        for text in ["lab 50 -1e20 0", "lab 50 0 -1e20", "lab 50 1e20 0"] {
            let k = ColorKey::parse(text).unwrap();
            assert_eq!(ColorKey::parse(&k.to_string()), Some(k), "{text}");
        }
    }

    fn close(a: Color, b: Color) -> bool {
        let v = |c: Color| match c {
            Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
            Color::Rgb { r, g, b } => vec![r, g, b],
            Color::Gray { k } => vec![k],
            Color::Lab { l, a, b } => vec![l / 100.0, a / 100.0, b / 100.0],
        };
        a.model() == b.model() && v(a).iter().zip(v(b)).all(|(x, y)| (x - y).abs() < 1e-3)
    }

    #[test]
    fn keys_keep_the_model_and_round_trip() {
        let colors = [
            Color::rgb(1.0, 0.5, 0.0),
            Color::rgb(1.0 / 3.0, 0.2, 0.9),
            Color::cmyk(0.0, 1.0, 1.0, 0.0),
            Color::cmyk(0.1234, 0.5, 0.0, 0.07),
            Color::gray(0.4),
        ];
        for c in colors {
            let k = ColorKey::of(&c);
            assert_eq!(ColorKey::parse(&k.to_string()), Some(k), "{k}");
            assert!(close(k.color(), c));
        }
        assert_eq!(ColorKey::of(&Color::rgb(1.0, 0.5, 0.0)).to_string(), "rgb 255 127.5 0");
        assert_eq!(ColorKey::of(&Color::cmyk(0.0, 1.0, 1.0, 0.0)).to_string(), "cmyk 0 100 100 0");
        assert_eq!(ColorKey::of(&Color::gray(0.4)).to_string(), "gray 40");
        assert_eq!(ColorKey::of(&Color::rgb8(18, 52, 86)).to_string(), "rgb 18 52 86", "8-bit colours read as whole levels");
        // A CMYK red and an RGB red are different colours.
        assert_ne!(ColorKey::of(&Color::cmyk(0.0, 1.0, 1.0, 0.0)), ColorKey::of(&Color::rgb(1.0, 0.0, 0.0)));
        assert_eq!(ColorKey::parse(" CMYK 0 100  100 0 "), ColorKey::parse("cmyk 0 100 100 0"));
        let lab = Color::lab(55.0, 60.5, -40.25);
        assert_eq!(ColorKey::of(&lab).to_string(), "lab 55 60.5 -40.25");
        assert_eq!(ColorKey::parse("lab 55 60.5 -40.25").map(|k| k.color()), Some(lab));
        assert_ne!(ColorKey::of(&lab), ColorKey::of(&keep_model(Color::WHITE, lab)), "a Lab colour isn't its RGB lookalike");
        assert_eq!(ColorKey::parse("#ff0000"), None);
        assert_eq!(ColorKey::parse("rgb 1 2"), None);
    }

    #[test]
    fn neutrals_and_preserve() {
        assert_eq!(Neutral::of(&Color::WHITE), Some(Neutral::White));
        assert_eq!(Neutral::of(&Color::cmyk(0.0, 0.0, 0.0, 0.0)), Some(Neutral::White));
        assert_eq!(Neutral::of(&Color::cmyk(0.6, 0.4, 0.4, 1.0)), Some(Neutral::Black), "rich black");
        assert_eq!(Neutral::of(&Color::gray(0.5)), Some(Neutral::Gray));
        assert_eq!(Neutral::of(&Color::rgb(0.5, 0.5, 0.5)), Some(Neutral::Gray));
        assert_eq!(Neutral::of(&Color::cmyk(0.0, 0.0, 0.0, 0.3)), Some(Neutral::Gray));
        assert_eq!(Neutral::of(&Color::rgb(0.5, 0.4, 0.5)), None);
        assert_eq!(Neutral::of(&Color::lab(100.0, 0.0, 0.0)), Some(Neutral::White));
        assert_eq!(Neutral::of(&Color::lab(0.0, 0.0, 0.0)), Some(Neutral::Black));
        assert_eq!(Neutral::of(&Color::lab(50.0, 0.2, -0.3)), Some(Neutral::Gray));
        assert_eq!(Neutral::of(&Color::lab(50.0, 20.0, 0.0)), None);
        let p = Preserve::default();
        assert!(p.keeps(&Color::BLACK) && p.keeps(&Color::WHITE) && !p.keeps(&Color::gray(0.5)));
        assert!(!Preserve::NONE.keeps(&Color::BLACK));
        // What black and grays separate to counts as they do.
        let grays = Preserve { grays: true, ..Preserve::NONE };
        let gray = Color::rgb8(128, 128, 128).separated();
        assert!(p.keeps(&Color::BLACK.separated()) && grays.keeps(&gray) && !p.keeps(&gray));
        assert!(!grays.keeps(&Color::cmyk(0.0, 0.03, 0.03, 0.0)), "a pale tint");
        assert!(!p.keeps(&Color::cmyk(1.0, 0.8, 0.0, 0.5)) && !grays.keeps(&Color::rgb8(83, 170, 223).separated()));
    }

    /// Black ink alone stays that while a change leaves it neutral, and its look follows the change.
    #[test]
    fn a_changed_black_ink_gray_stays_black_ink_alone() {
        let text = Color::cmyk(0.0, 0.0, 0.0, 0.8);
        let Color::Cmyk { c, m, y, k } = adjust(0.0, 0.2, 0.0, 0.0).apply(text) else { panic!("CMYK") };
        assert!([c, m, y] == [0.0; 3] && k > 0.4 && k < 0.8, "{c} {m} {y} {k}");
        assert_eq!(adjust(0.0, -1.0, 0.0, 0.0).apply(text), Color::cmyk(0.0, 0.0, 0.0, 1.0));
        let shown = Color::cmyk(0.0, 0.0, 0.0, 0.3).to_rgb();
        let Color::Cmyk { k, .. } = text.changed_to(shown) else { panic!("CMYK") };
        assert!((k - 0.3).abs() < 0.001, "{k}");
        // A hue needs the other inks. A weak one can still take more cyan than yellow, as the
        // inks of a gray do, so its look tells that it is warm.
        for temperature in [0.1, 1.0] {
            let warm = adjust(0.0, 0.0, temperature, 0.0).apply(Color::cmyk(0.0, 0.0, 0.0, 0.5));
            let Color::Cmyk { c, m, y, .. } = warm else { panic!("CMYK") };
            assert!(m > 0.0 && y > 0.0, "{temperature}: {warm:?}");
            assert!(temperature < 1.0 || y > c, "{temperature}: {warm:?}");
            let [r, _, b] = warm.to_rgb();
            assert!(r > b + 0.01, "{temperature}: {warm:?} shows as {r} red and {b} blue");
        }
    }

    #[test]
    fn methods_parse_by_id_and_label() {
        assert_eq!(Method::parse("preserveTints"), Some(Method::PreserveTints));
        assert_eq!(Method::parse("Hue Shift"), Some(Method::HueShift));
        assert_eq!(Method::parse("Tints and Shades"), Some(Method::TintsShades));
        assert_eq!(Method::parse("tints & shades"), Some(Method::TintsShades));
        assert_eq!(Method::parse("nope"), None);
        assert_eq!(Method::parse(""), None);
    }

    #[test]
    fn scale_tints_keep_tint_ratios() {
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        let pink = red.tinted(0.4);
        let row = [pink, red];
        let m = RowMap::new(Method::ScaleTints, &row, Color::cmyk(1.0, 0.5, 0.0, 0.0));
        assert!(close(m.key(), red), "the darkest colour is the key");
        assert!(close(m.map(red), Color::cmyk(1.0, 0.5, 0.0, 0.0)));
        assert!(close(m.map(pink), Color::cmyk(0.4, 0.2, 0.0, 0.0)), "{:?}", m.map(pink));
        // RGB tints mix toward white.
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let m = RowMap::new(Method::ScaleTints, &[blue, blue.tinted(0.5)], Color::rgb(1.0, 0.0, 0.0));
        assert!(close(m.map(blue.tinted(0.5)), Color::rgb(1.0, 0.5, 0.5)));
        // Lab tints too (toward paper white).
        let base = Color::lab(40.0, 60.0, -20.0);
        let to = Color::lab(50.0, -40.0, 30.0);
        let m = RowMap::new(Method::ScaleTints, &[base, base.tinted(0.25)], to);
        assert!(close(m.map(base.tinted(0.25)), to.tinted(0.25)), "{:?}", m.map(base.tinted(0.25)));
    }

    #[test]
    fn preserve_tints_only_scales_real_tints() {
        let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        let other = Color::cmyk(0.0, 0.3, 0.8, 0.0);
        let to = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let m = RowMap::new(Method::PreserveTints, &[red, red.tinted(0.5), other], to);
        assert!(close(m.map(red.tinted(0.5)), Color::cmyk(0.5, 0.0, 0.0, 0.0)));
        assert!(close(m.map(other), to), "not a tint: exact");
        let s = RowMap::new(Method::ScaleTints, &[red, other], to);
        assert!(!close(s.map(other), to), "Scale Tints scales every colour");
    }

    #[test]
    fn exact_tints_shades_and_hue_shift() {
        let to = Color::rgb(0.0, 0.4, 1.0);
        let row = [Color::rgb(0.9, 0.2, 0.2), Color::rgb(0.5, 0.1, 0.1), Color::rgb(1.0, 0.7, 0.7)];
        let e = RowMap::new(Method::Exact, &row, to);
        assert!(row.iter().all(|c| e.map(*c) == to));
        let ts = RowMap::new(Method::TintsShades, &row, to);
        let l = |c: Color| c.to_lab().l;
        assert!(l(ts.map(row[2])) > l(ts.map(row[0])) && l(ts.map(row[0])) > l(ts.map(row[1])), "lighter stays lighter");
        let hs = RowMap::new(Method::HueShift, &row, to);
        assert_eq!(hs.map(hs.key()), to);
        let [h, s, v] = hs.map(row[1]).to_hsb();
        let [_, s0, v0] = row[1].to_hsb();
        assert!((h - to.to_hsb()[0]).abs() < 1.0 && (s - s0).abs() < 1e-3 && (v - v0).abs() < 1e-3, "{h} {s} {v}");
        // Results keep the model of the colour they replace.
        let m = RowMap::new(Method::Exact, &[Color::gray(0.3)], to);
        assert!(matches!(m.map(Color::gray(0.3)), Color::Gray { .. }));
        let lab = [Color::lab(40.0, 50.0, 30.0), Color::lab(70.0, 20.0, 10.0)];
        for method in Method::ALL {
            let m = RowMap::new(method, &lab, to);
            assert!(lab.iter().all(|c| matches!(m.map(*c), Color::Lab { .. })), "{}", method.label());
        }
        assert!(matches!(shaded(lab[0], 0.5), Color::Lab { .. }));
    }

    #[test]
    fn clustering_seeds_each_colour_once_even_unbounded() {
        let colors = [Color::lab(f32::INFINITY, 0.0, 0.0), Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0)];
        assert!(cluster(&colors, &[], usize::MAX).len() <= colors.len());
    }

    #[test]
    fn clustering_reduces_to_n_rows_of_similar_colours() {
        let colors =
            [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.9, 0.1, 0.05), Color::rgb(0.1, 0.1, 0.9), Color::rgb(1.0, 0.2, 0.2)];
        let rows = cluster(&colors, &[5.0, 4.0, 1.0, 1.0, 1.0], 2);
        assert_eq!(rows, vec![vec![0, 2, 4], vec![1, 3]]);
        assert_eq!(cluster(&colors, &[1.0; 5], 9).len(), 5, "never more rows than colours");
        assert_eq!(cluster(&colors, &[1.0; 5], 1), vec![vec![0, 1, 2, 3, 4]]);
        assert_eq!(cluster(&[Color::WHITE, Color::WHITE], &[1.0, 1.0], 2).len(), 1, "identical colours share a row");
        assert!(cluster(&[], &[], 3).is_empty());
    }

    /// The Color Theme Picker's palette: similar colors merge, each group shows its heaviest
    /// color in its own model, and the heaviest group comes first.
    #[test]
    fn theme_palette_takes_the_heaviest_color_of_each_group_heaviest_first() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let pink = Color::rgb(1.0, 0.2, 0.2);
        let blue = Color::cmyk(1.0, 0.8, 0.0, 0.0);
        let navy = Color::cmyk(1.0, 0.9, 0.0, 0.3);
        let samples = [(pink, 1.0), (blue, 2.0), (red, 3.0), (navy, 2.5), (red, 0.5)];
        // Blue and navy weigh 4.5, and so do red (3 + 0.5, its two samples add up) and pink.
        assert_eq!(theme_palette(&samples, 2), vec![red, navy], "a tie: the group given first");
        let samples = [(pink, 1.0), (blue, 2.0), (red, 3.0), (navy, 1.0)];
        assert_eq!(theme_palette(&samples, 2), vec![red, blue], "heaviest group first, its heaviest color");
        assert_eq!(theme_palette(&samples, 9).len(), 4, "never more colors than given");
        assert_eq!(theme_palette(&samples, 1), vec![red]);
        assert!(theme_palette(&samples, 0).is_empty());
        assert!(theme_palette(&[(red, 0.0), (blue, f32::NAN), (pink, -1.0)], 3).is_empty(), "no weight, no colors");
        assert!(theme_palette(&[], 3).is_empty());
    }

    /// Past 4,096 distinct colors, close colors merge before clustering: the palette still keeps
    /// a heavy color apart from thousands of light ones.
    #[test]
    fn theme_palette_merges_close_colors_past_its_candidate_limit() {
        let mut samples: Vec<(Color, f32)> = (0..20_000).map(|i| (Color::rgb(0.0, 0.0, 0.3 + 0.7 * i as f32 / 20_000.0), 0.001)).collect();
        samples.extend((0..20_000).map(|i| (Color::rgb(1.0, 0.8 * i as f32 / 20_000.0, 0.0), 0.0001)));
        samples.push((Color::rgb(0.0, 1.0, 0.0), 50.0));
        let p = theme_palette(&samples, 3);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], Color::rgb(0.0, 1.0, 0.0), "the heavy green first, exactly as given");
        assert!(p[1].to_hsb()[0] > 180.0 && p[2].to_hsb()[0] < 90.0, "then the blues, then the reds and oranges: {p:?}");
    }

    /// A row whose new color is its key color leaves that color, its tints and its other hues as
    /// they are, also when they are finer than color keys.
    #[test]
    fn a_row_mapped_to_its_own_key_color_keeps_its_colors() {
        let ink = Color::cmyk(0.270_04, 0.59, 0.9, 0.140_03);
        let key = ColorKey::of(&ink).color();
        assert_ne!(key, ink, "the key rounds the ink");
        for method in Method::ALL {
            let m = RowMap::new(method, &[key], key);
            assert!(same_color(m.map(ink), ink), "{}: {:?}", method.label(), m.map(ink));
            assert_eq!(m.tint(ink), Some(1.0), "{}", method.label());
        }
        // 12.5% puts components half way between two steps of a key.
        let tint = ink.tinted(0.125);
        let row = [key, ColorKey::of(&tint).color()];
        for method in [Method::PreserveTints, Method::ScaleTints] {
            assert_eq!(RowMap::new(method, &row, key).map(tint), tint, "{}", method.label());
        }
        let other = Color::cmyk(0.1, 0.2, 0.5, 0.3);
        assert_eq!(RowMap::new(Method::HueShift, &[key, other], key).map(other), other, "another hue keeps its inks");
        // A color that is only close to the key color becomes its tint, so near duplicates merge.
        let (red, close_by) = (Color::cmyk(0.0, 1.0, 1.0, 0.0), Color::cmyk(0.008, 1.0, 1.0, 0.0));
        for method in [Method::PreserveTints, Method::ScaleTints] {
            assert!(same_color(RowMap::new(method, &[red, close_by], red).map(close_by), red), "{}", method.label());
        }
        // Tints and Shades measures from the key color's lightness, not from the row's average.
        let (mid, light) = (Color::lab(60.0, 0.0, 0.0), Color::lab(60.6, 0.0, 0.0));
        let m = RowMap::new(Method::TintsShades, &[mid, light], mid);
        assert_eq!((m.map(mid), m.tint(mid)), (mid, Some(1.0)), "the key color is not shaded");
        assert!(m.map(light).to_lab().l > 60.0, "the lighter color still becomes a tint: {:?}", m.map(light));
        // A color close to the key color stays close to it, however far off the average is.
        let grays = [20.0, 20.2, 80.0].map(|l| Color::lab(l, 0.0, 0.0));
        let m = RowMap::new(Method::TintsShades, &grays, grays[1]);
        assert_eq!(m.key(), grays[1]);
        for c in grays {
            assert!((m.map(c).to_lab().l - c.to_lab().l).abs() < 0.05, "{c:?} keeps its lightness: {:?}", m.map(c));
        }
        // With another new color, the average is measured from again.
        let darker = RowMap::new(Method::TintsShades, &[mid, light], Color::lab(40.0, 0.0, 0.0));
        assert!(darker.map(mid).to_lab().l < 40.0, "a new color is still shaded for the key color: {:?}", darker.map(mid));
        // The model the row asks for still applies.
        let rgb = Color::rgb(0.8, 0.8, 0.8);
        let own = RowMap::new(Method::HueShift, &[key, rgb], key).with_own_model(true);
        assert_eq!(own.map(rgb).model(), key.model());
        // There a tint in another model becomes that tint of the new color, not its own conversion.
        let shown = keep_model(Color::WHITE, red);
        let own = RowMap::new(Method::ScaleTints, &[red, shown], red).with_own_model(true);
        assert!(close(own.map(shown), red.tinted(tint_of(shown, red))), "{:?}", own.map(shown));
        // A new color still changes them, in full for the unrounded key color.
        let to = Color::cmyk(1.0, 0.0, 0.0, 0.0);
        let m = RowMap::new(Method::ScaleTints, &row, to);
        assert_eq!(m.map(ink), to);
        assert!(close(m.map(tint), to.tinted(0.125)), "{:?}", m.map(tint));
    }

    #[test]
    fn neighboring_keys_are_near_and_unrounded_keeps_a_swatch_its_color() {
        let key = |c: Color| ColorKey::of(&c);
        assert!(key(Color::gray(0.4)).near(&key(Color::gray(0.4001))));
        assert!(!key(Color::gray(0.4)).near(&key(Color::gray(0.4002))));
        assert!(!key(Color::gray(0.0)).near(&key(Color::cmyk(0.0, 0.0, 0.0, 0.0))), "another model");
        let own = Color::gray(0.400_03);
        assert_eq!(unrounded(Color::gray(0.4), own), own);
        assert_eq!(unrounded(Color::gray(0.41), own), Color::gray(0.41));
        assert_eq!(unrounded(Color::gray(0.400_01), own), Color::gray(0.400_01), "a finer color is asked for as it is");
    }

    /// An RGB new color takes the place of a CMYK color with the inks of the color settings, not
    /// those of the profile-free formula, and a CMYK new color keeps its numbers.
    #[test]
    fn an_rgb_new_color_is_separated_through_the_color_settings_in_a_cmyk_row() {
        let ink = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        let blue = Color::rgb8(83, 170, 223);
        assert_ne!(blue.separated(), blue.in_model(Model::Cmyk), "the default space differs from the formula");
        for method in [Method::Exact, Method::ScaleTints, Method::HueShift] {
            assert_eq!(RowMap::new(method, &[ink], blue).map(ink), blue.separated(), "{}", method.label());
        }
        let to = Color::cmyk(0.1, 0.2, 0.3, 0.4);
        assert_eq!(RowMap::new(Method::Exact, &[ink], to).map(ink), to);
        // The other colors of a hue-shifted row, turned, go the same way.
        let navy = Color::cmyk(1.0, 0.8, 0.0, 0.5);
        let row = RowMap::new(Method::HueShift, &[ink, navy], blue);
        assert_eq!(row.key(), ink, "the more saturated color");
        let [h, s, v] = navy.to_hsb();
        let turn = blue.to_hsb()[0] - ink.to_hsb()[0];
        assert_eq!(row.map(navy), Color::from_display_rgb(hsb_to_rgb([h + turn, s, v])).separated());
        // And so does a Global Adjust.
        let paler = adjust(-0.5, 0.0, 0.0, 0.0);
        assert_eq!(paler.apply(navy), Color::from_display_rgb(hsb_to_rgb([h, s * 0.5, v])).separated());
    }

    /// Scale Tints gives an RGB key color's CMYK twin the new color in full, whether the twin has the
    /// inks of the color settings or is black ink alone, and half its ink half the tint.
    #[test]
    fn the_cmyk_twin_of_an_rgb_key_color_takes_the_whole_new_color() {
        let navy = Color::rgb8(0, 0, 128);
        for (key, twin) in [(navy, navy.separated()), (Color::BLACK, Color::BLACK.separated()), (Color::BLACK, Color::cmyk(0.0, 0.0, 0.0, 1.0))] {
            assert!((tint_of(twin, key) - 1.0).abs() < 1e-4 && is_tint(twin, key) && same_ink(twin, key), "{twin:?} of {key:?}");
            let half = twin.tinted(0.5);
            assert!((tint_of(half, key) - 0.5).abs() < 1e-4 && is_tint(half, key), "{half:?} of {key:?}");
        }
    }

    #[test]
    fn hue_shift_with_own_model_puts_every_colour_of_the_row_in_the_new_model() {
        let to = Color::cmyk(0.0, 1.0, 1.0, 0.0);
        let row = [Color::rgb(0.2, 0.2, 0.9), Color::rgb(0.1, 0.1, 0.5), Color::rgb(0.3, 0.3, 0.3)];
        let own = RowMap::new(Method::HueShift, &row, to).with_own_model(true);
        assert!(row.iter().all(|c| own.map(*c).model() == to.model()), "key and other colours alike");
        let kept = RowMap::new(Method::HueShift, &row, to);
        assert!(row.iter().all(|c| kept.map(*c).model() == c.model()));
    }

    fn adjust(saturation: f32, brightness: f32, temperature: f32, luminosity: f32) -> GlobalAdjust {
        GlobalAdjust { saturation, brightness, temperature, luminosity }
    }

    #[test]
    fn global_adjust_at_zero_leaves_every_color_as_it_is() {
        let zero = GlobalAdjust::default();
        assert!(zero.is_identity());
        assert!(adjust(f32::NAN, 0.0, f32::INFINITY, 0.0).is_identity(), "amounts that aren't finite count as 0");
        for c in [Color::rgb(0.3, 0.6, 0.9), Color::cmyk(0.1234, 0.5, 0.0, 0.07), Color::gray(0.4), Color::lab(55.0, 60.5, -40.25)] {
            assert_eq!(zero.apply(c), c);
        }
        assert!(!adjust(0.0, 0.0, 0.0, 0.01).is_identity());
        // At full brightness already: the way through HSB and back only rounds it.
        let bright = Color::rgb(1.0, 65.0 / 255.0, 35.0 / 255.0);
        assert_eq!(adjust(0.0, 0.5, 0.0, 0.0).apply(bright), bright);
        // A component out of range has the color key of its clamped value, and is still clamped.
        assert_eq!(adjust(0.0, 0.5, 0.0, 0.0).apply(Color::rgb(1.2, 0.0, 0.0)), Color::rgb(1.0, 0.0, 0.0));
    }

    #[test]
    fn global_adjust_saturation_and_brightness_reach_their_ends() {
        let c = Color::rgb(0.8, 0.4, 0.2);
        let [h, s, v] = c.to_hsb();
        let gray = adjust(-1.0, 0.0, 0.0, 0.0).apply(c).to_hsb();
        assert!(gray[1].abs() < 1e-4 && (gray[2] - v).abs() < 1e-4, "-100% saturation gives a gray as bright: {gray:?}");
        let more = adjust(0.5, 0.0, 0.0, 0.0).apply(c).to_hsb();
        assert!((more[0] - h).abs() < 0.5 && more[1] > s && (more[1] - (s * 1.5).min(1.0)).abs() < 1e-3, "{more:?}");
        assert!(adjust(-1.0, 0.0, 0.0, 0.0).apply(Color::rgb(0.5, 0.5, 0.5)) == Color::rgb(0.5, 0.5, 0.5), "a gray stays gray");
        assert!(adjust(0.0, -1.0, 0.0, 0.0).apply(c).to_hsb()[2] < 1e-4, "-100% brightness is black");
        assert!((adjust(0.0, 1.0, 0.0, 0.0).apply(c).to_hsb()[2] - 1.0).abs() < 1e-4, "+100% brightness is full brightness");
        let half = adjust(0.0, 0.5, 0.0, 0.0).apply(c).to_hsb();
        assert!((half[2] - (v + (1.0 - v) * 0.5)).abs() < 1e-3 && (half[1] - s).abs() < 1e-3, "{half:?}");
    }

    #[test]
    fn global_adjust_temperature_warms_and_cools() {
        let c = Color::rgb(0.5, 0.5, 0.5);
        let warm = adjust(0.0, 0.0, 1.0, 0.0).apply(c).to_rgb();
        let cool = adjust(0.0, 0.0, -1.0, 0.0).apply(c).to_rgb();
        assert!(warm[0] > warm[1] && warm[1] > warm[2], "warmer: more red, less blue {warm:?}");
        assert!(cool[2] > cool[1] && cool[1] > cool[0], "cooler: more blue, less red {cool:?}");
        let edge = adjust(0.0, 0.0, 1.0, 0.0).apply(Color::rgb(1.0, 0.0, 0.0));
        assert_eq!(edge, Color::rgb(1.0, 0.0, 0.0), "clamped at the ends of the channels");
    }

    #[test]
    fn global_adjust_luminosity_keeps_the_hue() {
        let lab = Color::lab(50.0, 30.0, -20.0);
        assert_eq!(adjust(0.0, 0.0, 0.0, 0.5).apply(lab), Color::lab(75.0, 30.0, -20.0), "a Lab color keeps a and b exactly");
        assert_eq!(adjust(0.0, 0.0, 0.0, -0.5).apply(lab), Color::lab(25.0, 30.0, -20.0));
        let c = Color::rgb(0.6, 0.35, 0.3);
        let (before, after) = (c.to_lab(), adjust(0.0, 0.0, 0.0, 0.2).apply(c).to_lab());
        assert!(after.l > before.l, "lighter: {after:?}");
        assert!((after.hue() - before.hue()).abs() < 2.0, "hue kept: {} vs {}", after.hue(), before.hue());
        let darkest = adjust(0.0, 0.0, 0.0, -1.0).apply(c).to_lab();
        assert!(darkest.l < before.l * 0.5, "-100% is far darker: {darkest:?}");
        assert_eq!(adjust(0.0, 0.0, 0.0, -1.0).apply(Color::gray(0.4)), Color::gray(1.0), "-100% makes a gray black");
    }

    #[test]
    fn global_adjust_keeps_the_model_and_the_ranges() {
        let all = adjust(1.0, 1.0, 1.0, 1.0);
        for c in [Color::rgb(0.3, 0.6, 0.9), Color::cmyk(0.2, 0.9, 0.1, 0.3), Color::gray(0.4), Color::lab(55.0, 60.0, -40.0)] {
            let out = all.apply(c);
            assert_eq!(out.model(), c.model(), "{c:?} → {out:?}");
            let comps: Vec<f32> = match out {
                Color::Rgb { r, g, b } => vec![r, g, b],
                Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
                Color::Gray { k } => vec![k],
                Color::Lab { l, .. } => vec![l / 100.0],
            };
            // test-lint: allow all-unguarded each arm above gives the components of its color model
            assert!(comps.iter().all(|v| v.is_finite() && (0.0..=1.0).contains(v)), "{out:?}");
        }
    }

    /// Under a working RGB space other than sRGB, the adjusted, hue-shifted and randomized colors
    /// show as the display colors worked out, converted into the working space once.
    #[test]
    fn recolored_colors_show_as_worked_out_under_a_wide_working_space() {
        crate::tests::in_prophoto(|| {
            let shows = |c: Color, want: [f32; 3], what: &str| {
                let got = c.to_rgb();
                assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1.0 / 255.0), "{what}: {c:?} shows {got:?}, not {want:?}");
            };
            let c = Color::rgb(0.5, 0.3, 0.4);
            let [h, s, v] = c.to_hsb();
            let [r, g, b] = c.to_rgb();
            let half = [h, s * 0.5, v];
            shows(adjust(-0.5, 0.0, 0.0, 0.0).apply(c), hsb_to_rgb(half), "saturation");
            shows(adjust(0.0, 0.0, 0.5, 0.0).apply(c), [r + 0.1, g, b - 0.1], "temperature");
            let [r2, g2, b2] = hsb_to_rgb(half);
            let mut lab = srgb_to_lab([r2 + 0.1, g2, b2 - 0.1]);
            lab.l *= 0.8;
            shows(adjust(-0.5, 0.0, 0.5, -0.2).apply(c), crate::cms::lab::lab_to_srgb(lab), "all the steps");
            // A row whose key color turns from red to green turns `c` by the same hue.
            let (red, green) = (Color::rgb(0.9, 0.1, 0.1), Color::rgb(0.1, 0.9, 0.1));
            let turn = green.to_hsb()[0] - red.to_hsb()[0];
            let row = RowMap::new(Method::HueShift, &[red, c], green);
            shows(row.map(c), hsb_to_rgb([h + turn, s, v]), "hue shift");
            let lab = Color::lab(60.0, -40.0, 30.0);
            let own = RowMap::new(Method::HueShift, &[red, c], lab).with_own_model(true).map(c);
            assert!(matches!(own, Color::Lab { .. }), "{own:?}");
            shows(own, hsb_to_rgb([h + lab.to_hsb()[0] - red.to_hsb()[0], s, v]), "hue shift into the new color's model");
            let [s2, v2] = {
                let mut rng = Rng::new(3);
                [rng.range(0.25, 1.0), rng.range(0.3, 1.0)]
            };
            shows(Rng::new(3).saturation_brightness(c), hsb_to_rgb([h, s2, v2]), "random saturation and brightness");
            // A gray has no saturation to change, so it keeps its numbers.
            let gray = Color::rgb(0.4, 0.4, 0.4);
            assert_eq!(adjust(0.5, 0.0, 0.0, 0.0).apply(Color::gray(0.4)), Color::gray(0.4));
            shows(adjust(0.5, 0.0, 0.0, 0.0).apply(gray), gray.to_rgb(), "gray");
        });
    }

    #[test]
    fn palette_snaps_to_the_nearest_colour() {
        let p = Palette::new([Color::rgb(1.0, 0.0, 0.0), Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::gray(0.5)]);
        assert_eq!(p.nearest(Color::rgb(0.9, 0.1, 0.1)), Color::rgb(1.0, 0.0, 0.0));
        assert_eq!(p.nearest(Color::rgb(0.45, 0.45, 0.45)), Color::gray(0.5));
        let lab = Palette::new([Color::lab(50.0, 70.0, 50.0), Color::lab(50.0, -60.0, 50.0)]);
        assert_eq!(lab.nearest(Color::rgb(0.9, 0.1, 0.1)), Color::lab(50.0, 70.0, 50.0), "library colours keep their model");
        assert_eq!(Palette::default().nearest(Color::WHITE), Color::WHITE);
    }

    #[test]
    fn randomizers_are_deterministic_and_keep_hue() {
        let mut a: Vec<u32> = (0..10).collect();
        let mut b = a.clone();
        Rng::new(7).shuffle(&mut a);
        Rng::new(7).shuffle(&mut b);
        assert_eq!(a, b);
        assert_ne!(a, (0..10).collect::<Vec<_>>());
        let c = Color::cmyk(0.0, 0.8, 0.9, 0.1);
        let r = Rng::new(3).saturation_brightness(c);
        assert!(matches!(r, Color::Cmyk { .. }));
        assert!(matches!(Rng::new(3).saturation_brightness(Color::lab(50.0, 40.0, 20.0)), Color::Lab { .. }));
        assert_eq!(Rng::new(3).saturation_brightness(Color::gray(0.4)).to_hsb()[1], 0.0, "greys stay grey");
    }

    fn unit(color: Color, uses: f64, row: usize, fixed: bool) -> WeighUnit {
        WeighUnit { color, uses, row, fixed }
    }

    #[test]
    fn row_shares_are_percent_of_the_uses() {
        let units = [unit(Color::rgb(1.0, 0.0, 0.0), 3.0, 0, true), unit(Color::rgb(0.0, 0.0, 1.0), 1.0, 1, true), unit(Color::WHITE, 5.0, 4, false)];
        assert_eq!(row_shares(&units, 2), vec![75.0, 25.0]);
        assert_eq!(row_shares(&[], 2), vec![0.0, 0.0]);
        assert_eq!(row_shares(&[unit(Color::WHITE, f64::NAN, 0, false)], 1), vec![0.0]);
    }

    #[test]
    fn weigh_moves_the_nearest_colors_toward_the_weights() {
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        let units = [
            unit(red, 1.0, 0, true),
            unit(Color::rgb(0.9, 0.1, 0.3), 1.0, 0, false),
            unit(Color::rgb(0.5, 0.0, 0.8), 1.0, 0, false),
            unit(blue, 1.0, 1, true),
        ];
        // Equal weights: the reddish purple, nearer blue than the red-pink is, moves.
        assert_eq!(weigh(&units, &[red, blue], &[1.0, 1.0]), vec![0, 0, 1, 1]);
        // Most of the weight on blue: both movable colors go, the row's own color stays.
        assert_eq!(weigh(&units, &[red, blue], &[0.0, 1.0]), vec![0, 1, 1, 1]);
        // Weights already met, or none positive: nothing moves.
        assert_eq!(weigh(&units, &[red, blue], &[3.0, 1.0]), vec![0, 0, 0, 1]);
        assert_eq!(weigh(&units, &[red, blue], &[0.0, f64::NAN]), vec![0, 0, 0, 1]);
        assert_eq!(weigh(&units, &[red, blue], &[1e308, 1e308]), vec![0, 0, 1, 1], "huge weights act as equal ones");
        assert_eq!(weigh(&units, &[red], &[1.0]), vec![0, 0, 0, 1], "a row past the anchors keeps its units");
    }

    #[test]
    fn weigh_takes_whole_units_and_stops_when_no_move_helps() {
        let (red, blue) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0));
        // A heavy unit: moving it would overshoot by more than staying misses.
        let units = [unit(red, 1.0, 0, true), unit(Color::rgb(0.8, 0.0, 0.2), 10.0, 0, false), unit(blue, 10.0, 1, true)];
        assert_eq!(weigh(&units, &[red, blue], &[1.0, 1.4]), vec![0, 0, 1]);
        assert_eq!(weigh(&units, &[red, blue], &[1.0, 20.0]), vec![0, 1, 1]);
        // Many units: the result still follows the weights.
        let many: Vec<WeighUnit> = (0..400).map(|i| unit(Color::rgb(i as f32 / 400.0, 0.2, 1.0 - i as f32 / 400.0), 1.0, 0, i == 0)).collect();
        let rows = weigh(&many, &[Color::rgb(0.0, 0.2, 1.0), Color::rgb(1.0, 0.2, 0.0)], &[1.0, 3.0]);
        assert_eq!(rows.iter().filter(|r| **r == 1).count(), 300);
        assert!(rows[399] == 1 && rows[1] == 0, "the reddest colors go to the red row");
        // Past the work limit (8,000 units by 7,000 rows) nothing moves.
        let units: Vec<WeighUnit> = (0..8_000).map(|i| unit(Color::WHITE, 1.0, 0, i == 0)).collect();
        let anchors = vec![Color::BLACK; 7_000];
        let weights = vec![1.0; 7_000];
        assert!(weigh(&units, &anchors, &weights).iter().all(|r| *r == 0));
    }
}
