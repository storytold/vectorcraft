use super::bidi::{is_rtl, para_bidi_with, visual_order};
use super::breaking::{Metrics, optical_hangs, optical_hangs_rtl, optical_share, roman_share};
use super::flow::{list_markers, repeat_mark_glyph};
use super::region::in_range;
use super::{
    Affine, ArcPath, BendEdges, BezPath, Ctx, GlyphBend, Justify, LineInfo, ListMarker, ParamCurve, PathAlign, PathData, PathEffect, PathEl, Point,
    Range, SGlyph, Shape, TextObject, Vec2, apply_desired, style_metrics,
};
use crate::fontdb::PathAlignHeights;
use std::collections::HashMap;
use unicode_bidi::{BidiClass, BidiInfo};

/// The distance along type on a path each glyph takes: its advance measured `spacing` points above
/// the path (Type on a Path Options › Spacing), so glyphs close up round the outside of a curve and
/// open up round the inside; just the advances without spacing. The glyphs of a block, which stands
/// straight, take their advances (`in_block`). Glyphs start `from` along the path.
fn path_steps(ap: &ArcPath, glyphs: &[SGlyph], from: f64, spacing: f64, in_block: impl Fn(&SGlyph) -> bool) -> Vec<f64> {
    let mut s = from;
    glyphs
        .iter()
        .map(|g| {
            let mut step = g.adv;
            if spacing != 0.0 && g.adv > 1e-9 && !in_block(g) {
                // How far the path turns across the glyph: positive bending away from its top.
                let ((_, a), (_, b)) = (ap.at(s), ap.at(s + g.adv));
                let curvature = a.cross(b).atan2(a.dot(b)) / g.adv;
                step = g.adv / (1.0 + curvature * spacing).clamp(0.25, 4.0);
            }
            s += step;
            step
        })
        .collect()
}

/// How closely a bent glyph's curves follow the path (text space units).
const BEND_TOLERANCE: f64 = 0.01;

/// The most pieces one segment of a glyph's outline is cut into to bend it.
const BEND_PIECES: usize = 32;

/// The most elements a bent glyph outline may have; beyond that the glyph stays straight.
const BEND_MAX_ELEMENTS: usize = 8192;

/// The equal stretches of the path under a glyph whose turns are measured to bend it.
const TURN_STRETCHES: usize = 16;

/// How far to each side of a point where the path runs at its center the path is looked at, as a part
/// of its length, to tell a path that runs straight there from a curve that passes through.
const CENTER_LOOK: f64 = 0.06;

/// The number of distances to try, halving the distance each time.
const CENTER_LOOK_STEPS: usize = 6;

/// How far to sample on either side, as a fraction of the path length, to find short straight spans.
const CENTER_NEAR_LOOK: f64 = 0.002;

/// The sine below which a sample counts as straight through the center. It allows for tangent error.
const CENTER_STRAIGHT_SINE: f64 = 1e-7;

/// The direction of lean on each side of a curve through the center, if both sides lean.
fn center_curve_lean(s: f64, length: f64, center: Point, here: Option<(Vec2, f64)>, sample: impl Fn(f64) -> (Point, Vec2)) -> Option<(bool, bool)> {
    let at = |s| {
        let (p, dir) = sample(s);
        (down_from_center(p - center, dir), dir)
    };
    let is_straight = |lean: Option<(Vec2, f64)>| lean.is_none_or(|(_, sine)| sine < CENTER_STRAIGHT_SINE);
    let near = CENTER_NEAR_LOOK * length;
    if is_straight(here) && [s - near, s + near].into_iter().any(|s| is_straight(at(s).0)) {
        return None;
    }
    let leans_back = |s| {
        let (lean, dir) = at(s);
        lean.filter(|&(_, sine)| sine >= GRAVITY_MIN_SINE).map(|(down, _)| down.dot(dir) < 0.0)
    };
    let mut look = CENTER_LOOK * length;
    for _ in 0..CENTER_LOOK_STEPS {
        if let (Some(before), Some(after)) = (leans_back(s - look), leans_back(s + look)) {
            return Some((before, after));
        }
        look *= 0.5;
    }
    None
}

/// The point of `ap` at `s` along it, held within `stretch`, and the unit vector down the vertical
/// edges of a bent glyph there ([`BendEdges`]).
fn bend_edge(ap: &ArcPath, s: f64, edges: BendEdges, stretch: Option<(f64, f64)>) -> (Point, Vec2) {
    let hold = |at: f64| stretch.map_or(at, |(start, end)| at.max(start).min(end));
    let (p, dir) = ap.at(hold(s));
    let across = Vec2::new(-dir.y, dir.x);
    let center = match edges {
        BendEdges::Across => return (p, across),
        BendEdges::Upright => return (p, Vec2::new(0.0, 1.0)),
        BendEdges::Center(center) => center,
    };
    let here = down_from_center(p - center, dir);
    if let Some((down, sine)) = here
        && sine >= GRAVITY_MIN_SINE
    {
        return (p, down);
    }
    let length = stretch.map_or(ap.len(), |(start, end)| end - start);
    let Some((before, after)) = center_curve_lean(s, length, center, here, |at| ap.at(hold(at))) else {
        // The edges stand up over the upper half of the sines left out, so a letter that runs from a
        // place with a lean to one without bends smoothly.
        let stand = |(down, sine): (Vec2, f64)| across.lerp(down, (sine / GRAVITY_MIN_SINE * 2.0 - 1.0).max(0.0)).normalize();
        return (p, here.map_or(across, stand));
    };
    // The edges lie along the path here. Where they lean one way on both sides, they do here too:
    // this close to the center, rounding can turn the measured lean around.
    let back = if before == after { before } else { here.map_or(before, |(down, _)| down.dot(dir) < 0.0) };
    (p, if back { -dir } else { dir })
}

/// The curvature to cut a bent outline's curves for, where the path and the glyph's vertical edges
/// turn by `turns` over [`TURN_STRETCHES`] equal parts of a length `under` of the path; `None` where
/// neither turns. The edges of Gravity can turn all at once close to the center, so its tightest part
/// counts.
fn bend_curvature(turns: impl Iterator<Item = f64>, under: f64, edges: BendEdges) -> Option<f64> {
    let (sum, most) = turns.fold((0.0, 0.0), |(sum, most): (f64, f64), turn| (sum + turn, most.max(turn)));
    if !(sum.is_finite() && sum > 1e-9) {
        return None;
    }
    let turn = if matches!(edges, BendEdges::Center(_)) { most * TURN_STRETCHES as f64 } else { sum };
    Some(turn / under)
}

/// `outline` (text space, placed straight by `pre`, which takes the glyph's pen space there) bent
/// along `ap` as `bend` says ([`GlyphBend`]), held within `stretch` of it (from, to) when given;
/// `None` where neither the path nor the glyph's vertical edges turn under it (it stays as it is,
/// exactly), or the bent outline would be too large or not finite.
fn bend_outline(outline: &BezPath, pre: Affine, ap: &ArcPath, bend: &GlyphBend, stretch: Option<(f64, f64)>) -> Option<BezPath> {
    let GlyphBend { s, step, advance, rise, edges } = *bend;
    if outline.elements().is_empty()
        || !(advance.is_finite() && advance > 1e-9 && step.is_finite() && step > 1e-9 && s.is_finite() && rise.is_finite())
    {
        return None;
    }
    let det = pre.determinant();
    if !(det.is_finite() && det.abs() > 1e-12) {
        return None;
    }
    let pen = pre.inverse() * outline.clone();
    let ink = pen.bounding_box();
    let hold = |at: f64| stretch.map_or(at, |(start, end)| at.max(start).min(end));
    let k = step / advance;
    let from = hold(s + ink.x0.min(0.0) * k);
    let to = hold(s + ink.x1.max(advance) * k);
    let under = to - from;
    // How far the path, or the glyph's edges where they turn more, turns under the glyph; none: it
    // lies straight already. The turns of its stretches are added up, so a stretch that turns back
    // does not cancel the one before it.
    let directions = |i: usize| {
        let at = from + under * i as f64 / TURN_STRETCHES as f64;
        let along = ap.at(hold(at)).1;
        // Rainbow's edges turn with the path, and Skew's not at all.
        (along, if matches!(edges, BendEdges::Center(_)) { bend_edge(ap, at, edges, stretch).1 } else { along })
    };
    let mut prev = directions(0);
    let turns = (1..=TURN_STRETCHES).map(|i| {
        let b = directions(i);
        let a = std::mem::replace(&mut prev, b);
        let turn = |a: Vec2, b: Vec2| a.cross(b).atan2(a.dot(b)).abs();
        turn(a.0, b.0).max(turn(a.1, b.1))
    });
    let curvature = bend_curvature(turns, under, edges)?;
    let map = |q: Point| {
        let (p, down) = bend_edge(ap, s + q.x * k, edges, stretch);
        p + down * (q.y + rise)
    };
    // Pieces short enough that mapping a piece's control points stays within the tolerance: the
    // error of a piece of length L under curvature c, at height y, is about L² c (1 + |y| c) / 8.
    let height = ink.y0.abs().max(ink.y1.abs()) + rise.abs();
    let piece = ((8.0 * BEND_TOLERANCE) / (curvature * (1.0 + height * curvature))).sqrt();
    let pieces = |a: Point, b: Point| -> usize {
        let n = ((b - a).hypot() / piece).ceil();
        if n.is_finite() { (n as usize).clamp(1, BEND_PIECES) } else { BEND_PIECES }
    };
    let mut out = BezPath::new();
    let (mut start, mut cur) = (Point::ZERO, Point::ZERO);
    let line = |out: &mut BezPath, from: Point, to: Point| {
        let n = pieces(from, to);
        for i in 1..=n {
            out.line_to(map(from.lerp(to, i as f64 / n as f64)));
        }
    };
    for el in pen.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                out.move_to(map(p));
                (start, cur) = (p, p);
            }
            PathEl::LineTo(p) => {
                line(&mut out, cur, p);
                cur = p;
            }
            PathEl::QuadTo(p1, p2) => {
                let c = kurbo::QuadBez::new(cur, p1, p2).raise();
                let n = pieces(cur, p1).max(pieces(p1, p2));
                for i in 0..n {
                    let q = c.subsegment(i as f64 / n as f64..(i + 1) as f64 / n as f64);
                    out.curve_to(map(q.p1), map(q.p2), map(q.p3));
                }
                cur = p2;
            }
            PathEl::CurveTo(p1, p2, p3) => {
                let c = kurbo::CubicBez::new(cur, p1, p2, p3);
                let n = pieces(cur, p1).max(pieces(p1, p2)).max(pieces(p2, p3));
                for i in 0..n {
                    let q = c.subsegment(i as f64 / n as f64..(i + 1) as f64 / n as f64);
                    out.curve_to(map(q.p1), map(q.p2), map(q.p3));
                }
                cur = p3;
            }
            PathEl::ClosePath => {
                if (cur - start).hypot() > 1e-12 {
                    line(&mut out, cur, start);
                }
                out.close_path();
                cur = start;
            }
        }
        if out.elements().len() > BEND_MAX_ELEMENTS {
            return None;
        }
    }
    let finite = |p: Point| p.x.is_finite() && p.y.is_finite();
    out.elements()
        .iter()
        .all(|el| match *el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => finite(p),
            PathEl::QuadTo(a, b) => finite(a) && finite(b),
            PathEl::CurveTo(a, b, c) => finite(a) && finite(b) && finite(c),
            PathEl::ClosePath => true,
        })
        .then_some(out)
}

/// Glyphs in joining scripts join their neighbors. Spaces, inline art, and turned glyphs stand on their own.
fn joins(g: &SGlyph) -> bool {
    g.cursive && !g.ch.is_whitespace() && !g.is_space() && g.inline.is_none() && g.turn.is_none()
}

/// Does `effect` keep joined letters together by bending each one along the path?
fn bends_joined(effect: PathEffect) -> bool {
    matches!(effect, PathEffect::Rainbow | PathEffect::Skew | PathEffect::Gravity)
}

/// Where the vertical edges of a joined letter point with an `effect` that bends it along a path whose
/// center is `center` ([`bends_joined`]).
fn bend_edges(effect: PathEffect, center: Point) -> BendEdges {
    match effect {
        PathEffect::Skew => BendEdges::Upright,
        PathEffect::Gravity => BendEdges::Center(center),
        PathEffect::Rainbow | PathEffect::Ribbon3d | PathEffect::StairStep => BendEdges::Across,
    }
}

/// Where a glyph of a block of joined glyphs stands: the distance along the path of the point under
/// the middle of the block's baseline, and how far along that baseline (glyph space) from its middle
/// the glyph starts.
type InBlock = (f64, f64);

/// How far along `path` each of its subpaths ends; empty for a path with one.
fn subpath_ends(path: &PathData) -> Vec<f64> {
    if path.subpaths.len() < 2 {
        return Vec::new();
    }
    let mut end = 0.0;
    path.subpaths
        .iter()
        .map(|sp| {
            end += ArcPath::new(&PathData::single(sp.clone())).len();
            end
        })
        .collect()
}

/// Wrap a distance around a closed path.
fn wrap_distance(ap: &ArcPath, s: f64) -> f64 {
    if ap.is_closed() && ap.len() > 0.0 { s.rem_euclid(ap.len()) } else { s }
}

/// Which subpath `s` along `ap` is on, where its subpaths end at `ends` ([`subpath_ends`]).
fn subpath_at(ap: &ArcPath, ends: &[f64], s: f64) -> usize {
    let s = wrap_distance(ap, s);
    ends.partition_point(|&end| end <= s)
}

/// The stretch of `ap` that the subpath under `middle` takes, up to just short of its end, which
/// [`ArcPath::at`] puts on the next subpath; `None` for a path with one subpath. On the round of a
/// closed path that `middle` is on.
fn subpath_stretch(ap: &ArcPath, ends: &[f64], middle: f64) -> Option<(f64, f64)> {
    let i = subpath_at(ap, ends, middle).min(ends.len().checked_sub(1)?);
    let start = i.checked_sub(1).map_or(0.0, |before| ends[before]);
    let round = middle - wrap_distance(ap, middle);
    Some((round + start, round + (ends[i] - 1e-6).max(start)))
}

/// What a glyph's [`GlyphBend`] takes from the letter it bends with.
#[derive(Clone, Copy)]
struct BendMetrics {
    step: f64,
    advance: f64,
    /// The stretch of the path the letter's subpath takes ([`subpath_stretch`]).
    stretch: Option<(f64, f64)>,
}

/// Checks whether a glyph's step stays on one subpath and does not cross the compound path's wrap.
fn on_one_subpath(ap: &ArcPath, ends: &[f64], s: f64, step: f64) -> bool {
    let (from, to) = (s + step * 1e-6, s + step * (1.0 - 1e-6));
    ends.is_empty()
        || (subpath_at(ap, ends, from) == subpath_at(ap, ends, to)
            && (!ap.is_closed() || (0.0..ap.len()).contains(&(wrap_distance(ap, from) + (to - from)))))
}

/// Computes bend metrics for the glyphs `placed` from `s0`. A mark takes the metrics of the nearest
/// letter in its cluster, or a step and an advance of 1 without one. Glyphs whose letter crosses
/// subpaths get `None`.
fn bend_metrics(placed: &[(&SGlyph, f64)], ap: &ArcPath, ends: &[f64], s0: f64) -> Vec<Option<BendMetrics>> {
    let mut metrics = Vec::with_capacity(placed.len());
    let mut x = 0.0;
    for cluster in placed.chunk_by(|a, b| a.0.byte == b.0.byte) {
        let first = metrics.len();
        let mut letter = None;
        for &(g, step) in cluster {
            let s = s0 + x;
            let i = metrics.len();
            let at = |bend_step, advance| {
                on_one_subpath(ap, ends, s, step).then(|| BendMetrics {
                    step: bend_step,
                    advance,
                    stretch: subpath_stretch(ap, ends, s + step * 0.5),
                })
            };
            let bend = if g.mark {
                letter.map_or_else(|| at(1.0, 1.0), |j: usize| metrics[j])
            } else {
                let bend = at(step, g.adv);
                // Reassign the preceding marks that are closer to this letter. Ties stay left.
                let nearer = letter.map_or(first, |j| j + (i - j) / 2 + 1);
                metrics[nearer..].fill(bend);
                letter = Some(i);
                bend
            };
            metrics.push(bend);
            x += step;
        }
    }
    metrics
}

/// The block each of the glyphs `placed` is in, each with its step along the path from `s0`. A block
/// is a run of glyphs side by side that join in one paragraph and on one subpath: `joins_in` gets a
/// glyph and the middle of its step along the path, and gives the two. `None` for the others.
fn joined_blocks(placed: &[(&SGlyph, f64)], s0: f64, joins_in: impl Fn(&SGlyph, f64) -> Option<(usize, usize)>) -> Vec<Option<InBlock>> {
    let mut at = s0;
    let joined: Vec<Option<(usize, usize)>> = placed
        .iter()
        .map(|&(g, step)| {
            at += step;
            joins_in(g, at - step * 0.5)
        })
        .collect();
    let mut blocks = Vec::with_capacity(placed.len());
    let (mut rest, mut at) = (placed, s0);
    for run in joined.chunk_by(|a, b| a == b) {
        let (block, after) = rest.split_at(run.len());
        rest = after;
        let along: f64 = block.iter().map(|(_, step)| step).sum();
        let width: f64 = block.iter().map(|(g, _)| g.adv).sum();
        let mut x = -width * 0.5;
        for (g, _) in block {
            blocks.push(run.first().copied().flatten().map(|_| (at + along * 0.5, x)));
            x += g.adv;
        }
        at += along;
    }
    blocks
}

/// How the effect keeps joined glyphs together, for each glyph on the path; both are empty for type
/// without joining letters.
#[derive(Default)]
struct JoinedLayout {
    /// With 3D Ribbon and Stair Step ([`joined_blocks`]).
    blocks: Vec<Option<InBlock>>,
    /// With Rainbow, Skew and Gravity ([`bend_metrics`]).
    bends: Vec<Option<BendMetrics>>,
}

/// The [`JoinedLayout`] of the glyphs `placed` from `s0`, each with its step along the path. `hides`:
/// the glyphs before the path's start draw nothing and are in no block. Without an `effect`, as in
/// vertical type, joined glyphs are not kept together.
fn joined_layout<'a>(
    placed: impl Iterator<Item = (&'a SGlyph, f64)> + Clone,
    path: &PathData,
    ap: &ArcPath,
    paras: &[Range<usize>],
    s0: f64,
    hides: bool,
    effect: Option<PathEffect>,
) -> JoinedLayout {
    let Some(effect) = effect.filter(|_| placed.clone().any(|(g, _)| joins(g))) else {
        return JoinedLayout::default();
    };
    let ends = subpath_ends(path);
    let placed: Vec<_> = placed.collect();
    if bends_joined(effect) {
        JoinedLayout { bends: bend_metrics(&placed, ap, &ends, s0), ..JoinedLayout::default() }
    } else {
        let blocks = joined_blocks(&placed, s0, |g, middle| {
            (joins(g) && !(hides && middle < 0.0)).then(|| (paras.partition_point(|p| p.start <= g.byte), subpath_at(ap, &ends, middle)))
        });
        JoinedLayout { blocks, ..JoinedLayout::default() }
    }
}

/// The least sine of the angle between the path and a glyph's vertical edges under Gravity (about
/// 0.06°). Closer to the path than that the glyph would have no height left to draw.
const GRAVITY_MIN_SINE: f64 = 1e-3;

/// The unit vector down Gravity's vertical edges `away` from the path's center, where the path runs in
/// direction `dir`: on the line from the center, with up on the glyph's up side. With it, the sine
/// (0 to 1) of its angle to the path. `None` at the center itself.
fn down_from_center(away: Vec2, dir: Vec2) -> Option<(Vec2, f64)> {
    let far = away.hypot();
    if !(far.is_finite() && far > 1e-9) {
        return None;
    }
    let up = away / far;
    let sine = up.dot(Vec2::new(dir.y, -dir.x));
    Some((-up * sine.signum(), sine.abs()))
}

/// Gravity's axes for a glyph whose baseline's middle is `away` from the path's center, where the
/// path runs in direction `dir`: x along the path, vertical edges on the line from the center, on
/// the glyph's up side. `None` where no such glyph can be drawn: at the center itself, and where
/// the line from the center runs along the path, as it does everywhere on a straight one.
fn gravity(away: Vec2, dir: Vec2) -> Option<Affine> {
    let (down, _) = down_from_center(away, dir).filter(|&(_, sine)| sine >= GRAVITY_MIN_SINE)?;
    Some(Affine::new([dir.x, dir.y, down.x, down.y, 0.0, 0.0]))
}

/// Glyphs in a row, each taking its step: how far the row takes the line (`sum`), and how far past
/// where its first glyph starts the farthest of their ends is (`far`).
#[derive(Clone, Copy)]
struct Reach {
    sum: f64,
    far: f64,
}

impl Reach {
    /// No glyphs.
    const NONE: Self = Self { sum: 0.0, far: f64::NEG_INFINITY };

    /// One glyph.
    fn step(step: f64) -> Self {
        Self { sum: step, far: step }
    }

    /// The glyphs of `self` followed by those of `next`.
    fn then(self, next: Self) -> Self {
        Self { sum: self.sum + next.sum, far: self.far.max(self.sum + next.far) }
    }
}

/// The reach of the glyphs at some of `n` positions in a row (a segment tree): a glyph is put at
/// its position in O(log n), and the reach of the glyphs in a range of positions is found in O(log n).
struct Reaches {
    size: usize,
    nodes: Vec<Reach>,
}

impl Reaches {
    fn new(n: usize) -> Self {
        let size = n.next_power_of_two();
        Self { size, nodes: vec![Reach::NONE; 2 * size] }
    }

    fn node(&self, k: usize) -> Reach {
        self.nodes.get(k).copied().unwrap_or(Reach::NONE)
    }

    /// Puts a glyph that takes `step` at position `at`.
    fn put(&mut self, at: usize, step: f64) {
        let mut k = self.size + at;
        let Some(leaf) = self.nodes.get_mut(k) else { return };
        *leaf = Reach::step(step);
        while k > 1 {
            k /= 2;
            let joined = self.node(2 * k).then(self.node(2 * k + 1));
            if let Some(node) = self.nodes.get_mut(k) {
                *node = joined;
            }
        }
    }

    /// The reach of the glyphs put at positions `range`, in order.
    fn of(&self, range: Range<usize>) -> Reach {
        let (mut left, mut right) = (Reach::NONE, Reach::NONE);
        let (mut a, mut b) = (range.start.min(self.size) + self.size, range.end.min(self.size) + self.size);
        while a < b {
            if a % 2 == 1 {
                left = left.then(self.node(a));
                a += 1;
            }
            if b % 2 == 1 {
                b -= 1;
                right = self.node(b).then(right);
            }
            (a, b) = (a / 2, b / 2);
        }
        left.then(right)
    }
}

/// Whether a glyph whose character has bidi class `class` goes to its paragraph's level when the
/// line ends with it and the characters after it like it (UAX #9 L1): whitespace and isolate
/// controls, and the embedding controls and boundary neutrals, which `unicode_bidi` treats the same.
fn trails(class: BidiClass) -> bool {
    use unicode_bidi::BidiClass::{BN, FSI, LRE, LRI, LRO, PDF, PDI, RLE, RLI, RLO, WS};
    matches!(class, WS | FSI | LRI | RLI | PDI | RLE | LRE | RLO | LRO | PDF | BN)
}

/// Measures every start of the text in reading order, shortest first, in O(n log n) for n glyphs:
/// `visit(end, reach)` gets the byte each start ends at (a glyph's byte; the whole text is not
/// visited) and the reach of its glyphs in its own visual order when each glyph `g` takes `step(g)`.
///
/// The visual order of a start of a paragraph keeps the order its glyphs have in the whole
/// paragraph (UAX #9 L2 reorders by the levels between two glyphs only), except for the glyphs
/// that L1 sets to the paragraph's level at the end of the start: those come after the rest in a
/// left-to-right paragraph and before it, last first, in a right-to-left one. The glyphs are put at
/// their positions in the whole text's visual order one start after another.
fn each_start(shaped: &[(Range<usize>, Option<BidiInfo<'_>>, Vec<SGlyph>)], step: impl Fn(&SGlyph) -> f64, mut visit: impl FnMut(usize, Reach)) {
    let total = shaped.iter().map(|(_, _, glyphs)| glyphs.len()).sum();
    let mut reaches = Reaches::new(total);
    let mut last_byte = None;
    let mut para_at = 0;
    for (pr, bidi, glyphs) in shaped {
        // Where each glyph of the paragraph is in the whole text's visual order.
        let mut at = vec![para_at; glyphs.len()];
        for (v, i) in visual_order(bidi.as_ref(), pr.start, pr.clone(), glyphs).into_iter().enumerate() {
            if let Some(p) = at.get_mut(i) {
                *p = para_at + v;
            }
        }
        let para_rtl = bidi.as_ref().and_then(|b| b.paragraphs.first()).map(|p| p.level.is_rtl());
        // The glyphs at the end of the start so far that L1 sets to the paragraph's level, their
        // reach in visual order, and the reach of the cluster being added to them.
        let mut held: Vec<(usize, f64)> = Vec::new();
        let (mut trailing, mut cluster) = (Reach::NONE, Reach::NONE);
        let mut prev: Option<&SGlyph> = None;
        for (g, &p) in glyphs.iter().zip(&at) {
            // A cluster is a glyph and those after it at its byte (a list marker's apart).
            let joins = prev.is_some_and(|q| q.byte == g.byte && (q.len == 0) == (g.len == 0));
            if !joins {
                trailing = match para_rtl {
                    Some(true) => cluster.then(trailing),
                    _ => trailing.then(cluster),
                };
                cluster = Reach::NONE;
            }
            if last_byte != Some(g.byte) {
                // The start that ends before this glyph.
                let reach = match para_rtl {
                    _ if held.is_empty() => reaches.of(0..total),
                    Some(true) => reaches.of(0..para_at).then(trailing).then(reaches.of(para_at..total)),
                    _ => reaches.of(0..total).then(trailing),
                };
                visit(g.byte, reach);
                last_byte = Some(g.byte);
            }
            let s = step(g);
            // Every character of the glyph's cluster is one that trails.
            let from = g.byte.saturating_sub(pr.start);
            let classes = bidi.as_ref().and_then(|b| b.original_classes.get(from..from + g.len));
            if para_rtl.is_some() && g.len > 0 && classes.is_some_and(|c| c.iter().copied().all(trails)) {
                held.push((p, s));
                cluster = cluster.then(Reach::step(s));
            } else {
                for (q, s) in held.drain(..) {
                    reaches.put(q, s);
                }
                (trailing, cluster) = (Reach::NONE, Reach::NONE);
                reaches.put(p, s);
            }
            prev = Some(g);
        }
        // The whole paragraph is in its own visual order.
        for (q, s) in held.drain(..) {
            reaches.put(q, s);
        }
        para_at += glyphs.len();
    }
}

/// The end (a byte) of the longest start of the text, in reading order, whose glyphs fit when each
/// takes its advance: `fits(w, far)` says whether glyphs in visual order that take `w` along the
/// path, the farthest of their ends `far` past where the first starts, fit. `first` is the first
/// glyph's byte, where nothing is laid out. A start can fit where a shorter one doesn't, after a
/// glyph that takes the line back, so every start is measured ([`each_start`]).
fn longest_fitting_start(shaped: &[(Range<usize>, Option<BidiInfo<'_>>, Vec<SGlyph>)], first: usize, fits: impl Fn(f64, f64) -> bool) -> usize {
    let mut longest = first;
    each_start(
        shaped,
        |g| g.adv,
        |byte, reach| {
            if fits(reach.sum, reach.far) {
                longest = byte;
            }
        },
    );
    longest
}

/// The ends (bytes) of the starts of the text, in reading order, shortest first, that can fit on a
/// path of length `len` with `spacing`: those whose glyphs, in their own visual order, reach at most
/// `len` past where the first starts when each takes the least step it can. A glyph's step is at
/// least a quarter of its advance with spacing, and its advance otherwise ([`path_steps`]); a line
/// starts no earlier than its span with the hang at its start, and every glyph that fits ends within
/// that span with both hangs, which is no longer than the path. The start before the first glyph,
/// where nothing is laid out, is always one of them.
fn starts_that_can_fit(shaped: &[(Range<usize>, Option<BidiInfo<'_>>, Vec<SGlyph>)], spacing: f64, len: f64) -> Vec<usize> {
    let least = |g: &SGlyph| if spacing != 0.0 && g.adv > 1e-9 { g.adv * 0.25 } else { g.adv };
    let mut starts = Vec::new();
    each_start(shaped, least, |byte, reach| {
        // A little room for sums added in another order than where the glyphs are placed.
        if reach.far <= len + 1e-5 || reach.far.is_nan() {
            starts.push(byte);
        }
    });
    starts
}

/// The most starts of overflowing right-to-left type on a path that are arranged one by one, from
/// the longest, when a glyph takes the line back ([`longest_start_tried`]).
const PATH_START_TRIES: usize = 32;

/// The longest of `starts` (ends of starts, shortest first, the first of which fits) for which
/// `fits` holds, arranging at most `tries` of them one by one, from the longest. When none of those
/// fits, a binary search among the rest finds one that fits with O(log n) more arrangements; as a
/// longer start can fit where a shorter one doesn't, that one is not always the longest that fits.
/// `None` when there are no starts.
fn longest_start_tried(starts: &[usize], tries: usize, mut fits: impl FnMut(usize) -> bool) -> Option<usize> {
    let rest = starts.len().saturating_sub(tries);
    if let Some(&byte) = starts.get(rest..).unwrap_or_default().iter().rev().find(|&&byte| fits(byte)) {
        return Some(byte);
    }
    // `starts[fit]` fits; `starts[over]` was tried or doesn't.
    let (mut fit, mut over) = (0, rest);
    while over > fit + 1 {
        let mid = fit + (over - fit) / 2;
        if starts.get(mid).is_some_and(|&byte| fits(byte)) {
            fit = mid;
        } else {
            over = mid;
        }
    }
    starts.get(fit).copied()
}

#[cfg(test)]
thread_local! {
    /// How many times type on a path arranged glyphs on its path on this thread ([`path_arrangements`]).
    static ARRANGEMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times type on a path arranged glyphs on its path on this thread.
#[cfg(test)]
pub(crate) fn path_arrangements() -> usize {
    ARRANGEMENTS.get()
}

#[cfg(test)]
thread_local! {
    /// Set while [`layout_trying_each_start`] lays text out.
    static EACH_START: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`layout`](super::layout) arranging every start of overflowing right-to-left type on a path in
/// turn, from the longest, until one fits: the reference the search for the longest start is
/// compared with.
#[cfg(test)]
pub(crate) fn layout_trying_each_start(db: &crate::fontdb::FontDb, t: &TextObject) -> crate::TextLayout {
    EACH_START.set(true);
    let l = super::layout(db, t);
    EACH_START.set(false);
    l
}

/// For type that starts before its open path `ap` (`lead`), a glyph whose middle is `mid` along the
/// path and falls before the path's start is not drawn, as SVG 2 lays out text on a path
/// (https://www.w3.org/TR/SVG2/text.html#TextLayoutPath): glyph `at` keeps its place in the layout
/// for the caret, with no length at the path's start (moved off the path by `rise`, as Align to Path
/// moves the glyph), and draws nothing ([`crate::PositionedGlyph::off_path`]). True when it is hidden.
fn hide_before_open_path(cx: &mut Ctx<'_>, ap: &ArcPath, lead: bool, at: usize, mid: f64, rise: f64) -> bool {
    if !lead || ap.is_closed() || mid >= 0.0 {
        return false;
    }
    let (p, dir) = ap.at(0.0);
    let start = p + Vec2::new(-dir.y, dir.x) * rise;
    if let Some(glyph) = cx.out.glyphs.get_mut(at) {
        glyph.origin = start;
        glyph.advance = 0.0;
        glyph.width = 0.0;
        glyph.width_start = 0.0;
        glyph.outline = BezPath::new();
        glyph.image = None;
        glyph.colour = None;
        // A ligature's caret stops stay, at the path's start with the glyph.
        for c in &mut glyph.carets {
            c.1 = 0.0;
        }
        glyph.off_path = true;
        glyph.path_at = glyph.path_at.map(|_| 0.0);
    }
    cx.out.inlines.retain(|i| i.glyph != at);
    true
}

/// Kurikaeshi Moji Shori: type on a path is one line, which starts with the first character of its
/// first paragraph `pr` (shaped as `glyphs`). When that paragraph continues from the frame before
/// and has the setting on, a repeat mark there is drawn as the character before it in the frames
/// before ([`TextObject::first_para_lead`]): its glyph in `glyphs` is replaced, and the mark's byte
/// and the character drawn are returned.
fn line_start_repeat(cx: &Ctx<'_>, t: &TextObject, pr: &Range<usize>, glyphs: &mut [SGlyph]) -> Option<(usize, char)> {
    if !t.first_para_continues || !t.para_at(0).kurikaeshi_moji_shori {
        return None;
    }
    let at = glyphs.iter().position(|g| g.len > 0 && g.byte == pr.start)?;
    let (glyph, c) = repeat_mark_glyph(cx, glyphs.get(at)?, glyphs.get(at + 1), || Some(t.first_para_lead))?;
    let g = glyphs.get_mut(at)?;
    *g = glyph;
    Some((g.byte, c))
}

/// Justification…: paragraph `pi`'s glyphs at its Desired word and letter spacing and glyph scaling
/// (vertical type is not glyph scaled), with the Desired Glyph Scaling of each glyph it scales put
/// in `scales` by byte offset. Type on a path is one line that is never justified to a width, so
/// Minimum and Maximum are not used.
fn set_desired(cx: &Ctx<'_>, t: &TextObject, pi: usize, glyphs: &mut [SGlyph], scales: &mut HashMap<usize, f64>) {
    let flex = apply_desired(glyphs, &t.layout_justification(t.para_at(pi)), !cx.vertical);
    scales.extend(glyphs.iter().zip(&flex).filter(|(_, f)| f.scale != 1.0).map(|(g, f)| (g.byte, f.scale)));
}

/// Records on the glyph just drawn for `g` the Desired Glyph Scaling it is drawn at (`scales`, by
/// byte offset). A list marker's glyphs (no length) share their paragraph's first byte and are not
/// scaled.
fn record_scale(cx: &mut Ctx<'_>, g: &SGlyph, scales: &HashMap<usize, f64>) {
    let scale = if g.len > 0 { scales.get(&g.byte).copied() } else { None };
    if let (Some(scale), Some(out)) = (scale, cx.out.glyphs.last_mut()) {
        out.scale = scale;
    }
}

/// Records on the glyph just drawn how far along the path its advance starts, in type with Spacing
/// ([`crate::PositionedGlyph::path_at`]).
fn record_path_at(cx: &mut Ctx<'_>, spacing: f64, start: f64) {
    if let Some(out) = cx.out.glyphs.last_mut().filter(|_| spacing != 0.0) {
        out.path_at = Some(start);
    }
}

/// Lay type on a path out along `path` (text space), between its brackets.
pub(super) fn on_path(cx: &mut Ctx<'_>, paras: &[Range<usize>], t: &TextObject, path: &PathData) {
    cx.out.on_path = true;
    // Type on a path is one line: the first paragraph's attributes align it.
    let para = t.para_at(0);
    // The first paragraph's direction. In horizontal type it aligns the line (Auto) and sets the
    // caret's.
    let mut para_rtl = None;
    let mut shaped = Vec::new();
    let markers = list_markers(t, paras);
    // The Desired Glyph Scaling each scaled glyph is drawn at, by its byte offset.
    let mut scales = HashMap::new();
    for (pi, pr) in paras.iter().enumerate() {
        let text = cx.text;
        let bidi = para_bidi_with(text.get(pr.clone()).unwrap_or_default(), para.direction, &cx.char_directions(pr));
        para_rtl.get_or_insert(is_rtl(bidi.as_ref(), para.direction));
        let mut glyphs = cx.shape_para(pr.clone(), bidi.as_ref(), t.para_at(pi));
        // Justification…, before anything measures the glyphs along the path.
        set_desired(cx, t, pi, &mut glyphs, &mut scales);
        // Bullets and numbers: a list paragraph's text starts after its marker here too, unless
        // the paragraph continues from the frame before in its thread.
        if pi > 0 || !t.first_para_continues {
            let marker_text = markers.get(pi).and_then(Option::as_deref);
            cx.prepend_marker(pr, t.para_at(pi), marker_text, is_rtl(bidi.as_ref(), para.direction) && !cx.vertical, &mut glyphs);
        }
        shaped.push((pr.clone(), bidi.filter(|b| b.has_rtl() && !cx.vertical), glyphs));
    }
    // Kurikaeshi Moji Shori: the repeat mark that starts the line, recorded when its glyph is drawn.
    let mut repeat = shaped.first_mut().and_then(|(pr, _, glyphs)| line_start_repeat(cx, t, pr, glyphs));
    let para_rtl = para_rtl.unwrap_or(false);
    let rtl = para_rtl && !cx.vertical;
    // The text before byte `cut` in visual order, as area type reorders each line it breaks.
    let visual = |cut: usize| {
        let mut sg = Vec::new();
        for (pr, bidi, glyphs) in &shaped {
            let n = glyphs.iter().take_while(|g| g.byte < cut).count();
            let line = glyphs.get(..n).unwrap_or_default();
            let end = glyphs.get(n).map_or(pr.end, |g| g.byte);
            sg.extend(visual_order(bidi.as_ref(), pr.start, pr.start..end, line).into_iter().filter_map(|i| line.get(i).cloned()));
        }
        sg
    };
    let text_len = cx.text.len();
    let mut sg = visual(text_len);
    // A path out of range holds no text, as a path with no length holds none.
    let ap = if in_range(&path.to_bezpath()) { ArcPath::new(path) } else { ArcPath::default() };
    let m = Metrics::max(&sg).map(|m| (m.asc, m.desc)).unwrap_or_else(|| {
        let s = style_metrics(cx.face_at(0).as_deref(), cx.style_at(0));
        (s.0, s.1)
    });
    // Vertical type: the caret and the selection span the column, half its em on each side of the
    // line Align to Path puts the baseline on.
    let m = if cx.vertical {
        let half = sg.iter().map(|g| g.face.units_per_em() * g.sx * 0.5).fold(f64::NAN, f64::max);
        let half = if half.is_finite() { half } else { cx.style_at(0).size * 0.5 };
        (half, half)
    } else {
        m
    };
    if ap.is_empty() {
        cx.out.overflow = !sg.is_empty();
        cx.out.lines.push(LineInfo {
            rtl,
            para_rtl,
            baseline: 0.0,
            x0: 0.0,
            x1: 0.0,
            trailing: 0.0,
            ascent: m.0,
            descent: m.1,
            first_baseline: 0.0,
            start: 0,
            end: 0,
            glyph_start: 0,
            glyph_end: 0,
            avail: (0.0, 0.0),
            region: 0,
        });
        return;
    }
    let centre = path.bounds().unwrap_or_default().center();
    let (from, to) = t.kind.path_span().unwrap_or((0.0, 1.0));
    // On an open path the text may start before the path's start: the span runs from there, so
    // Dynamic Text fills it to the end bracket, and the drawn text runs from the path's start to the
    // end bracket.
    let from = t.kind.path_text_start().unwrap_or(from);
    let lead = t.kind.starts_before_path();
    let s_start = from * ap.len();
    let avail = (to - from) * ap.len();
    let spacing = if t.path_spacing.is_finite() { t.path_spacing } else { 0.0 };
    // Optical Margin Alignment and Roman Hanging Punctuation: the brackets are the margins, and the
    // glyphs at the line's ends hang outside them by `hang_l` and `hang_r`, measured along the path.
    // The line is aligned in a span that much longer at each end, and the glyphs that hang at the
    // end (`hung_r` of them) do not make it overflow past the end bracket. On an open path a hang
    // stops at the path's end. On a closed path the two hangs together take at most the stretch
    // between the end and start brackets: the end where the line is placed takes its share first.
    // A centered line's ends each get up to half of it, and either end takes what the other leaves.
    // The hangs are measured on the steps the glyphs take where the line is placed. A right-to-left
    // line is read from right to left ([`optical_hangs_rtl`]); in vertical type `sg` is in text order.
    let hanging = t.optical_margin || para.roman_hanging;
    let hangs = |sg: &[SGlyph], steps: &[f64]| {
        if !hanging {
            return (0.0, 0.0, 0);
        }
        let share: fn(&SGlyph) -> f64 = if t.optical_margin { optical_share } else { roman_share };
        // A list marker (the glyphs of length 0) does not hang: it is counted with no width.
        let line: Vec<(&SGlyph, f64)> = sg.iter().zip(steps).map(|(g, &step)| (g, if g.len == 0 { 0.0 } else { step })).collect();
        let (l, r, _, hung_r) = if rtl { optical_hangs_rtl(&line, share) } else { optical_hangs(&line, share) };
        let (l, r) = if ap.is_closed() {
            let gap = (ap.len() - avail).max(0.0);
            match para.justify {
                j if matches!(j, Justify::Right | Justify::JustifyRight) || (rtl && j == Justify::Auto) => {
                    let r = r.min(gap);
                    (l.min(gap - r), r)
                }
                Justify::Center | Justify::JustifyCenter => {
                    let l = l.min(gap - r.min(gap * 0.5));
                    (l, r.min(gap - l))
                }
                _ => {
                    let l = l.min(gap);
                    (l, r.min(gap - l))
                }
            }
        } else {
            (l.min(s_start.max(0.0)), r.min((ap.len() - s_start - avail).max(0.0)))
        };
        (l, r, hung_r)
    };
    // Where a line that takes `w` along the path starts, aligned in the span with the hangs.
    let align = |w: f64, (l, r, _): (f64, f64, usize)| {
        let (lo, room) = (s_start - l, avail + l + r);
        match para.justify {
            Justify::Auto if rtl => lo + (room - w).max(0.0),
            Justify::Center | Justify::JustifyCenter => lo + ((room - w) * 0.5).max(0.0),
            Justify::Right | Justify::JustifyRight => lo + (room - w).max(0.0),
            _ => lo,
        }
    };
    // The tracking after the line's last character, along the path, which its alignment leaves
    // out of the length it aligns, as point and area type leave it out of their width (#6610): the
    // page of users' `.ai` files centres tracked type on a path so. The tracking stays in the last
    // glyph's step, and what fits is judged with the line placed with it counted, so the same text
    // fits as before. A line that ends in a space or whose last character hangs, and vertical and
    // right-to-left lines, keep it.
    let vertical = cx.vertical;
    // 3D Ribbon and Stair Step place glyphs that join as one block, with the middle of its
    // baseline on the path, so the letters keep the shape they have on a straight line and their
    // joins stay closed.
    let blocked = !vertical && !bends_joined(t.path_effect);
    let in_block = |g: &SGlyph| blocked && joins(g);
    let trailing = |sg: &[SGlyph], steps: &[f64], (_, _, hung_r): (f64, f64, usize)| match (sg.last(), steps.last()) {
        (Some(g), Some(&step)) if !rtl && !vertical && hung_r == 0 && !g.level.is_rtl() && !g.ch.is_whitespace() && g.tracking.is_finite() => {
            // Spacing scales the step a glyph with an advance takes, its tracking with it.
            if g.adv > 1e-9 { g.tracking * step / g.adv } else { g.tracking }
        }
        _ => 0.0,
    };
    // Where a line of glyphs `sg` that take `steps` starts with the tracking counted, where it
    // starts without it, and how far before and past the first it may start. A glyph is set where
    // the middle of its step falls, so on an open path the line moves no further than keeps the
    // middle of every step on the path: the farthest one at the end (not always the last's when a
    // step goes back), even where the last character's tracking is wider than its glyph, and the
    // nearest one at the start, where negative tracking moves the line back (unless the text
    // starts before the path: the glyphs before it are hidden).
    // `shifted`: whether the tracking is left out; if not, the line starts where it would with it.
    let place = |sg: &[SGlyph], steps: &[f64], hung: (f64, f64, usize), shifted: bool| {
        let total: f64 = steps.iter().sum();
        let before = align(total, hung);
        let (back, on) = if ap.is_closed() {
            (f64::NEG_INFINITY, f64::INFINITY)
        } else {
            let mut x = 0.0;
            let (nearest, farthest) = steps.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &step| {
                x += step;
                let middle = x - step * 0.5;
                (lo.min(middle), hi.max(middle))
            });
            let back = if lead { f64::NEG_INFINITY } else { (-before - nearest).min(0.0) };
            (back, (ap.len() - before - farthest).max(0.0))
        };
        let tracking = if shifted { trailing(sg, steps, hung) } else { 0.0 };
        (before, before + (align(total - tracking, hung) - before).max(back).min(on), (back, on))
    };
    // The glyphs `sg` arranged on the path: their steps, where the first starts, the hangs, and how
    // far the tracking after the last character moves that start along the path (0 unless
    // `shifted`).
    let arrange = |sg: &[SGlyph], shifted: bool| {
        #[cfg(test)]
        ARRANGEMENTS.set(ARRANGEMENTS.get() + 1);
        let mut steps = path_steps(&ap, sg, s_start, spacing, in_block);
        let mut hung = hangs(sg, &steps);
        let mut s0 = place(sg, &steps, hung, shifted).1;
        if spacing != 0.0 && s0 != s_start {
            // Spaced from where the alignment puts them, the curve under them is another. That
            // changes the glyphs' steps, so what the line takes and what hangs, and the line is
            // placed again from the new steps until it stays where it is (at most 8 times).
            steps = path_steps(&ap, sg, s0, spacing, in_block);
            for _ in 0..8 {
                hung = hangs(sg, &steps);
                let moved = place(sg, &steps, hung, shifted).1;
                if (moved - s0).abs() < 1e-9 {
                    break;
                }
                s0 = moved;
                steps = path_steps(&ap, sg, s0, spacing, in_block);
            }
        }
        // If the loop never settled, the last steps were measured from `s0`: it keeps the limits
        // for them.
        let (before, _, (back, on)) = place(sg, &steps, hung, shifted);
        let s0 = before + (s0 - before).max(back).min(on);
        (steps, s0, hung, s0 - before)
    };
    // How many of the arranged glyphs fit before one runs past the end bracket (with the hang).
    let fitting = |steps: &[f64], s0: f64, (hang_l, hang_r, hung_r): (f64, f64, usize)| {
        let (lo, room) = (s_start - hang_l, avail + hang_l + hang_r);
        let mut x = 0.0;
        steps
            .iter()
            .enumerate()
            .take_while(|&(k, &step)| {
                let end = if k + hung_r >= steps.len() { room } else { room - hang_r };
                let fit = s0 + x + step - lo <= end + 1e-6;
                x += step;
                fit
            })
            .count()
    };
    // The glyphs `sg`, arranged as `a`, placed with the tracking after the last character counted,
    // where what fits is judged: without Spacing their steps are the same wherever they start, so
    // `a`'s start less the shift; with it, arranged again from there.
    let judged = |sg: &[SGlyph], a: &(Vec<f64>, f64, (f64, f64, usize), f64)| {
        let (steps, s0, hung, back) = a;
        if *back != 0.0 && spacing != 0.0 {
            let (steps, s0, hung, _) = arrange(sg, false);
            (steps, s0, hung)
        } else {
            (steps.clone(), s0 - back, *hung)
        }
    };
    let mut arranged = arrange(&sg, true);
    // What the whole text takes along the path and what the span holds: Dynamic Text's first guess.
    cx.out.path_fill = Some((arranged.0.iter().sum(), avail + arranged.2.0 + arranged.2.1));
    // Where the text that fits ends: before the first glyph that doesn't, which threaded text
    // flows on from, as from the last line of area type.
    let mut fits = text_len;
    // Right-to-left text that overflows keeps the start of its text, not what comes first in visual
    // order: the longest start, in reading order, whose glyphs fit in visual order is laid out.
    if shaped.iter().any(|(_, bidi, _)| bidi.is_some()) && {
        let (steps, s0, hung) = judged(&sg, &arranged);
        fitting(&steps, s0, hung) < sg.len()
    } {
        // Whether the text before byte `cut` fits, arranged as it would be laid out (with the
        // tracking after its last character counted).
        let fits_before = |cut: usize| {
            let sg = visual(cut);
            let (steps, s0, hung, _) = arrange(&sg, false);
            fitting(&steps, s0, hung) == sg.len()
        };
        // The byte at which each start of the text ends, in reading order.
        let mut starts: Vec<usize> = shaped.iter().flat_map(|(_, _, glyphs)| glyphs).map(|g| g.byte).collect();
        starts.dedup();
        let first = starts.first().copied().unwrap_or(text_len);
        // On one straight segment the path doesn't turn, so spacing changes no step.
        let straight = matches!(path.to_bezpath().elements(), [PathEl::MoveTo(_), PathEl::LineTo(_)]);
        #[cfg(test)]
        let each_start = EACH_START.get();
        #[cfg(not(test))]
        let each_start = false;
        fits = if each_start {
            starts.iter().rev().copied().find(|&byte| fits_before(byte)).unwrap_or(first)
        } else if (spacing == 0.0 || straight) && !hanging {
            // Each glyph takes its advance wherever the line is placed.
            longest_fitting_start(&shaped, first, |w, far| align(w, (0.0, 0.0, 0)) - s_start + far <= avail + 1e-6)
        } else if sg.iter().all(|g| g.adv >= 0.0) {
            // No glyph takes the line back: a start fits when a longer one does. The text before
            // `starts[fit]` fits; before `starts[over]` (the whole text at the end) it doesn't.
            let (mut fit, mut over) = (0, starts.len());
            while over - fit > 1 {
                let mid = (fit + over) / 2;
                if fits_before(starts.get(mid).copied().unwrap_or(text_len)) {
                    fit = mid;
                } else {
                    over = mid;
                }
            }
            starts.get(fit).copied().unwrap_or(text_len)
        } else {
            // A glyph that takes the line back can make a start fit where a shorter one doesn't:
            // the starts that can fit the path however their glyphs are spaced are tried from the
            // longest, at most `PATH_START_TRIES` of them before a binary search over the rest.
            longest_start_tried(&starts_that_can_fit(&shaped, spacing, ap.len()), PATH_START_TRIES, &fits_before).unwrap_or(first)
        };
        cx.out.overflow = true;
        sg = visual(fits);
        // The part that fits is placed with the tracking after its last character counted, as
        // text that overflows is.
        arranged = arrange(&sg, false);
    }
    let (judged_steps, judged_s0, judged_hung) = judged(&sg, &arranged);
    let fit = fitting(&judged_steps, judged_s0, judged_hung);
    let (steps, s0) = if fit < sg.len() {
        cx.out.overflow = true;
        fits = sg.get(fit..).and_then(|rest| rest.iter().map(|g| g.byte).min()).unwrap_or(text_len);
        // The glyphs that fit are placed where what fits was judged, as before: the tracking left
        // out belongs to a glyph that isn't drawn.
        (judged_steps, judged_s0)
    } else {
        (arranged.0, arranged.1)
    };
    // Where the line starts along the path, which SVG export anchors aligned type from.
    cx.out.path_start = Some(s0);
    // Align to Path: how far down (glyph space) a glyph moves to run the top of its em box, half the
    // height of the top of its H or the bottom of its font's bounding box along the path instead of its
    // baseline, each glyph by its own face, size and vertical scale. In vertical type the glyph
    // moves half its em (with its horizontal scale) for Ascender and Descender, and stays for Center.
    // An inline graphic moves as a character of its run would, by its run's vertical scale in both.
    let rise_of = |g: &SGlyph| {
        let em = g.face.units_per_em() * if vertical { g.sx } else { g.sy };
        let h = if vertical { PathAlignHeights { top: 0.5, bottom: -0.5, center: 0.0 } } else { g.face.path_align_heights() };
        match t.path_align {
            PathAlign::Baseline => 0.0,
            PathAlign::Ascender => h.top * em,
            PathAlign::Descender => h.bottom * em,
            PathAlign::Center => h.center * em,
        }
    };
    let placed = sg.iter().zip(steps.iter().copied()).take(fit);
    let hides = lead && !ap.is_closed();
    let JoinedLayout { blocks, bends } = joined_layout(placed, path, &ap, paras, s0, hides, (!vertical).then_some(t.path_effect));
    let frame = |s: f64, step: f64, advance: f64, rise: f64, block: Option<InBlock>| {
        let (at, from) = block.unwrap_or((s + step * 0.5, -advance * 0.5));
        let (p, dir) = ap.at(at);
        let angle = dir.y.atan2(dir.x);
        let half = Affine::translate((from, rise));
        // Glyph space: x along the advance, y down from the baseline; `pre` maps it onto the path.
        let pre = match t.path_effect {
            PathEffect::Rainbow => Affine::translate(p.to_vec2()) * Affine::rotate(angle) * half,
            // x axis along the tangent, y axis stays vertical.
            PathEffect::Skew => Affine::translate(p.to_vec2()) * Affine::new([dir.x, dir.y, 0.0, 1.0, 0.0, 0.0]) * half,
            // x axis stays horizontal (facing the path's direction), y axis perpendicular to the path.
            PathEffect::Ribbon3d => {
                let sx = if dir.x < 0.0 { -1.0 } else { 1.0 };
                Affine::translate(p.to_vec2()) * Affine::new([sx, 0.0, -dir.y * sx, dir.x * sx, 0.0, 0.0]) * half
            }
            // Unturned: the left end of a glyph's baseline on the path, or the middle of a block's.
            PathEffect::StairStep if block.is_some() => Affine::translate(p.to_vec2()) * half,
            PathEffect::StairStep => Affine::translate(ap.at(s).0.to_vec2()) * Affine::translate((0.0, rise)),
            // x axis along the tangent; vertical edges point at the path's center, however far that
            // leans the glyph. On a circle that is Rainbow
            // (<https://web.archive.org/web/20220127090635/https://helpx.adobe.com/illustrator/using/creating-type-path.html>),
            // and so is a glyph with no such direction to lean in.
            PathEffect::Gravity => Affine::translate(p.to_vec2()) * gravity(p - centre, dir).unwrap_or_else(|| Affine::rotate(angle)) * half,
        };
        // The caret stands on the baseline: the drawn one of a block and under Gravity, whose lean
        // moves type that Align to Path sets off the path along it too.
        if block.is_some() || t.path_effect == PathEffect::Gravity {
            let [a, b, ..] = pre.as_coeffs();
            return (pre, pre * Point::ZERO, Vec2::new(a, b), b.atan2(a));
        }
        let origin = p - dir * (advance * 0.5) + Vec2::new(-dir.y, dir.x) * rise;
        (pre, origin, dir, angle)
    };
    let edges = bend_edges(t.path_effect, centre);
    let mut x = 0.0;
    // A turned cluster shares one path frame.
    let mut shared = None;
    for (i, (g, &step)) in sg.iter().zip(&steps).take(fit).enumerate() {
        let rise = rise_of(g);
        let s = s0 + x;
        let (pre, origin, angle, middle, start) = match shared {
            Some((end, pre, origin, dir, angle, middle, start, pen)) if i < end => {
                shared = Some((end, pre, origin, dir, angle, middle, start, pen + g.adv));
                (pre * Affine::translate((pen, 0.0)), origin + dir * pen, angle, middle, start + pen)
            }
            _ => {
                let count = if g.turn.is_some() {
                    1 + sg.iter().take(fit).skip(i + 1).take_while(|h| h.byte == g.byte && h.turn.is_some()).count()
                } else {
                    1
                };
                let end = (i + count).min(steps.len());
                let advance = sg[i..end].iter().map(|h| h.adv).sum();
                let step = steps[i..end].iter().sum();
                let block = blocks.get(i).copied().flatten();
                let (pre, origin, dir, angle) = frame(s, step, advance, rise, block);
                let middle = s + step * 0.5;
                let start = block.map_or(middle - advance * 0.5, |(at, from)| at + from);
                shared = (count > 1).then_some((end, pre, origin, dir, angle, middle, start, g.adv));
                (pre, origin, angle, middle, start)
            }
        };
        // A list marker's glyphs (the only glyphs here with no length) are in a row at the byte of
        // their paragraph's start.
        if g.len == 0 {
            let at = cx.out.glyphs.len();
            let starts_paragraph = |b: usize| paras.iter().position(|p| p.start == b);
            match cx.out.markers.last_mut() {
                Some(m) if m.glyphs.end == at && cx.out.glyphs.get(m.glyphs.start).is_some_and(|h| h.byte == g.byte) => m.glyphs.end = at + 1,
                _ => {
                    if let Some(text) = starts_paragraph(g.byte).and_then(|pi| markers.get(pi)).and_then(Option::as_ref) {
                        cx.out.markers.push(ListMarker { glyphs: at..at + 1, tab: at, text: text.clone() });
                    }
                }
            }
            if let Some(m) = cx.out.markers.last_mut().filter(|m| m.glyphs.end == at + 1 && g.ch == '\t') {
                m.tab = at;
            }
        }
        let at = cx.out.glyphs.len();
        cx.emit(g, pre, origin, angle, g.adv, 0);
        record_scale(cx, g, &scales);
        record_path_at(cx, spacing, start);
        let hidden = hide_before_open_path(cx, &ap, lead, at, middle, rise);
        if !hidden && let Some(mark) = repeat.take_if(|&mut (byte, _)| g.len > 0 && g.byte == byte) {
            cx.out.repeat_marks.push(mark);
        }
        // A glyph of a script whose letters join is bent along a curved path (Rainbow, Skew and
        // Gravity), so
        // its joining strokes meet its neighbours' instead of standing off the curve.
        if !hidden
            && let Some(Some(BendMetrics { step, advance, stretch })) = bends.get(i).copied()
            && joins(g)
        {
            let bend = GlyphBend { s, step, advance, rise, edges };
            if let Some(last) = cx.out.glyphs.last_mut()
                && last.image.is_none()
                && last.colour.is_none()
                && let Some(bent) = bend_outline(&last.outline, pre, &ap, &bend, stretch)
            {
                last.outline = bent;
                last.bend = Some(bend);
                // The caret's baseline touches the bent one at its middle, also close to the center,
                // where the bent edges point another way than those of `pre`.
                if matches!(edges, BendEdges::Center(_)) {
                    let half = g.adv * 0.5;
                    let (p, down) = bend_edge(&ap, s + half * bend.step / bend.advance, edges, stretch);
                    last.origin += p + down * rise - pre * Point::new(half, 0.0);
                }
            }
        }
        x += step;
    }
    let (ps, _) = ap.at(s0);
    let (pe, _) = ap.at(s0 + x);
    cx.out.lines.push(LineInfo {
        rtl,
        para_rtl,
        baseline: ps.y,
        x0: ps.x,
        x1: pe.x,
        trailing: 0.0,
        ascent: m.0,
        descent: m.1,
        first_baseline: 0.0,
        start: 0,
        end: fits,
        glyph_start: 0,
        glyph_end: cx.out.glyphs.len(),
        avail: (0.0, ap.len()),
        region: 0,
    });
}

#[cfg(test)]
mod tests {
    use super::{
        Affine, ArcPath, BEND_MAX_ELEMENTS, BendEdges, BezPath, GlyphBend, PathData, PathEl, Point, Vec2, bend_edge, bend_metrics, bend_outline,
        gravity, longest_start_tried, subpath_at, subpath_ends,
    };
    use craft_geom::{Rect, shapes};

    /// A glyph-sized rectangle in pen space, `w` wide and `h` tall, standing on the baseline.
    fn block(w: f64, h: f64) -> BezPath {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.line_to((w, 0.0));
        p.line_to((w, h));
        p.line_to((0.0, h));
        p.close_path();
        p
    }

    fn end_points(path: &BezPath) -> Vec<Point> {
        path.elements()
            .iter()
            .filter_map(|el| match *el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => Some(p),
                PathEl::ClosePath => None,
            })
            .collect()
    }

    /// Bent along a circle, a rectangle's baseline edge follows the circle and its other edge
    /// follows a circle `h` farther along the path's normal; its corners stay at the ends of its
    /// step along the path. Moving it off the path (`rise`) moves both edges by the same amount.
    #[test]
    fn an_outline_bent_along_a_circle_follows_it() {
        let (center, r) = (Point::new(100.0, 100.0), 100.0);
        let ap = ArcPath::new(&shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)));
        let (w, h, s) = (40.0, 20.0, 30.0);
        let (p0, d0) = ap.at(s);
        let (p1, _) = ap.at(s + w);
        // Which way the path's normal points: away from the center (+1) or towards it (-1).
        let side = (kurbo::Vec2::new(-d0.y, d0.x).dot(p0 - center)).signum();
        let at_radius = |p: Point, radius: f64| center + (p - center) * (radius / r);
        for rise in [0.0, 5.0] {
            let bend = GlyphBend { s, step: w, advance: w, rise, edges: BendEdges::Across };
            let bent = bend_outline(&block(w, h), Affine::IDENTITY, &ap, &bend, None).expect("a turning path bends the outline");
            let points = end_points(&bent);
            assert!(points.len() > 4);
            let (base, top) = (r + side * rise, r + side * (rise + h));
            let corners = [at_radius(p0, base), at_radius(p1, base), at_radius(p1, top), at_radius(p0, top)];
            for c in corners {
                assert!(points.iter().any(|p| p.distance(c) < 0.1), "rise {rise}: no point near the corner {c:?} in {points:?}");
            }
            // The edges are cut into pieces that stay between the two circles; a straight chord
            // between the corners would pass inside the inner one.
            assert!(points.len() > 8, "rise {rise}: {} points", points.len());
            let (inner, outer) = (base.min(top), base.max(top));
            for p in &points {
                let d = p.distance(center);
                assert!(d > inner - 0.1 && d < outer + 0.1, "rise {rise}: {p:?} lies {d} from the center, outside {inner}..{outer}");
            }
            let on_base = points.iter().filter(|p| (p.distance(center) - base).abs() < 0.1).count();
            assert!(on_base > 2, "rise {rise}: only {on_base} points on the baseline circle");
        }
    }

    /// A path that does not turn under the glyph, and a glyph with no advance, leave the outline
    /// as it is.
    #[test]
    fn an_outline_on_a_straight_path_is_not_bent() {
        let line = ArcPath::new(&shapes::line(Point::new(0.0, 0.0), Point::new(300.0, 0.0)));
        let bend = GlyphBend { s: 30.0, step: 40.0, advance: 40.0, rise: 0.0, edges: BendEdges::Across };
        assert!(bend_outline(&block(40.0, 20.0), Affine::IDENTITY, &line, &bend, None).is_none());
        let circle = ArcPath::new(&shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)));
        for bend in [GlyphBend { advance: 0.0, ..bend }, GlyphBend { step: 0.0, ..bend }] {
            assert!(bend_outline(&block(40.0, 20.0), Affine::IDENTITY, &circle, &bend, None).is_none());
        }
    }

    #[test]
    fn bending_rejects_nonfinite_metrics_and_oversized_outlines() {
        let circle = ArcPath::new(&shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)));
        let bend = GlyphBend { s: 30.0, step: 40.0, advance: 40.0, rise: 0.0, edges: BendEdges::Across };
        let outline = block(40.0, 20.0);
        let bent = bend_outline(&outline, Affine::IDENTITY, &circle, &bend, None).expect("a valid rectangle bends");
        assert!(bent.elements().len() > outline.elements().len());
        for invalid in [
            GlyphBend { s: f64::NAN, ..bend },
            GlyphBend { step: f64::INFINITY, ..bend },
            GlyphBend { advance: f64::INFINITY, ..bend },
            GlyphBend { rise: f64::NAN, ..bend },
        ] {
            assert!(bend_outline(&outline, Affine::IDENTITY, &circle, &invalid, None).is_none(), "{invalid:?}");
        }
        let mut oversized = BezPath::new();
        for _ in 0..=BEND_MAX_ELEMENTS / outline.elements().len() {
            oversized.extend(outline.elements().iter().copied());
        }
        assert!(oversized.elements().len() > BEND_MAX_ELEMENTS);
        assert!(bend_outline(&oversized, Affine::IDENTITY, &circle, &bend, None).is_none());
    }

    /// An outline over an S-shaped piece of path is bent, though the path runs the same way at both
    /// of its ends: its baseline follows the path, and with [`BendEdges::Upright`] its other edge lies straight
    /// below it.
    #[test]
    fn an_outline_on_an_s_shaped_path_follows_it() {
        let mut s_shape = BezPath::new();
        s_shape.move_to((0.0, 0.0));
        s_shape.curve_to((40.0, -60.0), (60.0, 60.0), (100.0, 0.0));
        let ap = ArcPath::new(&PathData::from_bezpath(&s_shape));
        let (step, h) = (ap.len(), 10.0);
        let bend = GlyphBend { s: 0.0, step, advance: step, rise: 0.0, edges: BendEdges::Upright };
        let bent = bend_outline(&block(step, h), Affine::IDENTITY, &ap, &bend, None).expect("a turning path bends the outline");
        // The points along the two long edges, without the short edges at the ends.
        let points: Vec<Point> = end_points(&bent).into_iter().filter(|p| p.x > 1.0 && p.x < 99.0).collect();
        assert!(points.len() > 8, "{points:?}");
        for p in &points {
            let off = |down: f64| ap.nearest(*p - Vec2::new(0.0, down)).map_or(f64::NAN, |s| ap.at(s).0.distance(*p - Vec2::new(0.0, down)));
            assert!(off(0.0) < 0.1 || off(h) < 0.1, "{p:?} lies on neither edge");
        }
    }

    #[test]
    fn an_outline_follows_a_short_bend_between_straights() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((10.5, 0.0));
        path.curve_to((11.5, -1.5), (13.5, -1.5), (14.5, 0.0));
        path.line_to((80.0, 0.0));
        let ap = ArcPath::new(&PathData::from_bezpath(&path));
        let bend = GlyphBend { s: 0.0, step: 64.0, advance: 64.0, rise: 0.0, edges: BendEdges::Upright };
        let bent = bend_outline(&block(64.0, 10.0), Affine::IDENTITY, &ap, &bend, None).expect("the short curve bends the outline");
        let ink = kurbo::Shape::bounding_box(&bent);
        assert!(ink.y0 < -0.8, "{ink:?}");
        assert_eq!(ink.y1, 10.0);
    }

    #[test]
    fn bend_metrics_use_the_nearest_letter_for_a_mark() {
        let mut glyphs = Vec::new();
        crate::shape::shape_range(
            crate::FontDb::global(),
            "A",
            0..1,
            &[(0..1, &vectorcraft_doc::CharStyle::default())],
            &[],
            &crate::features::OtFeatures::default(),
            &[unicode_bidi::Level::ltr()],
            &mut glyphs,
        );
        let [base] = glyphs.as_slice() else { panic!("expected one glyph") };
        let left = super::SGlyph { adv: 8.0, mark: false, ..base.clone() };
        let right = super::SGlyph { adv: 16.0, mark: false, ..base.clone() };
        let mark = super::SGlyph { adv: 3.0, mark: true, ..base.clone() };
        let ap = ArcPath::new(&shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)));
        let metrics = |placed: &[(&super::SGlyph, f64)]| {
            bend_metrics(placed, &ap, &[], 0.0).into_iter().map(|m| m.map(|m| (m.step, m.advance, m.stretch))).collect::<Vec<_>>()
        };
        assert_eq!(metrics(&[(&mark, 2.0)]), [Some((1.0, 1.0, None))]);
        assert_eq!(metrics(&[(&mark, 2.0), (&right, 12.0)]), [Some((12.0, 16.0, None)); 2]);
        assert_eq!(
            metrics(&[(&left, 6.0), (&mark, 2.0), (&right, 12.0)]),
            [Some((6.0, 8.0, None)), Some((6.0, 8.0, None)), Some((12.0, 16.0, None))]
        );
    }

    /// A mark, which has no advance and draws off its pen, goes where its letter's bend takes a part
    /// of the letter in the same place.
    #[test]
    fn a_mark_bends_with_its_letter() {
        let circle = ArcPath::new(&shapes::ellipse(Rect::new(0.0, 0.0, 200.0, 200.0)));
        let ink = Affine::translate((15.0, -40.0)) * block(10.0, 4.0);
        let advance = 40.0;
        let mark = Affine::translate((-advance, 0.0)) * ink.clone();
        for edges in [BendEdges::Across, BendEdges::Upright, BendEdges::Center(Point::new(60.0, 90.0))] {
            for step in [advance, 58.0] {
                let letter = GlyphBend { s: 30.0, step, advance, rise: 3.0, edges };
                let at_mark = GlyphBend { s: letter.s + step, ..letter };
                let bend = |outline: &BezPath, placement: &GlyphBend| {
                    end_points(&bend_outline(outline, Affine::IDENTITY, &circle, placement, None).expect("a turning path bends the mark"))
                };
                let (on_letter, from_mark) = (bend(&ink, &letter), bend(&mark, &at_mark));
                assert!(from_mark[0].distance(on_letter[0]) < 1e-6, "{at_mark:?}: {:?} against {:?}", from_mark[0], on_letter[0]);
                let bounds = |points: &[Point]| points.iter().fold(Rect::from_points(points[0], points[0]), |r, p| r.union_pt(*p));
                let (a, b) = (bounds(&from_mark), bounds(&on_letter));
                assert!((a.x0 - b.x0).abs() + (a.y0 - b.y0).abs() + (a.x1 - b.x1).abs() + (a.y1 - b.y1).abs() < 0.1, "{at_mark:?}: {a:?} {b:?}");
            }
        }
    }

    /// Where each subpath ends along a path of several, and which one a distance is on: round and
    /// round when they are closed.
    #[test]
    fn a_distance_is_on_one_subpath() {
        let one = PathData::from_bezpath(&BezPath::from_vec(vec![PathEl::MoveTo((0.0, 0.0).into()), PathEl::LineTo((50.0, 0.0).into())]));
        assert_eq!(subpath_ends(&one), Vec::<f64>::new());
        assert_eq!(subpath_at(&ArcPath::new(&one), &[], 49.0), 0);
        let mut squares = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        squares.subpaths.extend(shapes::rectangle(Rect::new(50.0, 0.0, 70.0, 20.0)).subpaths);
        let (ap, ends) = (ArcPath::new(&squares), subpath_ends(&squares));
        assert_eq!(ends.len(), 2);
        assert!((ends[0] - 40.0).abs() < 1e-6 && (ends[1] - 120.0).abs() < 1e-6, "{ends:?}");
        for (s, on) in [(0.0, 0), (39.0, 0), (41.0, 1), (119.0, 1), (121.0, 0), (-1.0, 1)] {
            assert_eq!(subpath_at(&ap, &ends, s), on, "{s}");
        }
    }

    /// Gravity stands a glyph on the line from the path's center, on its up side, at any lean and
    /// however close to the center it is; at the center itself, and where that line runs along the
    /// path, there is no such glyph.
    #[test]
    fn gravity_leans_glyphs_to_the_center() {
        let right = Vec2::new(1.0, 0.0);
        for (away, up) in [
            (Vec2::new(0.0, -50.0), Vec2::new(0.0, -1.0)),
            (Vec2::new(0.0, 50.0), Vec2::new(0.0, -1.0)),
            (Vec2::new(30.0, -40.0), Vec2::new(0.6, -0.8)),
            (Vec2::new(-30.0, 40.0), Vec2::new(0.6, -0.8)),
            // Nearly along the path.
            (Vec2::new(99.5, -10.0), Vec2::new(99.5, -10.0).normalize()),
            // Next to the center.
            (Vec2::new(3e-6, -4e-6), Vec2::new(0.6, -0.8)),
        ] {
            let Some(axes) = gravity(away, right) else { panic!("{away:?}: no axes") };
            let [a, b, c, d, ..] = axes.as_coeffs();
            assert!((Vec2::new(a, b) - right).hypot() < 1e-12, "{away:?}: {axes:?}");
            assert!((Vec2::new(-c, -d) - up).hypot() < 1e-9, "{away:?}: {axes:?}");
        }
        for away in [Vec2::ZERO, Vec2::new(50.0, 0.0), Vec2::new(-50.0, 0.01), Vec2::new(f64::NAN, 1.0)] {
            assert_eq!(gravity(away, right), None, "{away:?}");
        }
    }

    /// The edges of a letter bent under Gravity point away from the center all along a straight side.
    /// They stand across a path that runs straight through the center, and across the straight middle
    /// of a Z.
    #[test]
    fn bent_edges_point_at_the_center() {
        let polyline = |points: &[(f64, f64)]| {
            let mut p = BezPath::new();
            for (i, &at) in points.iter().enumerate() {
                if i == 0 { p.move_to(at) } else { p.line_to(at) }
            }
            ArcPath::new(&PathData::from_bezpath(&p))
        };
        let side = polyline(&[(0.0, 0.0), (200.0, 0.0)]);
        let center = Point::new(100.0, 60.0);
        for s in [0.0, 40.0, 100.0, 170.0] {
            let (p, down) = bend_edge(&side, s, BendEdges::Center(center), None);
            assert!((down - (center - p).normalize()).hypot() < 1e-9, "{s}: {down:?} at {p:?}");
        }
        let slanted = polyline(&[(0.0, 0.0), (400.0, 300.0)]);
        for s in [0.0, 100.0, 250.0, 400.0, 500.0] {
            let (_, down) = bend_edge(&slanted, s, BendEdges::Center(Point::new(200.0, 150.0)), None);
            assert!((down - Vec2::new(-0.6, 0.8)).hypot() < 1e-9, "{s}: {down:?}");
        }
        let z = polyline(&[(0.0, 0.0), (200.0, 0.0), (0.0, 150.0), (200.0, 150.0)]);
        for s in [220.0, 325.0, 430.0] {
            let (_, down) = bend_edge(&z, s, BendEdges::Center(Point::new(100.0, 75.0)), None);
            assert!((down - Vec2::new(-0.6, -0.8)).hypot() < 1e-9, "{s}: {down:?}");
        }
        let short_straight = polyline(&[(-500.0, -100.0), (-50.0, 0.0), (50.0, 0.0), (500.0, 100.0)]);
        for x in [-45.0, -20.0, 0.0, 20.0, 45.0] {
            let s = short_straight.len() * 0.5 + x;
            let (_, down) = bend_edge(&short_straight, s, BendEdges::Center(Point::ZERO), None);
            assert_eq!(down, Vec2::new(0.0, 1.0), "{x}: {down:?}");
        }
    }

    /// Along a straight path that misses the center narrowly, the edges of a bent letter lie flatter the
    /// farther from the center they are. They turn evenly from there to standing across the path.
    #[test]
    fn bent_edges_turn_evenly_where_the_lean_ends() {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((600.0, 0.0));
        let ap = ArcPath::new(&PathData::from_bezpath(&line));
        // The sine of the lean is 0.001 at 100 pt from the middle and half that at 200 pt.
        let down = |s: f64| bend_edge(&ap, s, BendEdges::Center(Point::new(300.0, 0.1)), None).1;
        assert!((down(300.0) - Vec2::new(0.0, 1.0)).hypot() < 1e-9 && down(395.0).y < 0.01);
        assert!((down(550.0) - Vec2::new(0.0, 1.0)).hypot() < 1e-9, "{:?}", down(550.0));
        for s in 390..510 {
            let (a, b) = (down(f64::from(s)), down(f64::from(s + 1)));
            assert!((a - b).hypot() < 0.1, "from {a:?} to {b:?} at {s}");
        }
    }

    /// Where an S-shaped path passes through its center, the edges of a bent letter lie along the path
    /// and lean one way: nothing stands up or turns around in the middle.
    #[test]
    fn bent_edges_lie_flat_where_a_curve_passes_through_the_center() {
        let mut s_shape = BezPath::new();
        s_shape.move_to((0.0, 100.0));
        s_shape.curve_to((300.0, -200.0), (600.0, 400.0), (900.0, 100.0));
        let ap = ArcPath::new(&PathData::from_bezpath(&s_shape));
        let middle = ap.len() * 0.5;
        let edges = BendEdges::Center(Point::new(450.0, 100.0));
        let (_, first) = bend_edge(&ap, middle, edges, None);
        for i in -60..=60 {
            let s = middle + f64::from(i);
            let (_, down) = bend_edge(&ap, s, edges, None);
            let dir = ap.at(s).1;
            assert!(down.cross(dir).abs() < 0.05, "{i} pt from the middle: {down:?} along {dir:?}");
            assert!(down.dot(first) > 0.9, "{i} pt from the middle: {down:?}, in the middle {first:?}");
        }
    }

    #[test]
    fn bent_edges_lie_flat_at_a_center_crossing_between_long_straight_tails() {
        let mut path = BezPath::new();
        path.move_to((-1000.0, 0.0));
        path.line_to((-30.0, 0.0));
        path.curve_to((-10.0, -40.0), (10.0, 40.0), (30.0, 0.0));
        path.line_to((1000.0, 0.0));
        let ap = ArcPath::new(&PathData::from_bezpath(&path));
        let middle = ap.len() * 0.5;
        for offset in [-0.05, 0.0, 0.05] {
            let s = middle + offset;
            let (_, down) = bend_edge(&ap, s, BendEdges::Center(Point::ZERO), None);
            let dir = ap.at(s).1;
            assert!(down.cross(dir).abs() < 0.05, "{offset} pt from the middle: {down:?} along {dir:?}");
        }
    }

    /// The longest start that fits is found among the ones tried; past the tries, a binary search
    /// finds one that fits, with as many more tries as halvings of the rest.
    #[test]
    fn starts_are_tried_from_the_longest_then_searched() {
        let starts: Vec<usize> = (0..1000).collect();
        // Every start up to 600 fits, and so does 990.
        let fits = |byte: usize| byte <= 600 || byte == 990;
        let mut tried = 0;
        let found = longest_start_tried(&starts, 32, |byte| {
            tried += 1;
            fits(byte)
        });
        assert_eq!((found, tried), (Some(990), 10));
        tried = 0;
        let found = longest_start_tried(&starts, 8, |byte| {
            tried += 1;
            fits(byte)
        });
        assert_eq!(found, Some(600));
        assert!(tried <= 8 + 10, "{tried} tries");
        // With fewer starts than tries, each is tried.
        assert_eq!(longest_start_tried(&starts[..5], 32, |byte| byte == 0), Some(0));
        assert_eq!(longest_start_tried(&[], 32, |_| true), None);
    }
}
