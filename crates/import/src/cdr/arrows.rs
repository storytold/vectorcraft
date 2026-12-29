//! Outline arrowheads as custom arrowheads of the shape's stroke.

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model as cd;
use kurbo::{Affine, Cap, Join};
use vectorcraft_doc::appearance::StrokeLayer;
use vectorcraft_doc::geom::{FillRule, PathData, SubPath};
use vectorcraft_doc::source::Chunks;
use vectorcraft_doc::{ArrowAlign, Arrowhead, CustomArrowhead};

use super::shapes::{Builder, bez};

/// The most anchors the arrowheads of all strokes may have together for each chunk of the drawing, an
/// arrowhead counted for each stroke end that shows it: a saved document stores it for each. An eighth of
/// the anchors of [`super::room::Room::FULL`], so that at least the rest is left for the paths: 4,194,304,
/// or 524,288 on the web. They also take from [`super::room::Room`].
const MAX_HEAD_ANCHORS: usize = vectorcraft_doc::geom::path::MAX_READ_ANCHORS / 8;
/// The miter limit of the lines of an arrowhead: a new stroke's.
const MITER_LIMIT: f64 = 10.0;
/// The precision, in outline widths, that keeps narrow gaps of an arrowhead.
const HEAD_PRECISION: f64 = 1e-4;

/// Cached arrowheads and the stroke arrowhead budget.
pub(super) struct Made {
    /// By source arrowhead and stroke end. `None` means conversion failed.
    heads: HashMap<(*const cd::Arrowhead, bool), Option<Arc<CustomArrowhead>>>,
    /// How many anchors the arrowheads of further strokes may have.
    anchors_left: usize,
    /// Whether any stroke got an arrowhead.
    shown: bool,
}

impl Made {
    /// An empty cache with the arrowhead budget of a drawing of `chunks`.
    pub(super) fn in_chunks(chunks: Chunks) -> Self {
        Made { heads: HashMap::new(), anchors_left: chunks.count(MAX_HEAD_ANCHORS), shown: false }
    }

    /// Whether any stroke got an arrowhead.
    pub(super) fn any(&self) -> bool {
        self.shown
    }
}

impl Builder {
    /// The stroke of outline `o` of shape `s` on `path`, with the shape's arrowheads. The start
    /// arrowhead goes on the first open subpath with a length, which is moved to the front of
    /// `path` for it, and the end arrowhead on the last. The ends between them get none, with a
    /// warning, and so does a path whose open subpaths all have no length. A path with only
    /// closed subpaths gets no arrowhead and no warning.
    pub(super) fn arrowed_stroke(&mut self, o: &cd::Outline, s: &cd::Shape, path: &mut PathData) -> StrokeLayer {
        let mut l = self.stroke(o, &s.matrix);
        let cd::Arrowheads { start, end } = &s.arrowheads;
        if start.is_none() && end.is_none() {
            return l;
        }
        let mut open = path.subpaths.iter().enumerate().filter(|(_, sp)| !sp.closed && has_length(sp)).map(|(i, _)| i);
        let Some(first) = open.next() else {
            if path.subpaths.iter().any(|sp| !sp.closed) {
                self.note(Warning::Arrowheads);
            }
            return l;
        };
        let mut last = open.next_back();
        if last.is_some() {
            self.note(Warning::Arrowheads);
        }
        l.start_arrow = start.as_ref().and_then(|head| self.arrowhead(head, false));
        l.end_arrow = end.as_ref().and_then(|head| self.arrowhead(head, true));
        if l.start_arrow.is_none() && l.end_arrow.is_none() {
            return l;
        }
        self.arrows.shown = true;
        // The end of the line is the arrowhead's origin, and the line stops short of it.
        l.arrow_align = ArrowAlign::Tip;
        self.thin_heads |= l.width < StrokeLayer::LEAST_ARROW_WEIGHT;
        if l.start_arrow.is_some() && path.subpaths.iter().take(first).any(has_line) {
            let sp = path.subpaths.remove(first);
            path.subpaths.insert(0, sp);
            last = last.or(Some(0));
        }
        let last = last.unwrap_or(first);
        if l.end_arrow.is_some() && path.subpaths.iter().skip(last + 1).any(has_line) {
            l.end_arrow_subpath = Some(path.subpaths.iter().take(last).filter(|sp| has_line(sp)).count());
        }
        l
    }

    /// `head` at the start or the `end` of a line, or `None` with a warning when it is past the
    /// limits of a custom arrowhead or of the import.
    fn arrowhead(&mut self, head: &Arc<cd::Arrowhead>, end: bool) -> Option<Arrowhead> {
        if self.arrows.anchors_left == 0 {
            self.note(Warning::TooDeep);
            return None;
        }
        let key = (Arc::as_ptr(head), end);
        let made = match self.arrows.heads.get(&key) {
            Some(made) => made.clone(),
            None => custom_head(format!("Arrowhead {}", self.arrows.heads.len() + 1), head, end).map(Arc::new),
        };
        let anchors = made.as_ref().map_or(0, |made| made.path.anchor_count());
        let Some(left) = self.arrows.anchors_left.checked_sub(anchors) else {
            self.arrows.anchors_left = 0;
            self.note(Warning::TooDeep);
            return None;
        };
        self.arrows.heads.entry(key).or_insert_with(|| made.clone());
        if !self.take_room(anchors, 0) {
            return None;
        }
        self.arrows.anchors_left = left;
        if made.is_none() {
            self.note(Warning::Arrowheads);
        }
        made.map(Arrowhead::Custom)
    }
}

/// Whether the renderer counts `sp` in [`StrokeLayer::end_arrow_subpath`].
fn has_line(sp: &SubPath) -> bool {
    sp.anchors.len() > usize::from(!sp.closed)
}

/// Whether any anchor or handle differs from the first anchor's point.
fn has_length(sp: &SubPath) -> bool {
    sp.anchors.first().is_some_and(|first| sp.anchors.iter().any(|a| a.p != first.p || a.h_in != first.p || a.h_out != first.p))
}

/// `head` as a custom arrowhead named `name`, at the start or the `end` of a line. Its closed
/// subpaths are filled together with the even-odd rule, and its open ones become the area of lines
/// one unit wide with butt caps and miter joins; the rule, the caps and the joins are VectorCraft's
/// own readings. `None` when it paints nothing, can't be outlined or is past
/// [`CustomArrowhead::fits`].
fn custom_head(name: String, head: &cd::Arrowhead, end: bool) -> Option<CustomArrowhead> {
    let art = PathData::from_bezpath(&bez(&head.path));
    if !CustomArrowhead::fits(&art) {
        return None;
    }
    let (closed, open): (Vec<_>, Vec<_>) = art.subpaths.into_iter().partition(|sp| sp.closed);
    let (filled, open) = (PathData::new(closed), PathData::new(open));
    let lines = craft_pathops::outline_stroke(&open, 1.0, Cap::Butt, Join::Miter, MITER_LIMIT);
    // Lines that could not be outlined come back empty, without an error.
    if lines.is_empty() && open.subpaths.iter().any(has_length) {
        return None;
    }
    let area = craft_pathops::try_unite_all_with(&[(&filled, FillRule::EvenOdd), (&lines, FillRule::NonZero)], HEAD_PRECISION).ok()?;
    // The drawing's x runs past the end of the line and its y to the left of the way the line runs.
    // A custom arrowhead's x runs back along the line and its y to the right of the way the head
    // points, which is against the line's way at its start.
    let across = if end { -1.0 } else { 1.0 };
    let outline = area.transformed(Affine::new([-1.0, 0.0, 0.0, across, 0.0, 0.0]));
    let made = CustomArrowhead::new(name, outline).with_stop(head.stop);
    made.stop.is_some().then_some(made)
}

#[cfg(test)]
pub(in crate::cdr) mod tests {
    use craft_cdr::model::{Geometry, Matrix, Path, Pt, Segment};
    use craft_geom::bez::subpaths;
    use kurbo::{BezPath, Point, Rect, Shape as _};
    use vectorcraft_doc::appearance::AppearanceItem;
    use vectorcraft_doc::arrow::stroke_pieces;

    use super::*;

    fn sub(points: &[(f64, f64)], closed: bool) -> cd::SubPath {
        let mut at = points.iter().map(|&(x, y)| Pt { x, y });
        cd::SubPath { start: at.next().unwrap(), segments: at.map(Segment::Line).collect(), closed }
    }

    fn head(subpaths: Vec<cd::SubPath>, stop: f64) -> Arc<cd::Arrowhead> {
        Arc::new(cd::Arrowhead { path: Path { subpaths }, stop })
    }

    pub(in crate::cdr) fn triangle() -> Arc<cd::Arrowhead> {
        head(vec![sub(&[(0.0, 0.0), (-4.0, 2.0), (-4.0, -2.0)], true)], 2.0)
    }

    fn outline(width: f64) -> cd::Outline {
        let (cap, join) = (cd::Cap::Butt, cd::Join::Miter);
        cd::Outline { width, color: cd::Color::Gray(1.0), cap, join, dashes: vec![], behind_fill: false, scale_with: false }
    }

    /// A shape of `subpaths` with a 1 pt outline and `start` and `end`.
    fn shape(subpaths: Vec<cd::SubPath>, start: Option<Arc<cd::Arrowhead>>, end: Option<Arc<cd::Arrowhead>>) -> cd::Shape {
        let geometry = Geometry::Path(Path { subpaths });
        cd::Shape { arrowheads: cd::Arrowheads { start, end }, ..cd::Shape::new(geometry, Matrix::IDENTITY, None, Some(outline(1.0))) }
    }

    /// The path and the stroke of `s` in the drawing's own space.
    fn stroked(b: &mut Builder, s: &cd::Shape) -> (PathData, StrokeLayer) {
        let Geometry::Path(p) = &s.geometry else { panic!("{:?}", s.geometry) };
        let mut path = PathData::from_bezpath(&bez(p));
        let l = b.arrowed_stroke(s.outline.as_ref().unwrap(), s, &mut path);
        (path, l)
    }

    fn line(y: f64) -> cd::SubPath {
        sub(&[(0.0, y), (100.0, y)], false)
    }

    fn square() -> cd::SubPath {
        sub(&[(0.0, -30.0), (10.0, -30.0), (10.0, -40.0), (0.0, -40.0)], true)
    }

    fn far_head() -> Arc<cd::Arrowhead> {
        head(vec![sub(&[(0.0, 0.0), (-100.0, 2.0), (-100.0, -2.0)], true)], 50.0)
    }

    /// Two closed subpaths that wind the same way are a hollow head, and an open one is a line one
    /// outline width wide.
    #[test]
    fn a_ring_stays_hollow_and_an_open_head_is_drawn_as_a_line() {
        let ring = head(
            vec![
                sub(&[(0.0, 2.0), (-4.0, 2.0), (-4.0, -2.0), (0.0, -2.0)], true),
                sub(&[(-1.0, 1.0), (-3.0, 1.0), (-3.0, -1.0), (-1.0, -1.0)], true),
            ],
            4.0,
        );
        let made = custom_head("Ring".into(), &ring, true).unwrap();
        let area = made.path.to_bezpath();
        assert_eq!((area.winding((2.0, 0.0).into()), area.winding((0.5, 0.0).into()).abs()), (0, 1), "{area:?}");
        assert_eq!(made.stop, Some(4.0));

        let bar = head(vec![sub(&[(-1.0, 3.0), (-1.0, -3.0)], false)], 0.0);
        let made = custom_head("Bar".into(), &bar, true).unwrap();
        let area = made.path.to_bezpath();
        assert!((area.area().abs() - 6.0).abs() < 1e-3, "{area:?}");
        let around = area.bounding_box();
        assert!((around.x0 - 0.5).abs() < 1e-3 && (around.x1 - 1.5).abs() < 1e-3, "{around:?}");
        assert_eq!(made.stop, Some(0.0));
    }

    #[test]
    fn a_narrow_cutout_stays_hollow() {
        let ring = head(
            vec![
                sub(&[(0.0, 2.0), (-4.0, 2.0), (-4.0, -2.0), (0.0, -2.0)], true),
                sub(&[(-1.9975, 1.0), (-2.0025, 1.0), (-2.0025, -1.0), (-1.9975, -1.0)], true),
            ],
            4.0,
        );
        let made = custom_head("Narrow cutout".into(), &ring, true).unwrap();
        let area = made.path.to_bezpath();
        assert_eq!(area.winding((2.0, 0.0).into()), 0, "{area:?}");
        assert_ne!(area.winding((2.01, 0.0).into()), 0, "{area:?}");
    }

    #[test]
    fn zero_length_subpaths_preserve_the_filled_arrowhead() {
        let mut subpaths = triangle().path.subpaths.clone();
        subpaths.push(sub(&[(0.0, 3.0), (0.0, 3.0)], false));
        subpaths.push(sub(&[(-4.0, -3.0), (-4.0, -3.0)], false));
        let made = custom_head("Triangle".into(), &head(subpaths, 2.0), true).unwrap();
        assert_ne!(made.path.to_bezpath().winding((2.0, 0.0).into()), 0);
    }

    /// Arrowheads go on the first and last open subpaths with length.
    #[test]
    fn arrowheads_find_the_open_subpaths_with_length() {
        let one = vec![square(), line(0.0), square()];
        let two = vec![square(), line(0.0), square(), line(50.0), square()];
        let three = vec![line(0.0), line(25.0), line(50.0)];
        let zero_length = vec![sub(&[(20.0, 10.0), (20.0, 10.0)], false), line(0.0), sub(&[(80.0, 10.0), (80.0, 10.0)], false)];
        for (subpaths, last, lost) in [(one, 0.0, false), (two, 50.0, true), (three, 50.0, true), (zero_length, 0.0, false)] {
            for (start, end) in [(true, true), (true, false), (false, true)] {
                let mut b = Builder::new();
                let count = subpaths.len();
                let s = shape(subpaths.clone(), start.then(triangle), end.then(triangle));
                let (path, l) = stroked(&mut b, &s);
                assert_eq!(path.subpaths.len(), count);
                let tips: Vec<(f64, f64)> = stroke_pieces(&path.to_bezpath(), &l).heads.iter().map(|h| (h.tip.x, h.tip.y)).collect();
                let want: Vec<(f64, f64)> = start.then_some((0.0, 0.0)).into_iter().chain(end.then_some((100.0, last))).collect();
                assert_eq!(tips, want, "{count} {start} {end}");
                assert_eq!(b.notes, if lost { vec![Warning::Arrowheads] } else { vec![] }, "{count} {start} {end}");
            }
        }
    }

    #[test]
    fn arrowheads_need_an_open_subpath_with_length() {
        let closed = vec![square()];
        let with_point = vec![square(), sub(&[(20.0, 10.0), (20.0, 10.0)], false)];
        for (subpaths, warnings) in [(closed, vec![]), (with_point, vec![Warning::Arrowheads])] {
            let original = PathData::from_bezpath(&bez(&Path { subpaths: subpaths.clone() }));
            let mut b = Builder::new();
            let (path, l) = stroked(&mut b, &shape(subpaths, Some(triangle()), Some(triangle())));
            assert_eq!(path, original);
            assert_eq!((l.start_arrow, l.end_arrow), (None, None));
            assert_eq!(b.notes, warnings);
        }
    }

    #[test]
    fn only_the_valid_arrowhead_trims_its_end_of_the_open_subpath() {
        for (start, end, tip, bounds) in [
            (triangle(), far_head(), Point::new(0.0, 0.0), Rect::new(2.0, 0.0, 16.0, 0.0)),
            (far_head(), triangle(), Point::new(16.0, 0.0), Rect::new(0.0, 0.0, 14.0, 0.0)),
        ] {
            let mut b = Builder::new();
            let s = shape(vec![square(), sub(&[(0.0, 0.0), (16.0, 0.0)], false)], Some(start), Some(end));
            let (path, l) = stroked(&mut b, &s);
            let rejected = if tip.x == 0.0 { &l.end_arrow } else { &l.start_arrow };
            assert_eq!(rejected, &None);
            let path = path.to_bezpath();
            let pieces = stroke_pieces(&path, &l);
            let [drawn] = pieces.heads.as_slice() else { panic!("{:?}", pieces.heads) };
            assert_eq!(drawn.tip, tip);
            let open: Vec<_> = subpaths(&pieces.line)
                .into_iter()
                .filter(|(_, closed)| !closed)
                .map(|(range, _)| pieces.line.elements()[range].iter().copied().collect::<BezPath>().bounding_box())
                .collect();
            assert_eq!(open, [bounds]);
            assert_eq!(b.notes, [Warning::Arrowheads]);
        }
    }

    /// An arrowhead past the reach of a custom one, and one past the import's limit, are left out
    /// with a warning, and the line keeps its whole length.
    #[test]
    fn arrowheads_past_the_limits_are_left_out_with_a_warning() {
        // The anchors fit, but the line's outline reaches half a unit farther across.
        let wide = head(vec![sub(&[(-1.0, -64.0), (-64.0, -64.0)], false)], 0.0);
        assert!(CustomArrowhead::fits(&PathData::from_bezpath(&bez(&wide.path))));
        for (end, anchors, warning) in
            [(far_head(), MAX_HEAD_ANCHORS, Warning::Arrowheads), (wide, MAX_HEAD_ANCHORS, Warning::Arrowheads), (triangle(), 2, Warning::TooDeep)]
        {
            let mut b = Builder::new();
            b.arrows.anchors_left = anchors;
            let (path, l) = stroked(&mut b, &shape(vec![line(0.0)], None, Some(end)));
            assert_eq!((l.end_arrow.clone(), b.notes.as_slice()), (None, [warning].as_slice()));
            assert_eq!(stroke_pieces(&path.to_bezpath(), &l).line.bounding_box().width(), 100.0);
        }
    }

    #[test]
    fn an_outline_behind_the_fill_keeps_its_arrowhead() {
        let s = cd::Shape {
            fill: Some(cd::Color::Gray(0.5)),
            outline: Some(cd::Outline { behind_fill: true, ..outline(1.0) }),
            ..shape(vec![sub(&[(0.0, 0.0), (20.0, 10.0), (100.0, 0.0)], false)], None, Some(triangle()))
        };
        let mut b = Builder::new();
        let nodes = b.objects(&[cd::Object::Shape(Box::new(s))], Affine::IDENTITY);
        let [node] = nodes.as_slice() else { panic!("{nodes:?}") };
        let [AppearanceItem::Stroke(stroke), AppearanceItem::Fill(_)] = node.appearance.items.as_slice() else {
            panic!("{:?}", node.appearance.items);
        };
        assert_eq!(stroke.start_arrow, None);
        let Some(Arrowhead::Custom(end)) = &stroke.end_arrow else { panic!("{:?}", stroke.end_arrow) };
        assert_eq!(end.name, "Arrowhead 1");
        assert_eq!(end.stop, Some(2.0));
        assert!(b.notes.is_empty(), "{:?}", b.notes);
    }

    /// Exceeding the arrowhead cap stops conversion and leaves the cache unchanged.
    #[test]
    fn no_arrowhead_is_made_after_the_limit() {
        let mut b = Builder::new();
        b.arrows.anchors_left = 4;
        let shapes = [(); 3].map(|()| shape(vec![line(0.0)], None, Some(triangle())));
        for (s, left) in shapes.iter().zip([1, 0, 0]) {
            stroked(&mut b, s);
            assert_eq!((b.arrows.heads.len(), b.arrows.anchors_left), (1, left));
        }
    }

    #[test]
    fn a_smaller_arrowhead_can_use_the_remaining_room() {
        let start = head(vec![sub(&[(0.0, 2.0), (-4.0, 2.0), (-4.0, -2.0), (0.0, -2.0)], true)], 2.0);
        for (end, used) in [(Some(triangle()), 3), (None, 0)] {
            let has_end = end.is_some();
            let s = shape(vec![line(0.0)], Some(Arc::clone(&start)), end);
            let mut b = Builder::new();
            b.room.anchors = 3;
            let (_, stroke) = stroked(&mut b, &s);

            assert!(stroke.start_arrow.is_none());
            assert_eq!(stroke.end_arrow.is_some(), has_end);
            assert_eq!(b.notes, [Warning::TooDeep]);
            assert_eq!(b.arrows.anchors_left, MAX_HEAD_ANCHORS - used);
            assert_eq!(b.room.anchors, 3 - used);
            assert_eq!(b.arrows.any(), has_end);
            let cached = b.arrows.heads[&(Arc::as_ptr(&start), false)].as_ref().unwrap();
            assert_eq!(cached.path.anchor_count(), 4);
        }
    }

    /// Lines that show one arrowhead share it. The start and the end of a line show mirror images,
    /// so each has its own.
    #[test]
    fn lines_share_their_arrowheads() {
        let mut b = Builder::new();
        let head = triangle();
        let s = shape(vec![line(0.0)], Some(Arc::clone(&head)), Some(head));
        let (first, second) = (stroked(&mut b, &s).1, stroked(&mut b, &s).1);
        for (a, b) in [(&first.start_arrow, &second.start_arrow), (&first.end_arrow, &second.end_arrow)] {
            let (Some(Arrowhead::Custom(a)), Some(Arrowhead::Custom(b))) = (a, b) else { panic!("{a:?} {b:?}") };
            assert!(Arc::ptr_eq(a, b));
        }
        assert_eq!(b.arrows.heads.len(), 2);
    }

    /// Arrowheads are drawn at a least weight of 0.25 pt, so on a thinner line they come out larger.
    #[test]
    fn arrowheads_on_a_thin_line_are_noted() {
        for (width, end, thin) in [(0.2, true, true), (0.25, true, false), (0.2, false, false)] {
            let mut b = Builder::new();
            let s = cd::Shape { outline: Some(outline(width)), ..shape(vec![line(0.0)], None, end.then(triangle)) };
            stroked(&mut b, &s);
            assert_eq!(b.thin_heads, thin, "{width} {end}");
        }
    }
}
