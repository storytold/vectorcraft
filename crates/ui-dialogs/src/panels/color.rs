//! What the dialogs and panels of this crate use of the app's `panels::color`.

use crate::VectorcraftApp;
use craft::theme::{Channel, ColorModel, DefaultOn, MAX_CHANNELS, ModelValues, RgbModel, Srgba};
use std::cell::RefCell;
use std::collections::HashMap;
use vectorcraft_color::{Color, GradientPaint, Paint, cms};

/// The color's numeric components in the active working RGB space.
pub fn working_rgb(c: &Color) -> [f32; 3] {
    let cms = cms::active();
    cms.convert(c, cms::Model::Rgb, cms.settings().intent).to_rgb_uncalibrated()
}

/// `c` as the framework's encoded sRGB.
pub fn srgba(c: &Color) -> Srgba {
    let [r, g, b] = c.to_rgb();
    Srgba::rgb(r, g, b)
}

/// RGB in the active working space, 0 to 255: the panel's RGB rows show and edit the stored components, so a wide
/// working space shows its own numbers rather than sRGB's.
pub struct WorkingRgb;

impl ColorModel for WorkingRgb {
    fn id(&self) -> &'static str {
        RgbModel.id()
    }
    fn name(&self) -> &'static str {
        RgbModel.name()
    }
    fn channels(&self) -> &[Channel] {
        static RGB: RgbModel = RgbModel;
        RGB.channels()
    }
    fn from_srgb(&self, c: Srgba) -> ModelValues {
        let [r, g, b] = cms::active().srgb_to_rgb([c.r, c.g, c.b]);
        model_values(&Color::rgb(r, g, b))
    }
    fn to_srgb(&self, v: &[f32; MAX_CHANNELS]) -> Srgba {
        srgba(&Color::rgb(v[0] / 255.0, v[1] / 255.0, v[2] / 255.0))
    }
    fn default_on(&self) -> DefaultOn {
        RgbModel.default_on()
    }
}

/// The colour's values in its own model (working RGB 0 to 255, CMYK %, K %, Lab L*a*b*), which the
/// framework's rows show and edit.
pub fn model_values(c: &Color) -> ModelValues {
    match c {
        Color::Rgb { .. } => ModelValues::new("rgb", &working_rgb(c).map(|v| (v * 255.0).clamp(0.0, 255.0))),
        Color::Cmyk { .. } => ModelValues::new("cmyk", &c.to_cmyk().map(|v| v * 100.0)),
        Color::Gray { k } => ModelValues::new("gray", &[k * 100.0]),
        Color::Lab { .. } => {
            let l = c.to_lab();
            ModelValues::new("lab", &[l.l, l.a, l.b])
        }
    }
}

/// `c`, or its reproduction in the active CMYK space when it is out of that gamut.
pub fn active_printable(c: Srgba) -> Srgba {
    let cms = cms::active();
    // The panel tests display sRGB: the same color in the working RGB space.
    let color = crate::screen_color::sampled(&cms, [c.r, c.g, c.b]);
    if !cms.out_of_gamut(&color) {
        return c;
    }
    let [r, g, b] = cms.convert(&color, cms::Model::Cmyk, cms.settings().intent).to_rgb();
    Srgba::new(r, g, b, c.a)
}

/// The most colors [`PRINTABLE`] holds before it starts over, about 2 MB: more than a document's swatches, which the
/// Swatch Strip asks for on every frame.
const PRINTABLE_MAX: usize = 1 << 16;

/// A color [`PRINTABLE`] is asked for: whether it is Lab, and the bits of its components.
type PrintableKey = (bool, [u32; 3]);

thread_local! {
    /// The colors [`printable_color`] mapped under the color settings of the key ([`super::color_key`]): the gamut test
    /// separates a color, and the panels ask for the same swatches on every frame.
    static PRINTABLE: RefCell<(u64, HashMap<PrintableKey, Color>)> = RefCell::default();
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// How many swatch gamut mappings ran on this thread.
    pub static GAMUT_MAPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`indicator_color`] for a painter without the app: `cmyk` is whether the document it shows the colour for is in CMYK
/// colour mode.
pub fn printable_color(cmyk: bool, c: Color) -> Color {
    let key = match c {
        Color::Rgb { r, g, b } if cmyk => (false, [r, g, b].map(f32::to_bits)),
        Color::Lab { l, a, b } if cmyk => (true, [l, a, b].map(f32::to_bits)),
        _ => return c,
    };
    let settings = super::color_key();
    PRINTABLE.with_borrow_mut(|(of, mapped)| {
        if *of != settings || mapped.len() >= PRINTABLE_MAX {
            *of = settings;
            mapped.clear();
        }
        *mapped.entry(key).or_insert_with(|| map_to_gamut(c))
    })
}

/// The printable preview of a stored color in the supplied profiles.
pub fn printable_native_display(profiles: &cms::Cms, color: &Color, shown: Srgba) -> Srgba {
    #[cfg(any(test, feature = "testing"))]
    GAMUT_MAPS.set(GAMUT_MAPS.get() + 1);
    if !matches!(color, Color::Rgb { .. } | Color::Lab { .. }) || !profiles.out_of_gamut(color) {
        return shown;
    }
    let ink = profiles.convert(color, cms::Model::Cmyk, profiles.settings().intent);
    let [r, g, b] = profiles.display_rgb(&ink);
    Srgba::new(r, g, b, shown.a)
}

/// The nearest reproduction of `c` in the active CMYK space as a display color, or `c` itself when it is in gamut.
fn map_to_gamut(c: Color) -> Color {
    let display = srgba(&c);
    let mapped = printable_native_display(&cms::active(), &c, display);
    if mapped == display {
        return c;
    }
    // Keep this as Lab so `to_rgb` shows the mapped sRGB directly: converting it into a working RGB
    // profile narrower than sRGB would clamp it before it reaches the indicator.
    let lab = cms::lab::srgb_to_lab([mapped.r, mapped.g, mapped.b]);
    Color::lab(lab.l, lab.a, lab.b)
}

/// [`indicator_gradient`]'s CMYK reproduction for a painter without the app, with `cmyk` as [`printable_color`] takes it.
pub fn printable_gradient(cmyk: bool, gradient: &GradientPaint) -> GradientPaint {
    let mut gradient = gradient.clone();
    for stop in &mut gradient.gradient.stops {
        stop.color = printable_color(cmyk, stop.color);
    }
    if let Some(freeform) = &mut gradient.freeform {
        for point in &mut freeform.points {
            point.color = printable_color(cmyk, point.color);
        }
    }
    gradient
}

/// [`indicator_paint`]'s CMYK reproduction for a painter without the app, with `cmyk` as [`printable_color`] takes it.
pub fn printable_paint(cmyk: bool, paint: &Paint) -> Paint {
    match paint {
        Paint::Solid { color, .. } => Paint::solid(printable_color(cmyk, *color)),
        Paint::Gradient(gradient) => Paint::Gradient(Box::new(printable_gradient(cmyk, gradient))),
        _ => paint.clone(),
    }
}

/// The global or spot swatch a colour is a tint of (Tint mode).
pub struct Tint {
    /// The swatch's name.
    pub swatch: String,
    /// Whether the swatch is a spot color.
    pub spot: bool,
    /// 0..1.
    pub tint: f32,
    /// The swatch's colour (100 %).
    pub base: Color,
}

impl Tint {
    /// The tint `link` (a swatch name) and `tint` show: `None` unless the swatch is a global colour.
    pub fn of(app: &VectorcraftApp, link: Option<&str>, tint: f32) -> Option<Self> {
        let name = link?;
        let d = &app.session().active()?.doc;
        let spot = d.swatch(name)?.spot;
        Some(Self { swatch: name.to_string(), spot, tint, base: d.global_color(name)? })
    }
}

/// What the panel is editing: the active proxy's solid colour or a selected gradient stop (with
/// the global swatch it is a tint of), or a selected freeform point.
pub enum Target {
    /// The active proxy's solid color.
    Paint(Option<Color>, Option<Tint>),
    /// The selected gradient stop.
    Stop {
        /// The gradient.
        paint: Paint,
        /// The stop's place in it.
        index: usize,
        /// The stop's color.
        color: Color,
        /// The swatch the color is a tint of.
        tint: Option<Tint>,
    },
    /// The selected freeform gradient point.
    Point {
        /// The point's place in the gradient.
        index: usize,
        /// The point's color.
        color: Color,
    },
}

impl Target {
    /// The color the sliders show.
    pub fn color(&self) -> Option<Color> {
        match self {
            Target::Paint(c, _) => *c,
            Target::Stop { color, .. } | Target::Point { color, .. } => Some(*color),
        }
    }
    /// The swatch the color is a tint of.
    pub fn tint(&self) -> Option<&Tint> {
        match self {
            Target::Paint(_, t) | Target::Stop { tint: t, .. } => t.as_ref(),
            Target::Point { .. } => None,
        }
    }
    /// The swatch the color is a tint of, and the tint.
    pub fn link(&self) -> Option<(String, f32)> {
        self.tint().map(|t| (t.swatch.clone(), t.tint))
    }
}

impl Target {
    /// Stop `index` of gradient `paint`, with the global swatch it is a tint of.
    pub fn stop(app: &VectorcraftApp, paint: Paint, index: usize) -> Self {
        let (color, tint) = match &paint {
            Paint::Gradient(g) => g.gradient.stops.get(index).map_or((Color::BLACK, None), |s| (s.color, Tint::of(app, s.swatch.as_deref(), s.tint))),
            _ => (Color::BLACK, None),
        };
        Target::Stop { paint, index, color, tint }
    }
}
