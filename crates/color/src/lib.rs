//! Colour, paint and blend-mode types for VectorCraft.
//!
//! Colours keep the model the user picked them in (RGB, CMYK, Gray, Lab; HSB is a UI view of RGB),
//! so documents don't drift when converting back and forth. Rendering asks for [`Color::to_rgba`].
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod blend;
pub mod cms;
pub mod contour;
pub mod css;
pub mod freeform;
pub mod gradient;
pub mod harmony;
pub mod libraries;
pub mod oklab;
pub mod palette_io;
pub mod recolor;
pub mod swatch;
pub mod value;
pub mod wcag;

pub use blend::BlendMode;
pub use contour::{ContourCorners, ContourDirection, ContourGradient};
pub use freeform::{Freeform, FreeformMode, FreeformPoint};
pub use gradient::{Gradient, GradientGeom, GradientKind, GradientMethod, GradientPaint, GradientSpread, GradientStop, MidpointCurve};
pub use libraries::SwatchLibrary;
pub use swatch::{Swatch, SwatchGroup, default_swatches};

use serde::{Deserialize, Serialize};

/// A colour in its authoring model. Components are 0..=1, except Lab's.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "model", rename_all = "lowercase")]
pub enum Color {
    Rgb {
        r: f32,
        g: f32,
        b: f32,
    },
    Cmyk {
        c: f32,
        m: f32,
        y: f32,
        k: f32,
    },
    Gray {
        k: f32,
    },
    /// CIE L*a*b* (D50): L 0..100, a and b about −128..127. Device independent, the way spot
    /// colours are defined; it shows and separates through the active colour settings.
    Lab {
        l: f32,
        a: f32,
        b: f32,
    },
}

impl Default for Color {
    fn default() -> Self {
        Color::BLACK
    }
}

impl Color {
    pub const BLACK: Color = Color::Rgb { r: 0.0, g: 0.0, b: 0.0 };
    pub const WHITE: Color = Color::Rgb { r: 1.0, g: 1.0, b: 1.0 };

    pub fn rgb(r: f32, g: f32, b: f32) -> Self {
        Color::Rgb { r, g, b }
    }
    pub fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Color::Rgb { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0 }
    }
    pub fn cmyk(c: f32, m: f32, y: f32, k: f32) -> Self {
        Color::Cmyk { c, m, y, k }
    }
    pub fn gray(k: f32) -> Self {
        Color::Gray { k }
    }
    pub fn lab(l: f32, a: f32, b: f32) -> Self {
        Color::Lab { l, a, b }
    }

    /// Display (sRGB) colour through the active colour settings ([`cms::active`]): RGB is
    /// converted from the working RGB space, CMYK through the working CMYK profile (relative
    /// colorimetric). Grey is ink percentage (0 = white).
    pub fn to_rgb(&self) -> [f32; 3] {
        match *self {
            Color::Rgb { r, g, b } if cms::rgb_is_srgb() => [r, g, b],
            Color::Cmyk { c, m, y, k } if cms::cmyk_is_device() => cms::naive_cmyk_to_rgb([c, m, y, k]),
            // Illustrator's Gray is ink percentage: 0 = white, 1 = black.
            Color::Gray { k } => [1.0 - k; 3],
            Color::Lab { l, a, b } => cms::lab::lab_to_srgb(cms::Lab::new(l, a, b)),
            _ => cms::active().display_rgb(self),
        }
    }
    /// The display (sRGB) color `rgb` converted to the working RGB space. Colors outside that
    /// space are clipped by the conversion and show as the nearest color it gives. With sRGB as
    /// the working space, the numbers are kept as they are.
    pub fn from_display_rgb(rgb: [f32; 3]) -> Self {
        let [r, g, b] = if cms::rgb_is_srgb() { rgb } else { cms::active().srgb_to_rgb(rgb) };
        Color::Rgb { r, g, b }
    }
    /// The display (sRGB) color `rgb` expressed in `model`, each model worked out from the display
    /// numbers themselves: RGB in the working space ([`Color::from_display_rgb`]), CMYK by the
    /// profile-free formula of [`Color::to_cmyk`], Gray as the ink of the neutral of the same L*,
    /// and Lab. A neutral `rgb` is the gray of its own value.
    pub fn from_display_rgb_in(rgb: [f32; 3], model: cms::Model) -> Self {
        match model {
            cms::Model::Rgb => Color::from_display_rgb(rgb),
            cms::Model::Cmyk => {
                let [c, m, y, k] = cms::naive_rgb_to_cmyk(rgb);
                Color::Cmyk { c, m, y, k }
            }
            cms::Model::Gray => {
                let [r, g, b] = rgb;
                if r == g && g == b { Color::gray((1.0 - r).clamp(0.0, 1.0)) } else { cms::gray_of_lab(cms::lab::srgb_to_lab(rgb)) }
            }
            cms::Model::Lab => {
                let lab = cms::lab::srgb_to_lab(rgb);
                Color::lab(lab.l, lab.a, lab.b)
            }
        }
    }
    /// The display (sRGB) color `rgb` in this color's model, as a change to this color: CMYK
    /// separated through the active CMYK profile, with a color the inks print keeping its look, but
    /// black ink alone where this color is that and `rgb` has about no more of a hue than it, and
    /// the other models as [`Color::from_display_rgb_in`] gives them.
    pub fn changed_to(self, rgb: [f32; 3]) -> Self {
        if self.model() != cms::Model::Cmyk {
            return Color::from_display_rgb_in(rgb, self.model());
        }
        let spread = |[r, g, b]: [f32; 3]| r.max(g).max(b) - r.min(g).min(b);
        let hue_added = || {
            // Black ink shows a trace of a hue. A lighter gray shows it stronger, at the same
            // saturation.
            let own = self.to_rgb();
            let share = |rgb: [f32; 3]| rgb.map(|v| v / rgb.into_iter().fold(1e-3, f32::max));
            let differs = |a: [f32; 3], b: [f32; 3]| spread([a[0] - b[0], a[1] - b[1], a[2] - b[2]]);
            differs(rgb, own) > 0.01 && differs(share(rgb), share(own)) > 0.02
        };
        if !self.is_inked_gray() || hue_added() {
            let [c, m, y, k] = cms::display_inks(rgb);
            return Color::Cmyk { c, m, y, k };
        }
        if cms::cmyk_is_device() {
            return Color::from_display_rgb_in(rgb, cms::Model::Cmyk);
        }
        Color::with_black_as_bright([0.0; 3], rgb)
    }
    /// The CMYK color of the cyan, magenta and yellow `inks` with the black that makes it show as
    /// bright as the display (sRGB) color `rgb`: no black where it is no brighter without it, and
    /// full black where it is no darker with it.
    fn with_black_as_bright([c, m, y]: [f32; 3], rgb: [f32; 3]) -> Self {
        let bright: f32 = rgb.iter().sum();
        let (mut light, mut dark) = (0.0, 1.0);
        for _ in 0..16 {
            let k = (light + dark) / 2.0;
            let shown: f32 = Color::Cmyk { c, m, y, k }.to_rgb().iter().sum();
            if shown > bright { light = k } else { dark = k }
        }
        Color::Cmyk { c, m, y, k: if light > 0.0 { dark } else { 0.0 } }
    }
    /// Apply `change` to this color's display (sRGB) values and keep its color model.
    /// See [`Color::changed_as`] for how the result is converted back.
    pub fn changed_by(self, change: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        let shown = self.to_rgb();
        let changed = change(shown);
        self.changed_as(shown, changed, change)
    }

    /// Convert the adjusted display (sRGB) values `changed` back to this color's model.
    /// If `changed` equals the original display values `shown`, return this color as is.
    /// Evaluate `change` only on neutral probes for near-gray CMYK colors. If the probes stay
    /// neutral, favor adjusting black ink ([`Color::inked_gray_or`]).
    pub fn changed_as(self, shown: [f32; 3], changed: [f32; 3], change: impl Fn([f32; 3]) -> [f32; 3]) -> Self {
        if changed == shown {
            return self;
        }
        let Color::Cmyk { c, m, y, .. } = self else { return self.changed_to(changed) };
        let separated = || {
            let [c, m, y, k] = cms::display_inks(changed);
            Color::Cmyk { c, m, y, k }
        };
        if c.max(m).max(y) >= Color::INK_TINT {
            return separated();
        }
        if shown.into_iter().any(|value| {
            let [r, g, b] = change([value; 3]);
            r.max(g).max(b) - r.min(g).min(b) > 1e-3
        }) {
            return separated();
        }
        self.inked_gray_or(Color::with_black_as_bright([c, m, y], changed), separated)
    }
    /// This color changed to the display (sRGB) color `rgb` as its own model holds it
    /// ([`Color::changed_to`]: CMYK is separated through the active CMYK profile, Gray keeps the
    /// lightness, and the working RGB space clips what it can't show); the color as it is when it
    /// shows as `rgb` already.
    pub fn showing(self, rgb: [f32; 3]) -> Self {
        if self.to_rgb() == rgb { self } else { self.changed_to(rgb) }
    }
    /// Profile-free display RGB (`(1−c)(1−k)` …), the pre-colour-management formula (Lab, being
    /// device independent, is its sRGB colour).
    pub fn to_rgb_uncalibrated(&self) -> [f32; 3] {
        match *self {
            Color::Rgb { r, g, b } => [r, g, b],
            Color::Cmyk { c, m, y, k } => cms::naive_cmyk_to_rgb([c, m, y, k]),
            Color::Gray { k } => [1.0 - k; 3],
            Color::Lab { l, a, b } => cms::lab::lab_to_srgb(cms::Lab::new(l, a, b)),
        }
    }
    /// CIE Lab (D50) through the active colour settings.
    pub fn to_lab(&self) -> cms::Lab {
        cms::active().lab(self)
    }
    /// Color-managed CMYK in the active CMYK space (the front document's assigned CMYK profile, else
    /// the working CMYK space) with `intent` (see [`Color::to_cmyk`] for the profile-free formula).
    pub fn to_cmyk_managed(&self, intent: cms::Intent) -> [f32; 4] {
        cms::active().to_cmyk(self, intent)
    }
    /// This color's inks through the active color settings and their rendering intent, as File ›
    /// Document Color Mode converts it to CMYK. A CMYK color keeps its inks and a gray is black ink
    /// only.
    pub fn inks(&self) -> [f32; 4] {
        cms::inks(self)
    }
    /// This color as a CMYK color of its [`Color::inks`].
    pub fn separated(&self) -> Color {
        let [c, m, y, k] = self.inks();
        Color::Cmyk { c, m, y, k }
    }
    /// Gamut warning: true when this color can't be reproduced in the active CMYK space (the front
    /// document's assigned CMYK profile, else the working CMYK space).
    pub fn out_of_gamut(&self) -> bool {
        cms::active().out_of_gamut(self)
    }
    /// The colour exactly, as a key: its model and its components' bits (colours that only look
    /// alike, as a grey and the same RGB grey, differ).
    pub fn key(&self) -> [u32; 5] {
        match *self {
            Color::Rgb { r, g, b } => [0, r.to_bits(), g.to_bits(), b.to_bits(), 0],
            Color::Cmyk { c, m, y, k } => [1, c.to_bits(), m.to_bits(), y.to_bits(), k.to_bits()],
            Color::Gray { k } => [2, k.to_bits(), 0, 0, 0],
            Color::Lab { l, a, b } => [3, l.to_bits(), a.to_bits(), b.to_bits(), 0],
        }
    }
    pub fn to_rgba8(&self, alpha: f32) -> [u8; 4] {
        let [r, g, b] = self.to_rgb();
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [q(r), q(g), q(b), q(alpha)]
    }
    /// Profile-free CMYK (`k = 1 − max(r, g, b)` …), kept for exact legacy numbers; colour-managed
    /// separations use [`Color::to_cmyk_managed`].
    pub fn to_cmyk(&self) -> [f32; 4] {
        match *self {
            Color::Cmyk { c, m, y, k } => [c, m, y, k],
            _ => {
                let [r, g, b] = self.to_rgb();
                let k = 1.0 - r.max(g).max(b);
                if k >= 1.0 {
                    return [0.0, 0.0, 0.0, 1.0];
                }
                [(1.0 - r - k) / (1.0 - k), (1.0 - g - k) / (1.0 - k), (1.0 - b - k) / (1.0 - k), k]
            }
        }
    }
    /// HSB with hue in degrees 0..360, saturation and brightness 0..1.
    pub fn to_hsb(&self) -> [f32; 3] {
        rgb_to_hsb(self.to_rgb())
    }
    /// The RGB color whose own numbers have hue `h` (degrees), saturation `s` and brightness `v`
    /// (0..1), with no color conversion.
    pub fn from_hsb(h: f32, s: f32, v: f32) -> Self {
        let [r, g, b] = hsb_to_rgb([h, s, v]);
        Color::Rgb { r, g, b }
    }
    /// `#rrggbb` (display RGB).
    pub fn to_hex(&self) -> String {
        let [r, g, b, _] = self.to_rgba8(1.0);
        format!("#{r:02x}{g:02x}{b:02x}")
    }
    /// Parse `#rgb`, `#rrggbb` or a few CSS names.
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.trim();
        match s.to_ascii_lowercase().as_str() {
            "black" => return Some(Color::BLACK),
            "white" => return Some(Color::WHITE),
            "red" => return Some(Color::rgb(1.0, 0.0, 0.0)),
            "green" => return Some(Color::rgb8(0, 128, 0)),
            "blue" => return Some(Color::rgb(0.0, 0.0, 1.0)),
            _ => {}
        }
        let h = s.strip_prefix('#').unwrap_or(s);
        // `from_str_radix` accepts a leading `+`, so check the digits first.
        if !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let p = |i: usize, n: usize| u8::from_str_radix(h.get(i..i + n)?, 16).ok();
        match h.len() {
            3 => Some(Color::rgb8(p(0, 1)? * 17, p(1, 1)? * 17, p(2, 1)? * 17)),
            6 | 8 => Some(Color::rgb8(p(0, 2)?, p(2, 2)?, p(4, 2)?)),
            _ => None,
        }
    }
    /// Complement (Illustrator's Edit → Edit Colors → Invert is 1 - rgb; this is hue + 180), of the
    /// display color.
    pub fn complement(&self) -> Self {
        let [h, s, v] = self.to_hsb();
        Color::from_display_rgb(hsb_to_rgb([h + 180.0, s, v]))
    }
    /// The RGB color that shows as the inverse (1 - rgb) of the display color.
    pub fn invert(&self) -> Self {
        Color::from_display_rgb(self.to_rgb().map(|v| 1.0 - v))
    }
    /// The RGB inverse expressed in the color's own model: CMYK separated through the active CMYK
    /// profile ([`Color::changed_to`]); the ink of a gray, and of a CMYK color of black ink alone, is
    /// inverted, so inverting it again gives the color back ([`Color::inked_gray_or`]).
    pub fn invert_keep_model(&self) -> Self {
        // CMYK and Lab come from the display numbers: the working RGB space may not hold them.
        let separated = || self.changed_to(self.to_rgb().map(|v| 1.0 - v));
        match *self {
            Color::Gray { k } => Color::Gray { k: 1.0 - k },
            Color::Cmyk { c, m, y, k } => self.inked_gray_or(Color::Cmyk { c, m, y, k: 1.0 - k }, separated),
            _ => separated(),
        }
    }
    /// Complement in the colour's own model: each component becomes (highest + lowest) − itself,
    /// over R, G, B or over C, M, Y (K kept). For RGB this is the hue turned by 180°; a grey is its
    /// own complement; Lab turns its hue by 180° (a and b negated).
    pub fn complement_keep_model(&self) -> Self {
        let flip = |v: [f32; 3]| {
            let s = v[0].max(v[1]).max(v[2]) + v[0].min(v[1]).min(v[2]);
            v.map(|x| (s - x).clamp(0.0, 1.0))
        };
        match *self {
            Color::Rgb { r, g, b } => {
                let [r, g, b] = flip([r, g, b]);
                Color::Rgb { r, g, b }
            }
            Color::Cmyk { c, m, y, k } => {
                let [c, m, y] = flip([c, m, y]);
                Color::Cmyk { c, m, y, k }
            }
            Color::Gray { .. } => *self,
            Color::Lab { l, a, b } => Color::Lab { l, a: -a, b: -b },
        }
    }
    /// Linear interpolation in display RGB, as the RGB color that shows as the mix
    /// ([`Color::from_display_rgb`]). Between two RGB colors, the ends (`t` = 0 and 1) are the
    /// colors as they are, and so is every mix of two equal ones, not rounded by a conversion to
    /// the display and back.
    pub fn lerp(&self, other: &Color, t: f32) -> Color {
        self.unmixed(other, t).unwrap_or_else(|| Color::from_display_rgb(self.lerp_display(other, t)))
    }
    /// The color a mix of two RGB colors at `t` gives as it is: `self` at 0 and when the two are
    /// equal, `other` at 1. `None` in between, and for other models, whose mixes are RGB colors.
    pub(crate) fn unmixed(&self, other: &Color, t: f32) -> Option<Color> {
        let (Color::Rgb { .. }, Color::Rgb { .. }) = (self, other) else { return None };
        if t == 0.0 || self == other { Some(*self) } else { (t == 1.0).then_some(*other) }
    }
    /// The display RGB of [`Color::lerp`]'s mix, without the conversion into the working space.
    pub(crate) fn lerp_display(&self, other: &Color, t: f32) -> [f32; 3] {
        let (a, b) = (self.to_rgb(), other.to_rgb());
        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
    }
    /// Linear interpolation in the model both colors share when it is CMYK, Gray or Lab, else in
    /// display RGB ([`Color::lerp`]).
    pub fn lerp_keep_model(&self, other: &Color, t: f32) -> Color {
        let l = |x: f32, y: f32| x + (y - x) * t;
        match (*self, *other) {
            (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => Color::cmyk(l(c, c2), l(m, m2), l(y, y2), l(k, k2)),
            (Color::Gray { k }, Color::Gray { k: k2 }) => Color::gray(l(k, k2)),
            (Color::Lab { l: l1, a, b }, Color::Lab { l: l2, a: a2, b: b2 }) => Color::lab(l(l1, l2), l(a, a2), l(b, b2)),
            _ => self.lerp(other, t),
        }
    }
    /// The amount of black (0..1) of a color of black ink alone: a gray, or a CMYK color without
    /// cyan, magenta and yellow. `None` for any other color. White in either model is 0.
    pub fn black_ink(&self) -> Option<f32> {
        match *self {
            Color::Gray { k } => Some(k),
            Color::Cmyk { c, m, y, k } if c <= 0.0 && m <= 0.0 && y <= 0.0 => Some(k),
            _ => None,
        }
    }
    /// The most cyan, magenta and yellow, each about one 8-bit level, of a color that counts as black
    /// ink alone.
    const INK_TRACE: f32 = 0.005;
    /// The least cyan, magenta or yellow of a CMYK color that doesn't count as gray at all.
    const INK_TINT: f32 = 0.05;
    /// Whether this is a CMYK color of black ink alone, or with no more than a trace of the other
    /// inks (0.5%): a gray, whatever trace of a hue its black shows.
    fn is_inked_gray(&self) -> bool {
        matches!(*self, Color::Cmyk { c, m, y, .. } if c.max(m).max(y) <= Color::INK_TRACE)
    }
    /// What a command makes of this color: `gray` for a CMYK color of black ink alone, `colored` for
    /// one with 5% or more of another ink and for the other models. In between it is a mix of the two,
    /// so near grays that differ by a trace of ink, as in a scan, stay close.
    pub fn inked_gray_or(&self, gray: Color, colored: impl FnOnce() -> Color) -> Color {
        let Color::Cmyk { c, m, y, .. } = *self else { return colored() };
        let tinted = (c.max(m).max(y) - Color::INK_TRACE) / (Color::INK_TINT - Color::INK_TRACE);
        if tinted <= 0.0 {
            gray
        } else if tinted >= 1.0 {
            colored()
        } else {
            gray.lerp_keep_model(&colored(), tinted)
        }
    }
    /// Two colors given in inks, CMYK or gray, mixed at `t` in their inks: a gray between two grays, else a
    /// CMYK color, a gray as black ink alone. `None` when either is in another model.
    pub(crate) fn lerp_inks(&self, other: &Color, t: f32) -> Option<Color> {
        let inks = |color: &Color| match *color {
            Color::Gray { k } => Some(Color::cmyk(0.0, 0.0, 0.0, k)),
            Color::Cmyk { .. } => Some(*color),
            Color::Rgb { .. } | Color::Lab { .. } => None,
        };
        match (self, other) {
            (Color::Gray { .. }, Color::Gray { .. }) => Some(self.lerp_keep_model(other, t)),
            _ => Some(inks(self)?.lerp_keep_model(&inks(other)?, t)),
        }
    }
    /// The colour model this colour is authored in.
    pub fn model(&self) -> cms::Model {
        match self {
            Color::Rgb { .. } => cms::Model::Rgb,
            Color::Cmyk { .. } => cms::Model::Cmyk,
            Color::Gray { .. } => cms::Model::Gray,
            Color::Lab { .. } => cms::Model::Lab,
        }
    }
    /// This color expressed in `model`. RGB uses the display color in the working RGB space
    /// ([`Color::from_display_rgb`]). CMYK uses profile-free formulas ([`Color::to_cmyk`]). Edit
    /// Colors and Recolor Artwork convert with [`Color::separated`]. Gray matches the lightness of
    /// the color as it appears on screen, while Lab colors keep their own L* in Gray. Conversion to
    /// Lab uses [`Color::to_lab`]. A color already in `model` is returned unchanged.
    pub fn in_model(self, model: cms::Model) -> Color {
        if self.model() == model {
            return self;
        }
        match model {
            // Not from the display color, which may not hold the ink.
            cms::Model::Lab => {
                let cms::Lab { l, a, b } = self.to_lab();
                Color::Lab { l, a, b }
            }
            cms::Model::Gray => {
                let cms = cms::active();
                cms.convert(&self, model, cms.settings().intent)
            }
            _ => Color::from_display_rgb_in(self.to_rgb(), model),
        }
    }
    /// [`Color::in_model`], with CMYK separated through the active color settings
    /// ([`Color::separated`]).
    pub fn in_model_separated(self, model: cms::Model) -> Color {
        if model == cms::Model::Cmyk { self.separated() } else { self.in_model(model) }
    }
    /// Tint `t` (0..1) of this colour, the colour a tint of a global or spot swatch shows: CMYK and
    /// Gray inks scale by `t`, RGB and Lab mix toward white (`t` = 0 is paper white, 1 the colour
    /// itself; Lab toward L 100, a = b = 0, as a PDF Lab alternate interpolates).
    pub fn tinted(self, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        if t == 1.0 {
            return self;
        }
        match self {
            Color::Cmyk { c, m, y, k } => Color::Cmyk { c: c * t, m: m * t, y: y * t, k: k * t },
            Color::Gray { k } => Color::Gray { k: k * t },
            Color::Rgb { r, g, b } => {
                let w = |v: f32| v + (1.0 - v) * (1.0 - t);
                Color::Rgb { r: w(r), g: w(g), b: w(b) }
            }
            Color::Lab { l, a, b } => Color::Lab { l: 100.0 - (100.0 - l) * t, a: a * t, b: b * t },
        }
    }
    /// The color whose tint `t` ([`Color::tinted`]) is this one. At `t` = 0, which shows nothing of it,
    /// this color.
    pub fn untinted(self, t: f32) -> Color {
        if !(t > 0.0 && t < 1.0) {
            return self;
        }
        let ink = |v: f32| (v / t).clamp(0.0, 1.0);
        match self {
            Color::Cmyk { c, m, y, k } => Color::Cmyk { c: ink(c), m: ink(m), y: ink(y), k: ink(k) },
            Color::Gray { k } => Color::Gray { k: ink(k) },
            Color::Rgb { r, g, b } => Color::Rgb { r: 1.0 - ink(1.0 - r), g: 1.0 - ink(1.0 - g), b: 1.0 - ink(1.0 - b) },
            Color::Lab { l, a, b } => {
                let side = |v: f32| (v / t).clamp(-128.0, 127.0);
                Color::Lab { l: (100.0 - (100.0 - l) / t).clamp(0.0, 100.0), a: side(a), b: side(b) }
            }
        }
    }
    pub fn model_name(&self) -> &'static str {
        match self {
            Color::Rgb { .. } => "RGB",
            Color::Cmyk { .. } => "CMYK",
            Color::Gray { .. } => "Grayscale",
            Color::Lab { .. } => "Lab",
        }
    }
}

/// HSB (hue in degrees 0..360, saturation and brightness 0..1) of RGB numbers 0..1, with no color
/// conversion ([`Color::to_hsb`] reads the display color first).
pub fn rgb_to_hsb([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    // f32 rounding in rem_euclid can yield exactly 360; wrap back to 0.
    let h = if h >= 360.0 { 0.0 } else { h };
    let s = if max <= 0.0 { 0.0 } else { d / max };
    [h, s, max]
}

/// RGB numbers 0..1 of HSB `[h, s, v]` (hue in degrees, saturation and brightness 0..1): the inverse
/// of [`rgb_to_hsb`].
pub fn hsb_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m]
}

/// HSL (hue in degrees 0..360, saturation and lightness 0..1) of RGB numbers 0..1, with no color
/// conversion, as CSS Color 4 converts sRGB to HSL
/// (<https://www.w3.org/TR/css-color-4/#rgb-to-hsl>). The hue is 0 while the saturation is
/// powerless, and a color outside 0..1 that gives a negative saturation turns its hue by 180°. As in
/// the specification's conversion, a lightness of 0.00001 or less, a lightness less than 0.00001
/// below 1, or a saturation of 0.00001 or less reads as a gray.
pub fn rgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    const EPSILON: f32 = 1e-5;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    if d <= 0.0 {
        return [0.0, 0.0, l];
    }
    let mut s = if l.abs() <= EPSILON || (1.0 - l).abs() < EPSILON { 0.0 } else { (max - l) / l.min(1.0 - l) };
    let mut h = rgb_to_hsb([r, g, b])[0];
    if s < 0.0 {
        h += 180.0;
        s = -s;
    }
    if s <= EPSILON {
        return [0.0, 0.0, l];
    }
    let h = h.rem_euclid(360.0);
    [if h >= 360.0 { 0.0 } else { h }, s, l]
}

/// RGB numbers 0..1 of HSL `[h, s, l]` (hue in degrees, saturation and lightness 0..1), as CSS
/// Color 4 converts HSL to sRGB (<https://www.w3.org/TR/css-color-4/#hsl-to-rgb>): the inverse of
/// [`rgb_to_hsl`]. A hue outside 0..360 wraps into that range before the conversion, so -120°
/// gives the color of 240° and a hue of 10,000,000,000° the color of 280°. The specification's
/// sample code uses JavaScript's remainder operator and gives a different color for a negative hue.
pub fn hsl_to_rgb([h, s, l]: [f32; 3]) -> [f32; 3] {
    let h = h.rem_euclid(360.0);
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + h / 30.0).rem_euclid(12.0);
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

/// `new` expressed in the colour model of `orig` ([`Color::in_model`]): results of colour operations
/// (harmonies, blends, inversions, recolouring) keep the model of the colour they came from.
pub fn keep_model(orig: Color, new: Color) -> Color {
    new.in_model(orig.model())
}

/// What fills or strokes an object.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Paint {
    #[default]
    None,
    Solid {
        /// The colour shown: with a link, the swatch's colour at `tint` ([`Color::tinted`]).
        color: Color,
        /// Name of the global swatch this colour is linked to (edits to the swatch update it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        swatch: Option<String>,
        /// Tint of the linked swatch (0..1; 1 without a link): a spot tint prints this much of its
        /// plate, and swatch edits keep it.
        #[serde(default = "full_tint", skip_serializing_if = "is_full_tint")]
        tint: f32,
    },
    Gradient(Box<GradientPaint>),
    Pattern {
        pattern: String,
        /// Pattern space → document placement (Transform Patterns edits it; identity = tiles
        /// anchored at the document origin).
        #[serde(default, skip_serializing_if = "is_identity")]
        xf: kurbo::Affine,
    },
}

fn is_identity(a: &kurbo::Affine) -> bool {
    *a == kurbo::Affine::IDENTITY
}

pub(crate) fn full_tint() -> f32 {
    1.0
}

pub(crate) fn is_full_tint(t: &f32) -> bool {
    *t == 1.0
}

/// A tint as a whole percentage ("40" for 0.4).
pub fn tint_percent(t: f32) -> f32 {
    (t.clamp(0.0, 1.0) * 100.0).round()
}

impl Paint {
    pub fn solid(c: Color) -> Self {
        Paint::Solid { color: c, swatch: None, tint: 1.0 }
    }
    pub fn is_none(&self) -> bool {
        matches!(self, Paint::None)
    }
    /// The settings of a contour gradient paint.
    pub fn contour(&self) -> Option<ContourGradient> {
        match self {
            Paint::Gradient(g) => g.contour(),
            _ => None,
        }
    }
    /// The most an outward contour gradient can grow past the painted geometry
    /// ([`ContourGradient::outset`]).
    pub fn contour_outset(&self) -> f64 {
        self.contour().map_or(0.0, ContourGradient::outset)
    }
    pub fn color(&self) -> Option<Color> {
        match self {
            Paint::Solid { color, .. } => Some(*color),
            _ => None,
        }
    }
    /// This stroke paint as the fill of the stroke's outline, so the outline looks as the stroke
    /// did: without dither, which strokes ignore ([`GradientPaint::draws_as_pixels`]).
    pub fn stroke_as_fill(&self) -> Paint {
        match self {
            Paint::Gradient(g) if g.gradient.dither => {
                let mut g = g.clone();
                g.gradient.dither = false;
                Paint::Gradient(g)
            }
            p => p.clone(),
        }
    }
    /// The Registration colour: 100% of every ink, linked to [`swatch::REGISTRATION`].
    pub fn registration() -> Self {
        Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(swatch::REGISTRATION.into()), tint: 1.0 }
    }
    /// Is this a colour linked to the Registration swatch (it prints on every plate)?
    pub fn is_registration(&self) -> bool {
        matches!(self, Paint::Solid { swatch: Some(s), .. } if s == swatch::REGISTRATION)
    }
    pub fn label(&self) -> String {
        match self {
            Paint::None => "None".into(),
            Paint::Solid { color, swatch: Some(n), tint } if *tint < 1.0 => format!("{n} {}% ({})", tint_percent(*tint), color.to_hex()),
            Paint::Solid { color, swatch: Some(n), .. } => format!("{n} ({})", color.to_hex()),
            Paint::Solid { color, .. } => color.to_hex(),
            Paint::Gradient(g) => format!("{} gradient", g.gradient.kind.label()),
            Paint::Pattern { pattern, .. } => format!("pattern {pattern}"),
        }
    }
    /// [`Self::map_links`] with a gradient stop that prints its ink with process plates left in the color of that mix,
    /// which is no tint of the ink.
    pub fn map_links_keeping_mixes(&mut self, f: &mut dyn FnMut(&mut Color, &mut Option<String>, &mut f32) -> bool) -> bool {
        self.map_links_mixing(f, &|_| None)
    }
    /// [`Self::map_links`], after which each gradient stop that is still linked and has process plates takes the color
    /// `mix` gives for it, or the color it had before `f` when `mix` gives none. `mix` gets the stop as `f` left it, and
    /// may take its plates off. Returns whether anything changed.
    pub fn map_links_mixing(
        &mut self,
        f: &mut dyn FnMut(&mut Color, &mut Option<String>, &mut f32) -> bool,
        mix: &dyn Fn(&mut GradientStop) -> Option<Color>,
    ) -> bool {
        let mixes = matches!(&*self, Paint::Gradient(g) if g.gradient.stops.iter().any(|s| s.plates.is_some()));
        let before = mixes.then(|| self.clone());
        let changed = self.map_links(f);
        let Some(before) = before else { return changed };
        if let (Paint::Gradient(g), Paint::Gradient(was)) = (&mut *self, &before) {
            for (s, was) in g.gradient.stops.iter_mut().zip(&was.gradient.stops).filter(|(s, _)| s.plates.is_some()) {
                match mix(s) {
                    None => (s.color, s.tints) = (was.color, was.tints),
                    Some(color) if color != s.color => (s.color, s.tints) = (color, None),
                    Some(_) => {}
                }
            }
        }
        *self != before
    }
    /// Apply `f` to the colours of this paint that can link to a swatch (a solid colour, each
    /// gradient stop) with their link and tint; `f` returns true when it changed them. A colour
    /// left without a link gets tint 1, and a stop left without one also loses its process plates and
    /// tint source. A linked stop keeps its source while its color is a tint of that source or, at 100%,
    /// the color it had. A freeform gradient's points, which it draws from, go through `f` too, as
    /// unlinked colours (a link `f` gives them is dropped). Returns whether anything changed.
    pub fn map_links(&mut self, f: &mut dyn FnMut(&mut Color, &mut Option<String>, &mut f32) -> bool) -> bool {
        let mut one = |c: &mut Color, link: &mut Option<String>, tint: &mut f32| {
            let changed = f(c, link, tint);
            if link.is_none() {
                *tint = 1.0;
            }
            changed
        };
        match self {
            Paint::Solid { color, swatch, tint } => one(color, swatch, tint),
            Paint::Gradient(g) => {
                let stops = g.gradient.stops.iter_mut().fold(false, |ch, s| {
                    let source = s.tint_source().map(|ink| (ink, s.swatch.clone(), s.tint, s.color));
                    let changed = one(&mut s.color, &mut s.swatch, &mut s.tint);
                    // At the full ink, the CMYK color doesn't tell whether the source is still the ink's.
                    // It is when a tint of the same swatch is raised, or only the swatch's name changes.
                    let full = |link: &Option<String>, tint: f32, color: Color| {
                        (tint < 1.0 && s.swatch == *link && matches!(s.color, Color::Cmyk { .. })) || (tint >= 1.0 && s.color == color)
                    };
                    s.tints = source.filter(|_| s.swatch.is_some()).and_then(|(ink, link, tint, color)| {
                        let kept = if s.tint < 1.0 { s.color == ink.tinted(s.tint) } else { full(&link, tint, color) };
                        kept.then_some(gradient::TintSource { shown: s.color, ink })
                    });
                    let unplated = s.swatch.is_none() && s.plates.take().is_some();
                    changed | unplated | ch
                });
                let points =
                    g.freeform.iter_mut().flat_map(|ff| ff.points.iter_mut()).fold(false, |ch, p| one(&mut p.color, &mut None, &mut 1.0) | ch);
                stops | points
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hue_below_360() {
        let h = Color::Rgb { r: 1.0, g: 0.0, b: 1e-7 }.to_hsb()[0];
        assert!((0.0..360.0).contains(&h), "hue {h}");
    }

    #[test]
    fn hex_roundtrip() {
        let c = Color::from_hex("#ff8000").unwrap();
        assert_eq!(c.to_hex(), "#ff8000");
        assert_eq!(Color::from_hex("#fff").unwrap().to_hex(), "#ffffff");
        assert_eq!(Color::from_hex("zz"), None);
    }

    #[test]
    fn hex_rejects_sign_characters() {
        for bad in ["#+1+2+3", "+f+f+f", "#-1-2-3", "#+12+34+56", "#+f+f+f+f", "#12345+"] {
            assert_eq!(Color::from_hex(bad), None, "{bad}");
        }
        assert_eq!(Color::from_hex("#123"), Color::from_hex("#112233"));
    }

    #[test]
    fn hsb_roundtrip() {
        for hex in ["#ff0000", "#00ff00", "#0000ff", "#336699", "#ffffff", "#000000", "#c0ffee"] {
            let c = Color::from_hex(hex).unwrap();
            let [h, s, v] = c.to_hsb();
            assert_eq!(Color::from_hsb(h, s, v).to_hex(), hex, "{hex}");
        }
    }

    /// The HSL examples of CSS Color 4, section 7 (<https://www.w3.org/TR/css-color-4/#the-hsl-notation>),
    /// the first six rows, and two hues outside 0..360 that wrap into that range.
    #[test]
    fn hsl_follows_css_color_4() {
        for (hsl, hex) in [
            ([0.0, 1.0, 0.5], "#ff0000"),
            ([120.0, 1.0, 0.5], "#00ff00"),
            ([120.0, 1.0, 0.25], "#008000"),
            ([120.0, 1.0, 0.75], "#80ff80"),
            ([240.0, 1.0, 0.5], "#0000ff"),
            ([60.0, 1.0, 0.5], "#ffff00"),
            ([360.0, 1.0, 0.5], "#ff0000"),
            ([-120.0, 1.0, 0.5], "#0000ff"),
        ] {
            let [r, g, b] = hsl_to_rgb(hsl);
            assert_eq!(Color::rgb(r, g, b).to_hex(), hex, "{hsl:?}");
        }
        let [h, s, l] = rgb_to_hsl([1.0, 0.5, 0.0]);
        assert!((h - 30.0).abs() < 1e-4 && (s - 1.0).abs() < 1e-6 && (l - 0.5).abs() < 1e-6, "{h} {s} {l}");
        let [h, s, l] = rgb_to_hsl(Color::rgb8(255, 128, 0).to_rgb_uncalibrated());
        assert!((h - 30.0).abs() < 0.2 && (s - 1.0).abs() < 1e-6 && (l - 0.5).abs() < 1e-3, "{h} {s} {l}");
        // A gray has no hue: the hue is 0 and the saturation 0, at any lightness.
        for v in [0.0, 0.25, 0.5, 1.0] {
            assert_eq!(rgb_to_hsl([v, v, v]), [0.0, 0.0, v]);
        }
        // Black and white keep any hue and saturation they are given.
        assert_eq!(hsl_to_rgb([200.0, 0.7, 0.0]), [0.0, 0.0, 0.0]);
        assert_eq!(hsl_to_rgb([200.0, 0.7, 1.0]), [1.0, 1.0, 1.0]);
        // A color past the gamut that gives a negative saturation turns its hue by 180°.
        let [h, s, _] = rgb_to_hsl([1.2, 1.5, 1.4]);
        assert!(s > 0.0 && (h - (160.0 + 180.0)).abs() < 1e-3, "{h} {s}");
        // A huge hue wraps before the channels are worked out: 10,000,000,000° is 280°.
        let (huge, wrapped) = (hsl_to_rgb([10_000_000_000.0, 1.0, 0.5]), hsl_to_rgb([280.0, 1.0, 0.5]));
        assert!((0..3).all(|i| (huge[i] - wrapped[i]).abs() < 1e-6), "{huge:?} {wrapped:?}");
    }

    /// The 216 web colors go to HSL and back to the same 8-bit color.
    #[test]
    fn hsl_roundtrip() {
        let steps = [0x00, 0x33, 0x66, 0x99, 0xcc, 0xff];
        for r in steps {
            for g in steps {
                for b in steps {
                    let c = Color::rgb8(r, g, b);
                    let [h, s, l] = rgb_to_hsl(c.to_rgb_uncalibrated());
                    assert!((0.0..360.0).contains(&h) && (0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&l), "{}", c.to_hex());
                    let back = hsl_to_rgb([h, s, l]).map(|v| (v * 255.0).round() as u8);
                    assert_eq!(back, [r, g, b], "{}", c.to_hex());
                }
            }
        }
    }

    #[test]
    fn cmyk_conversions() {
        assert_eq!(Color::cmyk(0.0, 0.0, 0.0, 1.0).to_rgb_uncalibrated(), [0.0, 0.0, 0.0]);
        assert_eq!(Color::cmyk(1.0, 0.0, 0.0, 0.0).to_rgb_uncalibrated(), [0.0, 1.0, 1.0]);
        // Managed display: paper is white, 100% cyan is a press cyan (not #00ffff).
        assert_eq!(Color::cmyk(0.0, 0.0, 0.0, 0.0).to_hex(), "#ffffff");
        let [r, g, b] = Color::cmyk(1.0, 0.0, 0.0, 0.0).to_rgb();
        assert!(r < 0.2 && g > 0.5 && b > 0.8, "{r} {g} {b}");
        let k = Color::rgb(1.0, 0.0, 0.0).to_cmyk();
        assert_eq!(k, [0.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn gray_is_ink() {
        assert_eq!(Color::gray(0.0).to_hex(), "#ffffff");
        assert_eq!(Color::gray(1.0).to_hex(), "#000000");
    }

    #[test]
    fn complement_and_invert() {
        assert_eq!(Color::rgb(1.0, 0.0, 0.0).complement().to_hex(), "#00ffff");
        assert_eq!(Color::rgb(1.0, 0.0, 0.0).invert().to_hex(), "#00ffff");
    }

    /// Colors worked out from the display color show as worked out under a working RGB space other
    /// than sRGB, where RGB numbers are converted to the display once.
    #[test]
    fn colors_from_the_display_color_show_it_under_a_wide_working_space() {
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let shows = |c: Color, want: [f32; 3], what: &str| {
                let got = c.to_rgb();
                assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 0.5 / 255.0), "{what}: {got:?}, not {want:?}");
            };
            let want = [0.7, 0.4, 0.2];
            shows(Color::from_display_rgb(want), want, "the display color");
            let c = Color::rgb(0.5, 0.3, 0.4);
            let shown = c.to_rgb();
            assert!(shown.iter().zip([0.5, 0.3, 0.4]).any(|(a, b)| (a - b).abs() > 0.02), "the working space changes how it shows: {shown:?}");
            shows(c.invert(), shown.map(|v| 1.0 - v), "inverse");
            let [h, s, v] = rgb_to_hsb(shown);
            shows(c.complement(), hsb_to_rgb([h + 180.0, s, v]), "complement");
            for color in [Color::cmyk(0.2, 0.6, 0.1, 0.1), Color::gray(0.4), Color::lab(60.0, 40.0, 30.0)] {
                let rgb = color.in_model(cms::Model::Rgb);
                assert_eq!(rgb.model(), cms::Model::Rgb);
                shows(rgb, color.to_rgb(), color.model_name());
            }
            // A display color expressed in each model, and a color changed to show as another.
            for model in [cms::Model::Rgb, cms::Model::Lab] {
                let made = Color::from_display_rgb_in(want, model);
                assert_eq!(made.model(), model);
                shows(made, want, "in a model");
            }
            let inks = Color::from_display_rgb_in(want, cms::Model::Cmyk);
            assert!(matches!(inks, Color::Cmyk { .. }));
            assert!(inks.to_rgb_uncalibrated().iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5), "the profile-free inks: {inks:?}");
            let Color::Gray { k } = Color::from_display_rgb_in(want, cms::Model::Gray) else { panic!("not Gray") };
            assert!((k - 0.519).abs() < 0.001, "the neutral of the same L*: {k}");
            shows(c.showing(want), want, "changed");
            let green = Color::rgb(0.0, 1.0, 0.0);
            assert_eq!(green.showing(green.to_rgb()), green, "a color outside the display's gamut that shows as asked stays");
        });
    }

    /// `f` with ProPhoto RGB as the working RGB space.
    pub(super) fn in_prophoto<R>(f: impl FnOnce() -> R) -> R {
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), f)
    }

    /// The sRGB profile with its primaries moved toward gray: a working space that can't hold
    /// saturated sRGB colors.
    pub(super) fn narrow_rgb_icc() -> Vec<u8> {
        let mut icc = cms::icc_bytes(cms::SRGB).unwrap().to_vec();
        let word = |icc: &[u8], at: usize| u32::from_be_bytes(icc[at..at + 4].try_into().unwrap());
        let tags = word(&icc, 128) as usize;
        let colorants = [b"rXYZ", b"gXYZ", b"bXYZ"].map(|sig| {
            let entry = (0..tags).map(|i| 132 + i * 12).find(|e| &icc[*e..*e + 4] == sig).unwrap();
            word(&icc, entry + 4) as usize + 8
        });
        for axis in [0, 4, 8] {
            let values = colorants.map(|at| f64::from(word(&icc, at + axis) as i32));
            let mean = values.iter().sum::<f64>() / 3.0;
            for (at, value) in colorants.into_iter().zip(values) {
                icc[at + axis..at + axis + 4].copy_from_slice(&((0.7 * value + 0.3 * mean).round() as i32).to_be_bytes());
            }
        }
        icc
    }

    /// A CMYK color changed to a display color takes the inks of that color, also where the working
    /// RGB space can't hold it.
    #[test]
    fn a_changed_cmyk_color_takes_inks_past_the_working_space() {
        let narrow = cms::register_icc(&narrow_rgb_icc(), Some("Changed Ink Narrow RGB".into())).unwrap().name;
        let green = [0.0, 1.0, 0.0];
        let changed = [cms::DEVICE_CMYK, cms::GENERIC_CMYK].map(|cmyk| {
            let settings = cms::ColorSettings { rgb: narrow.clone(), cmyk: cmyk.into(), ..Default::default() };
            let cms = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
            cms::with_active(cms.clone(), || {
                let red = Color::cmyk(0.0, 1.0, 1.0, 0.0);
                (red.changed_to(green), Color::from_display_rgb(green).separated(), cms.srgb_to_cmyk(green, cms::Intent::RelativeColorimetric))
            })
        });
        assert!(cms::unregister_icc(&narrow));
        for (got, clipped, [c, m, y, k]) in changed {
            assert_ne!(got, clipped, "the working space clips the color");
            assert_eq!(got, Color::cmyk(c, m, y, k));
        }
        assert_eq!(changed[0].0, Color::cmyk(1.0, 0.0, 1.0, 0.0), "the whole green of the device inks");
    }

    /// CMYK and Lab colors invert to the inverse of their display color, also where that is
    /// outside the working RGB space.
    #[test]
    fn inks_and_lab_invert_past_the_working_space() {
        let narrow = cms::register_icc(&narrow_rgb_icc(), Some("Invert Narrow RGB".into())).unwrap().name;
        let settings = cms::ColorSettings { rgb: narrow.clone(), ..Default::default() };
        let cms = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        // Cyan's inverse is a red outside the working space.
        let (shown, want, inks, separated) = cms::with_active(cms.clone(), || {
            let inverse = |c: Color| c.to_rgb().map(|v| 1.0 - v);
            let cyan = Color::lab(91.1, -50.0, -15.0);
            assert!(cyan.invert().to_rgb()[1] > inverse(cyan)[1] + 0.02, "the working space clips the inverse");
            let ink = Color::cmyk(1.0, 0.0, 0.0, 0.0);
            let separated = cms.srgb_to_cmyk(inverse(ink), cms::Intent::RelativeColorimetric);
            (cyan.invert_keep_model().to_rgb(), inverse(cyan), ink.invert_keep_model(), separated)
        });
        assert!(cms::unregister_icc(&narrow));
        for (a, b) in shown.into_iter().zip(want) {
            assert!((a - b).abs() < 1.0 / 255.0, "{shown:?}, not {want:?}");
        }
        let [c, m, y, k] = separated;
        assert_eq!(inks, Color::cmyk(c, m, y, k), "the inks of the inverse itself");
    }

    /// Black ink alone inverts as a gray's ink does: light tints stay apart, white paper and full
    /// black trade places, inverting twice gives the ink back, and an 8-bit level of another ink
    /// beside the black makes no difference. A color with a hue doesn't invert that way, and from
    /// one to the other the inks change little by little.
    #[test]
    fn black_ink_alone_inverts_as_a_gray() {
        for space in [cms::GENERIC_CMYK, cms::FOGRA51_CMYK, cms::DEVICE_CMYK] {
            let settings = cms::ColorSettings { cmyk: space.into(), ..Default::default() };
            cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
                for (k, inverse) in [(0.0, 1.0), (0.0625, 0.9375), (0.125, 0.875), (0.75, 0.25), (1.0, 0.0)] {
                    for trace in [0.0, 1.0 / 255.0] {
                        let black = Color::cmyk(trace, 0.0, 0.0, k);
                        assert_eq!(black.invert_keep_model(), Color::cmyk(trace, 0.0, 0.0, inverse), "{space}");
                        assert_eq!(black.invert_keep_model().invert_keep_model(), black, "{space}: twice");
                    }
                }
                let rose = Color::cmyk(0.2, 0.5, 0.3, 0.25);
                assert_ne!(rose.invert_keep_model(), Color::cmyk(0.2, 0.5, 0.3, 0.75), "{space}: a color with a hue");
                let inks = |cyan: u8| Color::cmyk(f32::from(cyan) / 255.0, 0.0, 0.0, 0.25).invert_keep_model().to_cmyk();
                for level in 0..16 {
                    let (here, next) = (inks(level), inks(level + 1));
                    for (a, b) in here.into_iter().zip(next) {
                        assert!((a - b).abs() < 0.1, "{space}: cyan {level} of 255 inverts to {here:?}, the next level to {next:?}");
                    }
                }
            });
        }
    }

    /// The ends of a mix of two RGB colors, and every mix of two equal ones, keep their numbers,
    /// also for a color the display can't show.
    #[test]
    fn rgb_mixes_keep_their_ends_exactly() {
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
            let (green, red) = (Color::rgb(0.0, 1.0, 0.0), Color::rgb(0.9, 0.1, 0.1));
            assert_ne!(Color::from_display_rgb(green.to_rgb()), green, "outside the display's gamut");
            assert_eq!((green.lerp(&red, 0.0), red.lerp(&green, 1.0)), (green, green));
            assert_eq!(green.lerp_keep_model(&green, 0.3), green);
            for method in GradientMethod::ALL {
                let ends = (method.mix(&green, &red, 0.0), method.mix(&red, &green, 1.0), method.mix(&green, &green, 0.3));
                assert_eq!(ends, (green, green, green), "{method:?}");
            }
        });
    }

    #[test]
    fn complement_keeps_the_model() {
        assert_eq!(Color::rgb(1.0, 0.0, 0.0).complement_keep_model(), Color::rgb(0.0, 1.0, 1.0));
        // Same as turning the hue by 180° for RGB.
        let c = Color::rgb8(204, 102, 51);
        assert_eq!(c.complement_keep_model().to_hex(), c.complement().to_hex());
        assert_eq!(Color::cmyk(0.0, 1.0, 1.0, 0.2).complement_keep_model(), Color::cmyk(1.0, 0.0, 0.0, 0.2));
        assert_eq!(Color::gray(0.3).complement_keep_model(), Color::gray(0.3));
        assert_eq!(Color::gray(0.25).invert_keep_model(), Color::gray(0.75));
        assert!(matches!(Color::cmyk(0.0, 1.0, 1.0, 0.0).invert_keep_model(), Color::Cmyk { .. }));
        assert_eq!(Color::rgb(1.0, 1.0, 0.0).invert_keep_model(), Color::rgb(0.0, 0.0, 1.0));
    }

    #[test]
    fn colours_convert_between_models_and_keep_them() {
        use cms::Model;
        let red = Color::rgb(1.0, 0.0, 0.0);
        assert_eq!(red.in_model(Model::Cmyk), Color::cmyk(0.0, 1.0, 1.0, 0.0));
        assert_eq!(red.in_model(Model::Rgb), red, "already RGB: unchanged");
        assert_eq!(Color::gray(0.25).in_model(Model::Gray), Color::gray(0.25));
        assert_eq!(Color::WHITE.in_model(Model::Gray), Color::gray(0.0));
        assert_eq!(keep_model(Color::cmyk(0.1, 0.2, 0.3, 0.0), red).model(), Model::Cmyk);
        assert_eq!(keep_model(Color::gray(0.5), red).model(), Model::Gray);
        assert_eq!(keep_model(red, Color::rgb(0.0, 0.5, 1.0)), Color::rgb(0.0, 0.5, 1.0));
    }

    /// RGB and CMYK become the gray of their display color. Lab keeps its own L*, and a neutral
    /// keeps its own value.
    #[test]
    fn a_color_becomes_the_gray_of_its_lightness() {
        use cms::Model;
        let ink = |c: Color| {
            let Color::Gray { k } = c else { panic!("not Gray: {c:?}") };
            k
        };
        let cms = cms::active();
        // sRGB red is L* 54.3, and so is a neutral of 50.9% display value.
        let red = Color::rgb(1.0, 0.0, 0.0);
        for gray in [
            red.in_model(Model::Gray),
            Color::from_display_rgb_in([1.0, 0.0, 0.0], Model::Gray),
            cms.convert(&red, Model::Gray, cms::Intent::RelativeColorimetric),
        ] {
            assert!((ink(gray) - 0.491).abs() < 0.001, "{gray:?}");
        }
        for c in [Color::cmyk(0.1, 0.8, 0.3, 0.05), Color::cmyk(1.0, 0.0, 0.0, 0.0)] {
            assert_eq!(c.in_model(Model::Gray), Color::from_display_rgb_in(c.to_rgb(), Model::Gray), "{c:?}");
        }
        let lab = Color::lab(60.0, 40.0, -30.0);
        let (own, gray) = (lab.to_lab().l, lab.in_model(Model::Gray).to_lab().l);
        assert!((own - gray).abs() < 0.05, "{lab:?}: L* {own}, not {gray}");
        assert_eq!(Color::rgb(0.25, 0.25, 0.25).in_model(Model::Gray), Color::gray(0.75), "a neutral");
    }

    /// Black ink alone stays that through a change that keeps neutrals neutral, also when that is
    /// an inversion, and takes other inks from one that adds a hue. A CMYK color with a hue takes
    /// the inks of the changed display color.
    #[test]
    fn a_change_of_display_colors_keeps_black_ink_alone() {
        let settings = cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() };
        let cms = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        cms::with_active(cms.clone(), || {
            let invert = |rgb: [f32; 3]| rgb.map(|v| 1.0 - v);
            let text = Color::cmyk(0.0, 0.0, 0.0, 1.0);
            let light = text.changed_by(invert);
            assert!(light.black_ink().is_some_and(|k| k > 0.02 && k < 0.5), "{light:?}");
            let back = light.changed_by(invert);
            assert!(back.black_ink().is_some_and(|k| k > 0.99), "{back:?}");
            assert_eq!(text.changed_by(|_| [1.0; 3]), Color::cmyk(0.0, 0.0, 0.0, 0.0), "white is bare paper");
            assert_eq!(Color::cmyk(0.0, 0.0, 0.0, 0.0).changed_by(invert), text, "bare paper");
            let black = Color::cmyk(0.0, 0.0, 0.0, 0.5);
            let [r, g, b] = black.to_rgb();
            let threshold = (r.min(g).min(b) + r.max(g).max(b)) / 2.0;
            let thresholded = black.changed_by(|rgb| rgb.map(|v| if v < threshold { 0.0 } else { 1.0 }));
            assert!(thresholded.black_ink().is_some_and(|k| k > 0.0 && k < 1.0), "{thresholded:?}");
            for step in [0.2, 0.005] {
                let warm = Color::cmyk(0.0, 0.0, 0.0, 0.5).changed_by(|[r, g, b]| [r + step, g, b - step]);
                assert_eq!(warm.black_ink(), None, "a hue takes other inks: {warm:?}");
            }
            let mean = (r + g + b) / 3.0;
            assert_ne!(r, mean);
            let red_shifted = black.changed_by(|[r, g, b]| [if r == mean { r } else { r + 0.2 }, g, b]);
            assert_eq!(red_shifted.black_ink(), None, "a red shift takes other inks: {red_shifted:?}");
            let ink = Color::cmyk(0.2, 0.5, 0.3, 0.1);
            let [c, m, y, k] = cms.srgb_to_cmyk(invert(ink.to_rgb()), cms::Intent::RelativeColorimetric);
            assert_eq!(ink.changed_by(invert), Color::cmyk(c, m, y, k));
            assert_eq!(ink.showing(invert(ink.to_rgb())), Color::cmyk(c, m, y, k));
        });
    }

    #[test]
    fn tints_scale_inks_and_mix_rgb_toward_white() {
        let close = |a: Color, b: Color| {
            let v = |c: Color| match c {
                Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
                Color::Rgb { r, g, b } => vec![r, g, b],
                Color::Gray { k } => vec![k],
                Color::Lab { l, a, b } => vec![l, a, b],
            };
            a.model() == b.model() && v(a).iter().zip(v(b)).all(|(x, y)| (x - y).abs() < 1e-6)
        };
        assert!(close(Color::cmyk(0.5, 1.0, 0.0, 0.2).tinted(0.4), Color::cmyk(0.2, 0.4, 0.0, 0.08)));
        assert!(close(Color::gray(0.5).tinted(0.5), Color::gray(0.25)));
        assert!(close(Color::rgb(1.0, 0.0, 0.5).tinted(0.4), Color::rgb(1.0, 0.6, 0.8)), "RGB mixes toward white");
        assert!(close(Color::lab(40.0, 60.0, -20.0).tinted(0.25), Color::lab(85.0, 15.0, -5.0)), "Lab mixes toward paper white");
        assert_eq!(Color::rgb(0.2, 0.4, 0.6).tinted(1.0), Color::rgb(0.2, 0.4, 0.6));
        assert_eq!(Color::cmyk(0.3, 0.3, 0.3, 0.3).tinted(0.0), Color::cmyk(0.0, 0.0, 0.0, 0.0));
        assert_eq!(Color::rgb(0.0, 0.0, 0.0).tinted(-1.0).to_hex(), "#ffffff", "clamped");
        for (tint, t, ink) in [
            (Color::cmyk(0.2, 0.4, 0.0, 0.08), 0.4, Color::cmyk(0.5, 1.0, 0.0, 0.2)),
            (Color::gray(0.25), 0.5, Color::gray(0.5)),
            (Color::rgb(1.0, 0.6, 0.8), 0.4, Color::rgb(1.0, 0.0, 0.5)),
            (Color::lab(85.0, 15.0, -5.0), 0.25, Color::lab(40.0, 60.0, -20.0)),
            (Color::rgb(1.0, 1.0, 1.0), 0.0, Color::rgb(1.0, 1.0, 1.0)),
        ] {
            assert!(close(tint.untinted(t), ink), "{tint:?} is the tint {t} of {ink:?}: {:?}", tint.untinted(t));
        }
        assert_eq!(tint_percent(0.404), 40.0);
    }

    #[test]
    fn tints_serialize_only_below_full_and_read_old_files() {
        let full = serde_json::to_string(&Paint::Solid { color: Color::gray(1.0), swatch: Some("Ink".into()), tint: 1.0 }).unwrap();
        assert!(!full.contains("tint"), "{full}");
        let old: Paint = serde_json::from_str(r#"{"type":"solid","color":{"model":"gray","k":1.0},"swatch":"Ink"}"#).unwrap();
        assert_eq!(old, Paint::Solid { color: Color::gray(1.0), swatch: Some("Ink".into()), tint: 1.0 });
        let t = Paint::Solid { color: Color::gray(0.4), swatch: Some("Ink".into()), tint: 0.4 };
        let s = serde_json::to_string(&t).unwrap();
        assert!(s.contains("\"tint\":0.4"), "{s}");
        assert_eq!(serde_json::from_str::<Paint>(&s).unwrap(), t);
        assert_eq!(t.label(), "Ink 40% (#999999)");
    }

    #[test]
    fn mapping_links_resets_the_tint_of_unlinked_colours() {
        let mut p = Paint::Solid { color: Color::gray(0.4), swatch: Some("Ink".into()), tint: 0.4 };
        assert!(p.map_links(&mut |_, l, _| l.take().is_some()));
        assert_eq!(p, Paint::solid(Color::gray(0.4)));
        let mut g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        g.map_links(&mut |_, l, t| {
            *l = Some("Ink".into());
            *t = 0.5;
            true
        });
        let Paint::Gradient(g) = g else { panic!("a gradient") };
        assert_eq!(g.gradient.stops.len(), 2);
        assert!(g.gradient.stops.iter().all(|s| s.swatch.as_deref() == Some("Ink") && s.tint == 0.5));
    }

    #[test]
    fn mapping_links_drops_the_process_plates_of_unlinked_stops() {
        let mut gradient = Gradient::default();
        let ink = Color::cmyk(0.0, 0.4, 0.0, 0.0);
        gradient.stops[0].swatch = Some("Ink".into());
        (gradient.stops[0].color, gradient.stops[0].tint, gradient.stops[0].plates) = (ink, 0.4, Some([0.3, 0.0, 0.0, 0.0]));
        let mut g = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        // Unlinking the stop takes its plates with its tint and keeps the colour it shows.
        assert!(g.map_links(&mut |_, l, _| l.take().is_some()));
        let Paint::Gradient(gp) = &g else { panic!("a gradient") };
        let st = &gp.gradient.stops[0];
        assert_eq!((st.color, st.swatch.as_deref(), st.tint, st.plates), (ink, None, 1.0, None));
        // A linked stop keeps its plates.
        let mut linked = Gradient::default();
        (linked.stops[0].swatch, linked.stops[0].plates) = (Some("Ink".into()), Some([0.3, 0.0, 0.0, 0.0]));
        let mut l = Paint::Gradient(Box::new(GradientPaint::new(linked)));
        assert!(!l.map_links(&mut |_, _, _| false));
        let Paint::Gradient(lp) = &l else { panic!("a gradient") };
        assert_eq!(lp.gradient.stops[0].plates, Some([0.3, 0.0, 0.0, 0.0]));
        // An unlinked stop that still has plates loses them, and that counts as a change.
        let mut stale = Gradient::default();
        stale.stops[1].plates = Some([0.0, 0.0, 0.2, 0.0]);
        let mut p = Paint::Gradient(Box::new(GradientPaint::new(stale)));
        assert!(p.map_links(&mut |_, _, _| false));
        let Paint::Gradient(pp) = &p else { panic!("a gradient") };
        assert_eq!(pp.gradient.stops.len(), 2);
        assert!(pp.gradient.stops.iter().all(|s| s.plates.is_none()));
    }

    #[test]
    fn a_linked_stop_with_process_plates_takes_the_color_of_its_mix() {
        let (mix, shown) = (Color::cmyk(0.3, 0.4, 0.0, 0.0), Color::cmyk(0.0, 0.8, 0.0, 0.0));
        let linked = |plates| GradientStop { swatch: Some("Ink".into()), tint: 0.4, plates, ..GradientStop::new(0.0, mix) };
        let stops = vec![linked(Some([0.3, 0.0, 0.0, 0.0])), linked(None)];
        let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let recolor = &mut |c: &mut Color, _: &mut Option<String>, _: &mut f32| std::mem::replace(c, shown) != shown;
        let colors = |p: &Paint| match p {
            Paint::Gradient(g) => g.gradient.stops.iter().map(|s| s.color).collect::<Vec<_>>(),
            _ => vec![],
        };
        let mut kept = paint.clone();
        assert!(kept.map_links_keeping_mixes(recolor));
        assert_eq!(colors(&kept), [mix, shown]);
        assert!(!kept.map_links_keeping_mixes(recolor), "nothing is left to change");
        let new = Color::cmyk(0.3, 0.8, 0.0, 0.0);
        let mut mixed = paint.clone();
        assert!(mixed.map_links_mixing(recolor, &|_| Some(new)));
        assert_eq!(colors(&mixed), [new, shown]);
        // An unlinked stop has no mix: it keeps the color `f` leaves it.
        let mut unlinked = paint;
        assert!(unlinked.map_links_mixing(&mut |_, l, _| l.take().is_some(), &|_| Some(new)));
        assert_eq!(colors(&unlinked), [mix, mix]);
    }

    #[test]
    fn a_stop_loses_its_tint_source_when_unlinked_or_given_an_unrelated_ink() {
        let ink = Color::rgb(0.7, 0.2, 0.3);
        let shown = ink.tinted(0.5);
        let mut gradient = Gradient::default();
        let stop = &mut gradient.stops[0];
        stop.set_color(shown, Some(("Ink".into(), 0.5)));
        stop.tints = Some(gradient::TintSource { shown, ink });
        let original = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        for (link, color, tint, source) in
            [(None, shown, 0.5, None), (Some("Other"), ink.tinted(0.3), 0.3, Some(ink)), (Some("Other"), Color::BLACK, 0.5, None)]
        {
            let mut p = original.clone();
            assert!(p.map_links(&mut |c, l, t| {
                if l.is_none() {
                    return false;
                }
                (*c, *l, *t) = (color, link.map(str::to_string), tint);
                true
            }));
            let Paint::Gradient(g) = p else { panic!("a gradient") };
            let stop = &g.gradient.stops[0];
            assert_eq!(stop.swatch.as_deref(), link);
            assert_eq!(stop.tints, source.map(|ink| gradient::TintSource { shown: color, ink }));
        }
    }

    #[test]
    fn lab_colours_serialize_with_their_tag_and_keep_their_model() {
        let c = Color::lab(52.5, 70.0, -30.0);
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(s, r#"{"model":"lab","l":52.5,"a":70.0,"b":-30.0}"#);
        assert_eq!(serde_json::from_str::<Color>(&s).unwrap(), c);
        assert_eq!((c.model(), c.model_name()), (cms::Model::Lab, "Lab"));
        assert_eq!(c.complement_keep_model(), Color::lab(52.5, -70.0, 30.0));
        assert_eq!(c.invert_keep_model().model(), cms::Model::Lab);
        // Results of colour operations on a Lab colour stay Lab, and the conversion is exact.
        let red = Color::rgb(1.0, 0.0, 0.0);
        let Color::Lab { l, a, b } = keep_model(c, red) else { panic!("Lab") };
        assert!((l - 54.29).abs() < 0.1 && (a - 80.8).abs() < 0.3 && (b - 69.9).abs() < 0.3, "{l} {a} {b}");
        assert_eq!(keep_model(c, red).to_hex(), "#ff0000");
        assert_eq!(Color::lab(100.0, 0.0, 0.0).to_hex(), "#ffffff");
        assert_eq!(Color::lab(0.0, 0.0, 0.0).to_rgb_uncalibrated(), [0.0; 3]);
    }

    #[test]
    fn paint_serde() {
        let p = Paint::solid(Color::rgb8(10, 20, 30));
        let s = serde_json::to_string(&p).unwrap();
        assert!(s.contains("\"type\":\"solid\""));
        assert_eq!(serde_json::from_str::<Paint>(&s).unwrap(), p);
    }
}
