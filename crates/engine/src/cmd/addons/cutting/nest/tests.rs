//! Tests for `addon.cutting.nest`: packing the selected objects onto a sheet or a roll.

use super::{Skyline, pack};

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

#[test]
fn the_skyline_fills_and_merges_spans() {
    let mut sky = Skyline::new(100.0, f64::INFINITY);
    sky.place(0.0, 0.0, 30.0, 10.0);
    sky.place(30.0, 0.0, 30.0, 10.0);
    assert_eq!(sky.spans.len(), 2, "two spans at the same depth are one: {:?}", sky.spans);
    assert_eq!(sky.find(50.0, 5.0), Some((0.0, 10.0)), "50 wide does not fit in the 40 left at the top");
    assert_eq!(sky.find(40.0, 5.0), Some((60.0, 0.0)));
}

/// [`Skyline::find`] as a search of every span and every span under the box.
fn find_by_search(sky: &Skyline, w: f64, h: f64) -> Option<(f64, f64)> {
    let mut best: Option<(f64, f64)> = None;
    for (i, s) in sky.spans.iter().enumerate() {
        if s.x + w > sky.width + 1e-9 {
            break;
        }
        let y = sky.spans[i..].iter().take_while(|t| t.x == s.x || t.x < s.x + w - 1e-9).fold(0.0_f64, |m, t| m.max(t.y));
        if y + h > sky.height + 1e-9 {
            continue;
        }
        if best.is_none_or(|(bx, by)| y < by - 1e-9 || ((y - by).abs() <= 1e-9 && s.x < bx)) {
            best = Some((s.x, y));
        }
    }
    best
}

#[test]
fn find_matches_a_search_of_every_span() {
    // A fixed pseudo-random sequence of boxes, each placed where `find` puts it.
    let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n) as f64 + 1.0
    };
    let mut sky = Skyline::new(200.0, 400.0);
    for _ in 0..400 {
        let (w, h) = (next(60), next(30));
        let got = sky.find(w, h);
        assert_eq!(got, find_by_search(&sky, w, h), "{w} × {h} on {:?}", sky.spans);
        if let Some((x, y)) = got {
            sky.place(x, y, w, h);
        }
    }
}
