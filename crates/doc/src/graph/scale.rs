//! The value scales of a graph with axes: the range and the tick step its data and settings give each value axis.

use super::{GraphKind, GraphSpec, MAX_GRAPH_CATEGORIES, ValueAxisSide};

/// A "nice" axis: (min, max, step).
pub fn nice_axis(lo: f64, hi: f64, ticks: usize) -> (f64, f64, f64) {
    let (lo, hi) = if (hi - lo).abs() < 1e-12 { (lo.min(0.0), lo.max(0.0) + 1.0) } else { (lo, hi) };
    let n = if ticks == 0 { 5 } else { ticks.clamp(1, 100) } as f64;
    let raw = (hi - lo) / n;
    let mag = 10f64.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw - 1e-12).unwrap_or(10.0 * mag);
    ((lo / step).floor() * step, (hi / step).ceil() * step, step)
}

/// A value axis: with both `min` and `max` set (Graph Type › Tick Values › Override Calculated Values), exactly that
/// range split into `ticks` divisions (5 when automatic); otherwise a nice axis around the data, using whichever bound
/// was given.
pub fn value_axis(ticks: usize, axis_min: Option<f64>, axis_max: Option<f64>, lo: f64, hi: f64) -> (f64, f64, f64) {
    match (axis_min, axis_max) {
        (Some(min), Some(max)) if max > min && (max - min).is_finite() => {
            let n = if ticks == 0 { 5 } else { ticks.clamp(1, 100) } as f64;
            (min, max, (max - min) / n)
        }
        _ => {
            // An override too wide for f64 (or NaN) gives a non-finite axis, which would reach `clamp` with NaN bounds
            // and panic: fall back to the data, then to 0..1.
            let finite = |(a, b, s): (f64, f64, f64)| a.is_finite() && b.is_finite() && s.is_finite() && b > a && s > 0.0;
            [nice_axis(axis_min.unwrap_or(lo), axis_max.unwrap_or(hi), ticks), nice_axis(lo, hi, ticks)]
                .into_iter()
                .find(|&a| finite(a))
                .unwrap_or((0.0, 1.0, 0.2))
        }
    }
}

/// How far along a value axis of the scale `(min, max, step)` its zero is, or the end nearest it: 0 at the axis' least
/// value, 1 at its greatest.
pub fn zero_fraction((lo, hi, _): (f64, f64, f64)) -> f64 {
    (0.0f64.clamp(lo, hi) - lo) / (hi - lo)
}

/// The data a value range is read from: each series' type, the cells (a blank is `None`), which series use the right
/// axis' own scale, and the number of categories.
pub struct Values<'a> {
    pub kinds: &'a [GraphKind],
    pub cells: &'a [Vec<Option<f64>>],
    pub on_right: &'a [bool],
    pub ncat: usize,
}

impl Values<'_> {
    fn cell(&self, c: usize, s: usize) -> Option<f64> {
        self.cells.get(c).and_then(|r| r.get(s)).copied().flatten()
    }

    fn axis(&self, s: usize) -> usize {
        usize::from(self.on_right.get(s).copied().unwrap_or(false))
    }

    /// The value range per axis (stacked graphs stack positives and negatives separately), and a scatter's x range.
    pub fn range(&self, scatter: bool) -> ([f64; 2], [f64; 2], f64, f64) {
        let (mut lo, mut hi) = ([0.0f64; 2], [0.0f64; 2]);
        let (mut xlo, mut xhi) = (f64::MAX, f64::MIN);
        for c in 0..self.ncat {
            if !scatter {
                for (a, (lo, hi)) in lo.iter_mut().zip(hi.iter_mut()).enumerate() {
                    self.extend(c, a, (lo, hi));
                }
            } else {
                for s in (0..self.kinds.len()).step_by(2) {
                    if let (Some(y), Some(x)) = (self.cell(c, s), self.cell(c, s + 1)) {
                        hi[0] = hi[0].max(y);
                        lo[0] = lo[0].min(y);
                        xlo = xlo.min(x);
                        xhi = xhi.max(x);
                    }
                }
            }
        }
        (lo, hi, xlo, xhi)
    }

    /// Widen the range of axis `a` by category `c`'s values.
    fn extend(&self, c: usize, a: usize, (lo, hi): (&mut f64, &mut f64)) {
        let val = |s: usize| self.cell(c, s).unwrap_or(0.0);
        let on = |s: &usize, kinds: &[GraphKind]| self.axis(*s) == a && self.kinds.get(*s).is_some_and(|k| kinds.contains(k));
        // Stacked columns (or bars) stack together, and so do areas; other series count one value each.
        for stack in [[GraphKind::StackedColumn, GraphKind::StackedBar], [GraphKind::Area, GraphKind::Area]] {
            let members = || (0..self.kinds.len()).filter(|s| on(s, &stack));
            *hi = hi.max(members().map(|s| val(s).max(0.0)).sum());
            *lo = lo.min(members().map(|s| val(s).min(0.0)).sum());
        }
        let single = |s: &usize| on(s, &[GraphKind::Column, GraphKind::Bar, GraphKind::Line]);
        for v in (0..self.kinds.len()).filter(single).filter_map(|s| self.cell(c, s)) {
            *hi = hi.max(v);
            *lo = lo.min(v);
        }
    }
}

impl GraphSpec {
    /// Which of the graph's series are measured against the right axis' own scale: none without Separate Scales and a
    /// value axis on both sides, nor in a bar or scatter graph, which has one scale.
    pub fn series_on_right_scale(&self) -> Vec<bool> {
        let mut on_right = vec![false; self.series_count()];
        let one_scale = matches!(self.kind, GraphKind::Bar | GraphKind::StackedBar | GraphKind::Scatter);
        if self.separate_scales && self.value_axis == ValueAxisSide::Both && !one_scale {
            for s in &self.right_series {
                if let Some(right) = on_right.get_mut(*s) {
                    *right = true;
                }
            }
        }
        on_right
    }

    /// The scales the left (or only) and the right value axis are drawn with, each (min, max, step), when the values on
    /// them are from `lo` to `hi` ([`Values::range`]) and `on_right` tells which series are on the right one
    /// ([`Self::series_on_right_scale`]). An axis with no series of its own shows the other one's scale.
    pub fn scales_of_range(&self, on_right: &[bool], lo: [f64; 2], hi: [f64; 2]) -> [(f64, f64, f64); 2] {
        let left = value_axis(self.ticks, self.axis_min, self.axis_max, lo[0], hi[0]);
        if !on_right.contains(&true) {
            return [left; 2];
        }
        let right = value_axis(self.right_ticks, self.right_axis_min, self.right_axis_max, lo[1], hi[1]);
        if on_right.contains(&false) { [left, right] } else { [right; 2] }
    }

    /// The scales the left (or only) and the right value axis are drawn with, each (min, max, step), in a graph that has
    /// such axes: any but a pie or radar graph. `cells` are the graph's own ([`Self::cells`]).
    pub fn value_scales(&self, cells: &[Vec<Option<f64>>]) -> [(f64, f64, f64); 2] {
        let kinds: Vec<GraphKind> = (0..self.series_count()).map(|s| self.series_kind(s)).collect();
        let on_right = self.series_on_right_scale();
        let ncat = self.rows.len().clamp(1, MAX_GRAPH_CATEGORIES);
        let values = Values { kinds: &kinds, cells, on_right: &on_right, ncat };
        let (lo, hi, ..) = values.range(self.kind == GraphKind::Scatter);
        self.scales_of_range(&on_right, lo, hi)
    }
}
