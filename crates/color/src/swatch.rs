//! Swatches and the default swatch set (our own palette, not Adobe's).

use serde::{Deserialize, Serialize};

use crate::cms::Model;
use crate::gradient::TintSource;
use crate::{Color, Gradient, GradientKind, GradientStop, Paint};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    pub name: String,
    pub paint: Paint,
    /// Global swatches update every object that uses them.
    #[serde(default)]
    pub global: bool,
    /// Spot colour (prints on its own plate).
    #[serde(default)]
    pub spot: bool,
}

/// What colors linked to a global or spot swatch show: the swatch's color at 100%, and its tints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkColor {
    /// The color at 100%.
    pub color: Color,
    /// The RGB color that the tints below 100% are mixed from ([`TintSource::ink`]); `None` when they
    /// are tints of `color`.
    pub tints: Option<Color>,
}

impl InkColor {
    /// The color at `tint` (0..1).
    pub fn tinted(&self, tint: f32) -> Color {
        self.tints.filter(|_| tint < 1.0).unwrap_or(self.color).tinted(tint)
    }
    /// The [`TintSource`] of a gradient stop at `tint`, if the ink has one.
    pub fn source(&self, tint: f32) -> Option<TintSource> {
        self.tints.map(|ink| TintSource { shown: self.tinted(tint), ink })
    }
    /// The [`TintSource`] of `stop`, a gradient stop linked to the ink: [`Self::source`] at its tint, or
    /// the one the stop has while that is the ink's own color, as when a file gives an ink only in tints
    /// of an RGB color. `None` when the stop has another color than the ink at its tint.
    pub fn stop_source(&self, stop: &GradientStop) -> Option<TintSource> {
        self.source(stop.tint).or(stop.tints.filter(|t| t.ink == self.color)).filter(|t| t.shown == stop.color)
    }
}

/// An ink whose tints are mixed from its own color.
impl From<Color> for InkColor {
    fn from(color: Color) -> Self {
        Self { color, tints: None }
    }
}

/// The name of the built-in Registration swatch ([`registration`]).
pub const REGISTRATION: &str = "[Registration]";

/// The built-in Registration swatch: a global colour of 100% of every ink that prints on every
/// plate, process and spot (printer's marks). Every document has it; it can't be edited or deleted.
pub fn registration() -> &'static Swatch {
    static S: std::sync::OnceLock<Swatch> = std::sync::OnceLock::new();
    S.get_or_init(|| Swatch { name: REGISTRATION.into(), paint: Paint::solid(Color::cmyk(1.0, 1.0, 1.0, 1.0)), global: true, spot: false })
}

impl Swatch {
    /// A tint swatch's base swatch and tint: its colour links to another (global) swatch.
    pub fn tint_of(&self) -> Option<(&str, f32)> {
        match &self.paint {
            Paint::Solid { swatch: Some(base), tint, .. } => Some((base, *tint)),
            _ => None,
        }
    }
    /// None and Registration: built in, they can't be edited, moved or deleted.
    pub fn is_reserved(&self) -> bool {
        self.paint.is_none() || self.name == REGISTRATION
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SwatchGroup {
    pub name: String,
    pub swatches: Vec<Swatch>,
}

fn solid(name: &str, hex: &str) -> Swatch {
    Swatch { name: name.into(), paint: Paint::solid(Color::from_hex(hex).unwrap_or(Color::BLACK)), global: false, spot: false }
}

/// The default swatches of a document in colour `model`: [`base_swatches`] with their RGB colours
/// (gradient stops too) as whole-percent CMYK in a CMYK document. Greys stay Gray.
pub fn default_swatches(model: Model) -> (Vec<Swatch>, Vec<SwatchGroup>) {
    let (mut s, mut g) = base_swatches();
    if model == Model::Cmyk {
        let cmyk = |c: &mut Color| {
            if let Color::Rgb { .. } = c {
                let pct = |v: f32| (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
                let [cc, m, y, k] = c.to_cmyk();
                *c = Color::cmyk(pct(cc), pct(m), pct(y), pct(k));
            }
        };
        for w in s.iter_mut().chain(g.iter_mut().flat_map(|g| g.swatches.iter_mut())) {
            match &mut w.paint {
                Paint::Solid { color, .. } => cmyk(color),
                Paint::Gradient(gp) => gp.gradient.stops.iter_mut().for_each(|st| cmyk(&mut st.color)),
                _ => {}
            }
        }
    }
    (s, g)
}

/// The default document swatches: None, Registration-like black, white, black, a spectrum, greys,
/// gradients. (The composition is ours; the reference app's layout grammar — None first, then
/// specials — is kept.)
fn base_swatches() -> (Vec<Swatch>, Vec<SwatchGroup>) {
    let mut s =
        vec![Swatch { name: "[None]".into(), paint: Paint::None, global: false, spot: false }, solid("White", "#ffffff"), solid("Black", "#000000")];
    let spectrum = [
        ("Red", "#ed1c24"),
        ("Orange Red", "#f15a24"),
        ("Orange", "#f7931e"),
        ("Amber", "#fbb03b"),
        ("Yellow", "#fcee21"),
        ("Yellow Green", "#d9e021"),
        ("Lime", "#8cc63f"),
        ("Green", "#39b54a"),
        ("Emerald", "#009245"),
        ("Teal", "#006837"),
        ("Aqua", "#22b573"),
        ("Cyan Green", "#00a99d"),
        ("Cyan", "#29abe2"),
        ("Azure", "#0071bc"),
        ("Blue", "#2e3192"),
        ("Indigo", "#1b1464"),
        ("Violet", "#662d91"),
        ("Purple", "#93278f"),
        ("Magenta", "#9e005d"),
        ("Rose", "#d4145a"),
        ("Pink", "#ed1e79"),
        ("Brown", "#c7b299"),
        ("Tan", "#998675"),
        ("Coffee", "#736357"),
        ("Chocolate", "#534741"),
        ("Sand", "#c69c6d"),
        ("Copper", "#a67c52"),
        ("Rust", "#8c6239"),
        ("Walnut", "#754c24"),
        ("Espresso", "#603813"),
    ];
    s.extend(spectrum.iter().map(|(n, h)| solid(n, h)));
    let grays: Vec<Swatch> = (1..=9)
        .rev()
        .map(|i| {
            let k = i as f32 / 10.0;
            let c = Color::gray(k);
            Swatch { name: format!("K={}", (k * 100.0) as u32), paint: Paint::solid(c), global: false, spot: false }
        })
        .collect();
    let grad = |name: &str, a: &str, b: &str, kind: GradientKind| Swatch {
        name: name.into(),
        paint: Paint::Gradient(Box::new(crate::GradientPaint::new(Gradient::new(
            kind,
            vec![
                GradientStop::new(0.0, Color::from_hex(a).unwrap_or(Color::WHITE)),
                GradientStop::new(1.0, Color::from_hex(b).unwrap_or(Color::BLACK)),
            ],
        )))),
        global: false,
        spot: false,
    };
    s.push(grad("White, Black", "#ffffff", "#000000", GradientKind::Linear));
    s.push(grad("Radial White, Black", "#ffffff", "#000000", GradientKind::Radial));
    s.push(grad("Sunset", "#fbb03b", "#d4145a", GradientKind::Linear));
    s.push(grad("Ocean", "#29abe2", "#2e3192", GradientKind::Linear));
    let groups = vec![
        SwatchGroup { name: "Grays".into(), swatches: grays },
        SwatchGroup {
            name: "Brights".into(),
            swatches: vec![
                solid("Bright Red", "#ff1d25"),
                solid("Bright Yellow", "#ffe600"),
                solid("Bright Green", "#00e676"),
                solid("Bright Blue", "#2979ff"),
                solid("Bright Violet", "#d500f9"),
            ],
        },
    ];
    (s, groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stop takes the source of its ink's tints, or keeps its own where the ink is that very color.
    #[test]
    fn a_stop_has_the_tint_source_of_its_ink() {
        let (cmyk, rgb) = (Color::cmyk(0.2, 0.9, 0.4, 0.1), Color::rgb(0.9, 0.1, 0.5));
        let half = rgb.tinted(0.5);
        let mut stop = GradientStop::new(0.0, half);
        stop.set_color(half, Some(("Ink".into(), 0.5)));
        let source = Some(TintSource { shown: half, ink: rgb });
        assert_eq!(InkColor { color: cmyk, tints: Some(rgb) }.stop_source(&stop), source);
        assert_eq!(InkColor::from(rgb).stop_source(&stop), None);
        stop.tints = source;
        assert_eq!(InkColor::from(rgb).stop_source(&stop), source, "the ink's own color");
        assert_eq!(InkColor::from(cmyk).stop_source(&stop), None, "another ink");
        stop.color = Color::WHITE;
        assert_eq!(InkColor { color: cmyk, tints: Some(rgb) }.stop_source(&stop), None, "another color");
    }

    #[test]
    fn defaults_start_with_none() {
        let (s, g) = default_swatches(Model::Rgb);
        assert!(s[0].paint.is_none());
        assert!(s.len() > 30);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].swatches.len(), 9);
    }

    #[test]
    fn cmyk_defaults_are_cmyk_with_the_same_names() {
        let (rgb, _) = default_swatches(Model::Rgb);
        let (s, g) = default_swatches(Model::Cmyk);
        assert_eq!(s.iter().map(|w| &w.name).collect::<Vec<_>>(), rgb.iter().map(|w| &w.name).collect::<Vec<_>>());
        let colors = s.iter().chain(g.iter().flat_map(|g| &g.swatches)).flat_map(|w| match &w.paint {
            Paint::Solid { color, .. } => vec![*color],
            Paint::Gradient(gp) => gp.gradient.stops.iter().map(|st| st.color).collect(),
            _ => vec![],
        });
        assert!(colors.clone().all(|c| !matches!(c, Color::Rgb { .. })));
        assert!(colors.clone().any(|c| matches!(c, Color::Gray { .. })), "greys stay Gray");
        let white = s.iter().find(|w| w.name == "White").and_then(|w| w.paint.color());
        assert_eq!(white, Some(Color::cmyk(0.0, 0.0, 0.0, 0.0)));
        let black = s.iter().find(|w| w.name == "Black").and_then(|w| w.paint.color());
        assert_eq!(black, Some(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    }

    #[test]
    fn default_swatches_parse() {
        // `solid` and `grad` fall back to black or white on a bad hex literal. A fallback gives a
        // solid the color of Black or White, and a gradient a stop that differs from the swatch
        // its hex literal names.
        let (s, g) = default_swatches(Model::Rgb);
        let solids: Vec<Color> = s.iter().chain(g.iter().flat_map(|g| &g.swatches)).filter_map(|w| w.paint.color()).collect();
        assert!(solids.len() > 40, "{}", solids.len());
        let repeated: Vec<&Color> = solids.iter().enumerate().filter(|(i, c)| solids[..*i].contains(c)).map(|(_, c)| c).collect();
        assert_eq!(repeated, Vec::<&Color>::new(), "colors of more than one default swatch");
        let color = |name: &str| s.iter().find(|w| w.name == name).and_then(|w| w.paint.color());
        let stops = |name: &str| match s.iter().find(|w| w.name == name).map(|w| &w.paint) {
            Some(Paint::Gradient(gp)) => gp.gradient.stops.iter().map(|st| Some(st.color)).collect::<Vec<_>>(),
            other => panic!("{name}: {other:?}"),
        };
        assert_eq!(stops("Sunset"), [color("Amber"), color("Rose")]);
        assert_eq!(stops("Ocean"), [color("Cyan"), color("Blue")]);
    }
}
