//! A repeating or reflecting gradient as one that pads, for formats whose gradients only pad
//! past their ends: the stops repeated (every other run mirrored, for Reflect) as many times as
//! the painted area needs, and the vector stretched over those runs.

use kurbo::{Point, Rect, Vec2};

use super::midpoints::moved_midpoints;
use super::{Gradient, GradientGeom, GradientKind, GradientMethod, GradientSpread, GradientStop, MAX_SMOOTH_MIDPOINTS, MidpointCurve};
use crate::Color;

/// Most runs of the stops [`Gradient::padded_over`] writes.
pub const MAX_SPREAD_RUNS: usize = 256;

/// Most stops [`Gradient::padded_over`] writes, all runs together.
pub const MAX_SPREAD_STOPS: usize = 16384;

/// The farthest level from its center a radial or diamond gradient's runs are written out to by
/// [`Gradient::padded_over`] (its stops' offsets, single-precision fractions of it, stay apart),
/// nearer for stops closer together than a run ([`MIN_OFFSET_GAP`]).
pub const MAX_SPREAD_LEVEL: f64 = 65536.0;

/// The least difference between two stops' offsets [`Gradient::padded_over`] writes as
/// different: sixteen times single precision's step just below 1.
const MIN_OFFSET_GAP: f64 = 1e-6;

/// A repeating or reflecting gradient written as one that pads ([`Gradient::padded_over`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Padded {
    /// The gradient with its stops repeated, padding past its ends.
    pub gradient: Gradient,
    /// Where those runs lie.
    pub geom: GradientGeom,
    /// Where along `geom` (0 to 1) the first run written starts: 0 for a linear gradient, the
    /// first run's level over the last one's outer level for a radial or diamond one.
    pub first: f64,
    /// How many runs are written, evenly spaced from [`Self::first`] to 1.
    pub runs: usize,
    /// The area needed more runs than [`MAX_SPREAD_RUNS`] (or more than half the stops allowed,
    /// two to a run), or runs past [`MAX_SPREAD_LEVEL`]: the gradient pads past the runs written.
    pub capped: bool,
    /// The runs left out some of the stops along the curves of Smooth midpoints, to fit the stops
    /// allowed.
    pub simplified: bool,
    /// The runs written needed more stops than allowed: each run is without the stops that change
    /// its colors least.
    pub thinned: bool,
}

impl Padded {
    /// The level, counted in runs from the center, where the runs of a radial or diamond end: a
    /// whole number.
    fn outermost_level(&self) -> f64 {
        (self.runs as f64 / (1.0 - self.first)).round()
    }
}

/// One run of a gradient's stops, made to fit the stops allowed ([`Gradient::one_run`]).
struct Run {
    stops: Vec<GradientStop>,
    midpoints: MidpointCurve,
    /// [`Padded::simplified`] of the runs.
    simplified: bool,
    /// [`Padded::thinned`] of the runs.
    thinned: bool,
}

/// A gradient with its runs written out ([`Gradient::unrolled_runs`]).
struct Unrolled<'a> {
    gradient: std::borrow::Cow<'a, Gradient>,
    /// [`Padded::simplified`] of the runs.
    simplified: bool,
    /// [`Padded::thinned`] of the runs, or the stops allowed are too few to write every run.
    thinned: bool,
}

/// The colors of the stops that the runs of a repeated Classic gradient get on the curves of its midpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunColors {
    /// As [`Gradient::sample`] shows them.
    Shown,
    /// As [`Gradient::sample_keep_model`] gives them: in the color model that the two stops share.
    Model,
    /// [`Self::Model`], and in inks between a gray and a CMYK color too, as [`Gradient::with_ink_midpoints`]
    /// mixes them: for output that shows a CMYK document as its canvas does.
    Inks,
}

impl Gradient {
    /// A linear, radial or diamond gradient that repeats or reflects, placed at `geom`, as a
    /// gradient that pads and paints `area` the same way: its stops repeated, each run's
    /// placement [`GradientGeom::period`] of `geom`, as many runs as the area reaches (a radial or
    /// diamond from its first level, 0, the first stop's color inside the area's innermost run).
    /// `None` for a gradient that pads, a conic or
    /// freeform one, one without stops, and a placement whose levels at the corners are not
    /// finite. Stops it adds on the curves of midpoints have the colors [`Self::sample`] shows.
    pub fn padded_over(&self, geom: &GradientGeom, area: Rect) -> Option<Padded> {
        self.padded_in(geom, area, MAX_SPREAD_STOPS, RunColors::Shown)
    }

    /// [`Self::padded_over`] for a file that shows `page` of the space `area` is in, and the area
    /// the runs cover: all of `area` when the limits on runs and stops leave none of them out, else
    /// what `page` shows of it (all of it when that is nothing, or when its runs reach farther).
    pub fn padded_on_page(&self, geom: &GradientGeom, area: Rect, page: Rect) -> Option<(Padded, Rect)> {
        self.runs_on_page(geom, area, page, RunColors::Shown)
    }

    /// [`Self::padded_on_page`] with `colors` on the curves of its midpoints.
    pub fn runs_on_page(&self, geom: &GradientGeom, area: Rect, page: Rect, colors: RunColors) -> Option<(Padded, Rect)> {
        let runs = |area: Rect| self.padded_in(geom, area, MAX_SPREAD_STOPS, colors);
        let whole = runs(area)?;
        let part = page.abs().intersect(area);
        let complete = !whole.capped && !whole.thinned;
        if complete || part == area || part.width() <= 0.0 || part.height() <= 0.0 {
            return Some((whole, area));
        }
        // With room for stops that lie closer together, the runs of a radial or diamond over the part
        // can end nearer to its center than those over the whole area.
        let farther = |shown: &Padded| shown.capped && self.kind.is_centered() && whole.outermost_level() > shown.outermost_level();
        match runs(part).filter(|shown| !farther(shown)) {
            Some(shown) => Some((shown, part)),
            None => Some((whole, area)),
        }
    }

    /// [`Self::padded_on_page`] of `mixed`, this gradient with stops added between its own, which count
    /// toward the limit on stops. `None` when `mixed` covers the whole area but this gradient covers
    /// only the page's part, or when its runs differ in placement from this gradient's over the area
    /// `mixed` covers.
    pub fn padded_as(&self, mixed: &Gradient, geom: &GradientGeom, area: Rect, page: Rect) -> Option<Padded> {
        self.runs_as(mixed, geom, area, page, RunColors::Shown)
    }

    /// [`Self::padded_as`] with `colors` on the curves of its midpoints.
    pub fn runs_as(&self, mixed: &Gradient, geom: &GradientGeom, area: Rect, page: Rect, colors: RunColors) -> Option<Padded> {
        let (shown, covered) = mixed.runs_on_page(geom, area, page, colors)?;
        let own = if covered == area {
            let (own, own_covered) = self.runs_on_page(geom, area, page, colors)?;
            if own_covered != area {
                return None;
            }
            own
        } else {
            self.padded_in(geom, covered, MAX_SPREAD_STOPS, colors)?
        };
        (shown.geom == own.geom && shown.first == own.first && shown.runs == own.runs).then_some(shown)
    }

    /// [`Self::padded_over`] with at most `max_stops` stops (and at least one run). When the runs
    /// written need more stops than that, each run leaves out the stops that change its colors
    /// least ([`fit_run`]), so every run is still written. Stops it adds on the curves of
    /// midpoints keep the inks, in the colors [`Self::sample_keep_model`] gives.
    pub fn padded_within(&self, geom: &GradientGeom, area: Rect, max_stops: usize) -> Option<Padded> {
        self.padded_in(geom, area, max_stops, RunColors::Model)
    }

    /// [`Self::padded_within`] with `colors` on the curves of its midpoints.
    pub fn padded_in(&self, geom: &GradientGeom, area: Rect, max_stops: usize, colors: RunColors) -> Option<Padded> {
        let kind = self.kind;
        if !self.is_spread() || matches!(kind, GradientKind::Conic | GradientKind::Freeform) || self.stops.is_empty() {
            return None;
        }
        if self.mirrors_a_hue_turn() {
            let curve = self.as_classic_curve();
            let mut padded = curve.padded_in(geom, area, max_stops, colors)?;
            let fewer = padded.gradient.stops.len() < whole_run(&curve.stops).len().saturating_mul(padded.runs);
            padded.simplified |= fewer && !self.painted_midpoints().is_straight();
            return Some(padded);
        }
        let period = geom.period(kind, self.repeat_count());
        let corners = [Point::new(area.x0, area.y0), Point::new(area.x1, area.y0), Point::new(area.x1, area.y1), Point::new(area.x0, area.y1)];
        let ts = corners.map(|p| period.param_at(kind, p));
        if ts.iter().any(|t| !t.is_finite()) {
            return None;
        }
        let centered = kind.is_centered();
        // The level's range over the area. A linear gradient's extremes lie at corners. Radial and
        // diamond levels are nested convex rings from level 0: the largest at a corner, the
        // smallest 0 when the area holds the rings' center, else on its edge.
        let lo = if centered { inner_level(&period, kind, area).floor() } else { ts.iter().copied().fold(f64::INFINITY, f64::min).floor() };
        let hi = ts.iter().copied().fold(f64::NEG_INFINITY, f64::max).ceil().max(lo + 1.0);
        let budget = max_stops.min(MAX_SPREAD_STOPS);
        let most = MAX_SPREAD_RUNS.min(budget / 2).max(1);
        let capped = hi - lo > most as f64;
        // Capped, the runs kept are the area's innermost ones (radial and diamond), or (linear)
        // those around the vector's start where the area reaches it, else the area's runs nearest
        // to it.
        let lo = match capped {
            true if !centered => (-((most / 2) as f64)).clamp(lo, hi - most as f64),
            _ => lo,
        };
        let n = (hi - lo).min(most as f64).max(1.0);
        let Run { stops: one, midpoints, simplified, thinned } = self.one_run(n as usize, budget / n as usize, colors);
        // A radial or diamond writes its runs among the levels from 0, which its stops' offsets
        // (single-precision fractions of the outermost level) tell apart only so far out, the
        // nearer the closer its stops lie: past that, the runs end there and the gradient pads.
        let gap = one.windows(2).map(|w| f64::from(w[1].offset - w[0].offset)).filter(|d| *d > 0.0).fold(1.0, f64::min);
        // A whole level, so the runs keep their places (and Reflect its mirrored ones).
        let farthest = MAX_SPREAD_LEVEL.min(gap / MIN_OFFSET_GAP).floor().max(n);
        let far = centered && lo + n > farthest;
        let (lo, capped) = if far { ((farthest - n).max(0.0), true) } else { (lo, capped) };
        // `lo` is a whole number, possibly past what an integer holds: its parity in floating point.
        let first_odd = lo.rem_euclid(2.0) >= 1.0;
        let (stops, geom) = if centered {
            // The levels from 0, the runs from level `lo` (the first stop's color inside it).
            (self.runs(&one, first_odd, lo, n as usize, lo + n), period.levels_scaled(kind, lo + n))
        } else {
            let u = period.end - period.start;
            (
                self.runs(&one, first_odd, 0.0, n as usize, n),
                GradientGeom { start: period.start + u * lo, end: period.start + u * (lo + n), ..period },
            )
        };
        let gradient = Gradient { stops, spread: GradientSpread::Pad, repeats: 1, midpoints, ..self.clone() };
        let first = if centered { lo / (lo + n) } else { 0.0 };
        Some(Padded { gradient, geom, first, runs: n as usize, capped, simplified, thinned })
    }

    /// The gradient as it runs from the start of its vector (0) to its end (1), as one that
    /// pads: a gradient that repeats or reflects with its stops repeated [`Self::repeat_count`]
    /// times between 0 and 1 (every other run mirrored, for Reflect), for what only shows that
    /// stretch (a gradient along or across a stroke, a swatch's preview). Others as they are.
    /// Stops it adds on the curves of midpoints have the colors [`Self::sample`] shows.
    pub fn unrolled(&self) -> std::borrow::Cow<'_, Gradient> {
        self.unrolled_runs(MAX_SPREAD_STOPS, RunColors::Shown).gradient
    }

    /// [`Self::unrolled`], and whether its runs left out any stops to fit that many
    /// ([`Padded::thinned`]).
    pub fn unrolled_thinned(&self) -> (std::borrow::Cow<'_, Gradient>, bool) {
        let runs = self.unrolled_runs(MAX_SPREAD_STOPS, RunColors::Shown);
        (runs.gradient, runs.thinned)
    }

    /// [`Self::unrolled`] with `colors` on the curves of its midpoints, and whether its runs left out some of the stops along the curves of
    /// Smooth midpoints to fit that many ([`Padded::simplified`]).
    pub fn unrolled_simplified(&self, colors: RunColors) -> (std::borrow::Cow<'_, Gradient>, bool) {
        let runs = self.unrolled_runs(MAX_SPREAD_STOPS, colors);
        (runs.gradient, runs.simplified)
    }

    /// [`Self::unrolled`] with at most `max_stops` stops: every run, each run without the stops
    /// that change its colors least ([`fit_run`]) when the runs need more stops than that. Only with
    /// fewer than two stops for each run do the runs past those that fit pad with the last one.
    /// Stops it adds on the curves of midpoints keep the inks, in the colors
    /// [`Self::sample_keep_model`] gives.
    pub fn unrolled_within(&self, max_stops: usize) -> std::borrow::Cow<'_, Gradient> {
        self.unrolled_in(max_stops, RunColors::Model)
    }

    /// [`Self::unrolled_within`] with `colors` on the curves of its midpoints.
    pub fn unrolled_in(&self, max_stops: usize, colors: RunColors) -> std::borrow::Cow<'_, Gradient> {
        self.unrolled_runs(max_stops, colors).gradient
    }

    /// [`Self::unrolled_in`], and what the runs left out.
    fn unrolled_runs(&self, max_stops: usize, colors: RunColors) -> Unrolled<'_> {
        use std::borrow::Cow;
        let whole = |gradient| Unrolled { gradient, simplified: false, thinned: false };
        if !self.is_spread() {
            return whole(Cow::Borrowed(self));
        }
        // Without stops there is nothing to repeat: it pads all the same.
        if self.stops.is_empty() {
            return whole(Cow::Owned(Gradient { spread: GradientSpread::Pad, repeats: 1, ..self.clone() }));
        }
        let n = self.repeat_count() as usize;
        let budget = max_stops.min(MAX_SPREAD_STOPS);
        let kept = n.min(budget / 2).max(1);
        if self.mirrors_a_hue_turn() {
            let curve = self.as_classic_curve();
            let runs = curve.unrolled_runs(max_stops, colors);
            let (unrolled, thinned) = (runs.gradient.into_owned(), runs.thinned);
            let fewer = unrolled.stops.len() < whole_run(&curve.stops).len().saturating_mul(kept);
            return Unrolled { gradient: Cow::Owned(unrolled), simplified: fewer && !self.painted_midpoints().is_straight(), thinned };
        }
        let Run { stops: one, midpoints, simplified, thinned } = self.one_run(kept, budget / kept, colors);
        let stops = self.runs(&one, false, 0.0, kept, n as f64);
        let gradient = Cow::Owned(Gradient { stops, spread: GradientSpread::Pad, repeats: 1, midpoints, ..self.clone() });
        Unrolled { gradient, simplified, thinned: thinned || kept < n }
    }

    /// The gradient as [`Self::unrolled`] gives it with at most `max_stops` stops (at least two):
    /// a gradient that repeats or reflects as [`Self::unrolled_within`] gives it, and one that
    /// pads with more stops than that without the stops that change its colors least
    /// ([`fit_run`]). Others as they are.
    pub fn fitted(&self, max_stops: usize) -> std::borrow::Cow<'_, Gradient> {
        self.fitted_thinned(max_stops).0
    }

    /// [`Self::fitted`], and whether it left out any stops to fit that many.
    pub fn fitted_thinned(&self, max_stops: usize) -> (std::borrow::Cow<'_, Gradient>, bool) {
        use std::borrow::Cow;
        if self.is_spread() {
            let runs = self.unrolled_runs(max_stops, RunColors::Model);
            return (runs.gradient, runs.thinned);
        }
        if self.stops.len() <= max_stops.max(2) {
            return (Cow::Borrowed(self), false);
        }
        let Run { stops, midpoints, thinned, .. } = self.one_run(1, max_stops, RunColors::Model);
        (Cow::Owned(Gradient { stops, midpoints, ..self.clone() }), thinned)
    }

    /// Does a stop have a CMYK or gray color, the amounts of ink of which a file in inks keeps?
    pub fn has_ink_colors(&self) -> bool {
        self.stops.iter().any(|s| matches!(s.color, Color::Cmyk { .. } | Color::Gray { .. }))
    }

    /// The gradient without its stops' links to swatches, for output that holds only the colors on
    /// screen: its runs then follow the curve of a Smooth midpoint between two swatches too.
    pub fn without_links(&self) -> Gradient {
        let mut g = self.clone();
        for s in &mut g.stops {
            (s.swatch, s.tint, s.plates, s.tints) = (None, 1.0, None, None);
        }
        g
    }

    /// Do its midpoints mix Straight where those of `source`, whose runs it has written out, mix
    /// Smooth? The runs of a gradient that keep a midpoint between two inks do, once they hold more
    /// midpoints than one gradient draws Smooth ([`MAX_SMOOTH_MIDPOINTS`]).
    pub fn straightens(&self, source: &Gradient) -> bool {
        self.painted_midpoints().is_straight() && self.moves_midpoints() && !source.painted_midpoints().is_straight()
    }

    /// One run of the stops ([`whole_run`]) with at most `budget` of them ([`fit_run`]), to be
    /// written `runs` times, and the curve of its midpoints. When the runs would hold more Smooth
    /// midpoints than one gradient draws ([`MAX_SMOOTH_MIDPOINTS`]), the run has stops on their
    /// curves instead, so every run still looks the same, except between two inks that one stop
    /// can't hold: those keep their inks and their midpoint, drawn Straight. A Classic gradient's
    /// stops on the curves have `colors`. Also gives whether the run left out stops, and some of those
    /// along the curves, to fit `budget`.
    fn one_run(&self, runs: usize, budget: usize, colors: RunColors) -> Run {
        let midpoints = self.painted_midpoints();
        let whole = whole_run(&self.stops);
        if !midpoints.is_straight() && moved_midpoints(&whole).saturating_mul(runs) > MAX_SMOOTH_MIDPOINTS {
            let own = whole.len();
            let run = Gradient { stops: whole, ..self.clone() };
            let stops =
                run.midpoint_stops_on(midpoints, (colors != RunColors::Shown, colors == RunColors::Inks), |a, b| !a.shares_ink(b)).into_owned().stops;
            let thinned = stops.len() > budget.max(2);
            let simplified = stops.len() > own && thinned;
            return Run { stops: fit_run(stops, budget, self.method), midpoints: MidpointCurve::Straight, simplified, thinned };
        }
        let thinned = whole.len() > budget.max(2);
        Run { stops: fit_run(whole, budget, self.method), midpoints, simplified: false, thinned }
    }

    /// One cycle of a gradient that repeats or reflects, which repeated end to end paints it, as
    /// a gradient that pads: one run of the stops (Repeat), or a run and its mirror (Reflect),
    /// between 0 and 1, and how many runs that is (1 or 2). `None` for a gradient that pads and
    /// one without stops.
    pub fn cycle(&self) -> Option<(Gradient, u32)> {
        if !self.is_spread() || self.stops.is_empty() {
            return None;
        }
        if self.mirrors_a_hue_turn() {
            return self.as_classic_curve().cycle();
        }
        let runs = if self.spread == GradientSpread::Reflect { 2 } else { 1 };
        let Run { stops: one, midpoints, .. } = self.one_run(runs, usize::MAX, RunColors::Shown);
        let stops = self.runs(&one, false, 0.0, runs, runs as f64);
        Some((Gradient { stops, spread: GradientSpread::Pad, repeats: 1, midpoints, ..self.clone() }, runs as u32))
    }

    /// Does the gradient reflect while mixing around the hue wheel? A mirrored run of its stops
    /// would turn the wheel the other way, and one gradient has one method, so its runs are
    /// written from its curve's stops ([`Self::as_classic_curve`]), which mirror as they are.
    fn mirrors_a_hue_turn(&self) -> bool {
        self.method.is_hue() && self.spread == GradientSpread::Reflect
    }

    /// `n` runs of `one` (one run of the stops, [`whole_run`]) on a line of `of` runs from 0 to 1,
    /// the first of them `start` runs along it and an odd-numbered run when `first_odd` (with
    /// Reflect, the odd-numbered runs are mirrored).
    fn runs(&self, one: &[GradientStop], first_odd: bool, start: f64, n: usize, of: f64) -> Vec<GradientStop> {
        let mirrored_run = (self.spread == GradientSpread::Reflect).then(|| mirror(one));
        let mut stops = Vec::with_capacity(one.len() * n);
        for j in 0..n {
            let run = match &mirrored_run {
                Some(m) if (j % 2 == 1) != first_odd => m.as_slice(),
                _ => one,
            };
            stops.extend(run.iter().map(|s| GradientStop { offset: ((start + j as f64 + f64::from(s.offset)) / of) as f32, ..s.clone() }));
        }
        stops
    }
}

/// The smallest level of radial or diamond gradient `geom` over `area`, less a run (for rounding):
/// 0 when the area holds the rings' center (a radial's focal point, a diamond's center), else the
/// smallest along its sides, worked out in the gradient's unit frame from the sides' ends rather
/// than from samples along them, so a long side does not hide a run near it. 0 for a placement
/// without a frame.
fn inner_level(geom: &GradientGeom, kind: GradientKind, area: Rect) -> f64 {
    let center = if kind == GradientKind::Radial { geom.focal_point() } else { geom.start };
    if area.contains(center) {
        return 0.0;
    }
    let frame = if kind == GradientKind::Diamond { geom.diamond_frame() } else { geom.unit_frame() };
    let Some(to_unit) = frame.map(|m| m.inverse()) else { return 0.0 };
    let focal = geom.focal.filter(|_| kind == GradientKind::Radial).map(|f| (to_unit * f).to_vec2());
    let corners = [Point::new(area.x0, area.y0), Point::new(area.x1, area.y0), Point::new(area.x1, area.y1), Point::new(area.x0, area.y1)]
        .map(|p| (to_unit * p).to_vec2());
    let mut least = f64::INFINITY;
    for (&a, &b) in corners.iter().zip(corners.iter().cycle().skip(1)) {
        let side = if kind == GradientKind::Diamond { diamond_least(a, b) } else { radial_least(a, b, focal) };
        least = least.min(side);
    }
    if least.is_finite() { (least - 1.0).max(0.0) } else { 0.0 }
}

/// The smallest diamond level, |x| + |y| in its unit frame, on the segment from `a` to `b`: the
/// level is linear between the points where the segment crosses an axis, so the smallest is at
/// an end or at one of those crossings.
fn diamond_least(a: Vec2, b: Vec2) -> f64 {
    let d = b - a;
    let crossings = [(d.x != 0.0).then_some(-a.x / d.x), (d.y != 0.0).then_some(-a.y / d.y)];
    [Some(0.0), Some(1.0), crossings[0], crossings[1]]
        .into_iter()
        .flatten()
        .filter(|u| (0.0..=1.0).contains(u))
        .map(|u| {
            let p = a + d * u;
            p.x.abs() + p.y.abs()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Halvings at most in [`radial_least`]: enough to bring any finite span below a quarter level.
const RADIAL_HALVINGS: usize = 1100;

/// The smallest radial level on the segment from `a` to `b` in the unit frame, at most a quarter
/// level under it: the distance to the center for a centered radial. An off-center radial's level
/// `t` is the circle of radius `t` about `f`(1 − `t`), `f` its focal point; the segment's distance
/// from that center less `t` falls as `t` grows (the center moves |`f`| < 1 per level), and the
/// smallest level is where it reaches 0, found by halving. 0 for a focal point not inside the
/// extent ellipse.
fn radial_least(a: Vec2, b: Vec2, focal: Option<Vec2>) -> f64 {
    let Some(f) = focal else { return distance_to_segment(a, b, Vec2::ZERO) };
    let reach = f.hypot();
    if reach.is_nan() || reach >= 1.0 {
        return 0.0;
    }
    let past = |t: f64| distance_to_segment(a, b, f * (1.0 - t)) <= t;
    // At this level the circle reaches the segment's nearest point to the ellipse's center.
    let mut hi = (distance_to_segment(a, b, Vec2::ZERO) / (1.0 - reach)).max(1.0);
    let mut lo = 0.0;
    if !hi.is_finite() || past(lo) {
        return 0.0;
    }
    for _ in 0..RADIAL_HALVINGS {
        let mid = lo + (hi - lo) / 2.0;
        if hi - lo <= 0.25 || mid <= lo || mid >= hi {
            break;
        }
        if past(mid) { hi = mid } else { lo = mid }
    }
    lo
}

/// How far `c` is from the segment from `a` to `b`.
fn distance_to_segment(a: Vec2, b: Vec2, c: Vec2) -> f64 {
    let d = b - a;
    let along = (c - a).dot(d) / d.hypot2();
    let u = if along.is_finite() { along.clamp(0.0, 1.0) } else { 0.0 };
    (a + d * u - c).hypot()
}

/// The stops of one run, from offset 0 to 1: the end colors held out to the ends, where a centered
/// midpoint does not count toward [`MAX_SMOOTH_MIDPOINTS`].
fn whole_run(stops: &[GradientStop]) -> Vec<GradientStop> {
    let mut out = stops.to_vec();
    if let Some(first) = out.first().filter(|s| s.offset > 0.0).cloned() {
        out.insert(0, GradientStop { offset: 0.0, midpoint: 0.5, ..first });
    }
    if let Some(last) = out.last_mut() {
        // The last stop's midpoint leads nowhere; the copy at 1 takes over.
        if last.offset < 1.0 {
            let end = GradientStop { offset: 1.0, ..last.clone() };
            last.midpoint = 0.5;
            out.push(end);
        }
    }
    out
}

/// `one` (a run of a gradient's stops, [`whole_run`]) with at most `budget` stops (at least two):
/// as it is when it fits, else without the stops that change its colors least, left out one at a
/// time. Leaving out a stop costs how far its color lies from the one that mixing the stops still
/// on either side of it by `method` gives there, and how far its CMYK inks, opacity, tint or
/// process plates lie from the line between theirs (a whole unit when its swatch link or color
/// model differs from either of theirs, and a whole unit more when its midpoint or the one before
/// it is off center), so the ends, sharp steps, ink changes and shaped spans stay. A stop whose
/// next stop was left out gets its midpoint centered. The work is the stops times their logarithm.
fn fit_run(one: Vec<GradientStop>, budget: usize, method: GradientMethod) -> Vec<GradientStop> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let budget = budget.max(2);
    let n = one.len();
    if n <= budget {
        return one;
    }
    let mix = |x: &Color, y: &Color, v: f32| match method {
        GradientMethod::Classic => x.lerp_keep_model(y, v),
        m => m.mix(x, y, v),
    };
    let cost = |a: &GradientStop, s: &GradientStop, b: &GradientStop| -> u32 {
        let span = b.offset - a.offset;
        let u = if span > 0.0 { ((s.offset - a.offset) / span).clamp(0.0, 1.0) } else { 0.0 };
        // Left out, the span from `a` to `b` has a centered midpoint, so it mixes them by `u`.
        let (want, cs) = (mix(&a.color, &b.color, u).to_rgb(), s.color.to_rgb());
        let color = (0..3).map(|k| (want[k] - cs[k]).abs()).fold(0.0, f32::max);
        let opacity = (a.opacity + (b.opacity - a.opacity) * u - s.opacity).abs();
        // Process inks, which colors that look alike can print differently: off their line, or a
        // change of color model.
        let process = match (&a.color, &s.color, &b.color) {
            (Color::Cmyk { c: c0, m: m0, y: y0, k: k0 }, Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c1, m: m1, y: y1, k: k1 }) => {
                [(c0, c, c1), (m0, m, m1), (y0, y, y1), (k0, k, k1)].iter().map(|(p, q, r)| (*p + (*r - *p) * u - *q).abs()).fold(0.0, f32::max)
            }
            _ if a.color.model() == s.color.model() && s.color.model() == b.color.model() => 0.0,
            _ => 1.0,
        };
        let color = color.max(process);
        // Separations: a change of swatch link, or of tint or process plates off their line.
        let ink = if s.swatch != a.swatch || s.swatch != b.swatch {
            1.0
        } else {
            let tint = (a.tint + (b.tint - a.tint) * u - s.tint).abs();
            let plates = match (a.plates, s.plates, b.plates) {
                (None, None, None) => 0.0,
                (Some(pa), Some(ps), Some(pb)) => (0..4).map(|k| (pa[k] + (pb[k] - pa[k]) * u - ps[k]).abs()).fold(0.0, f32::max),
                _ => 1.0,
            };
            tint.max(plates)
        };
        // Leaving it out merges two spans, and an off-center midpoint shapes one of them.
        let shaped = if [a.midpoint, s.midpoint].iter().any(|m| (m - 0.5).abs() > 1e-3) { 1.0 } else { 0.0 };
        // Non-negative, so the bits order as the numbers do (NaN counts as 0).
        (color.max(opacity).max(ink) + shaped).max(0.0).to_bits()
    };
    // The stops still kept on either side of each stop, and each stop's latest cost entry.
    let mut prev: Vec<usize> = (0..n).map(|i| i.saturating_sub(1)).collect();
    let mut next: Vec<usize> = (1..=n).collect();
    let mut gone = vec![false; n];
    let mut version = vec![0u32; n];
    let mut heap: BinaryHeap<Reverse<(u32, usize, u32)>> = (1..n - 1).map(|i| Reverse((cost(&one[i - 1], &one[i], &one[i + 1]), i, 0))).collect();
    let mut left = n;
    while left > budget {
        let Some(Reverse((_, i, v))) = heap.pop() else { break };
        if gone[i] || v != version[i] {
            continue;
        }
        gone[i] = true;
        left -= 1;
        let (a, b) = (prev[i], next[i]);
        next[a] = b;
        prev[b] = a;
        for j in [a, b] {
            if j != 0 && j != n - 1 {
                version[j] += 1;
                heap.push(Reverse((cost(&one[prev[j]], &one[j], &one[next[j]]), j, version[j])));
            }
        }
    }
    one.into_iter()
        .enumerate()
        .filter(|(i, _)| !gone[*i])
        .map(|(i, s)| if next[i] == i + 1 { s } else { GradientStop { midpoint: 0.5, ..s } })
        .collect()
}

/// A run mirrored: the stops in reverse, each midpoint measured from the other side.
fn mirror(run: &[GradientStop]) -> Vec<GradientStop> {
    let mut g = Gradient::new(GradientKind::Linear, run.to_vec());
    g.reverse();
    g.stops
}

#[cfg(test)]
mod tests;
