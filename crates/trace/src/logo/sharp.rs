//! Sharp corners of a gentle turn. A window long enough to look past the bumps of a rough edge
//! sees a corner and a round end alike: both turn. Here a turn is a corner when it happens at one
//! place and the sides, followed back to that place, meet at an angle.

use std::collections::BTreeSet;

use super::geom::turning;
use craft_geom::{Point, Vec2};

/// How sharp corners are found. Lengths are in pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sharp {
    /// How far either side of a corner the edge is looked at.
    pub reach: f64,
    /// The least turn of a corner (degrees).
    pub turn: f64,
}

impl Sharp {
    /// How far a corner's blur goes either side of it.
    const BLUR: f64 = 2.0;
    /// The least length of a side, in lengths of the blur.
    const SIDE: f64 = 2.5;
    /// The farthest a side may be from the parabola fitted to it. The edges of a rough scan are
    /// farther.
    const RESID: f64 = 0.1;
    /// The farthest a corner may be from the lightly smoothed outline.
    const OFF: f64 = 1.0;
}

/// The angle between two directions, in degrees.
fn between(a: Vec2, b: Vec2) -> f64 {
    a.cross(b).atan2(a.dot(b)).abs().to_degrees()
}

/// A parabola through the samples at `from`, `from + 1`, ... from a corner: where it is at the
/// corner, its direction there (away from the corner), and the farthest any sample is from it.
fn side(pts: &[Point], from: usize) -> Option<(Point, Vec2, f64)> {
    let m = pts.len();
    if m < 5 {
        return None;
    }
    // The samples run over -1..=1, where 1, t and t² - mean(t²) are orthogonal.
    let half = (m - 1) as f64 / 2.0;
    let t = |k: usize| k as f64 / half - 1.0;
    let (s2, s4) = (0..m).fold((0.0, 0.0), |(a, b), k| (a + t(k).powi(2), b + t(k).powi(4)));
    let mean = s2 / m as f64;
    let (mut c0, mut c1, mut c2) = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
    for (k, p) in pts.iter().enumerate() {
        let (p, t) = (p.to_vec2(), t(k));
        c0 += p / m as f64;
        c1 += p * (t / s2);
        c2 += p * ((t * t - mean) / (s4 - mean * s2));
    }
    let at = |t: f64| (c0 + c1 * t + c2 * (t * t - mean)).to_point();
    let far = pts.iter().enumerate().map(|(k, p)| p.distance(at(t(k)))).fold(0.0, f64::max);
    let corner = -(from as f64) / half - 1.0;
    Some((at(corner), c1 + c2 * (2.0 * corner), far))
}

/// Where the two sides (`before` and `after` samples long) of the bend at sample `i` of the outline
/// `s` meet, if the bend is a sharp corner. `turned` is how far `s` turns within `blur` samples
/// either side of `i`.
fn corner(s: &[Point], i: usize, (before, after): (usize, usize), blur: usize, turned: f64, sharp: &Sharp) -> Option<Point> {
    let n = s.len();
    let back = |k: usize| s.get((i + n - k) % n).copied();
    let on = |k: usize| s.get((i + k) % n).copied();
    let (c, a, b) = (on(0)?, back(before)?, on(after)?);
    // A round bend turns as much as its share of the length, a corner all at once. A corner is
    // nearer the second.
    let turn = between(c - a, b - c);
    let share = 2.0 * blur as f64 / (before + after) as f64;
    if turn < sharp.turn || turned < turn * (1.0 + share) / 2.0 {
        return None;
    }
    let left: Vec<Point> = (blur..=before).filter_map(back).collect();
    let right: Vec<Point> = (blur..=after).filter_map(on).collect();
    let ((pa, da, off_a), (pb, db, off_b)) = (side(&left, blur)?, side(&right, blur)?);
    if off_a.max(off_b) > Sharp::RESID || !(sharp.turn..=160.0).contains(&between(-da, db)) {
        return None;
    }
    let x = pa + da * ((pb - pa).cross(db) / da.cross(db));
    (x.distance(c) <= Sharp::OFF).then_some(x)
}

/// Finds the sharp corners of the outline `r` that are not among `taken` (sample indices), puts
/// each where its two sides meet, and returns their indices. `s` is a lightly smoothed copy of `r`
/// and `step` the spacing of the samples. The ends of an open outline are among `taken`.
pub(crate) fn sharpen_corners(r: &mut [Point], s: &[Point], closed: bool, taken: &[usize], step: f64, sharp: &Sharp) -> Vec<usize> {
    let n = r.len();
    let blur = ((Sharp::BLUR / step).round() as usize).max(2);
    let least = (blur as f64 * Sharp::SIDE).ceil() as usize;
    let reach = ((sharp.reach / step).round() as usize).min(n / 3);
    if reach < least || s.len() != n {
        return Vec::new();
    }
    let turns = turning(s, blur);
    let turn_at = |i: usize| turns.get(i % n).copied().unwrap_or(0.0);
    let mut order: Vec<usize> =
        (0..n).filter(|&i| turn_at(i) >= sharp.turn / 2.0 && turn_at(i) >= turn_at(i + n - 1) && turn_at(i) > turn_at(i + 1)).collect();
    order.sort_by(|&a, &b| turn_at(b).total_cmp(&turn_at(a)));
    let mut taken: BTreeSet<usize> = taken.iter().copied().collect();
    let mut found = Vec::new();
    for i in order {
        if taken.contains(&i) {
            continue;
        }
        // A side ends short of the blur of the next corner.
        let around = |c: Option<&usize>| c.filter(|_| closed).copied();
        let length = |d: usize| d.saturating_sub(blur).min(reach);
        let before = taken.range(..i).next_back().copied().or_else(|| around(taken.last())).map_or(reach, |c| length((i + n - c) % n));
        let after = taken.range(i + 1..).next().copied().or_else(|| around(taken.first())).map_or(reach, |c| length((c + n - i) % n));
        if before.min(after) < least {
            continue;
        }
        let Some(x) = corner(s, i, (before, after), blur, turn_at(i), sharp) else { continue };
        let (Some(&a), Some(&b)) = (r.get((i + n - blur) % n), r.get((i + blur) % n)) else { continue };
        for k in 0..blur {
            let f = k as f64 / blur as f64;
            for (j, end) in [((i + n - k) % n, a), ((i + k) % n, b)] {
                if let Some(p) = r.get_mut(j) {
                    *p = x.lerp(end, f);
                }
            }
        }
        taken.insert(i);
        found.push(i);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEP: f64 = 0.25;

    /// The sharp corners of an open outline that runs straight for 20 px either side of a bend of 40
    /// degrees with the given radius. Each sample is `bump` of its distance from the bend's middle
    /// off to its left.
    fn found(radius: f64, bump: impl Fn(f64) -> f64) -> usize {
        let turn = 40f64.to_radians();
        let half = (radius * turn / 2.0).max(1e-9);
        // The direction at `s` px along the outline from the bend's middle.
        let heading = |s: f64| (s / half).clamp(-1.0, 1.0) * turn / 2.0;
        let fine = 0.01;
        let every = (STEP / fine) as usize;
        let mut p = Point::ORIGIN;
        let mut outline = Vec::new();
        for k in 0..4000 {
            let s = (f64::from(k) - 2000.0) * fine;
            let (sin, cos) = heading(s).sin_cos();
            if (k as usize).is_multiple_of(every) {
                outline.push(p + Vec2::new(-sin, cos) * bump(s));
            }
            p += Vec2::new(cos, sin) * fine;
        }
        let same = outline.clone();
        sharpen_corners(&mut outline, &same, false, &[0, same.len() - 1], STEP, &Sharp { reach: 9.45, turn: 30.0 }).len()
    }

    #[test]
    fn a_bend_that_turns_over_a_length_is_not_a_corner() {
        assert_eq!(found(0.0, |_| 0.0), 1, "a sharp bend");
        assert_eq!(found(7.0, |_| 0.0), 0, "a bend of 7 px radius");
    }

    #[test]
    fn a_bend_between_uneven_sides_is_not_a_corner() {
        // Waves 2 px long, as long as the blur of a corner, leave its turn as it is.
        let waves = |high: f64| move |s: f64| high * (s * std::f64::consts::PI).sin();
        assert_eq!(found(0.0, waves(0.05)), 1, "sides within 0.05 px of a line");
        assert_eq!(found(0.0, waves(0.2)), 0, "sides 0.2 px off a line");
    }
}
