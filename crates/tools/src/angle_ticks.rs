//! Angle ticks around an ellipse in the document. While a pie widget is dragged, or a bracket of
//! type on a circle or an ellipse with Smart Guides › Angle Ticks for Type on a Path on, Smart
//! Guides show a tick every 5° just outside the outline, and the drag snaps to a tick it comes near.
//! The pie widgets ([`crate::pie`]) and the brackets ([`crate::pathtype`]) share this geometry. A rotation drag
//! ([`crate::guides::ticks`]) shows the same marks at a step of its own.

use craft_geom::{Affine, Point, Vec2};

use crate::{Overlay, ToolContext};

/// A tick marks each multiple of this many degrees around the outline.
pub const TICK_DEG: u32 = 5;
/// The ticks start this far (screen px) outside the outline.
const TICK_GAP_PX: f64 = 3.0;
/// An ellipse whose radii differ by at most this fraction of the larger one is a circle: its
/// angles run from the page's right.
const ROUND: f64 = 1e-4;

/// The length (screen px) of the tick at `deg` degrees.
fn tick_length(deg: f64) -> f64 {
    let multiple_of = |step: f64| ((deg / step).round() * step - deg).abs() < 1e-6;
    if multiple_of(90.0) {
        18.0
    } else if multiple_of(45.0) {
        14.0
    } else if multiple_of(10.0) {
        10.0
    } else {
        5.0
    }
}

/// The turn from angle `from` to angle `to` the shorter way (-180 to 180 degrees).
pub fn turn(from: f64, to: f64) -> f64 {
    (to - from + 180.0).rem_euclid(360.0) - 180.0
}

/// Whether the turn from angle `from` to angle `to` (the shorter way) reaches one of the angles in
/// `others`, or `from` is on one.
pub fn reaches(from: f64, to: f64, others: &[f64]) -> bool {
    let to_to = turn(from, to);
    others.iter().any(|other| {
        let to_other = turn(from, *other);
        to_other.abs() <= 1e-9 || (to_to * to_other > 0.0 && to_other.abs() <= to_to.abs() + 1e-9)
    })
}

/// An ellipse in the document: the unit circle mapped by `axes` and moved to `center`. Angles are
/// in degrees, counterclockwise from the first axis as the page shows them when `axes` turns the
/// page's up into the second axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oval {
    pub center: Point,
    /// Unit circle → the outline's offset from the center (no translation).
    pub axes: Affine,
}

impl Oval {
    /// The outline's point at angle `deg`. 360° gives the very point 0° does.
    pub fn point_at(&self, deg: f64) -> Point {
        let t = deg.rem_euclid(360.0).to_radians();
        self.center + (self.axes * Point::new(t.cos(), t.sin())).to_vec2()
    }

    /// The angle (0 to 360 degrees) whose outline point lies on the ray from the center toward `p`
    /// (0 when `p` is the center).
    pub fn angle_toward(&self, p: Point) -> f64 {
        let q = self.axes.inverse() * (p - self.center).to_point();
        let a = q.y.atan2(q.x).to_degrees();
        if a.is_finite() { a.rem_euclid(360.0) + 0.0 } else { 0.0 }
    }

    /// The tick nearest angle `here`, when their points on the outline lie within `tol` (document
    /// units) of each other. `None` when `tol` is not positive or the turn from `here` to the tick
    /// reaches one of the angles in `others`: a snap must not carry a handle onto or past another.
    pub fn snap(&self, here: f64, tol: f64, others: &[f64]) -> Option<f64> {
        let tick = (here / f64::from(TICK_DEG)).round() * f64::from(TICK_DEG);
        let near = self.point_at(tick).distance(self.point_at(here)) <= tol;
        (tol > 0.0 && !reaches(here, tick, others) && near).then(|| tick.rem_euclid(360.0))
    }

    /// The angle ticks, from 0° on: each lies just outside the outline on the ray from the center
    /// through the outline's point at its angle.
    pub fn ticks(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.ticks_outside(cx, |deg| self.point_at(deg))
    }

    /// The angle ticks, from 0° on, each just outside `outline(deg)`, the point at its angle on the
    /// outline the ticks go around (a path this ellipse was fitted to), on the ray from the center
    /// through that point.
    pub fn ticks_outside(&self, cx: &ToolContext, outline: impl Fn(f64) -> Point) -> Vec<Overlay> {
        self.ticks_at(cx, (0..360).step_by(TICK_DEG as usize).map(f64::from), outline)
    }

    /// [`Self::ticks_outside`] with a tick at each of `angles` (degrees) in their order.
    pub fn ticks_at(&self, cx: &ToolContext, angles: impl Iterator<Item = f64>, outline: impl Fn(f64) -> Point) -> Vec<Overlay> {
        let c = self.center;
        angles
            .filter_map(|deg| {
                let out = outline(deg) - c;
                let len = out.hypot();
                let at = |px: f64| c + out * (1.0 + cx.tol(px) / len);
                let (a, b) = (at(TICK_GAP_PX), at(TICK_GAP_PX + tick_length(deg)));
                (len > 1e-9).then_some(Overlay::Line { a, b, color: cx.smart_guide_color, dashed: false })
            })
            .collect()
    }

    /// The ellipse through `points`, which run once around a closed outline, when every point lies
    /// within `tol` (a fraction of the radius toward it) of it. 0° is on the ellipse's axis nearest
    /// the page's horizontal, toward the right, and 90° on the other axis, toward the top of the
    /// page; a circle takes the page's own right and up.
    pub fn through(points: &[Point], tol: f64) -> Option<Self> {
        let o = *points.first()?;
        // The polygon's area and its first and second moments, measured from its first point.
        let (mut area2, mut mx, mut my, mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        for (p, q) in points.iter().zip(points.iter().cycle().skip(1)) {
            let (p, q) = (*p - o, *q - o);
            let cross = p.x * q.y - q.x * p.y;
            area2 += cross;
            mx += (p.x + q.x) * cross;
            my += (p.y + q.y) * cross;
            xx += (p.x * p.x + p.x * q.x + q.x * q.x) * cross;
            yy += (p.y * p.y + p.y * q.y + q.y * q.y) * cross;
            xy += (p.x * q.y + 2.0 * p.x * p.y + 2.0 * q.x * q.y + q.x * p.y) * cross;
        }
        let area = area2 / 2.0;
        if !area.is_finite() || area.abs() < 1e-12 {
            return None;
        }
        let m = Vec2::new(mx / (6.0 * area), my / (6.0 * area));
        // An ellipse's area covariance is a quarter of the square of the map from the unit circle.
        let a = 4.0 * (xx / (12.0 * area) - m.x * m.x);
        let d = 4.0 * (yy / (12.0 * area) - m.y * m.y);
        let b = 4.0 * (xy / (24.0 * area) - m.x * m.y);
        let (mid, half) = ((a + d) / 2.0, (((a - d) / 2.0).powi(2) + b * b).sqrt());
        let (major, minor) = ((mid + half).sqrt(), (mid - half).max(0.0).sqrt());
        if !(major.is_finite() && minor > 1e-9 * major) {
            return None;
        }
        let phi = if major - minor <= ROUND * major {
            0.0
        } else {
            // The major axis, then the axis nearest the page's horizontal.
            let mut phi = 0.5 * (2.0 * b).atan2(a - d);
            if phi > std::f64::consts::FRAC_PI_4 {
                phi -= std::f64::consts::FRAC_PI_2;
            }
            if phi <= -std::f64::consts::FRAC_PI_4 {
                phi += std::f64::consts::FRAC_PI_2;
            }
            phi
        };
        let e1 = Vec2::new(phi.cos(), phi.sin());
        // The page's up, as the first axis is its right: y grows down the page.
        let e2 = Vec2::new(e1.y, -e1.x);
        let radius = |e: Vec2| (e.x * e.x * a + 2.0 * e.x * e.y * b + e.y * e.y * d).max(0.0).sqrt();
        let (u, v) = (e1 * radius(e1), e2 * radius(e2));
        let oval = Self { center: o + m, axes: Affine::new([u.x, u.y, v.x, v.y, 0.0, 0.0]) };
        let inverse = oval.axes.inverse();
        let on = |p: &Point| ((inverse * (*p - oval.center).to_point()).to_vec2().hypot() - 1.0).abs() <= tol;
        (oval.axes.determinant().abs() > 1e-12 && points.iter().all(on)).then_some(oval)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `n` points once around the ellipse `oval`, from angle `from` on, the way `dir` (1 or -1) turns.
    fn around(oval: &Oval, n: usize, from: f64, dir: f64) -> Vec<Point> {
        (0..n).map(|i| oval.point_at(from + dir * 360.0 * i as f64 / n as f64)).collect()
    }

    /// Within 0.001 pt: 720 points measure a circle of radius 50 about 0.0003 pt small.
    fn near(a: Point, b: Point) -> bool {
        a.distance(b) < 1e-3
    }

    /// A circle's 0° is the page's right and its 90° the page's top, wherever its points start and
    /// whichever way they run.
    #[test]
    fn a_circle_takes_the_pages_right_and_up() {
        let c = Oval { center: Point::new(200.0, 300.0), axes: Affine::scale(50.0) * Affine::FLIP_Y };
        for (from, dir) in [(0.0, 1.0), (123.0, 1.0), (40.0, -1.0)] {
            let o = Oval::through(&around(&c, 720, from, dir), 2e-3).expect("a circle");
            assert!(near(o.center, Point::new(200.0, 300.0)), "{o:?}");
            assert!(near(o.point_at(0.0), Point::new(250.0, 300.0)) && near(o.point_at(90.0), Point::new(200.0, 250.0)), "{o:?}");
        }
    }

    /// A turned ellipse's 0° lies on the axis nearest the page's horizontal: its long axis or its
    /// short axis, turned 30°, 20° or 27° counterclockwise from the page's horizontal, even when
    /// its radii differ by only 0.15%.
    #[test]
    fn a_turned_ellipse_measures_from_the_axis_nearest_the_horizontal() {
        let turned = |deg: f64, w: f64, h: f64| Oval {
            center: Point::new(10.0, 20.0),
            axes: Affine::rotate(-deg.to_radians()) * Affine::scale_non_uniform(w, h) * Affine::FLIP_Y,
        };
        for (deg, w, h) in [(30.0, 80.0, 40.0), (20.0, 40.0, 80.0), (27.0, 1000.0, 998.5)] {
            let e = turned(deg, w, h);
            let o = Oval::through(&around(&e, 720, 17.0, -1.0), 2e-3).expect("an ellipse");
            for a in [0.0, 90.0, 210.0] {
                assert!(e.point_at(a).distance(o.point_at(a)) < 1e-3 * w.max(h), "{deg}° at {a}: {o:?}");
            }
        }
    }

    /// A rectangle, a rounded rectangle and an egg are not ellipses; nor is a polygon with no area.
    #[test]
    fn other_outlines_are_not_ellipses() {
        let rect: Vec<Point> = (0..400)
            .map(|i| {
                let t = i as f64 / 100.0;
                match i / 100 {
                    0 => Point::new(t * 100.0, 0.0),
                    1 => Point::new(100.0, (t - 1.0) * 60.0),
                    2 => Point::new(100.0 - (t - 2.0) * 100.0, 60.0),
                    _ => Point::new(0.0, 60.0 - (t - 3.0) * 60.0),
                }
            })
            .collect();
        assert!(Oval::through(&rect, 2e-3).is_none());
        let circle = Oval { center: Point::ZERO, axes: Affine::scale(50.0) };
        let egg: Vec<Point> = around(&circle, 720, 0.0, 1.0).into_iter().map(|p| if p.y > 0.0 { Point::new(p.x, p.y * 1.2) } else { p }).collect();
        assert!(Oval::through(&egg, 2e-3).is_none());
        let slightly: Vec<Point> = around(&circle, 720, 0.0, 1.0).into_iter().map(|p| Point::new(p.x * 1.001, p.y)).collect();
        assert!(Oval::through(&slightly, 2e-3).is_some(), "within the tolerance");
        assert!(Oval::through(&[Point::ZERO, Point::new(1.0, 0.0), Point::new(2.0, 0.0)], 2e-3).is_none());
        assert!(Oval::through(&[], 2e-3).is_none());
    }

    /// The snap goes to the nearest tick within reach, and never onto or past another angle.
    #[test]
    fn the_snap_stops_short_of_other_angles() {
        let o = Oval { center: Point::ZERO, axes: Affine::scale(100.0) };
        assert_eq!(o.snap(31.0, 5.0, &[]), Some(30.0));
        assert_eq!(o.snap(358.0, 5.0, &[]), Some(0.0));
        assert_eq!(o.snap(31.0, 1.0, &[]), None);
        assert_eq!(o.snap(31.0, 0.0, &[]), None);
        assert_eq!(o.snap(31.0, 5.0, &[30.0]), None);
        assert_eq!(o.snap(31.0, 5.0, &[30.5]), None);
        assert_eq!(o.snap(31.0, 5.0, &[32.0]), Some(30.0));
        assert_eq!(o.snap(358.0, 5.0, &[359.0]), None);
    }
}
