//! Gradients between two spot inks: the stops that show the inks printed over each other.

use std::collections::HashMap;

use super::{Gradient, GradientKind, GradientStop, MidpointCurve, PERCEPTUAL_DEPTH, PERCEPTUAL_TOLERANCE, curve_mixes, curve_stops};
use crate::Color;
use crate::cms::Lab;
use crate::cms::lab::{lab_to_roots, roots_to_lab};

/// Most times each half of a segment between two spot inks (either side of its midpoint) is halved
/// to keep within [`PERCEPTUAL_TOLERANCE`]: at most 63 stops are added between two stops, or twice
/// that between stops so close that [`curve_stops`] adds the offsets on both sides of each. The
/// curve of a Smooth midpoint is steep next to one of the stops when the midpoint is near it: it is
/// halved up to [`PERCEPTUAL_DEPTH`] times there.
const SPOT_MIX_DEPTH: u32 = 6;

/// What two spot inks and their process plates overlap in ([`Gradient::with_spot_mixes`]).
#[derive(Clone, Copy)]
pub enum SpotMix<'a> {
    /// In CMYK when both stops are CMYK or gray, in Lab ([`lab_to_roots`]) when both inks and their
    /// stops are Lab and the gradient prints no spot ink of another model and no process plates with
    /// its spot inks, otherwise in display RGB.
    Color,
    /// In CMYK, using the ink amounts (0..1) for each color. The separation function returns
    /// existing CMYK amounts unchanged. When stops are added to a gradient with RGB or Lab stops,
    /// every stop in the result is CMYK and unlinked.
    Inks(&'a dyn Fn(&Color) -> [f32; 4]),
    /// In display RGB, using the proof color of the interpolated CMYK plate amounts. A stop
    /// without plates contributes zero process ink and uses the proof's paper color.
    Proof(&'a dyn Fn([f32; 4]) -> [f32; 3]),
}

/// What the spot ink alone lets through at the stop's tint. Where the process plates block all
/// light, the fallback uses the ink tinted in display RGB for proof mixes and in its own model otherwise.
fn spot_layer(color: [f32; 4], plates: [f32; 4], ink: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|i| if plates[i] > 0.0 { color[i] / plates[i] } else { ink[i] })
}

/// The CMYK amounts of a CMYK or gray color; `None` for the other models.
fn process(c: &Color) -> Option<[f32; 4]> {
    match *c {
        Color::Cmyk { c, m, y, k } => Some([c, m, y, k]),
        Color::Gray { k } => Some([0.0, 0.0, 0.0, k]),
        Color::Rgb { .. } | Color::Lab { .. } => None,
    }
}

/// The share of light a display color lets through in red, green and blue.
fn light([r, g, b]: [f32; 3]) -> [f32; 4] {
    [r, g, b, 1.0]
}

/// What `amounts` of cyan, magenta, yellow and black leave of paper.
fn left(amounts: [f32; 4]) -> [f32; 4] {
    amounts.map(|v| 1.0 - v)
}

/// Are neighboring stops `a` and `b` linked to different swatches, with room between them?
fn two_links(a: &GradientStop, b: &GradientStop) -> bool {
    a.offset < b.offset && a.swatch.is_some() && b.swatch.is_some() && a.swatch != b.swatch
}

/// The color of the spot ink that stop `s` is linked to, in full; `None` for a stop without one.
/// `inks` keeps what `spot_ink` gave for each name, as looking one up can search all the document's
/// swatches, and stops share names.
fn stop_ink<'g>(s: &'g GradientStop, inks: &mut HashMap<&'g str, Option<Color>>, spot_ink: &impl Fn(&str) -> Option<Color>) -> Option<Color> {
    let name = s.swatch.as_deref()?;
    *inks.entry(name).or_insert_with(|| spot_ink(name))
}

/// Does an ink amount print? One that is not a finite number prints no ink.
fn prints(amount: f32) -> bool {
    amount.is_finite() && amount > 0.0
}

/// Does stop `s` have process plates that print?
pub(crate) fn prints_plates(s: &GradientStop) -> bool {
    s.plates.is_some_and(|p| p.into_iter().any(prints))
}

/// Does stop `s`, linked to the spot ink `ink`, print process plates or an ink that isn't defined in
/// Lab? The inks of a gradient share one DeviceN space, which mixes them in Lab only when every one of
/// them is a spot ink defined in Lab.
fn prints_other_than_lab(s: &GradientStop, ink: Option<Color>) -> bool {
    ink.is_some_and(|c| prints_plates(s) || (prints(s.tint) && !matches!(c, Color::Lab { .. })))
}

/// Are neighboring stops `a` and `b` linked to one swatch, with room between them?
fn one_link(a: &GradientStop, b: &GradientStop) -> bool {
    a.offset < b.offset && a.swatch.is_some() && a.swatch == b.swatch
}

/// The stops between `a` and `b`, two tints of the spot ink `ink`, that show its tints as a DeviceN
/// space with a Lab alternate prints them, on a straight line in Lab, with the midpoint on `curve`.
/// Empty when the ink or a stop isn't in Lab, a stop prints process plates, or display RGB shows the
/// same line.
fn between_tints(a: &GradientStop, b: &GradientStop, ink: Color, curve: MidpointCurve) -> Vec<GradientStop> {
    let (Color::Lab { .. }, Color::Lab { l, a: green_red, b: blue_yellow }, Color::Lab { l: to_l, a: to_green_red, b: to_blue_yellow }) =
        (ink, a.color, b.color)
    else {
        return Vec::new();
    };
    if prints_plates(a) || prints_plates(b) {
        return Vec::new();
    }
    mix_stops(a, b, curve, |v| Color::Lab {
        l: l + (to_l - l) * v,
        a: green_red + (to_green_red - green_red) * v,
        b: blue_yellow + (to_blue_yellow - blue_yellow) * v,
    })
}

/// The stops between `a` and `b` that show the mix `color`, given for each mix position (0..1), with
/// the midpoint on `curve`. Empty when the mix is a straight line or no offset lies between the two.
fn mix_stops(a: &GradientStop, b: &GradientStop, curve: MidpointCurve, color: impl Fn(f32) -> Color) -> Vec<GradientStop> {
    mix_stops_within(a, b, curve, if curve.is_straight() { SPOT_MIX_DEPTH } else { PERCEPTUAL_DEPTH }, color)
}

/// [`mix_stops`], each half of the mix halved at most `most` times.
pub(super) fn mix_stops_within(
    a: &GradientStop,
    b: &GradientStop,
    curve: MidpointCurve,
    most: u32,
    color: impl Fn(f32) -> Color,
) -> Vec<GradientStop> {
    // The mix is followed as it shows, in CMYK in its inks, which ink planes draw, and itself,
    // which the opacity takes.
    let at = |w: f32| {
        let v = curve.shape(a, w);
        let c = color(v);
        let ([r, g, b], [cyan, magenta, yellow, black]) = (c.to_rgb(), process(&c).unwrap_or_default());
        [r, g, b, cyan, magenta, yellow, black, v]
    };
    let mixes = curve_mixes(&at, most);
    if let [half] = mixes[..] {
        let (start, middle, end) = (at(0.0), at(half), at(1.0));
        if (0..middle.len()).all(|i| ((start[i] + end[i]) / 2.0 - middle[i]).abs() <= PERCEPTUAL_TOLERANCE) {
            return Vec::new();
        }
    }
    curve_stops(a, b, mixes, curve)
        .into_iter()
        .map(|(t, v, _)| GradientStop { opacity: a.opacity + (b.opacity - a.opacity) * v, ..GradientStop::new(t, color(v)) })
        .collect()
}

/// The stops between `a` and `b`, two stops with the spot inks of these colors in full, that show
/// the inks' tints overlapping (see [`Gradient::with_spot_mixes`]), with the midpoint on `curve`.
/// `lab_inks` tells whether every spot ink the gradient prints is defined in Lab and none of their
/// stops prints process plates. Empty when the mix is a straight line or no offset lies between the
/// two stops.
fn between_inks(
    (a, ink_a): (&GradientStop, Color),
    (b, ink_b): (&GradientStop, Color),
    curve: MidpointCurve,
    mix: SpotMix,
    lab_inks: bool,
) -> Vec<GradientStop> {
    let in_cmyk = match mix {
        SpotMix::Color => process(&a.color).is_some() && process(&b.color).is_some(),
        SpotMix::Inks(_) => true,
        SpotMix::Proof(_) => false,
    };
    let has_plates = a.plates.is_some() || b.plates.is_some();
    let in_lab = lab_inks
        && matches!(mix, SpotMix::Color)
        && !prints_plates(a)
        && !prints_plates(b)
        && [&a.color, &b.color, &ink_a, &ink_b].into_iter().all(|c| matches!(c, Color::Lab { .. }));
    let plate_light = |amounts: [f32; 4]| {
        let [c, m, y, k] = amounts;
        match mix {
            _ if in_lab => [1.0; 4],
            SpotMix::Proof(shown) => light(shown(amounts)),
            _ if in_cmyk => left(amounts),
            _ if has_plates => light(Color::cmyk(c, m, y, k).to_rgb()),
            _ => [1.0; 4],
        }
    };
    let color_light = |c: &Color| {
        if let (true, Color::Lab { l, a, b }) = (in_lab, *c) {
            light(lab_to_roots(Lab::new(l, a, b)))
        } else if in_cmyk {
            left(match mix {
                SpotMix::Inks(inks) => inks(c),
                _ => process(c).unwrap_or_else(|| c.to_cmyk()),
            })
        } else {
            light(c.to_rgb())
        }
    };
    let tinted_light = |ink: Color, tint: f32| match mix {
        SpotMix::Proof(_) => light(ink.to_rgb().map(|s| 1.0 - tint.clamp(0.0, 1.0) * (1.0 - s))),
        _ => color_light(&ink.tinted(tint)),
    };
    let (plates_a, plates_b) = (a.plates.unwrap_or_default(), b.plates.unwrap_or_default());
    let from = spot_layer(color_light(&a.color), plate_light(plates_a), tinted_light(ink_a, a.tint));
    let to = spot_layer(color_light(&b.color), plate_light(plates_b), tinted_light(ink_b, b.tint));
    let color = |v: f32| {
        let plates = plate_light(std::array::from_fn(|i| plates_a[i] + (plates_b[i] - plates_a[i]) * v));
        let through: [f32; 4] = std::array::from_fn(|i| {
            let out = 1.0 - (1.0 - from[i]) * (1.0 - v);
            let into = 1.0 - (1.0 - to[i]) * v;
            plates[i] * out * into
        });
        if in_lab {
            let [x, y, z, _] = through;
            let Lab { l, a, b } = roots_to_lab([x, y, z]);
            return Color::Lab { l, a, b };
        }
        let [r, g, b, w] = through.map(|v| v.clamp(0.0, 1.0));
        if in_cmyk { Color::cmyk(1.0 - r, 1.0 - g, 1.0 - b, 1.0 - w) } else { Color::from_display_rgb([r, g, b]) }
    };
    mix_stops(a, b, curve, color)
}

/// Is `c` the color of the paper, in which no ink prints?
fn is_paper(c: &Color) -> bool {
    match process(c) {
        Some(amounts) => amounts.iter().all(|v| *v <= 0.0),
        None => c.to_rgb().iter().all(|v| *v >= 0.9999),
    }
}

/// Is one of the neighboring stops `a` and `b` in tints of an ink with a [`GradientStop::tint_source`],
/// and the other one too or paper white, with room between them and no process plates? Two stops in
/// one tint of one ink mix nothing: the color between them stays the same.
fn mixes_from_sources(a: &GradientStop, b: &GradientStop) -> bool {
    let fits = |s: &GradientStop| s.plates.is_none() && (is_paper(&s.color) || prints_source(s));
    let same = a.swatch == b.swatch && a.tint == b.tint && a.color == b.color && a.tint_source() == b.tint_source();
    a.offset < b.offset && !same && fits(a) && fits(b) && (prints_source(a) || prints_source(b))
}

/// Does stop `s` print a tint of an ink with a [`GradientStop::tint_source`]?
pub(super) fn prints_source(s: &GradientStop) -> bool {
    s.tint_source().is_some() && !is_paper(&s.color)
}

/// The stops between `a` and `b` ([`mixes_from_sources`]), whose tints are mixed from their inks'
/// sources in display RGB, two inks printed over each other, and then separated by `inks`. The ends
/// keep the stops' own amounts: what those differ by from the separated source fades out with the
/// square of the way from the stop. Fading it in step with the mix came out farther from the preview
/// images stored in `.ai` files, by a color level or two where the inks differ most.
fn between_sources(a: &GradientStop, b: &GradientStop, curve: MidpointCurve, inks: &dyn Fn(&Color) -> [f32; 4]) -> Vec<GradientStop> {
    let shown = |s: &GradientStop| match s.tint_source() {
        Some(ink) if !is_paper(&s.color) => ink.tinted(s.tint).to_rgb(),
        _ => [1.0; 3],
    };
    let (from, to) = (shown(a), shown(b));
    let one_ink = a.swatch.is_some() && a.swatch == b.swatch;
    let mixed = |v: f32| {
        Color::from_display_rgb(std::array::from_fn(|i| {
            if one_ink {
                return from[i] + (to[i] - from[i]) * v;
            }
            (1.0 - (1.0 - from[i]) * (1.0 - v)) * (1.0 - (1.0 - to[i]) * v)
        }))
    };
    let apart = |s: &GradientStop, v: f32| {
        let (own, separated) = (inks(&s.color), inks(&mixed(v)));
        [0, 1, 2, 3].map(|i| own[i] - separated[i])
    };
    let (at_a, at_b) = (apart(a, 0.0), apart(b, 1.0));
    mix_stops(a, b, curve, |v| {
        let separated = inks(&mixed(v));
        let [c, m, y, k] = [0, 1, 2, 3].map(|i| (separated[i] + at_a[i] * (1.0 - v).powi(2) + at_b[i] * v.powi(2)).clamp(0.0, 1.0));
        Color::cmyk(c, m, y, k)
    })
}

impl GradientStop {
    /// Can [`Gradient::with_spot_mixes`] add stops between this stop and `next`, the one after it: are
    /// they linked to different swatches, or do they mix tints of an ink with a [`Self::tint_source`]?
    pub fn mixes_inks_with(&self, next: &Self) -> bool {
        two_links(self, next) || mixes_from_sources(self, next)
    }
}

impl Gradient {
    /// Can [`Self::with_spot_mixes`] add stops: is this a Classic gradient other than Freeform, with
    /// neighboring stops that mix inks ([`GradientStop::mixes_inks_with`])?
    pub fn mixes_inks(&self) -> bool {
        self.kind != GradientKind::Freeform && self.method.is_classic() && self.stops.windows(2).any(|w| w[0].mixes_inks_with(&w[1]))
    }

    /// Can the gradient mix two spot inks: is it a Classic gradient other than Freeform, with
    /// neighboring stops linked to different swatches?
    pub fn links_two_inks(&self) -> bool {
        self.kind != GradientKind::Freeform && self.method.is_classic() && self.stops.windows(2).any(|w| two_links(&w[0], &w[1]))
    }

    /// The gradient with stops added between neighboring stops linked to two different spot inks,
    /// which show the first ink at its falling tint printed over by the second at its rising tint,
    /// as a DeviceN shading of the two prints them. `spot_ink` gives the color of the spot ink a
    /// swatch's name is, in full, and `None` for any other swatch; it is called at most once for each name.
    ///
    /// In each channel, the light both let through is the product of what each lets through: for
    /// amounts `a` and `b` of one process ink in the two spot colors,
    /// `1 - (1 - a(1 - v))(1 - bv)` at mix position `v`. `mix` tells whether the channels are
    /// CMYK's, display RGB's or, in a gradient whose spot inks are all Lab, the cube roots of X, Y
    /// and Z, as in the tint functions PDF and EPS export write for a DeviceN space of such inks.
    /// The process plates interpolate in CMYK amounts, with missing plates contributing zero ink.
    /// The two spots overlap on those mixed plates, converted to display RGB when needed. Each spot
    /// layer comes from its stop's color and process plates. Where the inks mix in Lab, two tints of
    /// one ink side by side mix in Lab too, as that DeviceN space prints them.
    ///
    /// The added stops follow the midpoint and the opacity, are unlinked, and keep a straight mix
    /// between them within half a color level, with at most 63 between two stops (126 between
    /// stops within a few thousand float steps of each other) when the midpoint is centered or
    /// Straight; the curve of a Smooth midpoint near one of the stops can need more. With
    /// [`SpotMix::Inks`], the result mixes as ink planes draw it ([`Self::in_inks`]). If the
    /// gradient has RGB or Lab stops, every stop in the result is CMYK and unlinked.
    ///
    /// With [`SpotMix::Inks`], the tints of an ink with a [`GradientStop::tint_source`] are mixed from
    /// that source in display RGB, to paper white, to another tint of the ink and over another such
    /// ink, and then separated. A source counts only while `spot_ink` gives a color for its stop's swatch.
    ///
    /// Returns `None` when nothing is added. Stops are added only to Classic gradients other than
    /// Freeform, where the mix isn't linear between two different spot inks side by side or in the tints
    /// of an ink with a source.
    /// Freeform gradients draw from their color points, including automatic points from the stops.
    pub fn with_spot_mixes(&self, spot_ink: impl Fn(&str) -> Option<Color>, mix: SpotMix) -> Option<Gradient> {
        if !self.mixes_inks() {
            return None;
        }
        let mut inks: HashMap<&str, Option<Color>> = HashMap::new();
        let lab_inks =
            self.stops.iter().zip(self.drawn_stops()).all(|(s, drawn)| !drawn || !prints_other_than_lab(s, stop_ink(s, &mut inks, &spot_ink)));
        let curve = self.painted_midpoints();
        let mut stops = Vec::with_capacity(self.stops.len());
        for (i, a) in self.stops.iter().enumerate() {
            let mut added = Vec::new();
            let next = self.stops.get(i + 1);
            if let SpotMix::Inks(separate) = mix
                && let Some(b) = next.filter(|b| mixes_from_sources(a, b))
                // A swatch that is no longer a spot ink has no tints of its own to mix.
                && [a, b].into_iter().all(|s| !prints_source(s) || stop_ink(s, &mut inks, &spot_ink).is_some())
            {
                added = between_sources(a, b, curve, separate);
            } else if let Some(b) = next
                && let [Some(ink_a), Some(ink_b)] = [a, b].map(|s| stop_ink(s, &mut inks, &spot_ink))
            {
                if two_links(a, b) {
                    added = between_inks((a, ink_a), (b, ink_b), curve, mix, lab_inks);
                } else if lab_inks && matches!(mix, SpotMix::Color) && one_link(a, b) {
                    added = between_tints(a, b, ink_a, curve);
                }
            }
            let mut a = a.clone();
            if !added.is_empty() {
                // The added stops are placed through the midpoint.
                a.midpoint = 0.5;
            }
            stops.push(a);
            stops.extend(added);
        }
        if stops.len() == self.stops.len() {
            return None;
        }
        let mixed = Gradient { stops, midpoints: curve, ..self.clone() };
        Some(match mix {
            SpotMix::Inks(inks) => mixed.in_inks(inks).unwrap_or(mixed),
            SpotMix::Color | SpotMix::Proof(_) => mixed,
        })
    }
}
