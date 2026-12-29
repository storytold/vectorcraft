/// Flat bounds of horizontal or vertical lines on the line of a group's flat bounds, and bounds that
/// touch the group's bounds, are not outside them.
#[test]
fn shaper_outside_test_handles_flat_and_touching_bounds() {
    use crate::cmd::shaper::wholly_outside;
    use craft_geom::Rect;
    let row = Rect::new(0.0, 150.0, 200.0, 150.0);
    assert!(!wholly_outside(Rect::new(50.0, 150.0, 120.0, 150.0), row));
    assert!(!wholly_outside(Rect::new(150.0, 150.0, 300.0, 150.0), row));
    assert!(wholly_outside(Rect::new(250.0, 150.0, 300.0, 150.0), row));
    assert!(wholly_outside(Rect::new(50.0, 160.0, 120.0, 160.0), row));
    let column = Rect::new(80.0, 0.0, 80.0, 100.0);
    assert!(!wholly_outside(Rect::new(80.0, 50.0, 80.0, 150.0), column));
    assert!(wholly_outside(Rect::new(90.0, 50.0, 90.0, 150.0), column));
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    assert!(!wholly_outside(Rect::new(100.0, 0.0, 200.0, 100.0), square));
    assert!(wholly_outside(Rect::new(100.5, 0.0, 200.0, 100.0), square));
}
