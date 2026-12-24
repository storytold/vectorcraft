//! The side of a path that new type on a path takes: the side the pointer is on. A click on the
//! line itself keeps the side the path's direction gives, its left. Where the point of the path
//! nearest the pointer is a corner, both segments that meet there decide.

use craft_geom::{BezPath, ParamCurve, PathData, Point, SubPath, Vec2};

/// How near the line (document units) a click counts as on it.
const ON_LINE: f64 = 1e-3;
/// How near an end of a segment (its parameter) counts as at the anchor there.
const AT_ANCHOR: f64 = 1e-6;
/// The arrow's length and how far its head reaches back and to each side (screen px).
const ARROW_PX: f64 = 20.0;
const HEAD_PX: f64 = 5.0;

/// The side of a path a click beside it sets type on.
#[derive(Clone, Copy, Debug)]
pub(super) struct PathSide {
    /// The point of the path nearest the click.
    at: Point,
    /// The unit vector across the path from `at`, to the side the type takes.
    up: Vec2,
    /// Whether that is the other side from the one the path's direction gives
    /// (`text.createInPath`'s `flip`).
    pub(super) flip: bool,
}

impl PathSide {
    /// The side of `path` that `p` is on; None for a path with no length.
    pub(super) fn of(path: &PathData, p: Point) -> Option<Self> {
        let nearest = |path: &PathData| {
            let (si, seg, t, at, _) = path.nearest(p)?;
            Some((at, direction(path.subpaths.get(si)?, seg, t)?))
        };
        // Type runs along the parts of a path that have a length: one without is passed over.
        let (at, dir) = nearest(path).or_else(|| {
            let long = |sp: &&SubPath| (0..sp.segment_count()).any(|i| along(sp, i, 1.0).is_some());
            nearest(&PathData::new(path.subpaths.iter().filter(long).cloned().collect()))
        })?;
        // Glyphs stand on the left of the path's direction (y down).
        let left = Vec2::new(dir.y, -dir.x);
        let flip = (p - at).dot(left) < -ON_LINE;
        Some(Self { at, up: if flip { -left } else { left }, flip })
    }

    /// An arrow from the path to the side the type takes, at `zoom` (screen px per point).
    pub(super) fn arrow(&self, zoom: f64) -> BezPath {
        let px = 1.0 / zoom.max(1e-9);
        let tip = self.at + self.up * ARROW_PX * px;
        let (back, across) = (self.up * HEAD_PX * px, Vec2::new(-self.up.y, self.up.x) * HEAD_PX * px);
        let mut arrow = BezPath::new();
        arrow.move_to(self.at);
        arrow.line_to(tip);
        arrow.move_to(tip - back + across);
        arrow.line_to(tip);
        arrow.line_to(tip - back - across);
        arrow
    }
}

/// The unit direction of `sp` at `t` of its segment `seg`; at an anchor, halfway between the
/// directions the path arrives and leaves in. None when every segment there has no length.
fn direction(sp: &SubPath, seg: usize, t: f64) -> Option<Vec2> {
    let n = sp.segment_count();
    // The nearest segment with a direction from segment `from` on, going back or forward.
    let arriving =
        |from: usize| (0..n).map_while(|k| if sp.closed { Some((from + n - k) % n) } else { from.checked_sub(k) }).find_map(|i| along(sp, i, 1.0));
    let leaving = |from: usize| {
        (0..n).map(|k| from + k).map_while(|i| if sp.closed { Some(i % n) } else { (i < n).then_some(i) }).find_map(|i| along(sp, i, 0.0))
    };
    let (before, after) = if t <= AT_ANCHOR {
        let before = if sp.closed { arriving((seg + n - 1) % n) } else { seg.checked_sub(1).and_then(arriving) };
        (before, leaving(seg))
    } else if t >= 1.0 - AT_ANCHOR {
        (arriving(seg), leaving(seg + 1))
    } else {
        return along(sp, seg, t);
    };
    match (before, after) {
        // A path that turns straight back has no direction between the two.
        (Some(a), Some(b)) => unit(a + b).or(Some(b)),
        (a, b) => a.or(b),
    }
}

/// The unit direction of segment `i` of `sp` at `t`; None for a segment with no length there.
fn along(sp: &SubPath, i: usize, t: f64) -> Option<Vec2> {
    let c = sp.segment(i);
    unit(c.eval((t + 1e-4).min(1.0)) - c.eval((t - 1e-4).max(0.0)))
}

fn unit(v: Vec2) -> Option<Vec2> {
    let len = v.hypot();
    (len > 1e-12).then(|| v / len)
}
