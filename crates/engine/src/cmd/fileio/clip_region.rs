//! The region inside a clipping path, compared with the boxes of the objects that the path clips.

use std::cell::{Cell, OnceCell};
use std::sync::Arc;

use craft_geom::{FillRule, PathEl, Point, Rect};
use vectorcraft_doc::Node;

/// How many lines one search may still compare with boxes. An object that is not compared counts as shown.
pub(super) struct ClipWork(Cell<usize>);

impl Default for ClipWork {
    fn default() -> Self {
        Self(Cell::new(Self::MOST))
    }
}

impl ClipWork {
    /// The most lines compared in one search.
    const MOST: usize = 20_000_000;

    fn take(&self, lines: usize) -> bool {
        let left = self.0.get().checked_sub(lines);
        self.0.set(left.unwrap_or(0));
        left.is_some()
    }
}

/// A clipping path with the region inside it, which is made once, when the first box is compared with it.
pub(super) struct ClipRegion {
    pub(super) path: Arc<Node>,
    /// `None` when the region is not compared, because its outline has too many pieces or no finite size.
    outline: OnceCell<Option<Outline>>,
}

impl ClipRegion {
    pub(super) fn new(path: Arc<Node>) -> Self {
        Self { path, outline: OnceCell::new() }
    }

    /// Whether the region can show something in `b`. It does when they touch, and also when `work` is used up.
    pub(super) fn shows(&self, b: Rect, work: &ClipWork) -> bool {
        let Some(outline) = self.outline.get_or_init(|| Outline::of(&self.path)) else { return true };
        !b.is_finite() || !work.take(outline.lines.len().max(1)) || outline.touches(b)
    }
}

/// The region as the lines around it, each subpath closed.
struct Outline {
    lines: Vec<[Point; 2]>,
    rule: FillRule,
    /// How far the lines can lie from the curves they stand for.
    slack: f64,
}

impl Outline {
    /// The most pieces of an outline that is compared.
    const MOST_PIECES: usize = 50_000;
    /// The most lines of an outline that is compared.
    const MOST_LINES: usize = 1_000_000;

    /// The region that `clip` clips to. It has no lines when `clip` has nothing to clip by, which hides the clipped art.
    fn of(clip: &Node) -> Option<Self> {
        let Some((path, rule)) = vectorcraft_render::effects::clip_outline(clip) else {
            return Some(Self { lines: vec![], rule: FillRule::NonZero, slack: 0.0 });
        };
        let size = craft_geom::path::curve_bounds(&path);
        if path.elements().len() > Self::MOST_PIECES || !size.is_finite() {
            return None;
        }
        let slack = (size.width().max(size.height()) * 1e-4).max(0.05);
        let (mut lines, mut start, mut last) = (vec![], Point::ZERO, Point::ZERO);
        let mut too_many = false;
        let mut line_to = |from: Point, to: Point| {
            too_many = too_many || lines.len() >= Self::MOST_LINES;
            if from != to && !too_many {
                lines.push([from, to]);
            }
        };
        craft_geom::flatten(path, slack, |el| match el {
            PathEl::MoveTo(p) => {
                line_to(last, start);
                (start, last) = (p, p);
            }
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => {
                line_to(last, p);
                last = p;
            }
            PathEl::ClosePath => {
                line_to(last, start);
                last = start;
            }
        });
        line_to(last, start);
        (!too_many).then_some(Self { lines, rule, slack })
    }

    /// Whether the region touches `b`: a line of the outline crosses it, or all of it lies inside.
    fn touches(&self, b: Rect) -> bool {
        let b = b.inflate(self.slack, self.slack);
        let (mut winding, mut crossings) = (0_i64, 0_u64);
        for &[p, q] in &self.lines {
            if crosses(b, p, q) {
                return true;
            }
            // A line to the right from the corner of the box counts the lines around that corner.
            if (p.y <= b.y0) != (q.y <= b.y0) && p.x + (b.y0 - p.y) / (q.y - p.y) * (q.x - p.x) > b.x0 {
                winding += if q.y > p.y { 1 } else { -1 };
                crossings += 1;
            }
        }
        match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => crossings % 2 == 1,
        }
    }
}

/// Whether the line from `p` to `q` has a point in `b`.
fn crosses(b: Rect, p: Point, q: Point) -> bool {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (run, low, high) in [(q.x - p.x, b.x0 - p.x, b.x1 - p.x), (q.y - p.y, b.y0 - p.y, b.y1 - p.y)] {
        if run == 0.0 {
            if low > 0.0 || high < 0.0 {
                return false;
            }
        } else {
            let (one, other) = (low / run, high / run);
            from = from.max(one.min(other));
            to = to.min(one.max(other));
        }
    }
    from <= to
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{BezPath, PathData};
    use vectorcraft_doc::{Appearance, NodeId};

    fn region(svg: &str, even_odd: bool) -> ClipRegion {
        let path = BezPath::from_svg(svg).unwrap();
        let mut n = Node::path(NodeId(1), PathData::from_bezpath(&path), Appearance::default());
        if let vectorcraft_doc::NodeKind::Path { rule, .. } = &mut n.kind {
            *rule = if even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
        }
        ClipRegion::new(Arc::new(n))
    }

    #[test]
    fn a_clip_region_shows_the_boxes_that_touch_its_shape() {
        // A triangle with its right angle at the top left, left open.
        let triangle = region("M0 0 L100 0 L0 100", false);
        let rows = [
            ("in the corner that the triangle fills", [5.0, 5.0, 10.0, 10.0], true),
            ("across its long side", [45.0, 45.0, 60.0, 60.0], true),
            ("around all of it", [-50.0, -50.0, 200.0, 200.0], true),
            ("touching its tip", [100.0, -10.0, 110.0, 0.0], true),
            ("in the empty corner of its bounds", [80.0, 80.0, 95.0, 95.0], false),
            ("a little past its long side", [51.0, 51.0, 60.0, 60.0], false),
            ("left of it", [-30.0, 20.0, -10.0, 30.0], false),
        ];
        let work = ClipWork::default();
        for (case, [x0, y0, x1, y1], shows) in rows {
            assert_eq!(triangle.shows(Rect::new(x0, y0, x1, y1), &work), shows, "{case}");
        }
    }

    #[test]
    fn a_clip_region_has_the_holes_of_its_fill_rule() {
        let squares = "M0 0 L100 0 L100 100 L0 100 Z M20 20 L80 20 L80 80 L20 80 Z";
        let (inside_hole, in_rim) = (Rect::new(40.0, 40.0, 60.0, 60.0), Rect::new(5.0, 5.0, 10.0, 10.0));
        for (even_odd, hole) in [(true, false), (false, true)] {
            let (region, work) = (region(squares, even_odd), ClipWork::default());
            assert_eq!([inside_hole, in_rim].map(|b| region.shows(b, &work)), [hole, true], "even-odd {even_odd}");
        }
    }

    #[test]
    fn a_box_counts_when_the_work_is_used_up() {
        let triangle = region("M0 0 L100 0 L0 100 Z", false);
        let outside = Rect::new(80.0, 80.0, 95.0, 95.0);
        for (left, shows) in [(3, false), (2, true)] {
            assert_eq!(triangle.shows(outside, &ClipWork(Cell::new(left))), shows, "{left} lines left");
        }
    }
}
