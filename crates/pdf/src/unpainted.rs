//! Open paths that a PDF holds without painting them (Document Setup › Don't Fill Open Paths,
//! [`vectorcraft_doc::open_fills`]). PDF has no unpainted path objects, so such a path is written as
//! a clip to it inside a clip to it, with nothing drawn in either: `q path W n q path W n Q Q`.
//! Nothing shows, in any PDF version, and the importer reads the pair back as the path.

use std::borrow::Cow;

use craft_geom::FillRule;
use kurbo::{BezPath, PathEl, Point};

/// The path the clips are written with for `path`: `path` itself, or with a last subpath of one
/// curve of no length where a reader takes a clip to `path` alone for something else. That is a
/// straight horizontal or vertical path, or one so close to it that the page's coordinates can make
/// it one, which a clip widens to a visible line, and a path of five elements, which can be a
/// rectangle that clips nothing. A path whose own last subpath is one curve, cubic or quadratic (a PDF
/// holds both as cubic ones), gets the added one too: [`read`] takes that away, and the path keeps its
/// own. The added subpath is told by its form, which a transform keeps. It is about a point from a
/// corner of the control box of `path` toward 0, so that a path a PDF can hold stays one.
pub(crate) fn written(path: &BezPath) -> Cow<'_, BezPath> {
    let b = path.control_box();
    let flat = |low: f64, high: f64| high - low <= 0.01 + low.abs() * 1e-6;
    let ends_in_a_curve = matches!(path.elements(), [_, .., PathEl::MoveTo(_), PathEl::CurveTo(..) | PathEl::QuadTo(..)]);
    if !flat(b.x0, b.x1) && !flat(b.y0, b.y1) && path.elements().len() != 5 && !ends_in_a_curve {
        return Cow::Borrowed(path);
    }
    let beside = |v: f64| v - (1.0 + v.abs() * 1e-6).copysign(v);
    let at = Point::new(beside(b.x0), beside(b.y0));
    let mut out = path.clone();
    out.move_to(at);
    out.curve_to(at, at, at);
    Cow::Owned(out)
}

/// The path that `clip` was written for ([`written`]). A pair of clips from another program that ends
/// in a curve of no length of its own reads the same, and its path comes back without that curve.
fn read(clip: &BezPath) -> BezPath {
    match clip.elements() {
        [path @ .., PathEl::MoveTo(at), PathEl::CurveTo(a, b, c)] if !path.is_empty() && [a, b, c] == [at; 3] => BezPath::from_vec(path.to_vec()),
        _ => clip.clone(),
    }
}

/// Is one of the subpaths of `path` open?
pub(crate) fn has_open_subpath(path: &BezPath) -> bool {
    let els = path.elements();
    (0..els.len())
        .any(|i| !matches!(els.get(i), Some(PathEl::MoveTo(_) | PathEl::ClosePath)) && matches!(els.get(i + 1), None | Some(PathEl::MoveTo(_))))
}

/// The importer's way through a pair of clips.
#[derive(Default)]
pub(crate) struct ClipPair {
    /// The last clip to a path with an open subpath, until something else opens or closes, its fill
    /// rule, and how many objects the art around it held.
    outer: Option<(BezPath, FillRule, usize)>,
    /// The path of an inner clip that ended with nothing in it, its fill rule, and how many objects
    /// the art around it held.
    found: Option<(BezPath, FillRule, usize)>,
}

impl ClipPair {
    /// A clip to `path` by `rule` opens where the art holds `objects` objects. Is it the inner one
    /// of a pair, two clips to one area?
    pub(crate) fn opens(&mut self, path: &BezPath, rule: FillRule, objects: usize) -> bool {
        self.found = None;
        self.outer.take().is_some_and(|(outer, by, held)| held == objects && by == rule && outer == *path)
    }

    /// Is the last clip that can be the outer one of a pair to `path` by `rule`, where the art
    /// holds `objects` objects?
    pub(crate) fn is_outer(&self, path: &BezPath, rule: FillRule, objects: usize) -> bool {
        self.outer.as_ref().is_some_and(|(outer, by, held)| *held == objects && *by == rule && outer == path)
    }

    /// The clip to `path` by `rule` just opened can be the outer one of a pair. `objects`: how many
    /// objects the art now drawn into holds.
    pub(crate) fn opened(&mut self, path: &BezPath, rule: FillRule, objects: usize) {
        self.outer = has_open_subpath(path).then(|| (path.clone(), rule, objects));
    }

    /// The inner clip of a pair, to `path`, ends with nothing drawn in it.
    pub(crate) fn ends_empty(&mut self, path: &BezPath, rule: FillRule, objects: usize) {
        self.found = Some((read(path), rule, objects));
    }

    /// Did the inner clip of a pair just end, with nothing drawn since that is an object of the art?
    pub(crate) fn ended_empty(&self) -> bool {
        self.found.is_some()
    }

    /// A clip ends where the art holds `objects` objects: the unpainted path, when it is the outer
    /// one of a pair.
    pub(crate) fn closes(&mut self, objects: usize) -> Option<(BezPath, FillRule)> {
        self.outer = None;
        self.found.take().filter(|(_, _, held)| *held == objects).map(|(path, rule, _)| (path, rule))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(points: &[(f64, f64)]) -> BezPath {
        let mut p = BezPath::new();
        for (i, at) in points.iter().enumerate() {
            if i == 0 { p.move_to(*at) } else { p.line_to(*at) }
        }
        p
    }

    /// What a reader finds when it opens and closes a clip to `path` inside one to `outer`.
    fn pair(outer: &BezPath, path: &BezPath, drawn: usize) -> Option<BezPath> {
        let mut clips = ClipPair::default();
        assert!(!clips.opens(outer, FillRule::NonZero, 3));
        clips.opened(outer, FillRule::NonZero, 0);
        assert!(!ClipPair { outer: clips.outer.clone(), found: None }.opens(path, FillRule::EvenOdd, drawn), "another fill rule");
        if clips.opens(path, FillRule::NonZero, drawn) {
            clips.ends_empty(path, FillRule::NonZero, drawn);
        }
        clips.closes(drawn).map(|(p, _)| p)
    }

    #[test]
    fn a_path_comes_back_from_the_clips_it_is_written_as() {
        let bent = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        let level = line(&[(0.0, 5.0), (10.0, 5.0)]);
        let joined_ends = line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0), (0.0, 0.0)]);
        // A box and a subpath of no length of its own, past it or in it, as a line or as a curve of
        // either degree.
        let with_a_dot = |at: Point, degree: usize| {
            let mut p = line(&[(10.0, 10.0), (20.0, 10.0), (20.0, 20.0), (10.0, 20.0)]);
            p.move_to(at);
            p.push([PathEl::LineTo(at), PathEl::QuadTo(at, at), PathEl::CurveTo(at, at, at)][degree - 1]);
            p
        };
        let dots = [1, 2, 3].into_iter().flat_map(|degree| [30.0, 15.0].map(|v| with_a_dot(Point::new(v, v), degree)));
        // The path as a PDF holds it, which has cubic curves only.
        let in_a_pdf = |p: &BezPath| -> BezPath {
            let cubic = |el: &PathEl| match *el {
                PathEl::QuadTo(a, b) if a == b => PathEl::CurveTo(b, b, b),
                el => el,
            };
            p.elements().iter().map(cubic).collect()
        };
        // Level but for a rounding, which the page's coordinates lose.
        let nearly = [2, 5].map(|n| line(&[(0.0, 6e-15), (10.0, 0.0), (5.0, 0.0), (15.0, 0.0), (20.0, 0.0)][..n]));
        let skew = [1.0, 1.0, -1.0, -2.0, 50.0, 50.0];
        let turn = [0.6, 0.8, -0.8, 0.6, 7.0, 3.0];
        for path in [bent, level, joined_ends].into_iter().chain(nearly).chain(dots) {
            let clip = written(&path);
            let b = clip.control_box();
            let on_page = |y: f64| (792.0 - y) as f32;
            assert!(b.width() > 0.0 && on_page(b.y0) > on_page(b.y1) && clip.elements().len() != 5, "{path:?} is written flat or as a box");
            // Also from a page that skews, turns or mirrors it.
            for t in [[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], skew, turn, [-1.0, 0.0, 0.0, 1.0, 9.0, 0.0]] {
                let t = kurbo::Affine::new(t);
                let clip = t * in_a_pdf(&clip);
                assert_eq!(pair(&clip, &clip, 0), Some(t * in_a_pdf(&path)), "{path:?} by {t:?}");
            }
        }
    }

    /// The added subpath leaves a path near the largest coordinate the writer takes within it.
    #[test]
    fn a_path_at_the_edge_of_the_canvas_is_written_within_it() {
        // `MAX_COORD` of the exporter.
        let far = 1e9_f64;
        for edge in [-far, far] {
            let inward = |v: f64| edge - v.copysign(edge);
            let level = line(&[(0.0, edge), (1000.0, edge)]);
            let upright = line(&[(edge, 0.0), (edge, 1000.0)]);
            let bent = line(&[(edge, edge), (inward(900.0), edge), (inward(900.0), inward(900.0)), (edge, inward(900.0)), (edge, inward(100.0))]);
            for path in [level, upright, bent] {
                let clip = written(&path);
                let b = clip.control_box();
                assert!(clip.elements().len() > path.elements().len(), "{path:?} gets the added subpath");
                assert!([b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.abs() <= far), "{path:?} is written past the edge: {b:?}");
                assert!(b.width() > 0.0 && b.height() > 0.0);
                assert_eq!(pair(&clip, &clip, 0), Some(path));
            }
        }
    }

    #[test]
    fn other_clips_are_no_unpainted_paths() {
        let (a, b) = (line(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]), line(&[(0.0, 0.0), (9.0, 0.0), (10.0, 10.0)]));
        assert_eq!(pair(&a, &b, 0), None, "two different clips");
        assert_eq!(pair(&a, &a, 1), None, "art between the clips");
        let mut closed = a.clone();
        closed.close_path();
        assert_eq!(pair(&closed, &closed, 0), None, "a closed path");
        assert!(!has_open_subpath(&closed));
        closed.extend(a.elements().iter().copied());
        assert!(has_open_subpath(&closed));
    }
}
