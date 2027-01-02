//! The caps of a stroke's dashes, as clicks and marquees test them: each is as wide as the stroke is
//! where its dash ends. They are kept for the pointer moves over the same stroke.

use std::cell::RefCell;

use craft_geom::bez::has_length;
use kurbo::{BezPath, ParamCurve, PathSeg, Point, Rect, Vec2};

use super::outline::keep_recent;
use super::width::left;
use super::{OUTLINE_TOL, aligned_width, dash, end_cap, is_closed, segments, subpaths, tangent};
use crate::{LineCap, StrokeLayer};

/// The number of recently probed strokes whose dash caps are kept on each thread.
const STROKES_KEPT: usize = 32;

/// The cap at one end of a dash, or half of the dot of a dash without length.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DashCap {
    at: Point,
    /// The unit direction out of the dash.
    out: Vec2,
    /// How far the stroke reaches on the left of `out` and on its right.
    first: f64,
    last: f64,
}

impl DashCap {
    fn widest(&self) -> f64 {
        self.first.max(self.last)
    }

    /// A box that holds the cap.
    pub(crate) fn bounds(&self) -> Rect {
        let reach = self.widest() * std::f64::consts::SQRT_2 + OUTLINE_TOL;
        Rect::new(self.at.x - reach, self.at.y - reach, self.at.x + reach, self.at.y + reach)
    }

    /// Can the cap paint within `tol` of `p`? It lies in front of the dash's end, no farther out and to
    /// the sides than it is wide.
    pub(crate) fn may_hold(&self, p: Point, tol: f64) -> bool {
        let (v, reach) = (p - self.at, self.widest() + OUTLINE_TOL + tol);
        let along = v.dot(self.out);
        along >= -OUTLINE_TOL - tol && along <= reach && v.cross(self.out).abs() <= reach
    }

    /// The outline of the cap for a stroke whose caps are `cap`.
    pub(crate) fn outline(&self, cap: LineCap) -> Option<BezPath> {
        end_cap(self.at, self.out, (self.first, self.last), cap)
    }
}

/// The dash caps of a stroke probed on this thread.
struct Kept {
    path: BezPath,
    stroke: StrokeLayer,
    /// `None` when the stroke is drawn solid.
    caps: Option<Vec<DashCap>>,
}

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The dash caps of recently probed strokes, most recently probed first.
    static DASH_CAPS: RefCell<Vec<Kept>> = const { RefCell::new(Vec::new()) };

    /// The number of strokes this thread made dash caps for.
    #[cfg(test)]
    pub(crate) static DASH_CAP_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does `hit` hold for the cap of a dash that `st` draws along `bp`? `None` when `st` draws `bp` solid
/// ([`dash`]).
pub(crate) fn any_dash_cap(st: &StrokeLayer, bp: &BezPath, hit: impl Fn(&DashCap) -> bool) -> Option<bool> {
    DASH_CAPS.with_borrow_mut(|memo| {
        if let Some(index) = memo.iter().position(|kept| kept.path.elements() == bp.elements() && kept.stroke == *st) {
            memo[..=index].rotate_right(1);
        } else {
            #[cfg(test)]
            DASH_CAP_BUILDS.with(|builds| builds.set(builds.get() + 1));
            let entry = Kept { path: bp.clone(), stroke: st.clone(), caps: caps_along(st, bp) };
            keep_recent(memo, entry, STROKES_KEPT, |kept| kept.path.elements().len() + kept.caps.as_ref().map_or(0, Vec::len));
        }
        Some(memo.first()?.caps.as_ref()?.iter().any(hit))
    })
}

/// The caps of the dashes of `st` along `bp`, `None` when it is drawn solid.
fn caps_along(st: &StrokeLayer, bp: &BezPath) -> Option<Vec<DashCap>> {
    let dashed = dash(bp, st.dash.as_ref()?)?;
    let half = aligned_width(st, is_closed(bp)) / 2.0;
    let mut caps = Vec::new();
    for (i, (range, closed)) in subpaths(&dashed.path).into_iter().enumerate() {
        // One dash all the way round has a join where it closes.
        if closed {
            continue;
        }
        let segs: Vec<PathSeg> = segments(&dashed.path.elements()[range]).into_iter().filter(has_length).collect();
        let (Some(start), Some(end)) = (segs.first(), segs.last()) else { continue };
        let (from, to) = dashed.spans.get(i).copied().unwrap_or((0.0, 1.0));
        let along_closed = dashed.span_closed.get(i).copied().unwrap_or(false);
        // A dash leaves its start against its own direction, so its right is on the left there.
        let (l, r) = end_widths(st, from, along_closed, true);
        caps.push(DashCap { at: start.start(), out: -tangent(start, 0.0), first: r * half, last: l * half });
        let (l, r) = end_widths(st, to, along_closed, false);
        caps.push(DashCap { at: end.end(), out: tangent(end, 1.0), first: l * half, last: r * half });
    }
    for dot in &dashed.dots {
        let (l, r) = st.profile.as_ref().map_or((1.0, 1.0), |profile| st.profile_width_at(profile, dot.t, dot.closed));
        let (l, r) = (l.max(0.0), r.max(0.0));
        // A dot spans the widths of both sides, so with uneven ones its center is off the path.
        let (at, radius) = (dot.at + left(dot.dir) * (half * (l - r) / 2.0), half * (l + r) / 2.0);
        caps.extend([dot.dir, -dot.dir].map(|out| DashCap { at, out, first: radius, last: radius }));
    }
    caps.retain(|cap| cap.widest() > 0.0);
    Some(caps)
}

/// The width factors (left, right) of `st` at the start (`starts`) or the end of a dash, at the fraction
/// `t` of the length of a subpath that is `closed` or open. Where the profile steps there, they are those on
/// the dash's side of the step.
fn end_widths(st: &StrokeLayer, t: f64, closed: bool, starts: bool) -> (f64, f64) {
    let Some(profile) = &st.profile else { return (1.0, 1.0) };
    let (before, after) = if closed {
        // The end of a dash that runs on through the start of the subpath is past 1.
        let raw = t - st.profile_start_norm();
        let signed = raw - raw.round();
        if signed.abs() <= 1e-12 { profile.seam_limits() } else { profile.drawn_around(if signed < 0.0 { 1.0 + signed } else { signed }) }
    } else {
        profile.drawn_around(t.clamp(0.0, 1.0))
    };
    let (l, r) = if starts { after } else { before };
    (l.max(0.0), r.max(0.0))
}
