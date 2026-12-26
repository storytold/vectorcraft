//! How near a color must be to the background to be cleared.

use super::{Background, Match, Settings, level, levels};

const WHITE: [u8; 4] = [255, 255, 255, 255];

/// The command's defaults with `background`.
fn settings(background: Background) -> Settings {
    Settings { background, contiguous: true, measure: Match::Distance, tolerance: 10.0, softness: 10.0 }
}

#[test]
fn tolerance_and_softness_set_how_near_a_color_is_cleared() {
    // White; 1.96 % from white; 21.6 % from white.
    let px = [WHITE, [250, 250, 250, 255], [200, 200, 200, 255]];
    let at = |i: usize| px[i].map(|v| u16::from(v) * 257);
    let run = |tolerance, softness| levels(3, 1, &at, &Settings { tolerance, softness, ..settings(Background::Colors(vec![[255; 3]])) });
    assert_eq!(run(0.0, 0.0), [0, 255, 255], "only white itself at 0");
    assert_eq!(run(2.0, 0.0), [0, 0, 255]);
    assert_eq!(run(0.0, 10.0), [0, 50, 255], "1.96 % into a 10 % fade");
    assert_eq!(run(100.0, 0.0), [0, 0, 0], "everything at 100");
}

/// With `match: channels`, a tolerance of `t / 255 × 100` clears a color `k` 8-bit steps from the
/// background on one channel exactly when `k ≤ t`, for every `t` and `k` from 0 to 255; with
/// `distance` the same color is nearer when the others match.
#[test]
fn channels_match_the_largest_difference_on_one_channel() {
    for t in 0..=255u16 {
        let s = Settings { measure: Match::Channels, tolerance: f64::from(t) / 255.0 * 100.0, softness: 0.0, ..settings(Background::Edges) };
        for k in 0..=255u16 {
            for c in [[k * 257, 0, 0], [0, k * 257, 0], [0, 0, k * 257]] {
                assert_eq!(level(c, &[[0; 3]], &s) == 0, k <= t, "t {t}, k {k}");
            }
        }
    }
    let at = |measure| {
        level([0, 40 * 257, 0], &[[0; 3]], &Settings { measure, tolerance: 32.0 / 255.0 * 100.0, softness: 0.0, ..settings(Background::Edges) })
    };
    assert_eq!((at(Match::Channels), at(Match::Distance)), (255, 0), "40 steps on green: past 32 on one channel; 9 % of the RGB distance");
}
