//! Push Together: how far objects slide along an axis until their outlines touch.
//!
//! Each object is reduced to its two silhouettes along the axis: the farthest point of its outline
//! at every position across the axis, seen from either end. Two objects touch where the far
//! silhouette of one meets the near silhouette of the other.

use super::{EngineError, Result};
use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, kurbo::PathEl};
use std::cell::Cell;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, SymbolBoxes, cancel};
use vectorcraft_render::effects::{self, preview::BrushBoxes};

/// Objects whose spans across the axis overlap by no more than this pass each other: edges that
/// line up exactly overlap by rounding errors.
const SLIVER: f64 = 1e-6;
/// Half the thickness given to a line that runs along the axis, and the minimum gap between
/// starts when a move would otherwise change their order.
const LINE: f64 = 1e-3;
/// Most line segments of one object's outline, and most members and path elements read for it. An
/// object with more is measured by its box.
const MAX_SEGMENTS: usize = 1 << 20;
/// How many members one expanded symbol or live object counts as: symbols that hold each other
/// several times over stand for far more art than the document stores.
const EXPANSION: usize = 16;
/// How deep groups, symbols and live objects are followed. Deeper ones are measured by their box.
const MAX_DEPTH: usize = 64;
/// Most work one command does to follow its objects and place them. A step compares two pieces or
/// looks at one placed object. It is above what the limits for one object add up to.
const MAX_WORK: usize = 1 << 30;
/// How many steps one segment or member read for an outline counts as.
const OUTLINE_STEPS: usize = 16;
/// How many steps run between two looks at whether the command was canceled.
const CHECK_EVERY: usize = 1 << 16;

/// The work one command may still do.
pub(super) struct Work {
    left: usize,
    /// The steps since the last look at whether the command was canceled.
    unchecked: usize,
    /// The brushes of the document, read once for all of its objects.
    brushes: BrushBoxes,
}

impl Work {
    pub(super) fn new() -> Self {
        Self::up_to(MAX_WORK)
    }

    pub(super) fn up_to(left: usize) -> Self {
        Self { left, unchecked: 0, brushes: BrushBoxes::default() }
    }

    /// Takes `steps` from what is left. An error when there is not that much. Every [`CHECK_EVERY`]
    /// steps it looks whether the command was canceled, which is an error too.
    fn spend(&mut self, steps: usize) -> Result<()> {
        let left = self.left.checked_sub(steps);
        self.left = left.ok_or_else(|| EngineError::Other("the selection takes too much work to push together; select fewer objects".into()))?;
        self.unchecked += steps;
        if self.unchecked >= CHECK_EVERY {
            self.unchecked = 0;
            cancel::check()?;
        }
        Ok(())
    }
}

/// A straight piece of a silhouette: the part from `lo` to `hi` across the axis of the line through
/// two points, each given as (position across the axis, position along it).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    lo: f64,
    hi: f64,
    line: [(f64, f64); 2],
}

impl Piece {
    /// The piece between two points, or `None` when the line runs along the axis.
    fn new(a: (f64, f64), b: (f64, f64)) -> Option<Self> {
        let line = if a.0 <= b.0 { [a, b] } else { [b, a] };
        (line[0].0 < line[1].0).then_some(Self { lo: line[0].0, hi: line[1].0, line })
    }

    /// The position along the axis at `v` across it.
    fn at(&self, v: f64) -> f64 {
        let [(v0, u0), (v1, u1)] = self.line;
        (u0 + (u1 - u0) * ((v - v0) / (v1 - v0))).clamp(u0.min(u1), u0.max(u1))
    }

    /// The same piece seen from the other end of the axis.
    fn flipped(self) -> Self {
        Self { line: self.line.map(|(v, u)| (v, -u)), ..self }
    }
}

/// Adds the part of `p` from `lo` to `hi` to the silhouette `out`, joined to the last piece when it
/// continues the same line.
fn push(out: &mut Vec<Piece>, p: &Piece, lo: f64, hi: f64) {
    if lo >= hi {
        return;
    }
    match out.last_mut() {
        Some(last) if last.hi == lo && last.line == p.line => last.hi = hi,
        _ => out.push(Piece { lo, hi, ..*p }),
    }
}

/// The farther of two silhouettes at each position across the axis.
fn farther(a: &[Piece], b: &[Piece]) -> Vec<Piece> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j, mut from) = (0, 0, f64::NEG_INFINITY);
    loop {
        let (p, q) = match (a.get(i), b.get(j)) {
            (Some(p), Some(q)) => (p, q),
            (Some(p), None) | (None, Some(p)) => {
                push(&mut out, p, p.lo.max(from), p.hi);
                (i, j) = (i + 1, j + 1);
                continue;
            }
            (None, None) => return out,
        };
        let (p_lo, q_lo) = (p.lo.max(from), q.lo.max(from));
        if p_lo < q_lo {
            let end = p.hi.min(q_lo);
            push(&mut out, p, p_lo, end);
            from = end;
        } else if q_lo < p_lo {
            let end = q.hi.min(p_lo);
            push(&mut out, q, q_lo, end);
            from = end;
        } else {
            let end = p.hi.min(q.hi);
            let (start_gap, end_gap) = (p.at(p_lo) - q.at(p_lo), p.at(end) - q.at(end));
            if start_gap >= 0.0 && end_gap >= 0.0 {
                push(&mut out, p, p_lo, end);
            } else if start_gap <= 0.0 && end_gap <= 0.0 {
                push(&mut out, q, p_lo, end);
            } else {
                let cross = (p_lo + (end - p_lo) * (start_gap / (start_gap - end_gap))).clamp(p_lo, end);
                let (first, second) = if start_gap > 0.0 { (p, q) } else { (q, p) };
                push(&mut out, first, p_lo, cross);
                push(&mut out, second, cross, end);
            }
            from = end;
        }
        i += usize::from(p.hi <= from);
        j += usize::from(q.hi <= from);
    }
}

/// The silhouette of `pieces`: the farthest of them at each position across the axis.
fn silhouette(pieces: &[Piece], work: &mut Work) -> Result<Vec<Piece>> {
    if pieces.len() < 2 {
        return Ok(pieces.to_vec());
    }
    let (a, b) = pieces.split_at(pieces.len() / 2);
    let (a, b) = (silhouette(a, work)?, silhouette(b, work)?);
    work.spend(a.len() + b.len())?;
    Ok(farther(&a, &b))
}

/// The outline of one object along the axis: its span across the axis, its far silhouette, and its
/// near silhouette with the positions along the axis negated.
#[derive(Clone, Debug)]
pub(super) struct Outline {
    lo: f64,
    hi: f64,
    near_edge: f64,
    far_edge: f64,
    near: Vec<Piece>,
    far: Vec<Piece>,
    /// Whether a limit or failed evaluation required a bounding box.
    pub(super) limited: bool,
}

impl Outline {
    /// The outline of object `n` along x when `horiz`, else along y. With `preview` the geometry
    /// effects and the strokes count. `None` when nothing is drawn or no finite outline or box exists.
    /// An error when `work` does not cover it, or when it sees that the command was canceled. The
    /// limits for one object alone bound how far an outline can go past what is left of `work`.
    pub(super) fn of(doc: &Document, n: &Node, preview: bool, horiz: bool, work: &mut Work) -> Result<Option<Self>> {
        let symbols = doc.symbol_boxes();
        let brushes = std::mem::take(&mut work.brushes);
        brushes.renew();
        let shapes =
            || Shapes { doc, symbols: &symbols, brushes: &brushes, preview, left: Some(MAX_SEGMENTS), uncharged: 0, limited: false, found: vec![] };
        let (mut drawn, mut boxed) = (shapes(), shapes());
        // In a blend's key, `n` counts where the blend draws it.
        let placed = Some(vectorcraft_doc::hit::drawn_transform(doc, n.id)).filter(|m| *m != Affine::IDENTITY).map(|m| {
            let mut placed = n.clone();
            placed.transform(m, false);
            placed
        });
        let n = placed.as_ref().unwrap_or(n);
        drawn.drawn(n, 0);
        let mut limited = drawn.limited || drawn.left.is_none() || symbols.bounds_work_limit_hit();
        let mut flattened = 0;
        let outline = drawn.left.and_then(|_| pieces(&drawn.found, horiz, &mut limited, &mut flattened));
        let outline = match outline {
            Some(pieces) if !pieces.is_empty() || !limited => Some(pieces),
            _ => {
                limited = true;
                boxed.boxed(n);
                pieces(&boxed.found, horiz, &mut limited, &mut flattened)
            }
        };
        cancel::check()?;
        let measured = usize::try_from(symbols.bounds_work_used()).unwrap_or(usize::MAX);
        let used = [boxed.used(), flattened, measured, brushes.used()].into_iter().fold(drawn.used(), usize::saturating_add);
        limited |= brushes.spent();
        work.brushes = brushes;
        work.spend(used.saturating_mul(OUTLINE_STEPS))?;
        let outline = Self::new(outline.unwrap_or_default(), work)?;
        Ok(outline.map(|o| Self { limited: limited || symbols.bounds_work_limit_hit(), ..o }))
    }

    /// The outline `pieces` make. `None` without any.
    fn new(pieces: Vec<Piece>, work: &mut Work) -> Result<Option<Self>> {
        let mut spans = pieces.iter();
        let Some(first) = spans.next() else { return Ok(None) };
        let ends = |p: &Piece| [p.line[0].1, p.line[1].1];
        let [a, b] = ends(first);
        let (mut lo, mut hi, mut near_edge, mut far_edge) = (first.lo, first.hi, a.min(b), a.max(b));
        for p in spans {
            (lo, hi) = (lo.min(p.lo), hi.max(p.hi));
            for u in ends(p) {
                (near_edge, far_edge) = (near_edge.min(u), far_edge.max(u));
            }
        }
        let far = silhouette(&pieces, work)?;
        let near = silhouette(&pieces.into_iter().map(Piece::flipped).collect::<Vec<_>>(), work)?;
        Ok(Some(Self { lo, hi, near_edge, far_edge, near, far, limited: false }))
    }

    /// Where the outline starts along the axis.
    pub(super) fn start(&self) -> f64 {
        self.near_edge
    }

    /// How far `next` moves along the axis until its near side touches the far side of this
    /// outline. `None` when the two share no span across the axis, so that they never touch.
    fn contact(&self, next: &Self, work: &mut Work) -> Result<Option<f64>> {
        let (lo, hi) = (self.lo.max(next.lo), self.hi.min(next.hi));
        // Only the pieces in the shared span can meet.
        let shared = |side: &[Piece]| side.partition_point(|p| p.hi <= lo)..side.partition_point(|p| p.lo < hi);
        let far = self.far.get(shared(&self.far)).unwrap_or_default();
        let near = next.near.get(shared(&next.near)).unwrap_or_default();
        work.spend(far.len() + near.len())?;
        let (mut i, mut j) = (0, 0);
        let mut best: Option<f64> = None;
        // A stretch of shared positions without a break: its start, its end and its contact.
        let mut run: Option<(f64, f64, f64)> = None;
        let close = |best: Option<f64>, run: Option<(f64, f64, f64)>| match run {
            Some((lo, hi, u)) if hi - lo > SLIVER => Some(best.map_or(u, |b| b.max(u))),
            _ => best,
        };
        while let (Some(p), Some(q)) = (far.get(i), near.get(j)) {
            let (lo, hi) = (p.lo.max(q.lo), p.hi.min(q.hi));
            if lo < hi {
                let u = (p.at(lo) + q.at(lo)).max(p.at(hi) + q.at(hi));
                run = match run {
                    Some((start, end, most)) if end == lo => Some((start, hi, most.max(u))),
                    _ => {
                        best = close(best, run);
                        Some((lo, hi, u))
                    }
                };
            }
            i += usize::from(p.hi <= q.hi);
            j += usize::from(q.hi <= p.hi);
        }
        Ok(close(best, run))
    }
}

/// How far each of `outlines`, in order along the axis, moves so that it touches what is in its way,
/// plus `spacing`. The one at `kept` stays where it is. Those after it are placed from the nearest
/// out, then those before it, each against all those placed already. One that meets none of them
/// stays where it is too. One whose side reaches over another in its way before they touch stops
/// with their starts [`LINE`] apart, so that objects in each other's way keep their order. An error
/// when `work` does not cover it, or when the command was canceled by the time it ends.
pub(super) fn shifts(outlines: &[Outline], kept: usize, spacing: f64, work: &mut Work) -> Result<Vec<f64>> {
    let placed = Placement::new(outlines).shifts(kept, spacing, work)?;
    cancel::check()?;
    Ok(placed)
}

/// An index of placed outlines in about sqrt(n) equal rows across the axis. Each entry bounds the
/// largest moved far edge (the negated near edge in the opposite direction) through that entry, so
/// a backward scan can stop when nothing earlier can improve contact.
struct Placement<'a> {
    outlines: &'a [Outline],
    lo: f64,
    span: f64,
    rows: Vec<Vec<(usize, f64)>>,
    /// Outlines spanning more than eight rows are stored once and checked for every lookup.
    wide: Vec<(usize, f64)>,
    /// The last outline for which each placed outline was considered, across all rows.
    seen: Vec<usize>,
    #[cfg(test)]
    pairs: usize,
}

impl<'a> Placement<'a> {
    fn new(outlines: &'a [Outline]) -> Self {
        let lo = outlines.iter().map(|o| o.lo).fold(f64::INFINITY, f64::min);
        let hi = outlines.iter().map(|o| o.hi).fold(f64::NEG_INFINITY, f64::max);
        let span = hi - lo;
        let count = if span.is_finite() && span > 0.0 { (outlines.len() as f64).sqrt().ceil() as usize } else { 1 };
        Self {
            outlines,
            lo,
            span,
            rows: vec![vec![]; count.max(1)],
            wide: vec![],
            seen: vec![usize::MAX; outlines.len()],
            #[cfg(test)]
            pairs: 0,
        }
    }

    fn row_range(&self, outline: &Outline) -> std::ops::RangeInclusive<usize> {
        let row = |v: f64| {
            if self.rows.len() == 1 { 0 } else { (((v - self.lo) / self.span * self.rows.len() as f64) as usize).min(self.rows.len() - 1) }
        };
        row(outline.lo)..=row(outline.hi)
    }

    fn insert(&mut self, j: usize, shift: f64, mirrored: bool) {
        let outline = &self.outlines[j];
        let edge = if mirrored { -outline.near_edge } else { outline.far_edge };
        let moved = if mirrored { edge - shift } else { edge + shift };
        // Allow for rounding when the box bound subtracts the other edge before adding the shift.
        let upper = (moved.next_up() + edge.abs() * f64::EPSILON).next_up();
        let range = self.row_range(outline);
        let rows = if range.end() - range.start() >= 8 { std::slice::from_mut(&mut self.wide) } else { &mut self.rows[range] };
        for row in rows {
            let most = row.last().map_or(upper, |&(_, previous)| previous.max(upper));
            row.push((j, most));
        }
    }

    /// The largest contact plus spacing, or the start clamp for a pair that can touch, whichever
    /// is farther along the placement direction. Negative values are valid; no contact means zero.
    fn shift(&mut self, k: usize, placed: &[f64], spacing: f64, mirrored: bool, work: &mut Work) -> Result<f64> {
        let next = &self.outlines[k];
        let near = if mirrored { -next.far_edge } else { next.near_edge };
        let gap = spacing.max(LINE);
        let mut best: Option<f64> = None;
        for row in std::iter::once(&self.wide).chain(&self.rows[self.row_range(next)]) {
            work.spend(1)?;
            for &(j, most) in row.iter().rev() {
                work.spend(1)?;
                #[cfg(test)]
                {
                    self.pairs += 1;
                }
                let bound = ((most - near).next_up() + near.abs() * f64::EPSILON).next_up() + gap;
                if best.is_some_and(|b| bound <= b) {
                    break;
                }
                if self.seen[j] == k {
                    continue;
                }
                self.seen[j] = k;
                let before = &self.outlines[j];
                if before.hi.min(next.hi) - before.lo.max(next.lo) <= SLIVER {
                    continue;
                }
                let start = before.near_edge + placed[j] - next.near_edge;
                let (before, next, add, start) =
                    if mirrored { (next, before, -placed[j], -start + LINE) } else { (before, next, placed[j], start + LINE) };
                let boxes = before.far_edge - next.near_edge + add;
                if best.is_some_and(|b| (boxes + gap).max(start) <= b) {
                    continue;
                }
                if let Some(contact) = before.contact(next, work)? {
                    let value = (contact + add + spacing).max(start);
                    best = Some(best.map_or(value, |b| b.max(value)));
                }
            }
        }
        Ok(best.map_or(0.0, |shift| if mirrored { -shift } else { shift }))
    }

    fn shifts(&mut self, kept: usize, spacing: f64, work: &mut Work) -> Result<Vec<f64>> {
        let mut placed = vec![0.0; self.outlines.len()];
        if kept >= placed.len() {
            return Ok(placed);
        }
        self.insert(kept, 0.0, false);
        for k in kept + 1..placed.len() {
            placed[k] = self.shift(k, &placed, spacing, false, work)?;
            self.insert(k, placed[k], false);
        }
        if kept == 0 {
            return Ok(placed);
        }
        // In the opposite direction all outlines at and after the kept one are already placed.
        self.rows.iter_mut().for_each(Vec::clear);
        self.wide.clear();
        for j in (kept..placed.len()).rev() {
            self.insert(j, placed[j], true);
        }
        for k in (0..kept).rev() {
            placed[k] = self.shift(k, &placed, spacing, true, work)?;
            self.insert(k, placed[k], true);
        }
        Ok(placed)
    }
}

/// The outlines of `shapes` as straight pieces with x along the axis when `horiz`, else y. `None`
/// when a coordinate is not finite or there are more than [`MAX_SEGMENTS`], which sets `limited`.
/// The straight segments made are added to `flattened`, also when there are too many.
fn pieces(shapes: &[(BezPath, bool)], horiz: bool, limited: &mut bool, flattened: &mut usize) -> Option<Vec<Piece>> {
    if shapes.iter().any(|(path, _)| !path.is_finite()) {
        *limited = true;
        return None;
    }
    let size = shapes
        .iter()
        .filter(|(path, _)| !path.elements().is_empty())
        .map(|(path, _)| path.control_box())
        .reduce(|a, b| a.union(b))
        .map(|r| r.width().max(r.height()))
        .unwrap_or(0.0);
    if !size.is_finite() {
        *limited = true;
        return None;
    }
    let tolerance = (size * 1e-4).min(1e-3).max(size * 1e-7);
    let place = |p: Point| if horiz { (p.y, p.x) } else { (p.x, p.y) };
    let mut out = vec![];
    let (count, mut finite) = (Cell::new(0usize), true);
    for (path, filled) in shapes {
        let mut line: Vec<(f64, f64)> = vec![];
        craft_geom::flatten(path.iter().take_while(|_| count.get() <= MAX_SEGMENTS), tolerance, |el| {
            if count.get() > MAX_SEGMENTS {
                return;
            }
            count.set(count.get() + 1);
            match el {
                PathEl::MoveTo(p) => {
                    add_line(&mut out, &line, *filled);
                    line.clear();
                    line.push(place(p));
                }
                PathEl::ClosePath => {
                    add_line(&mut out, &line, true);
                    // A segment after the close starts at the subpath's first point.
                    line.truncate(1);
                }
                PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => line.push(place(p)),
            }
            finite &= line.last().is_none_or(|(v, u)| v.is_finite() && u.is_finite());
        });
        if count.get() > MAX_SEGMENTS {
            *limited = true;
            *flattened += count.get();
            return None;
        }
        add_line(&mut out, &line, *filled);
    }
    *flattened += count.get();
    *limited |= !finite;
    finite.then_some(out)
}

/// Adds the polyline `line` to `out`, with the side from its last point to its first when `closed`.
/// Lines along the axis are covered by their neighbors in a closed outline, which ignores a spike
/// along the axis that encloses no area. In an open one, and in an outline with no width across the
/// axis, they get the thickness of [`LINE`].
fn add_line(out: &mut Vec<Piece>, line: &[(f64, f64)], closed: bool) {
    let (Some(first), Some(last)) = (line.first(), line.last()) else { return };
    if line.len() < 2 {
        return;
    }
    let thin = |out: &mut Vec<Piece>, v: f64, a: f64, b: f64| {
        out.extend([a, b].into_iter().filter_map(|u| Piece::new((v - LINE, u), (v + LINE, u))));
    };
    let range = |at: fn(&(f64, f64)) -> f64| line.iter().map(at).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
    let (lo, hi) = range(|p| p.0);
    if hi - lo <= SLIVER {
        let (near, far) = range(|p| p.1);
        return thin(out, (lo + hi) / 2.0, near, far);
    }
    for pair in line.windows(2) {
        match Piece::new(pair[0], pair[1]) {
            Some(p) => out.push(p),
            None if !closed => thin(out, pair[0].0, pair[0].1, pair[1].1),
            None => {}
        }
    }
    if closed {
        out.extend(Piece::new(*last, *first));
    }
}

/// Collects the outlines an object is made of.
struct Shapes<'a, 'd> {
    doc: &'d Document,
    symbols: &'a SymbolBoxes<'d>,
    /// The brush art that the boxes of brushed strokes take in, in preview.
    brushes: &'a BrushBoxes,
    preview: bool,
    /// How much of [`MAX_SEGMENTS`] is left, or `None` once the object needed more.
    left: Option<usize>,
    /// Members and segments read that do not count toward [`MAX_SEGMENTS`]: for boxes and for the
    /// areas of compound shapes.
    uncharged: usize,
    /// Whether a limit or failed evaluation required a bounding box.
    limited: bool,
    /// Each outline in document space, and whether its open subpaths are closed by a fill.
    found: Vec<(BezPath, bool)>,
}

impl Shapes<'_, '_> {
    /// Takes `n` from what is left. False when there is not that much, now or before, and once the
    /// command was canceled.
    fn charge(&mut self, n: usize) -> bool {
        self.left = self.left.filter(|_| !cancel::is_cancelled()).and_then(|left| left.checked_sub(n));
        self.left.is_some()
    }

    /// The members and segments read: all of [`MAX_SEGMENTS`] once the object needed more.
    fn used(&self) -> usize {
        (MAX_SEGMENTS - self.left.unwrap_or(0)).saturating_add(self.uncharged)
    }

    fn add(&mut self, path: BezPath, filled: bool) {
        if !path.elements().is_empty() && self.charge(path.elements().len()) {
            self.found.push((path, filled));
        }
    }

    /// Limit the work done by evaluation hooks, keeping their charges even when no art is returned.
    fn bounded<T>(&mut self, build: impl FnOnce() -> Option<T>, count: impl FnOnce(&T) -> usize) -> Option<T> {
        let mut left = self.left.take()?;
        let (art, _) = vectorcraft_doc::live::with_placement_work(&mut left, || {
            let art = build();
            let used = art.as_ref().map_or(0, count);
            (art, used)
        })?;
        self.left = Some(left);
        art
    }

    /// The outlines of `n` as it is drawn. In preview its own geometry effects are applied here and
    /// those of its members when they are reached, so that a clip group is still one by then.
    fn drawn(&mut self, n: &Node, depth: usize) {
        if !n.visible || n.is_guide() || !self.charge(1) {
            return;
        }
        if depth > MAX_DEPTH {
            self.limited = true;
            return self.boxed(n);
        }
        if self.needs_box(n, self.merges_members(n), depth) {
            return self.boxed(n);
        }
        let symbols = self.symbols;
        let art = self.preview.then(|| self.bounded(|| effects::preview::drawn_own_art(symbols, n), Node::count_with_masks)).flatten();
        let n = art.as_ref().unwrap_or(n);
        if n.visible {
            self.collect(n, depth);
        }
    }

    /// Whether evaluating `n` turns its members into plain paths, after which a member that counts by
    /// its box can no longer be told apart.
    fn merges_members(&self, n: &Node) -> bool {
        let combined = || effects::has_pathfinder(n) || n.combines_letters();
        let reshaped = || effects::has_geometry(&n.appearance.effects) || effects::has_item_geometry(n) || combined();
        let in_symbol = || {
            matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.symbols.has_effects(symbol))
                && effects::preview::draws_geometry(self.symbols, n)
        };
        matches!(n.kind, NodeKind::Envelope { .. }) || n.is_compound_shape() || (self.preview && (reshaped() || in_symbol()))
    }

    /// Whether `n` has no outline of its own to follow: a gradient mesh, art in perspective, type
    /// with inline graphics and, in preview, 3D art and brushed strokes. With `members`, also when
    /// an object in it has none. Members deeper than [`MAX_DEPTH`] use up what is left, so that the
    /// whole object counts by its box.
    fn needs_box(&mut self, n: &Node, members: bool, depth: usize) -> bool {
        let brushed = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && effects::paints(i));
        let own = match &n.kind {
            NodeKind::Mesh(_) => true,
            NodeKind::Text(t) => t.runs.iter().any(|r| r.inline.is_some()),
            _ => false,
        };
        if own || n.projection().is_some() {
            return true;
        }
        if self.preview && (effects::has_solid(n) || effects::has_revolve(n) || n.appearance.items.iter().any(brushed)) {
            return true;
        }
        if !members || n.clips() {
            return false;
        }
        if !self.charge(if depth > MAX_DEPTH { MAX_SEGMENTS + 1 } else { 1 }) {
            return true;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            let symbols = self.symbols;
            return symbols.measure_art(symbol, |art| self.needs_box(art, true, depth + 1)).unwrap_or(false);
        }
        n.drawn_children().any(|c| self.needs_box(c, true, depth + 1))
    }

    /// Counts the members of `n`, itself included, and their path segments as read without taking
    /// them from what is left. Once they are more than a command may read, or the command was
    /// canceled, it stops there, returns false and leaves nothing.
    fn read(&mut self, n: &Node) -> bool {
        let read = n.try_walk(&mut |c| {
            self.uncharged = self.uncharged.saturating_add(1 + segments(c));
            let stop = self.uncharged > MAX_WORK / OUTLINE_STEPS || cancel::is_cancelled();
            if stop { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
        });
        if read.is_break() {
            self.left = None;
        }
        read.is_continue()
    }

    /// The box of `n`, for objects without an outline of their own. Nothing is measured once the
    /// object needed more than what was left.
    fn boxed(&mut self, n: &Node) {
        if self.left.is_none() || !self.read(n) {
            return;
        }
        let b =
            if self.preview { effects::preview::shown_visual_bounds(self.symbols, self.brushes, n) } else { n.geometric_bounds_with(self.symbols) };
        if let Some(b) = b {
            self.add(quad(Affine::IDENTITY, b), true);
        }
    }

    /// The outlines of `n` after its own geometry effects have been applied.
    fn collect(&mut self, n: &Node, depth: usize) {
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                if let Some((path, rule)) = crate::cmd::pathops::node_path(n) {
                    self.painted(n, &path, rule);
                }
            }
            NodeKind::Group { .. } if n.is_compound_shape() => {
                // A clip group in it can hold type with inline graphics ([`Self::needs_box`]). The geometry
                // effects in their art would count in the area.
                if !self.preview && holds_graphics_with_effects(self.symbols, n) {
                    return self.boxed(n);
                }
                if !self.read(n) {
                    return;
                }
                let doc = self.doc;
                let preview = self.preview;
                let hook = |member: &Node| {
                    let art = effects::outline_object(Some(doc), member)?;
                    Some(if preview { art } else { geometric_art(art, false) })
                };
                let plain = (!preview).then(|| geometric_art(n.clone(), false));
                match self.bounded(|| effects::compound_shape_area(Some(doc), plain.as_ref().unwrap_or(n), Some(&hook)), |_| 0) {
                    Some(area) => self.painted(n, &area, FillRule::NonZero),
                    None if self.left.is_some() => {
                        self.limited = true;
                        self.boxed(n);
                    }
                    None => {}
                }
            }
            NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. } => {
                let own = self.preview && effects::has_container_appearance(n);
                let doc = self.doc;
                match own.then(|| self.bounded(|| effects::evaluate_container(Some(doc), n), Node::count_with_masks)).flatten() {
                    Some(art) if art.children().is_none() => self.drawn(&art, depth + 1),
                    // The crop marks around its copies touch nothing, as those around one object do.
                    Some(art) => self.members(&effects::without_carried_marks(&art), depth),
                    None if self.left.is_some() => self.members(n, depth),
                    None => {}
                }
            }
            NodeKind::Text(t) => self.text(n, t, depth),
            NodeKind::Image(_) => {
                if let Some(corners) = n.image_corners() {
                    self.add(polygon(&corners), true);
                }
            }
            NodeKind::PlacedDocument(p) => self.add(quad(p.xf, Rect::new(0.0, 0.0, p.width, p.height)), true),
            NodeKind::SymbolInstance { symbol, .. } if self.charge(EXPANSION) => {
                let doc = self.doc;
                let art = self.bounded(|| effects::outline_object(Some(doc), n), Node::count_with_masks);
                self.limited |= art.is_none() && self.symbols.symbol(symbol).is_some();
                self.evaluated(n, art, depth);
            }
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) if self.charge(EXPANSION) => {
                let mut needs_copy = false;
                if !self.preview && self.charge(n.count_with_masks()) {
                    n.walk(&mut |c| {
                        needs_copy |= matches!(&c.kind, NodeKind::Envelope { options, .. } if options.distort_appearance)
                            || effects::has_geometry(&c.appearance.effects)
                            || c.appearance.items.iter().any(|i| effects::has_geometry(i.effects()));
                    });
                }
                let plain = needs_copy.then(|| geometric_art(n.clone(), false));
                let Some(mut left) = self.left.take() else { return };
                if let Some((art, _)) = effects::expanded_live_group_charged(Some(self.doc), plain.as_ref().unwrap_or(n), &mut left) {
                    self.left = Some(left);
                    self.evaluated(n, Some(art), depth);
                }
            }
            NodeKind::SymbolInstance { .. } | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) => {}
            NodeKind::Mesh(_) => self.boxed(n),
            NodeKind::RulerGuide { .. } => {}
        }
    }

    /// The outlines of `art`, which `n` draws, or the box of `n` if evaluation failed or type has no outline.
    fn evaluated(&mut self, n: &Node, art: Option<Node>, depth: usize) {
        let before = self.found.len();
        let fallback = art.is_none() || matches!(n.kind, NodeKind::Text(_));
        if let Some(art) = art {
            self.drawn(&art, depth + 1);
        }
        if fallback && self.found.len() == before && self.left.is_some() {
            self.boxed(n);
        }
    }

    /// Type by its glyphs, or by its box when it has none.
    fn text(&mut self, n: &Node, t: &vectorcraft_doc::TextObject, depth: usize) {
        if self.preview {
            let doc = self.doc;
            let art = self.bounded(|| effects::outline_object(Some(doc), n), Node::count_with_masks);
            return self.evaluated(n, art, depth);
        }
        let outline = crate::cmd::pathops::text_outline(t);
        if outline.is_empty() { self.boxed(n) } else { self.add(outline.to_bezpath(), true) }
    }

    /// The members of group or layer `n` that are drawn. A clipping path stands for what it clips.
    fn members(&mut self, n: &Node, depth: usize) {
        if !n.clips() {
            for c in n.drawn_children() {
                // The only hidden member among them is the source image that an Image Trace view shows.
                if c.visible {
                    self.drawn(c, depth + 1);
                } else {
                    self.collect(c, depth + 1);
                }
                if self.left.is_none() {
                    break;
                }
            }
            return;
        }
        let Some(clip) = n.clipping_path() else { return };
        let charged = clip.try_walk(&mut |node| {
            if self.charge(1) && self.charge(segments(node)) { std::ops::ControlFlow::Continue(()) } else { std::ops::ControlFlow::Break(()) }
        });
        if charged.is_break() {
            return;
        }
        let preview = self.preview;
        let outline = self.bounded(|| if preview { effects::clip_outline(clip) } else { effects::geometric_clip_outline(clip) }, |_| 0);
        if let Some((path, _)) = outline {
            self.add(path, true);
        }
        if self.left.is_none() {
            return;
        }
        if self.preview
            && let Some(stroke) = clip.clip_paint().stroke
        {
            self.drawn(&stroke, depth + 1);
        }
    }

    /// In preview, the painted fill and stroke outlines of `n`, or the path itself when unpainted.
    /// With geometric bounds, the path itself counts regardless of paint.
    fn painted(&mut self, n: &Node, path: &PathData, rule: FillRule) {
        let paints = || n.appearance.items.iter().filter(|i| effects::paints(i));
        let filled = paints().any(|i| matches!(i, AppearanceItem::Fill(_)));
        if filled || !self.preview || !paints().any(|i| matches!(i, AppearanceItem::Stroke(_))) {
            self.add(path.to_bezpath(), filled);
        }
        if !self.preview {
            return;
        }
        for item in paints() {
            if self.left.is_none() {
                break;
            }
            let AppearanceItem::Stroke(st) = item else { continue };
            // Brush art reaches past the width of its stroke.
            if st.brush.is_some() {
                return self.boxed(n);
            }
            if !self.charge(path.subpaths.iter().map(|sp| sp.segment_count()).sum()) {
                return;
            }
            match effects::stroke::try_outline_region(path, rule, st) {
                Ok(outline) => self.add(outline.to_bezpath(), true),
                Err(_) => {
                    self.limited = true;
                    return self.boxed(n);
                }
            }
        }
    }
}

/// Does visible type in `n` have an inline graphic whose art, or that of a symbol in it, has effects that can
/// change its area ([`has_area_effects`])? Type in a clipping path clips by its letters alone, so it does not
/// count.
fn holds_graphics_with_effects(symbols: &SymbolBoxes, n: &Node) -> bool {
    /// Add the symbols of the inline graphics of the visible type in `n` to `out`.
    fn graphics<'a>(n: &'a Node, out: &mut Vec<&'a str>) {
        if !n.visible {
            return;
        }
        if let NodeKind::Text(t) = &n.kind {
            out.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|g| g.symbol.as_str()));
        }
        let clip = n.clipping_path().map(std::sync::Arc::as_ptr);
        n.drawn_children().filter(|c| Some(std::sync::Arc::as_ptr(c)) != clip).for_each(|c| graphics(c, out));
    }
    let mut left = vec![];
    graphics(n, &mut left);
    let mut seen = std::collections::HashSet::new();
    while let Some(name) = left.pop() {
        if !seen.insert(name) {
            continue;
        }
        let Some(symbol) = symbols.symbol(name) else { continue };
        // The art is drawn even when its outermost object is hidden.
        if has_area_effects(&symbol.art, &mut left) {
            return true;
        }
    }
    false
}

/// Does `n` or an object drawn in it have a visible effect that can change its area, its own, one of a fill or
/// stroke, or one of the frame or path of type? Raster effects, such as a drop shadow, and color adjustments
/// cannot. Adds the symbols of the instances and inline graphics drawn in `n` to `symbols`.
fn has_area_effects<'a>(n: &'a Node, symbols: &mut Vec<&'a str>) -> bool {
    let changes = |e: &vectorcraft_doc::Effect| e.visible && !effects::is_raster(&e.id) && !effects::is_adjustment(&e.id);
    let mut type_path = None;
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbols.push(symbol),
        NodeKind::Text(t) => {
            type_path = t.type_path_appearance();
            symbols.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|g| g.symbol.as_str()));
        }
        _ => {}
    }
    let mut looks = std::iter::once(&*n.appearance).chain(type_path);
    if looks.any(|a| a.effects.iter().chain(a.items.iter().flat_map(|item| item.effects())).any(changes)) {
        return true;
    }
    // A blend and a compound path draw their hidden members too.
    let all = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Compound { .. });
    n.children().into_iter().flatten().filter(|c| all || c.visible).any(|c| has_area_effects(c, symbols))
}

/// The path segments of `n` itself.
fn segments(n: &Node) -> usize {
    n.path_data().map_or(0, |p| p.subpaths.iter().map(|sp| sp.segment_count()).sum())
}

/// Art for geometric measurement, with live geometry effects and strokes that would be baked removed.
fn geometric_art(mut n: Node, mut strip_strokes: bool) -> Node {
    if let NodeKind::Envelope { options, .. } = &mut n.kind {
        let has_margin = options.bounds_margin != [0.0; 4];
        options.distort_appearance &= has_margin;
        strip_strokes |= options.distort_appearance;
    }
    if strip_strokes {
        n.appearance.items.retain(|item| !matches!(item, AppearanceItem::Stroke(_)));
    }
    n.appearance.effects.retain(|e| !e.visible || !effects::is_geometry(&e.id));
    for item in &mut n.appearance.items {
        item.effects_mut().retain(|e| !e.visible || !effects::is_geometry(&e.id));
    }
    for c in n.children_mut().into_iter().flatten() {
        *c = std::sync::Arc::new(geometric_art((**c).clone(), strip_strokes));
    }
    n
}

/// Rectangle `r` placed by `xf`.
fn quad(xf: Affine, r: Rect) -> BezPath {
    polygon(&[(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| xf * Point::from(p)))
}

fn polygon(corners: &[Point; 4]) -> BezPath {
    let [a, b, c, d] = *corners;
    BezPath::from_vec(vec![PathEl::MoveTo(a), PathEl::LineTo(b), PathEl::LineTo(c), PathEl::LineTo(d), PathEl::ClosePath])
}

#[cfg(test)]
mod tests {
    use super::super::align::push_together_within;
    use super::*;
    use crate::{NodeId, Session, cancel::CancelToken};
    use serde_json::json;

    fn pieces(shapes: &[(BezPath, bool)], horiz: bool, limited: &mut bool) -> Option<Vec<Piece>> {
        super::pieces(shapes, horiz, limited, &mut 0)
    }

    fn shifts(outlines: &[Outline], kept: usize, spacing: f64) -> Vec<f64> {
        super::shifts(outlines, kept, spacing, &mut Work::new()).unwrap()
    }

    fn touching(a: &Outline, b: &Outline) -> Option<f64> {
        a.contact(b, &mut Work::new()).unwrap()
    }

    /// The outline of a closed polygon whose points are (along, across) the axis.
    fn outline(points: &[(f64, f64)]) -> Outline {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        points[1..].iter().for_each(|p| path.line_to(*p));
        path.close_path();
        made(pieces(&[(path, true)], true, &mut false).unwrap())
    }

    fn made(pieces: Vec<Piece>) -> Outline {
        Outline::new(pieces, &mut Work::new()).unwrap().unwrap()
    }

    fn square(x: f64, y: f64, size: f64) -> Outline {
        outline(&[(x, y), (x + size, y), (x + size, y + size), (x, y + size)])
    }

    /// The touching point lies inside a side of each shape here, where neither has a corner facing
    /// a corner of the other.
    #[test]
    fn a_corner_meets_the_middle_of_a_slanted_side() {
        let triangle = outline(&[(0.0, 0.0), (100.0, 100.0), (0.0, 100.0)]);
        let square = square(300.0, 20.0, 30.0);
        // The triangle's slanted side is at x = y, and the square's lowest corner is at y = 50.
        assert!((touching(&triangle, &square).unwrap() + 250.0).abs() < 1e-9);
    }

    /// Two V shapes nest: the point of one goes into the notch of the other.
    #[test]
    fn a_point_goes_into_a_notch() {
        let notched = outline(&[(0.0, 0.0), (100.0, 0.0), (40.0, 50.0), (100.0, 100.0), (0.0, 100.0)]);
        let pointed = outline(&[(200.0, 50.0), (260.0, 0.0), (260.0, 100.0)]);
        assert!((touching(&notched, &pointed).unwrap() + 160.0).abs() < 1e-9);
    }

    #[test]
    fn rows_that_only_share_an_edge_pass_each_other() {
        let (upper, lower) = (square(0.0, 0.0, 10.0), square(50.0, 10.0 - 1e-12, 10.0));
        assert_eq!(touching(&upper, &lower), None);
        assert_eq!(shifts(&[upper, lower], 0, 5.0), [0.0, 0.0]);
    }

    /// The third square passes under the second one, which is not level with it, and stops at the
    /// first one's lower arm.
    #[test]
    fn an_object_stops_at_the_farthest_one_in_its_way() {
        let arms = outline(&[(0.0, 0.0), (30.0, 0.0), (30.0, 12.0), (20.0, 12.0), (20.0, 40.0), (0.0, 40.0)]);
        let row = [arms, square(100.0, 0.0, 10.0), square(200.0, 15.0, 10.0)];
        assert_eq!(shifts(&row, 0, 0.0), [0.0, -70.0, -180.0]);
        assert_eq!(shifts(&row, 0, 4.0), [0.0, -66.0, -176.0]);
    }

    #[test]
    fn an_object_slides_through_a_gap_in_an_outline() {
        let upper = quad(Affine::IDENTITY, Rect::new(50.0, -20.0, 60.0, -10.0));
        let lower = quad(Affine::IDENTITY, Rect::new(50.0, 20.0, 60.0, 30.0));
        let gap = made(pieces(&[(upper, true), (lower, true)], true, &mut false).unwrap());
        let row = [square(0.0, 0.0, 10.0), gap, square(100.0, 0.0, 10.0)];
        assert_eq!(shifts(&row, 0, 0.0), [0.0, 0.0, -90.0]);
        assert_eq!(shifts(&row, 2, 0.0), [90.0, 0.0, 0.0]);
    }

    /// The lower arm of the first object reaches the third one before its upper arm reaches the
    /// second, which is kept.
    #[test]
    fn an_object_before_the_kept_one_stops_at_those_after_it_too() {
        let arms = outline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 20.0), (40.0, 20.0), (40.0, 40.0), (0.0, 40.0)]);
        let row = [arms, square(100.0, 0.0, 10.0), square(102.0, 30.0, 10.0)];
        assert_eq!(shifts(&row, 1, 2.0), [60.0, 0.0, 0.0]);
    }

    /// The second object's lower arm would pass under the first one. The starts stay a small gap
    /// apart, whichever object is kept.
    #[test]
    fn an_object_does_not_pass_the_start_of_the_one_before_it() {
        let arm = outline(&[(100.0, 12.0), (170.0, 12.0), (170.0, 0.0), (190.0, 0.0), (190.0, 20.0), (100.0, 20.0)]);
        let row = [square(0.0, 0.0, 10.0), arm];
        assert_eq!(shifts(&row, 0, 0.0), [0.0, LINE - 100.0]);
        assert_eq!(shifts(&row, 1, 0.0), [100.0 - LINE, 0.0]);
        assert_eq!(shifts(&[square(0.0, 0.0, 10.0), square(50.0, 0.0, 20.0)], 0, -30.0), [0.0, LINE - 50.0]);
    }

    #[test]
    fn placement_examines_few_pairs_in_separate_rows_and_in_one_row() {
        let n = 4096;
        for separate in [true, false] {
            let outlines: Vec<_> = (0..n).map(|i| square(i as f64 * 20.0, if separate { i as f64 * 20.0 } else { 0.0 }, 10.0)).collect();
            let mut index = Placement::new(&outlines);
            let placed = index.shifts(n / 2, 0.0, &mut Work::new()).unwrap();
            for (i, shift) in placed.into_iter().enumerate() {
                let expected = if separate { 0.0 } else { (n as f64 / 2.0 - i as f64) * 10.0 };
                assert_eq!(shift, expected);
            }
            assert!(index.pairs < n * n / 16, "separate={separate}, pairs={}", index.pairs);
            let entries = index.wide.len() + index.rows.iter().map(Vec::len).sum::<usize>();
            assert!(entries <= 8 * n);
            if !separate {
                assert_eq!(entries, n);
            }
        }
    }

    #[test]
    fn a_wide_outline_stops_objects_on_both_sides() {
        let wide = outline(&[(100.0, 0.0), (110.0, 0.0), (110.0, 1000.0), (100.0, 1000.0)]);
        let mut outlines = vec![square(0.0, 0.0, 10.0), wide, square(300.0, 0.0, 10.0)];
        outlines.extend((0..100).map(|i| square(400.0 + f64::from(i) * 20.0, 20.0 + f64::from(i) * 9.0, 5.0)));
        let mut index = Placement::new(&outlines);
        assert!(index.rows.len() > 8);
        assert!(index.row_range(&outlines[1]).count() > 8);
        let placed = index.shifts(1, 0.0, &mut Work::new()).unwrap();
        assert_eq!(placed[..3], [90.0, 0.0, -190.0]);
        assert!(index.wide.iter().any(|&(i, _)| i == 1));
    }

    #[test]
    fn an_infinite_overall_span_uses_one_row() {
        let outlines = [square(0.0, -1e308, 1e293), square(2e293, 1e308, 1e293)];
        let mut index = Placement::new(&outlines);
        assert!(!index.span.is_finite());
        assert_eq!(index.rows.len(), 1);
        assert_eq!(index.shifts(0, 0.0, &mut Work::new()).unwrap(), [0.0, 0.0]);
    }

    #[test]
    fn a_single_point_has_no_outline() {
        let path = BezPath::from_vec(vec![PathEl::MoveTo(Point::ZERO)]);
        let mut limited = false;
        assert!(pieces(&[(path, false)], true, &mut limited).unwrap().is_empty());
        assert!(!limited);
    }

    /// A silhouette keeps one piece for a side that hides many others, however many there are.
    #[test]
    fn hidden_sides_do_not_split_the_silhouette() {
        let hidden = (0..200).filter_map(|i| Piece::new((f64::from(i), 1.0), (f64::from(i) + 1.0, 2.0)));
        let pieces: Vec<Piece> = hidden.chain(Piece::new((0.0, 10.0), (200.0, 20.0))).collect();
        assert_eq!(silhouette(&pieces, &mut Work::new()).unwrap().len(), 1);
    }

    /// Every merge compares the pieces of both halves, and a canceled command stops between merges.
    #[test]
    fn a_silhouette_takes_work_for_its_merges() {
        let row = |n: i32| (0..n).filter_map(|i| Piece::new((f64::from(i), 0.0), (f64::from(i) + 1.0, f64::from(i % 2 + 1)))).collect::<Vec<_>>();
        // Eight pieces that all stay take part in three rounds of merges.
        assert_eq!(work_of(|work| silhouette(&row(8), work)), 8 * 3);
        let mut work = Work::new();
        assert!(matches!(canceled(|| silhouette(&row(1 << 15), &mut work)), Err(EngineError::Cancelled)));
        assert!(MAX_WORK - work.left < 2 * CHECK_EVERY);
    }

    #[test]
    fn an_outline_that_is_not_finite_is_refused() {
        let path = BezPath::from_vec(vec![PathEl::MoveTo(Point::ZERO), PathEl::LineTo(Point::new(f64::NAN, 1.0))]);
        let mut limited = false;
        assert_eq!(pieces(&[(path, true)], true, &mut limited), None);
        assert!(limited);
    }

    #[test]
    fn an_outline_with_too_many_segments_is_refused() {
        let mut path = BezPath::from_vec(vec![PathEl::MoveTo(Point::ZERO)]);
        path.extend((0..MAX_SEGMENTS).map(|i| PathEl::LineTo(Point::new((i % 2) as f64, i as f64))));
        let mut limited = false;
        assert_eq!(pieces(&[(path, true)], true, &mut limited), None);
        assert!(limited);
    }

    #[test]
    fn a_stroke_with_too_many_source_segments_is_measured_by_its_preview_box() {
        use craft_geom::{Anchor, SubPath};
        use vectorcraft_doc::color::{Color, Paint};
        use vectorcraft_doc::{Appearance, LineCap, LineJoin, NodeId, StrokeLayer};

        let anchors = (0..=MAX_SEGMENTS + 1).map(|i| Anchor::corner(Point::new(i as f64, 0.0))).collect();
        let path = PathData::new(vec![SubPath::new(anchors, false)]);
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        st.cap = LineCap::Round;
        st.join = LineJoin::Round;
        let n = Node::path(NodeId(1), path, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
        let doc = Document::new(100.0, 100.0);
        let mut work = Work::new();
        let outline = Outline::of(&doc, &n, true, true, &mut work).unwrap().unwrap();
        assert!(outline.limited);
        // The outline that was given up and the box each take their own work.
        assert!(MAX_WORK - work.left > 2 * MAX_SEGMENTS * OUTLINE_STEPS);
        let b = effects::preview::visual_bounds(&doc.symbol_boxes(), &n).unwrap();
        assert_eq!((outline.near_edge, outline.far_edge), (b.x0, b.x1));
    }

    #[test]
    fn an_overlap_clip_with_too_many_segments_is_measured_by_its_box() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, NodeId};

        let zigzag = |id, sign: f64| {
            let mut path = BezPath::new();
            path.move_to((-sign, 0.0));
            path.line_to((sign * (MAX_SEGMENTS / 2) as f64, 0.0));
            path.extend((1..=MAX_SEGMENTS / 2).rev().map(|i| PathEl::LineTo(Point::new(sign * i as f64, 2.0 - ((i + 1) % 2) as f64))));
            path.line_to((-sign, 2.0));
            path.close_path();
            Arc::new(Node::path(NodeId(id), PathData::from_bezpath(&path), Appearance::default()))
        };
        let mut clip = Node::group(NodeId(3), vec![zigzag(1, -1.0), zigzag(2, 1.0)]);
        clip.extras_mut().clip_intersect = true;
        clip.set_clipping_path(true);
        let content_path = PathData::from_bezpath(&quad(Affine::IDENTITY, Rect::new(-2.0, -1.0, 2.0, 3.0)));
        let content = Node::path(NodeId(4), content_path, Appearance::default_art());
        let n = Node::new(NodeId(5), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(content)], clip: true });
        let doc = Document::new(100.0, 100.0);
        let outline = Outline::of(&doc, &n, false, true, &mut Work::new()).unwrap().unwrap();
        assert!(outline.limited);
        assert_eq!((outline.near_edge, outline.far_edge, outline.lo, outline.hi), (-1.0, 1.0, 0.0, 2.0));
    }

    /// Without preview bounds, a compound shape that shows an inline graphic with effects that can change its
    /// area in a clip group is measured by its box, so a Transform effect in the art of the graphic does not
    /// move its edge. With a graphic without effects or with a drop shadow alone, in hidden type, or with the
    /// effects on a hidden object in its art, it is measured by its area, which the front square cuts.
    #[test]
    fn a_compound_shape_with_inline_graphics_has_a_geometric_edge_without_their_effects() {
        use std::sync::Arc;
        use vectorcraft_doc::{Appearance, CharStyle, Effect, InlineArt, NodeId, ShapeMode, Symbol, TextKind, TextObject, TextRun};

        let square = |id, x: f64, size: f64| {
            let r = Rect::new(x, 0.0, x + size, size);
            Node::path(NodeId(id), PathData::from_bezpath(&quad(Affine::IDENTITY, r)), Appearance::default_art())
        };
        // Type with the symbol as its inline graphic, as the art of "Outer" is with the square.
        let with_graphic = |id, symbol: &str| {
            let mut text = TextObject::point(Point::new(10.0, 40.0), "", CharStyle::default());
            text.runs.push(TextRun::inline(InlineArt::new(symbol), CharStyle::default()));
            Node::new(NodeId(id), NodeKind::Text(Box::new(text)))
        };
        // The box also has the front square, which ends at 150.
        let moved = Some(("distort.transform", json!({"moveH": 500.0})));
        let shadow = Some(("stylize.dropShadow", json!({})));
        let cases = [
            ("Square", moved.clone(), true, 150.0),
            ("Outer", moved.clone(), true, 150.0),
            ("Frame", moved.clone(), true, 150.0),
            ("Square", Some(("pathfinder.subtract", json!({}))), true, 150.0),
            ("Outer", None, true, 50.0),
            ("Beside hidden", moved.clone(), true, 50.0),
            ("Square", moved, false, 50.0),
            ("Square", shadow.clone(), true, 50.0),
            ("Outer", shadow, true, 50.0),
        ];
        for (symbol, effect, visible, far) in cases {
            let mut art = square(1, 0.0, 10.0);
            let what = format!("{symbol}, visible: {visible}, effect: {effect:?}");
            if let Some((id, params)) = effect {
                art.appearance.effects.push(Effect { id: id.into(), params, visible: true });
            }
            // Area type whose frame, the square, is painted and has the effect.
            let mut framed = TextObject::point(Point::ZERO, "", CharStyle::default());
            framed.kind = TextKind::Area { frame: art.path_data().unwrap().clone() };
            framed.type_path_paint = Some(Box::new((*art.appearance).clone()));
            let framed = Node::new(NodeId(9), NodeKind::Text(Box::new(framed)));
            let hidden = [art.clone(), with_graphic(10, "Square")].map(|n| Arc::new(Node { visible: false, ..n }));
            let [moved_art, moved_graphic] = hidden;
            let beside_hidden = Node::group(NodeId(11), vec![Arc::new(square(12, 0.0, 10.0)), moved_art, moved_graphic]);
            let mut doc = Document::new(100.0, 100.0);
            for (name, art) in [("Square", art), ("Outer", with_graphic(8, "Square")), ("Frame", framed), ("Beside hidden", beside_hidden)] {
                doc.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
            }
            let mut text = with_graphic(2, symbol);
            text.visible = visible;
            let children = vec![Arc::new(square(3, 0.0, 20.0)), Arc::new(text)];
            let clipped = Node::new(NodeId(4), NodeKind::Group { children, clip: true });
            let mut front = square(6, 50.0, 100.0);
            front.extras_mut().shape_mode = ShapeMode::Subtract;
            let mut shape = Node::group(NodeId(5), vec![Arc::new(square(7, 0.0, 100.0)), Arc::new(clipped), Arc::new(front)]);
            shape.extras_mut().compound_shape = true;
            let outline = Outline::of(&doc, &shape, false, true, &mut Work::new()).unwrap().unwrap();
            let edges = (outline.near_edge, outline.far_edge);
            assert!(edges.0.abs() < 0.01 && (edges.1 - far).abs() < 0.01, "{edges:?} for {what}");
        }
    }

    /// Coincident profiled strokes exceed the stroke outline's sweep budget.
    #[test]
    fn a_stroke_outline_failure_marks_the_box_as_limited() {
        use vectorcraft_doc::color::{Color, Paint};
        use vectorcraft_doc::{Appearance, LineCap, LineJoin, NodeId, StrokeLayer, WidthProfile};

        let mut path = BezPath::new();
        for _ in 0..2048 {
            path.move_to((0.0, 0.0));
            path.line_to((1.0, 0.0));
            path.line_to((1.0, 1.0));
        }
        let path = PathData::from_bezpath(&path);
        let mut st = StrokeLayer::new(Paint::solid(Color::BLACK), 20.0);
        st.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 1.0, 1.0)] });
        st.cap = LineCap::Butt;
        st.join = LineJoin::Miter;
        assert!(effects::stroke::try_outline_region(&path, FillRule::NonZero, &st).is_err());
        let n = Node::path(NodeId(1), path, Appearance { items: vec![AppearanceItem::Stroke(st)], ..Default::default() });
        let doc = Document::new(100.0, 100.0);
        let outline = Outline::of(&doc, &n, true, true, &mut Work::new()).unwrap().unwrap();
        assert!(outline.limited);
        assert_eq!(outline.far_edge, effects::preview::visual_bounds(&doc.symbol_boxes(), &n).unwrap().x1);
    }

    /// Thin strips that lean so far that no earlier one can be ruled out by its box: each is compared
    /// with all those placed before it.
    fn leaning_strips(n: usize) -> Vec<Outline> {
        (0..n).map(|i| i as f64 * 20.0).map(|x| outline(&[(x, 0.0), (x + 1.0, 0.0), (x + 1e5, 100.0), (x + 1e5 - 1.0, 100.0)])).collect()
    }

    /// A row of `n` squares in one group.
    fn squares(n: usize) -> Node {
        use std::sync::Arc;
        use vectorcraft_doc::Appearance;

        let square = |i: usize| {
            let path = PathData::from_bezpath(&quad(Affine::IDENTITY, Rect::new(i as f64 * 20.0, 0.0, i as f64 * 20.0 + 10.0, 10.0)));
            Arc::new(Node::path(NodeId(i as u64 + 2), path, Appearance::default_art()))
        };
        Node::group(NodeId(1), (0..n).map(square).collect())
    }

    /// The work `f` takes. It runs with just that much, and is an error with one step less.
    fn work_of<T>(mut f: impl FnMut(&mut Work) -> Result<T>) -> usize {
        let mut work = Work::new();
        assert!(f(&mut work).is_ok());
        let used = MAX_WORK - work.left;
        assert!(f(&mut Work::up_to(used)).is_ok());
        let Err(e) = f(&mut Work::up_to(used - 1)) else { panic!("one step less than {used} is enough") };
        assert!(e.to_string().contains("too much work"), "{e}");
        used
    }

    fn canceled<T>(f: impl FnOnce() -> T) -> T {
        let token = CancelToken::new();
        token.cancel();
        cancel::scope(&token, None, f)
    }

    /// Each pair takes a step for the placed object and one for each of the two sides that can meet.
    #[test]
    fn every_pair_placed_takes_work() {
        let strips = leaning_strips(256);
        for kept in [0, 255] {
            let used = work_of(|work| super::shifts(&strips, kept, 0.0, work));
            assert!(used >= 3 * (256 * 255 / 2), "kept={kept}: {used}");
        }
    }

    /// A small object meets only the part of a long outline that is level with it.
    #[test]
    fn pieces_out_of_the_shared_span_take_no_work() {
        let mut teeth = vec![(0.0, 0.0)];
        teeth.extend((0..1000).map(|i| (10.0 + f64::from(i % 2), f64::from(i))));
        teeth.push((0.0, 999.0));
        let (long, small) = (outline(&teeth), square(50.0, 500.25, 0.5));
        let mut work = Work::new();
        assert!(long.far.len() > 900);
        assert!(long.contact(&small, &mut work).unwrap().is_some());
        // One side of the long outline and one of the small one.
        assert_eq!(MAX_WORK - work.left, 2);
    }

    #[test]
    fn a_canceled_placement_stops_at_the_next_look() {
        let strips = leaning_strips(512);
        let mut work = Work::new();
        let placed = canceled(|| Placement::new(&strips).shifts(0, 0.0, &mut work));
        assert!(matches!(placed, Err(EngineError::Cancelled)));
        assert!(MAX_WORK - work.left < 2 * CHECK_EVERY);
    }

    /// Two squares take less work than lies between two looks.
    #[test]
    fn a_short_placement_is_canceled_at_its_end() {
        let row = [square(0.0, 0.0, 10.0), square(50.0, 0.0, 10.0)];
        assert!(matches!(canceled(|| super::shifts(&row, 0, 0.0, &mut Work::new())), Err(EngineError::Cancelled)));
    }

    #[test]
    fn a_canceled_outline_stops_at_the_next_member() {
        let (doc, n) = (Document::new(100.0, 100.0), squares(100));
        let (symbols, brushes) = (doc.symbol_boxes(), BrushBoxes::default());
        let mut shapes = Shapes {
            doc: &doc,
            symbols: &symbols,
            brushes: &brushes,
            preview: false,
            left: Some(MAX_SEGMENTS),
            uncharged: 0,
            limited: false,
            found: vec![],
        };
        canceled(|| shapes.drawn(&n, 0));
        assert!(shapes.found.is_empty());
        assert!(matches!(canceled(|| Outline::of(&doc, &n, false, true, &mut Work::new())), Err(EngineError::Cancelled)));
    }

    /// An outline takes work for its members and path elements and again for the straight segments
    /// made of them.
    #[test]
    fn an_outline_takes_work_for_what_it_reads() {
        let (doc, n) = (Document::new(100.0, 100.0), squares(100));
        let used = work_of(|work| Outline::of(&doc, &n, false, true, work));
        // Each square is a member and has at least four path elements, and as many segments.
        assert!(used >= 100 * (1 + 4 + 4) * OUTLINE_STEPS, "{used}");
    }

    /// The members of a compound shape are read by path operations, and those of an object measured
    /// by its box by the box. Neither counts toward the limit of one object.
    #[test]
    fn compound_shapes_and_boxes_take_work_for_their_members() {
        let doc = Document::new(100.0, 100.0);
        let row = squares(50);
        let mut compound = squares(50);
        compound.extras_mut().compound_shape = true;
        let (symbols, brushes) = (doc.symbol_boxes(), BrushBoxes::default());
        let shapes = || Shapes {
            doc: &doc,
            symbols: &symbols,
            brushes: &brushes,
            preview: false,
            left: Some(MAX_SEGMENTS),
            uncharged: 0,
            limited: false,
            found: vec![],
        };
        let (mut area, mut boxed) = (shapes(), shapes());
        area.drawn(&compound, 0);
        boxed.boxed(&row);
        // The group, and each square with its four sides.
        assert_eq!((area.uncharged, boxed.uncharged), (1 + 50 * 5, 1 + 50 * 5));
        assert!(area.used() > area.uncharged && boxed.used() > boxed.uncharged);
        // Once nothing is left, no box is measured.
        let mut spent = Shapes { left: None, ..shapes() };
        spent.boxed(&row);
        assert_eq!(spent.uncharged, 0);
        // Reading stops at the first member past what a command may read, and once it is canceled.
        let full = MAX_WORK / OUTLINE_STEPS;
        let mut over = Shapes { uncharged: full, ..shapes() };
        over.boxed(&row);
        let mut stopped = shapes();
        canceled(|| stopped.boxed(&row));
        assert_eq!((over.uncharged, stopped.uncharged), (full + 1, 1));
        assert!(over.found.is_empty() && over.left.is_none() && stopped.left.is_none());
    }

    /// A brushed stroke with more brush art than one measurement makes counts by its width, and its outline
    /// is limited, so that the command warns.
    #[test]
    fn a_brushed_outline_past_the_brush_art_limit_is_limited() {
        use craft_geom::SubPath;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, NodeId};

        let doc = Document::new(100.0, 100.0);
        for (count, limited) in [(10, false), (effects::MAX_LOOKED_AT + 1, true)] {
            let points: Vec<Point> = (0..count).map(|i| Point::new((i % 100) as f64, (i % 2) as f64)).collect();
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            let n = Node::path(NodeId(1), PathData::new(vec![SubPath::polyline(&points, false)]), look);
            let outline = Outline::of(&doc, &n, true, true, &mut Work::new()).unwrap().unwrap();
            assert_eq!(outline.limited, limited, "{count} anchors");
        }
    }

    /// An instance that scales the strokes in its symbol's art is measured by its placed art. This
    /// one is nested so deep that it counts by its box.
    #[test]
    fn measuring_symbol_art_takes_work() {
        use std::sync::Arc;
        use vectorcraft_doc::Symbol;

        let mut doc = Document::new(100.0, 100.0);
        doc.symbols.push(Symbol { dynamic: false, name: "Row".into(), art: Arc::new(squares(500)) });
        let mut n = Node::new(NodeId(900), NodeKind::SymbolInstance { symbol: "Row".into(), xf: Affine::IDENTITY });
        n.scale_art_strokes(3.0);
        let symbols = doc.symbol_boxes();
        effects::preview::visual_bounds(&symbols, &n).unwrap();
        let measured = symbols.bounds_work_used() as usize;
        assert!(measured >= 500, "{measured}");
        for i in 0..=MAX_DEPTH as u64 {
            n = Node::group(NodeId(901 + i), vec![Arc::new(n)]);
        }
        let used = work_of(|work| Outline::of(&doc, &n, true, true, work));
        assert!(used >= measured * OUTLINE_STEPS, "{used}");
    }

    /// The work of all the objects counts together: enough for each of them alone is not enough.
    #[test]
    fn a_selection_that_needs_too_much_work_is_left_alone() {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 1000, "height": 1000})).unwrap();
        let ids: Vec<u64> = (0..20)
            .map(|i| s.execute("shape.rectangle", &json!({"x": i * 40, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap())
            .collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let state = |s: &Session| {
            let st = s.doc().unwrap();
            let lefts: Vec<f64> = ids.iter().map(|id| st.doc.bounds_of(&[NodeId(*id)], false).unwrap().x0).collect();
            (lefts, st.revision, st.history.undo.len())
        };
        let before = state(&s);
        let params = json!({"bounds": "geometric"});
        let d = &s.doc().unwrap().doc;
        let one = work_of(|work| Outline::of(d, d.node(NodeId(ids[0])).unwrap(), false, true, work));
        let e = push_together_within(&mut s, &params, &mut Work::up_to(one * 10)).unwrap_err();
        assert!(e.to_string().contains("too much work"), "{e}");
        assert_eq!(state(&s), before);
        // Enough for the outlines, and not for placing them.
        let e = push_together_within(&mut s, &params, &mut Work::up_to(one * 20 + 1)).unwrap_err();
        assert!(e.to_string().contains("too much work"), "{e}");
        assert_eq!(state(&s), before);
        push_together_within(&mut s, &params, &mut Work::new()).unwrap();
        assert_ne!(state(&s).0, before.0);
    }
}
