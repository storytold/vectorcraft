//! Open paths that a PDF holds without painting them (Document Setup › Don't Fill Open Paths,
//! [`vectorcraft_doc::open_fills`]). PDF has no unpainted path objects, so such a path is written as
//! a clip to it inside a clip to it, with nothing drawn in either: `q path W n q path W n Q Q`.
//! Nothing shows, in any PDF version, and the importer reads the pair back as the path.

use std::borrow::Cow;

use craft_geom::FillRule;
use kurbo::{BezPath, PathEl, Point, Rect};

/// The path the clips are written with for `path`: `path` itself, or with a last subpath of no
/// length beside it where a reader takes a clip to `path` alone for something else. That is a
/// straight horizontal or vertical path, which a clip widens to a visible line, and a path of five
/// elements, which can be a rectangle that clips nothing. A path whose own last subpath has no length
/// gets one too: [`read`] takes away the added one, and the path keeps its own.
pub(crate) fn written(path: &BezPath) -> Cow<'_, BezPath> {
    let b = path.control_box();
    let flat = |low: f64, high: f64| low as f32 == high as f32;
    let ends_in_a_dot = matches!(path.elements(), [_, .., PathEl::MoveTo(a), PathEl::LineTo(b)] if flat(a.x, b.x) && flat(a.y, b.y));
    if !flat(b.x0, b.x1) && !flat(b.y0, b.y1) && path.elements().len() != 5 && !ends_in_a_dot {
        return Cow::Borrowed(path);
    }
    let beside = |v: f64| v - 1.0 - v.abs() * 1e-6;
    let at = Point::new(beside(b.x0), beside(b.y0));
    let mut out = path.clone();
    out.move_to(at);
    out.line_to(at);
    Cow::Owned(out)
}

/// The path that `clip` was written for ([`written`]).
fn read(clip: &BezPath) -> BezPath {
    let els = clip.elements();
    if let [path @ .., PathEl::MoveTo(a), PathEl::LineTo(b)] = els
        && a == b
        && !path.is_empty()
    {
        let path = BezPath::from_vec(path.to_vec());
        let around: Rect = path.control_box();
        if a.x < around.x0 || a.x > around.x1 || a.y < around.y0 || a.y > around.y1 {
            return path;
        }
    }
    clip.clone()
}

/// Is one of the subpaths of `path` open?
fn has_open_subpath(path: &BezPath) -> bool {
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
        // A box and, past it, a subpath of no length of its own.
        let mut with_a_dot = line(&[(10.0, 10.0), (20.0, 10.0), (20.0, 20.0), (10.0, 20.0)]);
        with_a_dot.move_to((30.0, 30.0));
        with_a_dot.line_to((30.0, 30.0));
        for path in [bent, level, joined_ends, with_a_dot] {
            let clip = written(&path);
            let b = clip.control_box();
            assert!(b.width() > 0.0 && b.height() > 0.0 && clip.elements().len() != 5);
            assert_eq!(pair(&clip, &clip, 0), Some(path));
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
