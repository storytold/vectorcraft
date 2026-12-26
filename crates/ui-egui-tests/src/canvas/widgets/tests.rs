//! The bounding box, Live Corners and the shape widgets, through the real pointer path and the inputs of the
//! controls that draw them.

use super::*;

/// The tools hit-test corner widgets at the inset the canvas draws them at.
#[test]
fn corner_widgets_are_hit_tested_at_the_inset_they_are_drawn_at() {
    assert_eq!(vectorcraft_tools::corners::MIN_INSET_PX, f64::from(CornerWidgets::INSET));
}
