use super::*;

fn within_a_millionth(size: f64) -> impl Fn(f64, f64) -> bool {
    move |a, b| (a - b).abs() <= size.abs() * 1e-6
}

/// Picas to three places: 2 pt and 2.004 pt both show as `0.167`.
fn picas(v: f64) -> String {
    format!("{:.3}", v / 12.0)
}

#[test]
fn a_plain_spinner_step_stops_at_the_stops() {
    let stops = [0.25, 0.5, 0.75, 1.0, 2.0, 10.0, 20.0];
    let step = |v: f64, n: f64| step_through(v, 1.0, n, &stops, within_a_millionth(1.0));
    assert_eq!(step(0.52, -1.0), 0.5);
    assert_eq!(step(0.52, 1.0), 0.75);
    assert_eq!(step(0.1, -1.0), 0.0);
    assert_eq!(step(14.0, 1.0), 15.0);
}

/// A stop the field's text shows as the value counts as reached: 2.004 pt and the 2 pt stop
/// both show as `0.167 p`, so a step down goes on to 1 pt.
#[test]
fn a_spinner_stop_shown_as_the_value_is_passed() {
    let same = |a: f64, b: f64| picas(a) == picas(b);
    assert_eq!(step_through(2.004, 1.0, -1.0, &[1.0, 2.0, 3.0], same), 1.0);
    assert_eq!(step_through(2.004, 1.0, 1.0, &[1.0, 2.0, 3.0], same), 3.0);
}

/// Each step goes to the nearer of the next whole step and the next stop in its direction.
#[test]
fn a_step_goes_to_the_nearer_of_the_next_multiple_and_the_next_stop() {
    let stops = [0.25, 0.5, 0.75, 1.0, 2.0, 3.0, 10.0, 20.0, 100.0];
    for (v, n, want) in [
        (0.52, -1.0, 0.5),
        (0.51, -1.0, 0.5),
        (0.4, -1.0, 0.25),
        (0.52, 1.0, 0.75),
        (0.1, 1.0, 0.25),
        (0.1, -1.0, 0.0),
        (0.25, -1.0, 0.0),
        (0.75, -1.0, 0.5),
        (1.0, -1.0, 0.75),
        (1.0, 1.0, 2.0),
        (1.5, -1.0, 1.0),
        (14.0, 1.0, 15.0),
        (14.0, -1.0, 13.0),
        (14.5, 1.0, 15.0),
        (0.4, -2.0, 0.0),
        (0.4, 3.0, 1.0),
        (100.0, 1.0, 101.0),
        (0.52, 0.0, 0.52),
    ] {
        let got = step_through(v, 1.0, n, &stops, within_a_millionth(1.0));
        assert!((got - want).abs() < 1e-9, "{v} × {n}: {got}");
    }
}

/// A value a float error away from a stop moves on to the next one.
#[test]
fn a_value_next_to_a_stop_moves_past_it() {
    assert_eq!(step_through(0.5 + 1e-9, 1.0, -1.0, &[0.25, 0.5], within_a_millionth(1.0)), 0.25);
    assert_eq!(step_through(0.5 - 1e-9, 1.0, 1.0, &[0.5, 0.75], within_a_millionth(1.0)), 0.75);
}

/// A stop shown with the same text as the value moves on to the next one: 2 pt shows as
/// `0.167 p`.
#[test]
fn a_stop_shown_as_the_value_moves_past_it() {
    let same = |a: f64, b: f64| picas(a * 12.0) == picas(b * 12.0);
    let stops = [1.0 / 12.0, 2.0 / 12.0, 3.0 / 12.0];
    assert_eq!(step_through(0.167, 1.0, -1.0, &stops, same), 1.0 / 12.0);
    assert_eq!(step_through(0.083, 1.0, 1.0, &stops, same), 2.0 / 12.0);
}
