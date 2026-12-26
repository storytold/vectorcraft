//! Whether glyphs of a line of type paint over each other. With text knockout off each glyph
//! composites with those it overlaps, and with it on with those of other text objects (ISO 32000-1,
//! 9.3.8), where one type object draws them all as one.
//! The boxes of neighboring letters often overlap when their ink does not, so glyphs whose boxes do are
//! compared along rows across the area that both boxes cover.

use std::collections::{HashMap, HashSet, VecDeque};

use kurbo::{Affine, BezPath, CubicBez, ParamCurve, PathEl, Point, QuadBez, Rect, Shape};

use super::StrokeProps;
use super::state::{GlyphRun, GlyphText, stroke_outline};

/// The most steps one import takes to tell whether glyphs overlap: the glyphs compared by their boxes,
/// the chords made of outlines, and the rows, chords and crossings looked at. A pair of letters takes some
/// thousand.
pub(super) const MAX_OVERLAP_WORK: usize = 1 << 26;

/// How many rows sample shared ink in the shared area and in each strip where the glyphs' painted parts
/// change order. The samples can miss shared ink shorter than the space between rows.
const ROWS: usize = 512;

/// The fraction of a glyph's larger side used to allow for touching edges and chord approximation.
const LEAST: f64 = 0.001;
/// The largest overlap tolerance, in points.
const LEAST_LIMIT_PT: f64 = 0.02;
/// How far from a curve its chords may be, as a fraction of the overlap tolerance of the two glyphs compared.
const CHORD_ERROR: f64 = 0.25;
/// The fewest chords that stand for a curve. Along a row, a shallow curve can be much farther from its chord
/// than the shortest way between them.
const LEAST_CHORDS: usize = 16;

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

/// Do two of `glyphs` that composite ([`GlyphText::composites_with`]) paint over each other? A stroke over
/// the fill of the same outline does not count when one operator does both. `with_fills`: they are strokes,
/// and the fills of the same outlines are below them. Without them, glyphs with zero opacity do not count;
/// with them they do, as such a stroke still knocks out its own fill. `work`: the steps left
/// ([`MAX_OVERLAP_WORK`]), less those this takes. `None`: the work or memory limits prevent a decision.
pub(super) fn paint_over_each_other(glyphs: &[GlyphRun], with_fills: bool, work: &mut usize) -> Option<bool> {
    if glyphs.len() < 2 {
        return Some(false);
    }
    let fills = glyphs.iter().filter(|_| with_fills).map(Ink::of_fill);
    let glyph_inks = glyphs.iter().filter(|g| with_fills || g.opacity != 0.0).map(Ink::of);
    any_overlap(glyph_inks.chain(fills).filter(|i| i.bounds.is_finite()).collect(), composite, work)
}

/// [`paint_over_each_other`] for the `glyphs` of a line whose strokes at `opacities` come off it, as type
/// over it. An operator that is see-through only through such strokes is opaque here.
pub(super) fn paint_over_without_strokes(glyphs: &[GlyphRun], opacities: &[f32], work: &mut usize) -> Option<bool> {
    let comes_off = |g: &&GlyphRun| g.stroke.is_some() && g.text.stroke_alone && opacities.contains(&g.opacity);
    let operators: HashSet<usize> = glyphs.iter().filter(comes_off).map(|g| g.text.operator).collect();
    let see_through = |text: GlyphText| text.see_through && !(text.stroke_alone && operators.contains(&text.operator));
    if !glyphs.iter().any(|g| see_through(g.text)) {
        return Some(false);
    }
    let mut inks: Vec<Ink<'_>> = glyphs.iter().filter(|g| g.opacity != 0.0).map(Ink::of).filter(|i| i.bounds.is_finite()).collect();
    for ink in &mut inks {
        ink.text.see_through = see_through(ink.text);
    }
    any_overlap(inks, composite, work)
}

/// Does a glyph of a line cover a stroke before it in the file that is drawn over it once the strokes at
/// `opacities` come off the line, whose own opacity is `line`? The `glyphs` knock each other out
/// (ISO 32000-1, 9.3.8): where a later one paints, nothing of an earlier one shows, also not through a
/// see-through one. The strokes that come off are over all the fills instead, and those of two opacities
/// show through each other. Pairs that composite do not count ([`paint_over_each_other`] tells those).
/// `in_group`: the glyphs are elements of a knockout group of the file, as the strokes that come off are,
/// so every pair counts, and of those strokes a later one replaces an earlier one. `work` and `None`: as for
/// [`paint_over_each_other`].
pub(super) fn strokes_cover_later_glyphs(glyphs: &[GlyphRun], line: f32, opacities: &[f32], in_group: bool, work: &mut usize) -> Option<bool> {
    // One at the line's opacity comes off only to go over another stroke, clear of the later fills. It
    // counts as one that stays, so where strokes alone meet an earlier one may count that it hides.
    let comes_off = |ink: &Ink<'_>| ink.opacity != line && opacities.contains(&ink.opacity);
    let covers = |ink: &Ink<'_>| ink.line.is_some() && ink.opacity != 0.0 && comes_off(ink);
    let hidden = |earlier: &Ink<'_>, later: &Ink<'_>| {
        // A later stroke that comes off too is over the earlier one, and replaces it in a group.
        let shows = later.line.is_none() || (later.opacity != earlier.opacity && !(in_group && comes_off(later)));
        covers(earlier) && shows && (in_group || !composite(earlier, later))
    };
    let inks = glyphs.iter().zip(painted_places(glyphs)).map(|(g, at)| Ink { at, ..Ink::of(g) }).filter(|i| i.bounds.is_finite());
    any_overlap(inks.collect(), |a, b| if a.at < b.at { hidden(a, b) } else { hidden(b, a) }, work)
}

/// Does drawing the strokes at `outlined` over the line cover a later glyph that stays on it or show an
/// earlier stroke through one that knocks it out? The knockout check counts only earlier strokes
/// that stay on the type, since outlined strokes still knock each other out. An outlined stroke is
/// see-through when `blended` is true or its own opacity is below 0.999. Pass true for `blended` when
/// a non-normal blend mode is active or a soft mask lets underlying artwork show.
/// The outlines of the whole line follow the order of `glyphs`, with each operator's strokes after all
/// its fills. `work` and `None`: as for [`paint_over_each_other`].
pub(super) fn outlined_strokes_change_overlap(glyphs: &[GlyphRun], outlined: &[usize], blended: bool, work: &mut usize) -> Option<bool> {
    let Some(&first) = outlined.first() else { return Some(false) };
    let stays = |at| outlined.binary_search(&at).is_err();
    let stroke_see_through = |opacity| blended || opacity < 0.999;
    let see_through = outlined.iter().any(|&at| glyphs.get(at).is_some_and(|g| stroke_see_through(g.opacity)));
    if !see_through && !(first..glyphs.len()).any(stays) {
        return Some(false);
    }
    let start = if see_through { 0 } else { first };
    let painted = glyphs.iter().enumerate().skip(start);
    let painted = painted.filter(|&(at, g)| (at >= first && g.opacity != 0.0) || (see_through && g.stroke.is_some()));
    let inks = painted.map(|(at, g)| Ink { at, ..Ink::of(g) }).filter(|i| i.bounds.is_finite());
    let changes = |earlier: &Ink<'_>, later: &Ink<'_>| {
        if earlier.opacity == 0.0 {
            return false;
        }
        (!stays(earlier.at) && stays(later.at) && later.opacity != 0.0)
            || (stays(earlier.at) && stroke_see_through(later.opacity) && !stays(later.at) && earlier.line.is_some() && !composite(earlier, later))
    };
    any_overlap(inks.collect(), |a, b| if a.at < b.at { changes(a, b) } else { changes(b, a) }, work)
}

/// The place of each of `glyphs` in the order the file paints them. The reader draws all the glyphs that
/// an operator fills before those it strokes, and the file fills and strokes them one at a time
/// (ISO 32000-1, 9.3.6): such a stroke is right after the fill of its outline.
fn painted_places(glyphs: &[GlyphRun]) -> Vec<usize> {
    let mut fills: HashMap<usize, VecDeque<(usize, &BezPath)>> = HashMap::new();
    let mut places = Vec::with_capacity(glyphs.len());
    for (i, g) in glyphs.iter().enumerate() {
        let mut place = 2 * i;
        if g.text.fill_stroke {
            let filled = fills.entry(g.text.operator).or_default();
            if g.stroke.is_none() {
                filled.push_back((i, &g.path));
            } else {
                // Glyphs are stroked in the order they were filled. A fill without a stroke is passed over.
                while let Some((fill, path)) = filled.pop_front() {
                    if *path == g.path {
                        place = 2 * fill + 1;
                        break;
                    }
                }
            }
        }
        places.push(place);
    }
    places
}

/// Do the glyphs of `a` and `b` composite where they overlap ([`GlyphText::composites_with`])?
fn composite(a: &Ink<'_>, b: &Ink<'_>) -> bool {
    a.text.composites_with(b.text)
}

/// Do two of `inks` that are one of the `pairs` to compare paint over each other
/// ([`paint_over_each_other`])?
fn any_overlap(mut inks: Vec<Ink<'_>>, pairs: impl Fn(&Ink<'_>, &Ink<'_>) -> bool, work: &mut usize) -> Option<bool> {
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
            if pairs(o, &ink) && o.overlaps(&mut ink, work, &mut edges_left)? {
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
    /// The outline of that line, once its edges are made.
    line_path: Option<BezPath>,
    /// A box round it all, which is no larger than it once its edges are made.
    bounds: Rect,
    /// Its edges, once it is compared to another glyph.
    edges: Option<Vec<Edge>>,
    /// How far those edges may be from its outline, in points.
    error: Option<f64>,
    /// The operator that shows its glyph.
    text: GlyphText,
    opacity: f32,
    /// Its place among the glyphs in the order they are drawn, where that counts
    /// ([`strokes_cover_later_glyphs`]).
    at: usize,
}

impl<'a> Ink<'a> {
    fn of(g: &'a GlyphRun) -> Self {
        Self { line: g.stroke.as_ref().map(|p| (p, g.ctm)), bounds: g.reach(), ..Self::of_fill(g) }
    }

    /// The fill of the outline of `g`, also when `g` is a stroke.
    fn of_fill(g: &'a GlyphRun) -> Self {
        let (path, bounds) = (&g.path, g.path.bounding_box());
        Self { path, line: None, line_path: None, bounds, edges: None, error: None, text: g.text, opacity: g.opacity, at: 0 }
    }

    /// Does this paint where `other` does? `None`: the work or memory limits prevent a decision.
    fn overlaps(&mut self, other: &mut Self, work: &mut usize, edges_left: &mut usize) -> Option<bool> {
        let Some((_, least)) = self.shared_area(other) else { return Some(false) };
        if self.text.operator == other.text.operator && self.line.is_some() != other.line.is_some() && self.path == other.path {
            return Some(false);
        }
        // One for both, so that a curve which is a side of both has the same chords in both. A power of two, so
        // that edges are not made again for each glyph of a slightly different size.
        let error = (CHORD_ERROR * least).log2().floor().exp2();
        self.make_edges(error, work, edges_left)?;
        other.make_edges(error, work, edges_left)?;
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
        let area = self.bounds.intersect(other.bounds);
        let least = self.least().min(other.least());
        (area.width() > least && area.height() > least).then_some((area, least))
    }

    /// Its overlap tolerance, in points.
    fn least(&self) -> f64 {
        (LEAST * self.bounds.width().max(self.bounds.height())).min(LEAST_LIMIT_PT)
    }

    /// Makes its edges, at most `error` from its outline, unless it has those. `None`: the work or memory
    /// limits prevent expansion.
    fn make_edges(&mut self, error: f64, work: &mut usize, edges_left: &mut usize) -> Option<()> {
        if self.error == Some(error) {
            return Some(());
        }
        *edges_left += self.edges.take().map_or(0, |edges| edges.len());
        if let (Some((p, ctm)), None) = (self.line, &self.line_path) {
            spend(work, self.path.elements().len())?;
            let own = ctm.inverse() * self.path;
            let steps = dash_steps(&own, p);
            if steps > MAX_DASH_STEPS {
                return None;
            }
            spend(work, steps)?;
            self.line_path = Some(line_outline(&own, p, ctm));
        }
        let shape = self.line_path.as_ref().unwrap_or(self.path);
        spend(work, shape.elements().len())?;
        let edges = chords(shape, error, work, *edges_left)?;
        *edges_left -= edges.len();
        // The box of the curves, which their chords can be short of: a glyph can be next to a smaller one.
        if !edges.is_empty() {
            self.bounds = shape.bounding_box();
        }
        (self.edges, self.error) = (Some(edges), Some(error));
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

/// How many chords between evenly spaced points of `c` are at most `error` from it, [`LEAST_CHORDS`] or more.
/// A chord over a step `h` of a curve is at most `h² / 8` times the curve's largest second derivative from
/// it. That derivative is at most 6 times the larger of `p0 - 2 p1 + p2` and `p1 - 2 p2 + p3`. `None`: there
/// is no such number.
fn chord_count(c: CubicBez, error: f64) -> Option<usize> {
    let bend = |a: Point, b: Point, c: Point| ((a - b) + (c - b)).hypot();
    let count = (0.75 * bend(c.p0, c.p1, c.p2).max(bend(c.p1, c.p2, c.p3)) / error).sqrt().ceil();
    count.is_finite().then_some((count as usize).max(LEAST_CHORDS))
}

/// The chords of the contours of `path`, each closed as a fill closes it, up to `limit` edges and at most
/// `error` from the path. Those of its curves are taken from `work` before they are made.
fn chords(path: &BezPath, error: f64, work: &mut usize, limit: usize) -> Option<Vec<Edge>> {
    let mut out = vec![];
    let (mut start, mut at) = (Point::ZERO, Point::ZERO);
    let mut curve = |out: &mut Vec<Edge>, c: CubicBez| -> Option<()> {
        let count = chord_count(c, error)?;
        spend(work, count)?;
        let mut before = c.p0;
        for i in 1..=count {
            let next = if i == count { c.p3 } else { c.eval(i as f64 / count as f64) };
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

    use super::{LEAST_CHORDS, MAX_OVERLAP_WORK, chords, paint_over_each_other, paint_over_without_strokes, strokes_cover_later_glyphs};
    use crate::import::StrokeProps;
    use crate::import::state::{GlyphRun, GlyphText};

    /// A glyph of outline `path`, filled or stroked, that is an element of its own.
    fn glyph(path: BezPath, stroke: Option<StrokeProps>) -> GlyphRun {
        let text = GlyphText { apart: true, see_through: true, ..GlyphText::default() };
        GlyphRun { path, paint: Paint::None, opacity: 0.5, stroke, ctm: Affine::IDENTITY, overprint: false, text }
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

    /// Two glyphs of one element that overlap don't count, also beside a glyph that is an element of its own.
    /// That glyph over one of them does.
    #[test]
    fn glyphs_of_one_element_do_not_overlap() {
        for (x, over) in [(30.0, false), (12.0, true)] {
            let mut glyphs = [0.0, 5.0, x].map(|x| glyph(square(x, 0.0, 10.0), None));
            for glyph in &mut glyphs[..2] {
                glyph.text = GlyphText { object: Some(1), apart: false, ..glyph.text };
            }
            assert_eq!(overlaps(&glyphs), over, "{x}");
        }
    }

    /// With text knockout on, glyphs that overlap count when they are of two text objects and one of the two
    /// is see-through.
    #[test]
    fn see_through_glyphs_of_two_text_objects_overlap() {
        for (objects, see_through, x, over) in [
            ([1, 1], [true, true], 5.0, false),
            ([1, 2], [true, true], 5.0, true),
            ([1, 2], [true, false], 5.0, true),
            ([1, 2], [false, true], 5.0, true),
            ([1, 2], [false, false], 5.0, false),
            ([1, 2], [true, true], 12.0, false),
        ] {
            let mut glyphs = [0.0, x].map(|x| glyph(square(x, 0.0, 10.0), None));
            for (glyph, (object, see_through)) in glyphs.iter_mut().zip(objects.into_iter().zip(see_through)) {
                glyph.text = GlyphText { object: Some(object), see_through, ..GlyphText::default() };
            }
            assert_eq!(overlaps(&glyphs), over, "{objects:?} {see_through:?} {x}");
        }
    }

    /// A stroke and a fill of one outline are one element when one operator draws both, and overlap when two do.
    #[test]
    fn a_stroke_and_a_fill_of_two_operators_overlap() {
        let line = StrokeProps { line_width: 2.0, ..StrokeProps::default() };
        for (operator, over) in [(1, false), (2, true)] {
            let mut glyphs = [Some(line.clone()), None].map(|stroke| glyph(square(0.0, 0.0, 10.0), stroke));
            for (glyph, operator) in glyphs.iter_mut().zip([1, operator]) {
                glyph.text.operator = operator;
            }
            assert_eq!(overlaps(&glyphs), over, "{operator}");
        }
    }

    /// Two overlapping glyphs, each with an opaque fill and a see-through stroke of its operator, don't
    /// count once both strokes come off the line. They do when a stroke at another opacity stays on it,
    /// when one is not among the line's glyphs, and when a fill is see-through too.
    #[test]
    fn glyphs_whose_see_through_strokes_come_off_the_line_do_not_overlap() {
        let line = StrokeProps { line_width: 2.0, ..StrokeProps::default() };
        let run = |operator: usize, stroke: Option<StrokeProps>, stroke_alone: bool| {
            let mut glyph = glyph(square(5.0 * operator as f64, 0.0, 10.0), stroke);
            glyph.opacity = if glyph.stroke.is_none() && stroke_alone { 1.0 } else { 0.5 };
            glyph.text = GlyphText { operator, stroke_alone, fill_stroke: true, ..glyph.text };
            glyph
        };
        for (opacities, both_stroked, stroke_alone, over) in
            [([0.5], true, true, false), ([0.25], true, true, true), ([0.5], false, true, true), ([0.5], true, false, true)]
        {
            let mut glyphs = vec![run(0, None, true), run(0, Some(line.clone()), true), run(1, None, stroke_alone)];
            glyphs.extend(both_stroked.then(|| run(1, Some(line.clone()), stroke_alone)));
            assert!(overlaps(&glyphs), "with their strokes");
            let mut work = MAX_OVERLAP_WORK;
            assert_eq!(paint_over_without_strokes(&glyphs, &opacities, &mut work), Some(over), "{opacities:?} {both_stroked} {stroke_alone}");
        }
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
        let made = |limit| {
            let mut work = MAX_OVERLAP_WORK;
            chords(&triangle, 0.01, &mut work, limit).map(|edges| edges.len())
        };
        assert_eq!(made(2), None);
        assert_eq!(made(3), Some(3));
    }

    /// The chords of a large curve are close enough to it to tell ink that is shared next to its edge.
    #[test]
    fn large_curves_overlap_up_to_their_edge() {
        let arch = svg("M0 0Q64 128 128 0Z");
        // At x 67 the arch is 63.86 pt high.
        assert!(overlap(&arch, &Rect::new(67.0, 63.7, 69.0, 70.0).to_path(0.1)), "under its top");
        assert!(!overlap(&arch, &Rect::new(67.0, 63.9, 69.0, 70.0).to_path(0.1)), "over it");
    }

    /// A curve takes as many chords as its size and the distance allowed need, each a step of work.
    #[test]
    fn chords_of_a_curve_follow_the_distance_allowed() {
        // Its middle is a quarter of 256 pt from the straight line between its ends, and a chord of one of n
        // equal steps is 64 / n² pt from it.
        let arch = svg("M0 0Q64 128 128 0Z");
        for (error, count) in [(4.1, LEAST_CHORDS), (0.24, 17), (0.02, 57)] {
            let mut work = count;
            assert_eq!(chords(&arch, error, &mut work, 100).map(|edges| edges.len()), Some(count + 1), "{error}");
            assert_eq!(work, 0, "{error}");
            work = count - 1;
            assert!(chords(&arch, error, &mut work, 100).is_none(), "{error}: a step too few");
        }
        let mut work = MAX_OVERLAP_WORK;
        assert!(chords(&arch, 0.0, &mut work, 100).is_none(), "no number of chords is the curve");
    }

    /// Glyphs of different sizes that share a curved side only touch, also when the chords of one were
    /// made for a glyph as large as it.
    #[test]
    fn glyphs_of_different_sizes_with_one_curved_side_touch() {
        let (large, small) = (svg("M0 0Q0.5 0.5 0 1L20 20V-20Z"), svg("M0 0Q0.5 0.5 0 1H-1V0Z"));
        assert!(!overlap(&large, &small));
        // The large one is in the open side of a corner, and is compared to that first.
        let corner = svg("M-5 -30H30V-29H-4V30H-5Z");
        assert!(!overlaps(&[corner, large, small].map(|path| glyph(path, None))));
    }

    /// A glyph compared to a large one first still reaches the small one that its curve does.
    #[test]
    fn a_curve_overlaps_a_small_glyph_after_a_large_one() {
        // Its curve reaches x 25.6164 at y 50.625. Its chords for the large glyph, 80 of them, have that point
        // halfway along one and reach x 25.6125.
        let bow = svg("M0 0Q50.6 50 1.25 100L-20 50Z");
        let corner = svg("M-25 -5H40V-4H-24V105H-25Z");
        assert!(!overlap(&bow, &corner));
        let small = Rect::new(25.6145, 50.5, 25.9, 50.75).to_path(0.1);
        assert!(overlaps(&[corner, bow, small].map(|path| glyph(path, None))));
    }

    /// Two glyphs of one text object with text knockout on, each filled and stroked 2 points wide, the second
    /// one `x` along. A stroke that comes off the line counts where it is over the later fill, or over a later
    /// stroke at another opacity. In a knockout group the text objects do not matter, and a later stroke that
    /// comes off the line too does not count. Nor do a stroke over an earlier fill, one that stays on the line
    /// and one that paints nothing.
    #[test]
    fn a_stroke_counts_where_it_covers_a_later_glyph() {
        let line = StrokeProps { line_width: 2.0, ..StrokeProps::default() };
        let run = |operator: usize, x: f64, stroke: Option<f32>, object: Option<usize>| {
            let mut glyph = glyph(square(x, 0.0, 10.0), stroke.map(|_| line.clone()));
            glyph.opacity = stroke.unwrap_or(1.0);
            glyph.text = GlyphText { operator, object, apart: false, fill_stroke: true, ..glyph.text };
            glyph
        };
        let (one, off, both) = (Some(1), [0.5].as_slice(), [0.5, 0.25].as_slice());
        for (x, strokes, objects, opacities, in_group, covers) in [
            (10.5, [0.5, 0.5], [one, one], off, false, true),
            (11.5, [0.5, 0.5], [one, one], off, false, false),
            (11.5, [0.5, 0.25], [one, one], both, false, true),
            (11.5, [0.5, 1.0], [one, one], off, false, true),
            (13.0, [0.5, 0.25], [one, one], both, false, false),
            (-10.5, [1.0, 0.5], [one, one], off, false, false),
            (10.5, [0.25, 0.5], [one, one], off, false, false),
            (10.5, [0.0, 0.5], [one, one], [0.0, 0.5].as_slice(), false, false),
            (10.5, [0.5, 0.5], [one, Some(2)], off, false, false),
            (10.5, [0.5, 0.5], [None, None], off, false, false),
            (10.5, [0.5, 0.5], [None, None], off, true, true),
            (11.5, [0.5, 0.25], [None, None], both, true, false),
            (11.5, [0.5, 1.0], [None, None], off, true, true),
        ] {
            let of = |i: usize, x: f64| [run(i, x, None, objects[i]), run(i, x, Some(strokes[i]), objects[i])];
            let glyphs: Vec<GlyphRun> = of(0, 0.0).into_iter().chain(of(1, x)).collect();
            let mut work = MAX_OVERLAP_WORK;
            let told = strokes_cover_later_glyphs(&glyphs, 1.0, opacities, in_group, &mut work);
            assert_eq!(told, Some(covers), "{x} {strokes:?} {objects:?} {opacities:?} {in_group}");
        }
        // One operator does both: the reader draws its fills first, the file each stroke before the next fill.
        for (x, covers) in [(10.5, true), (-10.5, true), (13.0, false)] {
            let glyphs = [run(0, 0.0, None, one), run(0, x, None, one), run(0, 0.0, Some(0.5), one), run(0, x, Some(0.5), one)];
            let mut work = MAX_OVERLAP_WORK;
            assert_eq!(strokes_cover_later_glyphs(&glyphs, 1.0, off, false, &mut work), Some(covers), "{x}");
        }
        let glyphs = [run(0, 0.0, Some(0.5), one), run(1, 10.5, None, one)];
        let mut work = 10;
        assert_eq!(strokes_cover_later_glyphs(&glyphs, 1.0, off, false, &mut work), None);
        assert_eq!(work, 0);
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
