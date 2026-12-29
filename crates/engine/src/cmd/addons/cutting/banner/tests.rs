//! Tests for `addon.cutting.banner`: hem lines and grommet marks on the sides of a banner.

use super::{grommet_centers, hem_lines};
use craft_geom::{Point, Rect};

#[test]
fn a_side_shorter_than_the_spacing_has_a_grommet_at_each_end() {
    let r = Rect::new(0.0, 0.0, 100.0, 50.0);
    let c = grommet_centers(r, 0.0, 1000.0, [true, false, false, false], 10).unwrap();
    assert_eq!(c, vec![Point::new(0.0, 0.0), Point::new(100.0, 0.0)]);
    // Spacing that divides the side exactly does not add a grommet, even when the division
    // rounds up (2.1 / 0.3 is 7.000000000000001).
    let c = grommet_centers(Rect::new(0.0, 0.0, 2.1, 1.0), 0.0, 0.3, [true, false, false, false], 100).unwrap();
    assert_eq!(c.len(), 8);
    assert!(grommet_centers(r, 0.0, 1.0, [true; 4], 10).is_none(), "over the limit");
    assert!(hem_lines(r, 0.0, [true; 4]).is_empty());
}
