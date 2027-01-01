//! Options and placements for the Repeater's radial geometries.

use craft_geom::{BezPath, Point, Rect};
use serde::{Deserialize, Serialize};

use crate::repeater_path::{PathPlacement, covering_steps, visit_path_placements};
use crate::repeater_radial::{
    PolygonalSpec, RadialExtent, RingSpacing, SpiralSpec, checked_polygonal_guide, checked_spiral_guide, sunflower_select, visit_concentric_guides,
    visit_swirling_guides,
};

use super::{LayoutWork, RepeaterGeometry, RepeaterPath};

fn radial_extent(area: Rect, inner: f64) -> RadialExtent {
    let outer = (area.width() / 2.0).hypot(area.height() / 2.0);
    RadialExtent { center: area.center(), inner, outer, rotation: 0.0 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpiralShape {
    #[default]
    Circle,
    Square,
    Triangle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SpiralSide {
    #[default]
    Straight,
    Curved,
}

/// Radial Repeater settings. Radii and gaps are points, angular settings are degrees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepeaterRadial {
    pub inner_radius: f64,
    pub gap: f64,
    pub fixed_rings: u32,
    pub ring_shift: f64,
    pub insert_center: bool,
    pub shape: SpiralShape,
    pub inner_turns: f64,
    pub decay: f64,
    pub reversed: bool,
    pub clockwise: bool,
    pub side_shape: SpiralSide,
    pub sides: u32,
    pub bending: f64,
    pub spinning: f64,
    pub corner: f64,
    pub arms: u32,
    pub twirl: f64,
    pub stretch: f64,
    pub density: f64,
    pub absolute_spacing: bool,
}

impl Default for RepeaterRadial {
    fn default() -> Self {
        Self {
            inner_radius: 0.0,
            gap: 12.5,
            fixed_rings: 0,
            ring_shift: 0.0,
            insert_center: true,
            shape: SpiralShape::Circle,
            inner_turns: 0.0,
            decay: 0.0,
            reversed: false,
            clockwise: true,
            side_shape: SpiralSide::Straight,
            sides: 5,
            bending: 25.0,
            spinning: 0.0,
            corner: 0.0,
            arms: 5,
            twirl: 180.0,
            stretch: 0.0,
            density: 1.0,
            absolute_spacing: true,
        }
    }
}

impl RepeaterRadial {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn valid(&self) -> bool {
        (0.0..=1e6).contains(&self.inner_radius)
            && (0.001..=1e6).contains(&self.gap)
            && (-360.0..=360.0).contains(&self.ring_shift)
            && (0.0..=1000.0).contains(&self.inner_turns)
            && (-4.0..=4.0).contains(&self.decay)
            && (3..=128).contains(&self.sides)
            && (-100.0..=100.0).contains(&self.bending)
            && (-360.0..=360.0).contains(&self.spinning)
            && (0.0..=50.0).contains(&self.corner)
            && (1..=256).contains(&self.arms)
            && (-23040.0..=23040.0).contains(&self.twirl)
            && (-4.0..=4.0).contains(&self.stretch)
            && (0.125..=8.0).contains(&self.density)
    }

    /// The Sunflower selection: `accept` is called once for each candidate placement, with its index
    /// in its round of candidates, and the values it returned for the selected ones come back in the
    /// selection's order.
    pub(super) fn sunflower_select<T>(
        &self,
        area: Rect,
        path: &RepeaterPath,
        source_height: f64,
        mut accept: impl FnMut(usize, PathPlacement) -> Option<T>,
    ) -> Vec<T> {
        let extent = radial_extent(area, self.inner_radius);
        let step = path.spacing + if self.absolute_spacing { 0.0 } else { source_height * path.scaling / 100.0 };
        let count = if path.fixed_count > 0 { path.fixed_count as usize } else { covering_steps(area.area() / (step * step)) as usize };
        let placement = |at: Point| {
            let direction = at - extent.center;
            PathPlacement { at, angle: direction.y.atan2(direction.x) + std::f64::consts::FRAC_PI_2 }
        };
        sunflower_select(extent, count, self.density, |index, at| accept(index, placement(at)))
    }

    pub(super) fn visit<'w>(
        &self,
        geometry: RepeaterGeometry,
        area: Rect,
        path: &RepeaterPath,
        source_height: f64,
        work: &mut LayoutWork<'w>,
        mut place: impl FnMut(PathPlacement, &mut LayoutWork<'w>) -> Option<bool>,
    ) -> Option<()> {
        let gap = self.gap + if path.fixed_segment_gap { 0.0 } else { source_height * path.scaling / 100.0 };
        let inner = self.inner_radius + if geometry == RepeaterGeometry::OffsetSpiral { self.inner_turns * gap } else { 0.0 };
        let extent = radial_extent(area, inner);
        // Reversed is an option of Offset Spiral. The other spirals keep the saved value and leave it out.
        let reversed = self.reversed && geometry == RepeaterGeometry::OffsetSpiral;
        let spiral = SpiralSpec { gap, decay: self.decay, clockwise: self.clockwise, reversed };
        if geometry == RepeaterGeometry::Concentric
            && self.insert_center
            && inner == 0.0
            && !place(PathPlacement { at: extent.center, angle: 0.0 }, work)?
        {
            return Some(());
        }
        let spacing = path.spacing_mode();
        // Construction has already been charged. `place` charges each sampled candidate and its
        // boundary queries against the same allowance, so sampling stops when it runs out.
        let mut visit_guide = |guide: BezPath, work: &mut LayoutWork<'w>| {
            let mut more = true;
            visit_path_placements(&guide, spacing, path.shift, |at| {
                more = place(at, work)?;
                Some(more)
            })?;
            Some(more)
        };
        let guide = match geometry {
            RepeaterGeometry::Concentric => {
                // A zero-radius ring has no arc length. Center copies are handled separately.
                let extent = RadialExtent { inner: if inner == 0.0 { gap.min(extent.outer * 0.5) } else { inner }, ..extent };
                let spacing = if self.fixed_rings == 0 { RingSpacing::Gap(gap) } else { RingSpacing::Count(self.fixed_rings as usize) };
                return visit_concentric_guides(extent, spacing, self.ring_shift.to_radians(), work, visit_guide);
            }
            RepeaterGeometry::Spiral => checked_spiral_guide(extent, spiral, &[], work)?,
            RepeaterGeometry::OffsetSpiral => {
                let sides = match self.shape {
                    SpiralShape::Circle => 0,
                    SpiralShape::Square => 4,
                    SpiralShape::Triangle => 3,
                };
                let outline: Vec<_> = (0..sides)
                    .map(|side| {
                        let angle = std::f64::consts::TAU * f64::from(side) / f64::from(sides);
                        Point::new(angle.cos() * 0.999999, angle.sin() * 0.999999)
                    })
                    .collect();
                checked_spiral_guide(extent, spiral, &outline, work)?
            }
            RepeaterGeometry::PolygonalSpiral => {
                let bend = if self.side_shape == SpiralSide::Curved { self.bending / 100.0 } else { 0.0 };
                let spec = PolygonalSpec {
                    spiral,
                    sides: self.sides as usize,
                    bending: bend,
                    spinning: self.spinning.to_radians(),
                    corner: self.corner / 100.0,
                };
                checked_polygonal_guide(extent, spec, work)?
            }
            RepeaterGeometry::SwirlingLines => {
                return visit_swirling_guides(extent, self.arms as usize, self.twirl.to_radians(), self.stretch, work, visit_guide);
            }
            _ => return Some(()),
        };
        visit_guide(guide, work)?;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repeater_radial::swirling_guides;

    #[test]
    fn concentric_visits_later_rings_until_a_copy_is_accepted_or_work_runs_out() {
        let area = Rect::new(-512.0, -512.0, 512.0, 512.0);
        let path = RepeaterPath { fixed_count: 1, fixed_segment_gap: true, ..RepeaterPath::default() };
        for fixed_rings in [0, 600] {
            let radial = RepeaterRadial { inner_radius: 1.0, gap: 1.0, fixed_rings, ..RepeaterRadial::default() };
            assert!(radial.valid());
            let mut work = LayoutWork::new(5_000, None);
            let mut rejected = 0;
            let mut accepted = None;
            radial
                .visit(RepeaterGeometry::Concentric, area, &path, 1.0, &mut work, |place, work| {
                    work.charge(1)?;
                    if place.at.x > 400.0 {
                        accepted = Some(place.at);
                        return Some(false);
                    }
                    rejected += 1;
                    Some(true)
                })
                .unwrap();
            assert!(rejected > 256);
            assert!(accepted.is_some());
            assert_eq!(work.left, 5_000 - 7 * (rejected + 1));

            let mut work = LayoutWork::new(5, None);
            assert!(radial.visit(RepeaterGeometry::Concentric, area, &path, 1.0, &mut work, |_, _| panic!("ring is over budget")).is_none());
        }
    }

    #[test]
    fn only_an_offset_spiral_reads_reversed() {
        let path = RepeaterPath { fixed_count: 5, ..RepeaterPath::default() };
        let area = Rect::new(-50.0, -50.0, 50.0, 50.0);
        let placed = |geometry, reversed| {
            let radial = RepeaterRadial { reversed, ..RepeaterRadial::default() };
            let mut places = vec![];
            let mut work = LayoutWork::new(1_000_000, None);
            radial
                .visit(geometry, area, &path, 1.0, &mut work, |place, _| {
                    places.push((place.at, place.angle));
                    Some(true)
                })
                .unwrap();
            assert!(places.len() > 1, "{geometry:?} places {} copies", places.len());
            places
        };
        for (geometry, reads) in
            [(RepeaterGeometry::Spiral, false), (RepeaterGeometry::PolygonalSpiral, false), (RepeaterGeometry::OffsetSpiral, true)]
        {
            assert_eq!(placed(geometry, true) != placed(geometry, false), reads, "{geometry:?}");
        }
    }

    #[test]
    fn rejected_radial_candidates_do_not_consume_the_drawing_budget() {
        let radial = RepeaterRadial { arms: 1, twirl: 0.0, ..RepeaterRadial::default() };
        let path = RepeaterPath { spacing: 0.001, ..RepeaterPath::default() };
        let area = Rect::new(-500.0, -500.0, 500.0, 500.0);
        let mut work = LayoutWork::new(2_000_000, None);
        let mut rejected = 0;
        let mut accepted = None;
        radial
            .visit(RepeaterGeometry::SwirlingLines, area, &path, 1.0, &mut work, |place, work| {
                work.charge(1)?;
                if place.at.x > 400.0 {
                    accepted = Some(place.at);
                    return Some(false);
                }
                rejected += 1;
                Some(true)
            })
            .unwrap();
        assert!(accepted.is_some());
        assert!(rejected > crate::repeater::MAX_REPEATER_CELLS, "only {rejected} candidates came before the first copy");
    }

    #[test]
    fn sunflower_returns_the_values_its_candidates_were_accepted_with() {
        let radial = RepeaterRadial::default();
        let path = RepeaterPath { fixed_count: 40, ..RepeaterPath::default() };
        let area = Rect::new(-50.0, -50.0, 50.0, 50.0);
        // Accept the right half, so the selection needs more than one round of candidates.
        let mut tested = vec![];
        let kept = radial.sunflower_select(area, &path, 1.0, |_, place| {
            tested.push(place.at);
            (place.at.x > 0.0).then_some(tested.len() - 1)
        });
        assert_eq!(kept.len(), 40);
        assert!(tested.len() > 80, "the selection tested only {} candidates", tested.len());
        // Each kept value is the one its own test returned, in the order they were tested.
        assert!(kept.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(kept.iter().all(|&index| tested[index].x > 0.0));
    }

    #[test]
    fn radial_guide_sampling_and_filtering_share_the_work_limit() {
        let radial = RepeaterRadial { arms: 1, twirl: 0.0, ..RepeaterRadial::default() };
        let path = RepeaterPath { fixed_count: 5, ..RepeaterPath::default() };
        let area = Rect::new(-10.0, -10.0, 10.0, 10.0);
        let guides = swirling_guides(radial_extent(area, 0.0), radial.arms as usize, 0.0, 0.0).unwrap();
        let mut work = LayoutWork::new(guides[0].elements().len() + 3, None);
        let mut accepted = 0;
        let result = radial.visit(RepeaterGeometry::SwirlingLines, area, &path, 1.0, &mut work, |_, work| {
            work.charge(2)?;
            accepted += 1;
            Some(true)
        });
        assert_eq!(accepted, 1);
        assert!(result.is_none());
    }
}
