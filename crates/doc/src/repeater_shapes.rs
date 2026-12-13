//! Closed, concentric offsets of a Repeater shape guide.

use craft_geom::{Affine, BezPath, PathEl, Point, Rect, Shape, kurbo::Circle};
use serde::{Deserialize, Serialize};

use crate::repeater::MAX_REPEATER_CELLS;
use crate::repeater_path::{PathPlacement, PathSpacing, offset_guide, visit_path_guide};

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

    pub(crate) fn visit(
        &self,
        boundary: &BezPath,
        bounds: Rect,
        spacing: PathSpacing,
        shift: f64,
        work: &mut usize,
        mut place: impl FnMut(PathPlacement, &mut usize) -> Option<bool>,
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
        let count =
            if self.rings > 0 { self.rings as usize } else { ((available / self.ring_spacing.abs()).floor() as usize).saturating_add(1).min(1024) };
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
/// An invalid guide or excessive work returns `None`.
pub fn shape_guides(guide: &BezPath, spacing: f64, count: usize) -> Option<Vec<BezPath>> {
    if !(spacing.is_finite() && spacing != 0.0 && guide.is_finite())
        || !matches!(guide.elements().last(), Some(PathEl::ClosePath))
        || guide.elements().iter().filter(|element| matches!(element, PathEl::MoveTo(_))).count() != 1
    {
        return None;
    }
    let area = guide.area();
    let bounds = guide.bounding_box();
    let radius = 0.5 * bounds.width().min(bounds.height());
    if !(area.is_finite() && area != 0.0 && radius > 0.0) || count.saturating_mul(guide.elements().len()) > MAX_REPEATER_CELLS {
        return None;
    }
    let mut result = Vec::new();
    let mut used = 0_usize;
    for index in 0..count {
        let distance = spacing * index as f64;
        if distance <= -radius {
            break;
        }
        let contour = if index == 0 { guide.clone() } else { offset_guide(guide, -area.signum() * distance) };
        used = used.saturating_add(contour.elements().len());
        if contour.elements().is_empty() || used > MAX_REPEATER_CELLS {
            return None;
        }
        if contour.area() * area.signum() <= 0.0 {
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
