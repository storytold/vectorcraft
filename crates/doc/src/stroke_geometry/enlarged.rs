//! Strokes outlined at the size they are shown at.
//!
//! Outlining fits curves to a fixed tolerance ([`OUTLINE_TOL`](super::OUTLINE_TOL)) and drops
//! slivers. Character strokes are drawn in the space of their type, whose transform can enlarge them
//! a thousandfold, so the writers outline such a stroke in a space enlarged by about as much and
//! scale it back.

use craft_geom::{FillRule, PathData};
use kurbo::{Affine, BezPath};
use vectorcraft_color::{ContourGradient, Paint};

use super::outline::{enlarged, needs_outline};
use super::{MIN_DASH_ENTRY, contour_region, loses_inner_lobe, stroke_pieces, trims_inner_lobes, try_outline_region, with_enlarged_lobe_cutoff};
use crate::image_quad::max_stretch;
use crate::{MAX_COORD, StrokeLayer};

/// A stroke and its path in a space enlarged by `scale`.
#[derive(Clone, Debug)]
pub struct EnlargedStroke {
    /// The path, enlarged.
    pub path: BezPath,
    /// The stroke with its weight, dashes and placed paint enlarged. A dash pattern too fine to
    /// draw at the stroke's own size is left out: the canvas draws such a stroke solid.
    pub stroke: StrokeLayer,
    /// How many times larger than its own space the stroke is.
    pub scale: f64,
}

impl EnlargedStroke {
    /// Stroke `st` of constant width along `bp`, enlarged by `scale`. The distance of a contour
    /// gradient stops at [`ContourGradient::MAX_DISTANCE`], and an outward one paints no farther. Its
    /// stops then keep their distance from the outline, those farther away at an offset past 1.
    pub fn new(bp: &BezPath, st: &StrokeLayer, scale: f64) -> Self {
        let xf = Affine::scale(scale);
        let mut stroke = st.clone();
        stroke.width *= scale;
        stroke.dash = stroke.dash.filter(|d| d.pattern.iter().any(|v| *v > MIN_DASH_ENTRY));
        if let Some(dash) = &mut stroke.dash {
            dash.scale(scale);
        }
        match &mut stroke.paint {
            Paint::Gradient(g) => {
                g.transform(xf);
                // The distance of a contour gradient is a length of the space it is drawn in, also the
                // default one of a gradient that stores none.
                if let Some(mut contour) = g.contour().filter(|c| c.valid()) {
                    let distance = contour.distance * scale;
                    contour.distance = distance.min(ContourGradient::MAX_DISTANCE);
                    if distance > contour.distance {
                        for stop in &mut g.gradient.stops {
                            stop.offset *= (distance / contour.distance) as f32;
                        }
                    }
                    g.contour = Some(contour);
                }
            }
            Paint::Pattern { xf: placed, .. } => *placed = xf * *placed,
            _ => {}
        }
        Self { path: xf * bp, stroke, scale }
    }

    /// Run `f`, which outlines the enlarged stroke, trimming the inner lobes that the stroke loses
    /// at its own size, where the canvas decides which it trims.
    pub fn outlined<R>(&self, f: impl FnOnce() -> R) -> R {
        with_enlarged_lobe_cutoff(self.scale, f)
    }

    /// The clean area the enlarged stroke paints, in the enlarged space. `None` when it cannot be
    /// outlined completely.
    pub fn region(&self, rule: FillRule) -> Option<PathData> {
        let path = PathData::from_bezpath(&self.path);
        self.outlined(|| match &self.stroke.paint {
            Paint::Gradient(g) if g.contour().is_some() => contour_region(&path, rule, &self.stroke, 0.0).ok(),
            _ => try_outline_region(&path, rule, &self.stroke).ok(),
        })
    }

    /// [`Self::region`] of a stroke whose own space `shown` places. Where that draws the enlarged
    /// stroke larger still, its area is outlined larger by the rest, unless that is too complex to
    /// outline.
    fn region_shown(&self, rule: FillRule, shown: Affine) -> Option<PathData> {
        let rest = shown * Affine::scale(self.scale.recip());
        let more = max_stretch(rest);
        let larger = || {
            let (path, stroke, back) = enlarged(&self.path, &self.stroke, rest)?;
            Some(Self { path, stroke, scale: self.scale * more }.region(rule)?.transformed(back))
        };
        (more > 1.0 + 1e-6).then(larger).flatten().or_else(|| self.region(rule))
    }
}

/// Does a writer fill the outline of `st` along `bp`, as [`for_writer`](super::for_writer) decides,
/// rather than write a plain stroke?
pub fn writes_outline(bp: &BezPath, st: &StrokeLayer) -> bool {
    needs_outline(&stroke_pieces(bp, st), st) || (trims_inner_lobes() && loses_inner_lobe(bp, st))
}

/// The whole number of times to enlarge a stroke of `width` along `bp` before outlining it, when it
/// is shown through `xf`: the most `xf` stretches any direction, rounded up, or less for a path that
/// would pass [`MAX_COORD`]. `None` when `xf` enlarges nothing or there is no room to enlarge.
fn enlargement(bp: &BezPath, width: f64, xf: Affine) -> Option<f64> {
    let stretch = max_stretch(xf);
    let b = bp.control_box();
    let reach = b.x0.abs().max(b.x1.abs()).max(b.y0.abs()).max(b.y1.abs()) + width;
    if !stretch.is_finite() || !reach.is_finite() {
        return None;
    }
    // Rotations stretch by a little more or less than 1.
    let scale = (stretch - 1e-6).ceil().min((MAX_COORD / reach).floor());
    (scale > 1.0).then_some(scale)
}

/// Stroke `st` along `bp`, shown through `xf`, enlarged for a writer that would fill its outline,
/// and, for a paint drawn over the stroke's area (`area`, as for a pattern), that area. `None` when
/// the stroke is written at its own size: `xf` does not enlarge it, it is a plain stroke, or its
/// area cannot be outlined completely when enlarged.
pub fn enlarged_for_writer(bp: &BezPath, rule: FillRule, st: &StrokeLayer, xf: Affine, area: bool) -> Option<(EnlargedStroke, Option<PathData>)> {
    let scale = enlargement(bp, st.width, xf)?;
    if !area && !writes_outline(bp, st) {
        return None;
    }
    let enlarged = EnlargedStroke::new(bp, st, scale);
    let region = if area { Some(enlarged.region_shown(rule, xf)?) } else { None };
    Some((enlarged, region))
}
