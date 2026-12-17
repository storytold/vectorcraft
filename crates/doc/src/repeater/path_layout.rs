//! Repeater options and guide construction for layouts based on one or more paths.

use craft_geom::kurbo::{Ellipse, Shape};
use craft_geom::{Affine, BezPath, Point, Rect, shapes};
use serde::{Deserialize, Serialize};

use super::LayoutWork;
use crate::repeater_path::{PathPlacement, PathSpacing, offset_guide, visit_path_placements, wave_guide};

/// The geometry that places a Repeater's copies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepeaterGeometry {
    #[default]
    Grid,
    AlongPath,
    OffsetPath,
    ZigZag,
    Waves,
}

/// The guide shape before offsets or placement. Default means the boundary for Along Path
/// and a horizontal line for Offset Path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuideShape {
    #[default]
    Default,
    Line,
    Ellipse,
    Rectangle,
}

/// Where copies sit on a guide.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathMode {
    #[default]
    Distance,
    Nodes,
    NodesAndSegments,
}

/// The smallest gap, in points, when the gap is the distance between ZigZag or Waves guide centers
/// ([`RepeaterPath::uses_fixed_segment_gap`]).
pub const MIN_FIXED_SEGMENT_GAP: f64 = 0.001;

/// Options shared by the path geometries. Distances are points in the Repeater's frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepeaterPath {
    pub mode: PathMode,
    pub shape: GuideShape,
    pub shift: f64,
    pub scaling: f64,
    pub spacing: f64,
    pub rotate_by_path: bool,
    pub scaled_path: bool,
    pub proportional_scaling: bool,
    pub fixed_count: u32,
    pub fixed_stripes: u32,
    pub gap: f64,
    pub amplitude: f64,
    pub frequency: f64,
    pub fixed_segments: u32,
    pub fixed_segment_gap: bool,
}

impl Default for RepeaterPath {
    fn default() -> Self {
        Self {
            mode: PathMode::Distance,
            shape: GuideShape::Default,
            shift: 0.0,
            scaling: 100.0,
            spacing: 12.5,
            rotate_by_path: false,
            scaled_path: true,
            proportional_scaling: true,
            fixed_count: 0,
            fixed_stripes: 0,
            gap: 10.0,
            amplitude: 10.0,
            frequency: 3.0,
            fixed_segments: 0,
            fixed_segment_gap: false,
        }
    }
}

impl RepeaterPath {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Whether `gap` is the distance between guide centers in `geometry`: Fixed Segment Gap on in
    /// ZigZag or Waves with no fixed segment count. The gap is then at least [`MIN_FIXED_SEGMENT_GAP`].
    pub fn uses_fixed_segment_gap(&self, geometry: RepeaterGeometry) -> bool {
        self.fixed_segment_gap && self.fixed_segments == 0 && matches!(geometry, RepeaterGeometry::ZigZag | RepeaterGeometry::Waves)
    }

    /// Whether every option is a value `geometry` takes.
    pub fn valid(&self, geometry: RepeaterGeometry) -> bool {
        (-1e6..=1e6).contains(&self.shift)
            && (0.0..=1000.0).contains(&self.scaling)
            && (0.001..=1e6).contains(&self.spacing)
            && (0.0..=1e6).contains(&self.gap)
            && (!self.uses_fixed_segment_gap(geometry) || self.gap >= MIN_FIXED_SEGMENT_GAP)
            && (0.0..=1e6).contains(&self.amplitude)
            && (0.1..=256.0).contains(&self.frequency)
            && self.fixed_count <= 10_000
            && self.fixed_stripes <= 1024
            && self.fixed_segments <= 1024
    }

    pub(super) fn visit<'w>(
        &self,
        geometry: RepeaterGeometry,
        local: &BezPath,
        size: Rect,
        source_height: f64,
        work: &mut LayoutWork<'w>,
        mut place: impl FnMut(PathPlacement, &mut LayoutWork<'w>) -> Option<bool>,
    ) -> Option<()> {
        let spacing = match self.mode {
            PathMode::Nodes => PathSpacing::Nodes { segment_centers: false },
            PathMode::NodesAndSegments => PathSpacing::Nodes { segment_centers: true },
            PathMode::Distance if self.fixed_count > 0 => PathSpacing::Count(self.fixed_count as usize),
            PathMode::Distance => PathSpacing::Distance(self.spacing),
        };
        // `place` charges each sampled candidate, rejected ones included, so sampling stops at
        // the work allowance or wherever `place` stops it.
        let mut visit_guide = |guide: &BezPath, work: &mut LayoutWork<'w>| {
            work.charge(guide.elements().len())?;
            let mut more = true;
            visit_path_placements(guide, spacing, self.shift, |at| {
                more = place(at, work)?;
                Some(more)
            })?;
            Some(more)
        };
        if geometry == RepeaterGeometry::AlongPath {
            let guide = if self.shape == GuideShape::Default { local.clone() } else { self.guide(size) };
            visit_guide(&guide, work)?;
            return Some(());
        }
        let offsets = geometry == RepeaterGeometry::OffsetPath;
        let fixed = if offsets { self.fixed_stripes } else { self.fixed_segments };
        let content_height = source_height * self.scaling / 100.0;
        let natural_step = if self.fixed_segment_gap && !offsets { self.gap } else { content_height + self.gap };
        if offsets && matches!(self.shape, GuideShape::Rectangle | GuideShape::Ellipse) {
            let area = self.guide_bounds(size);
            let (width, height) = (area.width(), area.height());
            let depth = width.min(height) / 2.0;
            if !(depth > 0.0 && width.is_finite() && height.is_finite()) {
                return None;
            }
            let step = if fixed > 0 { depth / f64::from(fixed) } else { natural_step.max(0.001).min(depth) };
            let count = if fixed > 0 { fixed as usize } else { ((depth / step).ceil() as usize).clamp(1, 1024) };
            // Leave room at both ends of the inset range so every ring has positive size.
            let first = (depth - (count - 1) as f64 * step) / 2.0;
            for i in 0..count {
                let inset = first + i as f64 * step;
                if !visit_guide(&self.guide_in(area.inflate(-inset, -inset)), work)? {
                    break;
                }
            }
            return Some(());
        }
        let base = offsets.then(|| self.guide(size));
        let step = if fixed > 0 { size.height() / f64::from(fixed) } else { natural_step.max(0.001) };
        let count = if fixed > 0 { fixed as usize } else { ((size.height() / step).floor() as usize).saturating_add(1).min(1024) };
        let center = size.center().y;
        for i in 0..count {
            let offset = (i as f64 - (count - 1) as f64 / 2.0) * step;
            let guide = match &base {
                Some(path) => offset_guide(path, offset),
                None => wave_guide(size.x0, size.x1, center + offset, self.amplitude, self.frequency, geometry == RepeaterGeometry::ZigZag),
            };
            if !visit_guide(&guide, work)? {
                break;
            }
        }
        Some(())
    }

    fn guide(&self, area: Rect) -> BezPath {
        self.guide_in(self.guide_bounds(area))
    }

    fn guide_bounds(&self, area: Rect) -> Rect {
        let mut area = if self.scaled_path { area } else { Rect::from_center_size(area.center(), (100.0, 100.0)) };
        if self.proportional_scaling && matches!(self.shape, GuideShape::Ellipse | GuideShape::Rectangle) {
            let side = area.width().min(area.height());
            area = Rect::from_center_size(area.center(), (side, side));
        }
        area
    }

    fn guide_in(&self, area: Rect) -> BezPath {
        match self.shape {
            GuideShape::Default | GuideShape::Line => {
                let y = area.center().y;
                let mut line = BezPath::new();
                line.move_to(Point::new(area.x0, y));
                line.line_to(Point::new(area.x1, y));
                line
            }
            GuideShape::Ellipse => {
                // Normalize the ellipse before approximation and bound the number of cubic segments.
                let scale = area.width().max(area.height());
                let normalized = Rect::from_center_size(Point::ZERO, (area.width() / scale, area.height() / scale));
                let mut ellipse = Ellipse::from_rect(normalized).to_path((0.05 / scale).max(1e-6));
                ellipse.close_path();
                (Affine::translate(area.center().to_vec2()) * Affine::scale(scale)) * ellipse
            }
            GuideShape::Rectangle => shapes::rectangle(area).to_bezpath(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejected_candidates_do_not_consume_the_drawing_budget() {
        let path = RepeaterPath { spacing: 0.001, fixed_stripes: 3, ..RepeaterPath::default() };
        let mut work = LayoutWork::new(300_000, None);
        let mut accepted = None;
        let area = Rect::new(0.0, 0.0, 100.0, 30.0);
        path.visit(RepeaterGeometry::OffsetPath, &BezPath::new(), area, 10.0, &mut work, |place, work| {
            work.charge(1)?;
            if place.at.y > 20.0 {
                accepted = Some(place.at);
                return Some(false);
            }
            Some(true)
        })
        .unwrap();
        assert!((accepted.unwrap().y - 25.0).abs() < 1e-6);
        assert!(work.left < 100_000, "the first two guides used more than the drawing cap");
    }

    #[test]
    fn sampling_stops_where_the_caller_stops_accepting_copies() {
        let path = RepeaterPath { spacing: 0.001, shape: GuideShape::Line, ..RepeaterPath::default() };
        let area = Rect::new(0.0, 0.0, 1000.0, 10.0);
        let mut work = LayoutWork::new(2_000_000, None);
        let mut accepted = 0;
        crate::repeater_path::SAMPLED_PLACEMENTS.with(|n| n.set(0));
        path.visit(RepeaterGeometry::AlongPath, &BezPath::new(), area, 10.0, &mut work, |_, work| {
            work.charge(1)?;
            accepted += 1;
            Some(accepted < 100)
        })
        .unwrap();
        assert_eq!(accepted, 100);
        assert_eq!(crate::repeater_path::SAMPLED_PLACEMENTS.with(|n| n.get()), 100, "no placement is sampled past the last accepted one");
    }

    #[test]
    fn a_zero_gap_is_refused_only_where_it_spaces_guide_centers() {
        let flagged = RepeaterPath { fixed_segment_gap: true, gap: 0.0, ..RepeaterPath::default() };
        for geometry in [RepeaterGeometry::ZigZag, RepeaterGeometry::Waves] {
            assert!(!flagged.valid(geometry), "{geometry:?}");
            assert!(RepeaterPath { fixed_segments: 3, ..flagged.clone() }.valid(geometry), "{geometry:?} with a fixed count");
        }
        for geometry in [RepeaterGeometry::Grid, RepeaterGeometry::AlongPath, RepeaterGeometry::OffsetPath] {
            assert!(flagged.valid(geometry), "{geometry:?}");
        }
    }
}
