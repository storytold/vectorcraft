//! Text Tweaker: the values each shape gives each character, what it skips and changes, one undo
//! step, and bad params refused without a change. Release Type on a Path ([`release`]).

use super::amount;

include!("../../../tests/support/cmd/addons/typetools/tests.rs");

#[test]
fn the_shapes_run_from_the_start_value_to_the_end_value() {
    let at = |shape, n| (0..n).map(|i| amount(shape, i, n, 0.5)).collect::<Vec<_>>();
    assert!(near(&at("straight", 5), &[0.0, 0.25, 0.5, 0.75, 1.0]));
    assert!(near(&at("ease", 5), &[0.0, 0.15625, 0.5, 0.84375, 1.0]), "slow at both ends");
    let bow = at("bow", 5);
    assert!(near(&[bow[0], bow[2], bow[4]], &[0.0, 1.0, 0.0]) && (bow[1] - 0.5f64.sqrt()).abs() < 1e-9, "a smooth arc");
    assert!(near(&at("spike", 5), &[0.0, 0.5, 1.0, 0.5, 0.0]), "straight up and down");
    assert!(near(&at("random", 3), &[0.5; 3]));
    assert!(near(&at("straight", 1), &[0.0]), "one character takes the start value");
}
