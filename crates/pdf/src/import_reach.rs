//! Whether what one glyph paints meets what another does, told from their outlines: the boxes round
//! glyphs that are turned, slanted or kerned overlap where the glyphs do not.

use kurbo::{BezPath, Line, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Point, Rect, Shape};

/// The most pairs of lines compared in one import ([`GlyphInk::meets`]): beyond them the boxes tell.
pub(crate) const MAX_LINE_PAIRS: usize = 1 << 27;

/// What a glyph paints on the page, its stroke included.
#[derive(Clone, Debug)]
pub(crate) struct GlyphInk {
    /// A box round it.
    bounds: Rect,
    /// The outline of what it paints, in straight lines; `None` when its box is to tell.
    outline: Option<BezPath>,
}

impl GlyphInk {
    /// The most lines of an outline, for bounded work on hostile input.
    const MAX_LINES: usize = 1024;

    /// A glyph that paints within `bounds` what `outline` encloses, or anything there without one.
    pub fn new(bounds: Rect, outline: Option<BezPath>) -> Self {
        let boxed = Self { bounds, outline: None };
        let Some(path) = outline.filter(|path| path.elements().len() <= Self::MAX_LINES) else {
            return boxed;
        };
        let ink = path.bounding_box();
        if !ink.is_finite() {
            return boxed;
        }
        let mut lines = BezPath::new();
        kurbo::flatten(&path, ((ink.width() + ink.height()) * 1e-3).max(1e-6), |el| lines.push(el));
        if lines.elements().len() > Self::MAX_LINES {
            return boxed;
        }
        Self { bounds: ink, outline: Some(lines) }
    }

    /// A box round all it paints.
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Does the box round it overlap `reach`?
    pub fn near(&self, reach: Rect) -> bool {
        let both = self.bounds.intersect(reach);
        both.width() > 0.0 && both.height() > 0.0
    }

    /// Do the two paint at one place? Each pair of lines compared is taken off `pairs_left`; without
    /// enough left, they do where their boxes overlap.
    pub fn meets(&self, other: &Self, pairs_left: &mut usize) -> bool {
        if !self.near(other.bounds) {
            return false;
        }
        let (Some(a), Some(b)) = (&self.outline, &other.outline) else { return true };
        let both = self.bounds.intersect(other.bounds);
        let (a_lines, b_lines) = (lines(a, both), lines(b, both));
        let (a_starts, b_starts) = (starts(a, both), starts(b, both));
        let count = |path: &BezPath| path.elements().len();
        // Finding the lines reads both outlines once.
        let read = count(a) + count(b);
        let pairs = read + a_lines.len() * b_lines.len() + a_starts.len() * count(b) + b_starts.len() * count(a);
        let Some(left) = pairs_left.checked_sub(pairs) else { return true };
        *pairs_left = left;
        // A part of one that crosses no line of the other is inside it or clear of it.
        a_lines.iter().any(|a| b_lines.iter().any(|b| touch(*a, *b)))
            || a_starts.iter().any(|p| b.winding(*p) != 0)
            || b_starts.iter().any(|p| a.winding(*p) != 0)
    }
}

/// The lines of `outline` whose box is in or at the edge of `near`.
fn lines(outline: &BezPath, near: Rect) -> Vec<Line> {
    let mut lines = vec![];
    for seg in outline.segments() {
        let b = seg.bounding_box();
        if let PathSeg::Line(line) = seg
            && b.x0 <= near.x1
            && near.x0 <= b.x1
            && b.y0 <= near.y1
            && near.y0 <= b.y1
        {
            lines.push(line);
        }
    }
    lines
}

/// Where the parts of `outline` start, those in or at the edge of `near`.
fn starts(outline: &BezPath, near: Rect) -> Vec<Point> {
    let mut starts = vec![];
    for el in outline.elements() {
        if let PathEl::MoveTo(p) = el
            && (near.x0..=near.x1).contains(&p.x)
            && (near.y0..=near.y1).contains(&p.y)
        {
            starts.push(*p);
        }
    }
    starts
}

/// Do `a` and `b` cross, or touch at an end of one of them?
fn touch(a: Line, b: Line) -> bool {
    let side = |line: Line, p: Point| (line.p1 - line.p0).cross(p - line.p0);
    let cross = side(a, b.p0) * side(a, b.p1) < 0.0 && side(b, a.p0) * side(b, a.p1) < 0.0;
    let on = |line: Line, p: Point| line.nearest(p, 1e-6).distance_sq <= 1e-12;
    cross || on(a, b.start()) || on(a, b.end()) || on(b, a.start()) || on(b, a.end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[(f64, f64)]) -> BezPath {
        let mut path = BezPath::new();
        path.move_to(points[0]);
        for &point in &points[1..] {
            path.line_to(point);
        }
        path.close_path();
        path
    }

    fn square(x: f64, y: f64, size: f64) -> BezPath {
        polygon(&[(x, y), (x + size, y), (x + size, y + size), (x, y + size)])
    }

    fn ink(path: BezPath) -> GlyphInk {
        GlyphInk::new(path.bounding_box(), Some(path))
    }

    /// Glyphs meet where their outlines cross or one has a part inside the other, not where only
    /// their boxes overlap. With no pairs left to compare, or too many lines, the boxes tell.
    #[test]
    fn glyphs_meet_where_they_paint_not_where_their_boxes_overlap() {
        // Two triangles whose slanted sides face each other.
        let left = polygon(&[(0.0, 0.0), (20.0, 0.0), (0.0, 20.0)]);
        let right = polygon(&[(22.0, 0.0), (22.0, 20.0), (2.0, 20.0)]);
        // The two parts of a colon.
        let mut colon = square(5.0, 0.0, 2.0);
        colon.extend(square(5.0, 30.0, 2.0));
        let cases = [
            (left.clone(), right, false),
            (left.clone(), square(8.0, 8.0, 10.0), true),
            (colon.clone(), square(0.0, 20.0, 25.0), true),
            (colon, square(0.0, 10.0, 15.0), false),
            // Inside the other, with its outline starting at each of its corners.
            (polygon(&[(8.0, 8.0), (12.0, 8.0), (12.0, 12.0), (8.0, 12.0)]), square(0.0, 0.0, 20.0), true),
            (polygon(&[(12.0, 8.0), (12.0, 12.0), (8.0, 12.0), (8.0, 8.0)]), square(0.0, 0.0, 20.0), true),
            (polygon(&[(12.0, 12.0), (8.0, 12.0), (8.0, 8.0), (12.0, 8.0)]), square(0.0, 0.0, 20.0), true),
            (polygon(&[(8.0, 12.0), (8.0, 8.0), (12.0, 8.0), (12.0, 12.0)]), square(0.0, 0.0, 20.0), true),
        ];
        for (i, (a, b, meets)) in cases.into_iter().enumerate() {
            let (a, b) = (ink(a), ink(b));
            for (a, b) in [(&a, &b), (&b, &a)] {
                let mut pairs_left = MAX_LINE_PAIRS;
                assert_eq!(a.meets(b, &mut pairs_left), meets, "case {i}");
                pairs_left = 0;
                assert!(a.meets(b, &mut pairs_left), "case {i}: no pairs left");
            }
        }
        let many: Vec<(f64, f64)> = (0..2000).map(|i| (22.0, f64::from(i) * 0.01)).chain([(2.0, 20.0)]).collect();
        let mut pairs_left = MAX_LINE_PAIRS;
        assert!(ink(left).meets(&ink(polygon(&many)), &mut pairs_left));
    }

    /// The pairs of lines compared come off what an import has left.
    #[test]
    fn comparing_glyphs_takes_its_pairs_off_the_budget() {
        let left = ink(polygon(&[(0.0, 0.0), (20.0, 0.0), (0.0, 20.0)]));
        let right = ink(polygon(&[(22.0, 0.0), (22.0, 20.0), (2.0, 20.0)]));
        let mut pairs_left = 100;
        assert!(!left.meets(&right, &mut pairs_left));
        assert!(pairs_left < 100, "{pairs_left} left");
        for _ in 0..100 {
            left.meets(&right, &mut pairs_left);
        }
        assert!(left.meets(&right, &mut pairs_left), "{pairs_left} left");
    }
}
