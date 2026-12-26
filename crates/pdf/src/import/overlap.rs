//! Whether glyphs of a line of type paint over each other. With text knockout off each glyph
//! composites with those it overlaps (ISO 32000-1, 9.3.8), where one type object draws them all as one.
//! The boxes of neighboring letters often overlap when their ink does not, so glyphs whose boxes do are
//! compared along rows across the area that both boxes cover.

use kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, QuadBez, Rect, Shape};

use super::StrokeProps;
use super::state::{GlyphRun, stroke_outline};

/// The most steps one import takes to tell whether glyphs overlap: the glyphs compared by their boxes,
/// the chords made of outlines, and the rows, chords and crossings looked at. A pair of letters takes some
/// thousand.
pub(super) const MAX_OVERLAP_WORK: usize = 1 << 26;

/// How many rows sample shared ink in the shared area and in each strip where the glyphs' painted parts
/// change order. The samples can miss shared ink shorter than the space between rows.
const ROWS: usize = 512;

/// How many chords stand for a curve.
const CHORDS: usize = 16;

/// The fraction of a glyph's larger side used to allow for touching edges and chord approximation.
const LEAST: f64 = 0.001;
/// The largest overlap tolerance, in points.
const LEAST_LIMIT_PT: f64 = 0.02;

/// Estimated outline elements per dash pattern entry.
const DASH_ENTRY_STEPS: usize = 8;

/// The largest dash expansion estimate allowed for one stroke.
const MAX_DASH_STEPS: usize = 1 << 20;
/// The most edges the glyphs of one overlap check can hold at once.
const MAX_EDGES: usize = 1 << 21;
/// The most row crossings one shape can hold.
const MAX_CROSSINGS: usize = 1 << 20;

/// A straight edge of a shape, in the direction that it is drawn.
type Edge = (Point, Point);

/// Where a shape paints along a row, left to right.
type Row = Vec<(f64, f64)>;

/// Takes `steps` from `work`. `None`: there are not so many left, and none are from here on.
fn spend(work: &mut usize, steps: usize) -> Option<()> {
    let left = work.checked_sub(steps);
    *work = left.unwrap_or(0);
    left.map(|_| ())
}

/// Do two of `glyphs` paint over each other? The stroke of a glyph over its own fill does not count.
/// `with_fills`: they are strokes, and the fills of the same outlines are below them. Without them, glyphs
/// with zero opacity do not count; with them they do, as such a stroke still knocks out its own fill.
/// `work`: the steps left ([`MAX_OVERLAP_WORK`]), less those this takes. `None`: the work or memory limits
/// prevent a decision.
pub(super) fn paint_over_each_other(glyphs: &[GlyphRun], with_fills: bool, work: &mut usize) -> Option<bool> {
    if glyphs.len() < 2 {
        return Some(false);
    }
    let fills = glyphs.iter().filter(|_| with_fills).map(|g| Ink { path: &g.path, line: None, bounds: g.path.bounding_box(), edges: None });
    let glyph_inks = glyphs.iter().filter(|g| with_fills || g.opacity != 0.0).map(Ink::of);
    let mut inks: Vec<Ink<'_>> = glyph_inks.chain(fills).filter(|i| i.bounds.is_finite()).collect();
    inks.sort_by(|a, b| a.bounds.x0.total_cmp(&b.bounds.x0));
    // Those that reach as far right as the next one starts.
    let mut open: Vec<Ink<'_>> = vec![];
    let mut edges_left = MAX_EDGES;
    for mut ink in inks {
        open.retain(|o| {
            let keep = o.bounds.x1 > ink.bounds.x0;
            if !keep {
                edges_left += o.edges.as_ref().map_or(0, Vec::len);
            }
            keep
        });
        spend(work, open.len())?;
        for o in &mut open {
            if o.overlaps(&mut ink, work, &mut edges_left)? {
                return Some(true);
            }
        }
        open.push(ink);
    }
    Some(false)
}

/// What a glyph paints: its fill, or the line of its stroke.
struct Ink<'a> {
    /// Its outline.
    path: &'a BezPath,
    /// The line of its stroke, and the matrix that it is drawn under.
    line: Option<(&'a StrokeProps, Affine)>,
    /// A box round it all, which is no larger than it once its edges are made.
    bounds: Rect,
    /// Its edges, once it is compared to another glyph.
    edges: Option<Vec<Edge>>,
}

impl<'a> Ink<'a> {
    fn of(g: &'a GlyphRun) -> Self {
        Self { path: &g.path, line: g.stroke.as_ref().map(|p| (p, g.ctm)), bounds: g.reach(), edges: None }
    }

    /// Does this paint where `other` does? `None`: the work or memory limits prevent a decision.
    fn overlaps(&mut self, other: &mut Self, work: &mut usize, edges_left: &mut usize) -> Option<bool> {
        if self.shared_area(other).is_none() {
            return Some(false);
        }
        if self.line.is_some() != other.line.is_some() && self.path == other.path {
            return Some(false);
        }
        self.make_edges(work, edges_left)?;
        other.make_edges(work, edges_left)?;
        let Some((area, least)) = self.shared_area(other) else { return Some(false) };
        let (mine, others) = (self.rows(area, work)?, other.rows(area, work)?);
        if mine.iter().zip(&others).any(|(a, b)| share(a, b, least)) {
            return Some(true);
        }
        self.crosses(other, area, least, &mine, &others, work)
    }

    /// Do the shapes share more than `least` on a resampled row between adjacent rows where their parts
    /// change order? `None`: the work or crossing limits prevent a decision.
    fn crosses(&self, other: &Self, area: Rect, least: f64, mine: &[Row], others: &[Row], work: &mut usize) -> Option<bool> {
        let step = area.height() / ROWS as f64;
        let row_y = |row: usize| area.y0 + (row as f64 + 0.5) * step;
        for (row, (a, b)) in mine.windows(2).zip(others.windows(2)).enumerate() {
            spend(work, 1)?;
            if order_changes(a, b, work)? {
                let strip = Rect::new(area.x0, row_y(row), area.x1, row_y(row + 1));
                let (mine, others) = (self.rows(strip, work)?, other.rows(strip, work)?);
                if mine.iter().zip(&others).any(|(a, b)| share(a, b, least)) {
                    return Some(true);
                }
            }
        }
        Some(false)
    }

    /// The area in the boxes of both this and `other`, and the least width that ink of both has to share
    /// in it. `None`: they share none.
    fn shared_area(&self, other: &Self) -> Option<(Rect, f64)> {
        let (a, b) = (self.bounds, other.bounds);
        let area = a.intersect(b);
        let least = (LEAST * a.width().max(a.height()).min(b.width().max(b.height()))).min(LEAST_LIMIT_PT);
        (area.width() > least && area.height() > least).then_some((area, least))
    }

    /// Makes its edges, unless they are there. `None`: the work or memory limits prevent expansion.
    fn make_edges(&mut self, work: &mut usize, edges_left: &mut usize) -> Option<()> {
        if self.edges.is_some() {
            return Some(());
        }
        spend(work, self.path.elements().len())?;
        let line = if let Some((p, ctm)) = self.line {
            let own = ctm.inverse() * self.path;
            let steps = dash_steps(&own, p);
            if steps > MAX_DASH_STEPS {
                return None;
            }
            spend(work, steps)?;
            Some(line_outline(&own, p, ctm))
        } else {
            None
        };
        let shape = line.as_ref().unwrap_or(self.path);
        spend(work, shape.elements().len().saturating_mul(CHORDS))?;
        let edges = chords(shape, *edges_left)?;
        *edges_left -= edges.len();
        if let Some(&(first, _)) = edges.first() {
            self.bounds = edges.iter().fold(Rect::from_points(first, first), |r, &(_, p)| r.union_pt(p));
        }
        self.edges = Some(edges);
        Some(())
    }

    /// Where it paints along each of [`ROWS`] rows across `area` (nonzero winding).
    /// `None`: the work or crossing limits prevent a decision.
    fn rows(&self, area: Rect, work: &mut usize) -> Option<Vec<Row>> {
        spend(work, ROWS)?;
        let step = area.height() / ROWS as f64;
        let row_y = |row: usize| area.y0 + (row as f64 + 0.5) * step;
        // The first row at or below `y`.
        let first_row = |y: f64| ((y - area.y0) / step - 0.5).ceil().clamp(0.0, ROWS as f64) as usize;
        let mut crossings: Vec<Vec<(f64, i32)>> = vec![vec![]; ROWS];
        let mut crossings_left = MAX_CROSSINGS;
        for &(p, q) in self.edges.iter().flatten() {
            let (from, to, turn) = if p.y < q.y { (p, q, 1) } else { (q, p, -1) };
            let (first, end) = (first_row(from.y), first_row(to.y));
            let count = end.saturating_sub(first);
            spend(&mut crossings_left, count)?;
            spend(work, count + 1)?;
            let slope = (to.x - from.x) / (to.y - from.y);
            for (row, crossed) in crossings.iter_mut().enumerate().take(end).skip(first) {
                crossed.push((from.x + (row_y(row) - from.y) * slope, turn));
            }
        }
        Some(crossings.into_iter().map(painted).collect())
    }
}

/// Estimates dash expansion work from the path length in stroke space.
fn dash_steps(own: &BezPath, p: &StrokeProps) -> usize {
    if p.dash_array.is_empty() || !p.dash_offset.is_finite() || p.dash_array.iter().any(|&d| !d.is_finite() || d <= 0.0) {
        return 0;
    }
    if !own.is_finite() {
        return usize::MAX;
    }
    let period: f64 = p.dash_array.iter().map(|&d| f64::from(d)).sum();
    let periods = own.perimeter(1e-3) / period;
    if !periods.is_finite() {
        return usize::MAX;
    }
    // Each subpath can start a partial period at its dash phase.
    let starts = own.elements().iter().filter(|e| matches!(e, PathEl::MoveTo(_))).count();
    (periods.ceil() as usize).saturating_add(starts).saturating_mul(p.dash_array.len()).saturating_mul(DASH_ENTRY_STEPS)
}

/// The area that stroke `p` paints along `own` in stroke space, mapped through `ctm`. Dashes that
/// cannot be outlined, including dots, count as a line without gaps.
fn line_outline(own: &BezPath, p: &StrokeProps, ctm: Affine) -> BezPath {
    let solid = || stroke_outline(own, ctm, &StrokeProps { dash_array: Default::default(), ..p.clone() }, false);
    stroke_outline(own, ctm, p, false).or_else(solid).unwrap_or_default()
}

/// The parts of a row inside a shape that crosses it at `crossed`: where, and in which direction.
fn painted(mut crossed: Vec<(f64, i32)>) -> Row {
    crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Row = vec![];
    let (mut winding, mut start) = (0, 0.0);
    for (x, turn) in crossed {
        if winding == 0 {
            start = x;
        }
        winding += turn;
        if winding == 0 {
            out.push((start, x));
        }
    }
    out
}

/// Adds a nonempty edge if it fits within the limit.
fn add_edge(out: &mut Vec<Edge>, limit: usize, from: Point, to: Point) -> Option<()> {
    if from != to {
        if out.len() == limit {
            return None;
        }
        out.push((from, to));
    }
    Some(())
}

/// The chords of the contours of `path`, each closed as a fill closes it, up to `limit` edges.
fn chords(path: &BezPath, limit: usize) -> Option<Vec<Edge>> {
    let mut out = vec![];
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let curve = |out: &mut Vec<Edge>, c: CubicBez| -> Option<()> {
        let mut before = c.p0;
        for i in 1..=CHORDS {
            let next = if i == CHORDS { c.p3 } else { c.eval(i as f64 / CHORDS as f64) };
            add_edge(out, limit, before, next)?;
            before = next;
        }
        Some(())
    };
    for e in path.elements() {
        match *e {
            PathEl::MoveTo(p) => {
                add_edge(&mut out, limit, at, start)?;
                (start, at) = (p, p);
            }
            PathEl::LineTo(p) => {
                add_edge(&mut out, limit, at, p)?;
                at = p;
            }
            PathEl::QuadTo(a, p) => {
                curve(&mut out, QuadBez::new(at, a, p).raise())?;
                at = p;
            }
            PathEl::CurveTo(a, b, p) => {
                curve(&mut out, CubicBez::new(at, a, b, p))?;
                at = p;
            }
            PathEl::ClosePath => {
                add_edge(&mut out, limit, at, start)?;
                at = start;
            }
        }
    }
    add_edge(&mut out, limit, at, start)?;
    Some(out)
}

/// Do a part of `a` and one of `b` share more than `least`?
fn share(a: &[(f64, f64)], b: &[(f64, f64)], least: f64) -> bool {
    let (mut a, mut b) = (a.iter().peekable(), b.iter().peekable());
    while let (Some(p), Some(q)) = (a.peek(), b.peek()) {
        if p.1.min(q.1) - p.0.max(q.0) > least {
            return true;
        }
        if p.1 < q.1 {
            a.next();
        } else {
            b.next();
        }
    }
    false
}

/// Do the parts of the two shapes change their left-to-right order across this pair of rows of matching counts?
fn order_changes(a: &[Row], b: &[Row], work: &mut usize) -> Option<bool> {
    if a[0].len() != a[1].len() || b[0].len() != b[1].len() {
        return Some(false);
    }
    let (mut i, mut j) = (0, 0);
    while i < a[0].len() && j < b[0].len() {
        spend(work, 1)?;
        let a_first = a[0][i].0 <= b[0][j].0;
        if a_first != (a[1][i].0 <= b[1][j].0) {
            return Some(true);
        }
        if a_first {
            i += 1;
        } else {
            j += 1;
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use kurbo::{Affine, BezPath, Cap, Circle, Join, Rect, Shape};
    use smallvec::smallvec;
    use vectorcraft_color::Paint;

    use super::{MAX_OVERLAP_WORK, chords, paint_over_each_other};
    use crate::import::StrokeProps;
    use crate::import::state::{GlyphRun, GlyphText};

    /// A glyph of outline `path`, filled or stroked.
    fn glyph(path: BezPath, stroke: Option<StrokeProps>) -> GlyphRun {
        GlyphRun { path, paint: Paint::None, opacity: 0.5, stroke, ctm: Affine::IDENTITY, overprint: false, text: GlyphText::default() }
    }

    fn square(x: f64, y: f64, side: f64) -> BezPath {
        Rect::new(x, y, x + side, y + side).to_path(0.1)
    }

    fn svg(path: &str) -> BezPath {
        BezPath::from_svg(path).expect("a path")
    }

    /// Do two of `glyphs` overlap, told with all the steps an import has?
    fn overlaps(glyphs: &[GlyphRun]) -> bool {
        let mut work = MAX_OVERLAP_WORK;
        paint_over_each_other(glyphs, false, &mut work).expect("steps to tell")
    }

    /// Do filled glyphs of the outlines `a` and `b` overlap?
    fn overlap(a: &BezPath, b: &BezPath) -> bool {
        overlaps(&[glyph(a.clone(), None), glyph(b.clone(), None)])
    }

    /// Glyphs whose boxes overlap paint over each other only where their ink does: not in the open side of
    /// an L, nor in the counter of an O, nor where they touch.
    #[test]
    fn glyphs_overlap_where_their_ink_does() {
        let l = svg("M0 0H20V4H4V20H0Z");
        assert!(!overlap(&l, &square(8.0, 8.0, 10.0)), "in its open side");
        assert!(overlap(&l, &square(2.0, 8.0, 10.0)), "over its stem");
        let mut o = Circle::new((10.0, 10.0), 10.0).to_path(0.01);
        o.extend(Circle::new((10.0, 10.0), 8.0).to_path(0.01).reverse_subpaths().iter());
        assert!(!overlap(&o, &square(7.0, 7.0, 6.0)), "in its counter");
        assert!(overlap(&o, &square(7.0, 7.0, 12.0)), "over its right side");
        assert!(!overlap(&square(0.0, 0.0, 10.0), &square(10.0, 0.0, 10.0)), "they touch");
        assert!(overlap(&square(0.0, 0.0, 10.0), &square(9.9, 0.0, 10.0)), "a narrow strip of both");
        let tall = |x: f64| Rect::new(x, 0.0, x + 10.0, 500.0).to_path(0.1);
        assert!(overlap(&tall(0.0), &tall(9.75)), "a quarter-point strip of both tall glyphs");
        assert!(!overlap(&tall(0.0), &tall(10.0)), "they touch");
        assert!(overlap(&square(0.0, 0.0, 10.0), &square(0.0, 0.0, 10.0)), "one glyph drawn twice");
    }

    #[test]
    fn zero_opacity_glyphs_do_not_overlap_or_spend_work() {
        let mut pair = [glyph(square(0.0, 0.0, 10.0), None), glyph(square(5.0, 0.0, 10.0), None)];
        for glyph in &mut pair {
            glyph.opacity = 0.0;
        }
        let mut work = MAX_OVERLAP_WORK;
        assert_eq!(paint_over_each_other(&pair, false, &mut work), Some(false));
        assert_eq!(work, MAX_OVERLAP_WORK);

        for glyph in &mut pair {
            glyph.opacity = 0.5;
        }
        assert_eq!(paint_over_each_other(&pair, false, &mut work), Some(true));
    }

    /// A stroke overlaps where its line paints: half its width past the outline, further at a sharp
    /// corner, and not between its dashes. A glyph's stroke over its own fill is no overlap.
    #[test]
    fn strokes_overlap_where_their_lines_paint() {
        let line = |line_width: f32| Some(StrokeProps { line_width, line_join: Join::Miter, miter_limit: 10.0, ..StrokeProps::default() });
        let pair = |a, b| overlaps(&[glyph(square(0.0, 0.0, 10.0), a), glyph(square(12.0, 0.0, 10.0), b)]);
        assert!(!pair(None, None));
        assert!(!pair(line(1.0), line(1.0)));
        assert!(pair(line(4.0), line(4.0)));
        assert!(pair(line(6.0), None), "a stroke over the fill of the next glyph");
        assert!(!overlaps(&[glyph(square(0.0, 0.0, 10.0), None), glyph(square(0.0, 0.0, 10.0), line(4.0))]));
        assert!(!overlaps(&[glyph(square(0.0, 0.0, 20.0), line(2.0)), glyph(square(5.0, 5.0, 10.0), None)]), "nothing in the middle of it");
        // The corner at (20, 5) is about 28 degrees: its miter reaches 8 pt to the right of it.
        let wedge = |stroke| [glyph(svg("M0 0L20 5L0 10Z"), stroke), glyph(square(23.0, 0.0, 10.0), None)];
        assert!(overlaps(&wedge(line(4.0))), "the tip of the miter");
        assert!(!overlaps(&wedge(line(4.0).map(|p| StrokeProps { line_join: Join::Bevel, ..p }))));
        // A dash as far as x 10, then a gap past the end of the line.
        let bar = |dashes: &[f32]| line(2.0).map(|p| StrokeProps { dash_array: dashes.iter().copied().collect(), ..p });
        let over_gap = |stroke| overlaps(&[glyph(svg("M0 0H30"), stroke), glyph(square(14.0, -5.0, 10.0), None)]);
        assert!(over_gap(bar(&[])));
        assert!(!over_gap(bar(&[10.0, 90.0])));
        assert!(over_gap(bar(&[0.0, 5.0])), "dots count as a line");
        // Two squares 1 pt apart: the dash on the right side of the first is over the second, whose own is at
        // its far corner.
        let dash = |path| glyph(svg(path), bar(&[4.0, 100.0]).map(|p| StrokeProps { line_width: 6.0, ..p }));
        let mut work = MAX_OVERLAP_WORK;
        let strokes = [dash("M10 0V10H0V0Z"), dash("M21 10H11V0H21Z")];
        assert_eq!(paint_over_each_other(&strokes, false, &mut work), Some(false));
        assert_eq!(paint_over_each_other(&strokes, true, &mut work), Some(true));
    }

    /// Thin strokes that cross are told, however small a part of their boxes the crossing is.
    #[test]
    fn thin_glyphs_that_cross_overlap() {
        assert!(overlap(&svg("M0 0L0.5 0L100 100L99.5 100Z"), &svg("M99.5 0L100 0L0.5 100L0 100Z")));
        let a = svg("M0 0H0.1414L100 100H99.8586Z");
        let b = svg("M99.8586 0H100L0.1414 100H0Z");
        assert!(overlap(&a, &b), "0.1 pt bands cross between the middle rows");
    }

    #[test]
    fn disconnected_glyph_parts_change_order_without_overlap() {
        // The left part ends and the right part starts between the middle rows at y = 255.5 and 256.5.
        let parts = svg("M0 0H2V255.75H0Z M8 256.25H10V512H8Z");
        let bar = svg("M4 0H6V512H4Z");
        assert!(!overlap(&parts, &bar));
    }

    #[test]
    fn chords_limit_counts_the_closing_edge() {
        let triangle = svg("M0 0H2V2");
        assert!(chords(&triangle, 2).is_none());
        assert_eq!(chords(&triangle, 3).map(|edges| edges.len()), Some(3));
    }

    /// The dashes of a line count before it is outlined: strokes with more than there are steps left can't
    /// be told apart.
    #[test]
    fn finely_dashed_glyphs_use_overlap_work() {
        let stroke = StrokeProps { line_width: 1.0, line_cap: Cap::Butt, dash_array: smallvec![0.0625, 0.0625], ..StrokeProps::default() };
        let pair = [glyph(svg("M0 0H30"), Some(stroke.clone())), glyph(svg("M0 0.5H30"), Some(stroke))];
        let mut work = 1000;
        assert_eq!(paint_over_each_other(&pair, false, &mut work), None);
        assert_eq!(work, 0);
        work = MAX_OVERLAP_WORK;
        assert_eq!(paint_over_each_other(&pair, false, &mut work), Some(true));
        // 240 dash periods of two entries, 8 steps for each, on both lines.
        assert!(MAX_OVERLAP_WORK - work > 2 * 240 * 2 * 8, "{work}");
    }

    /// Glyphs side by side are told by their boxes, also with no steps left. Others can't be told apart
    /// when they take more steps than are left.
    #[test]
    fn the_work_to_tell_overlaps_is_limited() {
        let row: Vec<GlyphRun> = (0..1000).map(|i| glyph(square(f64::from(i) * 12.0, 0.0, 10.0), None)).collect();
        let mut work = 0;
        assert_eq!(paint_over_each_other(&row, false, &mut work), Some(false));
        // Each L is in the open side of the one before it, so every box overlaps every other and no ink does.
        let l = svg("M0 0H400V1H1V400H0Z");
        let nested: Vec<GlyphRun> = (0..100).map(|i| glyph(Affine::translate((f64::from(i) * 2.0, f64::from(i) * 2.0)) * &l, None)).collect();
        assert!(!overlaps(&nested));
        work = 10_000;
        assert_eq!(paint_over_each_other(&nested, false, &mut work), None);
        assert_eq!(work, 0);
    }
}
