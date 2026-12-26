//! Closed, concentric offsets of a Repeater shape guide.

use craft_geom::{Affine, BezPath, PathEl, Point, Rect, Shape, kurbo::Circle};
use serde::{Deserialize, Serialize};

use crate::repeater::MAX_REPEATER_CELLS;
use crate::repeater_path::{PathPlacement, PathSpacing, covering_steps, offset_guide, visit_path_guide, whole_steps};
use crate::repeater_radial::GuideWork;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ShapeGuide {
    #[default]
    Circle,
    Rectangle,
    Boundary,
}

/// The first concentric contour and its offsets, measured in the Repeater frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepeaterShapes {
    pub guide: ShapeGuide,
    /// Zero chooses the first radius from the boundary extent and the ring spacing.
    pub radius: f64,
    /// Positive values offset outward, negative values inward.
    pub ring_spacing: f64,
    /// Zero chooses as many rings as fit naturally.
    pub rings: u32,
}

impl Default for RepeaterShapes {
    fn default() -> Self {
        Self { guide: ShapeGuide::Circle, radius: 0.0, ring_spacing: 12.5, rings: 0 }
    }
}

impl RepeaterShapes {
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn valid(&self) -> bool {
        (0.0..=1e6).contains(&self.radius) && (0.001..=1e6).contains(&self.ring_spacing.abs()) && self.rings <= 1024
    }

    pub(crate) fn scale(&mut self, amount: f64) {
        self.radius = (self.radius * amount).clamp(0.0, 1e6);
        self.ring_spacing = self.ring_spacing.signum() * (self.ring_spacing.abs() * amount).clamp(0.001, 1e6);
    }

    pub(crate) fn visit<W: GuideWork>(
        &self,
        boundary: &BezPath,
        bounds: Rect,
        spacing: PathSpacing,
        shift: f64,
        work: &mut W,
        mut place: impl FnMut(PathPlacement, &mut W) -> Option<bool>,
    ) -> Option<()> {
        let limit = bounds.width().min(bounds.height()) / 2.0;
        let extent = if self.radius > 0.0 {
            self.radius
        } else if self.ring_spacing < 0.0 {
            limit
        } else {
            self.ring_spacing.min(limit / 2.0)
        };
        let guide = match self.guide {
            ShapeGuide::Circle => Circle::new(Point::ZERO, extent).to_path(0.05),
            ShapeGuide::Rectangle => Rect::new(-extent, -extent, extent, extent).to_path(0.05),
            ShapeGuide::Boundary => Affine::scale(extent / limit) * boundary,
        };
        let available = if self.ring_spacing > 0.0 { (limit - extent).max(0.0) } else { extent };
        let count = if self.rings > 0 {
            self.rings as usize
        } else {
            (whole_steps(available / self.ring_spacing.abs()) as usize).saturating_add(1).min(1024)
        };
        for contour in shape_guides(&guide, self.ring_spacing, count)? {
            if !visit_path_guide(&contour, spacing, shift, work, &mut place)? {
                break;
            }
        }
        Some(())
    }
}

/// Return the original guide and successive parallel contours. Positive spacing grows
/// the contour and negative spacing shrinks it, regardless of its winding direction.
/// A single original ring does not require a winding sign; offsets do.
/// An invalid guide or excessive work returns `None`.
pub fn shape_guides(guide: &BezPath, spacing: f64, count: usize) -> Option<Vec<BezPath>> {
    let elements = guide.elements();
    // The original ring keeps every closed contour; offsets need a single one.
    let contours = elements.iter().filter(|element| matches!(element, PathEl::MoveTo(_))).count();
    let all_closed = elements.windows(2).all(|pair| !matches!(pair[1], PathEl::MoveTo(_)) || matches!(pair[0], PathEl::ClosePath));
    if !(spacing.is_finite() && spacing != 0.0 && guide.is_finite())
        || !matches!(elements.last(), Some(PathEl::ClosePath))
        || contours == 0
        || !all_closed
        || (contours > 1 && count > 1)
    {
        return None;
    }
    let area = guide.area();
    let bounds = guide.bounding_box();
    let radius = 0.5 * bounds.width().min(bounds.height());
    // Inward rings at or beyond the collapse radius cannot generate a contour.
    let count = if spacing < 0.0 { count.min(covering_steps(radius / -spacing) as usize) } else { count };
    if !(area.is_finite() && radius.is_finite() && radius > 0.0)
        || (area == 0.0 && count > 1)
        || guide.elements().len() > MAX_REPEATER_CELLS
        || (spacing > 0.0 && count.saturating_mul(guide.elements().len()) > MAX_REPEATER_CELLS)
    {
        return None;
    }
    let mut result = Vec::new();
    let mut used = 0_usize;
    for index in 0..count {
        let distance = spacing * index as f64;
        if distance <= -radius {
            break;
        }
        let contour = if index == 0 {
            guide.clone()
        } else if distance < 0.0 {
            // Offset the filled region so inverted parts and collapsed lobes disappear.
            craft_pathops::try_offset_path(&craft_geom::PathData::from_bezpath(guide), distance, craft_pathops::Join::Miter, 4.0).ok()?.to_bezpath()
        } else {
            offset_guide(guide, -area.signum() * distance)
        };
        if contour.elements().is_empty() {
            if distance < 0.0 {
                break;
            }
            return None;
        }
        used = used.saturating_add(contour.elements().len());
        if used > MAX_REPEATER_CELLS {
            return None;
        }
        if index > 0 && contour.area().abs() <= 0.0 {
            break;
        }
        result.push(contour);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::shape_guides;
    use craft_geom::{BezPath, Rect, Shape};

    #[test]
    fn single_ring_accepts_canceling_lobes() {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        for point in [(20.0, 20.0), (0.0, 20.0), (20.0, 0.0)] {
            guide.line_to(point);
        }
        guide.close_path();
        assert_eq!(shape_guides(&guide, 3.0, 1).unwrap(), vec![guide.clone()]);
        assert!(shape_guides(&guide, 3.0, 2).is_none(), "ambiguous winding cannot choose offset direction");
        let mut open = BezPath::new();
        open.move_to((0.0, 0.0));
        open.line_to((20.0, 20.0));
        assert!(shape_guides(&open, 3.0, 1).is_none());
    }

    #[test]
    fn a_single_ring_keeps_every_closed_contour_of_a_compound_guide() {
        let mut donut = Rect::new(0.0, 0.0, 40.0, 40.0).to_path(0.1);
        donut.extend(Rect::new(10.0, 10.0, 30.0, 30.0).to_path(0.1));
        assert_eq!(shape_guides(&donut, 3.0, 1).unwrap(), vec![donut.clone()]);
        assert!(shape_guides(&donut, 3.0, 2).is_none(), "offsets still need a single contour");
        let mut unclosed = Rect::new(0.0, 0.0, 40.0, 40.0).to_path(0.1);
        unclosed.move_to((50.0, 50.0));
        unclosed.line_to((60.0, 50.0));
        unclosed.extend(Rect::new(10.0, 10.0, 30.0, 30.0).to_path(0.1));
        assert!(shape_guides(&unclosed, 3.0, 1).is_none(), "every contour must be closed");
    }

    #[test]
    fn collapsed_rings_do_not_consume_the_contour_budget() {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        for i in 1..100 {
            let angle = i as f64 * std::f64::consts::TAU / 100.0;
            guide.line_to((10.0 + 10.0 * angle.cos(), 10.0 + 10.0 * angle.sin()));
        }
        guide.close_path();
        assert_eq!(shape_guides(&guide, -20.0, 1024).unwrap(), vec![guide.clone()]);
        assert!(shape_guides(&guide, 1.0, super::MAX_REPEATER_CELLS).is_none());
    }

    #[test]
    fn inward_guides_keep_both_windings_and_stop_after_erosion() {
        let mut reversed = BezPath::new();
        reversed.move_to((0.0, 0.0));
        for point in [(0.0, 20.0), (40.0, 20.0), (40.0, 0.0)] {
            reversed.line_to(point);
        }
        reversed.close_path();
        let forward = Rect::new(0.0, 0.0, 40.0, 20.0).to_path(0.01);
        for guide in [&forward, &reversed] {
            let rings = shape_guides(guide, -3.0, 2).unwrap();
            assert_eq!(rings.len(), 2);
            assert!(guide.bounding_box().contains_rect(rings[1].bounding_box()));
            assert!(rings[1].area().abs() < guide.area().abs());
        }
        let mut diagonal = BezPath::new();
        diagonal.move_to((0.0, 0.0));
        for point in [(40.0, 40.0), (38.0, 42.0), (-2.0, 2.0)] {
            diagonal.line_to(point);
        }
        diagonal.close_path();
        assert_eq!(shape_guides(&diagonal, -3.0, 2).unwrap().len(), 1, "thin diagonal erodes before its bounds collapse");
    }

    #[test]
    fn inward_guides_remove_collapsed_spurs() {
        let mut guide = BezPath::new();
        guide.move_to((0.0, 0.0));
        for point in [(20.0, 0.0), (20.0, 8.0), (30.0, 8.0), (30.0, 12.0), (20.0, 12.0), (20.0, 20.0), (0.0, 20.0)] {
            guide.line_to(point);
        }
        guide.close_path();
        let contours = shape_guides(&guide, -3.0, 2).unwrap();
        assert_eq!(contours.len(), 2);
        let inner = contours[1].bounding_box();
        assert!(inner.width() > 0.0 && inner.height() > 0.0);
        assert!(inner.x1 <= 20.0, "collapsed spur must be removed: {inner:?}");
        assert!(shape_guides(&guide, f64::NAN, 2).is_none());
    }

    #[test]
    fn outward_offsets_grow_for_either_winding_direction() {
        let bounds = Rect::new(0.0, 0.0, 40.0, 20.0);
        let rightward = bounds.to_path(0.01);
        let mut leftward = BezPath::new();
        leftward.move_to((0.0, 0.0));
        leftward.line_to((0.0, 20.0));
        leftward.line_to((40.0, 20.0));
        leftward.line_to((40.0, 0.0));
        leftward.close_path();
        for guide in [&rightward, &leftward] {
            let contours = shape_guides(guide, 5.0, 3).expect("closed guide");
            assert_eq!(contours.len(), 3);
            assert_eq!(contours.last().map(Shape::bounding_box), Some(bounds.inflate(10.0, 10.0)));
            assert!(contours.windows(2).all(|pair| pair[1].bounding_box().contains_rect(pair[0].bounding_box())));
        }
    }

    #[test]
    fn inward_offsets_stop_when_the_shape_collapses() {
        let guide = Rect::new(0.0, 0.0, 40.0, 20.0).to_path(0.01);
        let contours = shape_guides(&guide, -5.0, 5).expect("closed guide");
        assert_eq!(contours.len(), 2);
        assert!(contours[1].area().abs() < contours[0].area().abs());
    }
}
