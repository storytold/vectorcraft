//! Hatch fills other than solid: a pattern hatch's line families clipped to its boundary and cut
//! into their dashes, and a gradient hatch's colors and placement. Both work in the hatch's own
//! plane (its object coordinate system), where the boundary and the pattern lines are given.

use craft_geom::{Affine, Point, Vec2};
use kurbo::{BezPath, PathEl};
use vectorcraft_color::{GradientGeom, GradientKind};
use vectorcraft_doc::source::Chunks;

use craft_dxf::model::{self, PatternLine};

use super::entity::Col;
use super::reader::aci_paper;

/// The most dashes and dots one pattern hatch draws.
pub(crate) const MAX_PIECES: usize = 20_000;
/// The most boundary edges a pattern hatch is clipped against, once its curves are flattened.
const MAX_EDGES: usize = 200_000;
/// The most work one pattern hatch does: each pattern line drawn costs one step per boundary
/// edge, and each dash, gap or dot looked at one more.
const MAX_WORK: usize = 20_000_000;
/// The most dashes and dots all pattern hatches of one chunk of a drawing draw together.
pub(crate) const MAX_TOTAL_PIECES: usize = if cfg!(test) { 1_000 } else { 2_000_000 };
/// The most clipping and dash steps all pattern hatches of one chunk of a drawing take together.
pub(crate) const MAX_TOTAL_WORK: usize = if cfg!(test) { 200_000 } else { 200_000_000 };
/// How far flattened boundary curves may stray, as a fraction of their loop's larger side.
const FLATNESS: f64 = 1e-4;
/// Spans, line spacings and dash periods shorter than this many units of the last place of their
/// coordinates count as none.
const LOCAL_TINY: f64 = 64.0 * f64::EPSILON;

/// Why a pattern hatch is not drawn as its pattern.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum NoPattern {
    /// The hatch holds no pattern lines.
    Undefined,
    /// Drawing it would take more than [`MAX_PIECES`] pieces, [`MAX_EDGES`] boundary edges or
    /// [`MAX_WORK`] steps.
    TooDense,
    /// The drawing reaches its total piece limit.
    DrawingPieces,
    /// The drawing reaches its total work limit.
    DrawingWork,
}

/// The remaining pattern budget; discarded patterns also use it.
pub(crate) struct Budget {
    pieces: usize,
    work: usize,
    stopped: Option<NoPattern>,
}

impl Default for Budget {
    fn default() -> Self {
        Self::of(Chunks::default())
    }
}

impl Budget {
    /// The budget of a drawing read in `chunks`.
    pub fn of(chunks: Chunks) -> Self {
        Self { pieces: chunks.count(MAX_TOTAL_PIECES), work: chunks.count(MAX_TOTAL_WORK), stopped: None }
    }

    /// How many dashes and dots the hatches of a drawing read in `chunks` made so far.
    pub fn pieces_made(&self, chunks: Chunks) -> usize {
        chunks.count(MAX_TOTAL_PIECES).saturating_sub(self.pieces)
    }

    /// Whether the hatches made more dashes so far than one chunk of a drawing may.
    pub fn past_one_chunk(&self, chunks: Chunks) -> bool {
        self.pieces_made(chunks) > MAX_TOTAL_PIECES
    }

    /// Leaves what one chunk has left after the pieces and the work that a drawing read in `chunks` took.
    pub fn keep_to_one_chunk(&mut self, chunks: Chunks) {
        let work_done = chunks.count(MAX_TOTAL_WORK).saturating_sub(self.work);
        self.pieces = MAX_TOTAL_PIECES.saturating_sub(self.pieces_made(chunks));
        self.work = MAX_TOTAL_WORK.saturating_sub(work_done);
    }

    fn piece(&mut self, pieces: &mut usize) -> Result<(), NoPattern> {
        if *pieces >= MAX_PIECES {
            return Err(NoPattern::TooDense);
        }
        if self.pieces == 0 {
            self.stopped = Some(NoPattern::DrawingPieces);
            return Err(NoPattern::DrawingPieces);
        }
        *pieces += 1;
        self.pieces -= 1;
        Ok(())
    }

    fn work(&mut self, work: &mut usize, steps: usize) -> Result<(), NoPattern> {
        if steps > MAX_WORK - *work {
            return Err(NoPattern::TooDense);
        }
        if steps > self.work {
            self.stopped = Some(NoPattern::DrawingWork);
            return Err(NoPattern::DrawingWork);
        }
        *work += steps;
        self.work -= steps;
        Ok(())
    }
}

/// Adds a perpendicular family when the pattern holds only one family.
pub(crate) fn doubled(lines: &[PatternLine]) -> Vec<PatternLine> {
    let mut out = lines.to_vec();
    if let [line] = lines {
        out.push(PatternLine { angle: line.angle + 90.0, base: line.base, offset: [-line.offset[1], line.offset[0]], dashes: line.dashes.clone() });
    }
    out
}

/// A pattern hatch's lines inside `boundary` (closed loops; even-odd, as solid hatches fill):
/// each family's lines, cut into dashes and dots that start from the line's own base point.
/// `Ok` holds the pieces (empty when no line crosses the area) and whether any of them is a dot.
pub(crate) fn pattern(lines: &[PatternLine], boundary: &BezPath, budget: &mut Budget) -> Result<(BezPath, bool), NoPattern> {
    if lines.is_empty() {
        return Err(NoPattern::Undefined);
    }
    let exhausted = if budget.pieces == 0 {
        Some(NoPattern::DrawingPieces)
    } else if budget.work == 0 {
        Some(NoPattern::DrawingWork)
    } else {
        None
    };
    if let Some(why) = budget.stopped.or(exhausted) {
        budget.stopped = Some(why);
        return Err(why);
    }
    let mut out = BezPath::new();
    let Some(b) = super::curve::bounds(boundary) else { return Ok((out, false)) };
    let size = b.width().max(b.height());
    if !(size > 0.0 && size.is_finite()) {
        return Ok((out, false));
    }
    let edges = edges(boundary)?;
    if edges.is_empty() {
        return Ok((out, false));
    }
    let corners = [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x0, b.y1), Point::new(b.x1, b.y1)];
    let center = b.center();
    // The precision of the boundary's coordinates: spacings and periods below it draw nothing apart.
    let tiny = LOCAL_TINY * center.to_vec2().hypot().max(size);
    let (mut work, mut pieces, mut dots, mut usable) = (0usize, 0usize, false, false);
    for l in lines {
        let a = l.angle.to_radians();
        let d = Vec2::new(a.cos(), a.sin());
        let n = Vec2::new(-d.y, d.x);
        let base = Point::new(l.base[0], l.base[1]);
        let offset = Vec2::new(l.offset[0], l.offset[1]);
        let step = offset.dot(n);
        // A family with numbers out of range is damaged: the others still draw.
        if ![a, base.x, base.y, offset.x, offset.y].iter().all(|v| v.is_finite()) || l.dashes.iter().any(|v| !v.is_finite()) {
            continue;
        }
        usable = true;
        // Lines no distance apart, or closer than the coordinates can tell apart, fill the area
        // past what can be drawn.
        if step.abs() <= tiny {
            return Err(NoPattern::TooDense);
        }
        let period: f64 = l.dashes.iter().map(|v| v.abs()).sum();
        if !l.dashes.is_empty() && period <= tiny {
            return Err(NoPattern::TooDense);
        }
        // The same family from the line nearest the boundary's center, a whole number of offsets
        // away. The base and the center are each measured from the line through the origin
        // first, so a base far away keeps the fraction of the center's position.
        let (bn, cn) = (base.to_vec2().dot(n), center.to_vec2().dot(n));
        let (to_origin, to_center) = (-(bn / step).round(), (cn / step).round());
        let across = (bn + to_origin * step) + (to_center * step - cn);
        let last = -(across / step).round();
        let across = across + last * step;
        // Where the dashes start on that line, from its point nearest the center. Each line is
        // measured from its own point nearest the center, so its spans stay near the boundary
        // however long the dash period is. Each term is reduced to within half a period before
        // the terms are added, so a distant base or a large offset count keeps its remainder.
        let od = offset.dot(d);
        let along = if l.dashes.is_empty() {
            0.0
        } else {
            let ([o, oe], [c, ce]) = (product_parts(to_origin, od), product_parts(to_center + last, od));
            sum_rem(&[base.to_vec2().dot(d), -center.to_vec2().dot(d), o, oe, c, ce], period)
        };
        if !(across.is_finite() && along.is_finite()) {
            continue;
        }
        // The dash start nearest a line's point nearest the center, as a signed distance.
        let phase = |k: f64| {
            let [p, e] = product_parts(k, od);
            sum_rem(&[along, p, e], period)
        };
        let base = center + n * across;
        // The lines crossing the boundary's box: base + k * step along the normal for whole k.
        let h = corners.map(|c| (c - base).dot(n) / step);
        let lo = h.iter().copied().fold(f64::INFINITY, f64::min).ceil();
        let hi = h.iter().copied().fold(f64::NEG_INFINITY, f64::max).floor();
        if hi < lo {
            continue;
        }
        let count = hi - lo + 1.0;
        if count * (edges.len() as f64) + work as f64 > MAX_WORK as f64 {
            return Err(NoPattern::TooDense);
        }
        let mut t = Vec::new();
        for k in (lo as i64)..=(hi as i64) {
            budget.work(&mut work, edges.len())?;
            let q = base + n * (step * k as f64);
            crossings(&edges, q, d, n, &mut t);
            for &[ta, tb] in t.as_chunks::<2>().0 {
                // Spans of no length at the precision of their own coordinates are dropped.
                if tb - ta <= LOCAL_TINY * (q.to_vec2().hypot() + ta.abs().max(tb.abs())) {
                    continue;
                }
                let mut emit = |s0: f64, s1: f64, budget: &mut Budget| -> Result<(), NoPattern> {
                    budget.piece(&mut pieces)?;
                    out.move_to(q + d * s0);
                    out.line_to(q + d * s1);
                    Ok(())
                };
                if l.dashes.is_empty() {
                    emit(ta, tb, budget)?;
                    continue;
                }
                // The dashes run from the line's dash start, element by element, from the period
                // the span starts in.
                let start = phase(k as f64);
                let mut at = start + ((ta - start) / period).floor() * period;
                // Periods too short to move along the span, or more dashes than one hatch may
                // look at, are refused before any of them is looked at.
                let steps = ((tb - at) / period + 2.0) * l.dashes.len() as f64;
                if period <= LOCAL_TINY * at.abs().max(tb.abs()) || steps + work as f64 > MAX_WORK as f64 {
                    return Err(NoPattern::TooDense);
                }
                // An element from `s` to `e`: a dash when `v` is positive, a dot when it is zero.
                let mut element = |s: f64, e: f64, v: f64, budget: &mut Budget| -> Result<(), NoPattern> {
                    budget.work(&mut work, 1)?;
                    if v > 0.0 {
                        let (s0, s1) = (s.max(ta), e.min(tb));
                        if s1 > s0 {
                            emit(s0, s1, budget)?;
                        }
                    } else if v == 0.0 && s >= ta {
                        emit(s, s, budget)?;
                        dots = true;
                    }
                    Ok(())
                };
                // When that period starts on the span's start, or past it, the elements that end
                // the period before are measured back from its end, so a dot there is kept and a
                // long period does not move them. Each element's start and end are the distances
                // summed back from that end, so a long element does not move its known end.
                if at >= ta {
                    let (mut back, mut first) = (vec![0.0], l.dashes.len());
                    while first > 0 && at - back[back.len() - 1] >= ta {
                        first -= 1;
                        back.push(back[back.len() - 1] + l.dashes[first].abs());
                    }
                    for (i, v) in l.dashes[first..].iter().enumerate() {
                        let rest = back.len() - 1 - i;
                        element(at - back[rest], at - back[rest - 1], *v, budget)?;
                    }
                }
                'span: loop {
                    for v in &l.dashes {
                        if at > tb {
                            break 'span;
                        }
                        element(at, at + v.abs(), *v, budget)?;
                        at += v.abs();
                    }
                }
            }
        }
    }
    if !usable {
        return Err(NoPattern::Undefined);
    }
    Ok((out, dots))
}

/// `x` less the whole number of periods nearest it, within half a period of zero. Both steps
/// are exact: the remainder of a division, then one period added or taken away.
fn near_rem(x: f64, period: f64) -> f64 {
    let r = x % period;
    if r > period / 2.0 {
        r - period
    } else if r < -period / 2.0 {
        r + period
    } else {
        r
    }
}

/// `a * b` as the rounded product and its rounding error, which add up to it exactly.
fn product_parts(a: f64, b: f64) -> [f64; 2] {
    let p = a * b;
    [p, a.mul_add(b, -p)]
}

/// The sum of `terms` reduced as [`near_rem`] does. Each term is reduced first, so a large term
/// keeps its remainder, and the reduced terms are added with their rounding errors kept apart, so
/// a small term is kept when larger ones cancel.
fn sum_rem(terms: &[f64], period: f64) -> f64 {
    let (mut hi, mut lo) = (0.0, 0.0);
    for &t in terms {
        let t = near_rem(t, period);
        let s = hi + t;
        let v = s - hi;
        lo += (hi - (s - v)) + (t - v);
        hi = s;
    }
    near_rem(near_rem(hi, period) + near_rem(lo, period), period)
}

/// The boundary's edges as straight segments, each loop closed and its curves flattened to
/// within [`FLATNESS`] of the loop's own size. Loops of no size are left out.
fn edges(boundary: &BezPath) -> Result<Vec<(Point, Point)>, NoPattern> {
    let mut loops: Vec<BezPath> = Vec::new();
    for el in boundary.elements() {
        if matches!(el, PathEl::MoveTo(_)) {
            loops.push(BezPath::new());
        }
        if let Some(l) = loops.last_mut() {
            l.push(*el);
        }
    }
    let mut out = Vec::new();
    let mut over = false;
    let mut push = |a: Point, b: Point, out: &mut Vec<(Point, Point)>| {
        if out.len() >= MAX_EDGES {
            over = true;
        } else if a != b {
            out.push((a, b));
        }
    };
    for lp in &loops {
        let Some(b) = super::curve::bounds(lp) else { continue };
        let tolerance = b.width().max(b.height()) * FLATNESS;
        if !(tolerance > 0.0 && tolerance.is_finite()) {
            continue;
        }
        let (mut start, mut last) = (None::<Point>, None::<Point>);
        kurbo::flatten(lp.iter(), tolerance, |el| match el {
            PathEl::MoveTo(p) => {
                start = Some(p);
                last = Some(p);
            }
            PathEl::LineTo(p) => {
                if let Some(l) = last {
                    push(l, p, &mut out);
                }
                last = Some(p);
            }
            PathEl::ClosePath => {
                if let (Some(s), Some(l)) = (start, last) {
                    push(l, s, &mut out);
                }
                last = start;
            }
            _ => {}
        });
        if let (Some(s), Some(l)) = (start, last) {
            push(l, s, &mut out);
        }
    }
    if over { Err(NoPattern::TooDense) } else { Ok(out) }
}

/// Where the line through `q` along `d` (unit; `n` its normal) crosses the edges, as distances
/// from `q` along `d`, sorted into `t`. A vertex on the line counts once, for the edge that leaves
/// the side the previous one came from.
fn crossings(edges: &[(Point, Point)], q: Point, d: Vec2, n: Vec2, t: &mut Vec<f64>) {
    t.clear();
    for (p0, p1) in edges {
        let (h0, h1) = ((*p0 - q).dot(n), (*p1 - q).dot(n));
        if (h0 > 0.0) != (h1 > 0.0) {
            let p = p0.lerp(*p1, h0 / (h0 - h1));
            t.push((p - q).dot(d));
        }
    }
    t.sort_by(f64::total_cmp);
}

/// The second color of a gradient: a color of its own, or for a one-color gradient the first
/// one shaded toward black (tint 0) or tinted toward white (tint 1); 0.5 keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Second {
    Col(Col),
    Tint(f64),
}

/// A gradient hatch's fill, placed in world coordinates (drawing units, y up).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Grad {
    pub kind: GradientKind,
    /// Linear: where the first stop sits and the last; radial: the center, a point on the outer
    /// ellipse and its aspect (a circle in the hatch's plane, an ellipse when the plane is seen
    /// at a slant).
    pub geom: GradientGeom,
    pub first: Col,
    pub second: Second,
    /// Each stop's position and whether it takes the second color (else the first).
    pub stops: Vec<(f32, bool)>,
}

impl Grad {
    /// `first` shaded or tinted by `tint` (see [`Second::Tint`]).
    pub fn tinted([r, g, b]: [u8; 3], tint: f64) -> [u8; 3] {
        let t = if tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.5 };
        let mix = |c: u8| {
            let c = f64::from(c);
            let v = if t < 0.5 { c * t * 2.0 } else { c + (255.0 - c) * (t - 0.5) * 2.0 };
            v.round().clamp(0.0, 255.0) as u8
        };
        [mix(r), mix(g), mix(b)]
    }
}

fn col(c: model::Color) -> Col {
    match c {
        model::Color::Rgb(rgb) => Col::Rgb(rgb),
        model::Color::Index(i) => Col::Rgb(aci_paper(i)),
        model::Color::ByBlock => Col::ByBlock,
        model::Color::ByLayer => Col::ByLayer,
    }
}

/// The fill of gradient `g` over `boundary` (in the hatch's plane; `ocs` takes it to world
/// coordinates), `own` standing in for colors the gradient lacks. The gradient runs at its angle
/// across the boundary's extent in that direction. VectorCraft draws the named gradients this way:
/// `LINEAR` the first color to the second; `CYLINDER` the second color in the middle of the first;
/// `SPHERICAL` a circle from the second color at the center to the first; `HEMISPHERICAL` the same
/// circle centered on the bottom edge; `CURVED` the second color at the bottom to the first at the
/// top; each `INV` name the two colors the other way round; any other name as `LINEAR`. The shift
/// moves the center up and left by up to a quarter of the extent.
pub(crate) fn gradient(g: &model::Gradient, boundary: &BezPath, ocs: Affine, own: Col) -> Option<Grad> {
    let angle = if g.angle.is_finite() { g.angle } else { 0.0 };
    let mut frame = boundary.clone();
    frame.apply_affine(Affine::rotate(-angle));
    let r = super::curve::bounds(&frame)?;
    let (w, h) = (r.width(), r.height());
    let shift = if g.shift.is_finite() { g.shift.clamp(0.0, 1.0) } else { 0.0 };
    let c = r.center() + Vec2::new(-w, h) * (shift / 4.0);
    // How far the shift moves the center left and up.
    let (dx, dy) = (c.x - r.center().x, c.y - r.center().y);
    let name = g.name.trim().to_uppercase();
    let (inverse, name) = match name.strip_prefix("INV") {
        Some(rest) => (true, rest),
        None => (false, name.as_str()),
    };
    let swap = |stops: &[(f32, bool)]| stops.iter().map(|(o, s)| (*o, *s != inverse)).collect::<Vec<_>>();
    let (kind, start, end, stops) = match name {
        "CYLINDER" => {
            (GradientKind::Linear, Point::new(r.x0 + dx, c.y), Point::new(r.x1 + dx, c.y), swap(&[(0.0, false), (0.5, true), (1.0, false)]))
        }
        "SPHERICAL" => (GradientKind::Radial, c, c + Vec2::new(w.max(h) / 2.0, 0.0), swap(&[(0.0, true), (1.0, false)])),
        "HEMISPHERICAL" => {
            let center = Point::new(c.x, r.y0 + dy);
            (GradientKind::Radial, center, center + Vec2::new((w / 2.0).max(h), 0.0), swap(&[(0.0, true), (1.0, false)]))
        }
        "CURVED" => (GradientKind::Linear, Point::new(c.x, r.y0 + dy), Point::new(c.x, r.y1 + dy), swap(&[(0.0, true), (1.0, false)])),
        _ => (GradientKind::Linear, Point::new(r.x0 + dx, c.y), Point::new(r.x1 + dx, c.y), swap(&[(0.0, false), (1.0, true)])),
    };
    let mut geom = GradientGeom { start, end, aspect: 1.0, focal: None };
    geom.transform(ocs * Affine::rotate(angle), kind);
    let first = g.colors.first().map_or(own, |c| col(*c));
    let second = if g.single { Second::Tint(g.tint) } else { Second::Col(g.colors.get(1).map_or(first, |c| col(*c))) };
    Some(Grad { kind, geom, first, second, stops })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(lines: &[PatternLine], boundary: &BezPath) -> Result<(BezPath, bool), NoPattern> {
        let mut budget = Budget { pieces: usize::MAX, work: usize::MAX, stopped: None };
        super::pattern(lines, boundary, &mut budget)
    }

    #[test]
    fn drawing_budgets_charge_discarded_patterns_and_stop_later_hatches() {
        let lines = [line(0.0, [0.0, 1.0], &[])];
        let boundary = square(10.0);
        let mut budget = Budget { pieces: 3, work: 100, stopped: None };
        assert_eq!(super::pattern(&lines, &boundary, &mut budget), Err(NoPattern::DrawingPieces));
        assert_eq!(budget.pieces, 0);
        assert!(budget.work < 100);
        let work = budget.work;
        assert_eq!(super::pattern(&lines, &boundary, &mut budget), Err(NoPattern::DrawingPieces));
        assert_eq!(budget.work, work, "later hatches do no clipping");

        let mut budget = Budget { pieces: 100, work: 9, stopped: None };
        assert_eq!(super::pattern(&lines, &boundary, &mut budget), Err(NoPattern::DrawingWork));
        assert_eq!(budget.work, 1, "two lines cost four edges each");
        let pieces = budget.pieces;
        assert_eq!(super::pattern(&lines, &boundary, &mut budget), Err(NoPattern::DrawingWork));
        assert_eq!((budget.work, budget.pieces), (1, pieces));

        let gaps = [line(0.0, [0.0, 1.0], &[-0.01])];
        let mut budget = Budget { pieces: 100, work: 20, stopped: None };
        assert_eq!(super::pattern(&gaps, &boundary, &mut budget), Err(NoPattern::DrawingWork));
        assert_eq!((budget.work, budget.pieces), (0, 100), "gaps cost work without drawing pieces");
    }

    fn square(side: f64) -> BezPath {
        let mut bp = BezPath::new();
        bp.move_to((0.0, 0.0));
        bp.line_to((side, 0.0));
        bp.line_to((side, side));
        bp.line_to((0.0, side));
        bp.close_path();
        bp
    }

    fn line(angle: f64, offset: [f64; 2], dashes: &[f64]) -> PatternLine {
        PatternLine { angle, base: [0.0, 0.0], offset, dashes: dashes.to_vec() }
    }

    #[test]
    fn doubling_adds_a_perpendicular_family_only_when_one_is_present() {
        let mut level = line(0.0, [3.0, 10.0], &[4.0, -2.0]);
        level.base = [2.0, 5.0];
        let lines = doubled(&[level.clone()]);
        let [first, second] = &lines[..] else { panic!("two families") };
        assert_eq!((first.angle, first.base, first.offset, &first.dashes), (level.angle, level.base, level.offset, &level.dashes));
        assert_eq!(second.angle, level.angle + 90.0);
        assert_eq!(second.offset, [-level.offset[1], level.offset[0]]);
        assert_eq!((second.base, &second.dashes), (level.base, &level.dashes));
        let kept = doubled(&lines);
        assert_eq!(kept.len(), lines.len());
        for (a, b) in kept.iter().zip(&lines) {
            assert_eq!((a.angle, a.base, a.offset, &a.dashes), (b.angle, b.base, b.offset, &b.dashes));
        }
    }

    /// The pieces as (start, end) pairs.
    fn pieces(bp: &BezPath) -> Vec<(Point, Point)> {
        let mut out = vec![];
        let mut from = Point::ZERO;
        for el in bp.elements() {
            match el {
                PathEl::MoveTo(p) => from = *p,
                PathEl::LineTo(p) => out.push((from, *p)),
                _ => {}
            }
        }
        out
    }

    #[test]
    fn pattern_lines_stop_at_the_boundary_and_skip_holes() {
        // Horizontal lines 10 apart, through y 5, 15 … 95, across a 100 square with a 20 square
        // hole in the middle.
        let mut boundary = square(100.0);
        let mut hole = square(20.0);
        hole.apply_affine(Affine::translate((40.0, 40.0)));
        boundary.extend(hole);
        let l = PatternLine { angle: 0.0, base: [0.0, 5.0], offset: [0.0, 10.0], dashes: vec![] };
        let (bp, dots) = pattern(&[l], &boundary).unwrap();
        assert!(!dots);
        let p = pieces(&bp);
        // Ten lines, the two through the hole (y 45 and 55) each cut in two.
        assert_eq!(p.len(), 12, "{p:?}");
        for (a, b) in &p {
            assert!((a.y - b.y).abs() < 1e-9 && a.x >= -1e-9 && b.x <= 100.0 + 1e-9);
        }
        let middle: Vec<_> = p.iter().filter(|(a, _)| (a.y - 45.0).abs() < 1e-9).collect();
        assert_eq!(middle.len(), 2);
        assert!(middle.iter().all(|(a, b)| b.x <= 40.0 + 1e-9 || a.x >= 60.0 - 1e-9), "{middle:?}");
    }

    #[test]
    fn dashes_start_at_each_lines_base_point() {
        // Dash 3, gap 2, a dot, gap 5: period 10 from x = 0, lines staggered by 5 along them.
        let l = PatternLine { angle: 0.0, base: [0.0, 0.0], offset: [5.0, 50.0], dashes: vec![3.0, -2.0, 0.0, -5.0] };
        let (bp, dots) = pattern(&[l], &square(100.0)).unwrap();
        assert!(dots);
        let p = pieces(&bp);
        let row = |y: f64| p.iter().filter(|(a, _)| (a.y - y).abs() < 1e-9).map(|(a, b)| (a.x, b.x)).collect::<Vec<_>>();
        let first = row(50.0);
        assert!(first.len() > 4, "{first:?}");
        // The pattern at y 50 starts at x 5, so the period before it puts a dot on the boundary.
        assert_eq!(&first[..4], &[(0.0, 0.0), (5.0, 8.0), (10.0, 10.0), (15.0, 18.0)]);
        assert!(first.iter().all(|(a, b)| *a >= 0.0 && *b <= 100.0));
    }

    #[test]
    fn a_dash_across_the_boundary_is_cut_there() {
        let (bp, _) = pattern(&[line(0.0, [0.0, 7.0], &[30.0, -10.0])], &square(50.0)).unwrap();
        let p = pieces(&bp);
        assert!(p.iter().any(|(a, b)| (a.x - 0.0).abs() < 1e-9 && (b.x - 30.0).abs() < 1e-9));
        // The second dash, 40 to 70, crosses the boundary at 50 and stops there.
        assert!(p.iter().any(|(a, b)| (a.x - 40.0).abs() < 1e-9 && (b.x - 50.0).abs() < 1e-9), "{p:?}");
        assert!(p.iter().all(|(_, b)| b.x <= 50.0 + 1e-9), "{p:?}");
    }

    #[test]
    fn short_spans_far_apart_keep_their_pieces_and_curves() {
        // Two strips 1 wide and 100 tall, 10 billion units apart: each level line keeps its
        // one-unit spans.
        let strip = |x: f64| {
            let mut s = square(1.0);
            s.apply_affine(Affine::translate((x, 0.0)) * Affine::scale_non_uniform(1.0, 100.0));
            s
        };
        let mut boundary = strip(0.0);
        boundary.extend(strip(1e10));
        let l = PatternLine { angle: 0.0, base: [0.0, 25.0], offset: [0.0, 50.0], dashes: vec![] };
        let (bp, _) = pattern(std::slice::from_ref(&l), &boundary).unwrap();
        let p = pieces(&bp);
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(p.iter().all(|(a, b)| ((b.x - a.x) - 1.0).abs() < 1e-3), "{p:?}");
        // Unit circles as far apart keep their round outlines: the line through y 0.5 spans
        // 2 * sqrt(0.75) of each.
        let circle = |x: f64| kurbo::Shape::to_path(&kurbo::Circle::new((x, 0.0), 1.0), 0.1);
        let mut boundary = circle(0.0);
        boundary.extend(circle(1e10));
        let l = PatternLine { angle: 0.0, base: [0.0, 0.5], offset: [0.0, 100.0], dashes: vec![] };
        let (bp, _) = pattern(&[l], &boundary).unwrap();
        let p = pieces(&bp);
        assert_eq!(p.len(), 2, "{p:?}");
        let chord = 2.0 * 0.75f64.sqrt();
        assert!(p.iter().all(|(a, b)| ((b.x - a.x).abs() - chord).abs() < chord * 1e-2), "{p:?}");
    }

    #[test]
    fn close_lines_across_squares_far_apart_are_drawn() {
        // Two unit squares 10 billion units apart, lines 0.5 apart: two lines cross each square.
        let mut boundary = square(1.0);
        let mut far = square(1.0);
        far.apply_affine(Affine::translate((1e10, 0.0)));
        boundary.extend(far);
        let (bp, _) = pattern(&[line(0.0, [0.0, 0.5], &[])], &boundary).unwrap();
        assert_eq!(pieces(&bp).len(), 4, "{:?}", pieces(&bp));
        // Dashes 0.25 long with 0.25 gaps: two per line in each square.
        let (bp, _) = pattern(&[line(0.0, [0.0, 0.5], &[0.25, -0.25])], &boundary).unwrap();
        assert_eq!(pieces(&bp).len(), 8, "{:?}", pieces(&bp));
    }

    #[test]
    fn families_based_far_away_draw_the_same_lines() {
        // Lines one apart from a base 1e19 up are the lines one apart from the origin.
        let mut far = line(0.0, [0.0, 1.0], &[]);
        far.base = [0.0, 1e19];
        let (bp, _) = pattern(&[far], &square(100.0)).unwrap();
        let p = pieces(&bp);
        assert_eq!(p.len(), 100, "{p:?}");
        assert!(p.iter().all(|(a, b)| a.y == b.y && a.y.fract() == 0.0 && (0.0..100.0).contains(&a.y)), "{p:?}");
        // A staggered family based 100 lines away keeps each line's dash phase.
        let mut near = line(0.0, [5.0, 10.0], &[3.0, -7.0]);
        near.base = [-497.0, 0.0];
        let mut away = near.clone();
        away.base = [3.0, 1000.0];
        let sorted = |l: PatternLine| {
            let mut p = pieces(&pattern(&[l], &square(100.0)).unwrap().0);
            p.sort_by(|a, b| (a.0.y, a.0.x).partial_cmp(&(b.0.y, b.0.x)).unwrap_or(std::cmp::Ordering::Equal));
            p
        };
        let (a, b) = (sorted(near), sorted(away));
        assert_eq!(a.len(), b.len());
        assert!(!a.is_empty());
        assert!(a.iter().zip(&b).all(|(x, y)| x.0.distance(y.0) < 1e-9 && x.1.distance(y.1) < 1e-9), "{a:?} {b:?}");
    }

    #[test]
    fn families_based_far_away_keep_lines_off_a_fractional_center() {
        // A 3 square centered on y 1.5: lines one apart from a base 1e19 up run at whole y, not
        // through the center.
        let mut far = line(0.0, [0.0, 1.0], &[]);
        far.base = [0.0, 1e19];
        let (bp, _) = pattern(&[far], &square(3.0)).unwrap();
        let p = pieces(&bp);
        assert!(p.len() >= 2, "{p:?}");
        assert!(p.iter().all(|(a, b)| a.y == b.y && a.y.fract() == 0.0), "{p:?}");
    }

    #[test]
    fn dash_periods_far_longer_than_the_boundary_still_draw() {
        // Dashes 1e16 long from x 0, and from x -7.5e15: each row of the 100 square lies in a
        // dash, so every row is drawn across the square.
        for x in [0.0, -7.5e15] {
            let mut l = line(0.0, [0.0, 10.0], &[1e16, -1e16]);
            l.base = [x, 0.0];
            let (bp, _) = pattern(&[l], &square(100.0)).unwrap();
            let p = pieces(&bp);
            let rows: Vec<_> = p.iter().filter(|(a, _)| a.y > 0.0 && a.y < 100.0).collect();
            assert_eq!(rows.len(), 9, "base x {x}: {p:?}");
            assert!(rows.iter().all(|(a, b)| a.x.abs() < 1e-9 && (b.x - 100.0).abs() < 1e-9), "base x {x}: {p:?}");
        }
        // From x 5e15 the square lies in a gap: nothing is drawn.
        let mut l = line(0.0, [0.0, 10.0], &[1e16, -1e16]);
        l.base = [5e15, 0.0];
        let (bp, _) = pattern(&[l], &square(100.0)).unwrap();
        assert!(pieces(&bp).is_empty(), "{:?}", pieces(&bp));
    }

    #[test]
    fn large_offset_counts_that_cancel_keep_the_dash_start() {
        // A 100 square 2^40 up, its family based on the row through its middle with offsets
        // 2^30 along: the row's dashes start at x 0, so it draws 0 to 30.
        let b = 2f64.powi(40);
        let mut boundary = square(100.0);
        boundary.apply_affine(Affine::translate((0.0, b)));
        let mut l = line(0.0, [2f64.powi(30), 1024.0], &[30.0, -70.0]);
        l.base = [0.0, b + 50.0];
        let p = pieces(&pattern(&[l], &boundary).unwrap().0);
        let row: Vec<_> = p.iter().filter(|(a, _)| a.y == b + 50.0).map(|(a, e)| (a.x, e.x)).collect();
        assert_eq!(row.len(), 1, "{p:?}");
        assert!((row[0].0 - 0.0).abs() < 1e-9 && (row[0].1 - 30.0).abs() < 1e-9, "{p:?}");
    }

    #[test]
    fn large_phase_terms_that_cancel_keep_a_small_one() {
        // Based and offset by 2^54 along and 10 up: the line one offset back runs along the
        // bottom of the unit square with its dash 16 long from x 0, so it covers 0 to 1.
        let big = 2f64.powi(54);
        let mut l = line(0.0, [big, 10.0], &[16.0, -(2f64.powi(57) - 16.0)]);
        l.base = [big, 10.0];
        let p = pieces(&pattern(&[l], &square(1.0)).unwrap().0);
        let row: Vec<_> = p.iter().filter(|(a, _)| a.y == 0.0).map(|(a, e)| (a.x, e.x)).collect();
        assert_eq!(row, [(0.0, 1.0)], "{p:?}");
    }

    #[test]
    fn a_long_dash_before_the_boundary_ends_where_its_gap_starts() {
        // A gap 1e16 long from x 0, after a dash 1e16 long that ends at x 0: the unit square
        // lies in the gap, so nothing is drawn.
        let mut l = line(0.0, [0.0, 10.0], &[-1e16, 1e16]);
        l.base = [0.0, 0.5];
        let (bp, _) = pattern(&[l], &square(1.0)).unwrap();
        assert!(pieces(&bp).is_empty(), "{:?}", pieces(&bp));
    }

    #[test]
    fn distant_bases_keep_their_dash_remainder() {
        // Dash 1, gap 5 from x 1e19, which is 4 more than a whole number of periods of 6: the
        // dashes run 4 to 5, 10 to 11 … 94 to 95 in squares centered on a whole and a half x.
        for side in [96.0, 98.0] {
            let mut l = line(0.0, [0.0, 10.0], &[1.0, -5.0]);
            l.base = [1e19, 0.0];
            let p = pieces(&pattern(&[l], &square(side)).unwrap().0);
            let row: Vec<_> = p.iter().filter(|(a, _)| a.y == 50.0).map(|(a, e)| (a.x, e.x)).collect();
            assert_eq!(row.len(), 16, "side {side}: {row:?}");
            assert!(
                row.iter().enumerate().all(|(i, (a, e))| (a - (4.0 + 6.0 * i as f64)).abs() < 1e-9 && (e - a - 1.0).abs() < 1e-9),
                "side {side}: {row:?}"
            );
        }
    }

    #[test]
    fn a_dot_on_the_start_of_a_span_is_kept() {
        // A gap of 5 then a dot, from x 0: dots at 0, 5 and 10 on the line along the bottom.
        let (bp, dots) = pattern(&[line(0.0, [0.0, 20.0], &[-5.0, 0.0])], &square(10.0)).unwrap();
        assert!(dots);
        let xs: Vec<f64> = pieces(&bp).iter().filter(|(a, _)| a.y == 0.0).map(|(a, _)| a.x).collect();
        assert_eq!(xs, [0.0, 5.0, 10.0]);
    }

    #[test]
    fn slanted_lines_fill_a_square_evenly() {
        // 45 degree lines 1 apart across the square's diagonal of 14.1: each piece runs from one
        // side of the square to another.
        let offset = [-(0.5f64.sqrt()), 0.5f64.sqrt()];
        let (bp, _) = pattern(&[line(45.0, offset, &[])], &square(10.0)).unwrap();
        let p = pieces(&bp);
        assert!((14..=15).contains(&p.len()), "{} lines", p.len());
        let on_edge = |q: Point| [q.x, q.y].iter().any(|v| v.abs() < 1e-6 || (v - 10.0).abs() < 1e-6);
        assert!(p.iter().all(|(a, b)| on_edge(*a) && on_edge(*b)));
    }

    #[test]
    fn too_dense_patterns_and_missing_ones_are_reported() {
        assert_eq!(pattern(&[], &square(10.0)), Err(NoPattern::Undefined));
        // Lines 0.001 apart across a 1,000 square: a million lines.
        assert_eq!(pattern(&[line(0.0, [0.0, 0.001], &[])], &square(1000.0)), Err(NoPattern::TooDense));
        // Few lines, but dashes far shorter than the square: more pieces than allowed.
        assert_eq!(pattern(&[line(0.0, [0.0, 10.0], &[0.01, -0.01])], &square(1000.0)), Err(NoPattern::TooDense));
        // A tiny nonempty dash period is too dense; only an empty list draws continuous lines.
        // It is refused once the first line is clipped, before any of its dashes is looked at.
        let mut budget = Budget { pieces: usize::MAX, work: usize::MAX, stopped: None };
        assert_eq!(super::pattern(&[line(0.0, [0.0, 1.0], &[-1e-12])], &square(10.0), &mut budget), Err(NoPattern::TooDense));
        assert_eq!(budget.work, usize::MAX - 4, "one line clipped against four edges, no dashes looked at");
        // A period below the coordinates' precision is refused before any line is clipped.
        let mut budget = Budget { pieces: usize::MAX, work: usize::MAX, stopped: None };
        assert_eq!(super::pattern(&[line(0.0, [0.0, 1.0], &[-1e-15])], &square(10.0), &mut budget), Err(NoPattern::TooDense));
        assert_eq!(budget.work, usize::MAX, "no work done");
        let (bp, _) = pattern(&[line(0.0, [0.0, 1.0], &[])], &square(10.0)).unwrap();
        assert!(!pieces(&bp).is_empty());
        // Lines on top of each other, or as good as, are as dense as can be.
        assert_eq!(pattern(&[line(0.0, [5.0, 0.0], &[])], &square(10.0)), Err(NoPattern::TooDense));
        assert_eq!(pattern(&[line(0.0, [0.0, 1e-7], &[])], &square(1000.0)), Err(NoPattern::TooDense));
        // Only damaged families: no pattern to draw.
        assert_eq!(pattern(&[line(f64::NAN, [0.0, 1.0], &[])], &square(10.0)), Err(NoPattern::Undefined));
    }

    fn grad(name: &str, angle: f64, shift: f64) -> model::Gradient {
        model::Gradient {
            name: name.into(),
            angle,
            shift,
            single: false,
            tint: 0.0,
            colors: vec![model::Color::Index(1), model::Color::Rgb([0, 0, 255])],
        }
    }

    #[test]
    fn gradients_run_across_the_boundary_at_their_angle() {
        let box_ = {
            let mut b = square(100.0);
            b.apply_affine(Affine::scale_non_uniform(2.0, 1.0));
            b
        };
        let g = gradient(&grad("LINEAR", 0.0, 0.0), &box_, Affine::IDENTITY, Col::ByLayer).unwrap();
        assert_eq!((g.kind, g.geom.start, g.geom.end), (GradientKind::Linear, Point::new(0.0, 50.0), Point::new(200.0, 50.0)));
        assert_eq!((g.first, g.second), (Col::Rgb(aci_paper(1)), Second::Col(Col::Rgb([0, 0, 255]))));
        assert_eq!(g.stops, [(0.0, false), (1.0, true)]);
        // At a quarter turn it runs bottom to top.
        let g = gradient(&grad("LINEAR", std::f64::consts::FRAC_PI_2, 0.0), &box_, Affine::IDENTITY, Col::ByLayer).unwrap();
        assert!(g.geom.start.distance(Point::new(100.0, 0.0)) < 1e-9 && g.geom.end.distance(Point::new(100.0, 100.0)) < 1e-9, "{g:?}");
        // Shifted, the center moves up and left: a sphere's center and a cylinder's middle.
        let g = gradient(&grad("SPHERICAL", 0.0, 1.0), &box_, Affine::IDENTITY, Col::ByLayer).unwrap();
        assert_eq!((g.kind, g.geom.start), (GradientKind::Radial, Point::new(50.0, 75.0)));
        assert_eq!(g.stops, [(0.0, true), (1.0, false)], "the second color in the center");
        let g = gradient(&grad("CYLINDER", 0.0, 1.0), &box_, Affine::IDENTITY, Col::ByLayer).unwrap();
        assert_eq!(g.geom.start.midpoint(g.geom.end), Point::new(50.0, 75.0));
        // A curved gradient runs bottom to top, so the shift moves it up.
        for name in ["CURVED", "INVCURVED"] {
            let g = gradient(&grad(name, 0.0, 1.0), &box_, Affine::IDENTITY, Col::ByLayer).unwrap();
            assert_eq!((g.geom.start, g.geom.end), (Point::new(50.0, 25.0), Point::new(50.0, 125.0)), "{name}");
        }
        // A plane stretched twice as wide stretches the circle into an ellipse with it.
        let g = gradient(&grad("SPHERICAL", 0.0, 0.0), &square(10.0), Affine::scale_non_uniform(2.0, 1.0), Col::ByLayer).unwrap();
        assert!((g.geom.aspect - 0.5).abs() < 1e-9 && g.geom.end.distance(Point::new(20.0, 5.0)) < 1e-9, "{:?}", g.geom);
    }

    #[test]
    fn inverse_gradients_swap_their_colors() {
        for (name, inv) in
            [("CYLINDER", "INVCYLINDER"), ("SPHERICAL", "INVSPHERICAL"), ("HEMISPHERICAL", "INVHEMISPHERICAL"), ("CURVED", "INVCURVED")]
        {
            let a = gradient(&grad(name, 0.0, 0.0), &square(10.0), Affine::IDENTITY, Col::ByLayer).unwrap();
            let b = gradient(&grad(inv, 0.0, 0.0), &square(10.0), Affine::IDENTITY, Col::ByLayer).unwrap();
            assert_eq!((a.kind, a.geom), (b.kind, b.geom), "{name}");
            let count = if name == "CYLINDER" { 3 } else { 2 };
            assert_eq!((a.stops.len(), b.stops.len()), (count, count), "{name}");
            assert!(a.stops.iter().zip(&b.stops).all(|(x, y)| x.0 == y.0 && x.1 != y.1), "{name}: {:?} {:?}", a.stops, b.stops);
        }
    }

    #[test]
    fn one_color_gradients_shade_or_tint_their_color() {
        assert_eq!(Grad::tinted([200, 100, 0], 0.0), [0, 0, 0]);
        assert_eq!(Grad::tinted([200, 100, 0], 0.5), [200, 100, 0]);
        assert_eq!(Grad::tinted([200, 100, 0], 1.0), [255, 255, 255]);
        assert_eq!(Grad::tinted([200, 100, 0], 0.25), [100, 50, 0]);
        let mut g = grad("LINEAR", 0.0, 0.0);
        (g.single, g.tint, g.colors) = (true, 0.75, vec![]);
        let g = gradient(&g, &square(10.0), Affine::IDENTITY, Col::ByBlock).unwrap();
        assert_eq!((g.first, g.second), (Col::ByBlock, Second::Tint(0.75)), "no color record: the hatch's own color");
    }
}
