use craft_geom::PathData;
use craft_pathops::addons::pathtools::shapes::{MAX_COUNT, MIN_COUNT};
use vectorcraft_doc::{AnchorRef, Figure, Selection};

use super::spans::Span;
use super::transform::{scaling_options, transform_patterns};
use super::{
    Affine, BTreeSet, CornerKind, EngineError, LiveCorners, LiveShape, NodeId, NodeKind, Result, Scaling, Session, Value, bad, check_numbers,
    check_switches, convert_radii_relative, ok, selected_roots, set_corners, targets,
};

/// The largest scale of 0 or more at which `spans`, with the margins that scale grown by `k`,
/// reach across `size` together. Returns 1 when their geometric boxes reach 1e-9 or less across
/// together, as the closed form in [`set_bounds`] does, and 0 when the spans reach farther than
/// `size` at the scale 0.
pub(super) fn scale_across(spans: &[Span], k: f64, size: f64) -> f64 {
    let o = spans.iter().map(|s| s.lo).fold(f64::INFINITY, f64::min);
    let across = spans.iter().map(|s| s.hi).fold(f64::NEG_INFINITY, f64::max) - o;
    // How far the spans reach together after a scale by `s` about `o`, and how fast that changes
    // with `s`: the far geometric end minus the near one, of the objects that reach farthest at the
    // two ends.
    let reach = |s: f64| {
        let (mut start, mut end, mut slope_start, mut slope_end) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0.0);
        for sp in spans {
            let (a, b) = sp.scaled(o, s, k);
            if a < start {
                (start, slope_start) = (a, sp.lo - o);
            }
            if b > end {
                (end, slope_end) = (b, sp.hi - o);
            }
        }
        (end - start, slope_end - slope_start)
    };
    if across.is_nan() || across <= 1e-9 {
        return 1.0;
    }
    let least = reach(0.0).0;
    if least.is_nan() || least > size {
        return 0.0;
    }
    // `reach` is convex in `s` and at most `size` at 0, so it equals `size` at one largest scale.
    // Newton's method, started at a larger scale, reaches it one linear piece of `reach` at a
    // time; bisection finishes the search when a step makes no progress.
    let (mut lo, mut hi) = (0.0, size / across);
    for _ in 0..64 {
        if reach(hi).0 >= size {
            break;
        }
        hi = 2.0 * hi + 1.0;
    }
    for _ in 0..64 {
        let (r, slope) = reach(hi);
        if r <= size {
            return hi;
        }
        let next = hi - (r - size) / slope;
        if next.is_nan() || next <= lo || next >= hi {
            break;
        }
        hi = next;
    }
    for _ in 0..64 {
        let mid = lo + (hi - lo) / 2.0;
        if mid <= lo || mid >= hi {
            break;
        }
        if reach(mid).0 <= size {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    if size - reach(lo).0 <= reach(hi).0 - size { lo } else { hi }
}

pub(super) fn expand_shape(s: &mut Session, _: &Value) -> Result<Value> {
    let ids = selected_roots(s)?;
    // With no live shape selected, the document and its undo history stay as they are.
    let d = &s.doc()?.doc;
    if !ids.iter().any(|id| d.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Path { live: Some(_), .. }))) {
        return ok();
    }
    s.edit("Expand Shape", |d, _| {
        for id in &ids {
            let Some(n) = d.node_mut(*id) else { continue };
            if let NodeKind::Path { live: live @ Some(_), .. } = &mut n.kind {
                *live = None;
                // The shape settings stored beside a live shape describe it, not the plain path.
                let key = vectorcraft_tools::addons::box3d::KEY;
                if n.extras().attrs.as_deref().is_some_and(|a| a.data.iter().any(|(k, _)| k == key)) {
                    n.edit_attrs(|a| a.data.retain(|(k, _)| k != key));
                }
            }
        }
        Ok(())
    })?;
    ok()
}

/// The `corners` of `object.setLiveShape`: anchor indices of a path's uncut outline.
fn corners_param(p: &Value) -> Result<Option<BTreeSet<usize>>> {
    let Some(v) = p.get("corners").filter(|v| !v.is_null()) else { return Ok(None) };
    let err = || bad("object.setLiveShape", format!("`corners` must list anchor indices (0, 1, 2…), not {v}"));
    let list = v.as_array().ok_or_else(err)?;
    list.iter().map(|k| k.as_u64().and_then(|k| usize::try_from(k).ok()).ok_or_else(err)).collect::<Result<_>>().map(Some)
}

/// Whether `relativeRadii` applies to a path with live shape `live`: a live rectangle, a live
/// polygon or a path with Live Corners. A plain path, an ellipse and a line stay as they are.
fn takes_rounding(live: Option<&LiveShape>) -> bool {
    matches!(
        live,
        Some(LiveShape::Rectangle { .. } | LiveShape::Polygon { .. } | LiveShape::Star { .. } | LiveShape::Figure { .. } | LiveShape::Path { .. })
    )
}

/// The numbers `object.setLiveShape` gives a heart, arrow or gear (#3865), each None when not
/// given: an arrow's shaft and head and a gear's tooth depth as fractions, a gear's teeth.
#[derive(Clone, Copy, Default)]
pub(in crate::cmd) struct FigureValues {
    shaft: Option<f64>,
    head: Option<f64>,
    teeth: Option<u32>,
    depth: Option<f64>,
}

impl FigureValues {
    /// The values `p` gives in percent (the range the outline takes, [`Figure::ranges`]) and the
    /// teeth (a whole number from 3 to 1000).
    pub(in crate::cmd) fn read(p: &Value, cmd: &str) -> Result<Self> {
        let percent = |k: &str, of: Figure| -> Result<Option<f64>> {
            let Some(v) = p.get(k).filter(|v| !v.is_null()) else { return Ok(None) };
            let Some((_, r)) = of.ranges().into_iter().find(|(key, _)| *key == k) else { return Ok(None) };
            let (lo, hi) = (r.min * 100.0, r.max * 100.0);
            v.as_f64()
                .filter(|x| (lo..=hi).contains(x))
                .map(|x| Some(x / 100.0))
                .ok_or_else(|| bad(cmd, format!("`{k}` must be a percentage from {lo} to {hi}, not {v}")))
        };
        let teeth = match p.get("teeth").filter(|v| !v.is_null()) {
            None => None,
            Some(v) => Some(
                v.as_f64()
                    .filter(|n| n.fract() == 0.0 && (f64::from(MIN_COUNT)..=f64::from(MAX_COUNT)).contains(n))
                    .map(|n| n as u32)
                    .ok_or_else(|| bad(cmd, format!("`teeth` must be a whole number from {MIN_COUNT} to {MAX_COUNT}, not {v}")))?,
            ),
        };
        Ok(Self {
            shaft: percent("shaft", Figure::arrow())?,
            head: percent("head", Figure::arrow())?,
            teeth,
            depth: percent("depth", Figure::gear())?,
        })
    }

    fn any(&self) -> bool {
        self.shaft.is_some() || self.head.is_some() || self.teeth.is_some() || self.depth.is_some()
    }

    /// `f` with the values given: an arrow takes the shaft and head, a gear the teeth and depth.
    pub(in crate::cmd) fn on(&self, f: Figure) -> Figure {
        match f {
            Figure::Heart => f,
            Figure::Arrow { shaft, head } => Figure::Arrow { shaft: self.shaft.unwrap_or(shaft), head: self.head.unwrap_or(head) },
            Figure::Gear { teeth, depth } => Figure::Gear { teeth: self.teeth.unwrap_or(teeth), depth: self.depth.unwrap_or(depth) },
        }
        .clamped()
    }
}

/// Live line `l` with Line Length `len` (its first end stays) and then Line Angle `angle` (about
/// its midpoint; a line whose ends meet has none to turn), or None when neither changes it.
fn line_edit(l: &LiveShape, len: Option<f64>, angle: Option<f64>) -> Option<LiveShape> {
    let now = l.line_length()?;
    let mut new = l.clone();
    let mut changed = false;
    if let Some(len) = len
        && (len - now).abs() > 1e-9 * len.max(now)
    {
        new.set_line_length(len);
        changed = true;
    }
    if let Some(a) = angle
        && new.line_length().is_some_and(|n| n > 0.0)
        && let Some(turn) = new.line_angle().map(|now| (a - now).rem_euclid(360.0))
        && turn > 1e-9
        && turn < 360.0 - 1e-9
    {
        new.set_line_angle(a);
        changed = true;
    }
    (changed && new != *l).then_some(new)
}

/// Whether a star's anchors are laid out differently after an edit: a new point count, or a ratio
/// that changes which corners a rounded star cuts (each drawn anchor's source corner).
fn star_relaid(old: &LiveShape, new: &LiveShape) -> bool {
    old.star_points().is_some() && (old.star_points() != new.star_points() || corner_layout(old) != corner_layout(new))
}

/// Each drawn anchor's source corner, including cuts skipped on very small outlines.
fn corner_layout(l: &LiveShape) -> Option<Vec<Vec<usize>>> {
    let path = l.to_path();
    LiveCorners::new(&path, Some(l)).map(|c| c.sources().to_vec())
}

/// Whether setting the radii of the live rectangle `live`, drawn as `path`, changes it even at the
/// radii it has: a legacy scale folds into its size, and legacy sheared arcs are cut again where
/// the stored outline differs from today's circular corners.
pub(in crate::cmd) fn needs_recut(path: &PathData, live: &LiveShape) -> bool {
    if live.folded() != *live {
        return true;
    }
    if live.sheared_rectangle_outline().is_none() || !LiveCorners::new(path, Some(live)).is_some_and(|c| c.is_cut()) {
        return false;
    }
    drawn_differently(path, &live.to_path())
}

/// Whether two outlines differ by more than the rounding differences a move can introduce.
fn drawn_differently(path: &PathData, other: &PathData) -> bool {
    path.subpaths.len() != other.subpaths.len()
        || path.subpaths.iter().zip(&other.subpaths).any(|(a, b)| {
            a.closed != b.closed
                || a.anchors.len() != b.anchors.len()
                || a.anchors
                    .iter()
                    .zip(&b.anchors)
                    .any(|(a, b)| a.p.distance(b.p) > 1e-9 || a.h_in.distance(b.h_in) > 1e-9 || a.h_out.distance(b.h_out) > 1e-9)
        })
}

/// Equivalent effective ellipse starts and sweeps, allowing rounding from wrapping a turn.
/// Starts are circular; sweeps retain their direction and size.
pub(in crate::cmd) fn same_pie_angles(old: Option<(f64, f64)>, new: Option<(f64, f64)>) -> bool {
    match (old, new) {
        (None, None) => true,
        (Some((start, span)), Some((start2, span2))) => {
            let turn = (start - start2).rem_euclid(360.0);
            turn.min(360.0 - turn) < 1e-9 && (span - span2).abs() < 1e-9
        }
        _ => false,
    }
}

/// Whether a live shape's anchors are laid out differently after an edit: a star's
/// ([`star_relaid`]), a polygon's side count or drawn corners, or an ellipse's effective pie angles.
fn relaid(old: &LiveShape, new: &LiveShape) -> bool {
    let pie = |(start, end): (f64, f64)| {
        let span = (end - start).rem_euclid(360.0);
        (start.is_finite() && end.is_finite() && span.min(360.0 - span) >= 1e-9).then_some((start.rem_euclid(360.0), span))
    };
    match (old, new) {
        (LiveShape::Polygon { sides: was, .. }, LiveShape::Polygon { sides: now, .. }) => was != now || corner_layout(old) != corner_layout(new),
        (LiveShape::Figure { .. }, LiveShape::Figure { .. }) => {
            old.polygon_outline().anchor_count() != new.polygon_outline().anchor_count() || corner_layout(old) != corner_layout(new)
        }
        (LiveShape::Ellipse { pie: was, .. }, LiveShape::Ellipse { pie: now, .. }) => {
            !same_pie_angles(pie(*was), pie(*now))
                || old.to_path().subpaths.iter().map(|sp| sp.anchors.len()).collect::<Vec<_>>()
                    != new.to_path().subpaths.iter().map(|sp| sp.anchors.len()).collect::<Vec<_>>()
        }
        _ => star_relaid(old, new),
    }
}

/// The transform that takes live shape `old` to `new` where they differ only in place, angle and
/// size (a new Rectangle, Ellipse or Polygon Angle, Polygon Radius, Side Length, Make Sides Equal,
/// Line Length or Line Angle): what moves, turns and scales the rest of the object (a linked
/// opacity mask, gradients and patterns placed on it) with the new shape. A line takes the turn
/// and even scale that take its old ends to its new ones. None when the shape keeps its place,
/// angle and size (a new side count or pie), for a line whose ends met, and when no finite
/// transform takes one to the other.
fn carry(old: &LiveShape, new: &LiveShape) -> Option<Affine> {
    let ratio = |was: f64, now: f64| if was == now { 1.0 } else { now / was };
    let xf = match (old, new) {
        (LiveShape::Rectangle { w, h, xf, .. }, LiveShape::Rectangle { w: w2, h: h2, xf: xf2, .. })
        | (LiveShape::Ellipse { w, h, xf, .. }, LiveShape::Ellipse { w: w2, h: h2, xf: xf2, .. }) => {
            if xf == xf2 && w == w2 && h == h2 {
                return None;
            }
            *xf2 * Affine::scale_non_uniform(ratio(*w, *w2), ratio(*h, *h2)) * xf.inverse()
        }
        (LiveShape::Polygon { radius, xf, .. }, LiveShape::Polygon { radius: r2, xf: xf2, .. }) => {
            if xf == xf2 && radius == r2 {
                return None;
            }
            *xf2 * Affine::scale(ratio(*radius, *r2)) * xf.inverse()
        }
        (LiveShape::Line { a, b }, LiveShape::Line { a: a2, b: b2 }) => {
            let (d, d2) = (*b - *a, *b2 - *a2);
            let len2 = d.hypot2();
            if (a == a2 && b == b2) || len2 <= 0.0 {
                return None;
            }
            // `d2` divided by `d` as complex numbers: the turn and even scale between them.
            let (c, s) = ((d2.x * d.x + d2.y * d.y) / len2, (d2.y * d.x - d2.x * d.y) / len2);
            let turn = Affine::new([c, s, -s, c, 0.0, 0.0]);
            Affine::translate(*a2 - turn * *a) * turn
        }
        _ => return None,
    };
    xf.as_coeffs().iter().all(|c| c.is_finite()).then_some(xf)
}

pub(super) fn set_live_shape(s: &mut Session, p: &Value) -> Result<Value> {
    check_switches(
        p,
        &[
            "constrainPie",
            "invertPie",
            "makeSidesEqual",
            "rectanglesOnly",
            "recoverRoundedCorners",
            "relativeRadii",
            "strokes",
            "symbolArtStrokes",
            "patterns",
        ],
        "object.setLiveShape",
    )?;
    check_numbers(p, &["radius", "sides", "points", "ratio", "shaft", "head", "teeth", "depth"], "object.setLiveShape")?;
    // `items`: objects each with its own `corners`; else `ids` (or the selection) sharing them.
    let items = match p.get("items").filter(|v| !v.is_null()) {
        None => None,
        Some(Value::Array(a)) => Some(
            a.iter()
                .map(|it| {
                    let id = it
                        .get("id")
                        .and_then(Value::as_u64)
                        .map(NodeId)
                        .ok_or_else(|| bad("object.setLiveShape", format!("each of `items` is {{id, corners?}} with an object id, not {it}")))?;
                    Ok((id, corners_param(it)?))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        Some(v) => return Err(bad("object.setLiveShape", format!("`items` must be an array of {{id, corners?}}, not {v}"))),
    };
    let mut ids = match &items {
        Some(items) => items.iter().map(|(id, _)| *id).collect(),
        None => targets(s, p)?,
    };
    // Restore recovered metadata and remap the drawn selection only once per object.
    let mut seen = BTreeSet::new();
    ids.retain(|id| seen.insert(*id));
    let shared = corners_param(p)?;
    let corners_of = |id: NodeId| match &items {
        Some(items) => items.iter().find(|(i, _)| *i == id).and_then(|(_, c)| c.clone()),
        None => shared.clone(),
    };
    let kind = p
        .get("kind")
        .filter(|v| !v.is_null())
        .map(|v| {
            serde_json::from_value::<CornerKind>(v.clone())
                .map_err(|_| bad("object.setLiveShape", format!("`kind` must be \"round\", \"invertedRound\" or \"chamfer\", not {v}")))
        })
        .transpose()?;
    let relative_radii = p.get("relativeRadii").and_then(Value::as_bool);
    // A number that must be `what` (None when absent).
    let number = |k: &str, ok: fn(f64) -> bool, what: &str| -> Result<Option<f64>> {
        match p.get(k) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_f64()
                .filter(|x| x.is_finite() && ok(*x))
                .map(Some)
                .ok_or_else(|| bad("object.setLiveShape", format!("`{k}` must be {what}, not {v}"))),
        }
    };
    let angle = |k: &str| Ok::<_, EngineError>(number(k, |_| true, "an angle in degrees")?.map(|a| a.rem_euclid(360.0)));
    let length = |k: &str| number(k, |x| x > 0.0 && x <= crate::coord_limit(), "a length in points above 0");
    // Saved steps ([`Session::replay`]) can hold values a direct call refuses, recorded before these
    // checks: a negative radius is 0, a whole side count of 0 or more is brought into 3 to 1000, and
    // a fractional or negative one is ignored. A whole number written as 5.0 counts as 5, as in a
    // direct call.
    let replaying = s.replaying();
    let radius = if replaying {
        number("radius", |_| true, "a number")?.map(|r| r.max(0.0))
    } else {
        number("radius", |r| r >= 0.0, "a radius of 0 or more")?
    };
    // A polygon's side count: a whole number from 3 to 1000.
    let sides = if replaying {
        number("sides", |_| true, "a number")?.filter(|n| n.fract() == 0.0 && *n >= 0.0).map(|n| n.min(1000.0) as u64)
    } else {
        number("sides", |n| n.fract() == 0.0 && (3.0..=1000.0).contains(&n), "a whole number from 3 to 1000")?.map(|n| n as u64)
    };
    // A star's Star Properties: its point count (a whole number from 2 to 1000, as `shape.star`
    // takes it) and its ratio (inner radius over outer radius, above 0 and up to 1). Both are
    // checked on replay too: no recording predates them.
    let points = number("points", |n| n.fract() == 0.0 && (2.0..=1000.0).contains(&n), "a whole number from 2 to 1000")?.map(|n| n as u64);
    let ratio = number("ratio", |r| r > 0.0 && r <= 1.0, "a ratio above 0 and up to 1")?;
    // A new point count lays a star's corners out again, so the corners a radius or kind would set
    // can't be told from the anchors selected before it.
    if points.is_some() && (radius.is_some() || kind.is_some()) {
        return Err(bad("object.setLiveShape", "`points` can't be set with `radius` or `kind`: set the corners in a call of their own"));
    }
    // A heart's, arrow's or gear's own numbers. New teeth lay a gear's corners out again, as a new
    // point count does a star's.
    let figure = FigureValues::read(p, "object.setLiveShape")?;
    if figure.teeth.is_some() && (radius.is_some() || kind.is_some()) {
        return Err(bad("object.setLiveShape", "`teeth` can't be set with `radius` or `kind`: set the corners in a call of their own"));
    }
    // An ellipse's pie (Ellipse Properties: Pie Start and End Angle, degrees; Invert Pie swaps them).
    let (pie_start, pie_end) = (angle("pieStart")?, angle("pieEnd")?);
    let invert = p.get("invertPie").and_then(Value::as_bool) == Some(true);
    // Constrain Pie Angle: the one angle given moves the other by as much, so each ellipse keeps
    // its span (its end angle less its start angle, counterclockwise).
    let constrain = p.get("constrainPie").and_then(Value::as_bool) == Some(true);
    if constrain && (invert || pie_start.is_some() == pie_end.is_some()) {
        return Err(bad("object.setLiveShape", "`constrainPie` needs one of `pieStart` and `pieEnd`, without `invertPie`"));
    }
    // A polygon's Polygon Properties: its angle, radius or side length, Make Sides Equal.
    let (polygon_angle, polygon_radius, side) = (angle("polygonAngle")?, length("polygonRadius")?, length("sideLength")?);
    let equal = p.get("makeSidesEqual").and_then(Value::as_bool) == Some(true);
    // A rectangle's Rectangle Angle and an ellipse's Ellipse Angle, as `polygonAngle` turns a polygon.
    let (rectangle_angle, ellipse_angle) = (angle("rectangleAngle")?, angle("ellipseAngle")?);
    // Whether a shape at `now` already stands at `a`: a turn the rounding of an earlier one left
    // (89.999999999°, or 359.9999999999° against 0°) counts as no change.
    let at_angle = |now: Option<f64>, a: f64| {
        now.is_some_and(|n| {
            let d = (n - a).rem_euclid(360.0);
            d.min(360.0 - d) < 1e-9
        })
    };
    // A line's Line Properties: its length (its first end stays) and its angle (about its midpoint).
    // A line's length can reach across the whole canvas, past the coordinate limit: its ends are
    // checked below.
    let line_length = number("lineLength", |x| x > 0.0, "a length in points above 0")?;
    let line_angle = angle("lineAngle")?;
    // An ellipse's pie becomes `pie_of(pie)`. An end of 0 is a full turn (Illustrator shows a whole
    // ellipse as 0° to 360°).
    let end_of = |a: f64| if a == 0.0 { 360.0 } else { a };
    let pie_of = |pie: (f64, f64)| {
        let span = (pie.1 - pie.0).rem_euclid(360.0);
        let pie = match (constrain, pie_start, pie_end) {
            // The angle it already has: nothing moves.
            (true, Some(a), _) if a == pie.0 => pie,
            (true, _, Some(a)) if end_of(a) == pie.1 => pie,
            // A whole ellipse (a span of 0) stays whole.
            (true, Some(a), _) => (a, end_of((a + span).rem_euclid(360.0))),
            (true, _, Some(a)) => ((a - span).rem_euclid(360.0), end_of(a)),
            _ => (pie_start.unwrap_or(pie.0), pie_end.map_or(pie.1, end_of)),
        };
        if invert { (pie.1.rem_euclid(360.0), end_of(pie.0)) } else { pie }
    };
    // When every value given is the current one, the document and its undo history stay as they
    // are.
    let st = s.doc()?;
    // `rectanglesOnly`: the live rectangles among the targets; the other objects stay as they are.
    let ids: Vec<NodeId> = if p.get("rectanglesOnly").and_then(Value::as_bool) == Some(true) {
        let rectangle = |id: &NodeId| matches!(st.doc.node(*id).map(|n| &n.kind), Some(NodeKind::Path { live: Some(l), .. }) if matches!(**l, LiveShape::Rectangle { .. }));
        ids.into_iter().filter(rectangle).collect()
    } else {
        ids
    };
    // A ratio is the inner radius over the outer one: a star whose outer radius is 0 has none to set.
    if ratio.is_some() && ids.iter().any(|id| matches!(st.doc.node(*id).and_then(|n| n.live_shape()), Some(LiveShape::Star { r1, .. }) if *r1 <= 0.0))
    {
        return Err(bad("object.setLiveShape", "a star whose outer radius is 0 has no ratio to set"));
    }
    // The lines that Line Length or Line Angle changes, as they become. A line that would reach
    // past the document's coordinate limit is an error before anything changes.
    let mut lines = std::collections::BTreeMap::new();
    if line_length.is_some() || line_angle.is_some() {
        for id in &ids {
            let Some(NodeKind::Path { live: Some(l), .. }) = st.doc.node(*id).map(|n| &n.kind) else { continue };
            if let Some(new) = line_edit(l, line_length, line_angle) {
                let LiveShape::Line { a, b } = &new else { continue };
                let limit = st.doc.coord_limit();
                if ![a.x, a.y, b.x, b.y].iter().all(|c| c.abs() <= limit) {
                    return Err(bad("object.setLiveShape", format!("coordinate out of range (limit ±{limit} pt)")));
                }
                lines.insert(*id, new);
            }
        }
    }
    // Expanded paths keep their geometry until an explicit corner edit recovers their outline.
    let recovered: std::collections::BTreeMap<_, _> = if p["recoverRoundedCorners"] == true {
        ids.iter()
            .filter_map(|id| match &st.doc.node(*id)?.kind {
                NodeKind::Path { path, live: None, .. } => LiveCorners::recover_shape(path).map(|shape| (*id, shape)),
                _ => None,
            })
            .collect()
    } else {
        std::collections::BTreeMap::new()
    };
    let has_values = |id: &NodeId| {
        let Some(NodeKind::Path { path, live, .. }) = st.doc.node(*id).map(|n| &n.kind) else { return true };
        if lines.contains_key(id) {
            return false;
        }
        let live = live.as_deref().or_else(|| recovered.get(id));
        match live {
            Some(l @ LiveShape::Polygon { sides: now, .. })
                if !(sides.is_none_or(|n| n.clamp(3, 1000) == u64::from(*now))
                    && (!equal || l.polygon_sides_equal())
                    && polygon_angle.is_none_or(|a| at_angle(l.polygon_angle(), a))
                    && side.and_then(|len| l.polygon_radius_for_side(len)).or(polygon_radius).is_none_or(|r| l.polygon_radius() == Some(r))) =>
            {
                return false;
            }
            Some(l @ LiveShape::Star { points: now, .. })
                if !(points.is_none_or(|n| n.clamp(2, 1000) == u64::from(*now))
                    && ratio.is_none_or(|r| l.star_ratio().is_some_and(|k| (k - r).abs() < 1e-12))) =>
            {
                return false;
            }
            Some(l @ LiveShape::Ellipse { pie, .. }) if pie_of(*pie) != *pie || ellipse_angle.is_some_and(|a| !at_angle(l.shape_angle(), a)) => {
                return false;
            }
            Some(l @ LiveShape::Rectangle { .. }) if rectangle_angle.is_some_and(|a| !at_angle(l.shape_angle(), a)) => return false,
            Some(LiveShape::Figure { figure: f, .. }) if figure.on(*f) != *f => return false,
            _ => {}
        }
        if relative_radii.is_some_and(|on| takes_rounding(live) && live.is_some_and(LiveShape::radii_relative) != on) {
            return false;
        }
        if radius.is_none() && kind.is_none() {
            return true;
        }
        let Some(c) = LiveCorners::new(path, live) else { return true };
        let picked = corners_of(*id).unwrap_or_else(|| c.picked(st.selection.anchors.get(id)));
        (radius.is_none() || live.is_none_or(|l| !needs_recut(path, l)))
            && picked.iter().all(|k| {
                *k < c.base.anchor_count()
                    // A radius stored in document units can be larger than it draws; a relative
                    // one is compared as the fraction `set_corners` would store for it, to a
                    // precision of 1e-9 pt on a corner whose maximum is 1 pt or more.
                    && radius.is_none_or(|r| {
                        let r = r.max(0.0);
                        if c.radii_relative() {
                            let max = c.corner(*k).map_or(0.0, |c| c.max_radius());
                            let fraction = if max > 1e-12 { (r / max).clamp(0.0, 1.0) } else { 0.0 };
                            (c.radius(*k) - fraction).abs() * max.max(1.0) < 1e-9
                        } else {
                            (c.radius(*k) - r).abs() < 1e-9
                        }
                    })
                    && kind.is_none_or(|kd| c.kind(*k) == kd)
            })
    };
    // The objects every value given already matches stay as they are, beside others that change.
    let ids: Vec<NodeId> = ids.into_iter().filter(|id| !has_values(id)).collect();
    if ids.is_empty() {
        return ok();
    }
    // The live shapes that the polygon, rectangle, ellipse and line values change: each as it is and
    // as it becomes.
    let mut reshaped = std::collections::BTreeMap::new();
    for id in &ids {
        let Some(NodeKind::Path { live: Some(old), .. }) = st.doc.node(*id).map(|n| &n.kind) else { continue };
        let mut new = (**old).clone();
        let mut edited = false;
        if let l @ LiveShape::Polygon { .. } = &mut new
            && (sides.is_some() || polygon_angle.is_some() || polygon_radius.is_some() || side.is_some() || equal)
        {
            if let Some(n) = sides {
                l.set_sides(n);
            }
            if equal {
                l.make_sides_equal();
            }
            if let Some(a) = polygon_angle {
                l.set_polygon_angle(a);
            }
            // A side length sets the radius that gives it (with the new side count).
            if let Some(r) = side.and_then(|len| l.polygon_radius_for_side(len)).or(polygon_radius) {
                l.set_polygon_radius(r);
            }
            edited = true;
        }
        if let l @ LiveShape::Star { .. } = &mut new
            && (points.is_some() || ratio.is_some())
        {
            if let Some(n) = points {
                l.set_points(n);
            }
            if let Some(r) = ratio {
                l.set_star_ratio(r);
            }
            edited = true;
        }
        if let Some(a) = rectangle_angle
            && let l @ LiveShape::Rectangle { .. } = &mut new
        {
            l.set_shape_angle(a);
            edited = true;
        }
        if let l @ LiveShape::Ellipse { .. } = &mut new
            && (pie_start.is_some() || pie_end.is_some() || invert || ellipse_angle.is_some())
        {
            if let Some(a) = ellipse_angle {
                l.set_shape_angle(a);
            }
            if let LiveShape::Ellipse { pie, .. } = l {
                *pie = pie_of(*pie);
            }
            edited = true;
        }
        if figure.any()
            && let Some(f) = new.figure()
        {
            edited |= new.set_figure(figure.on(f));
        }
        if let Some(line) = lines.get(id) {
            new = line.clone();
            edited = true;
        }
        if edited {
            reshaped.insert(*id, ((**old).clone(), new));
        }
    }
    // A ratio that changes which corners a rounded star cuts lays its anchors out again, as a new
    // point count does, so the corners a radius or kind would set can't be told apart.
    if ratio.is_some() && (radius.is_some() || kind.is_some()) && reshaped.values().any(|(old, new)| star_relaid(old, new)) {
        return Err(bad(
            "object.setLiveShape",
            "this `ratio` changes the star's anchors, so it can't be set with `radius` or `kind`: set the corners in a call of their own",
        ));
    }
    // A shape that moves, turns or scales takes the rest of the object along as a transform does:
    // Scale Strokes & Effects, scaling symbol art strokes and Transform Patterns take their
    // options as a transform does, with the chosen values recorded for replay. Corner radii in
    // the rest of the object keep their size, as the shape's own do.
    let carried: Vec<NodeId> = reshaped.iter().filter(|(_, (old, new))| carry(old, new).is_some()).map(|(id, _)| *id).collect();
    let scales = reshaped.values().any(|(old, new)| carry(old, new).is_some_and(|xf| Scaling::factor(xf).is_some()));
    let base = if scales {
        let sc = scaling_options(s, p);
        s.note_journal("strokes", serde_json::json!(sc.strokes));
        if sc.strokes {
            s.note_journal("symbolArtStrokes", serde_json::json!(sc.symbol_art_strokes));
        }
        sc
    } else {
        Scaling::default()
    };
    // Resolve implicit corner picks while drawn indices still refer to the original outline.
    let st = s.doc()?;
    let implicit: std::collections::BTreeMap<_, _> = ids
        .iter()
        .filter_map(|id| {
            if corners_of(*id).is_some() {
                return None;
            }
            let partial = st.selection.anchors.get(id)?;
            let NodeKind::Path { path, live, .. } = &st.doc.node(*id)?.kind else { return None };
            let c = LiveCorners::new(path, live.as_deref().or_else(|| recovered.get(id)))?;
            let picked = c.corners_of(partial);
            (!picked.is_empty()).then_some((*id, picked))
        })
        .collect();
    let sc = Scaling { patterns: !carried.is_empty() && transform_patterns(s, p, &carried)?, keep_corners: true, ..base };
    s.edit("Live Shape", |d, sel| {
        // Each object once, however often `ids` or `items` names it.
        for (id, (old, new)) in &reshaped {
            let n = d.node_mut(*id).ok_or(EngineError::NoNode(*id))?;
            if let Some(xf) = carry(old, new) {
                // The bounding box keeps its angle: a shape angle is the shape's own.
                let bbox_angle = n.bbox_angle;
                n.transform(xf, sc);
                n.bbox_angle = bbox_angle;
                n.drop_plain_port_frame();
            } else if matches!(old, LiveShape::Line { a, b } if a == b) && matches!(new, LiveShape::Line { a, b } if a != b) {
                // Lengthening a point creates new line geometry with no affine map from the old line.
                let mut extras = n.extras_mut();
                extras.port_frame = None;
                extras.port_segment_delta = None;
            }
            if let NodeKind::Path { path, live, .. } = &mut n.kind {
                *live = Some(Box::new(new.clone()));
                *path = new.to_path();
            }
        }
        for id in &ids {
            let Some(NodeKind::Path { path, live, .. }) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            if let Some(shape) = recovered.get(id) {
                *live = Some(Box::new(shape.clone()));
            }
            if let Some(on) = relative_radii
                && let Some(l) = live.as_deref_mut()
            {
                convert_radii_relative(l, on);
                *path = l.to_path();
            }
            if radius.is_none() && kind.is_none() {
                continue;
            }
            // The corners to edit, the Direct-Selected ones and the anchor layout before the edit.
            let Some(c) = LiveCorners::new(path, live.as_deref()) else { continue };
            let corners = corners_of(*id);
            let picked = match &corners {
                Some(k) if k.last().is_some_and(|k| *k >= c.base.anchor_count()) => {
                    let n = c.base.anchor_count();
                    let past: Vec<_> = k.range(n..).collect();
                    return Err(bad("object.setLiveShape", format!("object {id} has anchors 0–{} for `corners`, not {past:?}", n.saturating_sub(1))));
                }
                Some(k) => k.clone(),
                None => implicit.get(id).map_or_else(|| c.all(), |picked| picked.iter().copied().filter(|k| *k < c.base.anchor_count()).collect()),
            };
            recut(path, live, sel, *id, &picked, radius, kind);
        }
        for (id, (old, new)) in &reshaped {
            // Anchors and segments selected on the old layout would name others on a new one, or none.
            if relaid(old, new) {
                sel.select_path_whole(*id);
            }
        }
        // The snap to the pixel grid moves the patterns of a carried shape when the carry did.
        for id in &ids {
            let snap = Scaling { patterns: sc.patterns && carried.contains(id), ..Scaling::default() };
            super::pixelgrid::resnap_with(d, *id, snap);
        }
        // A shape named in `ids` and not selected is not checked after the edit: one that a turn or
        // a new radius would take past the coordinate limit is an error here, and nothing changes.
        if !crate::sanity::objects_in_range(d, &ids) {
            return Err(bad("object.setLiveShape", format!("coordinate out of range (limit ±{} pt)", d.coord_limit())));
        }
        Ok(())
    })?;
    ok()
}

/// The anchor as drawn after an edit that stands for anchor `r` as drawn before it. `before` and
/// `after` list, for each anchor as drawn (per subpath), the anchor of the uncut outline it comes
/// from ([`LiveCorners::sources`]), and `k` is the outline anchor `r` comes from, numbered as after
/// the edit. When that outline anchor is drawn with as many anchors as before, `r` keeps its place
/// among them (the same end of a cut corner); otherwise it goes to the first of them. `None` when
/// the outline anchor is not drawn after the edit.
pub(in crate::cmd) fn same_corner_anchor(before: &[Vec<usize>], r: AnchorRef, after: &[Vec<usize>], k: usize) -> Option<AnchorRef> {
    // The anchors drawn for `k` in the order the path runs through them: a corner cut at a closed
    // subpath's start is drawn with its last anchor and its first, in that order.
    fn drawn(sources: &[Vec<usize>], k: usize) -> Vec<AnchorRef> {
        let mut out = vec![];
        for (si, v) in sources.iter().enumerate() {
            let n = v.len();
            let at: Vec<usize> = (0..n).filter(|&ai| v[ai] == k).collect();
            let from = at.iter().position(|&ai| v[(ai + n - 1) % n] != k).unwrap_or(0);
            out.extend(at[from..].iter().chain(&at[..from]).map(|&ai| (si, ai)));
        }
        out
    }
    let was = drawn(before, *before.get(r.0)?.get(r.1)?);
    let now = drawn(after, k);
    let nth = was.iter().position(|a| *a == r)?;
    if was.len() == now.len() { now.get(nth).copied() } else { now.first().copied() }
}

/// Cut corners while following selected anchors, segment endpoints and the key through the
/// drawn layout. An anchor selection expands to each corner's drawn anchors. Edges between
/// corners follow their outgoing and incoming ends; other segments need adjacent mapped endpoints.
pub(in crate::cmd) fn recut(
    path: &mut PathData,
    live: &mut Option<Box<LiveShape>>,
    sel: &mut Selection,
    id: NodeId,
    picked: &BTreeSet<usize>,
    radius: Option<f64>,
    kind: Option<CornerKind>,
) {
    let before = LiveCorners::new(path, live.as_deref()).map(|c| {
        let selected = sel.anchors.get(&id).map(|a| {
            // Segment endpoints follow their edges; only independent anchors expand to a
            // corner's complete drawn selection when its cut changes the anchor layout.
            let mut independent = a.clone();
            if let Some(segments) = sel.segments.get(&id) {
                for &(si, k) in segments {
                    if let Some(sp) = path.subpaths.get(si) {
                        independent.remove(&(si, k));
                        independent.remove(&(si, if k + 1 < sp.anchors.len() { k + 1 } else { 0 }));
                    }
                }
            }
            c.corners_of(&independent)
        });
        (selected, c.sources().to_vec(), sel.segments.get(&id).cloned().unwrap_or_default())
    });
    set_corners(path, live, picked, radius, kind);
    if let Some((selected, layout, segments)) = before
        && let Some(c) = LiveCorners::new(path, live.as_deref())
        && c.sources() != layout
    {
        let mapped: Vec<Vec<_>> = layout
            .iter()
            .zip(c.sources())
            .map(|(before, after)| {
                let grouped = |sources: &[usize]| {
                    let mut groups = std::collections::BTreeMap::<usize, Vec<usize>>::new();
                    for (ai, &k) in sources.iter().enumerate() {
                        groups.entry(k).or_default().push(ai);
                    }
                    for (&k, anchors) in &mut groups {
                        let first = anchors.iter().position(|&ai| sources[(ai + sources.len() - 1) % sources.len()] != k).unwrap_or(0);
                        anchors.rotate_left(first);
                    }
                    groups
                };
                let (was, now) = (grouped(before), grouped(after));
                let mut to = vec![None; before.len()];
                for (k, anchors) in was {
                    if let Some(new) = now.get(&k) {
                        for (nth, ai) in anchors.iter().enumerate() {
                            to[*ai] = new.get(if anchors.len() == new.len() { nth } else { 0 }).copied();
                        }
                    }
                }
                to
            })
            .collect();
        // An edge between corners runs from the outgoing end of its first corner to the
        // incoming end of the next. A single anchor map cannot express both roles.
        let edges: Vec<std::collections::BTreeMap<_, _>> = c
            .sources()
            .iter()
            .zip(&path.subpaths)
            .map(|(sources, sp)| {
                (0..sp.segment_count())
                    .filter_map(|k| {
                        let pair = (sources[k], sources[(k + 1) % sources.len()]);
                        (pair.0 != pair.1).then_some((pair, k))
                    })
                    .collect()
            })
            .collect();
        let kept: BTreeSet<_> = segments
            .iter()
            .filter_map(|&(si, k)| {
                let was = layout.get(si)?;
                let pair = (*was.get(k)?, *was.get((k + 1) % was.len())?);
                edges.get(si)?.get(&pair).copied().map(|k| (si, k))
            })
            .collect();
        sel.renumber_anchors(id, &mapped, path);
        for &(si, k) in &kept {
            let n = path.subpaths[si].anchors.len();
            sel.anchors.entry(id).or_default().extend([(si, k), (si, (k + 1) % n)]);
        }
        if !kept.is_empty() {
            sel.segments.entry(id).or_default().extend(kept);
        }
        if let Some(selected) = selected {
            let anchors = c.anchors_of(&selected);
            if !anchors.is_empty() {
                sel.anchors.entry(id).or_default().extend(anchors);
            }
        }
    }
}
