//! Shadings: axial and radial ones become gradients (their stops sampled from the shading
//! function in its own color model, sharp steps between colors kept where they are; an end that
//! doesn't extend clips the painted area, over the shading's background in a pattern, and a
//! shading's box clips both), a
//! function-based one whose color changes along one axis a linear gradient, one whose color
//! turns around the origin of its space a conic gradient, and one whose color is the same along
//! each square about that origin a diamond gradient (else its average color; all of them
//! within one budget of function evaluations per import), patch and triangle
//! meshes become gradient meshes, a gradient drawn through a luminosity mask that is
//! the same gradient in grey (how stop opacity is written) gets its opacity stops back, and a shape
//! clipping a gradient that fills it becomes one path with the gradient.

use std::sync::Arc;

use craft::pdf::interpret::pattern::ShadingPattern;
use craft::pdf::interpret::shading::{ShadingFunction, ShadingType};
use craft_geom::PathData;
use kurbo::{BezPath, Circle, Point, Rect, Shape, Vec2};
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::live::{GradientMesh, lerp_color};
use vectorcraft_doc::{AppearanceItem, Node, NodeKind, OpacityMask};

use crate::import::{closed_subpaths, round3};
use crate::import_color::{Colors, Native, Space, Tints};
use crate::import_mask::{contains, is_rectangle, luminance};

/// The most mesh patches (or triangles) imported per shading: past it, the shading is a flat
/// colour. (Illustrator writes meshes of up to 14,355 in files users sent.)
const MAX_PATCHES: usize = 16_384;

/// An axial or radial shading as a gradient paint, with whether it extends past its start and
/// its end. `inks`: the colorant names of its space, from the page's walk ([`Colors::solid`]).
pub(crate) fn shading_gradient(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>) -> Option<(GradientPaint, [bool; 2])> {
    let ShadingType::RadialAxial { coords, domain, function, axial, extend } = sp.shading.shading_type.as_ref() else {
        return None;
    };
    let m = sp.matrix;
    let cs = &sp.shading.color_space;
    let [start, end] = *domain;
    let input = |t: f32| if t == 1.0 { end } else { start + (end - start) * t };
    let at = |t: f32| function.eval(&smallvec::smallvec![input(t)]);
    let outputs = at(0.0)?.len();
    let space = colors.shading_space(cs, outputs, inks);
    // RGB and ink tints to decide which samples are stops; the stops keep the shading's model.
    let sample = |t: f32| -> Option<Sample> {
        let v = at(t)?;
        let [r, g, b, _] = cs.to_rgba(&v, 1.0, false).components();
        Some(Sample { offset: t, read: t, rgb: [round3(r), round3(g), round3(b)], profiled: Tints::new(), tints: colors.ink_tints(space, &v) })
    };
    // The numbers in a profile decide too, where they are kept.
    let profiled_sample = |t: f32| Some(Sample { profiled: colors.profiled_numbers(space, &at(t)?), ..sample(t)? });
    let read = |sample: &dyn Fn(f32) -> Option<Sample>| {
        let pieces = [axis_samples(sample)?];
        let stops = stop_samples(&pieces, sample, &|tints| colors.fits_one_stop(space, tints));
        Some((pieces, stops))
    };
    let mut profiled = None;
    if !colors.profiled_numbers(space, &at(0.0)?).is_empty() {
        profiled = read(&profiled_sample).filter(|([pts], (kept, _))| pts.len() < MAX_EDGE_SAMPLES && kept.len() <= MAX_PROFILED_STOPS);
    }
    let (pieces, (kept, exact)) = match profiled {
        Some(stops) => stops,
        None => read(&sample)?,
    };
    colors.lost_tints |= !exact;
    // An ink that paints only at samples dropped is still a spot swatch.
    for s in pieces.iter().flatten() {
        colors.mark_inks(space, &s.tints);
    }
    let mut stop_at = |s: &Sample, offset: f32| -> GradientStop { shading_stop(colors, space, s.stop_components(at).as_deref(), offset, s.rgb) };
    let p = |x: f32, y: f32| Point::new(x as f64, y as f64);
    // A radial shading's start circle (`circle(0)`) and end circle (`circle(3)`).
    let circle = |i: usize| (p(coords[i], coords[i + 1]), coords[i + 2].max(0.0) as f64);
    let (kind, geom, stops) = if *axial {
        // Its lines of one color are square to its axis in its own space, not after an uneven scale.
        let mut geom = GradientGeom { start: p(coords[0], coords[1]), end: p(coords[2], coords[3]), aspect: 1.0, focal: None };
        geom.transform(m, GradientKind::Linear);
        (GradientKind::Linear, geom, kept.iter().map(|s| stop_at(s, s.offset)).collect::<Vec<_>>())
    } else if let Some(mut geom) = GradientGeom::along_cone(circle(0), circle(3), *extend) {
        geom.transform(m, GradientKind::Linear);
        (GradientKind::Linear, geom, kept.iter().map(|s| stop_at(s, s.offset)).collect::<Vec<_>>())
    } else {
        let (r0, r1) = (coords[2].max(0.0), coords[5].max(0.0));
        let (c0, c1) = (p(coords[0], coords[1]), p(coords[3], coords[4]));
        let decreasing = r0 > r1;
        let (inner_c, inner_r, outer_c, outer_r) = if decreasing { (c1, r1, c0, r0) } else { (c0, r0, c1, r1) };
        let outer_r_safe = outer_r.max(1e-6);
        // The outer circle, mapped (as an ellipse) into the page, is the extent. When the inner
        // circle is off its center, the focal point is the apex of the cone the circles lie on
        // (where the radius reaches 0), so the level circle at `inner_r / outer_r` lands on the
        // inner circle.
        let apex = if outer_r - inner_r > 1e-6 { inner_c + (inner_c - outer_c) * (inner_r as f64 / (outer_r - inner_r) as f64) } else { inner_c };
        let mut geom = GradientGeom { start: outer_c, end: outer_c + Vec2::new(outer_r_safe as f64, 0.0), aspect: 1.0, focal: None };
        geom.set_focal(Some(apex));
        geom.transform(m, GradientKind::Radial);
        // Offsets are relative to the outer radius; an inner radius shifts them outwards. A
        // decreasing shading (`r0 > r1`) has its end at the inner circle, so its stops are turned
        // around to run outwards.
        let mut stops: Vec<_> = kept.iter().map(|s| stop_at(s, (r0 + (r1 - r0) * s.offset) / outer_r_safe)).collect();
        if decreasing {
            stops.reverse();
        }
        (GradientKind::Radial, geom, stops)
    };
    let mut g = GradientPaint::new(Gradient::new(kind, stops));
    g.geom = Some(geom);
    Some((g, *extend))
}

/// A shading's stop at `offset` of components `comps` of `space` in their own model, linked to
/// its spot swatch at its tint (with the process plates it prints with, looking like `rgb`, the
/// colour the file gives it); `rgb` when the components can't be read or kept.
fn shading_stop(colors: &mut Colors<'_>, space: Space, comps: Option<&[f32]>, offset: f32, rgb: [f32; 3]) -> GradientStop {
    let Some(v) = comps else { return GradientStop::new(offset, colors.interpreted(space, &[], rgb)) };
    if let Some((name, tint, plates)) = colors.ink_with_plates(space, v) {
        return GradientStop { swatch: Some(name), tint, plates: Some(plates), ..GradientStop::new(offset, colors.interpreted(space, v, rgb)) };
    }
    match colors.native(space, v) {
        Some(Native { color, link: Some((name, tint)) }) => GradientStop { swatch: Some(name), tint, ..GradientStop::new(offset, color) },
        Some(Native { color, link: None }) => GradientStop::new(offset, color),
        None => GradientStop::new(offset, colors.interpreted(space, v, rgb)),
    }
}

/// How many times [`refine`] halves a span of an axial or radial shading's samples: to 1/64 ×
/// 2^-14 of the axis.
const EDGE_DEPTH: u32 = 14;
/// The most samples of one axial or radial shading [`refine`] takes.
const MAX_EDGE_SAMPLES: usize = 16_384;
/// The most stops of an axial or radial shading chosen for its numbers in a profile. One that needs
/// more has those of its color in sRGB: the import tells a limited number of colors apart that are the
/// same there ([`Colors::rgb_apart`]).
const MAX_PROFILED_STOPS: usize = 32;
/// Where in a span [`refine`] looks a second time when the span's middle lies on the line: at
/// the golden section, which no whole number of repeated steps across the span puts on the same
/// place in a step as the ends.
const SECOND_LOOK: f32 = 0.381_966;

/// How far a component (an RGB number, or the tint of an ink) may be from another one that counts
/// as the same, or from the line between two stops: 1.5 of the 255 levels.
const LEVELS: f32 = 1.5 / 255.0;
/// How far the tint of an ink may be from the line between the stops chosen for their look before
/// the stops are chosen for their inks instead ([`stop_samples`]).
const TINT_SLACK: f32 = 0.02;
/// The most an RGB number steps between two neighboring CMYK colors, whose conversion works in
/// whole levels: 4 of the 255.
const RGB_STEP: f32 = 4.0 / 255.0;

/// A sample of a shading along its axis.
#[derive(Clone)]
struct Sample {
    /// Its offset along the axis (0..1).
    offset: f32,
    /// Where along the axis its color is read: just beside its offset at a hard color change.
    read: f32,
    rgb: [f32; 3],
    /// The numbers in an ICC profile that choose the stops of an axial or radial shading beside
    /// `rgb`, which can be the same for colors outside sRGB ([`Colors::profiled_numbers`]). Empty
    /// when they don't.
    profiled: Tints,
    /// The tint of each colorant in a space of readable inks, empty in any other space
    /// ([`Colors::ink_tints`]).
    tints: Tints,
}

impl Sample {
    /// Components for a stop, using the saved ink tints when available to avoid another evaluation.
    fn stop_components(&self, value: impl FnOnce(f32) -> Option<Tints>) -> Option<Tints> {
        if self.tints.is_empty() { value(self.read) } else { Some(self.tints.clone()) }
    }

    /// Its RGB numbers, those in its profile, then its tints.
    fn components(&self) -> impl Iterator<Item = f32> + '_ {
        self.rgb.iter().chain(&self.profiled).chain(&self.tints).copied()
    }

    /// Whether it has the color and the ink tints of `other`, within [`LEVELS`].
    fn same(&self, other: &Sample) -> bool {
        self.components().zip(other.components()).all(|(a, b)| (a - b).abs() <= LEVELS)
    }

    /// Whether it has the color of `other`, within [`LEVELS`].
    fn same_color(&self, other: &Sample) -> bool {
        self.rgb.iter().zip(&other.rgb).all(|(a, b)| (a - b).abs() <= LEVELS)
    }

    /// Whether the change from it to `other`, just beside it, is a hard one. Where the ink tints
    /// are the same, a small change of color is a step of the conversion to RGB ([`RGB_STEP`]).
    fn jumps_to(&self, other: &Sample) -> bool {
        let steps = !self.tints.is_empty() && same_tints(&self.tints, &other.tints);
        !self.same(other) && !(steps && self.rgb.iter().zip(&other.rgb).all(|(a, b)| (a - b).abs() <= RGB_STEP))
    }
}

/// Samples of `sample` along an axis: dense ones, halving each span between two where its middle
/// strays from the line between them ([`refine`]), so a sharp step between two colors, as repeated
/// stops make, is found to within [`EDGE_DEPTH`] halvings.
fn axis_samples(sample: &dyn Fn(f32) -> Option<Sample>) -> Option<Vec<Sample>> {
    const N: usize = 64;
    let mut pts: Vec<Sample> = Vec::with_capacity(N + 1);
    for i in 0..=N {
        let s = sample(i as f32 / N as f32)?;
        if let Some(last) = pts.last().cloned() {
            refine(sample, &last, &s, 0, &mut pts);
        }
        pts.push(s);
    }
    Some(pts)
}

/// Samples of `sample` between `a` and `b`, pushed onto `out` in order: the span's middle where
/// the color or an ink's tint there, or at the point [`SECOND_LOOK`] along the span, strays from
/// the line between them by more than [`LEVELS`], and the samples of each half the same way, at
/// most [`EDGE_DEPTH`] halvings deep and [`MAX_EDGE_SAMPLES`] in all. The second look finds steps
/// that repeat a whole number of times across the span, which put its ends and its middle at the
/// same place in a step.
fn refine(sample: &dyn Fn(f32) -> Option<Sample>, a: &Sample, b: &Sample, depth: u32, out: &mut Vec<Sample>) {
    if depth >= EDGE_DEPTH || out.len() >= MAX_EDGE_SAMPLES {
        return;
    }
    let on_line =
        |u: f32, c: &Sample| a.components().zip(b.components()).zip(c.components()).all(|((a, b), c)| (a + (b - a) * u - c).abs() <= LEVELS);
    let Some(c) = sample((a.offset + b.offset) / 2.0) else { return };
    if on_line(0.5, &c) && sample(a.offset + (b.offset - a.offset) * SECOND_LOOK).is_none_or(|p| on_line(SECOND_LOOK, &p)) {
        return;
    }
    refine(sample, a, &c, depth + 1, out);
    out.push(c.clone());
    refine(sample, &c, b, depth + 1, out);
}

/// The samples of `pts` (at least one) a gradient keeps as stops for the components `values`
/// gives: the first, the last, and each one that linear interpolation between its neighbouring
/// stops doesn't reproduce.
fn linear_keep<'a, V: IntoIterator<Item = &'a f32>>(pts: &'a [Sample], values: impl Fn(&'a Sample) -> V) -> Vec<usize> {
    let n = pts.len().saturating_sub(1);
    let run = |a: &Sample, b: &Sample| f64::from(b.offset - a.offset).max(1e-9);
    // Every sample dropped since the last stop is checked against the line to the next one, not
    // just its neighbours: a gentle curve (an exponential's N) looks straight between neighbours.
    // Each of them leaves a range of slopes the line may have in each component.
    let any = (f64::NEG_INFINITY, f64::INFINITY);
    let mut slopes = vec![any; pts.first().map_or(0, |p| values(p).into_iter().count())];
    let mut keep = vec![0usize];
    for w in 1..n {
        let (Some(a), Some(p), Some(b)) = (keep.last().and_then(|&k| pts.get(k)), pts.get(w), pts.get(w + 1)) else { continue };
        let mut bends = false;
        for (((range, a0), p0), b0) in slopes.iter_mut().zip(values(a)).zip(values(p)).zip(values(b)) {
            let rise = f64::from(p0 - a0);
            range.0 = range.0.max((rise - f64::from(LEVELS)) / run(a, p));
            range.1 = range.1.min((rise + f64::from(LEVELS)) / run(a, p));
            let slope = f64::from(b0 - a0) / run(a, b);
            bends |= slope < range.0 || slope > range.1;
        }
        if bends {
            keep.push(w);
            slopes.fill(any);
        }
    }
    if n > 0 {
        keep.push(n);
    }
    keep
}

/// Whether the tints of every sample of `pts` lie on the lines between `stops` (samples of the
/// same piece of the axis, in order), within [`TINT_SLACK`].
fn tints_follow(pts: &[Sample], stops: &[Sample]) -> bool {
    let mut k = 0;
    pts.iter().all(|p| {
        while stops.get(k + 2).is_some() && stops.get(k + 1).is_some_and(|b| b.offset < p.offset) {
            k += 1;
        }
        let (Some(a), Some(b)) = (stops.get(k), stops.get(k + 1)) else { return true };
        let u = (p.offset - a.offset) / (b.offset - a.offset).max(1e-9);
        a.tints.iter().zip(&b.tints).zip(&p.tints).all(|((a, b), p)| (a + (b - a) * u - p).abs() <= TINT_SLACK)
    })
}

/// Checks for a color change between stops that have the same alternate color.
fn keeps_visible_changes(samples: &[Sample], stops: &[Sample]) -> bool {
    let mut samples = samples.iter().peekable();
    for pair in stops.windows(2) {
        let [a, b] = pair else { continue };
        while let Some(sample) = samples.next_if(|sample| sample.offset < b.offset) {
            if sample.offset > a.offset && a.same_color(b) {
                let t = (sample.offset - a.offset) / (b.offset - a.offset);
                if a.rgb.into_iter().zip(b.rgb).zip(sample.rgb).any(|((a, b), value)| (a + (b - a) * t - value).abs() > LEVELS) {
                    return false;
                }
            }
        }
    }
    true
}

/// How far (in tint) a span may stray from a straight line in [`corner`].
const STRAIGHT: f32 = 1e-4;

/// The sample between `lo` and `hi` where the ink tints, straight on either side of it, turn:
/// found by halving the span while one half of it is straight and the other is not. `None` when
/// the tints are straight across the span, curve or turn more than once there, or don't `fit`
/// one stop where they turn.
fn corner(sample: &dyn Fn(f32) -> Option<Sample>, mut lo: Sample, mut hi: Sample, fits: &dyn Fn(&[f32]) -> bool) -> Option<Sample> {
    let straight = |a: &Sample, b: &Sample| -> Option<bool> {
        for u in [0.5, SECOND_LOOK] {
            let p = sample(a.offset + (b.offset - a.offset) * u)?;
            if a.tints.iter().zip(&b.tints).zip(&p.tints).any(|((a, b), p)| (a + (b - a) * u - p).abs() > STRAIGHT) {
                return Some(false);
            }
        }
        Some(true)
    };
    // A straight bracket has no turn, even if one of its samples fits a stop.
    if straight(&lo, &hi)? {
        return None;
    }
    let mut mid = sample((lo.offset + hi.offset) / 2.0)?;
    for _ in 0..2 * EDGE_DEPTH {
        match (straight(&lo, &mid)?, straight(&mid, &hi)?) {
            (false, true) => hi = mid,
            (true, false) => lo = mid,
            (true, true) => break,
            (false, false) => return None,
        }
        mid = sample((lo.offset + hi.offset) / 2.0)?;
    }
    [mid, lo, hi].iter().find(|s| fits(&s.tints)).cloned()
}

/// The stops of one piece of an axis for its ink tints: the samples of `pts` its tints bend at,
/// with each interior sample that doesn't `fit` one stop replaced by the
/// [`corner`] beside it. Two neighboring samples can stand for one turn. `None` when an end
/// doesn't fit, there is no such corner, or the tints stray from the lines between these stops.
fn ink_stops(pts: &[Sample], sample: &dyn Fn(f32) -> Option<Sample>, fits: &dyn Fn(&[f32]) -> bool) -> Option<Vec<Sample>> {
    let kept: Vec<&Sample> = linear_keep(pts, |s| &s.tints).into_iter().filter_map(|k| pts.get(k)).collect();
    let mut out: Vec<Sample> = Vec::with_capacity(kept.len());
    let mut i = 0usize;
    // The start of the preceding bracket, when its stop stands for just one sample.
    let mut previous_lo = None;
    while let Some(&s) = kept.get(i) {
        // An end has no turn beside it to search for.
        if fits(&s.tints) {
            out.push(s.clone());
            previous_lo = i.checked_sub(1).and_then(|j| kept.get(j)).map(|before| (before.offset + s.offset) / 2.0);
            i += 1;
            continue;
        }
        // Try between the middles of the spans beside this sample first.
        let (before, after) = (kept.get(i.checked_sub(1)?)?, kept.get(i + 1)?);
        let (lo, hi) = (sample((before.offset + s.offset) / 2.0)?, sample((s.offset + after.offset) / 2.0)?);
        let turn = corner(sample, lo.clone(), hi.clone(), fits);
        // Widen the bracket if no turn was found, or if a neighbor already fits because it
        // may be on the gentler side of the same turn.
        let may_share =
            |p: &Sample| turn.as_ref().is_none_or(|s| fits(&p.tints) && s.tints.iter().zip(&p.tints).all(|(a, b)| (a - b).abs() <= LEVELS));
        let join = |lo: Sample, hi: Sample, a: &Sample, b: &Sample| {
            let turn = corner(sample, lo.clone(), hi.clone(), fits)?;
            // Both kept samples must lie on the lines through the recovered turn.
            tints_follow(&[a.clone(), b.clone()], &[lo, turn.clone(), hi]).then_some(turn)
        };
        let turn = if may_share(after)
            && let Some(next) = kept.get(i + 2)
            && let Some(end) = sample((after.offset + next.offset) / 2.0)
            && let Some(joined) = join(lo.clone(), end, s, after)
        {
            i += 1;
            previous_lo = None;
            joined
        } else if may_share(before)
            && let Some(start) = previous_lo.and_then(sample)
            && let Some(joined) = join(start, hi, before, s)
        {
            // The preceding sample may already have found this turn. Replace its stop.
            out.pop()?;
            previous_lo = None;
            joined
        } else {
            previous_lo = Some(lo.offset);
            turn?
        };
        if out.last().is_some_and(|last| last.offset >= turn.offset) || kept.get(i + 1).is_some_and(|next| turn.offset >= next.offset) {
            return None;
        }
        out.push(turn);
        i += 1;
    }
    tints_follow(pts, &out).then_some(out)
}

/// The samples a gradient keeps as stops, chosen for each of the `pieces` of its axis between
/// hard color changes (`sample` takes others), and whether they keep its inks or mark where they
/// don't. In each piece, keep the samples its color bends at, in sRGB or in its profile, when each
/// `fits` one stop and the ink tints run straight between them too. Otherwise keep those its ink
/// tints bend at, when possible ([`ink_stops`]). When neither holds, keep the samples its color
/// bends at: one that doesn't fit becomes an RGB stop, and when each fits, the tints between them
/// are lost (the returned flag is false).
fn stop_samples(pieces: &[Vec<Sample>], sample: &dyn Fn(f32) -> Option<Sample>, fits: &dyn Fn(&[f32]) -> bool) -> (Vec<Sample>, bool) {
    let mut out = vec![];
    let mut exact = true;
    for piece in pieces {
        let bends = linear_keep(piece, |s| s.rgb.iter().chain(&s.profiled));
        let look: Vec<Sample> = bends.into_iter().filter_map(|k| piece.get(k).cloned()).collect();
        let all_fit = look.iter().all(|s| fits(&s.tints));
        if all_fit && tints_follow(piece, &look) {
            out.extend(look);
        } else if let Some(inks) = ink_stops(piece, sample, fits)
            && keeps_visible_changes(piece, &inks)
        {
            out.extend(inks);
        } else {
            out.extend(look);
            exact &= !all_fit;
        }
    }
    (out, exact)
}

/// Samples along a function-based shading's axis; a colour change between two of them is found
/// by halving the interval.
const FUNCTION_SAMPLES: usize = 4096;
/// How often an interval between two samples is halved to find the change in it.
const HALVINGS: usize = 24;
/// The most stops a function-based shading becomes: past it, it has no gradient.
const MAX_FUNCTION_STOPS: usize = 2048;
/// Grid points per side, sampling a function-based shading's domain (to tell along which axis its
/// colour changes, or to average it).
const FUNCTION_GRID: usize = 16;
/// Samples across the axis a function-based shading's colour changes along, through the middle
/// of its domain, that must all be one colour (what the grid can't tell from a periodic one).
const FUNCTION_ACROSS: usize = 256;
/// The function evaluations function-based shadings may take in one import, together: a file
/// can fill any number of paths with them, each a function of any length.
pub(crate) const MAX_FUNCTION_EVALUATIONS: usize = 200_000;
/// Optional tint searches can refine up to one gradient's worth of hard changes per import.
const MAX_TINT_SEARCH_EVALUATIONS: usize = MAX_FUNCTION_STOPS / 2 * HALVINGS;
/// What averaging a function-based shading takes ([`function_average`]).
const AVERAGE_EVALUATIONS: usize = (FUNCTION_GRID + 1) * (FUNCTION_GRID + 1);

/// The function evaluations function-based shadings took (tests; imports read on threads of
/// their own, so tests that count hold `tests_import_fidelity::SHADINGS`).
#[cfg(test)]
pub(crate) static EVALUATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The function evaluations function-based shadings may take in one import (tests).
#[cfg(any(test, feature = "read-count"))]
pub fn function_evaluation_limit() -> usize {
    MAX_FUNCTION_EVALUATIONS
}

/// What is left of one import's function evaluations ([`MAX_FUNCTION_EVALUATIONS`]).
pub(crate) struct FunctionBudget {
    left: std::cell::Cell<usize>,
    tint_search_left: std::cell::Cell<usize>,
    /// The evaluations taken (tests).
    #[cfg(any(test, feature = "read-count"))]
    taken: std::cell::Cell<usize>,
}

impl FunctionBudget {
    pub(crate) fn new() -> Self {
        Self {
            left: std::cell::Cell::new(MAX_FUNCTION_EVALUATIONS),
            tint_search_left: std::cell::Cell::new(MAX_TINT_SEARCH_EVALUATIONS),
            #[cfg(any(test, feature = "read-count"))]
            taken: std::cell::Cell::new(0),
        }
    }

    /// Whether repeating the evaluations this reading took fits within the import's budget.
    pub(crate) fn can_read_again(&self) -> bool {
        self.left.get() >= MAX_FUNCTION_EVALUATIONS.div_ceil(2) && self.tint_search_left.get() >= MAX_TINT_SEARCH_EVALUATIONS.div_ceil(2)
    }

    fn reserve_tint_search(&self, evaluations: usize, reserve: usize) -> bool {
        let Some(left) = self.tint_search_left.get().checked_sub(evaluations) else { return false };
        if self.left.get() <= reserve + evaluations {
            return false;
        }
        self.tint_search_left.set(left);
        true
    }

    /// Take one evaluation, leaving at least `reserve`: `false` when there isn't one.
    fn take(&self, reserve: usize) -> bool {
        let left = self.left.get();
        if left <= reserve {
            return false;
        }
        self.left.set(left - 1);
        #[cfg(test)]
        EVALUATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        #[cfg(any(test, feature = "read-count"))]
        self.taken.set(self.taken.get().saturating_add(1));
        true
    }

    /// The evaluations taken from it since the last call (tests).
    #[cfg(any(test, feature = "read-count"))]
    pub(crate) fn take_spent(&self) -> usize {
        self.taken.take()
    }
}

/// What a function-based shading comes in as ([`function_paint`]).
pub(crate) enum FunctionPaint {
    /// Its color changes along one axis (a linear gradient) or around the origin (a conic one).
    Gradient(Box<GradientPaint>),
    /// It has no gradient: the colour it averages to.
    Average(Color),
    /// Its function can't be read, or the import's budget is spent.
    Unread,
}

/// Function-based shading `sp` as a gradient, else its average colour, its function evaluated
/// within `budget` (a gradient leaves enough of it to average another shading). `None` for other
/// shadings.
pub(crate) fn function_paint(
    sp: &ShadingPattern,
    colors: &mut Colors<'_>,
    inks: Option<&[String]>,
    budget: &FunctionBudget,
) -> Option<FunctionPaint> {
    if !matches!(sp.shading.shading_type.as_ref(), ShadingType::FunctionBased { .. }) {
        return None;
    }
    let gradient = function_gradient(sp, colors, inks, budget)
        .or_else(|| function_sweep(sp, colors, inks, budget))
        .or_else(|| function_diamond(sp, colors, inks, budget));
    Some(match gradient {
        Some(g) => FunctionPaint::Gradient(Box::new(g)),
        None => match function_average(sp, budget) {
            Some(rgb) => {
                let cs = &sp.shading.color_space;
                let space = colors.find_space(cs, cs.components(), inks);
                FunctionPaint::Average(colors.interpreted(space, &[], rgb))
            }
            None => FunctionPaint::Unread,
        },
    })
}

/// RGB colours closer than this in every component are the same colour.
fn same_rgb(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(p, q)| (p - q).abs() <= LEVELS)
}

/// A function-based shading's function and its domain (`[x0, x1, y0, y1]`, finite and not
/// empty); `None` for other shadings.
fn function_domain(sp: &ShadingPattern) -> Option<(&ShadingFunction, [f32; 4])> {
    let ShadingType::FunctionBased { domain, function, .. } = sp.shading.shading_type.as_ref() else { return None };
    let [x0, x1, y0, y1] = *domain;
    (domain.iter().all(|v| v.is_finite()) && x1 > x0 && y1 > y0).then_some((function, *domain))
}

/// The value of function-based shading function `function` at point (`x`, `y`) of its domain, one
/// evaluation of `budget` leaving `reserve`.
fn function_value(function: &ShadingFunction, x: f32, y: f32, budget: &FunctionBudget, reserve: usize) -> Option<smallvec::SmallVec<[f32; 4]>> {
    budget.take(reserve).then(|| function.eval(&smallvec::smallvec![x, y]))?
}

/// The RGB of function-based shading `sp` (its function `function`) at point (`x`, `y`) of its
/// domain, as [`function_value`].
fn function_rgb(sp: &ShadingPattern, function: &ShadingFunction, x: f32, y: f32, budget: &FunctionBudget, reserve: usize) -> Option<[f32; 3]> {
    let [r, g, b, _] = sp.shading.color_space.to_rgba(&function_value(function, x, y, budget, reserve)?, 1.0, false).components();
    Some([r, g, b])
}

/// Whether two samples have the same ink tints, within [`LEVELS`].
fn same_tints(a: &[f32], b: &[f32]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= LEVELS)
}

/// Read the color and ink tints at a point in the domain with one function evaluation.
/// The first sample also identifies the color space.
fn geometry_sample<'a>(
    sp: &'a ShadingPattern,
    function: &'a ShadingFunction,
    colors: &'a mut Colors<'_>,
    inks: Option<&'a [String]>,
    budget: &'a FunctionBudget,
) -> impl FnMut(f32, f32) -> Option<([f32; 3], Tints)> + 'a {
    let cs = &sp.shading.color_space;
    let mut space = None;
    move |x, y| {
        let v = function_value(function, x, y, budget, AVERAGE_EVALUATIONS)?;
        let space = *space.get_or_insert_with(|| colors.find_space(cs, v.len(), inks));
        let [r, g, b, _] = cs.to_rgba(&v, 1.0, false).components();
        Some(([r, g, b], colors.ink_tints(space, &v)))
    }
}

/// Where grid point `i` (of [`FUNCTION_GRID`] + 1) falls across a domain, 0..1: off round
/// fractions, where a periodic function would line up with the grid.
fn grid_at(i: usize) -> f32 {
    (i as f32 + 0.37) / (FUNCTION_GRID as f32 + 1.0)
}

/// A function-based shading (type 1) whose color changes along one axis of its domain only (how
/// a browser writes a repeating linear gradient) as a linear gradient across its domain: stops
/// sampled along that axis, each hard color change two stops at one offset. One color all over
/// runs along the axis its ink tints change along ([`tint_axes`]). Ink tints that change across
/// the chosen axis are noted as lost. `None` when the color changes along both axes, would take
/// more than [`MAX_FUNCTION_STOPS`] stops, or `budget` runs out (leaving [`AVERAGE_EVALUATIONS`]
/// for [`function_average`]).
fn function_gradient(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>, budget: &FunctionBudget) -> Option<GradientPaint> {
    let ShadingType::FunctionBased { matrix, .. } = sp.shading.shading_type.as_ref() else { return None };
    let (function, [x0, x1, y0, y1]) = function_domain(sp)?;
    let rgb = |x: f32, y: f32| function_rgb(sp, function, x, y, budget, AVERAGE_EVALUATIONS);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let grid: Vec<Vec<[f32; 3]>> = (0..=FUNCTION_GRID)
        .map(|j| (0..=FUNCTION_GRID).map(|i| rgb(lerp(x0, x1, grid_at(i)), lerp(y0, y1, grid_at(j)))).collect())
        .collect::<Option<_>>()?;
    let first = grid.first()?;
    // Each row as the first: the colour may change along x only. Each row one colour: along y.
    let along_x = grid.iter().all(|row| row.iter().zip(first).all(|(a, b)| same_rgb(*a, *b)));
    let along_y = grid.iter().all(|row| row.first().is_some_and(|c0| row.iter().all(|c| same_rgb(*c, *c0))));
    // The grid can miss a change that repeats in step with it: across the middle of the domain,
    // densely, the colour must not change along the other axis. Both left (a grid of one colour),
    // the axis it changes along is the one, if any, it changes along there.
    let steady = |x_axis: bool| -> Option<bool> {
        let at = |k: usize| k as f32 / FUNCTION_ACROSS as f32;
        let probe = |k: usize| if x_axis { rgb(lerp(x0, x1, at(k)), lerp(y0, y1, 0.5)) } else { rgb(lerp(x0, x1, 0.5), lerp(y0, y1, at(k))) };
        let c0 = probe(0)?;
        for k in 1..=FUNCTION_ACROSS {
            if !same_rgb(probe(k)?, c0) {
                return Some(false);
            }
        }
        Some(true)
    };
    let along_x = match (along_x, along_y) {
        (false, false) => return None,
        (true, false) if steady(false)? => Some(true),
        (false, true) if steady(true)? => Some(false),
        (true, true) if steady(false)? => None,
        (true, true) if steady(true)? => Some(false),
        _ => return None,
    };
    let (tints_x, tints_y) = tint_axes(sp, colors, inks, budget)?;
    // One color on the grid: choose the inks' axis if the color is steady across it too.
    let along_x = match along_x {
        Some(axis) => axis,
        None if !tints_x && tints_y && steady(true)? => false,
        None => true,
    };
    let lost_tints = if along_x { !tints_x } else { !tints_y };
    let point = |s: f32| if along_x { (lerp(x0, x1, s), lerp(y0, y1, 0.5)) } else { (lerp(x0, x1, 0.5), lerp(y0, y1, s)) };
    let (out, stop_loss) = function_stops(sp, function, colors, inks, budget, &point, false)?;
    let p = |s: f32| {
        let (x, y) = point(s);
        Point::new(x as f64, y as f64)
    };
    let mut geom = GradientGeom { start: p(0.0), end: p(1.0), aspect: 1.0, focal: None };
    geom.transform(sp.matrix * *matrix, GradientKind::Linear);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Linear, out));
    g.geom = Some(geom);
    // It paints only over its domain ([`extend_clip`]).
    colors.lost_tints |= lost_tints || stop_loss;
    Some(g)
}

/// Whether the ink tints of function-based shading `sp` can be described along the x and y axes
/// respectively (constant across the other axis). Both are true for a space without readable
/// inks. `None` when `budget` runs out (leaving [`AVERAGE_EVALUATIONS`]).
fn tint_axes(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>, budget: &FunctionBudget) -> Option<(bool, bool)> {
    let (function, [x0, x1, y0, y1]) = function_domain(sp)?;
    let value = |x: f32, y: f32| function_value(function, x0 + (x1 - x0) * x, y0 + (y1 - y0) * y, budget, AVERAGE_EVALUATIONS);
    let first_value = value(grid_at(0), grid_at(0))?;
    let space = colors.find_space(&sp.shading.color_space, first_value.len(), inks);
    if colors.ink_tints(space, &first_value).is_empty() {
        return Some((true, true));
    }
    let tints = |x, y| Some(colors.ink_tints(space, &value(x, y)?));
    let (mut along_x, mut along_y) = (true, true);
    let mut first: Vec<Tints> = vec![];
    for j in 0..=FUNCTION_GRID {
        let row = (0..=FUNCTION_GRID).map(|i| tints(grid_at(i), grid_at(j))).collect::<Option<Vec<_>>>()?;
        along_y &= row.first().is_some_and(|t0| row.iter().all(|t| same_tints(t, t0)));
        along_x &= row.iter().zip(&first).all(|(a, b)| same_tints(a, b));
        if j == 0 {
            first = row;
        }
    }
    // The grid can miss a periodic change. Check the middle of the domain densely too.
    let steady = |x_axis: bool| -> Option<bool> {
        let probe = |k: usize| {
            let s = k as f32 / FUNCTION_ACROSS as f32;
            if x_axis { tints(s, 0.5) } else { tints(0.5, s) }
        };
        let first = probe(0)?;
        for k in 1..=FUNCTION_ACROSS {
            if !same_tints(&probe(k)?, &first) {
                return Some(false);
            }
        }
        Some(true)
    };
    Some((along_x && steady(false)?, along_y && steady(true)?))
}

/// A function-based shading (type 1) whose color turns around the origin of its space and stays
/// the same along each ray from it (how a conic gradient is written: a function of the angle,
/// ISO 32000-1 8.7.4.5.2, as the calculator function's `atan` gives it, 7.10.5) as a conic
/// gradient, its vector along the space's x axis and its sweep towards its y axis: stops sampled
/// around the origin, as [`function_stops`] samples them. When the origin lies outside the domain
/// (a conic whose center is off the painted area), the stops are read across the turns the domain
/// shows, and the colors there extend to the rest of the sweep. Where that gives no gradient, an edge
/// of the domain next to the origin is taken as running through it ([`without_slivers`]). The colors
/// beside the y axis don't count, where the function can have one angle ([`BESIDE_AXIS`]). Ink tints
/// that change along a ray are noted as lost. `None` when the color changes along a ray or doesn't
/// change from ray to ray, the stops would be more than [`MAX_FUNCTION_STOPS`], or `budget` runs out
/// (leaving [`AVERAGE_EVALUATIONS`] for [`function_average`]).
fn function_sweep(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>, budget: &FunctionBudget) -> Option<GradientPaint> {
    let (_, domain) = function_domain(sp)?;
    if let Some(g) = sweep_over(sp, domain, None, colors, inks, budget) {
        return Some(g);
    }
    let ShadingType::FunctionBased { matrix, .. } = sp.shading.shading_type.as_ref() else { return None };
    let to_page = sp.matrix * *matrix;
    let det = to_page.determinant();
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let cutoffs = strip_widths(to_page, SLIVER);
    let without = without_slivers(domain, cutoffs);
    if without == domain { None } else { sweep_over(sp, without, Some(cutoffs), colors, inks, budget) }
}

/// How wide, along x and along y, the strips beside the y axis and beside the x axis of a shading's space are that
/// `to_page` makes `width` points wide.
fn strip_widths(to_page: craft_geom::Affine, width: f32) -> [f32; 2] {
    let [a, b, c, d, ..] = to_page.as_coeffs();
    let det = to_page.determinant().abs();
    // The scale across a strip is the area scale divided by the scale along it.
    [c.hypot(d), a.hypot(b)].map(|along| (f64::from(width) * along / det) as f32)
}

/// [`function_sweep`] read over `domain`, the shading's own or one without its slivers. `cutoffs` are the widths along x
/// and y up to which a strip counts as a sliver, for a domain without them: each test ray is also read close to the origin
/// ([`CLOSE_TO_ORIGIN`]) there, except within those widths of the axes.
fn sweep_over(
    sp: &ShadingPattern,
    domain: [f32; 4],
    cutoffs: Option<[f32; 2]>,
    colors: &mut Colors<'_>,
    inks: Option<&[String]>,
    budget: &FunctionBudget,
) -> Option<GradientPaint> {
    use std::f32::consts::TAU;
    let ShadingType::FunctionBased { matrix, function, .. } = sp.shading.shading_type.as_ref() else { return None };
    let [x0, x1, y0, y1] = domain;
    let mut sample = geometry_sample(sp, function, colors, inks, budget);
    let around = x0 < 0.0 && x1 > 0.0 && y0 < 0.0 && y1 > 0.0;
    // The angles the domain shows: once around, ending just before the seam (where the angle
    // starts again at 0), or those its corners span seen from outside it.
    let (a0, a1) = if around { (0.0, TAU * (1.0 - SWEEP_SEAM)) } else { seen_angles(domain)? };
    // Around the origin, the circle each ray is read from, well inside the domain.
    let inner = 0.25 * (-x0).min(x1).min(-y0).min(y1);
    // Where the ray at angle `a` runs through the domain (from that circle around the origin).
    let ray = |a: f32| ray_in_domain(a, domain).map(|(near, far)| if around { (inner, far) } else { (near, far) });
    // Where the function can have one angle of its own. A domain that ends there has rays that lie in it
    // as a whole, and their colors count.
    let strip = BESIDE_AXIS.min(strip_widths(sp.matrix * *matrix, WIDEST_BESIDE_AXIS)[0]);
    let beside = if domain.iter().all(|v| *v == 0.0 || v.abs() > strip) { strip } else { 0.0 };
    // Along each test ray (off round angles), the color near where it enters the domain, halfway
    // through and near where it leaves is the same. A point beside the y axis is read where the ray
    // leaves that strip. Around the origin, the first is on the circle. Outside, it is a little way in,
    // off the origin when the domain's edge runs through it.
    let mut first = None;
    let mut turns = false;
    let mut lost_tints = false;
    let enter = if around { 0.0 } else { 0.05 };
    for i in 0..=FUNCTION_GRID {
        let a = a0 + (a1 - a0) * grid_at(i);
        let (dx, dy) = (a.cos(), a.sin());
        let (near, far) = ray(a)?;
        let at = |f: f32| near + (far - near) * f;
        let apart = |r: &f32, [w, h]: [f32; 2]| (r * dx).abs() > w.max(strip) && (r * dy).abs() > h;
        let close = CLOSE_TO_ORIGIN.map(at).into_iter().filter(|r| cutoffs.is_some_and(|c| apart(r, c)));
        // Around the origin, the stops are read at the last of the first four.
        let along = [at(enter), at(0.5), at(0.9), 0.25 * far].into_iter().take(if around { 4 } else { 3 }).chain(close);
        let mut entered: Option<([f32; 3], Tints)> = None;
        let clear = beside / dx.abs().max(f32::MIN_POSITIVE);
        for r in along.map(|r| r.max(clear)).filter(|r| *r <= far) {
            let (rgb, tints) = sample(r * dx, r * dy)?;
            let Some((c, entered_tints)) = &entered else {
                entered = Some((rgb, tints));
                continue;
            };
            if !same_rgb(rgb, *c) {
                return None;
            }
            lost_tints |= !same_tints(entered_tints, &tints);
        }
        // A ray into a low strip under or over the origin can lie beside the y axis as a whole.
        let Some((c, _)) = entered else { continue };
        match first {
            None => first = Some(c),
            Some(f) => turns |= !same_rgb(f, c),
        }
    }
    drop(sample);
    if !turns {
        return None;
    }
    // The stops of turns `from..to` (as fractions of a turn from the space's x axis; `angle` gives
    // the angle of a turn), read halfway through the domain, or a quarter of the way to its edge
    // around the origin, and beyond the strip beside the y axis where the domain reaches that far;
    // `by_color` as for [`function_stops`].
    let mut read = |from: f32, to: f32, angle: &dyn Fn(f32) -> f32, by_color: bool| -> Option<(Vec<GradientStop>, bool)> {
        let point = |s: f32| {
            let a = angle(from + (to - from) * s);
            let (near, far) = ray(a).unwrap_or((0.0, 0.0));
            let r = if around { 0.25 * far } else { (near + far) / 2.0 };
            let r = r.max((beside / a.cos().abs().max(f32::MIN_POSITIVE)).min(0.95 * far));
            (r * a.cos(), r * a.sin())
        };
        let (mut stops, loss) = function_stops(sp, function, colors, inks, budget, &point, by_color)?;
        for s in &mut stops {
            s.offset = from + (to - from) * s.offset;
        }
        Some((stops, loss))
    };
    let (out, stop_loss) = if around {
        read(0.0, 1.0 - SWEEP_SEAM, &|t| t * TAU, false)?
    } else {
        let t0 = (a0 / TAU).rem_euclid(1.0);
        let t1 = t0 + (a1 - a0) / TAU;
        let angle = |t: f32| a0 + (t - t0) * TAU;
        if t1 <= 1.0 {
            read(t0, t1, &angle, false)?
        } else {
            // The turns it shows run on past the seam: those after it first, then those before.
            let (mut out, after_loss) = read(0.0, t1 - 1.0, &|t| angle(t + 1.0), false)?;
            let (before, before_loss) = read(t0, 1.0 - SWEEP_SEAM, &angle, false)?;
            out.extend(before);
            if out.len() > MAX_FUNCTION_STOPS {
                // Together they are too many: read both by color alone.
                (out, _) = read(0.0, t1 - 1.0, &|t| angle(t + 1.0), true)?;
                out.extend(read(t0, 1.0 - SWEEP_SEAM, &angle, true)?.0);
                (out, true)
            } else {
                (out, after_loss || before_loss)
            }
        }
    };
    if out.len() > MAX_FUNCTION_STOPS {
        return None;
    }
    let mut geom = GradientGeom { start: Point::ZERO, end: Point::new(1.0, 0.0), aspect: 1.0, focal: None };
    geom.transform(sp.matrix * *matrix, GradientKind::Conic);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Conic, out));
    g.geom = Some(geom);
    // It paints only over its domain ([`extend_clip`]).
    colors.lost_tints |= lost_tints || stop_loss;
    Some(g)
}

/// A function-based shading (type 1) whose domain holds the origin of its space and whose color
/// is the same along each square about it with corners on the axes (a function of `abs(x) +
/// abs(y)`, as a calculator function gives it, ISO 32000-1 7.10.5) as a diamond gradient, its
/// vector along the space's x axis to the corner of the largest such square the domain reaches
/// (through the domain's farthest corner): stops sampled from the origin out to that corner, as
/// [`function_stops`] samples them. Ink tints that change along a square are noted as lost.
/// `None` when the domain does not hold the origin, the color differs between grid points on one
/// square or doesn't change from square to square, the stops would be more than
/// [`MAX_FUNCTION_STOPS`], or `budget` runs out (leaving [`AVERAGE_EVALUATIONS`] for
/// [`function_average`]).
fn function_diamond(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>, budget: &FunctionBudget) -> Option<GradientPaint> {
    let ShadingType::FunctionBased { matrix, .. } = sp.shading.shading_type.as_ref() else { return None };
    let (function, domain) = function_domain(sp)?;
    let [x0, x1, y0, y1] = domain;
    if !(x0 < 0.0 && x1 > 0.0 && y0 < 0.0 && y1 > 0.0) {
        return None;
    }
    let mut sample = geometry_sample(sp, function, colors, inks, budget);
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    // The farthest corner of the domain, and a point on each square up to it inside the domain:
    // along the x axis toward that corner, then up its side.
    let (fx, fy) = (if x1 >= -x0 { x1 } else { x0 }, if y1 >= -y0 { y1 } else { y0 });
    let reach = fx.abs() + fy.abs();
    let on_square = |level: f32| {
        let x = level.clamp(0.0, fx.abs());
        (x.copysign(fx), (level - x).clamp(0.0, fy.abs()).copysign(fy))
    };
    // Each grid point has the color of that point on its square, and the color changes from
    // square to square.
    let mut turns = false;
    let mut lost_tints = false;
    let (origin, _) = sample(0.0, 0.0)?;
    for j in 0..=FUNCTION_GRID {
        for i in 0..=FUNCTION_GRID {
            let (x, y) = (lerp(x0, x1, grid_at(i)), lerp(y0, y1, grid_at(j)));
            let (sx, sy) = on_square(x.abs() + y.abs());
            let (on_path, tints) = sample(sx, sy)?;
            let (rgb, other) = sample(x, y)?;
            if !same_rgb(rgb, on_path) {
                return None;
            }
            lost_tints |= !same_tints(&tints, &other);
            turns |= !same_rgb(on_path, origin);
        }
    }
    drop(sample);
    if !turns {
        return None;
    }
    let (out, stop_loss) = function_stops(sp, function, colors, inks, budget, &|s: f32| on_square(s * reach), false)?;
    let mut geom = GradientGeom { start: Point::ZERO, end: Point::new(f64::from(reach), 0.0), aspect: 1.0, focal: None };
    geom.transform(sp.matrix * *matrix, GradientKind::Diamond);
    let mut g = GradientPaint::new(Gradient::new(GradientKind::Diamond, out));
    g.geom = Some(geom);
    // It paints only over its domain ([`extend_clip`]).
    colors.lost_tints |= lost_tints || stop_loss;
    Some(g)
}

/// How far short of a whole turn [`function_sweep`] reads the last stop: just before the seam.
const SWEEP_SEAM: f32 = 1e-4;

/// How near the origin [`function_sweep`] takes an edge of the domain as running through it, in points of
/// the page, or of the cell of the tiling pattern that the shading is in (the size the pattern is placed at
/// is not taken into account). The strip between them is a rounding error of the file or the end of one
/// part of a divided path. A function of the angle can have a color of its own next to the axes, so
/// the colors along a ray in a strip that narrow can all differ.
const SLIVER: f32 = 1e-2;

/// How far from the y axis [`function_sweep`] leaves colors out, in units of the shading's space. PDF export writes one
/// angle for all the points within 0.0001 of that axis, where a division has no result. On the page the strip is no wider
/// than [`WIDEST_BESIDE_AXIS`].
const BESIDE_AXIS: f32 = 1.05e-4;

/// The widest strip on each side of the y axis whose colors [`function_sweep`] leaves out, in the points that [`SLIVER`]
/// is in. The colors of a wider one show.
const WIDEST_BESIDE_AXIS: f32 = 0.1;

/// Where [`function_sweep`] also compares the colors along a ray in a domain without its slivers, as fractions of the way
/// across the domain: art around the origin can end before the first of the other points, a twentieth of the way out.
const CLOSE_TO_ORIGIN: [f32; 3] = [0.0125, 0.003, 0.0008];

/// Move each domain edge onto the origin if its offset is below the cutoff along that axis and a hundredth of the
/// domain size along it.
fn without_slivers([x0, x1, y0, y1]: [f32; 4], [x_cutoff, y_cutoff]: [f32; 2]) -> [f32; 4] {
    let moved = |v: f32, cutoff: f32, size: f32| if v.abs() < cutoff.min(size * 0.01) { 0.0 } else { v };
    [moved(x0, x_cutoff, x1 - x0), moved(x1, x_cutoff, x1 - x0), moved(y0, y_cutoff, y1 - y0), moved(y1, y_cutoff, y1 - y0)]
}

/// The angles (radians, the first the smaller, less than half a turn apart) at which rays from the
/// origin cross domain `[x0, x1, y0, y1]`, which does not hold the origin, kept a little inside the
/// angles of its corners; `None` when the domain shows no angles.
fn seen_angles([x0, x1, y0, y1]: [f32; 4]) -> Option<(f32, f32)> {
    use std::f32::consts::{PI, TAU};
    let mid = ((y0 + y1) / 2.0).atan2((x0 + x1) / 2.0);
    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
        // A corner on the origin has no angle.
        if x.hypot(y) > 1e-6 {
            let r = (y.atan2(x) - mid + PI).rem_euclid(TAU) - PI;
            (lo, hi) = (lo.min(r), hi.max(r));
        }
    }
    let margin = (hi - lo) * 0.01;
    (hi - lo > 1e-4 && (hi - lo).is_finite()).then_some((mid + lo + margin, mid + hi - margin))
}

/// Where the ray from the origin at angle `a` (radians) runs through domain `[x0, x1, y0, y1]`:
/// its distances from the origin where it enters (0 when the domain holds the origin) and
/// leaves; `None` when it misses the domain.
fn ray_in_domain(a: f32, [x0, x1, y0, y1]: [f32; 4]) -> Option<(f32, f32)> {
    let (mut near, mut far) = (0.0f32, f32::INFINITY);
    for (d, lo, hi) in [(a.cos(), x0, x1), (a.sin(), y0, y1)] {
        if d.abs() < 1e-6 {
            if lo > 0.0 || hi < 0.0 {
                return None;
            }
            continue;
        }
        let (t0, t1) = (lo / d, hi / d);
        (near, far) = (near.max(t0.min(t1)), far.min(t0.max(t1)));
    }
    (far > near && far.is_finite()).then_some((near, far))
}

/// The stops of a function-based shading's function `function` read along `point` (0..1 to a
/// point of the domain): sampled at [`FUNCTION_SAMPLES`] even steps, each hard color change two
/// stops at one offset, and the samples between stops left out as [`stop_samples`] does. The
/// flag says whether ink tints are lost between stops: the stops are chosen by color alone when
/// the tints need more than [`MAX_FUNCTION_STOPS`] stops or more evaluations than there are
/// (`by_color`: from the start). `None` when the color alone needs more stops, or `budget` runs
/// out (leaving [`AVERAGE_EVALUATIONS`]).
fn function_stops(
    sp: &ShadingPattern,
    function: &ShadingFunction,
    colors: &mut Colors<'_>,
    inks: Option<&[String]>,
    budget: &FunctionBudget,
    point: &dyn Fn(f32) -> (f32, f32),
    by_color: bool,
) -> Option<(Vec<GradientStop>, bool)> {
    // A color in the shading's own model.
    let value = |s: f32| {
        let (x, y) = point(s);
        function_value(function, x, y, budget, AVERAGE_EVALUATIONS)
    };
    let cs = &sp.shading.color_space;
    let first = value(0.0)?;
    let space = colors.find_space(cs, first.len(), inks);
    let seen = std::cell::RefCell::new(colors.ink_tints(space, &first));
    let readable_inks = !seen.borrow().is_empty();
    let sample = |s: f32| -> Option<Sample> {
        let v = value(s)?;
        let [r, g, b, _] = cs.to_rgba(&v, 1.0, false).components();
        let tints = colors.ink_tints(space, &v);
        // Keep inks seen even at samples that do not become stops.
        for (seen, tint) in seen.borrow_mut().iter_mut().zip(&tints) {
            *seen = seen.max(*tint);
        }
        Some(Sample { offset: s, read: s, rgb: [r, g, b], profiled: Tints::new(), tints })
    };
    let (pieces, mut lost_tints) = function_pieces(&sample, budget, by_color)?;
    let mut kept = vec![];
    if !lost_tints {
        let exact;
        let tint_sample = |s| budget.reserve_tint_search(1, AVERAGE_EVALUATIONS).then(|| sample(s)).flatten();
        (kept, exact) = stop_samples(&pieces, &tint_sample, &|tints| colors.fits_one_stop(space, tints));
        lost_tints = !exact;
        if readable_inks && (kept.len() > MAX_FUNCTION_STOPS || budget.left.get() <= AVERAGE_EVALUATIONS) {
            (kept, lost_tints) = (vec![], true);
        }
    }
    if kept.is_empty() {
        kept = color_samples(&pieces);
    }
    colors.mark_inks(space, &seen.borrow());
    if kept.len() > MAX_FUNCTION_STOPS {
        return None;
    }
    colors.count(space);
    let stop = |s: &Sample| shading_stop(colors, space, s.stop_components(value).as_deref(), s.offset, s.rgb);
    Some((kept.iter().map(stop).collect(), lost_tints))
}

/// The samples to keep of `pieces` for their color alone: pieces of one color where they meet are
/// one, and each keeps the samples its color turns at.
fn color_samples(pieces: &[Vec<Sample>]) -> Vec<Sample> {
    let mut joined: Vec<Vec<Sample>> = vec![];
    for piece in pieces {
        match (joined.last_mut(), piece.split_first()) {
            (Some(before), Some((first, rest))) if before.last().is_some_and(|s| s.same_color(first)) => before.extend_from_slice(rest),
            _ => joined.push(piece.clone()),
        }
    }
    joined.iter().flat_map(|piece| linear_keep(piece, |s| &s.rgb).into_iter().filter_map(|k| piece.get(k).cloned())).collect()
}

/// Halve the interval from `lo` to `hi` while it holds a change (of color only with `by_color`):
/// one that stays as it closes is a hard change (a smooth one fades out).
fn halve(sample: &dyn Fn(f32) -> Option<Sample>, lo: &Sample, hi: &Sample, by_color: bool) -> Option<(Sample, Sample)> {
    let (mut lo, mut hi) = (lo.clone(), hi.clone());
    for _ in 0..HALVINGS {
        let mid = sample((lo.offset + hi.offset) / 2.0)?;
        if if by_color { lo.same_color(&mid) } else { lo.same(&mid) } {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    Some((lo, hi))
}

/// Read the pieces of an axis between hard changes of its color and, unless `by_color`, of its ink
/// tints. Those of the tints alone are left out from where they are past the stop limit, or from
/// where the budget cannot cover them alongside the remaining color samples; the flag says
/// whether any may be. It stops early where the color alone passes the limit.
fn function_pieces(sample: &dyn Fn(f32) -> Option<Sample>, budget: &FunctionBudget, mut by_color: bool) -> Option<(Vec<Vec<Sample>>, bool)> {
    let mut last = sample(0.0)?;
    let mut pieces: Vec<Vec<Sample>> = vec![vec![last.clone()]];
    // The stops at hard changes of color, and at those of the tints alone.
    let (mut stops, mut tint_stops) = (1, 0);
    for k in 1..=FUNCTION_SAMPLES {
        let s = sample(k as f32 / FUNCTION_SAMPLES as f32)?;
        let color_changes = !last.same_color(&s);
        let tint_changes = !same_tints(&last.tints, &s.tints);
        let reserve = AVERAGE_EVALUATIONS + 2 * (FUNCTION_SAMPLES - k);
        let spare = || stops + tint_stops <= MAX_FUNCTION_STOPS && budget.reserve_tint_search(HALVINGS, reserve + HALVINGS);
        let mixed_near_limit = color_changes && !last.tints.is_empty() && budget.left.get() <= reserve + 2 * HALVINGS;
        if mixed_near_limit || tint_changes && !by_color && !color_changes && !spare() {
            by_color = true;
        }
        if color_changes || !by_color && tint_changes {
            let (mut lo, mut hi) = halve(sample, &last, &s, by_color)?;
            if color_changes && !by_color && lo.same_color(&hi) {
                // A tint change can precede a visible edge. Keep the color search even if the
                // allowance for separate tint searches runs out.
                by_color = !spare();
                let (a, b) = halve(sample, &last, &s, true)?;
                if by_color || !a.same_color(&b) && a.jumps_to(&b) {
                    (lo, hi) = (a, b);
                }
            }
            if !(by_color && lo.same_color(&hi)) && lo.jumps_to(&hi) {
                *(if lo.same_color(&hi) { &mut tint_stops } else { &mut stops }) += 2;
                let edge = (lo.offset + hi.offset) / 2.0;
                (lo.offset, hi.offset) = (edge, edge);
                pieces.last_mut()?.push(lo);
                pieces.push(vec![hi]);
            }
        }
        pieces.last_mut()?.push(s.clone());
        last = s;
        if stops > MAX_FUNCTION_STOPS {
            return Some((pieces, true));
        }
    }
    Some((pieces, by_color || stops + tint_stops > MAX_FUNCTION_STOPS))
}

#[cfg(test)]
#[test]
fn visible_color_edges_do_not_use_the_tint_search_allowance() {
    let sample = |offset: f32| {
        let t = if offset >= 0.5 { 1.0 } else { 0.0 };
        Some(Sample { offset, read: offset, rgb: [t; 3], profiled: Tints::new(), tints: smallvec::smallvec![t, 1.0 - t] })
    };
    let budget = FunctionBudget::new();
    budget.tint_search_left.set(0);
    let (pieces, lost_tints) = function_pieces(&sample, &budget, false).unwrap();
    assert_eq!(pieces.len(), 2);
    assert!(!lost_tints);
}

#[cfg(test)]
#[test]
fn a_tight_budget_prioritizes_the_visible_edge_of_a_mixed_span() {
    let tint_edge = 1.0 - 0.75 / FUNCTION_SAMPLES as f32;
    let color_edge = 1.0 - 0.25 / FUNCTION_SAMPLES as f32;
    for tint_returns in [false, true] {
        let budget = FunctionBudget::new();
        budget.left.set(AVERAGE_EVALUATIONS + FUNCTION_SAMPLES + HALVINGS + 2);
        let sample = |offset: f32| {
            if !budget.take(AVERAGE_EVALUATIONS) {
                return None;
            }
            let tint = if offset >= tint_edge && (!tint_returns || offset < color_edge) { 1.0 } else { 0.0 };
            let color = if offset >= color_edge { 1.0 } else { 0.0 };
            Some(Sample { offset, read: offset, rgb: [color; 3], profiled: Tints::new(), tints: smallvec::smallvec![tint, 1.0 - tint] })
        };
        let (pieces, lost_tints) = function_pieces(&sample, &budget, false).unwrap();
        assert_eq!(pieces.len(), 2);
        assert!(lost_tints);
    }
}

/// The colour a function-based shading averages to over its domain, for one that has no gradient
/// ([`function_gradient`]); `None` for other shadings, or when `budget` runs out.
fn function_average(sp: &ShadingPattern, budget: &FunctionBudget) -> Option<[f32; 3]> {
    let (function, [x0, x1, y0, y1]) = function_domain(sp)?;
    let mut sum = [0.0f32; 3];
    for j in 0..=FUNCTION_GRID {
        for i in 0..=FUNCTION_GRID {
            let c = function_rgb(sp, function, x0 + (x1 - x0) * grid_at(i), y0 + (y1 - y0) * grid_at(j), budget, 0)?;
            sum.iter_mut().zip(c).for_each(|(s, v)| *s += v);
        }
    }
    let n = ((FUNCTION_GRID + 1) * (FUNCTION_GRID + 1)) as f32;
    Some(sum.map(|v| v / n))
}

/// Where a radial shading from circle `start` to circle `end` paints within `area`, as an even-odd
/// path in the shading's own space, which can reach past `area`; `None` when no circle bounds it
/// there. `extend`: whether it goes on before the start and past the end.
pub fn radial_area(start: Circle, end: Circle, extend: [bool; 2], area: Rect) -> Option<BezPath> {
    // Neither circle holds the other: they lie on a cone, which bounds the paint even when the
    // shading extends at both ends.
    let apart = (end.center - start.center).hypot();
    let past_larger = if start.radius > end.radius { extend[0] } else { extend[1] };
    let limit = if past_larger { WIDE_CONE_MAX } else { CONE_MAX };
    let cone = (end.radius - start.radius).abs() < apart * limit;
    if extend[0] && extend[1] && !cone {
        return None;
    }
    let ((inner, extend_inner), (outer, extend_outer)) =
        if start.radius > end.radius { ((end, extend[1]), (start, extend[0])) } else { ((start, extend[0]), (end, extend[1])) };
    if cone {
        let painted = cone_area((inner, extend_inner), (outer, extend_outer), area.inflate(1.0, 1.0));
        // Extended at an end, it is convex: with every corner inside, it covers `area`.
        let corners = [area.origin(), Point::new(area.x1, area.y0), Point::new(area.x1, area.y1), Point::new(area.x0, area.y1)];
        let covers = (extend_inner || extend_outer) && corners.iter().all(|p| painted.winding(*p) != 0);
        return (!covers).then_some(painted);
    }
    // Past the outer circle: it bounds the paint; inside the inner circle: it is a hole.
    let mut out = if extend_outer { area.inflate(1.0, 1.0).to_path(0.1) } else { outer.to_path(0.1) };
    if !extend_inner && inner.radius > 1e-9 {
        out.extend(inner.to_path(0.1));
    }
    Some(out)
}

/// Where an axial or radial shading that doesn't paint everywhere paints, as a clip path in
/// document space (even-odd) for art filling `bounds`; `None` when it extends at both ends (a
/// radial one between circles neither of which holds the other keeps to their cone). A
/// function-based shading paints only over its domain: that, unless it covers `bounds`. The shading's
/// background ([`background_paint`]) shows in the rest of `bounds`.
pub(crate) fn extend_clip(sp: &ShadingPattern, bounds: Rect) -> Option<BezPath> {
    if let ShadingType::FunctionBased { domain, matrix, .. } = sp.shading.shading_type.as_ref() {
        let m = sp.matrix * *matrix;
        if m.determinant().abs() < 1e-12 {
            return None;
        }
        let local = m.inverse().transform_rect_bbox(bounds);
        let [x0, x1, y0, y1] = domain.map(f64::from);
        let d = Rect::new(x0, y0, x1, y1);
        let tol = 1e-3 * (d.width() + d.height());
        let covers = local.x0 >= d.x0 - tol && local.y0 >= d.y0 - tol && local.x1 <= d.x1 + tol && local.y1 <= d.y1 + tol;
        return (local.is_finite() && d.is_finite() && !covers).then(|| m * d.to_path(0.1));
    }
    let ShadingType::RadialAxial { coords, axial, extend, .. } = sp.shading.shading_type.as_ref() else {
        return None;
    };
    let f = |i: usize| coords.get(i).copied().unwrap_or(0.0) as f64;
    if *axial && extend[0] && extend[1] {
        return None;
    }
    let m = sp.matrix;
    let inv = m.inverse();
    let local = inv.transform_rect_bbox(bounds);
    if !local.is_finite() || m.determinant().abs() < 1e-12 {
        return None;
    }
    let mut out = BezPath::new();
    if *axial {
        let (p0, p1) = (Point::new(f(0), f(1)), Point::new(f(2), f(3)));
        let len = (p1 - p0).hypot();
        if len < 1e-9 {
            return None;
        }
        let u = (p1 - p0) / len;
        let n = Vec2::new(-u.y, u.x);
        let corners = [local.origin(), Point::new(local.x1, local.y0), Point::new(local.x1, local.y1), Point::new(local.x0, local.y1)];
        let along = corners.map(|c| (c - p0).dot(u));
        let across = corners.map(|c| (c - p0).dot(n));
        let min = |v: [f64; 4]| v.iter().copied().fold(f64::INFINITY, f64::min);
        let max = |v: [f64; 4]| v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let lo = if extend[0] { min(along) } else { min(along).max(0.0) };
        let hi = if extend[1] { max(along) } else { max(along).min(len) };
        let (b0, b1) = (min(across), max(across));
        if hi > lo {
            let q = |a: f64, b: f64| m * (p0 + u * a + n * b);
            out.move_to(q(lo, b0));
            out.line_to(q(hi, b0));
            out.line_to(q(hi, b1));
            out.line_to(q(lo, b1));
            out.close_path();
        }
        return Some(out);
    }
    let (start, end) = (Circle::new((f(0), f(1)), f(2).max(0.0)), Circle::new((f(3), f(4)), f(5).max(0.0)));
    out.extend(m * radial_area(start, end, *extend, local)?);
    Some(out)
}

/// The part of `area` outside `band`, an even-odd path ([`extend_clip`]), as an even-odd path.
pub(crate) fn outside_band(area: Rect, band: &BezPath) -> BezPath {
    let mut out = area.to_path(0.1);
    out.extend(band.iter());
    out
}

/// The box of a shading (`BBox`) as a clip path in document space, for art painting `bounds`;
/// `None` when it has none or all of `bounds` is inside it.
pub(crate) fn box_clip(sp: &ShadingPattern, bounds: Rect) -> Option<BezPath> {
    // The interpreter placed it with the pattern's matrix.
    let clip = sp.shading.clip_path.as_ref()?;
    (!craft_geom::hit::polygon_covers_rect(clip, bounds, 0.01)).then(|| clip.clone())
}

/// The paint of a shading's background (`Background`), under the shading in all it paints;
/// `None` when it has none, as in the `sh` operator, which ignores it. `inks` as for
/// [`shading_gradient`].
pub(crate) fn background_paint(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>) -> Option<Paint> {
    let comps = sp.shading.background.as_deref()?;
    let cs = &sp.shading.color_space;
    let space = colors.find_space(cs, comps.len(), inks);
    let native = colors.native(space, comps).unwrap_or_else(|| {
        let [r, g, b, _] = cs.to_rgba(comps, 1.0, false).components();
        Native::plain(colors.interpreted(space, comps, [r, g, b]))
    });
    Some(native.paint())
}

/// The most the radii of two circles may differ, as a part of the distance between their centers,
/// for a shading that doesn't extend past the larger one to keep to their cone. Past it the smaller
/// circle is inside the larger one but for a tip of about a fiftieth of that one's radius at most,
/// which the radial gradient would give the larger circle's color, and counts as inside.
const CONE_MAX: f64 = 0.98;

/// [`CONE_MAX`] for a shading that extends past the larger circle: the cone then bounds it far
/// from the circles. Past this one its sides are almost one straight line, and the circles count
/// as touching from inside.
const WIDE_CONE_MAX: f64 = 0.9999;

/// Where a radial shading between circles `inner` and `outer` (no larger one first), neither of
/// which holds the other, paints within `area`, as an even-odd path: every circle between them lies
/// between the two lines that touch both, so together they cover the hull of the two. An end that
/// extends (the flags) carries on along those lines, to their crossing past `inner` and across
/// `area` past `outer`. When neither does, no circle passes through the points inside both.
fn cone_area(inner: (Circle, bool), outer: (Circle, bool), area: Rect) -> BezPath {
    use std::f64::consts::{PI, TAU};
    let ((small, extend_small), (big, extend_big)) = (inner, outer);
    let apart = small.center - big.center;
    let d = apart.hypot();
    // Towards the smaller circle, and how fast the radius shrinks that way (less than 1).
    let v = apart / d;
    let slope = (big.radius - small.radius) / d;
    let corners = [area.origin(), Point::new(area.x1, area.y0), Point::new(area.x1, area.y1), Point::new(area.x0, area.y1)];
    // The circle beyond `c` towards `dir`, its radius growing by `grow` per unit, whose points on
    // the touching lines are level with the last corner of `area`, or the crossing before it.
    let beyond = |c: Circle, dir: Vec2, grow: f64| {
        let last = corners.iter().map(|p| (*p - c.center).dot(dir)).fold(f64::NEG_INFINITY, f64::max);
        let mut k = ((last + grow * c.radius) / (1.0 - grow * grow)).max(0.0);
        if grow < 0.0 {
            k = k.min(c.radius / -grow);
        }
        Circle::new(c.center + dir * k, (c.radius + grow * k).max(0.0))
    };
    let far_small = if extend_small { beyond(small, v, -slope) } else { small };
    let far_big = if extend_big { beyond(big, -v, slope) } else { big };
    // The arc of `c` from `from` over `sweep`, angles measured from `v`.
    let at = |c: Circle, angle: f64| c.center + Vec2::from_angle(v.atan2() + angle) * c.radius;
    let arc = |out: &mut BezPath, c: Circle, from: f64, sweep: f64| {
        if c.radius > 1e-9 {
            out.extend(kurbo::Arc::new(c.center, (c.radius, c.radius), v.atan2() + from, sweep, 0.0).append_iter(0.1));
        }
    };
    // Where the touching lines meet the circles.
    let touch = slope.clamp(-1.0, 1.0).acos();
    let mut out = BezPath::new();
    // An end that extends is cut straight across, past `area`.
    out.move_to(at(far_big, touch));
    if !extend_big {
        arc(&mut out, big, touch, TAU - 2.0 * touch);
    }
    out.line_to(at(far_big, -touch));
    out.line_to(at(far_small, -touch));
    if !extend_small {
        arc(&mut out, small, -touch, 2.0 * touch);
    }
    out.line_to(at(far_small, touch));
    out.close_path();
    if !extend_small && !extend_big && d < small.radius + big.radius {
        // The part inside both circles, between their crossings.
        let x = (d * d + big.radius * big.radius - small.radius * small.radius) / (2.0 * d);
        let a = (x / big.radius).clamp(-1.0, 1.0).acos();
        let b = ((d - x) / small.radius).clamp(-1.0, 1.0).acos();
        out.move_to(at(big, -a));
        arc(&mut out, big, -a, 2.0 * a);
        arc(&mut out, small, PI - b, 2.0 * b);
        out.close_path();
    }
    out
}

/// The colour of shading components `v` (the input of the shading's function, when it has one).
/// `inks` as for [`shading_gradient`].
fn mesh_color(v: &[f32], function: Option<&ShadingFunction>, sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>) -> Color {
    let comps = match function {
        Some(f) => f.eval(&v.iter().copied().collect()).map(|c| c.to_vec()).unwrap_or_default(),
        None => v.to_vec(),
    };
    let space = colors.shading_space(&sp.shading.color_space, comps.len(), inks);
    colors.native(space, &comps).map(|n| n.color).unwrap_or_else(|| {
        let [r, g, b, _] = sp.shading.color_space.to_rgba(&comps, 1.0, false).components();
        colors.interpreted(space, &comps, [r, g, b])
    })
}

/// A patch mesh or triangle mesh shading as gradient meshes in document space (one per patch;
/// a triangle is a patch with two corners together). `None`: not a mesh, or too big. `inks` as
/// for [`shading_gradient`].
pub(crate) fn mesh_shading(sp: &ShadingPattern, colors: &mut Colors<'_>, inks: Option<&[String]>) -> Option<Vec<GradientMesh>> {
    let m = sp.matrix;
    let mut out = vec![];
    match sp.shading.shading_type.as_ref() {
        ShadingType::CoonsPatchMesh { patches, function } => {
            if patches.len() > MAX_PATCHES {
                return None;
            }
            for p in patches {
                let colors = [0, 1, 2, 3].map(|i| mesh_color(p.colors.get(i).map_or(&[][..], |c| c.as_slice()), function.as_ref(), sp, colors, inks));
                out.extend(GradientMesh::coons(&p.control_points.map(|q| m * q), colors));
            }
        }
        // A tensor patch's boundary is a Coons patch's (its four inner points are dropped).
        ShadingType::TensorProductPatchMesh { patches, function } => {
            if patches.len() > MAX_PATCHES {
                return None;
            }
            for p in patches {
                let colors = [0, 1, 2, 3].map(|i| mesh_color(p.colors.get(i).map_or(&[][..], |c| c.as_slice()), function.as_ref(), sp, colors, inks));
                out.extend(p.control_points.map(|q| m * q).first_chunk::<12>().and_then(|cp| GradientMesh::coons(cp, colors)));
            }
        }
        ShadingType::TriangleMesh { triangles, function } => {
            if triangles.len() > MAX_PATCHES {
                return None;
            }
            for t in triangles {
                let v = [&t.p0, &t.p1, &t.p2].map(|v| (m * v.point, mesh_color(v.colors.as_slice(), function.as_ref(), sp, colors, inks)));
                out.extend(GradientMesh::triangle(v));
            }
        }
        _ => return None,
    }
    Some(out)
}

/// The only painted leaf of mask art (through groups of one object and clip groups of one), when no
/// opacity mask of its own hides some of it.
fn only_leaf(n: &Node) -> Option<&Node> {
    match &n.kind {
        NodeKind::Group { children, clip } => {
            let rest = if *clip { children.get(1..)? } else { children.as_slice() };
            match rest {
                [one] if n.opacity >= 0.999 && n.extras().mask.is_none() => only_leaf(one),
                _ => None,
            }
        }
        NodeKind::Path { .. } if n.extras().mask.is_none() => Some(n),
        _ => None,
    }
}

/// The gradient a path paints with its only fill or stroke.
fn only_gradient(n: &Node) -> Option<&GradientPaint> {
    match n.appearance.items.as_slice() {
        [item] => match item.paint() {
            Paint::Gradient(g) => Some(g),
            _ => None,
        },
        _ => None,
    }
}

fn same_geom(a: &GradientGeom, b: &GradientGeom) -> bool {
    let near = |p: Point, q: Point| p.distance(q) < 0.5;
    near(a.start, b.start) && near(a.end, b.end) && near(a.focal_point(), b.focal_point()) && (a.aspect - b.aspect).abs() < 0.01
}

/// `content` (a path painting one gradient) drawn through `mask` (clipped, not inverted, the same
/// gradient in shades of grey: how gradient stop opacity is written) as one gradient with the
/// mask's luminance as stop opacity. `None` too when the mask needs a stop where a gradient in
/// spot inks has none: a stop there would be RGB, and the gradient would lose its inks. The mask's
/// shape isn't looked at: the caller checks that it covers `content`.
pub(crate) fn fold_stop_opacity(content: &Node, mask: &OpacityMask) -> Option<Node> {
    if !mask.clip || mask.invert || mask.disabled || content.is_container() {
        return None;
    }
    let g = only_gradient(content)?;
    let leaf = only_leaf(&mask.art)?;
    let mg = only_gradient(leaf)?;
    let opaque = |n: &Node| n.opacity >= 0.999 && n.appearance.items.iter().all(|i| i.opacity() >= 0.999);
    if mg.gradient.kind != g.gradient.kind || !opaque(leaf) || !same_geom(g.geom.as_ref()?, mg.geom.as_ref()?) {
        return None;
    }
    // The mask's opacity just before and just after an offset: they differ at a hard change.
    let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
    let together = |a: f32, b: f32| (a - b).abs() < 1e-6;
    let opacity = |t: f32| {
        let mut at = mg.gradient.stops.iter().filter(|s| together(s.offset, t)).map(|s| round3(luminance(&s.color) * s.opacity));
        let first = at.next().unwrap_or_else(|| {
            let (c, o) = mg.gradient.sample(t);
            round3(luminance(&c) * o)
        });
        (first, at.next_back().unwrap_or(first))
    };
    // Its own stops, both of two at a hard change, one where only the mask has any, and two where
    // the mask changes hard.
    let linked = g.gradient.stops.iter().any(|s| s.swatch.is_some());
    let mut stops = g.gradient.stops.clone();
    for t in mg.gradient.stops.iter().map(|s| s.offset) {
        let mut here = stops.iter().filter(|s| near(s.offset, t));
        let added = match (here.next(), here.next()) {
            (None, _) if linked => return None,
            (None, _) => {
                let (c, o) = g.gradient.sample_with(t, lerp_color);
                GradientStop { opacity: o, ..GradientStop::new(t, c) }
            }
            (Some(one), None) => {
                let (before, after) = opacity(one.offset);
                if before == after {
                    continue;
                }
                one.clone()
            }
            _ => continue,
        };
        stops.push(added);
    }
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    let offsets: Vec<f32> = stops.iter().map(|s| s.offset).collect();
    for (i, s) in stops.iter_mut().enumerate() {
        let (before, after) = opacity(s.offset);
        let more = offsets.get(i + 1).is_some_and(|&next| together(next, s.offset));
        s.opacity = round3(s.opacity * if more { before } else { after });
    }
    let mut out = content.clone();
    let mut paint = (*g).clone();
    paint.gradient.stops = stops;
    if let Some(item) = out.appearance.items.first_mut() {
        *item.paint_mut() = Paint::Gradient(Box::new(paint));
    }
    Some(out)
}

/// Note in `colors` the colors of the stops that `folded`, what [`fold_stop_opacity`] makes of
/// `content`, has more, as mixed from the gradient's own ([`Colors::note_mixed`]).
pub(crate) fn note_added_stops(content: &Node, folded: &mut Node, colors: &mut Colors<'_>) {
    if let Some(from) = only_gradient(content)
        && let Some(Paint::Gradient(to)) = folded.appearance.items.first_mut().map(AppearanceItem::paint_mut)
    {
        colors.note_mixed(&from.gradient, &mut to.gradient.stops);
    }
}

/// `node` (filling `bounds`) clipped to `clip`: a clip group.
pub(crate) fn clipped(clip: Node, node: Node, id: vectorcraft_doc::NodeId) -> Node {
    Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(node)], clip: true })
}

/// A shape filled with a gradient, as files write it (the shape as a clip, then `sh` filling the
/// clip's bounds), as one path: the clip's outline with `content`'s look. `None` unless `content`
/// is one rectangle covering the clip, filled with a gradient placed on the page and nothing else.
pub(crate) fn gradient_shape(clip: &Node, content: &[Arc<Node>]) -> Option<Node> {
    let ([only], NodeKind::Path { path: outline, rule, .. }) = (content, &clip.kind) else { return None };
    let NodeKind::Path { path: area, clipping: false, guide: false, .. } = &only.kind else { return None };
    let [AppearanceItem::Fill(f)] = only.appearance.items.as_slice() else { return None };
    let Paint::Gradient(g) = &f.paint else { return None };
    let (area, outline) = (area.to_bezpath(), outline.to_bezpath());
    let covers = is_rectangle(&area) && contains(area.bounding_box().inflate(0.01, 0.01), outline.bounding_box());
    if g.geom.is_none() || !covers {
        return None;
    }
    let mut shape = (**only).clone();
    // A clip closes its subpaths, as a fill does.
    let path = PathData::from_bezpath(&closed_subpaths(&outline));
    shape.kind = NodeKind::Path { path, rule: *rule, live: None, clipping: false, guide: false };
    Some(shape)
}
