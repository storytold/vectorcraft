//! Lines a file draws under a transform (PostScript, PDF). The transform applies to the line as
//! well as to the path, so one that stretches makes a line wider in one direction than in another.
//! [`FileLine::one_weight`] gives the stroke that draws the same, and [`FileLine::outline`] the
//! filled outline of a line that no stroke of one weight draws.

use kurbo::{Affine, BezPath, PathEl, PathSeg, Point, Shape, Vec2};

use super::{MAX_IMPORT_OUTLINE_WIDTH, OUTLINE_TOL, dash, line_outline_untrimmed};
use crate::image_quad::max_stretch;
use crate::{LineCap, StrokeLayer};

/// Width of a zero-width line (the thinnest a device draws), points.
pub const HAIRLINE: f64 = 0.25;
/// Name of a path that is the outline of a line, where the transform stretches the line and no
/// stroke of one weight draws it.
pub const LINE_OUTLINE: &str = "<Stroke Outline>";
/// Name of a filled path that is stroked too, its stroke the [`LINE_OUTLINE`] right after it.
pub const STROKED_FILL: &str = "<Stroked Fill>";
/// Import warning: lines that no stroke of one weight draws are strokes of their mean weight.
pub const MEAN_WEIGHTS: &str = "some lines wider in one direction than in another have one weight: their outlines have too many points";
/// The import uses mean weights when there is not enough memory for more outlines.
pub const MEAN_WEIGHTS_MEMORY: &str = "some lines wider in one direction than in another have one weight: not enough memory for their outlines";
/// Most path elements of the outlines an import makes of lines: past it, lines are drawn as strokes
/// of their mean weight.
pub const MAX_OUTLINED: usize = 1 << 22;
/// Most path elements of the outline of one line.
pub const MAX_OUTLINE: usize = 1 << 20;
/// Most curves (with the dashes along them) of a line that is outlined within limits: the outline
/// of a curve can have hundreds of pieces, and its size is known only once it is made.
const MAX_OUTLINED_CURVES: usize = 1 << 14;
/// Most path elements of a line that is outlined within limits: each corner has a join of several
/// pieces.
const MAX_OUTLINED_ELEMENTS: usize = 1 << 17;
/// Most periods of its dash pattern a line is outlined with. One with more is outlined undashed, or
/// not at all within limits.
const MAX_DASHES: f64 = 1e5;
/// How far away (points) a curve is outlined within limits.
const FAR: f64 = 1e6;

#[cfg(test)]
thread_local! {
    /// How many lines the outlines made on this thread measured to count their dashes.
    static DASHED_LINES_MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`DASHED_LINES_MEASURED`] of this thread.
#[cfg(test)]
pub(super) fn dashed_lines_measured() -> u64 {
    DASHED_LINES_MEASURED.get()
}

/// The most `xf` stretches, when it stretches more in one direction than in another. `None` when it
/// stretches alike in every direction, flattens what it draws or isn't finite.
pub fn stretch(xf: Affine) -> Option<f64> {
    let (most, mean) = (max_stretch(xf), mean_scale(xf));
    let least = mean * mean / most;
    (most.is_finite() && least > 1e-9 * most && most - least > 1e-6 * most).then_some(most)
}

/// The mean scale of `xf`: the square root of its determinant, 0 when that isn't finite.
fn mean_scale(xf: Affine) -> f64 {
    let s = xf.determinant().abs().sqrt();
    if s.is_finite() { s } else { 0.0 }
}

/// How many times larger than its cell a pattern placed by `placed` is shown, in art that is itself
/// shown `enlarged` times larger ([`FileLine::enlarged`]): up to the next power of two, so patterns
/// of nearly one size share a swatch.
pub fn shown_scale(enlarged: f64, placed: Affine) -> f64 {
    Some(enlarged * max_stretch(placed)).filter(|s| s.is_finite()).map_or(enlarged, |s| s.max(1.0).log2().ceil().exp2())
}

/// A line as a file draws it.
#[derive(Clone, Copy, Debug)]
pub struct FileLine {
    /// The space the line is stated in → the document's.
    pub xf: Affine,
    /// Its width in its own space. 0 is a [`HAIRLINE`].
    pub width: f64,
    pub cap: LineCap,
    pub dashed: bool,
    /// How many times larger than in the document it is shown: more than 1 in the cell of a
    /// pattern that is placed enlarged.
    pub enlarged: f64,
}

impl FileLine {
    /// The transform's mean scale: the square root of its determinant, 0 when that isn't finite.
    pub fn mean(&self) -> f64 {
        mean_scale(self.xf)
    }

    /// The most the transform stretches the line ([`stretch`]).
    pub fn stretch(&self) -> Option<f64> {
        stretch(self.xf)
    }

    /// How many times larger the weight and the dashes of a stroke are than the line's, for the
    /// stroke along `bp` (document space) that draws what the line does. `None` when no stroke of
    /// one weight does.
    pub fn one_weight(&self, bp: &BezPath) -> Option<(f64, f64)> {
        let mean = self.mean();
        let Some(most) = self.stretch() else { return Some((mean, mean)) };
        let shown = self.width * self.enlarged;
        // Only a butt cap ends with the line, whatever its weight; a hairline's cap doesn't show.
        if (shown * most <= HAIRLINE || self.cap == LineCap::Butt)
            && let Some(scales) = self.straight_scales(bp, most)
        {
            return Some(scales);
        }
        // A line thinner than a hairline in some direction stays a stroke, which the canvas shows
        // however far it is zoomed out: the thin parts of an outline would fade away. (A line of
        // zero width is a hairline whatever the transform.)
        let least = mean * mean / most;
        let thin = shown * least < HAIRLINE;
        // Close enough: the edges of the line are, and dashes are as good as their length.
        let close = !self.has_uneven_edges() && (!self.dashed || most - least <= 1e-3 * most);
        (thin || close).then_some((mean, mean))
    }

    /// Is an edge of the line further off than an outline may be from that of a stroke of the mean
    /// weight?
    pub fn has_uneven_edges(&self) -> bool {
        self.stretch().is_some_and(|most| {
            let least = self.mean() * self.mean() / most;
            self.width * self.enlarged * (most - least) / 2.0 > OUTLINE_TOL
        })
    }

    /// [`Self::one_weight`] for straight lines along a direction that the transform, which
    /// stretches `most` at most, keeps square to the one across it: each is as wide as the
    /// transform stretches what is across it, and its dashes as long as it stretches what is along
    /// it. A line may have points along it where it goes straight on. `None` for any other path, or
    /// lines whose weights differ.
    fn straight_scales(&self, bp: &BezPath, most: f64) -> Option<(f64, f64)> {
        let [a, b, c, d, ..] = self.xf.as_coeffs();
        let xf = Affine::new([a, b, c, d, 0.0, 0.0]);
        let inv = xf.inverse();
        let (mut scales, mut from): (Option<(f64, f64)>, Option<Point>) = (None, None);
        // Where the subpath goes so far: a corner or a turn back has a join.
        let mut before: Option<Vec2> = None;
        for el in bp.elements() {
            match *el {
                PathEl::MoveTo(p) => (from, before) = (Some(p), None),
                PathEl::LineTo(p) => {
                    let along = p - from.replace(p)?;
                    if along == Vec2::ZERO {
                        continue;
                    }
                    let straight_on = |b: Vec2| b.dot(along) > 0.0 && b.cross(along).abs() <= 1e-6 * b.hypot() * along.hypot();
                    if !before.replace(along).is_none_or(straight_on) {
                        return None;
                    }
                    let user = (inv * along.to_point()).to_vec2();
                    let across = (xf * Point::new(-user.y, user.x)).to_vec2();
                    let (weight, dashes) = (across.hypot() / user.hypot(), along.hypot() / user.hypot());
                    let same = scales.is_none_or(|(w, _)| (w - weight).abs() <= 1e-6 * most);
                    // Written so that a NaN is not accepted.
                    if !(along.dot(across).abs() <= 1e-6 * along.hypot() * across.hypot() && same) {
                        return None;
                    }
                    scales.get_or_insert((weight, dashes));
                }
                _ => return None,
            }
        }
        scales
    }

    /// The space the line is outlined in: how many times larger it is than the line's own, and what
    /// maps it into the document. It is as fine as the size the line is shown at asks for.
    fn outline_space(&self) -> (f64, Affine) {
        // A line of zero width is as thin as the device draws whatever the transform.
        let (k, placed) = match self.stretch().filter(|_| self.width > 0.0) {
            Some(most) => (most, self.xf * Affine::scale(most.recip())),
            None => (self.mean(), Affine::IDENTITY),
        };
        (k * self.enlarged, placed * Affine::scale(self.enlarged.recip()))
    }

    /// How many times larger than the line's own the weight and the dashes of the stroke
    /// [`Self::outline`] takes are.
    pub fn outline_scale(&self) -> f64 {
        self.outline_space().0
    }

    /// The outline of the line along `bp` (document space), to be filled by the non-zero rule, and
    /// how many path elements and dashes it took to make. `st` is the line as a stroke, its weight
    /// and dashes [`Self::outline_scale`] times as large. A line with too many dashes to cut, or with
    /// curves too far away to measure, is outlined without them. `within_limits`: `None` for such a
    /// line, for one with too many path elements, and for one whose curves are too many or too far
    /// away for an outline of bounded size.
    pub fn outline(&self, bp: &BezPath, mut st: StrokeLayer, within_limits: bool) -> Option<(BezPath, usize)> {
        // The work of measuring a curve grows with its size: one too far away, or with a point that
        // is no number, is not measured. A line that is no object of its own (a clip, or a path to
        // paint) keeps its dashes further out.
        let far = if within_limits { FAR } else { FAR * FAR };
        let (mut curves, mut measurable) = (0usize, true);
        for seg in bp.segments().filter(|seg| !matches!(seg, PathSeg::Line(_))) {
            let c = seg.to_cubic();
            curves += 1;
            measurable &= [c.p0, c.p1, c.p2, c.p3].iter().all(|p| p.x.abs() <= far && p.y.abs() <= far);
        }
        if within_limits {
            let near = |p: Point| p.x.abs() <= FAR && p.y.abs() <= FAR;
            let b = bp.control_box();
            let curves_fit = curves == 0 || (measurable && curves <= MAX_OUTLINED_CURVES && near(b.origin()) && near(Point::new(b.x1, b.y1)));
            if !curves_fit || bp.elements().len() > MAX_OUTLINED_ELEMENTS {
                return None;
            }
        }
        let (_, placed) = self.outline_space();
        let line = reopened(if placed == Affine::IDENTITY { bp.clone() } else { placed.inverse() * bp });
        // A dash pattern far finer than the path would make countless pieces.
        let period: f64 = st.dash.as_ref().map_or(0.0, |d| d.pattern.iter().sum());
        let periods = if st.dash.is_none() || period <= 0.0 {
            0.0
        } else if measurable {
            #[cfg(test)]
            DASHED_LINES_MEASURED.set(DASHED_LINES_MEASURED.get().saturating_add(1));
            line.perimeter(1e-3) / period
        } else {
            f64::INFINITY
        };
        let too_fine = st.dash.is_some() && !(period > 0.0 && periods < MAX_DASHES);
        // Each entry of the dash pattern in each period.
        let dashes = st.dash.as_ref().map_or(0.0, |d| periods * d.pattern.len() as f64) as usize;
        if within_limits {
            let too_many = curves > 0 && curves.saturating_add(dashes) > MAX_OUTLINED_CURVES;
            if too_many || too_fine || st.dash.as_ref().is_some_and(|d| dash(&line, d).is_none()) {
                return None;
            }
        }
        if too_fine {
            st.dash = None;
        }
        // The file's own stroke geometry: Trim Inner Stroke Lobes on Tight Curves does not apply.
        let mut outline = line_outline_untrimmed(&line, &st, st.width.min(MAX_IMPORT_OUTLINE_WIDTH), OUTLINE_TOL);
        // Each subpath starts the pattern again, however short it is.
        let subpaths = line.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count();
        let dashes = st.dash.as_ref().map_or(0, |d| dashes.saturating_add(subpaths.saturating_mul(d.pattern.len())));
        let work = line.elements().len().saturating_add(dashes).saturating_add(outline.elements().len());
        if placed != Affine::IDENTITY {
            outline.apply_affine(placed);
        }
        Some((outline, work))
    }
}

/// `bp` with a moveto wherever it goes on after a `closepath` without one: from the start of the
/// subpath just closed (PLRM 3rd ed., `closepath` in chapter 8; ISO 32000-1, 8.5.2.1).
fn reopened(bp: BezPath) -> BezPath {
    let draws = |el: &PathEl| !matches!(el, PathEl::MoveTo(_) | PathEl::ClosePath);
    if !bp.elements().windows(2).any(|w| matches!(w, [PathEl::ClosePath, next] if draws(next))) {
        return bp;
    }
    let (mut out, mut start, mut closed) = (BezPath::new(), Point::ZERO, false);
    for el in bp.elements() {
        if let PathEl::MoveTo(p) = el {
            start = *p;
        }
        if closed && draws(el) {
            out.move_to(start);
        }
        closed = matches!(el, PathEl::ClosePath);
        out.push(*el);
    }
    out
}
