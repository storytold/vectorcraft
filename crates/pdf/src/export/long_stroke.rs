//! Long strokes, written in pieces.
//!
//! A renderer that drops the end of a long path ([`super::clip`]) drops the end of a long stroke too:
//! it fills the outline around the stroke, which is over twice as long as the path. Such a stroke is
//! drawn as several strokes, each along some of the path's contours. A contour too long for one stroke
//! is cut, and the strokes on both sides of a cut run over each other there, so the joins, the caps and
//! the dashes stay where they are.

use kurbo::{ParamCurve, ParamCurveArclen, PathSeg, Point, Vec2};

use super::clip::{Limits, MAX_PARTS, outline, subpath};
use super::exporter::{alpha_mask, white};
use super::{Affine, BezPath, Exporter, Fill, NormalizedF32, Path, PathEl, Rect, Stroke, StrokeAlign, StrokeDash, StrokeLayer, Surface, krilla};
use krilla::paint::{LineCap, LineJoin};

/// Where in a cut segment the piece after the cut starts, and where the piece before it ends: both paint
/// what is between.
const CUT: (f64, f64) = (0.25, 0.75);

/// What makes the outline of a stroke longer than its path, in the space of the path.
#[derive(Clone)]
struct Style {
    width: f64,
    cap: LineCap,
    /// The miter limit of mitered joins.
    miter: Option<f64>,
    round_joins: bool,
    dash: Option<Dash>,
}

/// The dashes of a stroke: the lengths of dashes and gaps in turn, and the length into them the stroke
/// starts at.
#[derive(Clone)]
struct Dash {
    array: Vec<f64>,
    offset: f64,
}

impl Dash {
    /// The length the dashes repeat over.
    fn period(&self) -> f64 {
        self.array.iter().sum()
    }

    /// The dash a stroke is in `along` it. `None` in a gap.
    fn at(&self, along: f64) -> Option<InDash> {
        let mut into = (self.offset + along).rem_euclid(self.period());
        for (i, length) in self.array.iter().enumerate() {
            if into < *length {
                // The gaps are next to the dash, also from one period to the next.
                let gap = |i: usize| self.array.get(i % self.array.len()).copied().unwrap_or(0.0);
                let gaps = (gap(i + self.array.len() - 1), gap(i + 1));
                return i.is_multiple_of(2).then_some(InDash { into, left: length - into, gaps });
            }
            into -= length;
        }
        None
    }
}

/// A place in a dash.
struct InDash {
    /// How much of the dash is before it.
    into: f64,
    /// How much of the dash is after it.
    left: f64,
    /// The lengths of the gaps before and after the dash.
    gaps: (f64, f64),
}

impl Style {
    fn of(stroke: &Stroke) -> Self {
        let dash = |d: &StrokeDash| {
            let dash = Dash { array: d.array.iter().copied().map(f64::from).collect(), offset: d.offset.into() };
            (dash.period() > 0.0).then_some(dash)
        };
        Self {
            width: stroke.width.into(),
            cap: stroke.line_cap,
            miter: (stroke.line_join == LineJoin::Miter).then(|| stroke.miter_limit.into()),
            round_joins: stroke.line_join == LineJoin::Round,
            dash: stroke.dash.as_ref().and_then(dash),
        }
    }

    /// How far the stroke paints from the middle of the path.
    fn reach(&self) -> f64 {
        self.width / 2.0 * self.miter.unwrap_or(1.0).max(std::f64::consts::SQRT_2)
    }

    /// The outline of the stroke for each unit across and down of its path: both sides, and the ends of
    /// the dashes.
    fn along(&self) -> f64 {
        2.0 + self.dash.as_ref().map_or(0.0, |d| 8.0 * self.width * d.array.len().div_ceil(2) as f64 / d.period())
    }

    /// The outline of a join: `sharp` for one that turns by more than a right angle, where a miter can
    /// be as long as the limit.
    fn join(&self, sharp: bool) -> f64 {
        self.width * (4.0 + if sharp { 2.0 * self.miter.unwrap_or(0.0) } else { 0.0 })
    }

    /// The outline of the caps of a contour.
    fn caps(&self) -> f64 {
        8.0 * self.width
    }

    /// The most that the outline of the stroke along `path` measures.
    fn most(&self, path: &BezPath) -> f64 {
        path.segments().map(|g| outline(&g) * self.along() + self.join(true) + self.caps()).sum()
    }
}

/// Whether the outline of stroke `st` along `path` may be longer than `limits` allow. A stroke on one
/// side of its path is drawn twice as wide.
pub(super) fn may_be_long(path: &BezPath, st: &StrokeLayer, limits: Limits) -> bool {
    let dash = st.dash.as_ref().map(|d| Dash { array: d.pattern.clone(), offset: d.offset }).filter(|d| d.period() > 0.0);
    let width = if st.align == StrokeAlign::Center { st.width } else { 2.0 * st.width };
    let style = Style { width, cap: LineCap::Butt, miter: Some(st.miter_limit), round_joins: false, dash };
    style.most(path) > limits.outline
}

/// A run of joined segments, with the line that closes it, and the elements it was drawn with.
struct Contour {
    elements: Vec<PathEl>,
    segs: Vec<PathSeg>,
    closed: bool,
}

/// One stroke of a long stroke.
struct Piece {
    path: BezPath,
    cap: LineCap,
    dashes: Dashes,
}

/// The dashes of a [`Piece`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dashes {
    /// Those of the whole stroke: the piece holds whole contours.
    AsWritten,
    /// Those of the whole stroke, from this length into them on.
    From(f64),
    /// None: the piece is in one dash, or the stroke has none.
    Solid,
}

impl Exporter<'_> {
    /// Strokes `bp` (`path`), in pieces when the outline of the stroke is longer than some renderers draw
    /// on `page`. `opaque`: the paint is opaque everywhere. Neighboring pieces paint over each other, so
    /// a stroke that shows what is below it is painted once, through a mask of the pieces, or whole where
    /// there can be no mask ([`Self::masks_parts`]).
    pub(super) fn draw_stroke(&mut self, s: &mut Surface, (bp, path): (&BezPath, &Path), stroke: Stroke, opaque: bool, page: Rect) {
        s.set_fill(None);
        let over = self.covers(s, opaque, stroke.opacity);
        let found = if over || self.masks_parts(s) { self.stroke_pieces(s, bp, &stroke, page) } else { None };
        match found {
            None => {
                s.set_stroke(Some(stroke));
                s.draw_path(path);
            }
            Some(found) if over => draw_pieces(s, &found, &stroke),
            Some(found) => {
                let white = Stroke { paint: white(), opacity: NormalizedF32::ONE, ..stroke.clone() };
                let mask = alpha_mask(s, |ms| draw_pieces(ms, &found, &white));
                self.masked = true;
                let reach = Style::of(&stroke).reach() + 1.0;
                let fill = Fill { paint: stroke.paint, opacity: stroke.opacity, rule: krilla::paint::FillRule::NonZero };
                s.set_stroke(None);
                self.fill_through(s, mask, fill, bp.control_box().inflate(reach, reach), page);
                s.set_fill(None);
            }
        }
        s.set_stroke(None);
    }

    /// The pieces to draw `stroke` along `bp` in. `None` when it can be drawn whole, and when it can't be
    /// divided.
    fn stroke_pieces(&self, s: &Surface, bp: &BezPath, stroke: &Stroke, page: Rect) -> Option<Vec<(Path, Piece)>> {
        let limits = Limits::on_page(Affine::scale(self.page_unit) * super::exporter::ctm(s))?;
        let style = Style::of(stroke);
        let reach = style.reach() + 1.0;
        let found = pieces(bp, &style, limits, page)?;
        // Pieces of whole contours have nothing to run over.
        let cut = found.iter().any(|p| p.dashes != Dashes::AsWritten);
        let shown = page.inflate(reach, reach).intersect(bp.control_box());
        if (cut && limits.loses_overlap(shown)) || found.iter().any(|p| self.past_reals(s, p.path.control_box())) {
            return None;
        }
        found.into_iter().map(|p| Some((super::exporter::to_path(s, &p.path)?, p))).collect()
    }
}

/// Draws each of `pieces` with `stroke`.
fn draw_pieces(s: &mut Surface, pieces: &[(Path, Piece)], stroke: &Stroke) {
    for (path, piece) in pieces {
        let from = |offset: f64| stroke.dash.as_ref().map(|d| StrokeDash { array: d.array.clone(), offset: offset as f32 });
        let dash = match piece.dashes {
            Dashes::AsWritten => stroke.dash.clone(),
            Dashes::From(offset) => from(offset),
            Dashes::Solid => None,
        };
        s.set_stroke(Some(Stroke { line_cap: piece.cap, dash, ..stroke.clone() }));
        s.draw_path(path);
    }
    s.set_stroke(None);
}

/// The pieces a stroke of `style` along `path` is drawn in, whose outlines are within `limits` where
/// `page` shows them. Contours the page doesn't show are left out. `None` when the outline of the whole
/// stroke is short enough, when a contour has no segment to cut where it is needed, when there are more
/// than [`MAX_PARTS`], and when the operation is canceled.
fn pieces(path: &BezPath, style: &Style, limits: Limits, page: Rect) -> Option<Vec<Piece>> {
    let longest = limits.outline;
    if style.most(path) <= longest {
        return None;
    }
    let reach = style.reach() + 1.0;
    let shown = page.inflate(reach, reach);
    let contours = contours(path);
    let measured: Vec<Vec<f64>> = contours.iter().map(|c| lengths(c, style, shown)).collect();
    // A contour that is nowhere on the page paints nothing there.
    let total = |lengths: &[f64]| Some(lengths.iter().sum::<f64>()).filter(|l| *l > 0.0).map(|l| l + style.caps());
    if measured.iter().filter_map(|l| total(l)).sum::<f64>() <= longest {
        return None;
    }
    let mut out: Vec<Piece> = vec![];
    // The contours that are next to each other in one piece.
    let mut joined = (BezPath::new(), 0.0);
    let whole = |path: BezPath| Piece { path, cap: style.cap, dashes: Dashes::AsWritten };
    for (contour, along) in contours.into_iter().zip(measured) {
        let Some(length) = total(&along) else { continue };
        if joined.1 > 0.0 && joined.1 + length > longest {
            out.push(whole(std::mem::take(&mut joined).0));
        }
        if length > longest {
            for (contour, style) in at_dashes(contour, style) {
                let along = lengths(&contour, &style, shown);
                if total(&along).is_some() {
                    cut(contour, along, &style, limits, &mut out)?;
                }
            }
        } else {
            joined.0.extend(contour.elements);
            joined.1 += length;
        }
        if out.len() > MAX_PARTS || vectorcraft_doc::cancel::is_cancelled() {
            return None;
        }
    }
    if joined.1 > 0.0 {
        out.push(whole(joined.0));
    }
    (out.len() <= MAX_PARTS).then_some(out)
}

/// The contours of `path`.
fn contours(path: &BezPath) -> Vec<Contour> {
    let mut out: Vec<Contour> = vec![];
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let mut open = false;
    for el in path.elements() {
        if let PathEl::MoveTo(p) = *el {
            (start, at, open) = (p, p, false);
        }
        if !open {
            out.push(Contour { elements: vec![PathEl::MoveTo(start)], segs: vec![], closed: false });
            open = true;
        }
        let Some(contour) = out.last_mut() else { continue };
        let seg = match *el {
            PathEl::MoveTo(_) => continue,
            PathEl::LineTo(p) => PathSeg::Line(kurbo::Line::new(at, p)),
            PathEl::QuadTo(a, p) => PathSeg::Quad(kurbo::QuadBez::new(at, a, p)),
            PathEl::CurveTo(a, b, p) => PathSeg::Cubic(kurbo::CubicBez::new(at, a, b, p)),
            PathEl::ClosePath => PathSeg::Line(kurbo::Line::new(at, start)),
        };
        contour.elements.push(*el);
        if matches!(el, PathEl::ClosePath) {
            contour.closed = true;
            // What follows starts a contour at the same point.
            (at, open) = (start, false);
            // A closed point is a dot where the stroke has round caps.
            if seg.start() == seg.end() && !contour.segs.is_empty() {
                continue;
            }
        }
        contour.segs.push(seg);
        if !matches!(el, PathEl::ClosePath) {
            at = seg.end();
        }
    }
    out.retain(|c| !c.segs.is_empty());
    out
}

/// The outline of a stroke of `style` along each segment of `contour`, with the join before it: 0 where
/// it doesn't reach `shown`.
fn lengths(contour: &Contour, style: &Style, shown: Rect) -> Vec<f64> {
    // However far a segment goes past the page, a renderer draws no more of it than is there.
    let most = 3.0 * (shown.width() + shown.height());
    let before = contour.segs.last().filter(|_| contour.closed).into_iter().chain(&contour.segs);
    // An open contour has no join before its first segment, which gets the length of one all the same.
    let before = contour.segs.first().filter(|_| !contour.closed).into_iter().chain(before);
    before
        .zip(&contour.segs)
        .map(|(before, seg)| {
            let c = seg.to_cubic();
            let b = Rect::from_points(c.p0, c.p1).union(Rect::from_points(c.p2, c.p3));
            if b.x0 > shown.x1 || b.x1 < shown.x0 || b.y0 > shown.y1 || b.y1 < shown.y0 {
                return 0.0;
            }
            let turn = tangents(before).1.dot(tangents(seg).0);
            outline(seg).min(most) * style.along() + style.join(turn < 0.0)
        })
        .collect()
}

/// The directions `seg` starts and ends in.
fn tangents(seg: &PathSeg) -> (Vec2, Vec2) {
    let c = seg.to_cubic();
    let first = |ways: [Vec2; 3]| ways.into_iter().find(|v| v.hypot2() > 0.0).unwrap_or_default();
    (first([c.p1 - c.p0, c.p2 - c.p0, c.p3 - c.p0]), first([c.p3 - c.p2, c.p3 - c.p1, c.p3 - c.p0]))
}

/// The contours to cut `contour` in, with the style of each. A dash that runs on through the start of a
/// closed contour has a join there and no caps: it is a contour of its own, without dashes, and what is
/// between the gaps around it is the other one.
fn at_dashes(contour: Contour, style: &Style) -> Vec<(Contour, Style)> {
    let total: f64 = contour.segs.iter().map(|seg| seg.arclen(1e-6)).sum();
    let ends = style.dash.as_ref().filter(|_| contour.closed).and_then(|d| Some((d, d.at(0.0)?, d.at(total)?)));
    let Some((dash, first, last)) = ends else { return vec![(contour, style.clone())] };
    // `left` of the dash at the start is after it, and `run` of the dash at the end before it.
    let (left, run) = (first.left, last.into);
    let solid = Style { dash: None, ..style.clone() };
    if left >= total {
        return vec![(contour, solid)];
    }
    // A dash that starts where the contour ends paints nothing before it.
    if run < 1e-4 {
        return vec![(contour, style.clone())];
    }
    let open = |segs: Vec<PathSeg>| Contour { elements: vec![], segs, closed: false };
    let mut joined = between(&contour.segs, total - run, total);
    joined.extend(between(&contour.segs, 0.0, left));
    let joined = (open(joined), solid);
    // From the middle of one gap to the middle of the other: at the ends of the dash, the rounding of the
    // file could leave a sliver of it here, with caps of its own.
    let (start, end) = (left + first.gaps.1 / 2.0, total - run - last.gaps.0 / 2.0);
    if end - start < 1e-4 {
        return vec![joined];
    }
    let rest = Style { dash: Some(Dash { offset: dash.offset + start, ..dash.clone() }), ..style.clone() };
    vec![joined, (open(between(&contour.segs, start, end)), rest)]
}

/// What of `segs`, which are joined, is from the length `from` to the length `to` along them.
fn between(segs: &[PathSeg], from: f64, to: f64) -> Vec<PathSeg> {
    let mut out = vec![];
    let mut along = 0.0;
    for seg in segs {
        let length = seg.arclen(1e-6);
        let (start, end) = ((from - along).max(0.0), (to - along).min(length));
        along += length;
        if end - start < 1e-9 {
            continue;
        }
        let at = |v: f64| {
            if v <= 0.0 {
                0.0
            } else if v >= length {
                1.0
            } else {
                seg.inv_arclen(v, 1e-6)
            }
        };
        out.push(if (start, end) == (0.0, length) { *seg } else { seg.subsegment(at(start)..at(end)) });
    }
    out
}

/// Adds the pieces of `contour`, whose segments have the outlines `lengths`, to `out`. Each piece runs
/// over the one before it for at least `overlap`. `None` when a piece would be longer than `longest`.
fn cut(contour: Contour, mut lengths: Vec<f64>, style: &Style, limits: Limits, out: &mut Vec<Piece>) -> Option<()> {
    let mut segs = contour.segs;
    // Dashes start over at the start of a closed contour. Without them it has no ends, so it is cut
    // where the first piece starts too, and the ends of its pieces need no caps.
    let ring = contour.closed && style.dash.is_none();
    let cap = if ring { LineCap::Butt } else { style.cap };
    // A cap at a cut must stay within the stroke: no cap does anywhere, a round one does where the joins
    // are round, and any does on a line that goes on for half the width.
    let anywhere = cap == LineCap::Butt || (cap == LineCap::Round && style.round_joins);
    let chord = |seg: &PathSeg| seg.start().distance(seg.end());
    // Whether the pieces on both sides of a cut in `seg` run over each other enough within it.
    let long = |seg: &PathSeg| (CUT.1 - CUT.0) * chord(seg) >= limits.overlap;
    let straight = |seg: &PathSeg| matches!(seg, PathSeg::Line(_)) && chord(seg) >= 2.0 * style.width && long(seg);
    if ring {
        // In one long segment if there is one, else the last piece ends some segments after the start.
        let first = segs.iter().position(long);
        segs.rotate_left(first.unwrap_or(0));
        lengths.rotate_left(first.unwrap_or(0));
        let mut over = 0.0;
        for i in 0..segs.len() {
            over += chord(&segs[i]);
            segs.push(segs[i]);
            lengths.push(lengths[i]);
            if first.is_some() || over >= limits.overlap {
                break;
            }
        }
    }
    let last = segs.len().checked_sub(1)?;
    // How far along the contour each segment starts, for the dashes.
    let mut starts: Vec<f64> = vec![];
    if style.dash.is_some() {
        let mut along = 0.0;
        for seg in &segs {
            starts.push(along);
            along += seg.arclen(1e-6);
        }
    }
    // The piece from segment `from` to `to`: `ends` says whether it starts and ends within them.
    let piece = |from: usize, to: usize, ends: (bool, bool)| {
        let part = |i: usize| {
            let start = if i == from && ends.0 { CUT.0 } else { 0.0 };
            let end = if i == to && ends.1 { CUT.1 } else { 1.0 };
            if (start, end) == (0.0, 1.0) { segs[i] } else { segs[i].subsegment(start..end) }
        };
        let dashes = style.dash.as_ref().map_or(Dashes::Solid, |d| {
            let skipped = if ends.0 { segs[from].subsegment(0.0..CUT.0).arclen(1e-6) } else { 0.0 };
            Dashes::From((d.offset + starts[from] + skipped).rem_euclid(d.period()))
        });
        // In one subpath, which has a join at each corner and dashes that go on around it.
        Piece { path: subpath((from..=to).map(part)), cap, dashes }
    };
    let (mut from, mut length, mut start_cut) = (0, style.caps(), ring && long(&segs[0]));
    // The last segment after the first one of the piece that the piece can end in.
    let mut at: Option<usize> = None;
    for i in 0..=last {
        length += lengths[i];
        if length > limits.outline {
            let to = at.take()?;
            let within = long(&segs[to]);
            out.push(piece(from, to, (start_cut, within)));
            // The next piece starts far enough before the end of this one.
            let mut next = to;
            let mut over = chord(&segs[to]);
            while !within && over < limits.overlap && next > from {
                next -= 1;
                over += chord(&segs[next]);
            }
            if next == from || out.len() > MAX_PARTS {
                return None;
            }
            (from, start_cut) = (next, within);
            length = style.caps() + lengths[from..=i].iter().sum::<f64>();
            if length > limits.outline {
                return None;
            }
        }
        if i > from && (anywhere || straight(&segs[i])) {
            at = Some(i);
        }
    }
    out.push(piece(from, last, (start_cut, ring && long(&segs[last]))));
    Some(())
}

#[cfg(test)]
mod tests {
    use kurbo::Shape;

    use super::*;

    const PLAIN: Style = Style { width: 2.0, cap: LineCap::Butt, miter: None, round_joins: false, dash: None };
    const PAGE: Rect = Rect::new(-10.0, -10.0, 1000.0, 1000.0);

    /// [`super::pieces`] with outlines up to `longest`, which run 2 over each other at least.
    fn pieces(path: &BezPath, style: &Style, longest: f64, page: Rect) -> Option<Vec<Piece>> {
        super::pieces(path, style, Limits { outline: longest, overlap: 2.0 }, page)
    }

    /// `n` lines down the page, 10 apart and 100 long.
    fn hatch(n: u32) -> BezPath {
        let mut path = BezPath::new();
        for i in 0..n {
            let x = f64::from(i) * 10.0;
            path.move_to((x, 0.0));
            path.line_to((x, 100.0));
        }
        path
    }

    /// One contour that goes down and up the page `n` times, 10 across each time.
    fn meander(n: u32) -> BezPath {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 0..n {
            let x = f64::from(i) * 20.0;
            path.line_to((x, 100.0));
            path.line_to((x + 10.0, 100.0));
            path.line_to((x + 10.0, 0.0));
            path.line_to((x + 20.0, 0.0));
        }
        path
    }

    /// A closed contour of 4810, which doesn't run over itself.
    fn ring() -> BezPath {
        let mut path = meander(20);
        path.line_to((400.0, -5.0));
        path.line_to((0.0, -5.0));
        path.close_path();
        path
    }

    /// The outline of a piece, with its joins and caps.
    fn length(piece: &Piece, style: &Style) -> f64 {
        contours(&piece.path).iter().map(|c| lengths(c, style, PAGE).iter().sum::<f64>() + style.caps()).sum()
    }

    /// Whether a stroke without dashes along `path` paints `p`: it is beside a segment, or at a corner
    /// that is no end.
    fn paints(path: &BezPath, p: Point, width: f64) -> bool {
        contours(path).iter().any(|c| {
            let beside = c.segs.iter().any(|seg| {
                let (a, b) = (seg.start(), seg.end());
                let along = (p - a).dot(b - a) / (b - a).hypot2();
                (0.0..=1.0).contains(&along) && p.distance(a.lerp(b, along)) <= width / 2.0
            });
            let corners = if c.closed { &c.segs[..] } else { &c.segs[1..] };
            beside || corners.iter().any(|seg| p.distance(seg.start()) <= width / 2.0)
        })
    }

    #[test]
    fn a_short_stroke_has_no_pieces() {
        assert!(pieces(&hatch(10), &PLAIN, 10_000.0, PAGE).is_none());
    }

    #[test]
    fn contours_are_drawn_whole_in_as_many_strokes_as_they_need() {
        let path = hatch(100);
        let found = pieces(&path, &PLAIN, 3000.0, PAGE).unwrap();
        assert!(found.len() > 4, "{} pieces", found.len());
        assert!(found.iter().all(|p| length(p, &PLAIN) <= 3000.0));
        // Every line is there once, as it was drawn.
        let drawn: Vec<PathEl> = found.iter().flat_map(|p| p.path.elements().to_vec()).collect();
        assert_eq!(drawn, path.elements());
    }

    #[test]
    fn the_pieces_of_one_contour_paint_what_the_whole_stroke_paints() {
        let open = meander(20);
        let mut closed = open.clone();
        closed.line_to((400.0, 200.0));
        closed.line_to((0.0, 200.0));
        closed.close_path();
        for (path, cap) in [(&open, LineCap::Butt), (&open, LineCap::Round), (&closed, LineCap::Square)] {
            let style = Style { cap, ..PLAIN };
            let found = pieces(path, &style, 1500.0, PAGE).unwrap();
            assert!(found.len() > 4, "{} pieces", found.len());
            assert!(found.iter().all(|p| length(p, &style) <= 1500.0));
            for i in 0..420 {
                for j in 0..70 {
                    let p = Point::new(f64::from(i) - 5.3, f64::from(j) * 3.0 - 2.7);
                    let drawn = found.iter().any(|piece| paints(&piece.path, p, style.width));
                    assert_eq!(drawn, paints(path, p, style.width), "at {p:?}, {cap:?}");
                }
            }
        }
    }

    /// The end of a piece of a line from 64.1 to 480.7 is a rounding error away from 480.7, where the next
    /// line starts. A piece that started a contour there would lose the join and start its dashes over.
    #[test]
    fn a_piece_of_a_contour_at_fractions_of_a_point_is_one_contour() {
        let mut path = BezPath::new();
        path.move_to((0.0, 64.1));
        for i in 1..40 {
            path.line_to((f64::from(i) * 10.0, if i % 2 == 0 { 64.1 } else { 480.7 }));
        }
        let mut closed = path.clone();
        closed.close_path();
        let dashed = |array: Vec<f64>| Style { dash: Some(Dash { array, offset: 0.0 }), ..PLAIN };
        // The closed contour is 16,822.7 long: the last of its long dashes runs on through its start.
        let cases =
            [("plain", &path, PLAIN), ("dashed", &path, dashed(vec![7.0, 4.0])), ("a dash through the start", &closed, dashed(vec![1000.0, 0.5]))];
        for (name, path, style) in cases {
            let found = pieces(path, &style, 10_000.0, PAGE).unwrap();
            assert!(found.len() > 2, "{name}: {} pieces", found.len());
            for piece in &found {
                let starts = piece.path.elements().iter().filter(|el| matches!(el, PathEl::MoveTo(_))).count();
                assert_eq!(starts, 1, "{name}: contours of a piece of {:?}", piece.dashes);
            }
            if name == "a dash through the start" {
                assert_eq!(found[0].dashes, Dashes::Solid, "the dash that runs through the start");
            }
        }
    }

    /// The ends of the pieces of a closed contour need no caps, which would stick out of a curve.
    #[test]
    fn only_the_pieces_of_a_closed_contour_lose_their_caps() {
        let circle = kurbo::Circle::new((500.0, 500.0), 400.0).to_path(1e-6);
        let round = Style { cap: LineCap::Round, ..PLAIN };
        let found = pieces(&circle, &round, 4000.0, PAGE).unwrap();
        assert!(found.len() > 1 && found.iter().all(|p| p.cap == LineCap::Butt));
        // Open, the circle has ends with caps, and no line to cut. Round joins cover a round cap anywhere.
        let open: BezPath = circle.elements().iter().copied().filter(|el| !matches!(el, PathEl::ClosePath)).collect();
        assert!(pieces(&open, &round, 4000.0, PAGE).is_none());
        let found = pieces(&open, &Style { round_joins: true, ..round }, 4000.0, PAGE).unwrap();
        assert!(found.len() > 1 && found.iter().all(|p| p.cap == LineCap::Round));
    }

    /// Segments shorter than the pieces must run over each other are not cut: the pieces share some.
    #[test]
    fn pieces_of_short_segments_run_over_each_other() {
        let mut ring = BezPath::new();
        let sides = 2000;
        for i in 0..sides {
            let (sin, cos) = (f64::from(i) / f64::from(sides) * std::f64::consts::TAU).sin_cos();
            let p = Point::new(500.0 + 150.0 * cos, 500.0 + 150.0 * sin);
            if i == 0 { ring.move_to(p) } else { ring.line_to(p) }
        }
        ring.close_path();
        let thin = Style { width: 0.1, ..PLAIN };
        let found = pieces(&ring, &thin, 1500.0, PAGE).unwrap();
        assert!(found.len() > 1, "{} pieces", found.len());
        let ends: Vec<BezPath> = found.iter().map(|p| p.path.clone()).collect();
        for (piece, next) in ends.iter().zip(ends.iter().cycle().skip(1)) {
            let start = next.segments().next().unwrap().start();
            let shared = piece.segments().skip_while(|seg| seg.start() != start).map(|seg| seg.start().distance(seg.end())).sum::<f64>();
            assert!(shared >= 2.0, "neighboring pieces share {shared}");
        }
    }

    #[test]
    fn each_piece_starts_where_the_dashes_of_the_contour_are() {
        let path = ring();
        // The contour starts in a gap.
        let style = Style { dash: Some(Dash { array: vec![4.0, 3.0], offset: 5.0 }), ..PLAIN };
        let found = pieces(&path, &style, 6000.0, PAGE).unwrap();
        assert!(found.len() > 1, "{} pieces", found.len());
        assert_eq!(found[0].path.elements()[0], path.elements()[0], "the dashes start where the contour does");
        for piece in &found {
            let start = piece.path.segments().next().unwrap().start();
            // How far along the contour the piece starts.
            let mut along = 0.0;
            for seg in path.segments() {
                let (a, b) = (seg.start(), seg.end());
                if (a.distance(start) + start.distance(b) - a.distance(b)).abs() < 1e-9 {
                    along += a.distance(start);
                    break;
                }
                along += a.distance(b);
            }
            let Dashes::From(offset) = piece.dashes else { panic!("{:?} at {along}", piece.dashes) };
            let apart = (offset - 5.0 - along).rem_euclid(7.0);
            assert!(apart.min(7.0 - apart) < 1e-6, "{offset} at {along}");
        }
    }

    /// A dash that runs through the start of a closed contour has a join there. One that is longer than
    /// the contour leaves no gap in it.
    #[test]
    fn a_dash_through_the_start_of_a_closed_contour_is_one_piece() {
        let path = ring();
        let whole = Style { dash: Some(Dash { array: vec![1e6, 1.0], offset: 0.0 }), ..PLAIN };
        let found = pieces(&path, &whole, 3000.0, PAGE).unwrap();
        assert!(found.len() > 1 && found.iter().all(|p| p.dashes == Dashes::Solid && p.cap == LineCap::Butt));

        // The contour is 37 times as long as a dash with its gap: the last dash starts 40 before its end,
        // and the first one has 60 left.
        let style = Style { dash: Some(Dash { array: vec![100.0, 30.0], offset: 40.0 }), cap: LineCap::Round, ..PLAIN };
        let found = pieces(&path, &style, 6000.0, PAGE).unwrap();
        let [joined, first, ..] = &found[..] else { panic!("{} pieces", found.len()) };
        let ends = |piece: &Piece| {
            let segs: Vec<PathSeg> = piece.path.segments().collect();
            (segs[0].start(), segs[segs.len() - 1].end())
        };
        assert_eq!((joined.dashes, joined.cap), (Dashes::Solid, LineCap::Round));
        let (start, end) = ends(joined);
        assert!(start.distance(Point::new(35.0, -5.0)) < 1e-6 && end.distance(Point::new(0.0, 60.0)) < 1e-6, "{start:?}, {end:?}");
        // The rest goes from the middle of the gap after it to the middle of the gap before it, away from
        // its ends: a sliver of it there would have caps.
        assert_eq!(first.dashes, Dashes::From(115.0));
        let (from, to) = (ends(first).0, ends(&found[found.len() - 1]).1);
        assert!(from.distance(Point::new(0.0, 75.0)) < 1e-6 && to.distance(Point::new(50.0, -5.0)) < 1e-6, "{from:?}, {to:?}");

        // One gap has nothing between its middle and its middle.
        let one_gap = Style { dash: Some(Dash { array: vec![4780.0, 30.0], offset: 40.0 }), ..PLAIN };
        let found = pieces(&path, &one_gap, 6000.0, PAGE).unwrap();
        assert!(!found.is_empty() && found.iter().all(|p| p.dashes == Dashes::Solid));
    }

    #[test]
    fn dashes_and_sharp_miters_make_an_outline_longer() {
        let path = hatch(10);
        let dashed = Style { dash: Some(Dash { array: vec![1.0, 1.0], offset: 0.0 }), ..PLAIN };
        assert!(pieces(&path, &PLAIN, 3000.0, PAGE).is_none() && pieces(&path, &dashed, 3000.0, PAGE).is_some());
        let mut zigzag = BezPath::new();
        zigzag.move_to((0.0, 0.0));
        for i in 1..20 {
            zigzag.line_to((f64::from(i) * 4.0, f64::from(i % 2) * 100.0));
        }
        let mitered = Style { miter: Some(100.0), ..PLAIN };
        assert!(pieces(&zigzag, &PLAIN, 6000.0, PAGE).is_none() && pieces(&zigzag, &mitered, 6000.0, PAGE).is_some());
    }

    #[test]
    fn only_what_the_page_shows_of_a_stroke_counts() {
        let path = hatch(100);
        let corner = Rect::new(0.0, 0.0, 45.0, 1000.0);
        assert!(pieces(&path, &PLAIN, 3000.0, corner).is_none());
        // The page shows 50 of the lines: the others are in no piece.
        let half = Rect::new(0.0, 0.0, 495.0, 1000.0);
        let found = pieces(&path, &PLAIN, 3000.0, half).unwrap();
        assert_eq!(found.iter().map(|p| p.path.segments().count()).sum::<usize>(), 50);
        // A line far past the page is no longer than the page.
        let mut far = BezPath::new();
        far.move_to((0.0, 500.0));
        far.line_to((1e7, 500.0));
        assert!(pieces(&far, &PLAIN, 20_000.0, PAGE).is_none());
    }

    #[test]
    fn a_closed_point_is_kept() {
        let mut path = hatch(100);
        path.move_to((5.0, 50.0));
        path.close_path();
        let round = Style { cap: LineCap::Round, ..PLAIN };
        let found = pieces(&path, &round, 3000.0, PAGE).unwrap();
        assert_eq!(found.last().unwrap().path.elements().last(), Some(&PathEl::ClosePath));
    }

    #[test]
    fn a_stroke_that_needs_too_many_pieces_or_a_canceled_export_has_none() {
        let count = |n: u32| pieces(&hatch(n), &PLAIN, 250.0, Rect::new(0.0, 0.0, 1e6, 1e6)).map(|found| found.len());
        assert!(count(100).is_some_and(|n| n <= MAX_PARTS) && count(200).is_none());
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        assert_eq!(vectorcraft_doc::cancel::scope(&token, None, || count(100)), None);
    }
}
