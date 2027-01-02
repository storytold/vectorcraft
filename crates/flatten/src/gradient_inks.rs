//! The swatches of a gradient that Object › Expand and Outline Stroke turn into plain art.
//!
//! A solid paint and a mesh point link to one swatch, and a gradient mixes several. Where two spot
//! inks mix, each goes in a layer of its own, and the upper layers multiply over the lowest one: the
//! canvas shows and the plates print the inks over each other, as they do for the gradient.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_color::cms::{Cms, Intent, Model};
use vectorcraft_color::gradient::{GradientMethod, MidpointCurve};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::inks::{ink_amount, shown_gradient, spot_color, stop_inks};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::{ColorMode, Document, Knockout, Node, NodeId, OpacityMask};
use vectorcraft_engine_art::doc_cms;

/// The warning for a gradient whose spot colors its expanded art can't keep ([`InkNotes::lost`]).
pub const SPOTS_TO_PROCESS: &str = "Spot colors became process colors in gradients that can't keep them when expanded, such as freeform gradients and gradients mixed around the hue wheel";
/// The warning for art that shows other colors than its gradient ([`InkNotes::shifted`]).
pub const MIXES_SHIFTED: &str =
    "Some gradients were expanded with each spot color kept on its plate, and the colors in between look a little different";

/// An amount of ink that prints nothing.
const NO_INK: f32 = 1e-4;

/// How many stops times spot inks a gradient may have to keep its inks: each stop holds an amount of every ink.
const MAX_STOP_INKS: usize = 1 << 16;

/// What the layers of a gradient ([`ink_layers`]) become.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InkParts {
    /// Fills, which can hold a spot ink with process inks ([`flat_paint`]).
    Steps,
    /// Mesh layers that can carry both spot and process inks at a stop.
    /// If a mesh point needs both, the caller rejects the layer and retries with [`Self::Apart`].
    Mesh,
    /// Meshes, with the process colors in a layer without spot inks.
    Apart,
}

/// A gradient in layers from the bottom up, each printing one spot ink at most at any place.
/// Their midpoints are all centered, and [`Gradient::stop_at`] gives the links of the colors between
/// their stops.
pub struct InkLayers {
    /// The gradients from the bottom up, in the order that [`stacked`] takes them.
    pub layers: Vec<Gradient>,
    /// With several layers, or a mesh, which are opaque then: the gradient's opacity as the grays of an
    /// opacity mask, unless it is opaque.
    pub opacity: Option<Gradient>,
    /// Whether some colors look different than in the gradient: process colors with a spot ink in the
    /// layer above, the tints of a Perceptual gradient and of an ink that fades on screen in other
    /// colors, such as one defined in Lab, and two inks that mix on screen in other colors than printed
    /// over each other.
    pub shifted: bool,
}

/// A place along a gradient: what prints there.
#[derive(Clone)]
struct Mix {
    offset: f32,
    opacity: f32,
    /// The color shown.
    color: Color,
    /// How much of each spot ink.
    spots: Vec<f32>,
    /// The process inks beside them, and their color.
    process: [f32; 4],
    process_color: Color,
    /// Whether a stop gives the process inks apart from its color ([`GradientStop::plates`]).
    plated: bool,
    /// Whether [`Self::link`] is to a spot swatch named like a process ink, which prints its tint on that plate,
    /// whatever its color.
    on_plate: bool,
    /// A swatch without a plate of its own and its tint.
    link: Option<(String, f32)>,
}

impl Mix {
    fn prints_process(&self) -> bool {
        self.process.iter().any(|v| *v > NO_INK)
    }

    /// The process inks as a color.
    fn process_inks(&self) -> Color {
        let [c, m, y, k] = self.process;
        Color::cmyk(c, m, y, k)
    }

    fn is_paper(&self) -> bool {
        !self.prints_process() && self.spots.iter().all(|v| *v <= NO_INK)
    }

    /// The swatch of [`Self::link`] that the colors on the way to `next` are tints of.
    fn shared_link(&self, next: &Mix) -> Option<String> {
        let name = |m: &Mix| m.link.as_ref().map(|(name, _)| name.clone());
        match (name(self), name(next)) {
            (a, b) if a == b => a,
            (a, None) if next.is_paper() => a,
            (None, b) if self.is_paper() => b,
            _ => None,
        }
    }

    /// Do the colors shown on the way to `next` print other process inks than those there ([`Self::process_inks`])?
    fn plated_toward(&self, next: &Mix) -> bool {
        self.plated || next.plated || ((self.on_plate || next.on_plate) && self.shared_link(next).is_none())
    }

    /// The mix at `v` (0..1) of the way to `next`.
    fn toward(&self, next: &Mix, offset: f32, v: f32) -> Mix {
        let lerp = |a: f32, b: f32| a + (b - a) * v;
        let tint = |m: &Mix| m.link.as_ref().map_or(0.0, |(_, tint)| *tint);
        let link = self.shared_link(next);
        Mix {
            offset,
            opacity: lerp(self.opacity, next.opacity),
            color: mixed(&self.color, &next.color, v),
            spots: self.spots.iter().zip(&next.spots).map(|(a, b)| lerp(*a, *b)).collect(),
            process: std::array::from_fn(|i| lerp(self.process[i], next.process[i])),
            process_color: mixed(&self.process_color, &next.process_color, v),
            plated: self.plated_toward(next),
            on_plate: link.is_some() && (self.on_plate || next.on_plate),
            link: link.map(|name| (name, lerp(tint(self), tint(next)))),
        }
    }
}

fn is_white(c: &Color) -> bool {
    *c == c.tinted(0.0)
}

/// Colors `a` and `b` mixed at `v` in the model they share, white in the model of the other one.
fn mixed(a: &Color, b: &Color, v: f32) -> Color {
    let (a, b) = match (is_white(a), is_white(b)) {
        (true, false) => (b.tinted(0.0), *b),
        (false, true) => (*a, a.tinted(0.0)),
        _ => (*a, *b),
    };
    if a == b { a } else { a.lerp_keep_model(&b, v) }
}

/// The names of the spot inks with plates of their own in the stops of `g`.
fn spot_names(d: &Document, g: &Gradient) -> Vec<String> {
    let (mut names, mut seen) = (vec![], HashSet::new());
    for name in g.stops.iter().filter_map(|s| s.swatch.as_ref()) {
        if seen.insert(name) && spot_color(d, name).is_some() {
            names.push(name.clone());
        }
    }
    names
}

/// Does swatch `name` print on a plate of its own, or on every plate? A color that loses its link to it
/// prints on other plates. A spot swatch named like a process ink prints on that plate.
pub(crate) fn has_plate(d: &Document, name: &str) -> bool {
    name == REGISTRATION || d.swatch(name).is_some_and(|s| s.spot)
}

/// The parameters of a gradient that some art paints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Painted {
    from: f64,
    to: f64,
}

impl Painted {
    /// Every parameter, those before the first stop and past the last one too.
    pub const EVERYWHERE: Self = Self { from: f64::NEG_INFINITY, to: f64::INFINITY };
    /// From the start of the gradient to its end, as along or across a stroke.
    pub const VECTOR: Self = Self { from: 0.0, to: 1.0 };

    /// The parameters `from..to`.
    pub fn new(from: f64, to: f64) -> Self {
        Self { from, to }
    }

    /// Does the art paint a part of `from..to`? One no wider than the rounding of an offset doesn't count.
    fn reaches(self, from: f64, to: f64) -> bool {
        to.min(self.to) - from.max(self.from) > ((self.to - self.from) * 1e-3).min(1e-6)
    }

    /// Does the art show the colors between stops `a` and `b`, at least one of them not transparent?
    fn shows(self, (a, a_opacity): (f32, f32), (b, b_opacity): (f32, f32)) -> bool {
        a < b && (a_opacity > 0.0 || b_opacity > 0.0) && self.reaches(f64::from(a), f64::from(b))
    }
}

/// Which stops of `g` color a part of `painted` that draws. The stops of a freeform gradient and stops out
/// of order count wherever they draw ([`Gradient::drawn_stops`]).
fn stops_shown(g: &Gradient, painted: Painted) -> Vec<bool> {
    if g.kind == GradientKind::Freeform || !g.stops.windows(2).all(|w| w[0].offset <= w[1].offset) {
        return g.drawn_stops();
    }
    let at = |s: &GradientStop| (s.offset, s.opacity);
    let shown = |i: usize, s: &GradientStop| {
        let before = match i.checked_sub(1).and_then(|i| g.stops.get(i)) {
            Some(before) => painted.shows(at(before), at(s)),
            None => s.opacity > 0.0 && painted.reaches(f64::NEG_INFINITY, f64::from(s.offset)),
        };
        before
            || match g.stops.get(i + 1) {
                Some(after) => painted.shows(at(s), at(after)),
                None => s.opacity > 0.0 && painted.reaches(f64::from(s.offset), f64::INFINITY),
            }
    };
    g.stops.iter().enumerate().map(|(i, s)| shown(i, s)).collect()
}

/// The names of the swatches that [`has_plate`] and that `g` prints in the art that paints `painted` of it.
pub fn printed_links(d: &Document, g: &Gradient, painted: Painted) -> HashSet<String> {
    let shown = g.stops.iter().zip(stops_shown(g, painted)).filter(|(s, shown)| *shown && ink_amount(s.tint) > NO_INK);
    shown.filter_map(|(s, _)| s.swatch.clone()).filter(|name| has_plate(d, name)).collect()
}

/// Do the colors on the way from stop `a` to `b` change where one of them prints a swatch that [`has_plate`]?
fn fades_ink(d: &Document, a: &GradientStop, b: &GradientStop) -> bool {
    let [from, to] = [a, b].map(|s| s.swatch.as_deref().filter(|name| ink_amount(s.tint) > NO_INK && has_plate(d, name)));
    // White stays white in any ink.
    let same = a.color == b.color && a.plates == b.plates && (from == to || is_white(&a.color));
    (from.is_some() || to.is_some()) && !same
}

/// Does `g` mix Registration, which prints on every plate, with another color?
fn mixes_registration(g: &Gradient) -> bool {
    let on_all = |s: &GradientStop| s.swatch.as_deref() == Some(REGISTRATION);
    g.stops.iter().any(on_all) && !g.stops.iter().all(|s| on_all(s) || (s.swatch.is_none() && is_white(&s.color)))
}

/// Can the colors between the stops of `g` be mixes of their inks?
fn mixes_inks(g: &Gradient) -> bool {
    g.kind != GradientKind::Freeform && !g.method.is_hue() && !mixes_registration(g)
}

/// The stops of `g` and those its midpoints and its method add, as mixes of the inks `names`; `None`
/// for a curve of too many stops. The colors are CMYK in a CMYK document that has others in `g`.
fn mixes(d: &Document, g: &Gradient, names: &[String], cms: &Cms, intent: Intent) -> Option<Vec<Mix>> {
    let planes = on_planes(d, g, cms);
    let shown = |c: &Color| if planes.is_some() { cms.convert(c, Model::Cmyk, intent) } else { *c };
    let drawn = planes.as_ref().unwrap_or(g).sampler_keep_model();
    let own = |s: &GradientStop| -> Mix {
        let inks = stop_inks(d, cms, &s.color, s.swatch.as_deref().map(|n| (n, s.tint)), s.plates, intent);
        let color = shown(&s.color);
        let spots: Vec<f32> = names.iter().map(|n| inks.spot.as_ref().filter(|(name, _)| name == n).map_or(0.0, |(_, tint)| *tint)).collect();
        let spot = s.swatch.as_ref().is_some_and(|n| names.contains(n));
        // Without a valid spot link the plates print nothing.
        let plated = inks.spot.is_some() && s.plates.is_some_and(|p| p.iter().any(|v| *v > NO_INK));
        let white = inks.spot.is_none() && is_white(&s.color);
        let [c, m, y, k] = inks.cmyk;
        Mix {
            offset: s.offset,
            opacity: s.opacity,
            color,
            spots,
            process: if white { [0.0; 4] } else { inks.cmyk },
            process_color: if inks.spot.is_some() { Color::cmyk(c, m, y, k) } else { color },
            plated,
            on_plate: !spot && !plated && inks.spot.is_some(),
            // A link to a spot swatch named like a process ink prints none of the plates beside it.
            link: s.swatch.clone().filter(|n| !spot && !plated && d.global_color(n).is_some()).map(|n| (n, ink_amount(s.tint))),
        }
    };
    let stops: Vec<Mix> = g.stops.iter().map(own).collect();
    let mut out = Vec::with_capacity(stops.len());
    if g.method == GradientMethod::Perceptual {
        // Tints of one ink go by their lightness, as PDF export finds them.
        if let [name] = names
            && !stops.iter().any(Mix::prints_process)
            && let Some(ink) = spot_color(d, name)
            && let Some(tints) = g.ink_tints(&ink, &stops.iter().map(|m| m.spots[0]).collect::<Vec<_>>())
        {
            let mix = |(offset, tint, opacity): (f32, f32, f32)| -> Option<Mix> {
                let color = d.tint_paint(name, tint)?.color()?;
                Some(Mix { offset, opacity, color, spots: vec![tint], ..stops.first()?.clone() })
            };
            return tints.into_iter().map(mix).collect();
        }
        for (offset, i, v, opacity) in g.ink_mixes()? {
            let a = stops.get(i)?;
            match stops.get(i + 1).filter(|_| v > 0.0) {
                Some(b) => out.push(Mix { opacity, color: drawn(offset).0, ..a.toward(b, offset, v) }),
                None => out.push(a.clone()),
            }
        }
        return Some(out);
    }
    let curve = g.painted_midpoints();
    for (i, a) in stops.iter().enumerate() {
        out.push(a.clone());
        if let (Some(b), [from, to, ..]) = (stops.get(i + 1), g.stops.get(i..).unwrap_or_default())
            && from.offset < to.offset
        {
            let prints_spots = [a, b].iter().any(|m| m.spots.iter().any(|v| *v > NO_INK));
            out.extend(curve.stops_between(from, to).into_iter().map(|(t, v)| {
                let mix = a.toward(b, t, v);
                if prints_spots { mix } else { Mix { color: drawn(t).0, process_color: drawn(t).0, ..mix } }
            }));
        }
    }
    Some(out)
}

/// The layer of each spot ink, from `first` up, so that no two inks that print between the same two
/// `stops` share one. The inks beside process colors come first when `with_process`.
fn layers_of(stops: &[Mix], inks: usize, first: usize, with_process: bool) -> Vec<usize> {
    let mut beside = vec![vec![false; inks]; inks];
    let mut on_process = vec![false; inks];
    for w in stops.windows(2).filter(|w| w[0].offset < w[1].offset) {
        let printed: Vec<usize> = (0..inks).filter(|&i| w.iter().any(|m| m.spots[i] > NO_INK)).collect();
        for &i in &printed {
            on_process[i] |= with_process && w.iter().any(Mix::prints_process);
            printed.iter().filter(|&&j| j != i).for_each(|&j| beside[i][j] = true);
        }
    }
    let mut layers = vec![usize::MAX; inks];
    let mut order: Vec<usize> = (0..inks).collect();
    order.sort_by_key(|&i| !on_process[i]);
    for i in order {
        layers[i] = (first..).find(|l| (0..inks).all(|j| !beside[i][j] || layers[j] != *l)).unwrap_or(first);
    }
    layers
}

/// Gradient `g` of document `d` in layers that keep its spot inks and the links of its other global
/// swatches. A stop of the lowest layer can print process inks with its spot ink
/// ([`GradientStop::plates`]); with [`InkParts::Apart`], as for a mesh, whose points can't, the process
/// colors have that layer to themselves. `None` when `g` links to no swatch, its colors aren't mixes of inks or
/// it has too many stops and spot inks ([`MAX_STOP_INKS`]).
pub fn ink_layers(d: &Document, g: &Gradient, parts: InkParts) -> Option<InkLayers> {
    ink_layers_in(d, g, parts, Painted::EVERYWHERE)
}

/// [`ink_layers`] for art that paints `painted` of `g`: [`InkLayers::shifted`] tells of the colors there.
pub fn ink_layers_in(d: &Document, g: &Gradient, parts: InkParts, painted: Painted) -> Option<InkLayers> {
    let in_order = g.stops.windows(2).all(|w| w[0].offset <= w[1].offset);
    if !in_order || g.stops.iter().all(|s| s.swatch.is_none()) || !mixes_inks(g) {
        return None;
    }
    let (cms, names) = (doc_cms(d), spot_names(d, g));
    if g.stops.len().saturating_mul(names.len()) > MAX_STOP_INKS {
        return None;
    }
    let stops = mixes(d, g, &names, &cms, cms.settings().intent)?;
    // PDF export writes a translucent mesh of a spot ink and process colors without the ink.
    let translucent = stops.iter().any(|m| m.opacity < 1.0);
    let apart = parts == InkParts::Apart || (parts == InkParts::Mesh && translucent && !names.is_empty());
    let bottom = usize::from(apart && stops.iter().any(Mix::prints_process));
    let layer_of = layers_of(&stops, names.len(), bottom, bottom == 0);
    let count = layer_of.iter().map(|l| l + 1).max().unwrap_or(1).max(1);
    let see_through = translucent && !names.is_empty() && (count > 1 || parts != InkParts::Steps);
    let layer = |l: usize| {
        let on = |m: &Mix, i: usize| layer_of[i] == l && m.spots[i] > NO_INK;
        // Stop `m` of a stretch where the layer prints ink `ink`, beside process colors or not.
        // A stop that prints only process plates can need a different color to print their amounts.
        let stop = |m: &Mix, ink: Option<usize>, beside: bool, plated: bool| -> GradientStop {
            let plated = plated && ink.is_none();
            let white = || if is_white(&m.color) { m.color } else { m.color.tinted(0.0) };
            let shows_all = count == 1 || (0..names.len()).all(|i| m.spots[i] <= NO_INK || layer_of[i] == l);
            let process = l == 0 && m.prints_process();
            let spot = ink.filter(|&i| on(m, i)).and_then(|i| d.tint_paint(&names[i], m.spots[i])?.color());
            let color = match spot {
                None if process && (plated || (ink.is_some() && (m.plated || m.on_plate))) => m.process_inks(),
                _ if (process || beside) && shows_all => m.color,
                Some(ink) if process => over(&ink, &m.process_color),
                Some(ink) => ink,
                None if process => m.process_color,
                None => white(),
            };
            let link = match ink {
                Some(i) => Some((names[i].clone(), m.spots[i])),
                None => m.link.clone().filter(|_| l == 0 && !plated),
            };
            let (swatch, tint) = link.map_or((None, 1.0), |(name, tint)| (Some(name), tint));
            let plates = ink.filter(|_| beside).map(|_| m.process);
            let opacity = if see_through { 1.0 } else { m.opacity };
            GradientStop { opacity, swatch, tint, plates, ..GradientStop::new(m.offset, color) }
        };
        let mut out: Vec<GradientStop> = vec![];
        let mut put = |s: GradientStop| {
            if out.last() != Some(&s) {
                out.push(s);
            }
        };
        for w in stops.windows(2) {
            let [a, b] = w else { continue };
            let ink = (0..names.len()).find(|&i| on(a, i) || on(b, i)).filter(|_| a.offset < b.offset);
            let beside = l == 0 && (a.prints_process() || b.prints_process());
            // Two stops at one place are the ends of the stretches beside them, but for the first and
            // the last stop, which color what lies past them.
            if a.offset < b.offset {
                put(stop(a, ink, beside, a.plated_toward(b)));
                put(stop(b, ink, beside, a.plated_toward(b)));
            }
        }
        // Whether the first or last two stops, `w`, are the ends of a stretch with its process inks as colors.
        let plated = |w: Option<&[Mix]>| matches!(w, Some([a, b]) if a.offset < b.offset && a.plated_toward(b));
        let ends = [(false, stops.first(), plated(stops.get(..2))), (true, stops.last(), plated(stops.last_chunk::<2>().map(|w| &w[..])))];
        for (at_end, m, plated) in ends {
            let Some(m) = m else { continue };
            let ink = (0..names.len()).find(|&i| on(m, i));
            let s = stop(m, ink, l == 0 && m.prints_process(), m.plated || plated);
            // What a stop prints, whether or not it holds a link or plates without ink.
            let printed = |s: &GradientStop| {
                let link = s.swatch.clone().filter(|_| s.tint > NO_INK).map(|name| (name, s.tint));
                (s.color, s.opacity, link, s.plates.filter(|p| p.iter().any(|v| *v > NO_INK)))
            };
            match at_end {
                false if out.first().is_none_or(|first| printed(first) != printed(&s)) => out.insert(0, s),
                true if out.last().is_none_or(|last| printed(last) != printed(&s)) => out.push(s),
                _ => {}
            }
        }
        if parts != InkParts::Steps {
            unlink_other_mixes(d, &cms, &mut out);
        }
        with_stops(g, out)
    };
    let opacity = see_through.then(|| with_stops(g, stops.iter().map(|m| GradientStop::new(m.offset, Color::gray(1.0 - m.opacity))).collect()));
    let above = |w: &[Mix]| (0..names.len()).any(|i| layer_of[i] > 0 && w.iter().any(|m| m.spots[i] > NO_INK));
    // The stretches that the art shows, between the stops of the gradient and between its mixes.
    let shown = || g.stops.windows(2).filter(move |w| painted.shows((w[0].offset, w[0].opacity), (w[1].offset, w[1].opacity)));
    let shown_mixes = || stops.windows(2).filter(move |w| painted.shows((w[0].offset, w[0].opacity), (w[1].offset, w[1].opacity)));
    let fades = vectorcraft_color::cms::with_active(Arc::clone(&cms), || {
        shown().any(|w| {
            fades_apart(d, &cms, parts, &w[0], &w[1]) || fades_apart(d, &cms, parts, &w[1], &w[0]) || inks_apart(d, &cms, parts, &w[0], &w[1])
        })
    });
    // Process plate amounts can replace the colors shown at stops that print no separate spot ink.
    let replated = shown_mixes().filter(|w| w[0].plated_toward(&w[1])).any(|w| {
        let no_spots = w.iter().all(|m| m.spots.iter().all(|v| *v <= NO_INK));
        w.iter().any(|m| {
            let process_only = no_spots || ((m.plated || m.on_plate) && m.spots.iter().all(|v| *v <= NO_INK));
            process_only && m.prints_process() && !same_color(d, &m.process_inks(), &m.color, 3.0)
        })
    });
    let shifted = (!g.method.is_classic() && shown().any(|w| fades_ink(d, &w[0], &w[1])))
        || fades
        || replated
        || shown_mixes().any(|w| w.iter().any(Mix::prints_process) && above(w));
    Some(InkLayers { layers: (0..count).map(layer).collect(), opacity, shifted })
}

/// Does the ink of stop `a` ([`has_plate`]) fade to a lighter tint or white at `b` in other colors than its
/// tints? The canvas mixes the two ends on screen or as ink planes, and a tint is a mix in the model of
/// the ink, such as Lab.
fn fades_apart(d: &Document, cms: &Cms, parts: InkParts, a: &GradientStop, b: &GradientStop) -> bool {
    let Some(name) = a.swatch.as_deref().filter(|name| has_plate(d, name)) else { return false };
    let end = match b.swatch.as_deref() {
        Some(other) if other == name => b.tint,
        None if is_white(&b.color) => 0.0,
        _ => return false,
    };
    if end == a.tint || a.plates.is_some() || b.plates.is_some() {
        return false;
    }
    let made = faded(d, cms, parts, name, a, b, (a.tint + end) / 2.0);
    made.is_some_and(|made| !same_color(d, &made, &shown_between(d, cms, a, b), 3.0))
}

/// The color that the expanded art has halfway from stop `a`, a tint of the ink `name`, to `b`, a tint of it or
/// white. `tint` is the tint there.
fn faded(d: &Document, cms: &Cms, parts: InkParts, name: &str, a: &GradientStop, b: &GradientStop, tint: f32) -> Option<Color> {
    // The tints of an ink defined in RGB are mixes of that color, but a mesh patch mixes those of its points.
    if parts != InkParts::Steps && a.source_between(b, tint).is_some() {
        let plain = |s: &GradientStop| GradientStop::new(s.offset, s.color);
        return Some(shown_between(d, cms, &plain(a), &plain(b)));
    }
    d.tint_paint(name, tint).and_then(|p| p.color())
}

/// Do two different spot inks show another color at the midpoint when their expanded layers multiply?
fn inks_apart(d: &Document, cms: &Cms, parts: InkParts, a: &GradientStop, b: &GradientStop) -> bool {
    if a.swatch == b.swatch || a.plates.is_some() || b.plates.is_some() {
        return false;
    }
    // Each ink fades to white in its own part.
    let half = |s: &GradientStop| -> Option<Color> {
        let name = s.swatch.as_deref().filter(|name| s.tint > NO_INK && has_plate(d, name))?;
        faded(d, cms, parts, name, s, &GradientStop::new(s.offset, s.color.tinted(0.0)), s.tint / 2.0)
    };
    let (Some(lower), Some(upper)) = (half(a), half(b)) else { return false };
    let shown = shown_between(d, cms, a, b);
    if d.color_mode == ColorMode::Cmyk {
        let inks = |c| cms.convert(c, Model::Cmyk, cms.settings().intent);
        return !same_color(d, &over(&inks(&upper), &inks(&lower)), &shown, 3.0);
    }
    let [lower, upper, shown] = [&lower, &upper, &shown].map(|c| cms.display_rgb(c));
    lower.iter().zip(upper).zip(shown).any(|((a, b), want)| (a * b - want).abs() > 3.0 / 255.0)
}

/// The color the canvas shows halfway between stops `a` and `b` of a Classic gradient: mixed on screen, or
/// as ink planes in a CMYK document, and the tints of an ink as [`shown_gradient`] gives them.
fn shown_between(d: &Document, cms: &Cms, a: &GradientStop, b: &GradientStop) -> Color {
    let ends = [(0.0, a), (1.0, b)].map(|(offset, s)| GradientStop { offset, opacity: 1.0, midpoint: 0.5, ..s.clone() }).to_vec();
    let pair = Gradient::new(GradientKind::Linear, ends);
    let pair = shown_gradient(d, &pair).unwrap_or(pair);
    if d.color_mode != ColorMode::Cmyk {
        return pair.sample(0.5).0;
    }
    on_planes(d, &pair, cms).as_ref().unwrap_or(&pair).sample_keep_model(0.5).0
}

/// `g` as the ink planes of a CMYK document draw it, when its stops don't mix that way as they are.
fn on_planes(d: &Document, g: &Gradient, cms: &Cms) -> Option<Gradient> {
    if d.color_mode == ColorMode::Cmyk { g.in_inks(|c| cms.to_cmyk(c, cms.settings().intent)) } else { None }
}

/// `g` with `stops`, which mix evenly.
fn with_stops(g: &Gradient, stops: Vec<GradientStop>) -> Gradient {
    Gradient { stops, method: GradientMethod::Classic, midpoints: MidpointCurve::Straight, ..g.clone() }
}

/// Color `a` printed over color `b`: in CMYK when both are, otherwise on screen.
fn over(a: &Color, b: &Color) -> Color {
    let both = |a: f32, b: f32| 1.0 - (1.0 - a) * (1.0 - b);
    if let (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) = (a, b) {
        return Color::cmyk(both(*c, *c2), both(*m, *m2), both(*y, *y2), both(*k, *k2));
    }
    let (a, b) = (a.to_rgb(), b.to_rgb());
    Color::from_display_rgb(std::array::from_fn(|i| a[i] * b[i]))
}

/// Does `s` print process inks with a tint of its swatch, which only a gradient's stop holds?
pub fn prints_both(s: &GradientStop) -> bool {
    s.swatch.is_some() && s.tint > NO_INK && s.plates.is_some_and(|p| p.iter().any(|v| *v > NO_INK))
}

/// Tint `tint` of swatch `name` for a place where the gradient shows `shown`. `None` for no ink, and
/// for a process color whose tint is another color than `shown`, which is then kept without the link.
fn linked_paint(d: &Document, name: &str, tint: f32, shown: &Color) -> Option<Paint> {
    let paint = d.tint_paint(name, tint).filter(|_| tint > NO_INK)?;
    (has_plate(d, name) || same_color(d, &paint.color()?, shown, 1.0)).then_some(paint)
}

/// Unlink the `stops` of a mesh from a process swatch where the colors between two of them aren't its
/// tints ([`linked_paint`]): a patch between two tints, or a tint and white, shows the tints in between.
fn unlink_other_mixes(d: &Document, cms: &Cms, stops: &mut [GradientStop]) {
    let other = |a: &GradientStop, b: &GradientStop| {
        let mixed = Gradient::new(GradientKind::Linear, vec![a.clone(), b.clone()]).stop_at((a.offset + b.offset) / 2.0);
        let shown = shown_between(d, cms, a, b);
        mixed.swatch.as_ref().is_some_and(|name| mixed.tint > NO_INK && linked_paint(d, name, mixed.tint, &shown).is_none())
    };
    let apart: Vec<bool> = stops.windows(2).map(|w| w[0].offset < w[1].offset && other(&w[0], &w[1])).collect();
    for (i, s) in stops.iter_mut().enumerate() {
        let before = i.checked_sub(1).and_then(|i| apart.get(i));
        if (before == Some(&true) || apart.get(i) == Some(&true)) && s.swatch.as_ref().is_some_and(|name| !has_plate(d, name)) {
            (s.swatch, s.tint) = (None, 1.0);
        }
    }
}

/// Do `a` and `b` show as one color in `d`, within `levels` color levels?
fn same_color(d: &Document, a: &Color, b: &Color, levels: f32) -> bool {
    let parts = |c: &Color| match *c {
        Color::Rgb { r, g, b } => [r, g, b, 0.0],
        Color::Cmyk { c, m, y, k } => [c, m, y, k],
        Color::Gray { k } => [k, 0.0, 0.0, 0.0],
        Color::Lab { l, a, b } => [l / 100.0, a / 100.0, b / 100.0, 0.0],
    };
    let (a, b) = if a.model() == b.model() {
        (parts(a), parts(b))
    } else if d.color_mode == ColorMode::Cmyk {
        let cms = doc_cms(d);
        let inks = |c: &Color| cms.to_cmyk(c, cms.settings().intent);
        (inks(a), inks(b))
    } else {
        let rgb = |c: &Color| {
            let [r, g, b] = c.to_rgb();
            [r, g, b, 0.0]
        };
        (rgb(a), rgb(b))
    };
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= levels / 255.0)
}

/// The color of `s` ([`Gradient::stop_at`] of a layer) as a fill: a tint of its swatch
/// ([`linked_paint`]) or an unlinked color, and for a spot ink with process inks a gradient that has `s` at both ends.
pub fn flat_paint(d: &Document, s: &GradientStop) -> Paint {
    if prints_both(s) {
        let stops = [0.0, 1.0].map(|offset| GradientStop { offset, opacity: 1.0, midpoint: 0.5, ..s.clone() }).to_vec();
        return Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    }
    s.swatch.as_ref().and_then(|name| linked_paint(d, name, s.tint, &s.color)).unwrap_or_else(|| Paint::solid(s.color))
}

/// The fill of an overprinting step of `g` that prints nothing, `s`: `None` for one that prints. Discard
/// White Overprint, which is on in a new document, makes paper white knock out what is below it, and the
/// gradient has no ink there but lets the inks below print. So the step is a gradient too, of 0% of a
/// swatch of `g`, a spot ink if it has one: output leaves it out where it leaves out that part of `g`.
pub fn unprinted_paint(d: &Document, g: &Gradient, s: &GradientStop) -> Option<Paint> {
    let inks = (s.swatch.is_some() && s.tint > NO_INK) || s.plates.is_some_and(|p| p.iter().any(|v| *v > NO_INK));
    if inks || s.color.to_rgb().iter().any(|v| *v < 0.999) {
        return None;
    }
    let name = spot_names(d, g).into_iter().next().or_else(|| g.stops.iter().find_map(|s| s.swatch.clone()))?;
    // White in CMYK: PDF export knocks out a gradient that is white in RGB.
    let white = |offset| GradientStop::new(offset, Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let stops = [0.0, 1.0].map(|offset| GradientStop { swatch: Some(name.clone()), tint: 0.0, ..white(offset) }).to_vec();
    Some(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))))
}

/// Do solid steps `a` and `b` print the same inks through `cms`, so that no other ink shows where one overprints
/// the other?
pub fn print_same_inks(cms: &Cms, a: &GradientStop, b: &GradientStop) -> bool {
    let inks = |s: &GradientStop| {
        let swatch = s.swatch.clone().filter(|_| s.tint > NO_INK);
        let on = |v: [f32; 4]| v.map(|v| v > NO_INK);
        // The color of a tint says nothing about its plates.
        let color = match s.color {
            _ if swatch.is_some() => None,
            c if is_white(&c) => Some([false; 4]),
            c => Some(on(cms.to_cmyk(&c, cms.settings().intent))),
        };
        (swatch, s.plates.map_or([false; 4], on), color)
    };
    inks(a) == inks(b)
}

/// Is `g` one color of a spot ink with process inks ([`flat_paint`]), or 0% of a swatch
/// ([`unprinted_paint`])? Expanding it would only repeat it. A freeform gradient draws its points, not its stops.
pub fn is_flat_mix(g: &Gradient) -> bool {
    let first = g.stops.first();
    g.kind != GradientKind::Freeform
        && first.is_some_and(|s| prints_both(s) || (s.swatch.is_some() && s.tint <= NO_INK && s.plates.is_none()))
        && g.stops.iter().all(|s| first.is_some_and(|f| GradientStop { offset: s.offset, midpoint: s.midpoint, ..f.clone() } == *s))
}

/// Give the points of `m` that link to a swatch the color of its tint. Those that print none of it, so
/// that a patch beside them can hold another ink, and those of another color ([`linked_paint`]) lose the
/// link. So does a process color in another model than the point's, in which its patches mix.
pub fn settle_links(d: &Document, m: &mut GradientMesh) {
    let mut swatches = HashMap::new();
    for p in &mut m.points {
        if let Some(name) = &p.swatch {
            let (plate, ink) = swatches.get(name.as_str()).copied().unwrap_or_else(|| {
                let swatch = d.swatch(name);
                let resolved = (name == REGISTRATION || swatch.is_some_and(|w| w.spot), swatch.and_then(|w| d.own_ink(w)));
                swatches.insert(name.clone(), resolved);
                resolved
            });
            let tint = ink_amount(p.tint);
            let paint = ink.filter(|_| tint > NO_INK).and_then(|ink| {
                let color = ink.tinted(tint);
                (plate || (color.model() == p.color.model() && same_color(d, &color, &p.color, 1.0))).then(|| Paint::Solid {
                    color,
                    swatch: Some(name.clone()),
                    tint,
                })
            });
            p.set_paint(&paint.unwrap_or_else(|| Paint::solid(p.color)));
        }
    }
}

/// The art of each of `layers`, from the bottom up, in one place: the upper parts multiply over the
/// lowest one, which covers what is below, with `opacity` as an opacity mask. A single part is itself.
pub fn stacked(d: &mut Document, layers: &[Gradient], mut parts: Vec<Node>, opacity: Option<Node>) -> Option<Node> {
    if parts.len() == 1 && opacity.is_none() {
        return parts.pop();
    }
    for (i, (part, layer)) in parts.iter_mut().zip(layers).enumerate() {
        if i > 0 {
            part.blend = BlendMode::Multiply;
        }
        let mut names: Vec<&String> = layer.stops.iter().filter_map(|s| s.swatch.as_ref()).collect();
        names.dedup();
        if let [name] = names[..] {
            part.name = Some(name.clone());
        }
    }
    let mut group = Node::group(d.alloc_id(), parts.into_iter().map(Arc::new).collect());
    // The parts mix with each other in a knockout group too. The group isn't isolated: it would be a
    // transparency group in a PDF file, and one in RGB holds no spot ink that prints with process inks.
    group.knockout = Knockout::Off;
    group.extras_mut().mask = opacity.map(|art| Box::new(OpacityMask::new(art, true)));
    Some(group)
}

/// What expanding gradients changes about their inks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InkNotes {
    /// Spot inks become process colors.
    pub lost: bool,
    /// Colors beside a spot ink look different ([`InkLayers::shifted`]).
    pub shifted: bool,
}

// Not carried: one call sets them and reads them, on one thread.
thread_local! {
    static NOTES: Cell<Option<InkNotes>> = const { Cell::new(None) };
    static ONE_SET: Cell<bool> = const { Cell::new(false) };
    static STROKES: RefCell<Option<Vec<(NodeId, InkNotes)>>> = const { RefCell::new(None) };
}

/// Runs `f` and gives with its result what the gradients expanded in it changed about their inks
/// ([`note_inks`]). Nested runs and unwinding leave the notes of the run around them as they were.
pub fn noting_inks<T>(f: impl FnOnce() -> T) -> (T, InkNotes) {
    struct Restore(Option<InkNotes>);
    impl Drop for Restore {
        fn drop(&mut self) {
            NOTES.set(self.0);
        }
    }
    let _outer = Restore(NOTES.replace(Some(InkNotes::default())));
    let made = f();
    (made, NOTES.get().unwrap_or_default())
}

/// Adds `notes` to those of the innermost [`noting_inks`] around the call.
pub fn note_inks(notes: InkNotes) {
    if let Some(noted) = NOTES.get() {
        NOTES.set(Some(noted.and(notes)));
    }
}

/// Runs `f` and gives with its result the objects whose strokes it outlined, with what that changed about their
/// inks ([`note_stroke_inks`]). Nested runs and unwinding leave those of the run around them as they were.
pub fn noting_stroke_inks<T>(f: impl FnOnce() -> T) -> (T, Vec<(NodeId, InkNotes)>) {
    struct Restore(Option<Vec<(NodeId, InkNotes)>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            STROKES.set(self.0.take());
        }
    }
    let _outer = Restore(STROKES.replace(Some(vec![])));
    let made = f();
    (made, STROKES.take().unwrap_or_default())
}

/// [`note_inks`] for the outlines that take the place of the strokes of object `id`.
pub fn note_stroke_inks(id: NodeId, notes: InkNotes) {
    if notes == InkNotes::default() {
        return;
    }
    note_inks(notes);
    STROKES.with_borrow_mut(|strokes| {
        if let Some(strokes) = strokes {
            strokes.push((id, notes));
        }
    });
}

/// Notes that art that paints `g` from its start to its end has no links, which loses the spot inks that
/// print there, and Registration.
pub fn note_unlinked(d: &Document, g: &Gradient) {
    note_missing_links(printed_links(d, g, Painted::VECTOR), []);
}

/// Notes a swatch of `printed` ([`printed_links`]) that is missing from the remaining links.
pub fn note_missing_links<'a>(printed: HashSet<String>, remaining: impl IntoIterator<Item = &'a str>) {
    note_inks(InkNotes { lost: misses_links(printed, remaining), shifted: false });
}

/// Is a swatch of `printed` missing from the `remaining` links?
fn misses_links<'a>(mut printed: HashSet<String>, remaining: impl IntoIterator<Item = &'a str>) -> bool {
    let mut remaining = remaining.into_iter();
    while !printed.is_empty() {
        let Some(name) = remaining.next() else { return true };
        printed.remove(name);
    }
    false
}

/// Bakes appearance and notes printing inks lost when strokes become gradient meshes.
pub(crate) fn bake_noting_inks(d: &Document, n: &Node) -> Result<Option<Node>, vectorcraft_render::effects::stroke::TooComplex> {
    let (art, inks) =
        noting_inks(|| vectorcraft_render::effects::try_bake_appearance_noting_meshes(Some(d), n, &|g, meshes| note_mesh_inks(d, g, meshes)));
    if matches!(art, Ok(Some(_))) {
        note_inks(inks);
    }
    art
}

/// Notes any printing ink in stroke gradient `g` missing from the meshes before their links are settled.
pub fn note_mesh_inks(d: &Document, g: &Gradient, meshes: &[GradientMesh]) {
    note_inks(InkNotes { lost: meshes_lose_inks(d, g, meshes), shifted: false });
}

/// Does an ink that stroke gradient `g` prints link to no point of the `meshes` made of it?
pub(crate) fn meshes_lose_inks(d: &Document, g: &Gradient, meshes: &[GradientMesh]) -> bool {
    let links = meshes.iter().flat_map(|m| &m.points).filter(|p| ink_amount(p.tint) > 0.0).filter_map(|p| p.swatch.as_deref());
    !meshes.is_empty() && misses_links(printed_links(d, g, Painted::VECTOR), links)
}

/// Runs `f` with the strokes it outlines as art that isn't see-through where they are opaque: a gradient
/// along or across a stroke becomes one set of meshes in the colors it shows ([`shown_colors`]), not parts
/// that multiply. Flattening asks for it, since nothing flattens the outlines it leaves.
pub fn in_one_set<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ONE_SET.set(self.0);
        }
    }
    let _outer = Restore(ONE_SET.replace(true));
    f()
}

/// Whether [`in_one_set`] is around the call.
pub fn is_in_one_set() -> bool {
    ONE_SET.get()
}

/// Gradient `g` in the colors that the canvas of `d` shows, two inks printed over each other included,
/// without links to swatches.
pub fn shown_colors(d: &Document, g: &Gradient) -> Gradient {
    let mixed = shown_gradient(d, g);
    let g = mixed.as_ref().unwrap_or(g);
    on_planes(d, g, &doc_cms(d)).as_ref().unwrap_or(g).without_links()
}

impl InkNotes {
    /// These notes and `other`.
    pub fn and(self, other: InkNotes) -> InkNotes {
        InkNotes { lost: self.lost || other.lost, shifted: self.shifted || other.shifted }
    }

    /// Adds the warnings to `notes`, each once.
    pub fn add_to(self, notes: &mut Vec<String>) {
        for warning in self.warnings() {
            if !notes.iter().any(|n| n == warning) {
                notes.push(warning.to_owned());
            }
        }
    }

    /// The warnings, in order.
    pub fn warnings(self) -> impl Iterator<Item = &'static str> {
        [(self.lost, SPOTS_TO_PROCESS), (self.shifted, MIXES_SHIFTED)].into_iter().filter(|(on, _)| *on).map(|(_, text)| text)
    }
}

#[cfg(test)]
mod tests {
    use vectorcraft_color::Swatch;

    use super::*;

    /// A gradient of one mixed color is flat, but not a freeform one, which draws its points.
    #[test]
    fn a_freeform_gradient_is_no_flat_mix() {
        let stop =
            |offset| GradientStop { swatch: Some("Ink".into()), plates: Some([0.2, 0.0, 0.0, 0.0]), ..GradientStop::new(offset, Color::BLACK) };
        let flat = |kind| is_flat_mix(&Gradient::new(kind, vec![stop(0.0), stop(1.0)]));
        assert!(flat(GradientKind::Linear) && !flat(GradientKind::Freeform));
    }

    /// A document with a spot swatch of each of `names`.
    fn with_spots(names: impl IntoIterator<Item = String>) -> Document {
        let mut d = Document::new(100.0, 100.0);
        let ink = |name| Swatch { name, paint: Paint::solid(Color::cmyk(0.0, 0.9, 0.8, 0.0)), global: true, spot: true };
        for name in names {
            if let Some(swatch) = d.swatch_mut(&name) {
                *swatch = ink(name);
            } else {
                d.swatches.push(ink(name));
            }
        }
        d
    }

    /// CMYK spot layers in an RGB document warn when the profile makes RGB multiplication change the mix.
    #[test]
    fn cmyk_spot_layers_compare_in_the_document_blend_space() {
        use vectorcraft_color::cms::{DEVICE_CMYK, GENERIC_CMYK, SRGB};

        let mut d = with_spots(["Cyan Ink", "Magenta Ink"].map(String::from));
        d.color_mode = ColorMode::Rgb;
        d.color_profiles.rgb = Some(SRGB.into());
        let colors = [Color::cmyk(1.0, 0.0, 0.0, 0.5), Color::cmyk(0.0, 1.0, 0.0, 0.5)];
        let stops = ["Cyan Ink", "Magenta Ink"]
            .into_iter()
            .zip(colors)
            .enumerate()
            .map(|(i, (name, color))| {
                d.swatch_mut(name).unwrap().paint = Paint::solid(color);
                GradientStop { swatch: Some(name.into()), ..GradientStop::new(i as f32, color) }
            })
            .collect();
        let g = Gradient::new(GradientKind::Linear, stops);
        for (profile, shifted) in [(GENERIC_CMYK, true), (DEVICE_CMYK, false)] {
            d.color_profiles.cmyk = Some(profile.into());
            assert_eq!(ink_layers(&d, &g, InkParts::Steps).unwrap().shifted, shifted, "{profile}");
        }
        d.color_mode = ColorMode::Cmyk;
        d.color_profiles.cmyk = Some(GENERIC_CMYK.into());
        assert!(!ink_layers(&d, &g, InkParts::Steps).unwrap().shifted);
    }

    /// Nonfinite tints in a global process link become zero in the fitted layers.
    #[test]
    fn fitted_process_links_sanitize_nonfinite_tints() {
        let mut d = Document::new(100.0, 100.0);
        d.swatches.push(Swatch { name: "Global Gray".into(), paint: Paint::solid(Color::gray(0.8)), global: true, spot: false });
        for tint in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let start = GradientStop { swatch: Some("Global Gray".into()), tint, ..GradientStop::new(0.0, Color::WHITE) };
            let g = Gradient::new(GradientKind::Linear, vec![start, GradientStop::new(1.0, Color::WHITE)]);
            let made = ink_layers(&d, &g, InkParts::Steps).unwrap();
            let first = &made.layers[0].stops[0];
            assert_eq!((first.swatch.as_deref(), first.tint), (Some("Global Gray"), 0.0));
        }
    }

    /// Descending offsets leave a linked gradient to the process-color fallback.
    #[test]
    fn descending_offsets_have_no_ink_layers() {
        let d = with_spots(["Red Ink".into()]);
        let start = GradientStop { swatch: Some("Red Ink".into()), ..GradientStop::new(0.75, Color::cmyk(0.0, 0.9, 0.8, 0.0)) };
        let end = GradientStop::new(0.25, Color::WHITE);
        let g = Gradient::new(GradientKind::Linear, vec![start, end]);
        assert!(ink_layers(&d, &g, InkParts::Steps).is_none());
    }

    /// Where a stop prints process inks beside none of its spot ink, or beside an ink named like one of them, the
    /// layers hold the amounts of its plates and not those of the color it shows.
    #[test]
    fn process_plates_without_a_spot_plate_keep_their_amounts() {
        let d = with_spots(["Red Ink", "Cyan"].map(String::from));
        for (name, tint, want) in [("Red Ink", 0.0, [0.5, 0.0, 0.0, 0.25]), ("Cyan", 0.5, [0.75, 0.0, 0.0, 0.25])] {
            let stop = |offset| GradientStop {
                swatch: Some(name.into()),
                tint,
                plates: Some([0.5, 0.0, 0.0, 0.25]),
                ..GradientStop::new(offset, Color::rgb(0.2, 0.9, 0.2))
            };
            let g = Gradient::new(GradientKind::Linear, vec![stop(0.0), stop(1.0)]);
            for parts in [InkParts::Steps, InkParts::Mesh, InkParts::Apart] {
                let made = ink_layers(&d, &g, parts).unwrap();
                assert!(made.shifted, "{name}, {parts:?}");
                let s = made.layers[0].stop_at(0.5);
                let Color::Cmyk { c, m, y, k } = s.color else { panic!("{name}, {parts:?}: {s:?}") };
                let thousandths = |amounts: [f32; 4]| amounts.map(|a| (a * 1000.0).round());
                assert_eq!(thousandths([c, m, y, k]), thousandths(want), "{name}, {parts:?}: {s:?}");
                assert!(s.swatch.is_none(), "{name}, {parts:?}: {s:?}");
            }
        }
    }

    /// The colors between a spot ink named like a process ink and another color print on that plate, whatever color
    /// the ink shows, and its tints stay linked to it.
    #[test]
    fn a_spot_ink_named_like_a_process_ink_mixes_on_its_plate() {
        let mut d = with_spots(["Cyan".to_owned()]);
        d.color_mode = ColorMode::Cmyk;
        let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
        for from in [Color::cmyk(0.0, 0.9, 0.8, 0.0), white] {
            d.swatch_mut("Cyan").unwrap().paint = Paint::solid(from);
            let halfway = |to| {
                let stops = vec![GradientStop { swatch: Some("Cyan".into()), ..GradientStop::new(0.0, from) }, GradientStop::new(1.0, to)];
                let made = ink_layers(&d, &Gradient::new(GradientKind::Linear, stops), InkParts::Steps).unwrap();
                (made.layers[0].stop_at(0.5), made.shifted)
            };
            let (s, shifted) = halfway(Color::cmyk(0.0, 0.0, 1.0, 0.0));
            assert!(shifted && s.swatch.is_none(), "{s:?}");
            assert_eq!(s.color, Color::cmyk(0.5, 0.0, 0.5, 0.0));
            let (s, _) = halfway(white);
            assert_eq!((s.swatch.as_deref(), s.tint), (Some("Cyan"), 0.5));
        }
    }

    #[test]
    fn a_mesh_keeps_process_plate_amounts_at_the_end_of_a_spot_ink() {
        let d = with_spots(["Red Ink", "Cyan"].map(String::from));
        let stop = |offset, name: &str| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, d.global_color(name).unwrap()) };
        let cyan = [1.0, 0.0, 0.0, 0.0];
        for end in [stop(1.0, "Cyan"), GradientStop { tint: 0.0, plates: Some(cyan), ..stop(1.0, "Red Ink") }] {
            let g = Gradient::new(GradientKind::Linear, vec![stop(0.0, "Red Ink"), end]);
            let made = ink_layers(&d, &g, InkParts::Mesh).unwrap();
            assert!(made.shifted);
            let [layer] = made.layers.as_slice() else { panic!("expected one mesh layer") };
            let end = layer.stops.iter().find(|s| s.offset == 1.0).unwrap();
            assert_eq!((end.swatch.as_deref(), end.tint, end.plates), (Some("Red Ink"), 0.0, Some(cyan)));
            assert_eq!(end.color, Color::cmyk(1.0, 0.0, 0.0, 0.0));
        }
    }

    #[test]
    fn settling_repeated_mesh_links_keeps_the_same_tints_and_unlinked_colors() {
        use craft_geom::Point;

        let mut d = with_spots(["Red Ink".to_owned()]);
        d.color_mode = ColorMode::Cmyk;
        assert!(d.set_tint_source("Red Ink", Color::rgb(0.7, 0.2, 0.1)));
        d.swatches.push(Swatch { name: "Global Gray".into(), paint: Paint::solid(Color::gray(0.8)), global: true, spot: false });
        let points = [
            ("Red Ink", 0.5, Color::BLACK),
            ("Red Ink", 0.0, Color::WHITE),
            ("Red Ink", 1.5, Color::BLACK),
            ("Red Ink", f32::INFINITY, Color::BLACK),
            ("Red Ink", f32::NAN, Color::WHITE),
            ("Global Gray", 0.5, Color::gray(0.4)),
            ("Global Gray", 0.5, Color::gray(0.2)),
            ("Global Gray", 0.5, Color::BLACK),
            (REGISTRATION, 0.5, Color::WHITE),
            ("Missing", 0.5, Color::BLACK),
        ];
        let mut mesh = GradientMesh::from_grid(&[0.0, 0.25, 0.5, 0.75, 1.0], &[0.0, 1.0], &Point::new, &|_, _, _| (Color::BLACK, 1.0));
        let mut expected = Vec::new();
        for (p, (name, tint, color)) in mesh.points.iter_mut().zip(points.into_iter().cycle()) {
            p.set_paint(&Paint::Solid { color, swatch: Some(name.into()), tint });
            let paint = linked_paint(&d, name, ink_amount(tint), &color)
                .filter(|paint| has_plate(&d, name) || paint.color().is_some_and(|c| c.model() == color.model()));
            expected.push(paint.unwrap_or_else(|| Paint::solid(color)));
        }
        settle_links(&d, &mut mesh);
        assert_eq!(mesh.points.iter().map(|p| p.paint()).collect::<Vec<_>>(), expected);
    }

    /// Fitting a repeated gradient reports a spot link that disappears when the ink would print.
    #[test]
    fn fitting_stops_reports_missing_printing_inks() {
        let d = with_spots(["Red Ink".to_owned()]);
        for tint in [0.0, 1.0] {
            let stop = |offset| GradientStop::new(offset, Color::WHITE);
            let middle = GradientStop { swatch: Some("Red Ink".into()), tint, ..stop(0.5) };
            let g = Gradient {
                spread: vectorcraft_color::gradient::GradientSpread::Repeat,
                repeats: 2,
                ..Gradient::new(GradientKind::Conic, vec![stop(0.0), middle, stop(1.0)])
            };
            for budget in [4, 6] {
                let fitted = g.unrolled_in(budget, vectorcraft_color::gradient::RunColors::Model);
                let printed = printed_links(&d, &g, Painted::EVERYWHERE);
                let (_, notes) = noting_inks(|| note_missing_links(printed, fitted.stops.iter().filter_map(|s| s.swatch.as_deref())));
                assert_eq!(notes.lost, tint > 0.0 && budget == 4);
            }
        }
    }

    /// Only the inks that show in the painted part of a gradient count: not one at 0% tint, one between two
    /// transparent stops, one of a stop without width or one that lies outside that part.
    #[test]
    fn only_inks_that_show_can_be_lost() {
        let d = with_spots(["Red Ink", "Blue Ink"].map(String::from));
        let white = |offset| GradientStop::new(offset, Color::WHITE);
        let ink = |name: &str, offset| GradientStop { swatch: Some(name.into()), ..white(offset) };
        let printed = |stops: Vec<GradientStop>, painted| {
            let mut names: Vec<_> = printed_links(&d, &Gradient::new(GradientKind::Linear, stops), painted).into_iter().collect();
            names.sort();
            names.join(", ")
        };
        let clear = |s: GradientStop| GradientStop { opacity: 0.0, ..s };
        let no_tint = |s: GradientStop| GradientStop { tint: 0.0, ..s };
        let all = Painted::EVERYWHERE;
        assert_eq!(printed(vec![no_tint(ink("Red Ink", 0.0)), no_tint(ink("Red Ink", 1.0))], all), "");
        assert_eq!(printed(vec![clear(ink("Red Ink", 0.0)), clear(ink("Red Ink", 1.0))], all), "");
        assert_eq!(printed(vec![clear(ink("Red Ink", 0.0)), white(1.0)], all), "Red Ink");
        assert_eq!(printed(vec![white(0.0), white(0.5), ink("Red Ink", 0.5), white(0.5), white(1.0)], all), "");
        let hard = || vec![ink("Red Ink", 0.0), ink("Red Ink", 0.5), ink("Blue Ink", 0.5), ink("Blue Ink", 1.0)];
        for (from, to, want) in [(0.0, 1.0, "Blue Ink, Red Ink"), (0.75, 1.0, "Blue Ink"), (0.5, 1.0, "Blue Ink"), (-1.0, 0.25, "Red Ink")] {
            assert_eq!(printed(hard(), Painted::new(from, to)), want, "{from} to {to}");
        }
        // A stop at the start of a stroke colors nothing of it when the next one is in the same place.
        let start = vec![ink("Red Ink", 0.0), white(0.0), white(1.0)];
        assert_eq!((printed(start.clone(), Painted::VECTOR), printed(start, all)), (String::new(), "Red Ink".to_owned()));
        // Stops out of order count where they draw.
        assert_eq!(printed(vec![ink("Red Ink", 0.75), white(0.25)], Painted::new(0.9, 1.0)), "Red Ink");
        let (_, notes) = noting_inks(|| note_unlinked(&d, &Gradient::new(GradientKind::Linear, vec![no_tint(ink("Red Ink", 0.0)), white(1.0)])));
        assert!(!notes.lost);
        let (_, notes) = noting_inks(|| note_unlinked(&d, &Gradient::new(GradientKind::Linear, hard())));
        assert!(notes.lost);
    }

    /// A Perceptual gradient of an ink looks different when its colors change where the art paints it.
    #[test]
    fn a_perceptual_gradient_shifts_only_where_its_ink_changes() {
        let mut d = with_spots(["White Ink", "Red Ink"].map(String::from));
        d.swatch_mut("White Ink").unwrap().paint = Paint::solid(Color::WHITE);
        let stop = |name: &str, offset, color| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, color) };
        let red = d.global_color("Red Ink").unwrap();
        let shifted = |stops: Vec<GradientStop>, painted| {
            let g = Gradient { method: GradientMethod::Perceptual, ..Gradient::new(GradientKind::Linear, stops) };
            ink_layers_in(&d, &g, InkParts::Steps, painted).unwrap().shifted
        };
        let all = Painted::EVERYWHERE;
        assert!(!shifted(vec![stop("White Ink", 0.0, Color::WHITE), stop("White Ink", 1.0, Color::WHITE)], all));
        assert!(!shifted(vec![stop("Red Ink", 0.0, red), stop("Red Ink", 1.0, red)], all));
        let fading = || vec![stop("Red Ink", 0.0, red), stop("Red Ink", 0.5, red), GradientStop::new(1.0, Color::WHITE)];
        assert!(shifted(fading(), all));
        assert!(!shifted(fading(), Painted::new(0.0, 0.5)));
    }

    /// Unwinding a nested ink-note scope restores the enclosing notes.
    #[test]
    fn noting_inks_restores_notes_on_unwind() {
        let outer = InkNotes { lost: true, shifted: false };
        let (_, notes) = noting_inks(|| {
            note_inks(outer);
            let failed = std::panic::catch_unwind(|| {
                noting_inks(|| {
                    note_inks(InkNotes { lost: false, shifted: true });
                    panic!("discard these ink notes");
                });
            });
            assert!(failed.is_err());
        });
        assert_eq!(notes, outer);
        assert_eq!(NOTES.get(), None);
    }

    /// Unwinding a one-set scope restores both possible enclosing modes.
    #[test]
    fn in_one_set_restores_mode_on_unwind() {
        let unwind = || {
            let failed = std::panic::catch_unwind(|| in_one_set(|| panic!("exit one-set mode")));
            assert!(failed.is_err());
        };
        in_one_set(|| {
            unwind();
            assert!(is_in_one_set());
        });
        unwind();
        assert!(!is_in_one_set());
    }

    /// Steps share their inks by what they print: a gray prints black alone.
    #[test]
    fn steps_that_print_on_other_plates_share_no_inks() {
        let cms = doc_cms(&Document::new(100.0, 100.0));
        let same = |a, b| print_same_inks(&cms, &GradientStop::new(0.0, a), &GradientStop::new(1.0, b));
        assert!(same(Color::gray(0.4), Color::gray(0.8)) && !same(Color::gray(0.4), Color::rgb(1.0, 0.0, 0.0)));
        assert!(!same(Color::gray(0.4), Color::WHITE));
    }

    /// A gradient with a great many spot inks loses them, before the tables of its stops and inks are made.
    #[test]
    fn a_gradient_of_a_great_many_inks_has_no_layers() {
        let layers = |count: usize| {
            let names: Vec<String> = (0..count).map(|i| format!("Ink {i}")).collect();
            let stop = |(i, name): (usize, &String)| GradientStop {
                swatch: Some(name.clone()),
                ..GradientStop::new(i as f32 / count as f32, Color::cmyk(0.0, 0.9, 0.8, 0.0))
            };
            let g = Gradient::new(GradientKind::Linear, names.iter().enumerate().map(stop).collect());
            ink_layers(&with_spots(names), &g, InkParts::Steps).map(|made| made.layers.len())
        };
        assert_eq!((layers(3), layers(257)), (Some(2), None));
    }
}
