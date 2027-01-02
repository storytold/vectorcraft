//! Art, scatter and pattern brushes: art bent along the path by arc length.
//!
//! Art coordinates `(x, y)` map to the path point at arc length `s(x)` offset by
//! `(y - centre) × cross` along the path's left normal. Art outlines come out as cubics fitted
//! to the bent art, so curves stay curves and long straight edges bend with the path (#3926);
//! where that would take more anchors than chords, they are flattened and subdivided instead. The
//! strokes in an Art brush's art are outlined first, so their weight, caps, joins and dashes bend and
//! stretch with the art; they stay strokes where the art is only moved, turned and evenly scaled.

use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, CubicBez, FillRule, ParamCurve, PathData, PathEl, Point, Rect, SubPath, Vec2};
use kurbo::ParamCurveNearest;
use vectorcraft_doc::brush_room::{self, MAX_MITER_DEG};
use vectorcraft_doc::live::{paint_lines, unpainted_lines};
use vectorcraft_doc::overprint::reshapes_only;
use vectorcraft_doc::pattern::MaskScope;
use vectorcraft_doc::{
    Appearance, AppearanceItem, ArrowAlign, Arrowhead, Document, Effect, EnvelopeKind, FillLayer, LineCap, MAX_COORD, Node, NodeId, NodeKind,
    StrokeLayer, TextKind, WidthProfile,
};

use crate::track::{Rng, Track, normal, tracks, tracks_at};
use crate::{ArtBrush, ArtScale, CornerSource, CountStopped, Direction, PatternBrush, PatternFit, PenAt, Scatter, Variation, tolerance};

/// Longest mapped segment (points in document space).
const MAX_SEG: f64 = 1.5;
/// Hard cap on subdivisions per art segment.
const MAX_SUB: usize = 4000;
/// Anchors one brushed stroke may emit in total, across every track, tile and copy.
///
/// Each factor is capped on its own (20,000 tiles a run, [`MAX_SUB`] subdivisions a segment,
/// 20,000 copies a track), but those caps are per track and a path has as many tracks as it has
/// subpaths, so they multiply rather than bound: one track at its cap measures 20,000 nodes and
/// 320,000 anchors, and sixteen subpaths measure exactly sixteen times that (#3594). This is the
/// cap on the product. The per-factor caps still shape each one.
///
/// The same figure as the stacked-effects budget (`effects::distort::MAX_COPY_ANCHORS`, #3578),
/// and bounded the same way: per brushed stroke rather than per document, so many strokes that
/// each reach it still add up. Six times what one track at its own cap draws, so it bites only
/// where the caps were multiplying.
const MAX_ANCHORS: usize = 2_000_000;
/// Bound extra splits in one piece even when an imported profile supplies many width points.
const MAX_WIDTH_BREAKS: usize = 256;
/// Points on each side of the box an Auto-Sliced pattern brush corner masks its tiles with.
const MASK_STEPS: usize = 32;

/// Crossings of art outlines and corners of the path that get a point, along one subpath. Past it
/// (a path with thousands of corners under art with long edges) the corners are joined straight,
/// so the output stays within what the chords' own caps allow.
const MAX_CORNER_CUTS: usize = 100_000;

/// A map that bends art. Where it is cut at [`Warp::corners`], the second argument says which part
/// a point belongs to: how many of the corners lie before it.
type Bend<'a> = &'a dyn Fn(Point, usize) -> Point;

#[derive(Clone, Copy)]
struct Warp<'a> {
    flat_tol: f64,
    max_du: f64,
    doc_tol: f64,
    width_scale: f64,
    breaks: &'a [f64],
    /// Art x, in order, where the map jumps from one side of a corner of the path to the other.
    /// Each of them is in `breaks` too.
    corners: &'a [f64],
    /// For each of `corners`, where it is on the path and how far a point there is for its turn
    /// ([`Track::corner_point`]).
    points: &'a [(Point, f64)],
    /// The room left for brush art along a path without corners ([`brush_room::room`]).
    room: f64,
    source_origin: Vec2,
    /// Which opacity masks bend with the art they mask.
    scope: MaskScope,
    /// The bounds of the object an opacity mask is on, for the mask's art, whose objects that can't
    /// bend are kept ([`keeps_kind`]). `None` outside masks.
    masks: Option<Rect>,
    /// The bounds that the owners of the art's masks had before their strokes were outlined, when
    /// they were ([`outline_profile_art`]).
    owners: Option<&'a MaskOwners>,
    /// The width factor at a point of the art, for the strokes that follow it along their path
    /// ([`tapers`]).
    taper: Option<&'a dyn Fn(Point) -> f64>,
}

/// The bounds of the object that an opacity mask is on, by where the art of the mask is.
type MaskOwners = std::collections::HashMap<*const Node, Rect>;

/// Bend every path under `n` through `f`. Each art segment comes out as cubics that follow it
/// through the bend to within [`fit_tol`] of `doc_tol`, the flattening tolerance in document
/// space, so the art keeps its curves (#3926). Where that cannot be done in no more anchors than
/// chords would take, the path is flattened with `flat_tol` (art space) and subdivided so no chord
/// is longer than `max_du` along x, as it always was. Both routes also split the art where it
/// crosses each of `breaks` (art x, in order), so a turn of the map there is not stepped over.
/// Where an outline crosses one of `corners`, its two sides run on to a point ([`miter`]).
/// Stroke widths scale by `width_scale`, and the strokes that taper take a width profile from
/// `taper` ([`taper_rows`]). Text, images and symbol instances can't bend and are
/// dropped. The art of a linked opacity mask, and of any mask of a design's copy in a graph
/// ([`MaskScope`]), bends with the object it masks. An image, type or other object in it that can't
/// bend moves, turns and scales as the bend does at its center ([`affine_at`]), as without it the
/// mask would hide the art. A symbol instance does so at the center of the masked object, since its
/// own bounds need the document. The strokes such an object holds scale by `width_scale` too
/// ([`scale_held_strokes`]).
fn warp_node(n: &Node, f: Bend<'_>, warp: Warp<'_>) -> Option<Node> {
    if let Some(masked) = warp.masks
        && keeps_kind(n)
    {
        let whole = |p: Point| f(p, part_at(p.x, warp.corners));
        let a = affine_at(&whole, placed_box(n).unwrap_or(masked), warp.width_scale)?;
        let mut out = prepared(n, warp.width_scale, warp.scope, true)?;
        warp.scope.transform(&mut out, a, false);
        return Some(out);
    }
    let taper = warp.taper.filter(|_| !redraws(&n.appearance.effects));
    let warp = Warp { scope: warp.scope.at(n), taper, ..warp };
    let mut out = n.clone();
    out.appearance.scale_strokes(warp.width_scale);
    // Non-affine warps leave positioned gradients in source space. Move them into the
    // writer's coordinates. Affine placement already moves its gradients with the geometry.
    if warp.source_origin != Vec2::ZERO {
        out.appearance.transform_gradients(Affine::translate(-warp.source_origin));
    }
    if let Some(taper) = taper {
        taper_rows(n, &mut out.appearance, f, taper, warp);
    }
    match &mut out.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None;
            *path = warp_path(path, f, warp);
            if path.is_empty() {
                return None;
            }
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => {
            let kids: Vec<Arc<Node>> = children.iter().filter_map(|c| warp_node(c, f, warp)).map(Arc::new).collect();
            if kids.is_empty() {
                return None;
            }
            *children = kids;
        }
        _ => return None,
    }
    map_mask(&mut out, warp.scope, |art, scope| {
        let source = warp.owners.zip(n.extras().mask.as_deref()).and_then(|(owners, m)| owners.get(&Arc::as_ptr(&m.art)).copied());
        let masks = Some(source.or_else(|| n.geometric_bounds()).unwrap_or_default());
        warp_node(art, f, Warp { scope, masks, ..warp })
    });
    Some(out)
}

/// Is `n`, in the art of an opacity mask, an object that can't bend and is moved as one: anything
/// but a path, compound path, group, layer or guide?
fn keeps_kind(n: &Node) -> bool {
    !matches!(
        n.kind,
        NodeKind::Path { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Compound { .. } | NodeKind::RulerGuide { .. }
    )
}

/// The bounds of `n`. `None` for a symbol instance, whose bounds need the document: in the art of an
/// opacity mask it goes with the masked object.
fn placed_box(n: &Node) -> Option<Rect> {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) { None } else { n.geometric_bounds() }
}

/// Scale by `k` the strokes of `n`, an object that is moved as one ([`keeps_kind`]), and of
/// everything it holds: the art of an envelope, blend, Repeat or Intertwine object, the path of type
/// on a path, the art a symbol instance draws, and the art of the opacity masks that move with
/// `n`. Nothing is bent or left out. The transform that places `n` leaves these strokes alone.
/// `outer` is the scope around `n`.
fn scale_held_strokes(n: &mut Node, k: f64, outer: MaskScope) {
    let scope = outer.at(n);
    n.appearance.scale_strokes(k);
    n.scale_art_strokes(k);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(path) = t.type_path_paint.as_deref_mut()
    {
        path.scale_strokes(k);
    }
    for c in n.children_mut().into_iter().flatten() {
        scale_held_strokes(Arc::make_mut(c), k, scope);
    }
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| scope.moves(m)) {
        scale_held_strokes(Arc::make_mut(&mut m.art), k, scope.mask_art());
    }
}

/// The affine map that moves, turns and scales box `b` as `f` does at its center, from points a
/// sixteenth of the box to each side of it. Where `f` flattens the box there, as on the inside of a
/// tight bend, the map moves the box and scales it by `scale`. `None` when `f` can't place the center.
fn affine_at(f: &dyn Fn(Point) -> Point, b: Rect, scale: f64) -> Option<Affine> {
    let c = b.center();
    let (dx, dy) = (Vec2::new(b.width() / 16.0, 0.0), Vec2::new(0.0, b.height() / 16.0));
    let u = (f(c + dx) - f(c - dx)) / (2.0 * dx.x);
    let v = (f(c + dy) - f(c - dy)) / (2.0 * dy.y);
    let mut turn = Affine::new([u.x, u.y, v.x, v.y, 0.0, 0.0]);
    if !turn.is_finite() || turn.determinant().abs() <= 1e-3 * scale * scale {
        turn = Affine::scale(scale);
    }
    let a = Affine::translate(f(c).to_vec2()) * turn * Affine::translate(-c.to_vec2());
    a.is_finite().then_some(a)
}

/// Replace the art of `n`'s opacity mask, if it has one that follows `n` in `scope`, with what
/// `map` makes of it in the scope of that art. Where `map` draws nothing, the mask's art becomes an
/// empty group.
fn map_mask(n: &mut Node, scope: MaskScope, map: impl FnOnce(&Node, MaskScope) -> Option<Node>) {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut())
        && scope.moves(m)
    {
        let id = m.art.id;
        m.art = Arc::new(map(&m.art, scope.mask_art()).unwrap_or_else(|| Node::group(id, vec![])));
    }
}

/// Each subpath of `p` through `f`: fitted cubics when they take no more anchors than the chords
/// would, else the chords, both split at the breaks and corners of `warp` ([`warp_node`]). Points
/// `f` cannot place (not finite) are left out of the chords.
fn warp_path(p: &PathData, f: Bend<'_>, warp: Warp<'_>) -> PathData {
    let mut subs = vec![];
    for sp in &p.subpaths {
        let Some(dense) = densified(sp, warp) else { continue };
        if let Some(fit) = fitted(sp, f, fit_tol(warp.doc_tol), dense.len(), warp) {
            subs.push(fit);
            continue;
        }
        let mapped: Vec<Point> = mapped_chords(&dense, f, sp.closed, warp).into_iter().map(|(_, q)| q).collect();
        if mapped.len() >= 2 {
            subs.push(SubPath::polyline(&mapped, sp.closed));
        }
    }
    PathData::new(subs)
}

/// The points of [`densified`], each in art space and through `f`, with the point two sides run on to
/// ([`miter`]) where the outline goes from one part to another. Those `f` can't place are left out.
fn mapped_chords(dense: &[(Point, usize)], f: Bend<'_>, closed: bool, warp: Warp<'_>) -> Vec<(Point, Point)> {
    // Each point in art space, bent, and its part.
    let pts: Vec<(Point, Point, usize)> = dense.iter().map(|&(p, part)| (p, f(p, part), part)).filter(|(_, q, _)| q.is_finite()).collect();
    let mut out = Vec::with_capacity(pts.len());
    for (i, &(art, a, part)) in pts.iter().enumerate() {
        out.push((art, a));
        let next = if closed && i + 1 == pts.len() { 0 } else { i + 1 };
        let Some(&(_, b, after)) = pts.get(next) else { break };
        if part == after {
            continue;
        }
        // The nearest point apart from the end itself gives the direction there, unless the
        // outline runs across the path to it. A closed outline goes on past its ends.
        let (head, tail) = (&pts[..i], &pts[next + 1..]);
        let (wrap_head, wrap_tail) = if closed { (&pts[i + 1..], &pts[..next]) } else { (&pts[..0], &pts[..0]) };
        let apart = |q: Point, end: Point| q.distance(end) > 1e-6;
        let before = head.iter().rev().chain(wrap_head.iter().rev()).take_while(|q| q.2 == part).find(|q| apart(q.1, a));
        let beyond = tail.iter().chain(wrap_tail).take_while(|q| q.2 == after).find(|q| apart(q.1, b));
        if let (Some(p), Some(q)) = (before, beyond)
            && !same_x(p.0.x, art.x)
            && !same_x(q.0.x, art.x)
        {
            out.extend(corner_point(warp, (part, after), (a, a - p.1), (b, q.1 - b)).map(|point| (art, point)));
        }
    }
    out
}

/// The point ([`miter`]) an outline that ends part `from` at `a` and starts part `to` at `b` runs to
/// at the corner between them. None where it is out of the room left for brush art, as where the
/// art has a kink of its own at the corner: the canvas and the exports would cut it off. Art
/// taller than the room at that corner is cut off already, and its points may be half as far again as
/// its edges put them.
fn corner_point(warp: Warp<'_>, (from, to): (usize, usize), a: (Point, Vec2), b: (Point, Vec2)) -> Option<Point> {
    if from.abs_diff(to) != 1 {
        return None;
    }
    let &(at, factor) = warp.points.get(from.min(to))?;
    let edge = a.0.distance(at).max(b.0.distance(at));
    let most = if edge > warp.room * factor { 1.5 * edge } else { warp.room };
    miter(a, b).filter(|q| q.distance(at) <= most * factor * (1.0 + 1e-9))
}

/// The point outside a corner where an edge that ends at `a` going `ta` and one that starts at `b`
/// going `tb` meet when both run straight on. `None` where they don't meet ahead (on the inside of
/// the turn, or where the art narrows faster than the corner opens) or turn by more than
/// [`MAX_MITER_DEG`]: there the two ends are joined by a straight line.
fn miter((a, ta): (Point, Vec2), (b, tb): (Point, Vec2)) -> Option<Point> {
    let (la, lb) = (ta.hypot(), tb.hypot());
    if !(la > 0.0 && lb > 0.0) {
        return None;
    }
    let (ta, tb) = (ta / la, tb / lb);
    if ta.dot(tb) < MAX_MITER_DEG.to_radians().cos() {
        return None;
    }
    let (gap, turn) = (b - a, ta.cross(tb));
    let (on, back) = (gap.cross(tb) / turn, ta.cross(gap) / turn);
    (on > 1e-6 && back > 1e-6).then(|| a + ta * on).filter(|q| q.is_finite())
}

/// Whether two art x are the same but for rounding.
fn same_x(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-11 * a.abs().max(1.0)
}

/// The part ([`Bend`]) of a piece of an outline whose middle is at art x `x`. A piece that runs
/// along a corner itself is after it, on the side [`Track::frame`] takes there.
fn part_at(x: f64, corners: &[f64]) -> usize {
    corners.partition_point(|&c| c < x || same_x(c, x))
}

/// How many times the outlines that [`warp_node`] bends for `n` cross `corners` (art x, in order),
/// counted to a little past `most`: those of the opacity masks that bend with the art included, and
/// not those of the objects in a mask that move as one ([`keeps_kind`]).
fn corner_cuts(n: &Node, corners: &[f64], most: usize) -> usize {
    if corners.is_empty() {
        return 0;
    }
    let mut cuts = 0;
    // Each object with the scope around it, and whether it is in the art of a mask.
    let mut stack = vec![(n, MaskScope::default(), false)];
    while let Some((n, outer, in_mask)) = stack.pop() {
        if in_mask && keeps_kind(n) {
            continue;
        }
        let scope = outer.at(n);
        match &n.kind {
            NodeKind::Path { path, .. } => {
                for sp in &path.subpaths {
                    for i in 0..sp.segment_count() {
                        if cuts > most {
                            return cuts;
                        }
                        let c = sp.segment(i);
                        let xs = [c.p0.x, c.p1.x, c.p2.x, c.p3.x];
                        let (lo, hi) = xs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &x| (lo.min(x), hi.max(x)));
                        cuts += crossed(corners, lo, hi).len();
                    }
                }
            }
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => {
                stack.extend(children.iter().map(|c| (c.as_ref(), scope, in_mask)));
            }
            // Nothing is drawn for it, its mask included.
            _ => continue,
        }
        if let Some(m) = n.extras().mask.as_deref().filter(|m| scope.moves(m)) {
            stack.push((m.art.as_ref(), scope.mask_art(), true));
        }
    }
    cuts
}

/// `sp` flattened with the flattening tolerance of `warp`, then split at each crossed break (art x,
/// in order): the points the chord route maps, each with its part ([`Bend`]). A finite `max_du` also
/// subdivides chords by their x span in art space, up to [`MAX_SUB`] steps per chord. Where the
/// outline goes from one part to another the point is there twice, once in each. `None` below two
/// flattened points.
fn densified(sp: &SubPath, warp: Warp<'_>) -> Option<Vec<(Point, usize)>> {
    let mut bp = BezPath::new();
    sp.to_bezpath_into(&mut bp);
    let mut pts = vec![];
    craft_geom::flatten(bp.iter(), warp.flat_tol.max(1e-4), |e| {
        if let PathEl::MoveTo(q) | PathEl::LineTo(q) = e {
            pts.push(q);
        }
    });
    if sp.closed && pts.len() > 1 && pts.first()?.distance(*pts.last()?) < 1e-9 {
        pts.pop();
    }
    if pts.len() < 2 {
        return None;
    }
    let segs = if sp.closed { pts.len() } else { pts.len() - 1 };
    let mut dense = vec![*pts.first()?];
    for (&a, &b) in pts.iter().zip(pts.iter().cycle().skip(1)).take(segs) {
        let k = chord_steps(a, b, warp.max_du);
        // The breaks the chord crosses, as parameters along it in order, go in among the even ones.
        let mut cuts: Vec<f64> = crossed(warp.breaks, a.x, b.x).iter().map(|&x| (x - a.x) / (b.x - a.x)).collect();
        cuts.sort_by(f64::total_cmp);
        let mut cuts = cuts.into_iter().peekable();
        for j in 1..=k {
            let even = j as f64 / k as f64;
            while let Some(t) = cuts.next_if(|&t| t < even) {
                dense.push(a.lerp(b, t));
            }
            dense.push(a.lerp(b, even));
        }
    }
    let part: Vec<usize> = dense.windows(2).map(|w| part_at((w[0].x + w[1].x) / 2.0, warp.corners)).collect();
    let mut out = Vec::with_capacity(dense.len() + 2);
    for (w, (&now, &before)) in dense.windows(2).zip(part.iter().zip(part.iter().take(1).chain(&part))) {
        if out.is_empty() || now != before {
            out.push((w[0], now));
        }
        out.push((w[1], now));
    }
    // A closed outline ends where it starts, so that point is only kept in a part of its own.
    if sp.closed && part.first() == part.last() {
        out.pop();
    }
    #[cfg(test)]
    DENSE_POINTS.set(DENSE_POINTS.get() + out.len());
    Some(out)
}

#[cfg(test)]
thread_local! {
    /// How many points [`densified`] has made on this thread.
    pub(crate) static DENSE_POINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The even steps [`densified`] takes along the chord from `a` to `b`.
fn chord_steps(a: Point, b: Point, max_du: f64) -> usize {
    (((b.x - a.x).abs() / max_du).ceil() as usize).clamp(1, MAX_SUB)
}

/// At least as many points as [`mapped_chords`] gives for `sp`, cut by `steps` and at `corners`
/// ([`Warp::corners`]), none of them made. The counting ends with the segment that takes it past
/// `most`. Part steps count too, one more than the length gives, so the same art a little longer or
/// shorter counts for little more or less. The subpaths, segments and flattened points the counting
/// goes through are added to `used`.
fn dense_count(sp: &SubPath, steps: &Steps, corners: &[f64], most: usize, used: &mut usize) -> usize {
    // The corners a chord crosses or ends at. Each can add the point it has on the corner's other side
    // ([`densified`]) and the one its two sides run on to ([`miter`]).
    let met = |a: f64, b: f64| {
        let (lo, hi) = (a.min(b), a.max(b));
        let from = corners.partition_point(|&c| c < lo && !same_x(c, lo));
        corners[from..].partition_point(|&c| c < hi || same_x(c, hi))
    };
    let mut count = 1.0f64;
    *used = used.saturating_add(1);
    for i in 0..sp.segment_count() {
        *used = used.saturating_add(1);
        let c = sp.segment(i);
        let el = if sp.segment_is_line(i) { PathEl::LineTo(c.p3) } else { PathEl::CurveTo(c.p1, c.p2, c.p3) };
        let mut from = c.p0;
        craft_geom::flatten([PathEl::MoveTo(c.p0), el], steps.flat_tol.max(1e-4), |e| {
            if let PathEl::LineTo(to) = e {
                count += ((to.x - from.x).abs() / steps.max_du + 1.0).min(MAX_SUB as f64);
                count += (crossed(&steps.breaks, from.x, to.x).len() + 2 * met(from.x, to.x)) as f64;
                *used = used.saturating_add(1);
                from = to;
            }
        });
        if count > most as f64 {
            break;
        }
    }
    count.ceil() as usize
}

/// The values of `breaks` (in order) strictly between `a` and `b`, either way round.
fn crossed(breaks: &[f64], a: f64, b: f64) -> &[f64] {
    let (lo, hi) = (a.min(b), a.max(b));
    let from = breaks.partition_point(|&x| x <= lo);
    let to = from + breaks[from..].partition_point(|&x| x < hi);
    &breaks[from..to]
}

/// The parameters of `c` (in order, strictly between its ends) where its x is one of `breaks`;
/// `line` when `c` is a line with its handles at thirds, whose x runs evenly.
fn crossings(c: &CubicBez, line: bool, breaks: &[f64]) -> Vec<f64> {
    let xs = [c.p0.x, c.p1.x, c.p2.x, c.p3.x];
    let (lo, hi) = xs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &x| (lo.min(x), hi.max(x)));
    let inside = crossed(breaks, lo, hi);
    if inside.is_empty() {
        return vec![];
    }
    let [a, b, cc, d] = xs;
    let mut ts: Vec<f64> = vec![];
    for &x in inside {
        if line {
            ts.push((x - a) / (d - a));
        } else {
            ts.extend(kurbo::common::solve_cubic(a - x, 3.0 * (b - a), 3.0 * (cc - 2.0 * b + a), d - 3.0 * cc + 3.0 * b - a));
        }
    }
    // Pieces are no shorter than the step the fit reads their ends' directions over.
    ts.retain(|t| t.is_finite() && *t > FIT_DT && *t < 1.0 - FIT_DT);
    ts.sort_by(f64::total_cmp);
    ts.dedup_by(|t, prev| *t - *prev <= FIT_DT);
    ts
}

/// Times an art segment is halved at most while looking for cubics that fit it.
const FIT_DEPTH: u32 = 12;
/// Parameter step of the finite differences that stand in for the bend's derivative.
const FIT_DT: f64 = 1e-6;
/// Share of a piece of an outline its direction at a corner of the path is read over.
const MITER_DT: f64 = 1e-4;
/// Sections a fitted piece is checked at the ends of (the ends themselves are exact).
const FIT_CHECKS: usize = 8;
/// Share of the flattening tolerance the fitted curves hold to. The chords were exact at their
/// points and a few hundredths off between them, so a straight edge bends about as closely.
const FIT_SHARE: f64 = 0.25;
/// Tolerance paths are flattened to before art is laid along them.
pub(crate) const TRACK_TOL: f64 = 0.05;

pub(crate) fn pattern_has_open_tracks(bp: &BezPath) -> bool {
    tracks(bp, TRACK_TOL).iter().any(|track| !track.closed)
}

/// Whether closed subpaths have outer and inner pattern brush turns, respectively.
pub fn closed_pattern_corners(bp: &BezPath) -> (bool, bool) {
    let mut outer = false;
    let mut inner = false;
    for track in tracks(bp, TRACK_TOL).into_iter().filter(|track| track.closed && track.len() > 1e-9) {
        for (index, _) in track.corner_positions() {
            let (a, b) = track.in_out(index);
            if turns_inside(a, b) {
                inner = true;
            } else {
                outer = true;
            }
            if outer && inner {
                return (outer, inner);
            }
        }
    }
    (outer, inner)
}

/// Which tiles [`pattern`] draws along `bp`, in the order of [`crate::Brush::art`]: the side, the outer
/// and the inner corner, the start and the end. A tile counts also where the path is too short for it.
pub(crate) fn drawn_pattern_tiles(pb: &PatternBrush, bp: &BezPath) -> [bool; 5] {
    let mut drawn = [false; 5];
    if !pattern_side_placeable(pb) {
        return drawn;
    }
    let placeable = [true, false].map(|outer| pattern_corner_placeable(pb, outer));
    let sources = [pb.outer_source, pb.inner_source];
    let end_placeable = |tile: &Option<Node>, frame| tile.as_ref().is_some_and(|n| oriented_tile(n, frame, pb.flip_along, pb.flip_across).is_some());
    // Measured once, and not when every subpath is closed.
    let mut ends = None;
    for track in tracks(bp, TRACK_TOL).into_iter().filter(|track| track.len() > 1e-9) {
        drawn[0] = true;
        if !track.closed {
            (drawn[3], drawn[4]) = *ends.get_or_insert_with(|| (end_placeable(&pb.start, pb.start_frame), end_placeable(&pb.end, pb.end_frame)));
        }
        for (index, _) in track.corner_positions() {
            let (incoming, outgoing) = track.in_out(index);
            let own = usize::from(turns_inside(incoming, outgoing));
            // A corner without art of its own takes its source, made of the side, or else the other art.
            if placeable[own] {
                drawn[1 + own] = true;
            } else if sources[own].is_none() && placeable[1 - own] {
                drawn[2 - own] = true;
            }
        }
    }
    drawn
}

fn turns_inside(incoming: Vec2, outgoing: Vec2) -> bool {
    incoming.cross(outgoing) > 0.0
}

/// The distance (document space) fitted curves keep to the bent art, for flattening tolerance
/// `doc_tol`: never below [`TRACK_TOL`], since following the flattened path more closely than it
/// follows the real one only traces its chords.
fn fit_tol(doc_tol: f64) -> f64 {
    (doc_tol * FIT_SHARE).max(TRACK_TOL)
}

/// `sp` through `f` as cubics within `tol` (document space), one or more per art segment so its
/// anchors, corners included, stay anchors. `None` when that takes more than `most` anchors, when
/// a piece still does not fit after [`FIT_DEPTH`] halvings, or when `f` cannot place a point.
///
/// Each piece is the cubic with the bent piece's ends and their derivatives, which is the piece
/// itself where the bend is affine and converges fast where it is not. It is checked against the
/// bend at the same parameters, so the distance measured is never less than the true one. The
/// halving is our own rather than kurbo's `fit_to_bezpath`, which halves until the floats run out
/// on a map that never fits; the depth and the anchor count bound this one.
///
/// A segment is first split where its x crosses one of `breaks` (art x, in order), so a turn of
/// the map there lands on an anchor rather than between the checked positions.
///
/// Where the outline goes from one part of the map to another ([`Bend`]), the two ends are joined
/// through the point they run on to ([`miter`]), or straight where there is none.
fn fitted(sp: &SubPath, f: Bend<'_>, tol: f64, most: usize, warp: Warp<'_>) -> Option<SubPath> {
    if !(tol.is_finite() && tol > 0.0) {
        return None;
    }
    // Each segment, whether it is a line, and the parameters of a piece of it.
    let mut pieces: Vec<(CubicBez, bool, (f64, f64))> = vec![];
    for i in 0..sp.segment_count() {
        let c = sp.segment(i);
        let line = sp.segment_is_line(i);
        // A line's handles sit on its ends, which stalls its parameter there; thirds keep it even.
        let c = if line { CubicBez::new(c.p0, c.p0.lerp(c.p3, 1.0 / 3.0), c.p0.lerp(c.p3, 2.0 / 3.0), c.p3) } else { c };
        let mut t0 = 0.0;
        for t1 in crossings(&c, line, warp.breaks).into_iter().chain([1.0]) {
            pieces.push((c, line, (t0, t1)));
            t0 = t1;
        }
    }
    let part: Vec<usize> = pieces.iter().map(|(c, _, (t0, t1))| part_at(c.eval((t0 + t1) / 2.0).x, warp.corners)).collect();
    // An end of a piece and the direction the outline runs in there: none across the path, where
    // running on would leave the art's own edge.
    let end = |i: usize, last: bool| {
        let ((c, _, (t0, t1)), &part) = (pieces.get(i)?, part.get(i)?);
        let step = (t1 - t0) * MITER_DT;
        let (t, inside) = if last { (*t1, t1 - step) } else { (*t0, t0 + step) };
        let (at, near) = (c.eval(t), c.eval(inside));
        let (p, q) = (f(at, part), f(near, part));
        let way = if same_x(at.x, near.x) {
            Vec2::ZERO
        } else if last {
            p - q
        } else {
            q - p
        };
        (p.is_finite() && way.is_finite()).then_some((p, way))
    };
    let start = f(sp.anchors.first()?.p, *part.first()?);
    if !start.is_finite() {
        return None;
    }
    let mut bp = BezPath::new();
    bp.move_to(start);
    // Pieces allowed: an open subpath's first anchor is one more, a closed one's last piece ends on it.
    let mut room = if sp.closed { most } else { most.checked_sub(1)? };
    for (i, ((c, line, span), &now)) in pieces.iter().zip(&part).enumerate() {
        let at = |t: f64| Some(f(c.eval(t), now)).filter(|q| q.is_finite());
        fit_into(&at, *span, *line, tol, FIT_DEPTH, &mut bp, &mut room)?;
        let next = if sp.closed && i + 1 == pieces.len() { 0 } else { i + 1 };
        let Some(&after) = part.get(next) else { break };
        if after == now {
            continue;
        }
        let (a, b) = (end(i, true)?, end(next, false)?);
        if let Some(tip) = corner_point(warp, (now, after), a, b) {
            bp.line_to(tip);
        }
        // A closed subpath's last join ends on its first anchor, where `close_path` takes it.
        if next > 0 {
            room = room.checked_sub(1)?;
            bp.line_to(b.0);
        }
    }
    if sp.closed {
        bp.close_path();
    }
    // The last piece ends on the first anchor's image, so a closed subpath merges it back in; the
    // count is checked again for a map that jumps right there and keeps the two apart. The points
    // of the corners come on top of it on both routes.
    let around = part.last().filter(|_| sp.closed).into_iter().chain(&part);
    let tips = around.clone().zip(around.skip(1)).filter(|(a, b)| a != b).count();
    PathData::from_bezpath(&bp).subpaths.into_iter().next().filter(|s| s.anchors.len() <= most + tips)
}

/// Pieces for parameters `t0..t1` of the bent segment `at` onto `bp`, which ends at `at(t0)`:
/// halved until each is within `tol`, at most `depth` times and `room` pieces. A `line` that is
/// still straight within `tol` stays a line.
fn fit_into(
    at: &dyn Fn(f64) -> Option<Point>,
    (t0, t1): (f64, f64),
    line: bool,
    tol: f64,
    depth: u32,
    bp: &mut BezPath,
    room: &mut usize,
) -> Option<()> {
    let span = t1 - t0;
    let (p0, p3) = (at(t0)?, at(t1)?);
    // Derivatives read from inside the piece, so a kink at either end (a corner, a turn of the
    // track) stays one.
    let d0 = (at(t0 + FIT_DT)? - p0) * (span / FIT_DT);
    let d1 = (p3 - at(t1 - FIT_DT)?) * (span / FIT_DT);
    let c = CubicBez::new(p0, p0 + d0 / 3.0, p3 - d1 / 3.0, p3);
    let chord = kurbo::Line::new(p0, p3);
    let (mut curve_fits, mut line_fits) = (c.is_finite(), line);
    for k in 1..FIT_CHECKS {
        if !(curve_fits || line_fits) {
            break;
        }
        let u = k as f64 / FIT_CHECKS as f64;
        let q = at(t0 + span * u)?;
        curve_fits &= q.distance(c.eval(u)) <= tol;
        line_fits &= chord.nearest(q, 1e-9).distance_sq <= tol * tol;
    }
    if line_fits || curve_fits {
        *room = room.checked_sub(1)?;
        if line_fits {
            bp.line_to(p3);
        } else {
            bp.curve_to(c.p1, c.p2, p3);
        }
        return Some(());
    }
    let depth = depth.checked_sub(1)?;
    let mid = t0 + span / 2.0;
    fit_into(at, (t0, mid), line, tol, depth, bp, room)?;
    fit_into(at, (mid, t1), line, tol, depth, bp, room)
}

/// Art turned so it runs left → right, flipped as requested; returns it with its bounds.
fn oriented(art: &Node, dir: Direction, flip_along: bool, flip_across: bool) -> Option<(Node, Rect)> {
    let mut a = art.clone();
    let rot = match dir {
        Direction::LeftToRight => Affine::IDENTITY,
        Direction::RightToLeft => Affine::scale_non_uniform(-1.0, 1.0),
        Direction::TopToBottom => Affine::rotate(-std::f64::consts::FRAC_PI_2),
        Direction::BottomToTop => Affine::rotate(std::f64::consts::FRAC_PI_2),
    };
    let flip = Affine::scale_non_uniform(if flip_along { -1.0 } else { 1.0 }, if flip_across { -1.0 } else { 1.0 });
    let m = flip * rot;
    if m != Affine::IDENTITY {
        a.transform(m, false);
    }
    let b = a.geometric_bounds()?;
    (b.width() > 1e-9).then_some((a, b))
}

/// Orient a tile's repeat frame with its art. The frame can be smaller than the art.
fn oriented_tile(art: &Node, frame: Option<Rect>, flip_along: bool, flip_across: bool) -> Option<(Node, Rect)> {
    let (node, bounds) = oriented(art, Direction::LeftToRight, flip_along, flip_across)?;
    let Some(frame) = frame else { return Some((node, bounds)) };
    let x = if flip_along { (-frame.x1, -frame.x0) } else { (frame.x0, frame.x1) };
    let y = if flip_across { (-frame.y1, -frame.y0) } else { (frame.y0, frame.y1) };
    let frame = Rect::new(x.0, y.0, x.1, y.1);
    (frame.width() > 1e-9 && frame.height() > 1e-9).then_some((node, frame))
}

fn oriented_pattern_corner(pb: &PatternBrush, outer: bool) -> Option<(Node, Rect)> {
    let (art, frame) = if outer { (&pb.outer_corner, pb.outer_corner_frame) } else { (&pb.inner_corner, pb.inner_corner_frame) };
    oriented_tile(art.as_ref()?, frame, pb.flip_along, pb.flip_across)
}

/// Returns whether the renderer can orient the artwork in the brush's direction.
pub fn art_brush_placeable(a: &ArtBrush) -> bool {
    oriented(&a.art, a.direction, a.flip_along, a.flip_across).is_some()
}

/// Returns whether the renderer can orient the pattern brush side tile.
pub fn pattern_side_placeable(pb: &PatternBrush) -> bool {
    oriented_tile(&pb.side, pb.side_frame, pb.flip_along, pb.flip_across).is_some()
}

/// Returns whether the renderer can orient the requested pattern brush corner tile.
pub fn pattern_corner_placeable(pb: &PatternBrush, outer: bool) -> bool {
    oriented_pattern_corner(pb, outer).is_some()
}

/// Piecewise-linear map from art x (offset from the art's left edge) to arc length.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AlongMap {
    /// Art-space breakpoints (x0 = 0, x1, x2, x3 = width) and their arc lengths.
    xs: [f64; 4],
    ss: [f64; 4],
    /// The arc length per art unit beyond each end of Art brush artwork, including stroke outlines
    /// and linked opacity masks. Pattern brush tiles use the default from [`AlongMap::past_scale`].
    past: Option<[f64; 2]>,
}

impl AlongMap {
    fn linear(width: f64, s0: f64, s1: f64) -> Self {
        AlongMap { xs: [0.0, 0.0, width, width], ss: [s0, s0, s1, s1], past: None }
    }
    /// The arc length per art unit past each end: [`AlongMap::past`], or 1.
    fn past_scale(&self) -> [f64; 2] {
        self.past.unwrap_or([1.0; 2])
    }
    pub fn at(&self, x: f64) -> f64 {
        let (xs, ss) = (&self.xs, &self.ss);
        if x <= xs[0] {
            return ss[0] + (x - xs[0]) * self.past_scale()[0];
        }
        for i in 0..3 {
            if x <= xs[i + 1] {
                let w = xs[i + 1] - xs[i];
                return if w <= 1e-12 { ss[i + 1] } else { ss[i] + (x - xs[i]) / w * (ss[i + 1] - ss[i]) };
            }
        }
        ss[3] + (x - xs[3]) * self.past_scale()[1]
    }
    fn slope(&self, i: usize) -> f64 {
        let w = self.xs[i + 1] - self.xs[i];
        if w <= 1e-12 { 1.0 } else { (self.ss[i + 1] - self.ss[i]) / w }
    }
    /// Whether `at` is one linear function across the art, so it adds no bend of its own.
    ///
    /// [`AlongMap::linear`] always is: its outer two pieces have no width and the middle one
    /// spans everything. Between Guides is not, once its three pieces really do differ, which is
    /// the whole point of it.
    fn is_linear(&self) -> bool {
        let mut slope: Option<f64> = None;
        for i in 0..3 {
            // A piece with no width constrains nothing: no art x lands inside it.
            if self.xs[i + 1] - self.xs[i] <= 1e-12 {
                continue;
            }
            let s = self.slope(i);
            if slope.is_some_and(|first: f64| (first - s).abs() > 1e-9 * first.abs().max(1.0)) {
                return false;
            }
            slope = Some(s);
        }
        slope.is_some()
    }

    /// The arc lengths the art spans, low to high.
    fn span(&self) -> (f64, f64) {
        (self.ss[0].min(self.ss[3]), self.ss[0].max(self.ss[3]))
    }

    /// Largest along-scale (arc length per art unit) of the pieces.
    fn max_scale(&self) -> f64 {
        (0..3).map(|i| self.slope(i).abs()).fold(1e-6, f64::max)
    }

    /// The art x (offset from the art's left edge) that [`AlongMap::at`] takes to arc length `s`,
    /// when a piece with width spans it.
    fn x_at(&self, s: f64) -> Option<f64> {
        (0..3).find_map(|i| {
            let ((x0, x1), (s0, s1)) = ((self.xs[i], self.xs[i + 1]), (self.ss[i], self.ss[i + 1]));
            let spans = x1 - x0 > 1e-12 && (s1 - s0).abs() > 1e-12 && s0.min(s1) <= s && s <= s0.max(s1);
            spans.then_some(x0 + (s - s0) / (s1 - s0) * (x1 - x0))
        })
    }
}

/// The affine that reproduces `f` over `b` to within `tol`, if one does.
///
/// Bending is only non-linear where the track bends. On a straight run the arc-length map and the
/// normal offset are both linear, so the art is just moved, turned and scaled, and flattening it
/// into chords throws its curves away for nothing (#3926).
///
/// Derived from three corners and then checked against a grid. The check is a second opinion, not
/// the gate: `bend` only calls this once the track and the along map have been read and found
/// straight, because sampling can reject a bend and cannot promise there is none (#3926 review).
fn affine_fit(f: &dyn Fn(Point) -> Point, b: Rect, tol: f64) -> Option<Affine> {
    let (w, h) = (b.width(), b.height());
    if !(w > 1e-9 && h > 1e-9 && tol.is_finite() && tol > 0.0) {
        return None;
    }
    let origin = Point::new(b.x0, b.y0);
    let q0 = f(origin);
    // Images of the unit x and y directions.
    let u = (f(Point::new(b.x1, b.y0)) - q0) / w;
    let v = (f(Point::new(b.x0, b.y1)) - q0) / h;
    if ![q0.x, q0.y, u.x, u.y, v.x, v.y].iter().all(|k| k.is_finite()) {
        return None;
    }
    let a = Affine::translate(q0.to_vec2()) * Affine::new([u.x, u.y, v.x, v.y, 0.0, 0.0]) * Affine::translate(-origin.to_vec2());
    // Five by five including the corners the fit came from, so a map that merely agrees at those
    // three is rejected.
    for i in 0..=4 {
        for j in 0..=4 {
            let p = Point::new(b.x0 + w * i as f64 / 4.0, b.y0 + h * j as f64 / 4.0);
            let (want, got) = (f(p), a * p);
            if !(want.x.is_finite() && want.y.is_finite()) || want.distance(got) > tol {
                return None;
            }
        }
    }
    Some(a)
}

/// [`warp_node`] for a map that is affine: the art is transformed rather than flattened, so its
/// curves survive.
///
/// Everything else matches [`warp_node`] deliberately, so curves are the only difference between
/// the two routes: the same node kinds are kept (images, type and the like only in the art of
/// opacity masks, where they take the transform) and the rest dropped, `live` is cleared on every
/// path, an empty path or a group left with no children is dropped, and strokes are scaled by
/// `width_scale` at every level rather than by the transform's own factor, the art of the opacity
/// masks that move with the art included.
fn affine_node(n: &Node, a: Affine, width_scale: f64) -> Option<Node> {
    let mut out = prepared(n, width_scale, MaskScope::default(), false)?;
    out.transform(a, false);
    Some(out)
}

/// The art of the pattern brush tile `tile` that is bent along a path: its paths, compound paths and the
/// groups of them, with their opacity masks. `None` when nothing in the tile is bent.
pub(crate) fn tile_art(tile: &Node) -> Option<Node> {
    prepared(tile, 1.0, MaskScope::default(), false)
}

/// The part of [`affine_node`] that mirrors [`warp_node`]'s walk, before the single transform.
/// `outer` is the scope around `n`, and `in_mask` tells that `n` is in the art of a mask.
fn prepared(n: &Node, width_scale: f64, outer: MaskScope, in_mask: bool) -> Option<Node> {
    let mut out = n.clone();
    if in_mask && keeps_kind(n) {
        scale_held_strokes(&mut out, width_scale, outer);
        return Some(out);
    }
    let scope = outer.at(n);
    out.appearance.scale_strokes(width_scale);
    match &mut out.kind {
        NodeKind::Path { path, live, .. } => {
            *live = None;
            if path.is_empty() {
                return None;
            }
        }
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } => {
            let kids: Vec<Arc<Node>> = children.iter().filter_map(|c| prepared(c, width_scale, scope, in_mask)).map(Arc::new).collect();
            if kids.is_empty() {
                return None;
            }
            *children = kids;
        }
        _ => return None,
    }
    map_mask(&mut out, scope, |art, scope| prepared(art, width_scale, scope, true));
    Some(out)
}

/// Bend `art` (already oriented, bounds `b`) along `t` using `along` and cross scale `cross`.
fn bend(t: &Track, art: &Node, b: Rect, along: AlongMap, cross: f64) -> Option<Node> {
    let cy = b.center().y;
    let x0 = b.x0;
    let f = move |p: Point| t.map(along.at(p.x - x0), (p.y - cy) * cross);
    let scale = along.max_scale().max(cross.abs()).max(1e-6);
    let flat_tol = tolerance(b.height().max(b.width()) * scale) / scale;
    // A straight run needs no bending: move the art and keep its curves.
    //
    // Straightness is read off the track and the along map, not sampled. A bend anywhere in the
    // span is two segment directions that differ, so this cannot miss one however short the bent
    // part is; the five by five grid below could, since a wiggle narrower than its spacing passes
    // between the samples (#3926 review). The grid now only checks the affine that structure has
    // already said exists, so it can reject and never admit.
    let (s_lo, s_hi) = along.span();
    if along.is_linear()
        && t.is_straight(s_lo, s_hi)
        && let Some(a) = affine_fit(&f, b, flat_tol.max(1e-9))
    {
        return affine_node(art, a, cross.abs());
    }
    warp_node(
        art,
        &|p, _| f(p),
        Warp {
            flat_tol,
            max_du: MAX_SEG / along.max_scale(),
            doc_tol: flat_tol * scale,
            width_scale: cross.abs(),
            breaks: &[],
            corners: &[],
            points: &[],
            room: 0.0,
            source_origin: t.source_origin,
            scope: MaskScope::default(),
            masks: None,
            owners: None,
            taper: None,
        },
    )
}

/// The outlines of strokes by their node, row and [`ProfileOutlines::enlarged`].
type Regions = std::collections::HashMap<(*const Node, usize, i32), Option<Arc<PathData>>>;

/// Outline geometry is independent of tile placement. Keys refer to nodes in the oriented
/// source tree, which stays alive and unchanged for this cache's lifetime.
struct ProfileOutlines {
    regions: std::cell::RefCell<Regions>,
    /// The power of two of the size at which the strokes are outlined ([`outline_size`]).
    enlarged: std::cell::Cell<i32>,
    /// The art has more to outline than [`MAX_OUTLINE_WORK`] or [`MAX_OUTLINES_BENT`] allows, so each
    /// stroke is outlined once, at its own size.
    own_size: bool,
    /// The brush stroke has no uneven width profile, so a stroke of the art that isn't outlined
    /// keeps one width instead of tapering ([`taper_rows`]).
    one_width: bool,
    /// The brush stroke is as wide all along and the art can be placed with one affine map.
    steady: bool,
    /// The least arrowhead weight before applying the minimum, or infinity if there are no heads.
    least_unclamped_head_weight: f64,
}

impl Default for ProfileOutlines {
    fn default() -> Self {
        Self {
            regions: Default::default(),
            enlarged: Default::default(),
            own_size: false,
            one_width: false,
            steady: false,
            least_unclamped_head_weight: f64::INFINITY,
        }
    }
}

impl ProfileOutlines {
    /// The outline of the stroke `st`, row `index` of `node`, whose fill rule is `rule`. `None` when
    /// it is too complex to outline.
    fn region(&self, node: &Node, index: usize, rule: FillRule, st: &StrokeLayer) -> Option<Arc<PathData>> {
        use vectorcraft_doc::stroke_geometry::{try_outline_region, try_outline_region_placed};
        let enlarged = self.enlarged.get();
        let outline = || {
            let path = PathData::from_bezpath(&node.stroke_path()?);
            let placed = Affine::scale(f64::from(enlarged).exp2());
            let region = try_outline_region_placed(&path, rule, st, placed)
                .or_else(|err| if enlarged == 0 { Err(err) } else { try_outline_region(&path, rule, st) });
            region.ok().map(Arc::new)
        };
        self.regions.borrow_mut().entry((std::ptr::from_ref(node), index, enlarged)).or_insert_with(outline).clone()
    }

    /// Call `f` with the outline of each stroke of `node` that is outlined. False when one is too
    /// complex or `f` returns false, which ends the outlining. A stroke whose inner lobes stay is
    /// reported by the drawing and not by this.
    fn each_region(&self, node: &Node, f: &mut dyn FnMut(&PathData) -> bool) -> bool {
        let Some(rule) = outlined_rule(node, self.one_width) else { return true };
        node.appearance.items.iter().enumerate().all(|(index, item)| {
            let AppearanceItem::Stroke(st) = item else { return true };
            if !can_outline(st, self.one_width) {
                return true;
            }
            let region = vectorcraft_doc::stroke_geometry::without_lobe_fallback(|| self.region(node, index, rule, st));
            region.as_deref().is_some_and(&mut *f)
        })
    }
}

/// The power of two of the size at which the strokes of art with bounds `b` are outlined, so that
/// their outlines are as close on the path as those of other strokes: as much as the art is
/// stretched along the path or across it, up to 1024 times, or less for art that would pass
/// [`MAX_COORD`].
fn outline_size(along: AlongMap, cross: f64, b: Rect) -> i32 {
    let extent = [b.x0, b.y0, b.x1, b.y1].into_iter().map(f64::abs).fold(1.0, f64::max);
    let most = (MAX_COORD / extent).clamp(1.0, 1024.0);
    along.max_scale().max(cross.abs()).clamp(1.0, most).log2().ceil() as i32
}

/// The even scale of a run that only moves, turns, mirrors and evenly scales the art.
fn placement_scale(t: &Track, along: AlongMap, cross: f64, width: &WidthVariation<'_>) -> Option<f64> {
    let (s0, s1) = along.span();
    let (length, scale) = (along.xs[3] - along.xs[0], cross.abs() * width.mean(s0));
    (along.is_linear() && (s1 - s0 - scale * length).abs() <= 1e-6 * (s1 - s0) && !width.extends_in((s0, s1)) && t.run_is_straight((s0, s1)))
        .then_some(scale)
}

/// Does stroke row `row` paint: is it visible, with a width, a paint and an opacity above 0?
fn row_paints(row: &StrokeLayer) -> bool {
    row.visible && row.opacity > 0.0 && row.width > 0.0 && !row.paint.is_none()
}

/// Can stroke row `row` be drawn as a fill of its outline: one that paints ([`row_paints`]) what a
/// fill draws alike, without a brush or effects?
fn can_outline(row: &StrokeLayer, one_width: bool) -> bool {
    row_paints(row) && row.width.is_finite() && row.brush.is_none() && !needs_stroke_line(row, one_width) && row.effects.is_empty()
}

/// Would child paths for the fills and strokes of `node`, or of what it holds, change its effects or
/// knockout, or the paths that a group's own fills and strokes paint?
fn keeps_rows(node: &Node) -> bool {
    let paints_members = matches!(node.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && node.appearance.paints_members();
    !node.appearance.effects.is_empty() || node.knockout != vectorcraft_doc::Knockout::Neutral || node.knockout_shape || paints_members
}

/// Does the node hide its art?
fn hides_art(node: &Node) -> bool {
    !node.visible || node.opacity <= 0.0
}

/// The fill rule of `node` when its painted strokes are drawn as outlines ([`outline_profile_art`]):
/// it is a non-guide path that doesn't clip or a compound path, and [`can_outline`] holds for every
/// stroke that paints ([`row_paints`]). An advanced row stays on its original object to preserve paint
/// coordinates and compositing.
fn outlined_rule(node: &Node, one_width: bool) -> Option<FillRule> {
    if hides_art(node) {
        return None;
    }
    let rule = match &node.kind {
        NodeKind::Path { rule, clipping: false, guide: false, .. } | NodeKind::Compound { rule, .. } => *rule,
        _ => return None,
    };
    let rows = &node.appearance;
    let mut strokes = rows.painted_strokes().filter(|row| row_paints(row));
    let outlined = !keeps_rows(node)
        && strokes.next().is_some_and(|row| can_outline(row, one_width))
        && strokes.all(|row| can_outline(row, one_width))
        && rows.items.iter().all(|item| matches!(item, AppearanceItem::Stroke(st) if !row_paints(st)) || item.effects().is_empty());
    outlined.then_some(rule)
}

/// The most pieces ([`outline_work`]) of the strokes of an Art brush's art that are outlined without
/// an uneven width profile; the strokes of art with more stay strokes at the widths the stroke gives
/// them, and an uneven width profile outlines them at their own size ([`ProfileOutlines::own_size`]).
const MAX_OUTLINE_WORK: usize = 10_000;
/// The most of them over all runs of one brushed stroke, each of which bends them again.
const MAX_OUTLINES_BENT: usize = 200_000;
/// How many points outlining one of them counts for in [`art_count`].
const OUTLINED_POINTS: usize = 64;

/// The least arrowhead weight before applying the minimum in the art and its moving masks.
fn least_unclamped_head_weight(node: &Node, one_width: bool, outer: MaskScope) -> f64 {
    if hides_art(node) || keeps_rows(node) {
        return f64::INFINITY;
    }
    let scope = outer.at(node);
    let masked = node
        .extras()
        .mask
        .as_deref()
        .filter(|m| scope.moves(m))
        .map_or(f64::INFINITY, |m| least_unclamped_head_weight(&m.art, one_width, scope.mask_art()));
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &node.kind {
        return children
            .iter()
            .filter(|c| !(*clip && c.is_clipping_path()))
            .map(|c| least_unclamped_head_weight(c, one_width, scope))
            .fold(masked, f64::min);
    }
    if outlined_rule(node, one_width).is_none() {
        return masked;
    }
    node.appearance
        .painted_strokes()
        .filter(|st| row_paints(st))
        .flat_map(|st| {
            [(st.start_arrow.as_ref(), st.arrow_scale.0), (st.end_arrow.as_ref(), st.arrow_scale.1)]
                .into_iter()
                .filter_map(move |(head, pct)| head.map(|_| st.width * pct / 100.0))
        })
        .fold(masked, f64::min)
}

/// How many pieces the outlines of the strokes in `node` have, worked out without outlining them:
/// the subpaths, path segments, dashes, width profile points and custom arrowhead anchors. 0 when none is outlined.
fn outline_work(node: &Node, one_width: bool, outer: MaskScope) -> usize {
    if hides_art(node) || keeps_rows(node) {
        return 0;
    }
    let scope = outer.at(node);
    let masked = node.extras().mask.as_deref().filter(|m| scope.moves(m)).map_or(0, |m| outline_work(&m.art, one_width, scope.mask_art()));
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &node.kind {
        let bent = children.iter().filter(|c| !(*clip && c.is_clipping_path()));
        return bent.fold(masked, |sum, c| sum.saturating_add(outline_work(c, one_width, scope)));
    }
    if outlined_rule(node, one_width).is_none() {
        return masked;
    }
    let (mut segments, mut length, mut subpaths) = (0usize, 0.0, 0usize);
    each_subpath(node, &mut |sp| {
        subpaths = subpaths.saturating_add(1);
        segments = segments.saturating_add(sp.segment_count());
        for i in 0..sp.segment_count() {
            let c = sp.segment(i);
            length += c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3);
        }
    });
    let pieces = segments.saturating_add(subpaths);
    node.appearance.painted_strokes().filter(|st| row_paints(st)).fold(masked, |sum, st| {
        let dashes = st.dash.as_ref().filter(|d| d.is_drawn()).map_or(0.0, |d| {
            let period: f64 = d.pattern.iter().sum();
            // Dashes fitted to corners take at least one round of the pattern between two of them.
            let runs = if d.align_corners { pieces } else { subpaths };
            (length / period + runs as f64) * d.pattern.len() as f64
        });
        let dashes = dashes.ceil() as usize;
        // Each dash, or each subpath of an undashed stroke, scans the width profile.
        let profile = st.profile.as_ref().map_or(0, |p| dashes.max(subpaths).max(1).saturating_mul(p.points.len().saturating_add(TAPER_STEPS)));
        let work = sum.saturating_add(pieces).saturating_add(dashes).saturating_add(profile).saturating_add(1);
        [&st.start_arrow, &st.end_arrow].into_iter().flatten().fold(work, |work, head| match head {
            Arrowhead::Custom(head) => work.saturating_add(path_anchors(&head.path)),
            _ => work,
        })
    })
}

/// Call `f` with each subpath that the strokes of path or compound path `node` run along.
fn each_subpath(node: &Node, f: &mut dyn FnMut(&SubPath)) {
    match &node.kind {
        NodeKind::Path { path, .. } => path.subpaths.iter().for_each(f),
        NodeKind::Compound { children, .. } => children.iter().filter_map(|c| c.path_data()).flat_map(|p| &p.subpaths).for_each(f),
        _ => {}
    }
}

/// Does every stroke in Art brush art `art` that may draw bend along the path as an outline?
/// A brush, an effect, or a gradient that needs the stroke's line
/// at an even width keeps its stroke. So do clipping paths, groups, objects with effects or knockout,
/// and objects in groups with their own fills, strokes, effects or knockout. The art takes up to
/// 10,000 pieces to outline, including subpaths, segments, dashes, width profile points and custom arrowhead anchors.
pub fn strokes_bend(art: &Node) -> bool {
    fn bend(node: &Node) -> bool {
        if hides_art(node) {
            return true;
        }
        let draws = stroke_may_draw(node);
        match &node.kind {
            NodeKind::Group { children, clip } if !keeps_rows(node) => {
                !draws && children.iter().all(|c| if *clip && c.is_clipping_path() { !any_stroke_draws(c) } else { bend(c) })
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => !draws || outlined_rule(node, true).is_some(),
            _ => !any_stroke_draws(node),
        }
    }
    bend(art) && outline_work(art, true, MaskScope::default()) <= MAX_OUTLINE_WORK
}

/// Does `node` have a stroke that may draw? Guides draw no strokes.
fn stroke_may_draw(node: &Node) -> bool {
    !node.is_guide()
        && node.appearance.items.iter().any(|item| {
            matches!(item, AppearanceItem::Stroke(st)
                if row_paints(st) && (crate::marks_a_point(st) || !crate::points_alone(node)))
        })
}

/// Does any object in `node` have a stroke that may draw ([`stroke_may_draw`])?
fn any_stroke_draws(node: &Node) -> bool {
    !hides_art(node)
        && (stroke_may_draw(node)
            || (!matches!(node.kind, NodeKind::Compound { .. }) && node.children().into_iter().flatten().any(|c| any_stroke_draws(c))))
}

/// Visits the art's nodes and marks hidden art and compound path members, which contribute geometry without paint.
fn walk_art_nodes(node: &Node, geometry_only: bool, visit: &mut impl FnMut(&Node, bool)) {
    let geometry_only = geometry_only || hides_art(node);
    visit(node, geometry_only);
    let geometry_only = geometry_only || matches!(node.kind, NodeKind::Compound { .. });
    for child in node.children().into_iter().flatten() {
        walk_art_nodes(child, geometry_only, visit);
    }
}

/// Width factors at both sides of the path, with arc-length positions to sample explicitly.
#[derive(Clone, Copy)]
struct WidthVariation<'a> {
    sides: &'a dyn Fn(f64) -> (f64, f64),
    outlines: Option<&'a ProfileOutlines>,
    marks: &'a [f64],
    seam_marks: [Option<f64>; 4],
    /// The corners of the path (vertices of the track and their arc lengths) where the art's
    /// outlines run on to a point.
    corners: &'a [(usize, f64)],
    /// [`Warp::room`].
    room: f64,
    profile: bool,
    constant: bool,
    extensions: [Option<(f64, Point, Vec2)>; 2],
}

impl WidthVariation<'_> {
    fn mean(&self, s: f64) -> f64 {
        let (left, right) = (self.sides)(s);
        (left + right) / 2.0
    }

    /// Does an extension take over strictly between the arc lengths of `span`?
    fn extends_in(&self, span: (f64, f64)) -> bool {
        self.extensions.iter().flatten().any(|&(at, ..)| at > span.0 + 1e-9 && at < span.1 - 1e-9)
    }
}

/// Sample authored knots explicitly, including both limits of steps and the closed profile seam, on
/// a subpath `l` long.
pub(crate) fn profile_marks(stroke: &StrokeLayer, (l, closed): (f64, bool), profile: &WidthProfile) -> Vec<f64> {
    let mut marks = Vec::new();
    let mut add = |p: f64| {
        let s = p * l;
        marks.push(s);
        if closed {
            marks.extend([s - l, s + l]);
        }
    };
    let mut points = profile.points.iter().peekable();
    while let Some(&(p, _, _)) = points.next() {
        let at = stroke.path_t(p, closed);
        if points.peek().is_some_and(|next| (next.0 - p).abs() <= 1e-7) {
            add(at - 1e-6);
            add(at + 1e-6);
        } else {
            add(at);
        }
    }
    if closed {
        let seam = stroke.profile_start_norm();
        add(seam - 1e-6);
        add(seam + 1e-6);
    }
    marks.sort_by(f64::total_cmp);
    marks.dedup();
    marks
}

/// The width profile the stroke's brush takes its size from.
pub(crate) fn active_profile(stroke: &StrokeLayer) -> Option<&WidthProfile> {
    stroke.profile.as_ref().filter(|_| stroke.brush_uses_width_profile)
}

/// The width factors of `profile` at the share `fraction` of a subpath's length.
pub(crate) fn profile_sides(stroke: &StrokeLayer, closed: bool, profile: &WidthProfile, fraction: f64) -> (f64, f64) {
    let at = if closed { fraction.rem_euclid(1.0) } else { fraction.clamp(0.0, 1.0) };
    if closed && (at - stroke.profile_start_norm()).abs() <= 1e-12 {
        let (before, after) = profile.seam_limits();
        if fraction > 0.0 && at <= 1e-12 { before } else { after }
    } else {
        profile.at(stroke.profile_t(at, closed))
    }
}

/// Whether the profile has different widths on the two sides of this track position.
fn profile_has_step(stroke: &StrokeLayer, closed: bool, profile: &WidthProfile, fraction: f64) -> bool {
    let at = if closed { fraction.rem_euclid(1.0) } else { fraction.clamp(0.0, 1.0) };
    let seam = at - stroke.profile_start_norm();
    let (before, after) =
        if closed && (seam - seam.round()).abs() <= 1e-12 { profile.seam_limits() } else { profile.drawn_around(stroke.profile_t(at, closed)) };
    before != after
}

/// How far the profile of a stroke that tapers may be from the width it follows, as a share of its
/// widest.
const TAPER_TOL: f64 = 0.01;
/// How far inside its ends a piece of the art reads the width there, as a share of the track's
/// length. A width that steps right at an end is then the one on the piece's own side.
const TAPER_INSET: f64 = 1e-6;
/// Even steps along a stroke with a width profile of its own at which that profile is read.
const TAPER_STEPS: usize = 32;
/// Rounds of points added to the profile of a stroke that tapers.
const TAPER_ROUNDS: u32 = 16;

/// The subpath of `n` that its strokes can follow the brush stroke's width along. A path with several
/// has none, since each of them reads a stroke's width profile from its own start.
fn taper_path(n: &Node) -> Option<&SubPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => match path.subpaths.as_slice() {
            [one] => Some(one),
            _ => None,
        },
        _ => None,
    }
}

/// Can `row`, a stroke that is not outlined, taper along [`taper_path`]? One with a brush takes its
/// size from that brush, and one with an effect that redraws its path would taper round the new one.
/// Neither does one whose line ends where its arrowheads put it by its width: with
/// [`ArrowAlign::Tip`], or with a cap that reaches past its end.
fn tapers(row: &StrokeLayer) -> bool {
    let plain_ends = (row.start_arrow.is_none() && row.end_arrow.is_none()) || (row.arrow_align == ArrowAlign::Extend && row.cap == LineCap::Butt);
    row.visible && row.width.is_finite() && row.width > 0.0 && !row.paint.is_none() && row.brush.is_none() && plain_ends && !redraws(&row.effects)
}

/// Does a visible effect of `effects` replace the path it is on with another, as Offset Path and the
/// Pathfinder effects do? Distortions and warps move the path's own points. What a plug-in draws is
/// not known here.
fn redraws(effects: &[Effect]) -> bool {
    let has = |id: &str, prefixes: &[&str]| prefixes.iter().any(|p| id.starts_with(p));
    effects
        .iter()
        .filter(|e| e.visible)
        .any(|e| has(&e.id, &["pathfinder.", "plugin."]) || (reshapes_only(&e.id) && !has(&e.id, &["distort.", "warp."])))
}

/// Scale by `k` the strokes in `out`, but with `taper` not those that [`tapers`] holds for.
fn scale_rows(out: &mut Appearance, k: f64, taper: bool) {
    for item in &mut out.items {
        if let AppearanceItem::Stroke(st) = item
            && !(taper && tapers(st))
        {
            st.width *= k;
            if let Some(dash) = &mut st.dash {
                dash.scale(k);
            }
        }
    }
}

/// Give the strokes in `out`, the appearance of `n`, that taper a width profile that follows `taper`
/// where `f` puts their path, times the profile they have. The arrowheads follow the width at their
/// ends.
fn taper_rows(n: &Node, out: &mut Appearance, f: Bend<'_>, taper: &dyn Fn(Point) -> f64, warp: Warp<'_>) {
    let Some(path) = taper_path(n) else { return };
    let mut rows: Vec<&mut StrokeLayer> = out
        .items
        .iter_mut()
        .filter_map(|item| match item {
            AppearanceItem::Stroke(st) if tapers(st) => Some(st),
            _ => None,
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    let Some(line) = TaperLine::new(path, f, taper, warp) else { return };
    for st in &mut rows {
        line.widen(st, taper);
    }
}

/// One subpath of the art as a stroke that tapers reads it: points along it, closed back to the
/// start, each with its share of the subpath's length where the bend puts it and the width factor
/// there.
struct TaperLine {
    points: Vec<TaperPoint>,
    closed: bool,
}

#[derive(Clone, Copy)]
struct TaperPoint {
    p: Point,
    placed: f64,
    factor: f64,
}

impl TaperLine {
    /// `None` where [`warp_path`] would leave the subpath out.
    fn new(sp: &SubPath, f: Bend<'_>, taper: &dyn Fn(Point) -> f64, warp: Warp<'_>) -> Option<Self> {
        // As drawn: with the points it runs to at the path's corners.
        let mut chords = mapped_chords(&densified(sp, warp)?, f, sp.closed, warp);
        if sp.closed {
            chords.push(*chords.first()?);
        }
        let mut points: Vec<TaperPoint> = vec![];
        let mut last: Option<Point> = None;
        let mut placed = 0.0;
        for (p, q) in chords {
            let factor = taper(p);
            if !factor.is_finite() {
                continue;
            }
            placed += last.map_or(0.0, |before| q.distance(before));
            last = Some(q);
            points.push(TaperPoint { p, placed, factor: factor.max(0.0) });
        }
        if points.len() < 2 {
            return None;
        }
        // A subpath of no length is a dot, drawn at the width where it starts.
        for point in &mut points {
            point.placed = if placed > 1e-12 { point.placed / placed } else { 0.0 };
        }
        Some(Self { points, closed: sp.closed })
    }

    /// The point at the share `placed` of the subpath's length where the bend puts it.
    fn at(&self, placed: f64, taper: &dyn Fn(Point) -> f64) -> Option<TaperPoint> {
        let i = self.points.partition_point(|q| q.placed < placed);
        let (a, b) = (self.points.get(i.checked_sub(1)?)?, self.points.get(i)?);
        let p = a.p.lerp(b.p, (placed - a.placed) / (b.placed - a.placed));
        let factor = taper(p).max(0.0);
        factor.is_finite().then_some(TaperPoint { p, placed, factor })
    }

    /// Make `st` as wide as `taper` along this subpath. A width profile that `st` has is read along
    /// the bent path, as it is on a stroke that does not taper.
    fn widen(&self, st: &mut StrokeLayer, taper: &dyn Fn(Point) -> f64) {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else { return };
        let widest = self.points.iter().map(|q| q.factor).fold(0.0, f64::max);
        let mut points = self.points.clone();
        if let Some(own) = &st.profile {
            let even = (1..TAPER_STEPS).map(|i| i as f64 / TAPER_STEPS as f64);
            let marks = profile_marks(st, (1.0, self.closed), own).into_iter().chain(even).filter(|u| *u > 0.0 && *u < 1.0);
            points.extend(marks.filter_map(|u| self.at(u, taper)));
            points.sort_by(|a, b| a.placed.total_cmp(&b.placed));
        }
        // Each point with the factors of the stroke's own profile there.
        let points: Vec<(TaperPoint, (f64, f64))> =
            points.into_iter().map(|q| (q, st.profile.as_ref().map_or((1.0, 1.0), |own| profile_sides(st, self.closed, own, q.placed)))).collect();
        // The dashes scale by the mean width over the area painted, so stretches that paint little or
        // nothing hardly count. Between two points the taper and the own width run straight.
        let (mut area, mut square) = (0.0, 0.0);
        for w in points.windows(2) {
            let [(q0, own0), (q1, own1)] = w else { continue };
            let (run, a, b) = (q1.placed - q0.placed, q0.factor, q1.factor);
            let (u, v) = ((own0.0 + own0.1).max(0.0) / 2.0, (own1.0 + own1.1).max(0.0) / 2.0);
            area += run * (a * (2.0 * u + v) + b * (u + 2.0 * v)) / 6.0;
            square += run * (u * (3.0 * a * a + 2.0 * a * b + b * b) + v * (a * a + 2.0 * a * b + 3.0 * b * b)) / 12.0;
        }
        if let Some(dash) = &mut st.dash {
            dash.scale(if area > 0.0 { square / area } else { widest });
        }
        // The profile is a share of the widest width, as what paints the stroke takes its box from
        // the stroke's own width.
        st.width *= widest;
        if self.points.iter().all(|q| (q.factor - first.factor).abs() <= 1e-9 * widest) {
            return;
        }
        let samples: Vec<(f64, f64, f64)> =
            points.iter().map(|(q, (left, right))| (q.placed, left * q.factor / widest, right * q.factor / widest)).collect();
        st.profile = Some(profile_through(&samples));
        st.profile_start = 0.0;
        st.arrow_scale = (st.arrow_scale.0 * first.factor / widest, st.arrow_scale.1 * last.factor / widest);
    }
}

/// A width profile through `samples` (position, left, right, in order), with as few of them as keep
/// its curve within [`TAPER_TOL`] of the others, at most [`MAX_WIDTH_BREAKS`].
fn profile_through(samples: &[(f64, f64, f64)]) -> WidthProfile {
    let tol = TAPER_TOL * samples.iter().map(|&(_, left, right)| left.max(right)).fold(0.0, f64::max);
    let mut keep = vec![0, samples.len().saturating_sub(1)];
    keep.dedup();
    let through = |keep: &[usize]| WidthProfile { points: keep.iter().filter_map(|&i| samples.get(i)).copied().collect() };
    for _ in 0..TAPER_ROUNDS {
        let profile = through(&keep);
        let off = |i: usize| {
            samples.get(i).map_or(0.0, |&(t, left, right)| {
                let (l, r) = profile.at(t);
                (left - l).abs().max((right - r).abs())
            })
        };
        // The sample farthest from the curve in each span between the kept ones.
        let farthest = |w: &[usize]| (w[0] + 1..w[1]).map(|i| (off(i), i)).max_by(|a, b| a.0.total_cmp(&b.0));
        let mut add: Vec<(f64, usize)> = keep.windows(2).filter_map(farthest).filter(|&(d, _)| d > tol).collect();
        add.sort_by(|a, b| b.0.total_cmp(&a.0));
        add.truncate(MAX_WIDTH_BREAKS.saturating_sub(keep.len()));
        if add.is_empty() {
            break;
        }
        keep.extend(add.into_iter().map(|(_, i)| i));
        keep.sort_unstable();
    }
    through(&keep)
}

/// The cross-track extent used by explicit profiles. Flat artwork takes its span from
/// the widest visible stroke, including artwork inside groups.
fn profile_height(art: &Node, bounds: Rect, profile: bool) -> f64 {
    let height = bounds.height();
    if !profile || height > 1e-9 {
        return height;
    }
    height.max(max_stroke_extent(art, |stroke| stroke.width))
}

/// The greatest extent of visible strokes in the art, measured by `extent`.
fn max_stroke_extent(node: &Node, extent: fn(&StrokeLayer) -> f64) -> f64 {
    if hides_art(node) {
        return 0.0;
    }
    let own = node.appearance.painted_strokes().filter(|stroke| stroke.width.is_finite() && stroke.opacity > 0.0).map(extent).fold(0.0, f64::max);
    match &node.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            children.iter().map(|child| max_stroke_extent(child, extent)).fold(own, f64::max)
        }
        _ => own,
    }
}

/// Does `row` paint a gradient that a fill of its outline would draw differently: one along or
/// across its line, a freeform or contour gradient, or an unplaced gradient on a dashed stroke or
/// on art without an uneven brush width profile?
fn needs_stroke_line(row: &StrokeLayer, one_width: bool) -> bool {
    use vectorcraft_color::{GradientKind, Paint};
    let Paint::Gradient(g) = &row.paint else { return false };
    let dashed = row.dash.as_ref().is_some_and(|d| d.is_drawn());
    row.path_gradient().is_some()
        || matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour)
        || ((one_width || dashed) && !g.is_placed())
}

/// Prepare supported source stroke rows before warping. Keep the source node's compositing
/// properties on the wrapper; the children paint in the original appearance order. Other strokes,
/// those of clipping paths among them, which keep their shape, taper as [`taper_rows`] has it, and
/// those that can't, or all of them with [`ProfileOutlines::one_width`], scale by `fallback` at the box
/// of their object. The bounds of `node` and of what
/// it holds, where they have masks that move, are added to `owners`: the outlines change them.
/// `outer` and `masked` are the scope and the masked object's bounds, as in [`widen_strokes`].
fn outline_profile_art(
    node: &Node,
    fallback: &dyn Fn(Rect) -> f64,
    cache: &ProfileOutlines,
    owners: &mut MaskOwners,
    outer: MaskScope,
    masked: Option<Rect>,
) -> Node {
    if hides_art(node) || keeps_rows(node) {
        return widen_strokes(node, fallback, outer, masked, !cache.one_width);
    }
    let scope = outer.at(node);
    let factor = || placed_box(node).or(masked).map_or(1.0, fallback);
    let mut out = node.clone();
    let outline_mask = |out: &mut Node, owners: &mut MaskOwners| {
        if !out.extras().mask.as_deref().is_some_and(|m| scope.moves(m)) {
            return;
        }
        let bounds = node.geometric_bounds().unwrap_or_default();
        map_mask(out, scope, |art, scope| Some(outline_profile_art(art, fallback, cache, owners, scope, Some(bounds))));
        if let Some(m) = out.extras().mask.as_deref().filter(|m| scope.moves(m)) {
            owners.insert(Arc::as_ptr(&m.art), bounds);
        }
    };
    if let NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } = &mut out.kind {
        let clipped = *clip;
        for child in children.iter_mut() {
            *child = Arc::new(if clipped && child.is_clipping_path() {
                widen_strokes(child, fallback, scope, masked, !cache.one_width)
            } else {
                outline_profile_art(child, fallback, cache, owners, scope, masked)
            });
        }
        out.appearance.scale_strokes(factor());
        outline_mask(&mut out, owners);
        return out;
    }

    let Some((rule, path)) =
        outlined_rule(node, cache.one_width).and_then(|rule| node.stroke_path().map(|path| (rule, PathData::from_bezpath(&path))))
    else {
        // Widen the object while the mask follows its own outline rules.
        let mask = out.extras_if_any().and_then(|e| e.mask.take());
        out = widen_strokes(&out, fallback, outer, masked, !cache.one_width);
        if let Some(mask) = mask {
            out.extras_mut().mask = Some(mask);
        }
        outline_mask(&mut out, owners);
        return out;
    };
    let mut children = Vec::new();
    for (index, item) in out.appearance.items.iter().enumerate() {
        let outlined = if let AppearanceItem::Stroke(st) = item
            && can_outline(st, cache.one_width)
        {
            cache.region(node, index, rule, st)
        } else {
            None
        };
        let child = if let Some(region) = outlined {
            if region.is_empty() {
                continue;
            }
            let AppearanceItem::Stroke(st) = item else { continue };
            let fill = FillLayer {
                paint: st.paint.stroke_as_fill(),
                plate_source: st.plate_source.clone(),
                source_inks: st.source_inks.clone(),
                mesh_inks: None,
                mesh_source: None,
                opacity: st.opacity,
                blend: st.blend,
                visible: st.visible,
                effects: vec![],
                overprint: st.overprint,
                darkened: st.darkened,
                open: Default::default(),
                part: None,
                measure_for_marks: st.measure_for_marks,
            };
            Node::path(NodeId(0), Arc::unwrap_or_clone(region), Appearance { items: vec![AppearanceItem::Fill(fill)], ..Appearance::default() })
        } else if item.paint().is_none() {
            continue;
        } else {
            let appearance = Appearance { items: vec![item.clone()], ..Appearance::default() };
            let mut n = Node::path(NodeId(0), path.clone(), appearance);
            if let NodeKind::Path { rule: r, .. } = &mut n.kind {
                *r = rule;
            }
            let taper = !cache.one_width && taper_path(&n).is_some();
            scale_rows(&mut n.appearance, factor(), taper);
            n
        };
        children.push(Arc::new(child));
    }
    out.appearance.items.clear();
    out.appearance.contents_index = None;
    out.kind = NodeKind::Group { children, clip: false };
    out.knockout = vectorcraft_doc::Knockout::Off;
    outline_mask(&mut out, owners);
    out
}

/// What outlines the strokes of the art on a run. `None` where they stay strokes: the brush stroke
/// has no [`WidthVariation::outlines`], or is steady and even affine placement preserves arrowhead scaling.
fn outlined_run<'a>(t: &Track, along: AlongMap, cross: f64, width: &WidthVariation<'a>) -> Option<&'a ProfileOutlines> {
    let outlines = width.outlines?;
    if outlines.steady
        && let Some(scale) = placement_scale(t, along, cross, width)
    {
        let w = outlines.least_unclamped_head_weight;
        let changes = (scale - 1.0).abs() > 1e-6 && w.min(w * scale) < StrokeLayer::LEAST_ARROW_WEIGHT;
        return changes.then_some(outlines);
    }
    Some(outlines)
}

/// `art` with bounds `b` for one linear `along` to stretch, with its strokes outlined where there is a
/// `cache`: what the outlines and linked opacity masks draw past the art's ends is scaled there so
/// that it is stretched by [`AlongMap::past`]. `None` where the art is placed as it is.
fn placed_art(art: &Node, cache: Option<&ProfileOutlines>, b: Rect, along: AlongMap, cross: f64) -> Option<Node> {
    fn end_affine(center: Point, mapped: Point, scale: f64) -> Affine {
        Affine::translate(mapped.to_vec2()) * Affine::scale_non_uniform(scale, 1.0) * Affine::translate(-center.to_vec2())
    }

    /// Does the row paint a gradient, or come from one that its plates were made of?
    fn has_gradient(item: &AppearanceItem) -> bool {
        use vectorcraft_color::Paint;

        let source = match item {
            AppearanceItem::Fill(fill) => fill.plate_source.as_deref(),
            AppearanceItem::Stroke(stroke) => stroke.plate_source.as_deref(),
        };
        matches!(item.paint(), Paint::Gradient(_)) || matches!(source, Some(Paint::Gradient(_)))
    }

    fn reshape_path(path: &mut PathData, b: Rect, ends: &dyn Fn(Point) -> Point, flat_tol: f64) {
        let mut subs = vec![];
        for mut sp in std::mem::take(&mut path.subpaths) {
            let Some(r) = sp.anchors.control_bounds() else { continue };
            if r.x0 >= b.x0 - 1e-9 && r.x1 <= b.x1 + 1e-9 {
                subs.push(sp);
                continue;
            }
            if sp.anchors.len() > 1 && r.x1 > b.x0 && r.x0 < b.x1 {
                let one = PathData::new(vec![sp.clone()]);
                // The end map is affine between these breaks, so chords only need cuts at the ends.
                let breaks = [b.x0, b.x1];
                let warp = Warp {
                    flat_tol,
                    max_du: f64::INFINITY,
                    doc_tol: flat_tol,
                    width_scale: 1.0,
                    breaks: &breaks,
                    corners: &[],
                    points: &[],
                    room: 0.0,
                    source_origin: Vec2::ZERO,
                    scope: MaskScope::default(),
                    masks: None,
                    owners: None,
                    taper: None,
                };
                let bent = warp_path(&one, &|p, _| ends(p), warp);
                if !bent.is_empty() {
                    subs.extend(bent.subpaths);
                    continue;
                }
            }
            // Map points directly on either end, for single anchors, and when sampling collapses a contour.
            for a in &mut sp.anchors {
                (a.p, a.h_in, a.h_out) = (ends(a.p), ends(a.h_in), ends(a.h_out));
            }
            subs.push(sp);
        }
        *path = PathData::new(subs);
    }

    // `outlined` means an outline cache was applied to the art. `in_mask` means `n` is in linked mask art.
    fn reshape(
        n: &mut Node,
        b: Rect,
        ends: &dyn Fn(Point) -> Point,
        past: [f64; 2],
        flat_tol: f64,
        outer: MaskScope,
        (outlined, in_mask): (bool, bool),
    ) {
        let reaches_past = |r: &Rect| r.x0 < b.x0 - 1e-9 || r.x1 > b.x1 + 1e-9;
        if keeps_kind(n) {
            // As in [`warp_node`], an object that can't bend moves and scales as its center does.
            if in_mask && let Some(r) = placed_box(n).filter(reaches_past) {
                let c = r.center();
                let d = Vec2::new((r.width() / 16.0).max(1e-6), 0.0);
                let scale = (ends(c + d).x - ends(c - d).x) / (2.0 * d.x);
                outer.transform(n, end_affine(c, ends(c), scale), false);
            }
            return;
        }
        let scope = outer.at(n);
        // Move the object's own gradients using its bounds before reshaping its children.
        if in_mask
            && n.appearance.items.iter().any(has_gradient)
            && let Some(r) = n.geometric_bounds().filter(reaches_past)
        {
            let scale = if r.x1 <= b.x0 {
                Some(past[0])
            } else if r.x0 >= b.x1 {
                Some(past[1])
            } else {
                None
            };
            if let Some(scale) = scale {
                let c = r.center();
                n.appearance.transform_gradients(end_affine(c, ends(c), scale));
            }
        }
        // Stretch linked mask geometry and, after outlining, paths without painted strokes.
        let moves = in_mask || (outlined && n.appearance.painted_strokes().next().is_none());
        if moves && let NodeKind::Path { path, .. } = &mut n.kind {
            reshape_path(path, b, ends, flat_tol);
        }
        for c in n.children_mut().into_iter().flatten() {
            reshape(Arc::make_mut(c), b, ends, past, flat_tol, scope, (outlined, in_mask));
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| scope.moves(m)) {
            reshape(Arc::make_mut(&mut m.art), b, ends, past, flat_tol, scope.mask_art(), (outlined, true));
        }
    }
    let stretch = (along.ss[3] - along.ss[0]) / (along.xs[3] - along.xs[0]);
    let past = along.past.map(|past| past.map(|scale| scale / stretch));
    let past = past.filter(|past| stretch > 0.0 && past.iter().all(|k| k.is_finite()) && past.iter().any(|k| (k - 1.0).abs() > 1e-9));
    let mut out = match cache {
        Some(cache) => outline_profile_art(art, &|_| 1.0, cache, &mut MaskOwners::default(), MaskScope::default(), None),
        None => {
            let mut masked = false;
            art.walk(&mut |n| masked |= n.extras().mask.is_some());
            if past.is_none() || !masked {
                return None;
            }
            art.clone()
        }
    };
    if let Some(past) = past {
        let ends = |p: Point| {
            let x = p.x + (p.x - b.x0).min(0.0) * (past[0] - 1.0) + (p.x - b.x1).max(0.0) * (past[1] - 1.0);
            Point::new(x, p.y)
        };
        let (_, flat_tol) = art_flattening(b, along, cross);
        reshape(&mut out, b, &ends, past, flat_tol, MaskScope::default(), (cache.is_some(), false));
    }
    Some(out)
}

/// Does the art use only solid or empty paints and have no opacity masks?
fn solid_alone(art: &Node) -> bool {
    use vectorcraft_color::Paint;

    let mut solid = true;
    art.walk(&mut |n| {
        solid = solid && n.extras().mask.is_none() && n.appearance.items.iter().all(|item| matches!(item.paint(), Paint::Solid { .. } | Paint::None));
    });
    solid
}

/// Bend brush art with separate width factors for each side of the path, its outlines, those of its
/// strokes included, run on to a point at the corners in `width`. On a straight run with
/// linear spacing, an even width profile allows affine placement. Without a width profile, affine
/// placement requires steady outlines and art with only solid or empty paints and no opacity masks.
fn bend_widened(t: &Track, art: &Node, b: Rect, along: AlongMap, cross: f64, width: &WidthVariation<'_>) -> Option<Node> {
    let cy = b.center().y;
    let x0 = b.x0;
    let height = profile_height(art, b, width.profile);
    let reach = height / 2.0 * cross;
    // Cut into parts at the track's `vertices`.
    let map = |p: Point, part: usize, vertices: &[usize]| {
        let s = along.at(p.x - x0);
        let (left, right) = (width.sides)(s);
        let offset = (p.y - cy) * cross * ((left + right) / 2.0) + reach * ((right - left) / 2.0);
        for (before, edge) in [(true, width.extensions[0]), (false, width.extensions[1])] {
            if let Some((at, point, tangent)) = edge
                && (if before { s <= at } else { s >= at })
            {
                return point + tangent * (s - at) + crate::track::normal(tangent) * offset;
            }
        }
        let lo = part.checked_sub(1).and_then(|i| vertices.get(i)).copied().unwrap_or(0);
        let hi = vertices.get(part).copied().unwrap_or(t.segments());
        t.map_between(s, offset, (lo, hi))
    };
    let span = along.span();
    let extends_at_ends = width.extensions.map(|edge| edge.map(|(at, ..)| at)) == [Some(span.0), Some(span.1)];
    let outlines = outlined_run(t, along, cross, width);
    let steady = width.outlines.is_some_and(|o| o.steady);
    // Sample the cross-track direction even when the source path is flat.
    let fit_bounds = if steady && b.height() <= 1e-9 { Rect::new(b.x0, b.y0, b.x1, b.y0 + 1.0) } else { b };
    if (width.constant || steady)
        && along.is_linear()
        && !width.extends_in(span)
        && (if extends_at_ends { t.run_is_straight(span) } else { t.is_straight(span.0, span.1) })
        && let Some(transform) = affine_fit(&|p| map(p, 0, &[]), fit_bounds, 1e-6)
    {
        let placed = placed_art(art, outlines, b, along, cross);
        return affine_node(placed.as_ref().unwrap_or(art), transform, cross.abs() * width.mean(span.0));
    }
    let factor = |r: Rect| width.mean(along.at(r.center().x - x0));
    let scope = MaskScope::default();
    let mut owners = MaskOwners::default();
    let source = art;
    let art = match outlines {
        Some(cache) => outline_profile_art(source, &factor, cache, &mut owners, scope, None),
        None => widen_strokes(source, &factor, scope, None, false),
    };
    let inset = (TAPER_INSET * t.len()).min((span.1 - span.0) / 2.0);
    let taper = |p: Point| {
        let s = along.at(p.x - x0);
        width.mean(if (s - span.0).abs() < inset {
            span.0 + inset
        } else if (s - span.1).abs() < inset {
            span.1 - inset
        } else {
            s
        })
    };
    // The outlines of the strokes cross the corners too.
    let (mut vertices, mut corners): (Vec<usize>, Vec<f64>) = width.corners.iter().filter_map(|&(v, s)| Some((v, along.x_at(s)? + x0))).unzip();
    if corner_cuts(&art, &corners, MAX_CORNER_CUTS) > MAX_CORNER_CUTS {
        vertices.clear();
        corners.clear();
    }
    let points: Vec<(Point, f64)> = vertices.iter().map(|&v| t.corner_point(v)).collect();
    let f = |p: Point, part: usize| map(p, part, &vertices);
    let Steps { scale, flat_tol, max_du, breaks } = Steps::new((source, b), along, cross, width, outlines.is_some(), t.closed, &corners);
    warp_node(
        &art,
        &f,
        Warp {
            flat_tol,
            max_du,
            doc_tol: flat_tol * scale,
            width_scale: cross.abs(),
            breaks: &breaks,
            corners: &corners,
            points: &points,
            room: width.room,
            source_origin: t.source_origin,
            scope,
            masks: None,
            owners: Some(&owners),
            taper: outlines.is_some_and(|o| !o.one_width).then_some(&taper),
        },
    )
}

/// The art-to-document scale and the corresponding flattening tolerance in art space.
fn art_flattening(b: Rect, along: AlongMap, cross: f64) -> (f64, f64) {
    let scale = along.max_scale().max(cross.abs()).max(1e-6);
    (scale, tolerance(b.height().max(b.width()) * scale) / scale)
}

/// Sampling settings for bending art and counting its samples in [`art_count`].
struct Steps {
    scale: f64,
    flat_tol: f64,
    max_du: f64,
    breaks: Vec<f64>,
}

impl Steps {
    /// `b` is the bounds of `art`. When `outlined` is true, sampling accounts for stroke outlines beyond `b`.
    /// `corners`: where the art is cut at the path's corners ([`Warp::corners`]).
    fn new((art, b): (&Node, Rect), along: AlongMap, cross: f64, width: &WidthVariation<'_>, outlined: bool, closed: bool, corners: &[f64]) -> Self {
        // How far the art lies from the path at a width factor of 1.
        let outset = if outlined { max_stroke_extent(art, StrokeLayer::reach) } else { 0.0 };
        let height = if outlined { b.height() + 2.0 * outset } else { profile_height(art, b, width.profile) };
        let reach = height / 2.0 * cross;
        let past = along.past_scale();
        let along_scale = if outlined { along.max_scale().max(past[0]).max(past[1]) } else { along.max_scale() };
        let (scale, flat_tol) = art_flattening(b, along, cross);
        let marks = if width.profile {
            width_marks_in_span(width.marks, along.span()).collect()
        } else {
            pen_breaks(width.marks, along.span(), &|s| width.mean(s), fit_tol(flat_tol * scale) / reach.abs())
        };
        let mut breaks: Vec<f64> = marks.into_iter().filter_map(|s| along.x_at(s)).map(|x| x + b.x0).collect();
        breaks.extend(width.seam_marks.iter().flatten().filter_map(|at| along.x_at(*at)).map(|x| x + b.x0));
        breaks.extend(width.extensions.iter().flatten().filter_map(|(at, ..)| along.x_at(*at)).map(|x| x + b.x0));
        breaks.extend(corners);
        if outlined {
            breaks.extend([b.x0, b.x1]);
            if closed && width.extensions == [None; 2] {
                // The outline follows width marks past the art's ends using the scale at each end.
                for (x, s, scale, side) in [(b.x0, along.ss[0], past[0], -1.0), (b.x1, along.ss[3], past[1], 1.0)] {
                    if scale > 0.0 {
                        let end = s + side * outset * scale;
                        breaks.extend(width_marks_in_span(width.marks, (s.min(end), s.max(end))).map(|at| x + (at - s) / scale));
                    }
                }
            }
        }
        breaks.sort_by(f64::total_cmp);
        breaks.dedup();
        Self { scale, flat_tol, max_du: MAX_SEG / along_scale, breaks }
    }
}

/// At most `MAX_WIDTH_BREAKS` authored marks strictly inside a span.
fn width_marks_in_span(marks: &[f64], span: (f64, f64)) -> impl Iterator<Item = f64> + '_ {
    let from = marks.partition_point(|&s| s <= span.0);
    let marks = &marks[from..from + marks[from..].partition_point(|&s| s < span.1)];
    marks.iter().step_by(marks.len().div_ceil(MAX_WIDTH_BREAKS).max(1)).copied()
}

/// The arc lengths among `marks` (in order) strictly within `(s0, s1)` at which the art is split:
/// those where `widen` is more than `tol` from the straight line between the ones kept on either
/// side (the span's ends to begin with), chosen by splitting at the farthest one until every
/// sample left out is within `tol` of that line. `widen` runs straight between samples, so it
/// is then within `tol` of the line between kept samples all along, and samples on a straight
/// course add no splits.
fn pen_breaks(marks: &[f64], (s0, s1): (f64, f64), widen: &dyn Fn(f64) -> f64, tol: f64) -> Vec<f64> {
    if !(s1 > s0 && tol > 0.0) {
        return vec![];
    }
    let inside = {
        let from = marks.partition_point(|&s| s <= s0);
        &marks[from..from + marks[from..].partition_point(|&s| s < s1)]
    };
    if inside.is_empty() {
        return vec![];
    }
    let pts: Vec<(f64, f64)> = std::iter::once(s0).chain(inside.iter().copied()).chain([s1]).map(|s| (s, widen(s))).collect();
    let mut keep = vec![false; pts.len()];
    let mut spans = vec![(0, pts.len() - 1)];
    while let Some((i, j)) = spans.pop() {
        let ((sa, wa), (sb, wb)) = (pts[i], pts[j]);
        let off = |&(s, w): &(f64, f64)| (w - if sb > sa { wa + (wb - wa) * (s - sa) / (sb - sa) } else { wa }).abs();
        let far = (i + 1..j).map(|k| (k, off(&pts[k]))).filter(|&(_, d)| d > tol).max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((k, _)) = far {
            keep[k] = true;
            spans.extend([(i, k), (k, j)]);
        }
    }
    pts.iter().zip(keep).filter(|&(_, k)| k).map(|(p, _)| p.0).collect()
}

/// `n` with the strokes of it and of everything inside it scaled by `factor` at the box of the
/// object they belong to. An object that can't bend ([`keeps_kind`]) takes one factor for all it
/// holds, at the box [`warp_node`] moves it by ([`placed_box`]). `outer` is the scope around `n`,
/// and `masked` the bounds of the object an opacity mask is on, for the mask's art. With `taper`,
/// the strokes that [`warp_node`] gives a width profile keep their width here ([`tapers`]).
fn widen_strokes(n: &Node, factor: &dyn Fn(Rect) -> f64, outer: MaskScope, masked: Option<Rect>, taper: bool) -> Node {
    let k = placed_box(n).or(masked).map_or(1.0, factor);
    let mut out = n.clone();
    if keeps_kind(n) {
        scale_held_strokes(&mut out, k, outer);
        return out;
    }
    let scope = outer.at(n);
    let taper = taper && !redraws(&n.appearance.effects);
    scale_rows(&mut out.appearance, k, taper && taper_path(n).is_some());
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Compound { children, .. } = &mut out.kind {
        *children = children.iter().map(|c| Arc::new(widen_strokes(c, factor, scope, masked, taper))).collect();
    }
    map_mask(&mut out, scope, |art, scope| {
        let masked = Some(n.geometric_bounds().unwrap_or_default());
        Some(widen_strokes(art, factor, scope, masked, taper))
    });
    out
}

/// Arc-length spans to place art on when [`ArtBrush::overlap`] is on: one run between each sharp
/// corner (the whole path when it has none).
fn art_runs(t: &Track) -> Vec<(f64, f64)> {
    let l = t.len();
    let corners = t.corner_positions();
    if corners.is_empty() {
        return vec![(0.0, l)];
    }
    if t.closed {
        let first = corners[0].1;
        let mut bounds = corners.iter().map(|c| c.1).collect::<Vec<_>>();
        bounds.push(first + l);
        return bounds.windows(2).map(|w| (w[0], w[1])).collect();
    }
    let mut bounds = vec![0.0];
    bounds.extend(corners.iter().map(|c| c.1));
    bounds.push(l);
    bounds.windows(2).map(|w| (w[0], w[1])).collect()
}

/// Where art with bounds `b` goes on [s0, s1] of a track and its cross scale there, for the given
/// cross scale and width variation. `None` for a run of no length. What the strokes of the art draw past
/// its bounds goes past the ends of the run in the proportions of the width there. The strokes of the
/// run are outlined at the size of the art on it ([`outline_size`]).
fn run_map(a: &ArtBrush, (s0, s1): (f64, f64), b: Rect, cross: f64, width: &WidthVariation<'_>) -> Option<(AlongMap, f64)> {
    let (l, w) = (s1 - s0, b.width());
    if l <= 1e-9 {
        return None;
    }
    let (mut along, cross) = match a.scale {
        ArtScale::Stretch => (AlongMap::linear(w, s0, s1), cross),
        // Scaled across as much as along, times the stroke weight and the width, as the other modes are.
        ArtScale::Proportional => (AlongMap::linear(w, s0, s1), l / w * cross),
        ArtScale::BetweenGuides { start, end } => {
            let (g0, g1) = (start.clamp(0.0, 1.0) * w, end.clamp(0.0, 1.0) * w);
            let (g0, g1) = (g0.min(g1), g0.max(g1));
            // The ends keep the proportions of the width at their end of the run.
            let (c0, c1) = (cross * width.mean(s0), cross * width.mean(s1));
            let fixed = g0 * c0 + (w - g1) * c1;
            if fixed >= l || g1 - g0 < 1e-9 {
                (AlongMap::linear(w, s0, s1), cross)
            } else {
                (AlongMap { xs: [0.0, g0, g1, w], ss: [s0, s0 + g0 * c0, s1 - (w - g1) * c1, s1], past: None }, cross)
            }
        }
    };
    along.past = Some([cross * width.mean(s0), cross * width.mean(s1)]);
    if let Some(outlines) = width.outlines.filter(|o| !o.own_size) {
        outlines.enlarged.set(outline_size(along, cross, b));
    }
    Some((along, cross))
}

/// The corners of the path (vertices of `t` and their arc lengths) within the run that `along` places
/// art on. At each of them the art's outer edges run on until they meet ([`miter`]).
fn run_corners(a: &ArtBrush, t: &Track, along: AlongMap) -> Vec<(usize, f64)> {
    // With Overlap each run ends at the corners, so there are none within it.
    let (from, to) = along.span();
    if a.overlap { vec![] } else { t.path_corners_between(from, to) }
}

/// An art brush's art along `bp`. With a width that follows the pen (its pressure, tilt, bearing
/// or rotation), the art is as wide as what `stroke` recorded at each point gives (half way
/// without a recording). The copies come off `room`. `anchors`: those of the stroke's art so far, to
/// which the copies add theirs.
pub(crate) fn art(
    a: &ArtBrush,
    bp: &BezPath,
    weight: f64,
    stroke: &StrokeLayer,
    origin: Vec2,
    anchors: &mut usize,
    room: &mut Room<'_>,
) -> Vec<Node> {
    let mut out = Budget { out: vec![], anchors: *anchors, room };
    each_run(a, bp, weight, stroke, origin, &mut |t, run, (art, b), cross, width| {
        let placed = out.place(art, || {
            let (along, cross) = run_map(a, run, b, cross, width)?;
            let corners = run_corners(a, t, along);
            bend_widened(t, art, b, along, cross, &WidthVariation { corners: &corners, ..*width })
        });
        if placed { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    });
    *anchors = out.anchors;
    out.out
}

/// At least as many objects and points as [`art`] works out for `bp`, counted before any is made: each
/// art segment takes steps by the length of its run, up to [`MAX_SUB`] for a chord, and the points it
/// gets at the path's corners, whatever anchors the pieces end up with. The strokes of the art are
/// outlined for it, once their pieces are counted ([`outline_work`], at [`OUTLINED_POINTS`] each), and
/// the points of the outlines then count too.
/// [`CountStopped`] when it is more than `most`, which ends the counting, for a stroke too complex to
/// outline, and for art with a stroke that may draw and doesn't bend on every run ([`strokes_bend`],
/// [`MAX_OUTLINES_BENT`]), an opacity mask or an object other than a path, compound path or group, which
/// can take more.
pub(crate) fn art_count(a: &ArtBrush, bp: &BezPath, weight: f64, stroke: &StrokeLayer, most: usize) -> Result<usize, CountStopped> {
    let mut counted = strokes_bend(&a.art);
    // The objects of the art, those of each run, the outlining, and what the counting goes through on
    // each run.
    let mut used = 0usize;
    a.art.walk(&mut |n| {
        used += 1;
        counted &= matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. }) && n.extras().mask.is_none();
    });
    if !counted {
        return Err(CountStopped { used });
    }
    let (objects, stroked) = (a.art.count_with_masks(), any_stroke_draws(&a.art));
    let outlining = outline_work(&a.art, true, MaskScope::default()).saturating_mul(OUTLINED_POINTS);
    let mut sizes: Vec<i32> = vec![];
    let mut count = 0usize;
    each_run(a, bp, weight, stroke, Vec2::ZERO, &mut |t, run, (art, b), cross, width| {
        let Some((along, cross)) = run_map(a, run, b, cross, width) else { return ControlFlow::Continue(()) };
        if stroked && width.outlines.is_none() {
            counted = false;
            return ControlFlow::Break(());
        }
        count = count.saturating_add(objects);
        used = used.saturating_add(objects);
        let outlined = outlined_run(t, along, cross, width);
        let new_size = outlined.map(|o| o.enlarged.get()).filter(|size| !sizes.contains(size));
        if let Some(size) = new_size {
            sizes.push(size);
            count = count.saturating_add(outlining);
        }
        if count > most {
            return ControlFlow::Break(());
        }
        // The strokes are outlined below, once for each size.
        if new_size.is_some() {
            used = used.saturating_add(outlining);
        }
        let corners: Vec<f64> = run_corners(a, t, along).into_iter().filter_map(|(_, s)| along.x_at(s)).map(|x| x + b.x0).collect();
        let steps = Steps::new((art, b), along, cross, width, outlined.is_some(), t.closed, &corners);
        used = used.saturating_add(steps.breaks.len());
        let add = |path: &PathData, times: usize, (count, used): (&mut usize, &mut usize)| {
            for sp in &path.subpaths {
                if *count > most {
                    return;
                }
                let dense = dense_count(sp, &steps, &corners, most - *count, used);
                *count = count.saturating_add(dense.saturating_mul(times));
            }
        };
        walk_art_nodes(art, false, &mut |n, geometry_only| {
            if let NodeKind::Path { path, .. } = &n.kind {
                add(path, 1, (&mut count, &mut used));
            }
            if geometry_only {
                return;
            }
            // Where strokes are outlined, an object is split into a path for each fill and stroke
            // ([`outline_profile_art`]), also for a stroke that draws nothing. At an uneven width, each
            // path is bent and a retained stroke, including a guide stroke, may be read again for
            // its profile ([`taper_rows`]).
            let Some(outlines) = outlined.filter(|o| (!n.is_guide() || !o.one_width) && n.appearance.painted_strokes().next().is_some()) else {
                return;
            };
            let split = n.appearance.items.len();
            let profiles = n.appearance.painted_strokes().fold(0usize, |sum, s| {
                let own = s.profile.as_ref().map_or(0, |p| p.points.len());
                sum.saturating_add(own.saturating_add(TAPER_STEPS))
            });
            count = count.saturating_add(split).saturating_add(profiles);
            match &n.kind {
                NodeKind::Path { path, .. } => add(path, 2 * split, (&mut count, &mut used)),
                NodeKind::Compound { children, .. } => {
                    children.iter().filter_map(|c| c.path_data()).for_each(|p| add(p, 2 * split, (&mut count, &mut used)));
                }
                _ => {}
            }
            if count <= most {
                let bent = outlines.each_region(n, &mut |region| {
                    add(region, 1, (&mut count, &mut used));
                    count <= most
                });
                counted &= bent || !stroke_may_draw(n);
            }
        });
        if counted && count <= most { ControlFlow::Continue(()) } else { ControlFlow::Break(()) }
    });
    if counted && count <= most { Ok(count) } else { Err(CountStopped { used }) }
}

/// What [`each_run`] calls for a run: the track, the run's ends on it, the oriented art and its
/// bounds, the cross scale and the width variation.
type VisitRun<'a> = dyn FnMut(&Track, (f64, f64), (&Node, Rect), f64, &WidthVariation<'_>) -> ControlFlow<()> + 'a;

/// Call `visit` for each run of `bp` that art brush `a` places its art on, in order, until it breaks.
fn each_run(a: &ArtBrush, bp: &BezPath, weight: f64, stroke: &StrokeLayer, origin: Vec2, visit: &mut VisitRun<'_>) {
    let Some((art, b)) = oriented(&a.art, a.direction, a.flip_along, a.flip_across) else { return };
    let profile = active_profile(stroke);
    let (light, heavy) = a.width_range();
    let width = light.max(heavy);
    let pen_width = profile.is_none() && light != heavy && width > 0.0 && a.width_mode.is_some_and(|m| pen_recorded(stroke, m));
    let cross = weight * if profile.is_some() { a.width } else { width } / 100.0;
    let tracks = tracks_at(bp, TRACK_TOL, origin);
    let uneven = profile.is_some_and(|p| !p.is_even());
    let work = outline_work(&art, !uneven, MaskScope::default());
    let bends = (1..=MAX_OUTLINE_WORK).contains(&work) && {
        let runs: usize = tracks.iter().map(|t| if a.overlap { art_runs(t).len() } else { 1 }).sum();
        work.saturating_mul(runs) <= MAX_OUTLINES_BENT
    };
    let outlines = (uneven || bends).then(|| ProfileOutlines {
        own_size: !bends,
        one_width: !uneven,
        steady: !uneven
            && (profile.is_some() || light == heavy || width <= 0.0 || a.width_mode.is_none_or(|m| pen_is_steady(stroke, m)))
            && (profile.is_some() || solid_alone(&art)),
        least_unclamped_head_weight: least_unclamped_head_weight(&art, !uneven, MaskScope::default()),
        ..ProfileOutlines::default()
    });
    for t in tracks {
        let l = t.len();
        if l <= 1e-9 {
            continue;
        }
        let sides = |s: f64| {
            if let Some(p) = profile {
                return profile_sides(stroke, t.closed, p, s / l);
            }
            if light == heavy || width <= 0.0 {
                return (1.0, 1.0);
            }
            // Positions outside a closed track wrap while its endpoints keep their own readings.
            let at = if t.closed && !(0.0..=l).contains(&s) { s.rem_euclid(l) } else { s };
            let p = a.width_mode.and_then(|m| PenAt::of(stroke, at / l).control(m)).unwrap_or(0.5);
            let factor = (light + (heavy - light) * p) / width;
            (factor, factor)
        };
        let marks = match (profile, a.width_mode) {
            (Some(p), _) => profile_marks(stroke, (l, t.closed), p),
            (None, Some(m)) if light != heavy && width > 0.0 => pen_marks(stroke, m, l),
            _ => vec![],
        };
        let runs = if a.overlap { art_runs(&t) } else { vec![(0.0, l)] };
        let extends = outlines.is_some() && (!t.closed || (a.overlap && t.corner.contains(&true)));
        let end_sides = |s: f64, inset: f64| {
            if extends && (pen_width || profile.is_some_and(|p| profile_has_step(stroke, t.closed, p, s / l))) { sides(s + inset) } else { sides(s) }
        };
        for run @ (s0, s1) in runs {
            // Extensions use the width on the run's side of a step. Wrapped runs sample across the seam.
            let inset = ((s1 - s0) * 1e-9).max(l * 1e-11).min((s1 - s0) / 2.0);
            let start = end_sides(s0, inset);
            let end = end_sides(s1, -inset);
            let sides = |s: f64| {
                if extends && s <= s0 {
                    start
                } else if extends && s >= s1 {
                    end
                } else {
                    sides(s)
                }
            };
            let variation = WidthVariation {
                sides: &sides,
                outlines: outlines.as_ref(),
                marks: &marks,
                seam_marks: [None; 4],
                corners: &[],
                room: brush_room::room(stroke.brush_weight(), 1.0),
                profile: profile.is_some(),
                constant: profile.is_some() && !uneven,
                // A closed track wraps at the seam unless the runs end at corners.
                extensions: if extends { t.run_ends(run).map(Some) } else { [None; 2] },
            };
            if visit(&t, run, (&art, b), cross, &variation).is_break() {
                return;
            }
        }
    }
}

/// One of a scatter brush's values for the next copy: Fixed takes the first of `(a, b)`, Random a
/// value between them, and a mode that follows the pen the first where `pen` reads 0 for it and
/// the second where it reads 1. Every value draws, so a copy's random values stay the same
/// whatever the other modes.
fn vary(rng: &mut Rng, (a, b): (f64, f64), mode: Variation, pen: PenAt) -> f64 {
    let r = rng.range(a, b);
    match pen.control(mode) {
        Some(c) => a + (b - a) * c,
        None if mode == Variation::Random => r,
        None => a,
    }
}

/// The width the renderer spaces scatter copies by: the artwork's width with its strokes, so at
/// 100% spacing stroked copies touch instead of overlapping by the stroke.
fn spacing_width(art: &Node, bounds: Rect) -> f64 {
    art.visual_bounds().unwrap_or(bounds).width().max(1e-3)
}

/// The width the renderer spaces copies of the scatter brush's artwork by, or None when the
/// artwork has no geometric bounds and the renderer places no copy. An inline graphic of unknown size in
/// the artwork's type counts as a square; [`scatter_art_width_in`] takes its size from the document.
pub fn scatter_art_width(sc: &Scatter) -> Option<f64> {
    measured_width(&crate::type_boxes::measured_art(None, &sc.art))
}

/// [`scatter_art_width`] in `doc`, whose symbols give the inline graphics in the artwork's type their size.
pub fn scatter_art_width_in(doc: &Document, sc: &Scatter) -> Option<f64> {
    measured_width(&crate::type_boxes::measured_art(Some(doc), &sc.art))
}

fn measured_width(art: &Node) -> Option<f64> {
    art.geometric_bounds().map(|b| spacing_width(art, b))
}

/// Returns whether any track of `bp` reaches the first copy's position, half a step from its
/// start. For size and spacing, Fixed uses the first value, pen modes interpolate between the two
/// values using the pen at the start of the track, and Random uses the smallest value in its range.
pub(crate) fn scatter_can_place(sc: &Scatter, art_width: f64, bp: &BezPath, weight: f64, stroke: &StrokeLayer) -> bool {
    let [size_mode, spacing_mode, ..] = sc.modes();
    let pen = PenAt::of(stroke, 0.0);
    let percent = |(a, b): (f64, f64), mode| {
        let value = match pen.control(mode) {
            Some(c) => a + (b - a) * c,
            None if mode == Variation::Random => a.min(b),
            None => a,
        };
        value.max(1.0) / 100.0
    };
    let size = percent(sc.size, size_mode) * weight;
    let spacing = percent(sc.spacing, spacing_mode);
    let step = art_width * size * spacing;
    tracks(bp, TRACK_TOL).iter().any(|t| step / 2.0 <= t.len() + 1e-9)
}

/// The rotation in degrees that scatter brush `sc` gives each of its copies on the page. `None` when it
/// turns them with the path or by different values, so that they can have different angles.
pub(crate) fn one_rotation(sc: &Scatter) -> Option<f64> {
    let ((first, second), [.., mode]) = (sc.rotation, sc.modes());
    (!sc.rotation_relative_to_path && (mode == Variation::Fixed || first == second)).then_some(first)
}

/// The farthest a copy of scatter brush `sc` can paint past `bp` with any random values: how far the
/// outlines of the largest copy reach, turned any way, at the largest offset, and how far its effects
/// reach past them. `effects_past` gives that distance for a copy of the brush's artwork, the box of the
/// artwork's outlines and the map from the artwork to the copy. It gets the smallest and the largest copy, as
/// a distance that changes evenly with the size is the longest at one of them. Both are turned as the brush
/// draws them when it turns every copy alike. When the copies can have different angles ([`one_rotation`]),
/// it gets both upright and a quarter turn around, and an effect whose distance depends on the angle can
/// reach farther at another one. `None` when no value is random, when no copy can be placed and when no copy
/// has a distance.
pub(crate) fn random_reach(
    sc: &Scatter,
    bp: &BezPath,
    weight: f64,
    stroke: &StrokeLayer,
    doc: Option<&Document>,
    mut left: Option<&mut usize>,
    effects_past: impl Fn(&Node, Rect, Affine) -> Option<f64>,
) -> Option<f64> {
    let modes = sc.modes();
    if !modes.contains(&Variation::Random) {
        return None;
    }
    // Charge before layout when needed, and otherwise only when a copy can be placed.
    let charge_before_layout = left.is_some() && crate::type_boxes::holds_estimate(&sc.art);
    let mut charge = || {
        let Some(left) = left.as_deref_mut() else { return true };
        Room::Size(left).charge(&sc.art, || anchors_of(&sc.art));
        *left > 0
    };
    if charge_before_layout && !charge() {
        return None;
    }
    let art = crate::type_boxes::measured_art(doc, &sc.art);
    let b = art.geometric_bounds()?;
    if !scatter_can_place(sc, spacing_width(&art, b), bp, weight, stroke) {
        return None;
    }
    if !charge_before_layout && !charge() {
        return None;
    }
    let [size_mode, _, scatter_mode, _] = modes;
    let ends = |(first, second): (f64, f64), mode| {
        let (first, second) = (first.abs(), if mode == Variation::Fixed { first.abs() } else { second.abs() });
        (first.min(second), first.max(second))
    };
    let (least, most) = ends(sc.size, size_mode);
    let [least, size] = [least, most].map(|percent| percent.max(1.0) / 100.0 * weight);
    let off = ends(sc.scatter, scatter_mode).1 / 100.0 * b.height().max(1e-3) * size;
    let (stroked, c) = (art.visual_bounds().map_or(b, |a| a.union(b)), b.center());
    let corner = (c.x - stroked.x0).max(stroked.x1 - c.x).hypot((c.y - stroked.y0).max(stroked.y1 - c.y));
    let effects_at = |placed: Affine| {
        let mut copy = Node::clone(&art);
        copy.transform(placed, true);
        effects_past(&copy, stroked, placed)
    };
    // Page rotation is counter-clockwise, as in `scatter`.
    let turns = match one_rotation(sc) {
        Some(angle) => [Some(craft_geom::rotate_deg(-angle)), None],
        None => [Some(Affine::IDENTITY), Some(Affine::new([0.0, 1.0, -1.0, 0.0, 0.0, 0.0]))],
    };
    let sizes = [Some(size), Some(least).filter(|least| *least < size)];
    let copies = sizes.into_iter().flatten().flat_map(|size| turns.into_iter().flatten().map(move |turn| turn * Affine::scale(size)));
    let effects = copies.filter_map(effects_at).reduce(f64::max)?;
    Some(off + corner * size + effects)
}

/// A scatter brush's copies along `bp`, taken off `room`. `anchors`: those of the stroke's art so
/// far, to which the copies add theirs. Stops placing copies when the budget refuses one.
pub(crate) fn scatter(
    sc: &Scatter,
    bp: &BezPath,
    weight: f64,
    stroke: &StrokeLayer,
    rng: &mut Rng,
    anchors: &mut usize,
    room: &mut Room<'_>,
) -> Vec<Node> {
    let Some(b) = sc.art.geometric_bounds() else { return vec![] };
    let aw = spacing_width(&sc.art, b);
    let ah = b.height().max(1e-3);
    let [size_mode, spacing_mode, scatter_mode, rotation_mode] = sc.modes();
    let mut out = Budget { out: vec![], anchors: *anchors, room };
    'tracks: for t in tracks(bp, TRACK_TOL) {
        let l = t.len();
        // What the pen recorded at arc length `at` (the values themselves without a recording).
        let pen_at = |at: f64| PenAt::of(stroke, if l > 1e-9 { at / l } else { 0.0 });
        let mut s: Option<f64> = None;
        let mut guard = 0;
        loop {
            guard += 1;
            if guard > 20000 {
                break;
            }
            // Size and spacing place the next copy, so they take the pen at the last one.
            let p = pen_at(s.unwrap_or(0.0));
            let size = vary(rng, sc.size, size_mode, p).max(1.0) / 100.0 * weight;
            let spacing = vary(rng, sc.spacing, spacing_mode, p).max(1.0) / 100.0;
            let step = aw * size * spacing;
            let pos = match s {
                None => step / 2.0,
                Some(prev) => prev + step,
            };
            if pos > l + 1e-9 || (t.closed && pos >= l - 1e-9 && s.is_some()) {
                break;
            }
            s = Some(pos);
            let p = pen_at(pos);
            let off = vary(rng, sc.scatter, scatter_mode, p) / 100.0 * ah * size;
            let rot = vary(rng, sc.rotation, rotation_mode, p).to_radians();
            let (p, tg) = t.frame(pos);
            let place = p + crate::track::normal(tg) * off;
            // Page rotation is counter-clockwise on screen (y-down), like the calligraphic angle.
            let base = if sc.rotation_relative_to_path { tg.y.atan2(tg.x) } else { 0.0 };
            let xf = Affine::translate(place.to_vec2()) * Affine::rotate(base - rot) * Affine::scale(size) * Affine::translate(-b.center().to_vec2());
            let copy = || {
                let mut n = sc.art.clone();
                n.transform(xf, true);
                Some(n)
            };
            if !out.place(&sc.art, copy) {
                break 'tracks;
            }
        }
    }
    *anchors = out.anchors;
    out.out
}

/// Anchors `n` and its children hold ([`anchors_and_nodes`]).
pub(crate) fn anchors_of(n: &Node) -> usize {
    anchors_and_nodes(n).0
}

/// The anchors `n`, its children and its opacity masks hold, and how many nodes these are. Walked with
/// a stack rather than by recursion.
fn anchors_and_nodes(n: &Node) -> (usize, usize) {
    let (mut total, mut seen) = (0usize, 0usize);
    let mut stack = vec![n];
    while let Some(n) = stack.pop() {
        seen += 1;
        if let NodeKind::Path { path, .. } = &n.kind {
            total = total.saturating_add(path_anchors(path));
        }
        if let Some(c) = n.children() {
            stack.extend(c.iter().map(Arc::as_ref));
        }
        if let Some(m) = &n.extras().mask {
            stack.push(&m.art);
        }
    }
    (total, seen)
}

fn path_anchors(path: &PathData) -> usize {
    path.subpaths.iter().map(|s| s.anchors.len()).sum()
}

/// The points `n` itself holds other than the anchors of a path it draws: the points of its mesh, the
/// size of its type ([`crate::type_size`]), and the anchors of the paths type runs in, along or
/// around, of a blend's spine and of an envelope.
fn held_points(n: &Node) -> usize {
    match &n.kind {
        NodeKind::Mesh(m) => m.points.len(),
        NodeKind::Text(t) => {
            let frame = match &t.kind {
                TextKind::Area { frame } | TextKind::OnPath { path: frame, .. } => path_anchors(frame),
                TextKind::Point => 0,
            };
            t.wrap.iter().map(|w| path_anchors(&w.path)).fold(crate::type_size(t).saturating_add(frame), usize::saturating_add)
        }
        NodeKind::Blend { spec, .. } => spec.spine.as_ref().map_or(0, path_anchors),
        NodeKind::Envelope { kind, .. } => match &**kind {
            EnvelopeKind::Mesh { points, .. } => points.len(),
            EnvelopeKind::TopObject { path, .. } => path_anchors(path),
            EnvelopeKind::Warp { .. } => 0,
        },
        _ => 0,
    }
}

/// How much of a stroke's pieces the caller still wants made. None is made once it is spent.
pub(crate) enum Room<'a> {
    /// All of the pieces.
    All,
    /// Pieces of this many objects, their anchors and the size of their type ([`crate::type_size`]).
    Size(&'a mut usize),
    /// [`Self::Size`] with the lines that place the gradients of the pieces
    /// ([`vectorcraft_doc::live::paint_lines`]) taken off too.
    SizeWithLines(&'a mut usize),
    /// Pieces of strokes in `doc` within `left`, with what [`crate::draws_brushed`] found of `doc`.
    Objects { left: &'a mut crate::PieceRoom, doc: &'a Document, known: &'a mut crate::Known },
}

impl Room<'_> {
    fn spent(&self) -> bool {
        match self {
            Room::All => false,
            Room::Size(left) | Room::SizeWithLines(left) => **left == 0,
            Room::Objects { left, .. } => left.spent(),
        }
    }

    /// Whether [`Self::start`] gives none of `art` a piece now.
    pub(crate) fn takes_none(&self, art: &[&Node]) -> bool {
        let Room::Objects { left, .. } = self else { return self.spent() };
        let too_large = |art: &&Node| {
            let (mut objects, mut points) = (0_usize, 0_usize);
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
                objects += 1;
                points = points.saturating_add(held_points(n));
            });
            objects >= left.copied || points >= left.points
        };
        left.spent() || art.iter().all(too_large)
    }

    /// Take a copy of `art` off what is left before a piece is made of it, whatever the piece keeps
    /// of the art. False when nothing is left for the piece.
    fn start(&mut self, art: &Node) -> bool {
        if let Room::Objects { left, .. } = self
            && !left.spent()
        {
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
                left.copied = left.copied.saturating_sub(1);
                left.points = left.points.saturating_sub(held_points(n));
            });
        }
        !self.spent()
    }

    /// Take piece `n`, whose paths hold `anchors` anchors ([`anchors_of`]), off what is left.
    pub(crate) fn charge(&mut self, n: &Node, anchors: impl FnOnce() -> usize) {
        if let Room::SizeWithLines(left) = self {
            let (mut lines, mut unpainted) = (0_usize, 0_usize);
            vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
                lines = lines.saturating_add(paint_lines(n));
                // A compound path paints its members.
                unpainted = n.children().into_iter().flatten().fold(unpainted, |sum, c| sum.saturating_add(unpainted_lines(n, c)));
            });
            **left = left.saturating_sub(lines.saturating_sub(unpainted));
        }
        match self {
            Room::All => {}
            Room::Size(left) | Room::SizeWithLines(left) => {
                let mut size = n.count_with_masks().saturating_add(anchors());
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
                    if let NodeKind::Text(t) = &n.kind {
                        size = size.saturating_add(crate::type_size(t));
                    }
                });
                **left = left.saturating_sub(size);
            }
            Room::Objects { left, doc, known } => {
                // Every anchor of the piece, also in the mask of an instance that is left out later: it was
                // made for the piece too, and only its objects come off the room for copies.
                vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
                    if let NodeKind::Path { path, .. } = &n.kind {
                        left.points = left.points.saturating_sub(path_anchors(path));
                    }
                });
                left.objects = left.objects.saturating_sub(crate::kept_objects(doc, n, known));
            }
        }
    }
}

/// Brush output collected under [`MAX_ANCHORS`] and the caller's `room`.
///
/// A piece is taken whole or not at all, so the art a brush places is never half-drawn; the
/// total is therefore the budget plus at most one piece.
struct Budget<'a, 'r> {
    out: Vec<Node>,
    /// The anchors of the pieces, or the objects of each piece that has more of those.
    anchors: usize,
    room: &'a mut Room<'r>,
}

impl Budget<'_, '_> {
    /// Whether there is room for a piece made of `art`, whose copy comes off it ([`Room::start`]).
    fn start(&mut self, art: &Node) -> bool {
        !self.full() && self.room.start(art)
    }

    /// Whether there is room for the pieces [`auto_corner`] makes of `side`, one on each side of the
    /// corner unless one is centered on it. Their copies come off it even where the corner has no room
    /// for a piece or turns by nearly 180°.
    fn start_corner(&mut self, source: CornerSource, side: &Node) -> bool {
        let copies = match source {
            CornerSource::None => 0,
            CornerSource::AutoCentered => 1,
            CornerSource::AutoBetween | CornerSource::AutoSliced | CornerSource::AutoOverlap => 2,
        };
        (0..copies).all(|_| self.start(side))
    }

    /// Take the piece `make` makes of `art`. False, with nothing made, when there is no room.
    fn place(&mut self, art: &Node, make: impl FnOnce() -> Option<Node>) -> bool {
        let room = self.start(art);
        if room {
            self.take(make());
        }
        room
    }

    /// Take a piece if there is room. `None` (art that could not be placed) costs nothing more.
    fn take(&mut self, n: Option<Node>) {
        let Some(n) = n else { return };
        if self.full() {
            return;
        }
        let (anchors, nodes) = anchors_and_nodes(&n);
        self.room.charge(&n, || anchors);
        // Art of type, images or symbol instances has few anchors or none.
        self.anchors = self.anchors.saturating_add(anchors.max(nodes));
        self.out.push(n);
    }

    /// Whether the budget is spent. Call when another piece is needed. If the stroke limit
    /// refuses it, [`within_limit`] records the refusal.
    fn full(&self) -> bool {
        self.room.spent() || !within_limit(self.anchors)
    }
}

/// How many anchors a stroke whose art holds `anchors` so far has left.
pub(crate) fn anchors_left(anchors: usize) -> usize {
    MAX_ANCHORS.saturating_sub(anchors)
}

/// Whether a stroke whose art holds `anchors` so far may take another piece.
/// Records a refusal at the stroke limit ([`crate::strokes_cut`]).
pub(crate) fn within_limit(anchors: usize) -> bool {
    let within = anchors < MAX_ANCHORS;
    if !within {
        crate::note_cut_stroke();
    }
    within
}

/// A tile placed on [s0, s1] of the track (stretched along, `cross` across).
fn tile_on(t: &Track, tile: &(Node, Rect), s0: f64, s1: f64, cross: f64) -> Option<Node> {
    bend(t, &tile.0, tile.1, AlongMap::linear(tile.1.width(), s0, s1), cross)
}

/// A tile placed on [s0, s1] of the track, `k(s)` across at arc length `s` when the scale varies
/// (`marks`: the arc lengths of the recorded pen samples in order, between which the scale runs
/// in a straight line), else `k` at the middle of the span across all of it ([`tile_on`]), as it
/// is too when the scale is the same at both ends of the span, at every sample within it and, at
/// a closed track's start within it, on both sides of the start.
fn tile_scaled(t: &Track, tile: &(Node, Rect), s0: f64, s1: f64, k: &dyn Fn(f64) -> f64, marks: Option<&[f64]>) -> Option<Node> {
    let mid = k((s0 + s1) / 2.0);
    // Only the samples within the span are looked at.
    let within = |marks: &[f64]| {
        let from = marks.partition_point(|&s| s <= s0);
        let to = from + marks[from..].partition_point(|&s| s < s1);
        marks[from..to].iter().all(|&s| k(s) == mid)
    };
    // A closed track's scale goes from the one at its end to the one at its start where it wraps
    // round, so a span over its start (or a track's length before or after it) takes both.
    let l = t.len();
    let seam = t.closed && l > 0.0 && (s0 / l).ceil() <= (s1 / l).floor();
    let ends = || !seam || (k(0.0) == mid && k(l) == mid);
    let even = |marks: &[f64]| k(s0) == mid && k(s1) == mid && within(marks) && ends();
    if mid <= 0.0 || marks.is_none_or(even) {
        return tile_on(t, tile, s0, s1, mid);
    }
    let sides = |s| {
        let factor = k(s) / mid;
        (factor, factor)
    };
    let width = WidthVariation {
        sides: &sides,
        outlines: None,
        marks: marks.unwrap_or_default(),
        seam_marks: [None; 4],
        corners: &[],
        room: 0.0,
        profile: false,
        constant: false,
        extensions: [None; 2],
    };
    bend_widened(t, &tile.0, tile.1, AlongMap::linear(tile.1.width(), s0, s1), mid, &width)
}

/// Paint a tile with the configured pen scale or the explicit stroke width profile.
fn pattern_tile(
    track: &Track,
    tile: &(Node, Rect),
    span: (f64, f64),
    scale: f64,
    profile: Option<&WidthVariation<'_>>,
    pen: (&dyn Fn(f64) -> f64, Option<&[f64]>),
) -> Option<Node> {
    let (start, end) = span;
    if let Some(width) = profile {
        let along = AlongMap::linear(tile.1.width(), start, end);
        bend_widened(track, &tile.0, tile.1, along, scale, width)
    } else {
        tile_scaled(track, tile, start, end, pen.0, pen.1)
    }
}

/// The most side tiles a run of a pattern brush places.
const MAX_TILES: usize = 20000;

/// How many times a pattern brush whose scale varies measures its side tiles again where the fit
/// puts them.
const REFITS: usize = 3;

/// How many times a pattern brush whose scale varies halves the range a start or end tile's
/// length lies in.
const END_SOLVE_STEPS: usize = 48;

/// How many evenly spaced lengths a pattern brush whose scale varies tries for a start or end
/// tile before it halves the range the tile's length lies in.
const END_SCAN_STEPS: usize = 64;

/// The side tiles of a pattern brush on a run `avail` long from `a` when the scale varies along
/// it: each tile's length and the gap after it, as `natural` gives them at the tile's start, and
/// how many tiles fit whole and what fraction of the next one fits after them. The tiles include
/// that next one when there is room for part of it.
fn varied_tiles(a: f64, avail: f64, natural: &dyn Fn(f64) -> (f64, f64)) -> (Vec<(f64, f64)>, f64) {
    let mut tiles = vec![];
    let mut pos = 0.0;
    while tiles.len() < MAX_TILES {
        let (w, g) = natural(a + pos);
        if !(w > 1e-9 && w.is_finite() && g.is_finite() && g >= 0.0) {
            break;
        }
        tiles.push((w, g));
        if pos + w > avail {
            let whole = (tiles.len() - 1) as f64;
            return (tiles, whole + ((avail - pos + g) / (w + g)).clamp(0.0, 1.0));
        }
        pos += w + g;
    }
    let whole = tiles.len() as f64;
    (tiles, whole)
}

/// The size factor of a pattern brush's tiles at `weight` where its scale's pen input is `p`
/// (0 at the first scale, 1 at the second).
fn pattern_scale_at(pb: &PatternBrush, weight: f64, p: f64) -> f64 {
    let (light, heavy) = pb.scale_range();
    weight * (light + (heavy - light) * p).max(1.0) / 100.0
}

/// A pattern brush's size factor on `stroke` at `weight`, and whether it varies along the stroke.
/// A stroke with no recording of the input the scale follows is drawn at one scale, the one that
/// input's missing value gives.
fn pattern_scale(pb: &PatternBrush, weight: f64, stroke: &StrokeLayer) -> (f64, bool) {
    let (light, heavy) = pb.scale_range();
    match pb.scale_mode {
        Some(m) if light != heavy && pen_recorded(stroke, m) => (weight * pb.scale.max(1.0) / 100.0, true),
        Some(m) if light != heavy => (pattern_scale_at(pb, weight, PenAt::of(stroke, 0.0).control(m).unwrap_or(0.5)), false),
        _ => (weight * pb.scale.max(1.0) / 100.0, false),
    }
}

/// The length of a start or end tile `width` wide at its art's size, at the scale `k_mid(w)` at
/// the middle of the tile when it is `w` long: the shortest length that is as long as the scale at
/// its own middle. The scale can rise and fall along the stroke, so the lengths up to `room` are
/// tried in order (evenly spaced ones, and `breaks`, the lengths whose middle falls on a recorded
/// pen sample), and the range between the last one the tile is too long for and the first one it
/// fits is halved. A tile that fits at no length up to `room` gets the length it needs at `room`,
/// longer than `room`. `breaks` is `None` when the scale is the same along the whole track, and
/// the tile then takes its length at that scale.
fn end_tile_length(width: f64, room: f64, k_mid: &dyn Fn(f64) -> f64, breaks: Option<&[f64]>) -> f64 {
    let length = |w: f64| width * k_mid(w);
    let first = length(0.0);
    let Some(breaks) = breaks.filter(|_| !room.is_nan() && room > 0.0) else {
        return first;
    };
    let mut tries: Vec<f64> = (1..=END_SCAN_STEPS).map(|i| room * i as f64 / END_SCAN_STEPS as f64).collect();
    tries.extend(breaks.iter().copied().filter(|&w| w > 0.0 && w < room));
    tries.sort_by(f64::total_cmp);
    let Some(i) = tries.iter().position(|&w| length(w) <= w) else {
        return length(room);
    };
    let (mut short, mut long) = (if i == 0 { 0.0 } else { tries[i - 1] }, tries[i]);
    for _ in 0..END_SOLVE_STEPS {
        let mid = (short + long) / 2.0;
        if length(mid) > mid {
            short = mid;
        } else {
            long = mid;
        }
    }
    long
}

/// Where along a track `l` long `stroke` recorded the pen input `mode` follows: each sample at its
/// arc length, and again a track's length before and after it, for tiles of a closed track that
/// wrap round, in order.
fn pen_marks(stroke: &StrokeLayer, mode: Variation, l: f64) -> Vec<f64> {
    let mut marks: Vec<f64> = pen_samples(stroke, mode).into_iter().flatten().flat_map(|&(f, _)| [f * l - l, f * l, f * l + l]).collect();
    marks.sort_by(f64::total_cmp);
    marks
}

/// Whether `stroke` recorded the pen input `mode` follows.
fn pen_recorded(stroke: &StrokeLayer, mode: Variation) -> bool {
    pen_samples(stroke, mode).is_some()
}

/// The recorded samples for the pen channel that `mode` follows.
fn pen_samples(stroke: &StrokeLayer, mode: Variation) -> Option<&[(f64, f64)]> {
    match mode {
        Variation::Fixed | Variation::Random => None,
        Variation::Pressure => stroke.pressure.as_ref().map(|p| p.points.as_slice()),
        Variation::Tilt => stroke.tilt.as_ref().map(|p| p.points.as_slice()),
        Variation::Bearing => stroke.bearing.as_ref().map(|p| p.points.as_slice()),
        Variation::Rotation => stroke.rotation.as_ref().map(|p| p.points.as_slice()),
        Variation::StylusWheel => stroke.wheel.as_ref().map(|p| p.points.as_slice()),
    }
}

/// Whether the pen channel gives a constant width along the stroke.
fn pen_is_steady(stroke: &StrokeLayer, mode: Variation) -> bool {
    let Some((&(_, first), rest)) = pen_samples(stroke, mode).and_then(|samples| samples.split_first()) else { return true };
    if matches!(mode, Variation::Bearing | Variation::Rotation) {
        // Running angles can differ by a full turn, so compare them before wrapping.
        return rest.iter().all(|&(_, v)| v == first || (!v.is_finite() && !first.is_finite()));
    }
    let control = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { vectorcraft_doc::PressureProfile::MID };
    let first = control(first);
    rest.iter().all(|&(_, v)| control(v) == first)
}

/// Leaves out or adds tiles at the end of `tiles` (each a length and the gap after it) once they
/// have been measured again: with `add_space` as many as fit in `avail` with the gaps between
/// them, at least one, otherwise the count whose lengths and gaps between them come nearest to
/// `avail`. An added tile is
/// `natural(s)` long at `s` from the run's start.
fn recount(tiles: &mut Vec<(f64, f64)>, avail: f64, add_space: bool, natural: &dyn Fn(f64) -> (f64, f64)) {
    let mut length: f64 = tiles.iter().map(|t| t.0).sum();
    let mut gaps: f64 = tiles.split_last().map_or(0.0, |(_, before)| before.iter().map(|t| t.1).sum());
    // How much of the run the tiles and the spacing between them take.
    let run = |length: f64, gaps: f64| length + gaps;
    while let [.., (_, before), (w, _)] = tiles.as_slice() {
        let (w, before) = (*w, *before);
        let (now, without) = (run(length, gaps), run(length - w, gaps - before));
        let drop = if add_space { now > avail } else { (without - avail).abs() < (now - avail).abs() };
        if !drop {
            break;
        }
        tiles.pop();
        length -= w;
        gaps -= before;
    }
    while tiles.len() < MAX_TILES {
        let last_gap = tiles.last().map_or(0.0, |t| t.1);
        let now = run(length, gaps);
        let (w, g) = natural(run(length, gaps + last_gap));
        if w.is_nan() || w <= 1e-9 {
            break;
        }
        let with = run(length + w, gaps + last_gap);
        let add = if add_space { with <= avail } else { (with - avail).abs() < (now - avail).abs() };
        if !add {
            break;
        }
        tiles.push((w, g));
        length += w;
        gaps += last_gap;
    }
}

/// A pattern brush's side tiles on the run `avail` long from `a` of `t` (`marks` as
/// [`tile_scaled`] takes them), at the scale `k(s)` at
/// arc length `s` ([`varied_tiles`]), fitted as `pb.fit` says: Stretch scales the lengths and gaps
/// to fill the run, Add Space keeps the lengths and shares out what is left between the tiles
/// (around a lone tile), and Approximate keeps both and centers the tiles on the run.
fn varied_side_tiles(
    out: &mut Budget<'_, '_>,
    t: &Track,
    pb: &PatternBrush,
    side: &(Node, Rect),
    (a, avail): (f64, f64),
    k: &dyn Fn(f64) -> f64,
    marks: &[f64],
) {
    let tw = side.1.width();
    // Each side tile and the gap after it as long as the scale at the tile's middle.
    let natural = |s: f64| {
        let w = tw * k(s + tw * k(s) / 2.0);
        (w, w * pb.spacing.max(0.0) / 100.0)
    };
    let (tiles, count) = varied_tiles(a, avail, &natural);
    let n = match pb.fit {
        PatternFit::AddSpace => count.floor(),
        PatternFit::Stretch | PatternFit::Approximate => count.round(),
    }
    .max(1.0) as usize;
    let mut tiles = tiles[..n.min(tiles.len())].to_vec();
    // How far the fit stretches the tiles and gaps, where the first tile starts, and the space
    // between tiles when the fit sets it.
    let fitted = |tiles: &[(f64, f64)]| {
        let length: f64 = tiles.iter().map(|t| t.0).sum();
        // The gaps between the tiles: after every tile but the last.
        let gaps: f64 = tiles.split_last().map_or(0.0, |(_, before)| before.iter().map(|t| t.1).sum());
        match pb.fit {
            PatternFit::Stretch => (avail / (length + gaps), 0.0, None),
            PatternFit::AddSpace if tiles.len() > 1 => (1.0, 0.0, Some(((avail - length) / (tiles.len() - 1) as f64).max(0.0))),
            PatternFit::AddSpace => (1.0, (avail - tiles.first().map_or(0.0, |t| t.0)) / 2.0, None),
            PatternFit::Approximate => (1.0, (avail - length - gaps) / 2.0, None),
        }
    };
    // The fit moves the tiles from where they were measured, so each is measured again at the
    // middle of where the fit puts it, and the fit worked out again, a few times over.
    for _ in 0..REFITS {
        let (stretch, lead, space) = fitted(&tiles);
        let mut s0 = a + lead;
        for tile in &mut tiles {
            let placed = tile.0 * stretch;
            let w = tw * k(s0 + placed / 2.0);
            s0 += placed + space.unwrap_or(tile.1 * stretch);
            *tile = (w, w * pb.spacing.max(0.0) / 100.0);
        }
        recount(&mut tiles, avail, pb.fit == PatternFit::AddSpace, &|s| natural(a + s));
    }
    let (stretch, lead, space) = fitted(&tiles);
    let mut s0 = a + lead;
    for &(w, g) in &tiles {
        let w = w * stretch;
        if !out.place(&side.0, || tile_scaled(t, side, s0, s0 + w, k, Some(marks))) {
            break;
        }
        s0 += w + space.unwrap_or(g * stretch);
    }
}

/// What a pattern brush draws at a corner: corner tile art (oriented, with its bounds), or what
/// [`CornerSource`] gives.
#[derive(Clone, Copy)]
enum Corner<'a> {
    Art(&'a (Node, Rect)),
    Source(CornerSource),
}

/// The pieces of the corner tile that `source` makes at corner `i` of `t` from `side` (oriented,
/// with its bounds) at scale `k`, and the length of path on each side of the corner they cover,
/// which is at most `room`.
///
/// At the corner, the pieces run straight along the directions the path arrives at and leaves
/// the corner in, and towards their far ends they move onto the path itself, so they meet the side
/// tiles where the path curves. The corner's diagonal is the line through the corner that halves
/// the turn, where the two offset edges of the band meet. [`CornerSource::None`] and a turn of
/// nearly 180° get no pieces.
fn auto_corner(
    t: &Track,
    i: usize,
    source: CornerSource,
    side: &(Node, Rect),
    k: f64,
    room: f64,
    width: Option<&WidthVariation<'_>>,
) -> (Vec<Node>, f64) {
    let (art, b) = side;
    let (a_dir, b_dir) = t.in_out(i);
    let (Some(&p), Some(&sc)) = (t.verts.get(i), t.cum.get(i)) else { return (vec![], 0.0) };
    let bt = a_dir + b_dir;
    if source == CornerSource::None || a_dir.dot(bt) < 1e-3 {
        return (vec![], 0.0);
    }
    let (left, right) = width.map_or((1.0, 1.0), |w| (w.sides)(sc));
    let mean = (left + right) / 2.0;
    let (tw, r) = (b.width() * k * mean, profile_height(art, *b, width.is_some_and(|w| w.profile)) * k / 2.0);
    let (x0, cy) = (b.x0, b.center().y);
    // Art point → (distance along from the left edge, offset across), in points.
    let local = move |q: Point| ((q.x - x0) * k * mean, (q.y - cy) * k);
    let cross_at = |s: f64, y: f64| {
        let (left, right) = width.map_or((1.0, 1.0), |w| (w.sides)(s));
        y * (left + right) / 2.0 + r * (right - left) / 2.0
    };
    // How far along `d` (from the corner) the diagonal is at offset `y` across `d`'s left normal.
    let diag = move |d: Vec2, y: f64| -y * normal(d).dot(bt) / d.dot(bt);
    // `u` along `d` from the corner and `y` across, moved from the straight line onto the path as
    // `u` goes from `from` to `far` (signed: negative before the corner; `from` is the corner or
    // a point between it and `far`), and the width factor there, read on the corner's side of `u`.
    let inset = TAPER_INSET * t.len();
    let mean_at = |u: f64| width.map_or(1.0, |w| w.mean(sc + u - u.signum() * inset.min(u.abs())));
    let on_path = move |d: Vec2, u: f64, y: f64, from: f64, far: f64| {
        let span = far - from;
        let w = if span.abs() > 1e-9 { ((u - from) / span).clamp(0.0, 1.0) } else { 0.0 };
        let at_corner = cross_at(sc, y);
        let on_track = cross_at(sc + u, y);
        let across = at_corner + (on_track - at_corner) * w;
        let straight = p + d * u + normal(d) * across;
        let placed = if w > 0.0 { straight.lerp(t.map(sc + u, across), w) } else { straight };
        (placed, mean + (mean_at(u) - mean) * w)
    };
    // The most the diagonal is ahead of the corner, along either direction, within the band. Each
    // source stretches the side tile along to `len` where the band is too tall for the tile to
    // reach the diagonal, so the two sides always meet on it.
    let ahead = r * left.max(right) * normal(a_dir).dot(bt).abs() / a_dir.dot(bt);
    // Before the corner, `u` in [-len, 0] maps onto [-len, diagonal]; after it, [0, len] onto
    // [diagonal, len]. Both ends stay on the diagonal when `len` is shorter than `ahead`, and the
    // points on the diagonal stay on the straight lines, where the two sides meet.
    let into = move |u: f64, y: f64, len: f64| {
        let reach = len.max(ahead);
        let e = diag(a_dir, cross_at(sc, y)).clamp(-reach, reach);
        on_path(a_dir, -len + (u + len) * (e + len) / len.max(1e-9), y, e.min(0.0), -len)
    };
    let out_of = move |u: f64, y: f64, len: f64| {
        let reach = len.max(ahead);
        let e = diag(b_dir, cross_at(sc, y)).clamp(-reach, reach);
        on_path(b_dir, e + u * (len - e) / len.max(1e-9), y, e.max(0.0), len)
    };
    let flat_tol = tolerance(b.height().max(b.width()) * k) / k;
    // The tile is squeezed along so that it covers at most `room` of the path on each side.
    let room = room.max(0.0);
    let len = tw.max(2.0 * ahead).min(match source {
        CornerSource::AutoCentered => 2.0 * room,
        CornerSource::AutoBetween => room,
        _ => room + ahead,
    });
    if len <= 1e-9 {
        return (vec![], 0.0);
    }
    let s = if tw > 1e-9 { len / tw } else { 1.0 };
    let max_du = MAX_SEG / (2.0 * k * s.max(1.0));
    let scope = MaskScope::default();
    let mut owners = MaskOwners::default();
    let outlined = width.and_then(|w| w.outlines).map(|cache| outline_profile_art(art, &|_| mean, cache, &mut owners, scope, None));
    let corner_art = outlined.as_ref().unwrap_or(art);
    let stroke_scale = if outlined.is_some() { k } else { k * mean };
    // The diagonal moves each transverse slice by a different amount. Track the width breaks
    // at the source centerline and both edges, and let adaptive fitting follow the rest.
    let warp = |f: &dyn Fn(Point) -> (Point, f64), track_span: (f64, f64), split: Option<f64>| {
        let mut breaks = Vec::new();
        if let Some(width) = width.filter(|w| w.profile) {
            let (from, to) = track_span;
            let (start, end) = if split.is_some() { (from - ahead, to + ahead) } else { (from, to) };
            let span = (sc + start, sc + end);
            let to_x = |u: f64| x0 + u * b.width() / len;
            for mark in width_marks_in_span(width.marks, span) {
                let u = mark - sc;
                if let Some(half) = split {
                    for (active, direction, edge, x_edge) in [(from < 0.0, a_dir, -half, 0.0), (to > 0.0, b_dir, half, len)] {
                        if !active {
                            continue;
                        }
                        for y in [-r, 0.0, r] {
                            let reach = half.max(ahead);
                            let diagonal = diag(direction, cross_at(sc, y)).clamp(-reach, reach);
                            let t = (u - edge) / (diagonal - edge);
                            if t > 0.0 && t < 1.0 {
                                breaks.push(to_x(x_edge - edge * t));
                            }
                        }
                    }
                } else {
                    breaks.push(to_x(u - from));
                }
            }
            if let Some(half) = split.filter(|_| from < 0.0 && to > 0.0) {
                breaks.push(to_x(half));
            }
            breaks.sort_by(f64::total_cmp);
            breaks.dedup();
        }
        let taper = |q: Point| f(q).1;
        warp_node(
            corner_art,
            &|p, _| f(p).0,
            Warp {
                flat_tol,
                max_du,
                doc_tol: flat_tol * k,
                width_scale: stroke_scale,
                breaks: &breaks,
                corners: &[],
                points: &[],
                room: 0.0,
                source_origin: t.source_origin,
                scope,
                masks: None,
                owners: Some(&owners),
                taper: outlined.is_some().then_some(&taper),
            },
        )
    };
    // Art point → (distance along from the left edge, stretched to `len`, and offset across).
    let along = move |q: Point| {
        let (x, y) = local(q);
        (x * s, y)
    };
    match source {
        CornerSource::None => (vec![], 0.0),
        CornerSource::AutoCentered => {
            let half = len / 2.0;
            let f = move |q: Point| {
                let (x, y) = along(q);
                let u = x - half;
                if u < 0.0 { into(u, y, half) } else { out_of(u, y, half) }
            };
            (warp(&f, (-half, half), Some(half)).into_iter().collect(), half)
        }
        CornerSource::AutoBetween => {
            let before = move |q: Point| {
                let (x, y) = along(q);
                into(x - len, y, len)
            };
            let after = move |q: Point| {
                let (x, y) = along(q);
                out_of(x, y, len)
            };
            (warp(&before, (-len, 0.0), Some(len)).into_iter().chain(warp(&after, (0.0, len), Some(len))).collect(), len)
        }
        CornerSource::AutoSliced | CornerSource::AutoOverlap => {
            // Each side's tile runs `ahead` past the corner.
            let far = len - ahead;
            let before = move |q: Point| {
                let (x, y) = along(q);
                on_path(a_dir, x - far, y, 0.0, -far)
            };
            let after = move |q: Point| {
                let (x, y) = along(q);
                on_path(b_dir, x - ahead, y, 0.0, far)
            };
            let (first, second) = (warp(&before, (-far, ahead), None), warp(&after, (-ahead, far), None));
            if source == CornerSource::AutoOverlap {
                return (first.into_iter().chain(second).collect(), far);
            }
            // Auto-Sliced masks each tile by the part of the outline of the box round its art
            // (strokes included), placed as the tile is, on its own side of the diagonal. A tile
            // squeezed along keeps its stroke width, so the box's margins at its ends grow by as
            // much as the tile is squeezed. A stroke that tapers is as wide at the far end as the path
            // is there, so the margin at that end grows with it.
            let vb = art.visual_bounds().unwrap_or(*b);
            let grow = 1.0 / s.min(1.0);
            let wider = |u: f64| if mean > 1e-9 { (mean_at(u) / mean).max(1.0) } else { 1.0 };
            let outline = |f: &dyn Fn(Point) -> (Point, f64), (first, last): (f64, f64)| -> Vec<Point> {
                let (x0, x1) = (b.x0 - (b.x0 - vb.x0).max(0.0) * grow * first, b.x1 + (vb.x1 - b.x1).max(0.0) * grow * last);
                let corners = [(x0, vb.y0), (x1, vb.y0), (x1, vb.y1), (x0, vb.y1), (x0, vb.y0)].map(|(x, y)| Point::new(x, y));
                let steps = (0..MASK_STEPS).map(|j| j as f64 / MASK_STEPS as f64);
                corners.windows(2).flat_map(|w| steps.clone().map(move |s| w[0].lerp(w[1], s))).map(|q| f(q).0).collect()
            };
            let first = first.and_then(|n| masked(n, &outline(&before, (wider(-far), 1.0)), p, bt));
            let second = second.and_then(|n| masked(n, &outline(&after, (1.0, wider(far))), p, -bt));
            (first.into_iter().chain(second).collect(), far)
        }
    }
}

/// `n` in a clipping group whose mask is the part of polygon `quad` on the side of the line through
/// `p` that `towards` points away from. `None` when nothing of `quad` is on that side.
fn masked(n: Node, quad: &[Point], p: Point, towards: Vec2) -> Option<Node> {
    let side = |q: Point| (q - p).dot(towards);
    let mut kept = vec![];
    for (j, &a) in quad.iter().enumerate() {
        let b = quad.get(j + 1).or(quad.first()).copied().unwrap_or(a);
        let (da, db) = (side(a), side(b));
        if da <= 0.0 {
            kept.push(a);
        }
        if (da <= 0.0) != (db <= 0.0) {
            kept.push(a.lerp(b, da / (da - db)));
        }
    }
    if kept.len() < 3 {
        return None;
    }
    let mut mask = Node::path(NodeId(0), PathData::new(vec![SubPath::polyline(&kept, true)]), Appearance::default());
    // Marked: a tile made of a clipping path keeps its own mark.
    mask.set_clipping_path(true);
    Some(Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(n)], clip: true }))
}

/// Place a start or end tile whose length is sized at its midpoint, returning how much path it uses.
fn place_end_tile(
    out: &mut Budget<'_, '_>,
    art: &(Node, Rect),
    (start, end): (f64, f64),
    is_start: bool,
    scale: &dyn Fn(f64) -> f64,
    marks: Option<&[f64]>,
    paint: impl Fn(&(Node, Rect), f64, f64) -> Option<Node>,
) -> f64 {
    let (edge, direction) = if is_start { (start, 1.0) } else { (end, -1.0) };
    let breaks: Option<Vec<f64>> = marks.map(|marks| marks.iter().map(|m| 2.0 * direction * (m - edge)).collect());
    let room = end - start;
    let length = end_tile_length(art.1.width(), room, &|w| scale(edge + direction * w / 2.0), breaks.as_deref());
    if room <= length {
        return 0.0;
    }
    let next = edge + direction * length;
    out.place(&art.0, || paint(art, edge.min(next), edge.max(next)));
    length
}

/// Half the available length on either side of a corner.
fn corner_room(corners: &[(usize, f64)], ci: usize, length: f64, closed: bool) -> f64 {
    let at = |j: usize| corners.get(j).map(|c| c.1);
    let s = at(ci).unwrap_or(0.0);
    let last = corners.len().saturating_sub(1);
    let before = match (ci.checked_sub(1).and_then(at), closed) {
        (Some(prev), _) => (s - prev) / 2.0,
        (None, true) => (s - (at(last).unwrap_or(s) - length)) / 2.0,
        (None, false) => s,
    };
    let after = match (at(ci + 1), closed) {
        (Some(next), _) => (next - s) / 2.0,
        (None, true) => (at(0).unwrap_or(s) + length - s) / 2.0,
        (None, false) => length - s,
    };
    before.min(after)
}

type WidthCollar = (f64, f64, (f64, f64));

/// Rigid corner art carries its vertex width on both arms. Blend from that width at the seam
/// back to the authored width within a fraction of the tile and at most half the shortened run.
fn width_collar(
    corner: Option<(f64, (f64, f64))>,
    (seam, sign): (f64, f64),
    (run_length, track_length): (f64, f64),
    sides: impl Fn(f64) -> (f64, f64),
) -> Option<WidthCollar> {
    let (half, width) = corner?;
    let length = (half / 4.0).min(run_length / 2.0);
    // The profile value at a step can match the corner while its limit from inside the run differs.
    let inside = seam + sign * (track_length * 1e-8).min(length / 2.0);
    let (left, right) = sides(inside);
    let step = (left - width.0).abs().max((right - width.1).abs()) > 1e-6;
    (length > 1e-9 && (width != sides(seam) || step)).then_some((seam, sign * length, width))
}

fn blend_collar_width(at: f64, (left, right): (f64, f64), collars: &[Option<WidthCollar>; 2]) -> (f64, f64) {
    for &(seam, length, (corner_left, corner_right)) in collars.iter().flatten() {
        let f = (at - seam) / length;
        if f < 1.0 {
            let f = f.max(0.0);
            return (corner_left + (left - corner_left) * f, corner_right + (right - corner_right) * f);
        }
    }
    (left, right)
}

type PatternRun = (f64, f64, Option<usize>, Option<usize>);

/// Runs between corners with their adjacent corner indices. Closed tracks wrap past the end.
fn pattern_runs(corners: &[(usize, f64)], length: f64, closed: bool) -> Vec<PatternRun> {
    let mut bounds: Vec<_> = corners.iter().map(|corner| corner.1).collect();
    let count = bounds.len();
    if bounds.is_empty() {
        vec![(0.0, length, None, None)]
    } else if closed {
        let first = bounds[0];
        bounds.push(first + length);
        bounds.windows(2).enumerate().map(|(i, pair)| (pair[0], pair[1], Some(i), Some((i + 1) % count))).collect()
    } else {
        let mut edges = vec![0.0];
        edges.extend(bounds);
        edges.push(length);
        edges.windows(2).enumerate().map(|(i, pair)| (pair[0], pair[1], i.checked_sub(1), (i < count).then_some(i))).collect()
    }
}

/// A pattern brush's tiles along `bp`. With a scale that follows the pen (its pressure, tilt,
/// bearing, rotation or wheel), the tiles are as tall as what `stroke` recorded at each point gives
/// (half way without a recording), each tile and the gap after it as long as the scale at its
/// middle, and each corner tile at the scale at its corner. The tiles come off `room`.
/// `anchors`: those of the stroke's art so far, to which the tiles add theirs.
pub(crate) fn pattern(
    pb: &PatternBrush,
    bp: &BezPath,
    weight: f64,
    stroke: &StrokeLayer,
    origin: Vec2,
    anchors: &mut usize,
    room: &mut Room<'_>,
) -> Vec<Node> {
    // The corner artwork arms point along the tile axes, as left by its flips.
    let arms = Vec2::new(if pb.flip_along { -1.0 } else { 1.0 }, if pb.flip_across { -1.0 } else { 1.0 });
    let arm_angle = arms.y.atan2(arms.x);
    let orient = |n: &Node, frame| oriented_tile(n, frame, pb.flip_along, pb.flip_across);
    let Some(side) = orient(&pb.side, pb.side_frame) else { return vec![] };
    let scale_at = |p: f64| pattern_scale_at(pb, weight, p);
    let profile = active_profile(stroke);
    let outlines = profile.filter(|p| !p.is_even()).map(|_| ProfileOutlines::default());
    let (k, varies) = if profile.is_some() { (weight * pb.scale.max(1.0) / 100.0, false) } else { pattern_scale(pb, weight, stroke) };
    let trim_individual_corners = varies || profile.is_some();
    let outer = oriented_pattern_corner(pb, true);
    let inner = oriented_pattern_corner(pb, false);
    let start = pb.start.as_ref().and_then(|n| orient(n, pb.start_frame));
    let end = pb.end.as_ref().and_then(|n| orient(n, pb.end_frame));
    let tw = side.1.width() * k;
    let gap = tw * pb.spacing.max(0.0) / 100.0;
    // Each kind of corner takes its own art, else its source, else the other kind's art.
    let outer_tile = outer.as_ref().map(Corner::Art).or(pb.outer_source.map(Corner::Source));
    let inner_tile = inner.as_ref().map(Corner::Art).or(pb.inner_source.map(Corner::Source));
    let mut out = Budget { out: vec![], anchors: *anchors, room };
    for t in tracks_at(bp, TRACK_TOL, origin) {
        let l = t.len();
        if l <= 1e-9 {
            continue;
        }
        if out.full() {
            break;
        }
        // The scale at arc length `s` of the track; on a closed track a point before its start or
        // past its end wraps round as `Track::frame` places it (its end itself keeps the scale at
        // the end), and on an open track a point past either end takes the scale at that end.
        let ks = |s: f64| {
            if !varies {
                return k;
            }
            let at = if t.closed && !(0.0..=l).contains(&s) { s.rem_euclid(l) } else { s.clamp(0.0, l) };
            scale_at(pb.scale_mode.and_then(|m| PenAt::of(stroke, at / l).control(m)).unwrap_or(0.5))
        };
        let marks = pb.scale_mode.filter(|_| varies).map(|m| pen_marks(stroke, m, l));
        let profile_marks = profile.map(|p| profile_marks(stroke, (l, t.closed), p));
        let sides = |s: f64| profile.map_or((1.0, 1.0), |p| profile_sides(stroke, t.closed, p, s / l));
        let profile_width = profile_marks.as_ref().map(|marks| WidthVariation {
            sides: &sides,
            outlines: outlines.as_ref(),
            marks,
            seam_marks: [None; 4],
            corners: &[],
            room: 0.0,
            profile: true,
            constant: profile.is_some_and(vectorcraft_doc::WidthProfile::is_even),
            extensions: [None; 2],
        });
        let corners = t.corner_positions();
        // Corner tiles, centred on the corner and turned to the bisector. The path on each side of
        // a corner is shortened by `trims` (`None`: half the widest corner tile art).
        let mut corner_half = 0.0_f64;
        let mut trims: Vec<Option<(f64, f64)>> = Vec::with_capacity(corners.len());
        let mut custom_widths = vec![None; corners.len()];
        // The path a tile made at corner `ci` may cover on each side: up to the ends of an open
        // track, and half the way to the next corner.
        for (ci, &(i, at)) in corners.iter().enumerate() {
            if out.full() {
                break;
            }
            let base_scale = ks(at);
            let (left, right) = profile_width.as_ref().map_or((1.0, 1.0), |w| (w.sides)(at));
            let kc = base_scale * (left + right) / 2.0;
            let (a, b) = t.in_out(i);
            // Turning towards the left normal puts the tile's +y side on the inside.
            let tile =
                if turns_inside(a, b) { inner_tile.or(outer.as_ref().map(Corner::Art)) } else { outer_tile.or(inner.as_ref().map(Corner::Art)) };
            let (art, bb) = match tile {
                Some(Corner::Art(tile)) => tile,
                Some(Corner::Source(source)) => {
                    if !out.start_corner(source, &side.0) {
                        break;
                    }
                    let (pieces, trim) =
                        auto_corner(&t, i, source, &side, base_scale, corner_room(&corners, ci, l, t.closed), profile_width.as_ref());
                    for n in pieces {
                        out.take(Some(n));
                    }
                    trims.push(Some((trim, trim)));
                    continue;
                }
                None => {
                    trims.push(Some((0.0, 0.0)));
                    continue;
                }
            };
            let half = bb.width() * kc / 2.0;
            if profile_width.as_ref().is_some_and(|width| !width.constant) {
                custom_widths[ci] = Some((half, (left, right)));
            }
            corner_half = corner_half.max(half);
            let sides = b - a;
            let angle = sides.y.atan2(sides.x) - arm_angle;
            // The center of the offset side bands is the intersection of their offset lines.
            // Move the corner there so its two artwork arms meet those bands.
            let bisector = crate::track::normal(a + b);
            let shift = profile_height(&side.0, side.1, profile.is_some()) * base_scale * (right - left) / 4.0;
            let corner_offset = bisector * (shift / (1.0 + a.dot(b)).max(1e-3));
            // Incoming distances point toward the corner, and outgoing distances point away.
            // Move both seams along their own run with the shifted tile.
            let extension = if profile.is_some() { corner_room(&corners, ci, l, t.closed) } else { 0.0 };
            trims.push(
                trim_individual_corners.then_some(((half - corner_offset.dot(a)).max(-extension), (half + corner_offset.dot(b)).max(-extension))),
            );
            let xf = Affine::translate(t.verts[i].to_vec2() + corner_offset)
                * Affine::rotate(angle)
                * Affine::scale(kc)
                * Affine::translate(-bb.center().to_vec2());
            out.place(art, || {
                let mut n = art.clone();
                n.transform(xf, true);
                Some(n)
            });
        }
        let trim = |c: Option<usize>| c.and_then(|c| trims.get(c).copied()).map_or((0.0, 0.0), |t| t.unwrap_or((corner_half, corner_half)));
        let runs = pattern_runs(&corners, l, t.closed);
        let nruns = runs.len();
        for (ri, (mut a, mut b, ca, cb)) in runs.into_iter().enumerate() {
            let extension = |corner: Option<usize>, at, start| {
                let (i, _) = corners[*corner.as_ref()?];
                let (incoming, outgoing) = t.in_out(i);
                Some((at, t.verts[i], if start { outgoing } else { incoming }))
            };
            let start_trim = trim(ca).1;
            let end_trim = trim(cb).0;
            let (run_start, run_end) = (a + start_trim, b - end_trim);
            // A run that its corner tiles cover needs no tile.
            if run_end - run_start > 1e-6 && out.full() {
                break;
            }
            let collar = |corner: Option<usize>, seam, sign| {
                width_collar(corner.and_then(|ci| custom_widths[ci]), (seam, sign), (run_end - run_start, t.len()), sides)
            };
            let collars = [collar(ca, run_start, 1.0), collar(cb, run_end, -1.0)];
            let [start_marks, end_marks] = collars.map(|collar| collar.map_or([None; 2], |(seam, length, _)| [Some(seam), Some(seam + length)]));
            let run_sides = |at| blend_collar_width(at, sides(at), &collars);
            let run_profile = profile_width.as_ref().map(|width| WidthVariation {
                sides: &run_sides,
                seam_marks: [start_marks[0], start_marks[1], end_marks[0], end_marks[1]],
                extensions: [
                    (start_trim < 0.0).then(|| extension(ca, a, true)).flatten(),
                    (end_trim < 0.0).then(|| extension(cb, b, false)).flatten(),
                ],
                ..*width
            });
            // Use the tangent of this run, rather than bending its extension round the corner.
            let tile = |tile_art: &(Node, Rect), from, to, scale| {
                pattern_tile(&t, tile_art, (from, to), scale, run_profile.as_ref(), (&ks, marks.as_deref()))
            };
            a += start_trim;
            b -= end_trim;
            let ends = (!t.closed, ri == 0, ri + 1 == nruns);
            if let (true, true, Some(st)) = (ends.0, ends.1, &start) {
                a += place_end_tile(&mut out, st, (a, b), true, &ks, marks.as_deref(), |tile_art, from, to| tile(tile_art, from, to, k));
            }
            if let (true, true, Some(en)) = (ends.0, ends.2, &end) {
                b -= place_end_tile(&mut out, en, (a, b), false, &ks, marks.as_deref(), |tile_art, from, to| tile(tile_art, from, to, k));
            }
            let avail = b - a;
            if avail <= 1e-6 || out.full() {
                continue;
            }
            if let Some(marks) = &marks {
                varied_side_tiles(&mut out, &t, pb, &side, (a, avail), &ks, marks);
                continue;
            }
            let unit = tw + gap;
            match pb.fit {
                PatternFit::Stretch => {
                    let n = ((avail + gap) / unit).round().max(1.0) as usize;
                    let f = avail / (n as f64 * tw + (n as f64 - 1.0).max(0.0) * gap);
                    let (w, g) = (tw * f, gap * f);
                    for i in 0..n.min(20000) {
                        let s0 = a + i as f64 * (w + g);
                        if !out.place(&side.0, || tile(&side, s0, s0 + w, k)) {
                            break;
                        }
                    }
                }
                PatternFit::AddSpace => {
                    let n = ((avail + gap) / unit).floor().max(1.0) as usize;
                    let g = if n > 1 { (avail - n as f64 * tw) / (n as f64 - 1.0) } else { 0.0 };
                    let lead = if n == 1 { (avail - tw) / 2.0 } else { 0.0 };
                    for i in 0..n.min(20000) {
                        let s0 = a + lead + i as f64 * (tw + g.max(0.0));
                        if !out.place(&side.0, || tile(&side, s0, s0 + tw, k)) {
                            break;
                        }
                    }
                }
                PatternFit::Approximate => {
                    let n = ((avail + gap) / unit).round().max(1.0) as usize;
                    let used = n as f64 * tw + (n as f64 - 1.0) * gap;
                    let lead = (avail - used) / 2.0;
                    for i in 0..n.min(20000) {
                        let s0 = a + lead + i as f64 * unit;
                        if !out.place(&side.0, || tile(&side, s0, s0 + tw, k)) {
                            break;
                        }
                    }
                }
            }
        }
    }
    *anchors = out.anchors;
    out.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::track::tracks;

    /// #3926 review: the five by five grid cannot promise a run is straight, only that it looks
    /// straight where it was asked. A zigzag whose vertices land on the sample positions is
    /// invisible to it: every sample sits on a y = 0 vertex whose blended tangent is flat, so all
    /// 25 points agree with the affine exactly, while the art between them is thrown 4 pt off.
    ///
    /// This is why the gate is `Track::is_straight` and the grid is only a second opinion.
    #[test]
    fn a_bend_shorter_than_the_sample_grid_is_still_a_bend() {
        // Half-period 20 pt, amplitude 4 pt. The 11.3 degree turn is under `CORNER_DEG`, so the
        // vertices are not corners and their tangents blend flat, which is what hides them.
        let (d, a) = (20.0, 4.0);
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        for i in 1..=16 {
            bp.line_to((d * i as f64, if i % 2 == 1 { a } else { 0.0 }));
        }
        let t = tracks(&bp, 0.01).remove(0);
        assert_eq!(t.corner.iter().filter(|c| **c).count(), 0, "no vertex is a corner, so every tangent is blended");

        // A span over four full periods, held clear of both ends so no sample hits the
        // extrapolation branch: the five samples land on vertices 4, 6, 8, 10 and 12, all at y = 0.
        let seglen = (d * d + a * a).sqrt();
        let (s0, s1) = (4.0 * seglen, 12.0 * seglen);
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let along = AlongMap::linear(b.width(), s0, s1);
        let (cy, x0, cross) = (b.center().y, b.x0, 1.0);
        let f = |p: Point| t.map(along.at(p.x - x0), (p.y - cy) * cross);
        let scale = along.max_scale().max(cross.abs()).max(1e-6);
        let flat_tol = tolerance(b.height().max(b.width()) * scale) / scale;

        // The grid is satisfied, and it should not be.
        let fit = affine_fit(&f, b, flat_tol.max(1e-9)).expect("the sampled check accepts this bend");

        // How wrong it is: an art x landing on a peak of the zigzag, which no sample reaches.
        let peak_x = x0 + (5.0 * seglen - s0) / (s1 - s0) * b.width();
        let at_peak = Point::new(peak_x, cy);
        let off = (f(at_peak) - fit * at_peak).hypot();
        assert!(
            off > 3.0 && off > flat_tol * 20.0,
            "the affine the grid approved is {off:.3} pt out at the peak, against a {flat_tol:.4} pt tolerance"
        );

        // Reading the track instead refuses it, and still admits the straight run it is made of.
        assert!(!t.is_straight(s0, s1), "a bend between the samples is still a bend");
        let straight = tracks(
            &{
                let mut bp = BezPath::new();
                bp.move_to((0.0, 0.0));
                bp.line_to((320.0, 0.0));
                bp
            },
            0.01,
        )
        .remove(0);
        assert!(straight.is_straight(s0, s1), "and the same span of an actually straight track is straight");

        // End to end through `bend`: the aliased bend is subdivided, the straight run keeps its
        // curves. This is the gate itself, not the two predicates it is made of.
        let anchors = |n: &Node| match &n.kind {
            NodeKind::Path { path, .. } => path.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>(),
            _ => 0,
        };
        let circle = Node::path(
            vectorcraft_doc::NodeId(0),
            craft_geom::shapes::ellipse(b),
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
        );
        assert_eq!(anchors(&circle), 4, "the art is a 4-anchor circle to begin with");
        let bent = bend(&t, &circle, b, along, cross).expect("the zigzag still draws something");
        assert!(anchors(&bent) > 8, "the aliased bend is subdivided, not affine-mapped: {} anchors", anchors(&bent));
        let moved = bend(&straight, &circle, b, along, cross).expect("the straight run still draws something");
        assert_eq!(anchors(&moved), 4, "the straight run keeps the tile's curves");
    }

    /// A 4-anchor circle tile filling `b`.
    fn circle_tile(b: Rect) -> Node {
        Node::path(
            NodeId(0),
            craft_geom::shapes::ellipse(b),
            Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0),
        )
    }

    /// `per` points along each segment of `sp`, through `f`.
    fn traced(sp: &SubPath, f: &dyn Fn(Point) -> Point, per: usize) -> Vec<Point> {
        (0..sp.segment_count())
            .flat_map(|i| {
                let c = sp.segment(i);
                (0..per).map(move |j| f(c.eval(j as f64 / per as f64)))
            })
            .collect()
    }

    /// How far apart two closed outlines get (Hausdorff distance, each taken as a polygon).
    fn apart(a: &[Point], b: &[Point]) -> f64 {
        let to = |q: Point, pts: &[Point]| {
            pts.iter()
                .zip(pts.iter().cycle().skip(1))
                .map(|(&a, &b)| {
                    let ab = b - a;
                    let t = ((q - a).dot(ab) / ab.hypot2().max(1e-18)).clamp(0.0, 1.0);
                    q.distance(a + ab * t)
                })
                .fold(f64::MAX, f64::min)
        };
        let one_way = |a: &[Point], b: &[Point]| a.iter().map(|&q| to(q, b)).fold(0.0, f64::max);
        one_way(a, b).max(one_way(b, a))
    }

    /// A warp at one tolerance with no breaks.
    fn plain(tol: f64, max_du: f64) -> Warp<'static> {
        Warp {
            flat_tol: tol,
            max_du,
            doc_tol: tol,
            width_scale: 1.0,
            breaks: &[],
            corners: &[],
            points: &[],
            room: 0.0,
            source_origin: Vec2::ZERO,
            scope: MaskScope::default(),
            masks: None,
            owners: None,
            taper: None,
        }
    }

    /// Art that can only be drawn as chords gets its point at a corner of the path too, on the
    /// closing side of its outline as well, where the next point is the outline's first.
    #[test]
    fn chords_run_to_a_point_at_a_corner() {
        let mut bp = BezPath::new();
        bp.move_to((-5.0, 0.0));
        bp.line_to((0.0, 0.0));
        bp.line_to((0.0, -5.0));
        let t = tracks(&bp, 0.05).remove(0);
        let f = |p: Point, part: usize| t.map_between(p.x, p.y, if part == 0 { (0, 1) } else { (1, 2) });
        let outline = SubPath::polyline(&[(0.0, 2.0), (0.0, -2.0), (10.0, -2.0), (10.0, 2.0)].map(Point::from), true);
        let warp = Warp { breaks: &[5.0], corners: &[5.0], points: &[t.corner_point(1)], room: 24.0, ..plain(0.25, 100.0) };
        let chords: Vec<Point> =
            mapped_chords(&densified(&outline, warp).expect("the outline flattens"), &f, true, warp).into_iter().map(|(_, q)| q).collect();
        assert!(chords.iter().any(|p| p.distance(Point::new(2.0, 2.0)) < 1e-6), "the outer edges meet at (2, 2): {chords:?}");
    }

    /// #3926: on a bend the tile is fitted with cubics instead of flattened into chords. A circle
    /// tile bent round a circle stays a handful of smooth curves, closer to the bent art than the
    /// chords were, in a small fraction of their anchors.
    #[test]
    fn a_circle_tile_bent_round_a_circle_stays_a_few_curves() {
        let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
        let t = tracks(&round, 0.05).remove(0);
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let along = AlongMap::linear(b.width(), 100.0, 140.0);
        let tile = circle_tile(b);
        let NodeKind::Path { path: art, .. } = &tile.kind else { panic!("the tile is a path") };
        let art = &art.subpaths[0];

        let bent = bend(&t, &tile, b, along, 1.0).expect("the tile is drawn");
        let NodeKind::Path { path, .. } = &bent.kind else { panic!("a bent path is a path") };
        assert_eq!(path.subpaths.len(), 1);
        let sp = &path.subpaths[0];
        assert!(sp.closed, "still a closed outline");
        let n = sp.anchors.len();
        assert!((4..=16).contains(&n), "a few anchors, the tile's own four among them: {n}");
        assert!(sp.anchors.iter().all(|a| a.has_in() && a.has_out()), "every anchor keeps both handles");
        assert!(sp.anchors.first().map(|a| a.p) != sp.anchors.last().map(|a| a.p), "closed without a duplicate anchor");

        // The same map `bend` uses, at scale 1, and the tolerance it fits to.
        let (cy, x0) = (b.center().y, b.x0);
        let f = |p: Point| t.map(along.at(p.x - x0), p.y - cy);
        let tol = tolerance(b.height().max(b.width()));
        let exact = traced(art, &f, 1000);
        let chords: Vec<Point> = densified(art, plain(tol, MAX_SEG)).expect("the tile flattens").into_iter().map(|(p, _)| f(p)).collect();
        let curves = traced(sp, &|p| p, 200);
        let (e_curves, e_chords) = (apart(&curves, &exact), apart(&chords, &exact));
        // Checked at eight points a piece, so a little room between them.
        assert!(e_curves <= fit_tol(tol) * 1.5, "the curves follow the bent art within {}: {e_curves:.4}", fit_tol(tol));
        assert!(e_curves < e_chords, "closer than the chords were: {e_curves:.4} against {e_chords:.4}");
        assert!(chords.len() >= 4 * n, "far fewer anchors than the {} chords took: {n}", chords.len());
    }

    /// Fitting is bounded however badly the map behaves: where it gives points that are not finite
    /// the tile falls back to chords with those points left out (or to nothing), and where it never
    /// fits (a map that jumps everywhere) the halving stops at its depth and anchor count. Either
    /// way the call comes back with finite geometry, having called the map a bounded number of
    /// times.
    #[test]
    fn a_map_that_misbehaves_still_returns_promptly_and_finite() {
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let tile = circle_tile(b);
        // Each piece the fitting tries reads its two ends, the derivatives there and the checks
        // between them. Fitted pieces are at most the chords, so the halving tries at most twice
        // as many pieces plus those on the way down to the one that gives up. The chord route
        // maps each chord point once more.
        let NodeKind::Path { path, .. } = &tile.kind else { panic!("the tile is a path") };
        let allowed: usize = path
            .subpaths
            .iter()
            .filter_map(|sp| densified(sp, plain(0.25, 1.5)))
            .map(|dense| 1 + (FIT_CHECKS + 3) * (2 * dense.len() + FIT_DEPTH as usize + 1) + dense.len())
            .sum();
        let finite = |n: &Node| match &n.kind {
            NodeKind::Path { path, .. } => {
                path.subpaths.iter().flat_map(|s| &s.anchors).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite())
            }
            _ => false,
        };
        let maps: [&dyn Fn(Point) -> Point; 4] = [
            &|p| if p.x > 25.0 { Point::new(f64::NAN, p.y) } else { p },
            &|p| if p.y > 10.0 { Point::new(f64::INFINITY, p.y) } else { p + Vec2::new(p.x.sin(), 0.0) },
            &|p| Point::new(p.x, p.y + if (p.x * 1e3).sin() > 0.0 { 5.0 } else { 0.0 }),
            &|_| Point::new(f64::NAN, f64::NAN),
        ];
        for (i, f) in maps.iter().enumerate() {
            // Past the allowance the map places nothing, so a warp that keeps calling it stops.
            let calls = std::cell::Cell::new(0usize);
            let counted = |p: Point, _| {
                calls.set(calls.get() + 1);
                if calls.get() > allowed { Point::new(f64::NAN, f64::NAN) } else { f(p) }
            };
            let out = warp_node(&tile, &counted, plain(0.25, 1.5));
            assert!(calls.get() <= allowed, "map {i} was called {} times, {allowed} allowed", calls.get());
            match (i, &out) {
                (3, out) => assert!(out.is_none(), "a map that places nothing draws nothing"),
                (_, Some(n)) => assert!(finite(n), "map {i} drew non-finite geometry"),
                (_, None) => panic!("map {i} places most points, so something is drawn"),
            }
        }
    }

    /// A width that varies as `sides` along the path, from a width profile when `outlines` is given
    /// and from the pen otherwise.
    fn pen<'a>(sides: &'a dyn Fn(f64) -> (f64, f64), outlines: Option<&'a ProfileOutlines>) -> WidthVariation<'a> {
        let profile = outlines.is_some();
        WidthVariation {
            sides,
            outlines,
            marks: &[],
            seam_marks: [None; 4],
            corners: &[],
            room: 0.0,
            profile,
            constant: false,
            extensions: [None; 2],
        }
    }

    /// A linked opacity mask on brush art bends and widens with the art, on a bent run and on a
    /// straight one, so a mask drawn over the art still covers it. An unlinked mask stays put.
    #[test]
    fn a_linked_opacity_mask_bends_with_the_art() {
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let stroked = |id: u64| {
            Node::path(
                NodeId(id),
                craft_geom::shapes::ellipse(b),
                Appearance::basic(
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK),
                    2.0,
                ),
            )
        };
        let masked = |linked: bool| {
            let mut n = stroked(0);
            let mut mask = vectorcraft_doc::OpacityMask::new(stroked(1), true);
            mask.linked = linked;
            n.extras_mut().mask = Some(Box::new(mask));
            n
        };
        let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
        let bent_track = tracks(&round, 0.05).remove(0);
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((320.0, 0.0));
        let straight_track = tracks(&line, 0.01).remove(0);
        let along = AlongMap::linear(b.width(), 100.0, 140.0);
        for (name, t) in [("bent", &bent_track), ("straight", &straight_track)] {
            let out = bend(t, &masked(true), b, along, 2.0).expect("the art is drawn");
            let mask = out.extras().mask.as_ref().expect("the mask is kept");
            assert_eq!(mask.art.kind, out.kind, "{name} run: the mask's art bends with the art it was drawn over");
            assert_eq!(mask.art.appearance, out.appearance, "{name} run: the mask's strokes widen with the art's");

            let out = bend(t, &masked(false), b, along, 2.0).expect("the art is drawn");
            let mask = out.extras().mask.as_ref().expect("the mask is kept");
            assert_eq!(*mask.art, stroked(1), "{name} run: an unlinked mask stays where it was");

            let out = bend_widened(
                t,
                &masked(true),
                b,
                along,
                2.0,
                &WidthVariation {
                    sides: &|_| (0.5, 0.5),
                    outlines: None,
                    marks: &[],
                    seam_marks: [None; 4],
                    corners: &[],
                    room: 0.0,
                    profile: false,
                    constant: false,
                    extensions: [None; 2],
                },
            )
            .expect("the art is drawn");
            let mask = out.extras().mask.as_ref().expect("the mask is kept");
            assert_eq!(mask.art.kind, out.kind, "{name} run, widened: the mask's art bends with the art");
            assert_eq!(mask.art.appearance, out.appearance, "{name} run, widened: the mask's strokes narrow with the art's");

            // In a graph, a copy of a design takes its unlinked masks along; outside one it does not.
            for in_graph in [true, false] {
                let mut copy = masked(false);
                copy.extras_mut().graph_design_art = true;
                let mut graph = Node::group(NodeId(2), vec![Arc::new(copy)]);
                graph.extras_mut().graph = in_graph.then(Default::default);
                let outlines = ProfileOutlines::default();
                let widened = |outlines| bend_widened(t, &graph, b, along, 2.0, &pen(&|_| (0.5, 0.5), outlines));
                for (how, out) in [("bent", bend(t, &graph, b, along, 2.0)), ("widened", widened(None)), ("profiled", widened(Some(&outlines)))] {
                    let out = out.expect("the graph is drawn");
                    let copy = &out.children().expect("a group")[0];
                    let mask = copy.extras().mask.as_ref().expect("the mask is kept");
                    let what = format!("{name} run, {how}, in a graph: {in_graph}");
                    assert!(!mask.linked, "{what}: the mask stays unlinked");
                    if in_graph {
                        assert_eq!((&mask.art.kind, &mask.art.appearance), (&copy.kind, &copy.appearance), "{what}: the mask follows the copy");
                    } else {
                        assert_eq!(*mask.art, stroked(1), "{what}: the mask stays");
                    }
                }
            }

            let group = Node::new(NodeId(2), NodeKind::Group { children: vec![Arc::new(masked(true))], clip: false });
            for art in [masked(true), group] {
                let outlines = ProfileOutlines::default();
                let width = WidthVariation {
                    sides: &|s| (s / 100.0, s / 100.0),
                    outlines: Some(&outlines),
                    marks: &[],
                    seam_marks: [None; 4],
                    corners: &[],
                    room: 0.0,
                    profile: true,
                    constant: false,
                    extensions: [None; 2],
                };
                let out = bend_widened(t, &art, b, along, 2.0, &width).expect("the art is drawn");
                let drawn = if out.extras().mask.is_some() { &out } else { &*out.children().expect("the group is kept")[0] };
                let mask = drawn.extras().mask.as_ref().expect("the mask is kept");
                assert_eq!(mask.art.kind, drawn.kind, "{name} run, profiled: the mask's strokes taper with the art's");
            }
        }
        assert_eq!(anchors_of(&masked(true)), 8, "the anchor budget counts the mask's art");
    }

    /// An image in a mask's art stays drawn where the bend folds at its center, and a symbol
    /// instance there, whose bounds need the document, is placed by the object that the mask is on.
    #[test]
    fn a_masks_image_survives_a_fold_and_its_symbol_goes_with_the_masked_object() {
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let placed = |art: Node, f: &dyn Fn(Point) -> Point| {
            let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(b), Appearance::default());
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            let warp = Warp { width_scale: 2.0, ..plain(0.25, 1.5) };
            let out = warp_node(&n, &|p, _| f(p), warp).expect("the art is drawn");
            (*out.extras().mask.as_deref().expect("the mask is kept").art).clone()
        };
        let image = vectorcraft_doc::ImageObject {
            key: "k".into(),
            width: 40,
            height: 40,
            xf: Affine::translate((0.0, -20.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let out = placed(Node::new(NodeId(2), NodeKind::Image(Box::new(image))), &|p| Point::new(100.0 + (p.x - 20.0).abs(), p.y));
        let want = Rect::new(60.0, -40.0, 140.0, 40.0);
        assert_eq!(out.geometric_bounds(), Some(want), "the image is moved to the fold and scaled as strokes are");

        let xf = Affine::translate((-500.0, 0.0));
        let symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf });
        let out = placed(symbol, &|p| if p.x < 0.0 { Point::new(p.x, p.y + 1000.0) } else { Point::new(p.x + 7.0, p.y) });
        let NodeKind::SymbolInstance { xf: got, .. } = out.kind else { panic!("the mask keeps its symbol instance") };
        let origin = got * Point::ORIGIN;
        assert!(origin.distance(Point::new(-493.0, 0.0)) < 1e-9, "the instance moves as the masked object does, got {origin:?}");
    }

    /// The points an object holds beside the anchors of a path: the bytes of its type with the anchors
    /// of its frame, its path and what it wraps round, the anchors of a blend's spine, and the points
    /// or the path of an envelope.
    #[test]
    fn held_points_count_type_blends_and_envelopes() {
        use vectorcraft_doc::{BlendSpec, TextObject, TextWrap, WrapShape};
        // Four and three anchors.
        let square = || craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let bent = || PathData::single(SubPath::polyline(&[Point::ZERO, Point::new(5.0, 5.0), Point::new(10.0, 0.0)], false));
        let text = |kind: TextKind, wraps: usize| {
            let wrap = vec![WrapShape { path: bent(), member_ends: vec![], wrap: TextWrap::default() }; wraps];
            NodeKind::Text(Box::new(TextObject { kind, wrap, ..TextObject::point(Point::ZERO, "Ag", Default::default()) }))
        };
        let envelope = |kind: EnvelopeKind| NodeKind::Envelope {
            content: vec![],
            kind: Box::new(kind),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        let spine = BlendSpec { spine: Some(bent()), ..Default::default() };
        let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        for (what, kind, points) in [
            ("point type", text(TextKind::Point, 0), 2),
            ("area type", text(TextKind::Area { frame: square() }, 0), 6),
            ("area type round two objects", text(TextKind::Area { frame: square() }, 2), 12),
            ("type on a path", text(TextKind::OnPath { path: bent(), start: 0.0, end: None }, 0), 5),
            ("blend", NodeKind::Blend { children: vec![], spec: Default::default() }, 0),
            ("blend along a spine", NodeKind::Blend { children: vec![], spec: Box::new(spine) }, 3),
            ("warp", envelope(arc), 0),
            ("mesh envelope", envelope(EnvelopeKind::Mesh { rows: 1, cols: 1, points: vec![Point::ZERO; 4], handles: vec![] }), 4),
            ("top object envelope", envelope(EnvelopeKind::TopObject { path: bent(), corners: None, axes: None }), 3),
        ] {
            assert_eq!(held_points(&Node::new(NodeId(1), kind)), points, "{what}");
        }
    }

    /// The strokes of what an envelope, blend, Repeat or Intertwine object in a mask's art holds, of
    /// a type path and of a symbol's art scale as the art's own strokes do, on a straight, a bent and
    /// a widened run, by a pen or a width profile, which outlines the art's own stroke. An unlinked
    /// mask in an envelope there keeps its strokes.
    #[test]
    fn strokes_held_in_the_art_of_a_mask_scale_as_the_arts_do() {
        use vectorcraft_doc::{EnvelopeKind, OpacityMask, RepeatKind, RepeatSpec, TextObject};
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let ink = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let stroke = || Appearance::basic(vectorcraft_color::Paint::None, ink.clone(), 2.0);
        let stroked = |id: u64| Node::path(NodeId(id), craft_geom::shapes::rectangle(b), stroke());
        let masked = |n: Node, art: Node, linked: bool| {
            let mut mask = OpacityMask::new(art, true);
            mask.linked = linked;
            n.with_mask(Some(Box::new(mask)))
        };
        let held = |linked: bool| vec![Arc::new(masked(stroked(3), stroked(4), linked))];
        let envelope = |linked: bool| NodeKind::Envelope {
            content: held(linked),
            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Default::default(),
        };
        let radial =
            RepeatKind::Radial { instances: 2, radius: 5.0, center: Point::ORIGIN, reverse_overlap: false, start_angle: 0.0, end_angle: 360.0 };
        let mut text = TextObject::point(b.center(), "a", Default::default());
        text.type_path_paint = Some(Box::new(stroke()));
        // How many strokes of each scale, and how many after them keep their width.
        let kinds = [
            ("envelope", envelope(true), 2, 0),
            ("envelope with an unlinked mask", envelope(false), 1, 1),
            ("blend", NodeKind::Blend { children: held(true), spec: Default::default() }, 2, 0),
            ("repeat", NodeKind::Repeat(RepeatSpec { kind: radial, source: held(true) }), 2, 0),
            ("intertwine", NodeKind::Intertwine { children: held(true) }, 2, 0),
            ("type path", NodeKind::Text(Box::new(text)), 1, 0),
            ("symbol", NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::translate((-500.0, 0.0)) }, 1, 0),
        ];
        let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((320.0, 0.0));
        let along = AlongMap::linear(b.width(), 100.0, 140.0);
        // The instance's own box is before the start of the run, where the pen would be lighter.
        let widen = |s: f64| if s < 0.0 { (0.25, 0.25) } else { (0.75, 0.75) };
        for (name, t) in [("bent", tracks(&round, 0.05).remove(0)), ("straight", tracks(&line, 0.01).remove(0))] {
            for (what, kind, scaled, kept) in &kinds {
                let art = masked(stroked(1), Node::new(NodeId(2), kind.clone()), true);
                let outlines = ProfileOutlines::default();
                let widened = |outlines| bend_widened(&t, &art, b, along, 2.0, &pen(&widen, outlines));
                let runs = [
                    ("placed", Some(2.0), 2.0, bend(&t, &art, b, along, 2.0)),
                    ("widened", Some(1.5), 1.5, widened(None)),
                    ("profiled", None, 1.5, widened(Some(&outlines))),
                ];
                for (how, own, k, out) in runs {
                    let out = out.expect("the art is drawn");
                    let width = |a: &Appearance| a.stroke().map(|s| s.width / 2.0);
                    assert_eq!(width(&out.appearance), own, "{what}, {name} run, {how}: the art's own stroke");
                    let mut factors = vec![];
                    vectorcraft_doc::swatches::walk_with_masks(&out.extras().mask.as_deref().expect("the mask is kept").art, &mut |n| {
                        factors.extend(width(&n.appearance));
                        match &n.kind {
                            NodeKind::Text(t) => factors.extend(t.type_path_paint.as_deref().and_then(width)),
                            NodeKind::SymbolInstance { .. } => factors.push(n.art_stroke_scale()),
                            _ => {}
                        }
                    });
                    let want = [vec![k; *scaled], vec![1.0; *kept]].concat();
                    assert_eq!(factors, want, "{what}, {name} run, {how}: the strokes it holds");
                }
            }
        }
    }

    /// An even width profile outlines the art's strokes, which moves the center of art with uneven
    /// ones. A symbol instance in its mask still goes where an even pen puts it, and a clipping path
    /// and its mask take the widths that the pen gives them.
    #[test]
    fn a_width_profile_places_the_art_of_masks_as_the_pen_does() {
        let ink = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let path = |id: u64, r: Rect, width: f64| {
            let look = Appearance::basic(vectorcraft_color::Paint::None, ink.clone(), width);
            Node::path(NodeId(id), craft_geom::shapes::rectangle(r), look)
        };
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let left = path(1, Rect::new(0.0, -20.0, 10.0, 20.0), 2.0);
        let right = path(2, Rect::new(30.0, -20.0, 40.0, 20.0), 20.0);
        let symbol = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: "s".into(), xf: Affine::IDENTITY });
        let mask = |art: Node| Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        let uneven = Node::group(NodeId(4), vec![Arc::new(left), Arc::new(right.clone())]).with_mask(mask(symbol));
        let mut clip = path(5, b, 4.0).with_mask(mask(path(6, b, 6.0)));
        clip.set_clipping_path(true);
        let clipped = Node::new(NodeId(7), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(right)], clip: true });

        let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
        let t = tracks(&round, 0.05).remove(0);
        let along = AlongMap::linear(b.width(), 100.0, 140.0);
        let outlines = ProfileOutlines::default();
        let widened = |art: &Node, outlines| bend_widened(&t, art, b, along, 2.0, &pen(&|_| (0.5, 0.5), outlines)).expect("the art is drawn");
        let placed = |n: Node| match n.extras().mask.as_deref().expect("the mask is kept").art.kind {
            NodeKind::SymbolInstance { xf, .. } => xf,
            _ => panic!("the mask keeps its symbol instance"),
        };
        let profiled = widened(&uneven, Some(&outlines));
        let outlined: Vec<bool> = profiled.children().expect("a group").iter().map(|c| c.children().is_some()).collect();
        assert_eq!(outlined, [true, true], "the profile outlines the strokes");
        assert_eq!(placed(profiled), placed(widened(&uneven, None)), "the instance goes with the art as it was");
        let clip = |n: Node| n.children().expect("a group")[0].clone();
        assert_eq!(clip(widened(&clipped, Some(&outlines))), clip(widened(&clipped, None)), "the clipping path and its mask");
    }

    /// An image in a mask's art can't bend. On a straight run it takes the art's transform, and on a
    /// bent or widened one it is placed as the run runs at its center, a linked mask's and a design
    /// copy's in a graph alike. An image in the art itself is still left out.
    #[test]
    fn an_image_in_the_art_of_a_mask_is_placed_with_the_art() {
        let b = Rect::new(0.0, -20.0, 40.0, 20.0);
        let image = |id: u64| {
            let im = vectorcraft_doc::ImageObject {
                key: "k".into(),
                width: 40,
                height: 40,
                xf: Affine::translate((0.0, -20.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            Node::new(NodeId(id), NodeKind::Image(Box::new(im)))
        };
        let art = |linked: bool, grouped: bool| {
            let mut n = Node::path(NodeId(1), craft_geom::shapes::rectangle(b), Appearance::default());
            let mask = if grouped { Node::group(NodeId(3), vec![Arc::new(image(2))]) } else { image(2) };
            let mut mask = vectorcraft_doc::OpacityMask::new(mask, true);
            mask.linked = linked;
            n.extras_mut().mask = Some(Box::new(mask));
            n.extras_mut().graph_design_art = !linked;
            let mut graph = Node::group(NodeId(4), vec![Arc::new(n), Arc::new(image(5))]);
            graph.extras_mut().graph = (!linked).then(Default::default);
            graph
        };
        let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 400.0, 400.0)).to_bezpath();
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((320.0, 0.0));
        let along = AlongMap::linear(b.width(), 100.0, 140.0);
        for (name, t) in [("bent", tracks(&round, 0.05).remove(0)), ("straight", tracks(&line, 0.01).remove(0))] {
            for (linked, grouped) in [(true, false), (true, true), (false, false), (false, true)] {
                let art = art(linked, grouped);
                let outlines = ProfileOutlines::default();
                let widened = |outlines| bend_widened(&t, &art, b, along, 2.0, &pen(&|_| (0.5, 0.5), outlines));
                let runs =
                    [("placed", 2.0, bend(&t, &art, b, along, 2.0)), ("widened", 1.0, widened(None)), ("profiled", 1.0, widened(Some(&outlines)))];
                for (how, across, out) in runs {
                    let what = format!("{name} run, {how}, linked: {linked}, grouped: {grouped}");
                    let out = out.expect("the art is drawn");
                    let [n] = out.children().expect("a group").as_slice() else { panic!("{what}: an image in the art is left out") };
                    let mask = n.extras().mask.as_deref().expect("the mask is kept");
                    let mut placed = vec![];
                    vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |n| {
                        if let NodeKind::Image(im) = &n.kind {
                            placed.push(im.xf);
                        }
                    });
                    let [xf] = placed.as_slice() else { panic!("{what}: the mask keeps its image, got {}", placed.len()) };
                    let center = *xf * Point::new(20.0, 20.0);
                    let want = t.map(120.0, 0.0);
                    assert!(center.distance(want) < 1e-6, "{what}: the image is centered on the run at {want:?}, got {center:?}");
                    let (ahead, side) = (*xf * Point::new(40.0, 20.0) - center, *xf * Point::new(20.0, 40.0) - center);
                    assert!((ahead.hypot() - 20.0).abs() < 0.1, "{what}: as long as the run it covers, got {}", ahead.hypot());
                    assert!((side.hypot() - 20.0 * across).abs() < 0.1, "{what}: scaled across, got {}", side.hypot());
                    assert!(ahead.normalize().dot(t.map(121.0, 0.0) - t.map(119.0, 0.0)) > 1.99, "{what}: turned as the run is");
                }
            }
        }
    }
}
