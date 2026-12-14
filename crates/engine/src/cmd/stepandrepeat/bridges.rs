//! Remove physical-width bridges from a closed contour while keeping its original curves on either side.

use craft_geom::kurbo::{Affine, BezPath, ParamCurve, ParamCurveArclen, PathSeg};
use craft_geom::{ArcPath, PathData};
use vectorcraft_doc::{Appearance, AppearanceItem};

const ACCURACY: f64 = 1e-6;
const MAX_BRIDGES: usize = 512;

/// Even an open base path can draw a closed silhouette if its inherited paint or live effects replace the geometry.
pub(super) fn plain_cut(appearance: &Appearance, remove_fills: bool) -> bool {
    (remove_fills || !appearance.has_drawn_fill())
        && !appearance.effects.iter().any(|effect| effect.visible)
        && !appearance.items.iter().any(|item| match item {
            AppearanceItem::Stroke(stroke) if stroke.visible && !stroke.paint.is_none() => {
                stroke.effects.iter().any(|effect| effect.visible)
                    || stroke.brush.is_some()
                    || stroke.start_arrow.is_some()
                    || stroke.end_arrow.is_some()
            }
            _ => false,
        })
}

pub(super) enum Frequency {
    Count(usize),
    Spacing(f64),
}

/// A bridge's width is measured along the contour in document points.
pub(super) struct Bridges {
    pub width: f64,
    pub frequency: Frequency,
    pub at_extremes: bool,
}

impl Bridges {
    pub fn cut(&self, contour: &PathData) -> Result<PathData, &'static str> {
        let [shape] = contour.subpaths.as_slice() else { return Err("choose one closed contour for bridges") };
        if !shape.closed {
            return Err("choose one closed contour for bridges");
        }
        let mut segments = Vec::new();
        let mut total = 0.0;
        for segment in contour.to_bezpath().segments() {
            let length = segment.arclen(ACCURACY);
            if !length.is_finite() {
                return Err("the cut contour has an invalid length");
            }
            if length > ACCURACY {
                segments.push((total, length, segment));
                total += length;
            }
        }
        let count = match self.frequency {
            Frequency::Count(count) => count,
            Frequency::Spacing(spacing) => (total / spacing).ceil().max(1.0) as usize,
        };
        if !(1..=MAX_BRIDGES).contains(&count) {
            return Err("use between 1 and 512 bridges per contour");
        }
        if !total.is_finite() || !self.width.is_finite() || self.width <= 0.0 || self.width * count as f64 >= total {
            return Err("the bridges must leave room to cut the contour");
        }
        let centers = self.centers(contour, total, count)?;
        let mut output = BezPath::new();
        for (i, center) in centers.iter().enumerate() {
            let next = centers.get(i + 1).copied().unwrap_or(centers[0] + total);
            let start = center + self.width / 2.0;
            let end = next - self.width / 2.0;
            if end - start <= ACCURACY {
                return Err("the bridges overlap on the contour");
            }
            let mut first = true;
            if start < total {
                append_range(&mut output, &segments, start, end.min(total), &mut first);
            }
            if end > total {
                append_range(&mut output, &segments, (start - total).max(0.0), end - total, &mut first);
            }
        }
        Ok(PathData::from_bezpath(&output))
    }

    fn centers(&self, contour: &PathData, total: f64, count: usize) -> Result<Vec<f64>, &'static str> {
        if !self.at_extremes {
            return Ok((0..count).map(|i| (i as f64 + 0.5) * total / count as f64).collect());
        }
        let arc = ArcPath::new(contour);
        let mut centers = Vec::with_capacity(count);
        // Top, bottom, left and right. Rotate only the measurement space, keeping the distance on the original curve.
        for turn in [0.0, std::f64::consts::PI, std::f64::consts::FRAC_PI_2, -std::f64::consts::FRAC_PI_2] {
            if centers.len() == count {
                break;
            }
            if let Some(at) = arc.topmost(Affine::rotate(turn)) {
                let at = (at / arc.len() * total).rem_euclid(total);
                if centers.iter().all(|old: &f64| (old - at).abs().min(total - (old - at).abs()) > ACCURACY) {
                    centers.push(at);
                }
            }
        }
        if centers.is_empty() {
            centers.push(0.0);
        }
        centers.sort_by(f64::total_cmp);
        loop {
            let end = centers[0] + total;
            let (start, end) = centers
                .iter()
                .copied()
                .zip(centers.iter().skip(1).copied().chain([end]))
                .max_by(|&(a, b), &(c, d)| (b - a).total_cmp(&(d - c)))
                .unwrap_or((0.0, total));
            let fits_spacing = match self.frequency {
                Frequency::Count(_) => true,
                Frequency::Spacing(spacing) => end - start <= spacing + ACCURACY,
            };
            if centers.len() >= count && fits_spacing {
                return Ok(centers);
            }
            if centers.len() == MAX_BRIDGES {
                return Err("use between 1 and 512 bridges per contour");
            }
            let at = start.midpoint(end).rem_euclid(total);
            centers.insert(centers.partition_point(|old| *old < at), at);
        }
    }
}

fn append_range(out: &mut BezPath, segments: &[(f64, f64, PathSeg)], start: f64, end: f64, first: &mut bool) {
    let i = segments.partition_point(|(at, length, _)| at + length <= start);
    for &(at, length, segment) in &segments[i..] {
        if at >= end {
            break;
        }
        let low = (start - at).max(0.0);
        let high = (end - at).min(length);
        let t0 = segment.inv_arclen(low, ACCURACY);
        let t1 = segment.inv_arclen(high, ACCURACY);
        let part = segment.subsegment(t0..t1);
        if std::mem::take(first) {
            out.move_to(part.start());
        }
        match part {
            PathSeg::Line(line) => out.line_to(line.p1),
            PathSeg::Quad(quad) => out.quad_to(quad.p1, quad.p2),
            PathSeg::Cubic(cubic) => out.curve_to(cubic.p1, cubic.p2, cubic.p3),
        }
    }
}
