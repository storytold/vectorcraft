//! Long clipping paths, written in parts.
//!
//! Some PDF renderers rasterize a path within a fixed number of pixels along its outline (2^22),
//! and drop the end of a path that crosses more: the art under such a clipping path then loses
//! whole areas, at high resolutions only. An opaque image in a clipping path that long is drawn
//! once for each part of the path instead, each part within a rectangle of its own. An image in two
//! clipping paths, one inside the other, is drawn once for each part of both.

use std::sync::Arc;

use kurbo::{ParamCurve, PathSeg, Point};

use super::entry::MAX_PDF14_REAL;
use super::exporter::{ctm, rule, to_path};
use super::{Affine, BezPath, BlendMode, Exporter, FillRule, Node, NodeKind, Path, PathEl, Rect, Shape, Surface, krilla};

/// The longest outline of one part, in points across and down the page: 2400 dpi crosses less than
/// 2^22 pixels along it.
const MAX_OUTLINE: f64 = 125_000.0;

/// How far the rectangles of neighboring parts reach over the line between them, in points. From
/// 18 dpi up, every pixel along that line is then whole in one of them, and no paper shows there. A
/// renderer that antialiases paints the edges of the path again in each rectangle, which makes them
/// a fraction of a pixel heavier where rectangles overlap: the reach is no larger than that needs.
const OVERLAP: f64 = 2.0;

/// The most parts a path is written in, which bounds the time and memory they take. A path that needs
/// more is written whole.
const MAX_PARTS: usize = 128;

/// The lengths [`split`] works to, in the space of the path.
#[derive(Clone, Copy)]
struct Limits {
    outline: f64,
    overlap: f64,
}

impl Limits {
    /// The lengths for a path that `to_page` places on the page: no outline within them is longer than
    /// [`MAX_OUTLINE`] there, and no overlap across a vertical or horizontal line of the path's own
    /// space is narrower than [`OVERLAP`]. `None` for a transform that draws nothing.
    fn on_page(to_page: Affine) -> Option<Self> {
        let [a, b, c, d, _, _] = to_page.as_coeffs();
        let longest = (a.abs() + b.abs()).max(c.abs() + d.abs());
        let limits = Self { outline: MAX_OUTLINE / longest, overlap: OVERLAP * a.hypot(b).max(c.hypot(d)) / to_page.determinant().abs() };
        (limits.outline > 0.0 && limits.outline.is_finite() && limits.overlap.is_finite()).then_some(limits)
    }

    /// Whether the outline of `path`, with its contours closed, may be longer than one part.
    fn may_be_passed_by(self, path: &BezPath) -> bool {
        // The line that closes a contour is no longer than the rest of it.
        2.0 * path.segments().map(|g| outline(&g)).sum::<f64>() > self.outline
    }
}

/// Closed contours, each a run of joined segments that ends where it starts.
type Contours = Vec<Vec<PathSeg>>;

/// A part of clipping paths inside one another: inside `area`, each of `paths` covers what that whole
/// path covers.
struct Part {
    area: Rect,
    paths: Vec<BezPath>,
}

/// A line across the page that parts are cut along, and the side of it to cut off.
#[derive(Clone, Copy)]
struct Cut {
    /// Whether the line is at an x coordinate.
    x: bool,
    at: f64,
    /// Whether what is past `at` is cut off, else what is before it.
    past: bool,
}

impl Cut {
    /// Whether `p` is on the line or on the side cut off.
    fn takes(self, p: Point) -> bool {
        let v = if self.x { p.x } else { p.y };
        if self.past { v >= self.at } else { v <= self.at }
    }
}

impl Exporter<'_> {
    /// Draws the art `rest` of a clip group in the clipping path `clip` part by part. `false`, with
    /// nothing drawn, when the path is short enough on `page` to write whole, or can't be divided
    /// ([`parts`]), or the art is not one opaque image, which can be painted over itself where parts
    /// overlap. The image can be in one more clip group ([`inner_clip`]): each part is then in both
    /// clipping paths, so the gaps the inner one leaves stay open.
    pub(super) fn clipped_in_parts(&mut self, s: &mut Surface, clip: &(BezPath, FillRule), rest: &[Arc<Node>], page: Rect) -> bool {
        let Some(limits) = Limits::on_page(Affine::scale(self.page_unit) * ctm(s)) else { return false };
        let inner = inner_clip(rest, self.knockout);
        if inner.is_none() && !limits.may_be_passed_by(&clip.0) {
            return false;
        }
        let art = inner.map_or(rest, |(_, art)| art);
        let Some(image) = self.one_image(art) else { return false };
        let inner = match inner {
            Some((inner, _)) => match vectorcraft_effects::clip_outline(inner) {
                // One a file can't hold draws nothing.
                Some(outline) if to_path(s, &outline.0).is_some() => Some(outline),
                _ => return false,
            },
            None => None,
        };
        let clips: Vec<&(BezPath, FillRule)> = std::iter::once(clip).chain(&inner).collect();
        let outlines: Vec<&BezPath> = clips.iter().map(|c| &c.0).collect();
        if !outlines.iter().any(|path| limits.may_be_passed_by(path)) {
            return false;
        }
        let on_page = page.inflate(1.0, 1.0);
        let shown = outlines.iter().fold(on_page.intersect(image), |shown, path| shown.intersect(path.control_box()));
        // Paths are written as `f32`, which rounds an overlap away this far from the origin.
        let farthest = [shown.x0, shown.x1, shown.y0, shown.y1].iter().fold(0.0_f64, |far, v| far.max(v.abs()));
        if farthest * f64::from(f32::EPSILON) * 4.0 > limits.overlap {
            return false;
        }
        let Some(parts) = parts(&outlines, on_page, shown, limits) else { return false };
        // The lines between parts are at fractions of a point, which PDF 1.3, PDF 1.4 and PDF/A files
        // hold only so far from the origin.
        let limited = !self.sixteen_bit || !self.sweeps;
        let to_sheet = ctm(s);
        let far = |b: Rect| {
            let b = to_sheet.transform_rect_bbox(b);
            // A page counts up from its bottom, and a form down from its top.
            [b.x0, b.x1, b.y0, b.y1, self.page_height - b.y0, self.page_height - b.y1].iter().any(|v| v.abs() > MAX_PDF14_REAL)
        };
        if limited && parts.iter().any(|p| far(p.area) || p.paths.iter().any(|path| far(path.control_box()))) {
            return false;
        }
        // Read last: it can decode the image.
        if !self.is_opaque(art) {
            return false;
        }
        let written = |p: &Part| {
            let paths: Option<Vec<Path>> = p.paths.iter().map(|path| to_path(s, path)).collect();
            Some((to_path(s, &p.area.to_path(0.1))?, paths?))
        };
        let Some(parts) = parts.iter().map(written).collect::<Option<Vec<_>>>() else { return false };
        for (area, paths) in parts {
            s.push_clip_path(&area, &krilla::paint::FillRule::NonZero);
            for (path, clip) in paths.iter().zip(&clips) {
                s.push_clip_path(path, &rule(clip.1));
            }
            self.children(s, art, page);
            for _ in 0..=paths.len() {
                s.pop();
            }
        }
        true
    }

    /// The bounds of `art` when it is one image that paints its pixels as they are.
    fn one_image(&self, art: &[Arc<Node>]) -> Option<Rect> {
        let [n] = art else { return None };
        // A piece of a distorted image may draw an image with a mask in place of its own.
        let plain = matches!(n.kind, NodeKind::Image(_))
            && drawn_as_is(n)
            && n.extras().colorize.is_none()
            && !n.is_distorted_image()
            && self.piece_image.is_none();
        if plain { n.geometric_bounds() } else { None }
    }

    /// Whether every pixel of the image `art` ([`Self::one_image`]) is opaque. Only an image with alpha
    /// is decoded. `false` when it can't be read.
    fn is_opaque(&mut self, art: &[Arc<Node>]) -> bool {
        let [n] = art else { return false };
        let NodeKind::Image(im) = &n.kind else { return false };
        let shown = self.doc.shown_image(n, im);
        let Some(blob) = self.doc.image_blob(&shown) else { return false };
        let kept = self.opaque_images.entry(Arc::as_ptr(&blob.bytes).addr());
        kept.or_insert_with(|| (blob.clone(), crate::images::is_alpha_free(&blob.bytes) || blob.is_opaque())).1
    }
}

/// Whether `n` is drawn, with nothing that changes how what it holds or paints is drawn.
fn drawn_as_is(n: &Node) -> bool {
    n.visible && n.opacity >= 1.0 && n.blend == BlendMode::Normal && n.appearance.effects.is_empty() && n.extras().mask.is_none()
}

/// The clipping object and the art of `art` when it is one clip group that only clips. The image that
/// Flatten Transparency makes of art with gaps in it is in such a group, around the pixels the art
/// paints, inside the clipping path of its regions. A group that is written as a transparency group,
/// isolated or knocking out what it holds (as `knockout` says for the group around it), does more.
/// So does one whose clipping object lies between the objects of its art.
fn inner_clip(art: &[Arc<Node>], knockout: bool) -> Option<(&Node, &[Arc<Node>])> {
    let [n] = art else { return None };
    let NodeKind::Group { children, clip: true } = &n.kind else { return None };
    let (below, from) = children.split_at_checked(n.clipping_path_index()?)?;
    let (clip, above) = from.split_first()?;
    let art = match (below, above) {
        ([], art) | (art, []) => art,
        _ => return None,
    };
    let paint = clip.clip_paint();
    let paints = paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some();
    (drawn_as_is(n) && !n.isolate && !n.knocks_out(knockout) && !paints).then_some((&**clip, art))
}

/// How far `seg` goes across and down, along its control points: at least as far as the curve does.
fn outline(seg: &PathSeg) -> f64 {
    let c = seg.to_cubic();
    [(c.p0, c.p1), (c.p1, c.p2), (c.p2, c.p3)].iter().map(|(a, b)| (b.x - a.x).abs() + (b.y - a.y).abs()).sum()
}

/// The [`outline`] of all of `contours`.
fn total(contours: &Contours) -> f64 {
    contours.iter().flatten().map(outline).sum()
}

/// The contours of `path`, each closed as a clipping path closes it.
fn contours(path: &BezPath) -> Contours {
    let mut out: Contours = vec![];
    let mut contour: Vec<PathSeg> = vec![];
    let mut finish = |contour: &mut Vec<PathSeg>| {
        if let (Some(first), Some(last)) = (contour.first(), contour.last()) {
            let (start, end) = (first.start(), last.end());
            if start != end {
                contour.push(PathSeg::Line(kurbo::Line::new(end, start)));
            }
            out.push(std::mem::take(contour));
        }
    };
    let mut at = Point::ZERO;
    let mut start = Point::ZERO;
    for el in path.elements() {
        let seg = match *el {
            PathEl::MoveTo(p) => {
                finish(&mut contour);
                (at, start) = (p, p);
                continue;
            }
            PathEl::ClosePath => {
                finish(&mut contour);
                at = start;
                continue;
            }
            PathEl::LineTo(p) => PathSeg::Line(kurbo::Line::new(at, p)),
            PathEl::QuadTo(a, p) => PathSeg::Quad(kurbo::QuadBez::new(at, a, p)),
            PathEl::CurveTo(a, b, p) => PathSeg::Cubic(kurbo::CubicBez::new(at, a, b, p)),
        };
        at = seg.end();
        contour.push(seg);
    }
    finish(&mut contour);
    out
}

/// `paths`, which clip inside one another, in parts where the outline of each is within `limits`, whose
/// areas together hold all of them that is in `shown`, which is on `page`. Parts that hold nothing of
/// one of them are left out. `None` when each is short enough on all of `page` to be written whole,
/// and when [`split`] stops.
fn parts(paths: &[&BezPath], page: Rect, shown: Rect, limits: Limits) -> Option<Vec<Part>> {
    let paths: Vec<Contours> = paths.iter().map(|path| contours(path)).collect();
    let paths = around(paths, page, limits);
    if paths.iter().all(|contours| total(contours) <= limits.outline) {
        return None;
    }
    let mut out = vec![];
    split(around(paths, shown, limits), shown, limits, &mut out)?;
    Some(out)
}

/// The contours of each of `paths` without what is more than an overlap outside `area`.
fn around(mut paths: Vec<Contours>, area: Rect, limits: Limits) -> Vec<Contours> {
    let area = area.inflate(limits.overlap, limits.overlap);
    for (x, at, past) in [(true, area.x0, false), (true, area.x1, true), (false, area.y0, false), (false, area.y1, true)] {
        paths = without(&paths, Cut { x, at, past }, limits);
    }
    paths
}

/// The contours of each of `paths` without what `cut` takes ([`trimmed`]).
fn without(paths: &[Contours], cut: Cut, limits: Limits) -> Vec<Contours> {
    paths.iter().map(|contours| contours.iter().filter_map(|c| trimmed(c, cut, limits.overlap)).collect()).collect()
}

/// Adds the contours of each of `paths`, which are within `area`, to `out`: as one part when the
/// outlines of each path and of the rectangle around it are short enough, else as the parts of each
/// half of `area`. `None`, which stops it, when an area only a few overlaps wide holds an outline
/// that is too long, there are more than [`MAX_PARTS`], or the operation is cancelled.
fn split(paths: Vec<Contours>, area: Rect, limits: Limits, out: &mut Vec<Part>) -> Option<()> {
    if paths.iter().any(Vec::is_empty) {
        return Some(());
    }
    if out.len() == MAX_PARTS || vectorcraft_doc::cancel::is_cancelled() {
        return None;
    }
    let around = area.inflate(limits.overlap, limits.overlap);
    // The rectangle of a part is a clipping path too.
    if 2.0 * (around.width() + around.height()) <= limits.outline && paths.iter().all(|contours| total(contours) <= limits.outline) {
        let joined = |contours: Contours| {
            let mut path = BezPath::new();
            for contour in contours {
                path.extend(BezPath::from_path_segments(contour.into_iter()));
                path.close_path();
            }
            path
        };
        out.push(Part { area: around, paths: paths.into_iter().map(joined).collect() });
        return Some(());
    }
    if area.width().max(area.height()) <= 4.0 * limits.overlap {
        return None;
    }
    let x = area.width() >= area.height();
    let c = area.center();
    let (first, second, at) = if x {
        (Rect::new(area.x0, area.y0, c.x, area.y1), Rect::new(c.x, area.y0, area.x1, area.y1), c.x)
    } else {
        (Rect::new(area.x0, area.y0, area.x1, c.y), Rect::new(area.x0, c.y, area.x1, area.y1), c.y)
    };
    let before = without(&paths, Cut { x, at: at + limits.overlap, past: true }, limits);
    let after = without(&paths, Cut { x, at: at - limits.overlap, past: false }, limits);
    drop(paths);
    split(before, first, limits, out)?;
    split(after, second, limits, out)
}

/// `contour` with every run of segments that `cut` takes replaced by a straight line, which stays on
/// the side cut off: what the contour covers on the other side is unchanged. Segments across the
/// line are divided until they are shorter than `step`. A contour that starts on the side cut off ends
/// there too: the runs at both ends of it are one. `None` when `cut` takes all of it.
fn trimmed(contour: &[PathSeg], cut: Cut, step: f64) -> Option<Vec<PathSeg>> {
    let mut out: Vec<PathSeg> = vec![];
    // The run that `contour` starts with.
    let mut first: Option<(Point, Point)> = None;
    // Where the run of segments cut off starts and ends.
    let mut run: Option<(Point, Point)> = None;
    let mut pending: Vec<PathSeg> = vec![];
    for seg in contour {
        pending.push(*seg);
        while let Some(seg) = pending.pop() {
            let c = seg.to_cubic();
            let taken = [c.p0, c.p1, c.p2, c.p3].map(|p| cut.takes(p));
            if taken == [true; 4] {
                run = Some((run.map_or(seg.start(), |(from, _)| from), seg.end()));
                continue;
            }
            if taken != [false; 4] && outline(&seg) > step {
                let (a, b) = seg.subdivide();
                pending.extend([b, a]);
                continue;
            }
            if out.is_empty() {
                first = run.take();
            } else if let Some((from, to)) = run.take() {
                out.push(PathSeg::Line(kurbo::Line::new(from, to)));
            }
            out.push(seg);
        }
    }
    if out.is_empty() {
        return None;
    }
    let ends = match (run, first) {
        (Some((from, _)), Some((_, to))) => Some((from, to)),
        (run, first) => run.or(first),
    };
    if let Some((from, to)) = ends {
        out.push(PathSeg::Line(kurbo::Line::new(from, to)));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The parts of one path.
    fn parts(path: &BezPath, shown: Rect, limits: Limits) -> Option<Vec<Part>> {
        super::parts(&[path], shown, shown, limits)
    }

    /// The part-by-part winding of the first path at `p`: `None` where no part's area holds `p`, or
    /// where two that do disagree.
    fn winding(parts: &[Part], p: Point) -> Option<i32> {
        winding_of(parts, 0, p)
    }

    /// [`winding`] of path `i`.
    fn winding_of(parts: &[Part], i: usize, p: Point) -> Option<i32> {
        let mut seen = parts.iter().filter(|part| part.area.contains(p)).map(|part| part.paths[i].winding(p));
        let first = seen.next()?;
        seen.all(|w| w == first).then_some(first)
    }

    /// `n` × `n` small rings (a circle with a square hole), 10 apart, inside a large ring.
    fn rings(n: u32) -> BezPath {
        let size = f64::from(n) * 10.0;
        let mut path = Rect::new(-20.0, -20.0, size + 20.0, size + 20.0).to_path(0.1);
        path.extend(Rect::new(-10.0, -10.0, size + 10.0, size + 10.0).to_path(0.1).reverse_subpaths());
        for i in 0..n * n {
            let c = Point::new(f64::from(i % n) * 10.0 + 5.0, f64::from(i / n) * 10.0 + 5.0);
            path.extend(kurbo::Circle::new(c, 4.0).to_path(0.01));
            path.extend(Rect::from_center_size(c, (3.0, 3.0)).to_path(0.1).reverse_subpaths());
        }
        path
    }

    #[test]
    fn parts_cover_what_the_whole_path_covers() {
        let path = rings(12);
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let parts = parts(&path, path.control_box(), limits).unwrap();
        assert!(parts.len() > 4, "{} parts", parts.len());
        for part in &parts {
            let length: f64 = part.paths[0].segments().map(|g| outline(&g)).sum();
            assert!(length <= limits.outline, "a part's outline is {length} long");
        }
        for i in 0..200 {
            for j in 0..200 {
                let p = Point::new(f64::from(i) * 0.8 - 19.63, f64::from(j) * 0.8 - 19.57);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    /// Clipping paths inside one another are divided along the same lines, whichever of them is long.
    #[test]
    fn paths_inside_one_another_share_their_parts() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let long = rings(12);
        // The left half of the rings, which leaves nothing of the right half to draw.
        let short = Rect::new(-20.0, -20.0, 60.3, 140.0).to_path(0.1);
        assert!(parts(&short, long.control_box(), limits).is_none());
        for paths in [[&long, &short], [&short, &long]] {
            let parts = super::parts(&paths, long.control_box(), long.control_box(), limits).unwrap();
            assert!(parts.len() > 4, "{} parts", parts.len());
            for path in parts.iter().flat_map(|part| &part.paths) {
                let length: f64 = path.segments().map(|g| outline(&g)).sum();
                assert!(length <= limits.outline, "a part's outline is {length} long");
            }
            for i in 0..100 {
                for j in 0..200 {
                    let p = Point::new(f64::from(i) * 0.79 - 19.63, f64::from(j) * 0.8 - 19.57);
                    assert_eq!([0, 1].map(|k| winding_of(&parts, k, p)), paths.map(|path| Some(path.winding(p))), "at {p:?}");
                }
            }
            assert!(parts.iter().all(|part| part.area.x0 < 61.3), "a part holds nothing of the short path");
        }
    }

    #[test]
    fn a_contour_across_the_page_is_cut_where_parts_meet() {
        // A comb: one contour whose teeth go down the whole height, open where it ends.
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        for i in 0..40 {
            let x = f64::from(i) * 4.0;
            path.line_to((x, 200.0));
            path.line_to((x + 2.0, 200.0));
            path.line_to((x + 2.0, 10.0));
            path.line_to((x + 4.0, 10.0));
        }
        path.line_to((160.0, 0.0));
        let limits = Limits { outline: 2500.0, overlap: 1.0 };
        let parts = parts(&path, path.control_box(), limits).unwrap();
        assert!(parts.len() > 4, "{} parts", parts.len());
        assert!(parts.iter().all(|p| p.paths[0].segments().map(|g| outline(&g)).sum::<f64>() <= limits.outline));
        path.close_path();
        for i in 0..160 {
            for j in 0..50 {
                let p = Point::new(f64::from(i) + 0.37, f64::from(j) * 4.0 + 0.83);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    #[test]
    fn neighboring_parts_overlap() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let path = rings(12);
        let parts = parts(&path, path.control_box(), limits).unwrap();
        // A pixel up to twice the reach across is whole in one part, wherever it is.
        let reach = 0.99 * limits.overlap;
        for i in 0..160 {
            for j in 0..160 {
                let pixel = Rect::from_center_size((f64::from(i) - 19.5, f64::from(j) - 19.5), (2.0 * reach, 2.0 * reach));
                assert!(parts.iter().any(|part| part.area.contains_rect(pixel)), "{pixel:?} is divided");
            }
        }
    }

    #[test]
    fn a_path_that_needs_too_many_parts_or_a_canceled_export_has_none() {
        let count = |n: u32| {
            let path = rings(n);
            parts(&path, path.control_box(), Limits { outline: 1500.0, overlap: 1.0 }).map(|parts| parts.len())
        };
        // Each ring is over 40 long: 100 × 100 of them need over 250 parts.
        assert!(count(12).is_some_and(|parts| parts <= MAX_PARTS) && count(100).is_none());
        let token = vectorcraft_doc::cancel::CancelToken::new();
        token.cancel();
        assert_eq!(vectorcraft_doc::cancel::scope(&token, None, || count(12)), None);
    }

    #[test]
    fn the_limits_follow_the_placement_of_the_path() {
        let [whole, half] = [1.0, 0.5].map(|scale| Limits::on_page(Affine::scale(scale)).unwrap());
        assert_eq!((half.outline, half.overlap), (2.0 * whole.outline, 2.0 * whole.overlap));
        // Stretched, the path is as long as its longer direction, and overlaps enough in the other.
        for stretch in [Affine::scale_non_uniform(4.0, 0.25), Affine::scale_non_uniform(0.25, 4.0)] {
            let stretched = Limits::on_page(stretch).unwrap();
            assert_eq!((stretched.outline, stretched.overlap), (whole.outline / 4.0, whole.overlap * 4.0));
        }
        for nothing in [Affine::scale(0.0), Affine::scale_non_uniform(1.0, 0.0), Affine::scale(f64::NAN), Affine::scale(f64::INFINITY)] {
            assert!(Limits::on_page(nothing).is_none(), "{nothing:?}");
        }
    }

    #[test]
    fn the_line_that_closes_a_contour_counts() {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((30.0, 0.0));
        path.line_to((60.0, 0.0));
        let in_parts = |outline: f64| {
            let limits = Limits { outline, overlap: 1.0 };
            limits.may_be_passed_by(&path) && parts(&path, path.control_box(), limits).is_some()
        };
        assert!(in_parts(100.0) && !in_parts(130.0));
    }

    #[test]
    fn only_what_is_shown_of_a_path_counts() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        // A rectangle far larger than what it shows is written whole.
        let large = Rect::new(-1e6, -1e6, 1e6, 1e6).to_path(0.1);
        assert!(limits.may_be_passed_by(&large));
        assert!(parts(&large, Rect::new(0.0, 0.0, 100.0, 100.0), limits).is_none());
        // Half of the rings: the parts cover that half as the whole path does.
        let path = rings(12);
        let shown = Rect::new(30.0, 30.0, 140.0, 140.0);
        let parts = parts(&path, shown, limits).unwrap();
        for i in 0..100 {
            for j in 0..100 {
                let p = Point::new(f64::from(i) * 1.1 + 30.17, f64::from(j) * 1.1 + 30.23);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    /// Art far wider than its path is long is divided until the rectangles are short too.
    #[test]
    fn the_rectangle_of_a_part_is_as_short_as_its_path() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        // Two squares on each end of a wide area, 1,600 long together.
        let mut path = BezPath::new();
        for x in [0.0, 200.0, 4700.0, 4900.0] {
            path.extend(Rect::new(x, 0.0, x + 100.0, 100.0).to_path(0.1));
        }
        let parts = parts(&path, path.control_box(), limits).unwrap();
        assert!(!parts.is_empty());
        for part in &parts {
            let length = part.area.perimeter(0.1);
            assert!(length <= limits.outline, "a part's rectangle is {length} long");
        }
        for x in [50.0, 250.0, 4750.0, 4950.0] {
            assert_eq!(winding(&parts, Point::new(x, 50.0)), Some(path.winding(Point::new(x, 50.0))), "at {x}");
        }
    }

    /// A path that is long only on the rest of the page is one part, of what is around the art.
    #[test]
    fn a_path_that_is_long_beside_the_art_is_one_short_part() {
        let limits = Limits { outline: 1500.0, overlap: 1.0 };
        let path = rings(12);
        let shown = Rect::new(31.0, 31.0, 59.0, 59.0);
        assert!(parts(&path, shown, limits).is_none(), "the path is short there");
        let parts = super::parts(&[&path], path.control_box(), shown, limits).unwrap();
        assert_eq!(parts.len(), 1);
        let length: f64 = parts[0].paths[0].segments().map(|g| outline(&g)).sum();
        assert!(length <= limits.outline, "the part's outline is {length} long");
        for i in 0..35 {
            for j in 0..35 {
                let p = Point::new(f64::from(i) * 0.8 + 31.17, f64::from(j) * 0.8 + 31.23);
                assert_eq!(winding(&parts, p), Some(path.winding(p)), "at {p:?}");
            }
        }
    }

    #[test]
    fn a_path_too_dense_to_divide_has_no_parts() {
        // A hundred squares on one spot are longer than a part may be, wherever they are cut.
        let mut path = BezPath::new();
        for _ in 0..100 {
            path.extend(Rect::new(0.0, 0.0, 30.0, 30.0).to_path(0.1));
        }
        assert!(parts(&path, path.control_box(), Limits { outline: 50.0, overlap: 1.0 }).is_none());
    }
}
