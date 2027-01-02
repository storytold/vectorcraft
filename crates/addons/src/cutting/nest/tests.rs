//! Packing parts onto a sheet or a roll.

use super::pack;

#[test]
fn boxes_pack_tallest_first_from_the_top_left() {
    // 100 wide: the 60 × 50 box goes first at the left and the 40 × 30 one beside it. The 50 × 20
    // one is too wide for the 40 pt beside the first box, so it goes below the first box.
    let at = pack(&fixed(&[(40.0, 30.0), (60.0, 50.0), (50.0, 20.0)]), 100.0, f64::INFINITY);
    assert_eq!(at, vec![Some((60.0, 0.0, false)), Some((0.0, 0.0, false)), Some((0.0, 50.0, false))]);
}

#[test]
fn a_box_that_does_not_fit_is_left_out() {
    let at = pack(&fixed(&[(80.0, 80.0), (80.0, 80.0), (120.0, 10.0)]), 100.0, 100.0);
    assert_eq!(at, vec![Some((0.0, 0.0, false)), None, None]);
}

/// Boxes that keep their orientation.
fn fixed(b: &[(f64, f64)]) -> Vec<super::Sizes> {
    b.iter().map(|&s| (s, None)).collect()
}

/// Boxes that may turn a quarter.
fn turning(b: &[(f64, f64)]) -> Vec<super::Sizes> {
    b.iter().map(|&(w, h)| ((w, h), Some((h, w)))).collect()
}

#[test]
fn a_box_turns_where_its_bottom_edge_ends_higher_or_only_turned_it_fits() {
    // A 20 × 90 box lies down as 90 × 20 at the top; a 120 × 10 box only fits the 100 pt strip
    // turned, as 10 × 120.
    let at = pack(&turning(&[(20.0, 90.0), (120.0, 10.0)]), 100.0, f64::INFINITY);
    assert_eq!(at, vec![Some((10.0, 0.0, true)), Some((0.0, 0.0, true))]);
    // Without turning, the 120 pt wide box is left out and the other stands up.
    let at = pack(&fixed(&[(20.0, 90.0), (120.0, 10.0)]), 100.0, f64::INFINITY);
    assert_eq!(at, vec![Some((0.0, 0.0, false)), None]);
    // A square box is never turned: turned, it is no better.
    let at = pack(&turning(&[(30.0, 30.0)]), 100.0, 100.0);
    assert_eq!(at, vec![Some((0.0, 0.0, false))]);
}
