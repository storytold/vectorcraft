//! The total length and enclosed area of paths, as Document Info › Objects gives them, and the reading of both for the
//! selected objects ([`Session::selection_path_metrics`]).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use craft_geom::{Affine, FillRule, PathData, Point, SubPath, Vec2};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use super::super::{object, pathops};
use crate::{DocState, Session};

/// The area that paths enclose under their fill rules, and how many paths it leaves out because their area could not be
/// measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct PathArea {
    /// The measured paths' area, in square points.
    pub(super) area: f64,
    /// How many paths could not be measured.
    pub(super) unmeasured: usize,
}

impl PathArea {
    /// Adds the area of `n` when it is a path or a compound path, holes subtracted. Guides and open paths add nothing.
    pub(super) fn add(&mut self, n: &Node) {
        if let Some(outline) = ClosedOutline::of(n) {
            self.count(outline.measure());
        }
    }

    /// Adds one path's area, or counts the path as not measured.
    fn count(&mut self, area: Option<f64>) {
        match area {
            Some(area) => self.area += area,
            None => self.unmeasured += 1,
        }
    }
}

/// The closed subpaths of a path or a compound path, with the fill rule that says what they enclose.
struct ClosedOutline {
    path: PathData,
    rule: FillRule,
}

impl ClosedOutline {
    /// The outline of `n`, or `None` for a guide, any other kind of object and a path without closed subpaths.
    fn of(n: &Node) -> Option<Self> {
        let closed = |subpaths: &[SubPath]| subpaths.iter().filter(|s| s.closed).cloned().collect::<Vec<_>>();
        let (subpaths, rule) = match &n.kind {
            NodeKind::Path { path, guide: false, rule, .. } => (closed(&path.subpaths), *rule),
            NodeKind::Compound { children, rule } => {
                let mut subs = Vec::new();
                for c in children {
                    collect_compound_subpaths(c, &mut subs);
                }
                (closed(&subs), *rule)
            }
            _ => return None,
        };
        (!subpaths.is_empty()).then(|| ClosedOutline { path: PathData { subpaths }, rule })
    }

    /// The enclosed area, or `None` if it cannot be measured. Use the first point of a subpath
    /// with at least two anchors as the origin. Shorter subpaths do not contribute to area.
    fn measure(&self) -> Option<f64> {
        #[cfg(test)]
        AREAS_MEASURED.set(AREAS_MEASURED.get() + 1);
        let first = self.path.subpaths.iter().find(|s| s.anchors.len() >= 2).map_or(Vec2::ZERO, |s| s.anchors[0].p.to_vec2());
        craft_pathops::try_area(&self.path.transformed(Affine::translate(-first)), self.rule).ok().filter(|area| area.is_finite())
    }

    /// Whether this is a translation of `other`, allowing the rounding of each axis's move ([`AxisMove`]).
    fn is_moved(&self, other: &Self) -> bool {
        let (a, b) = (&self.path.subpaths, &other.path.subpaths);
        let anchors = || b.iter().zip(a).flat_map(|(b, a)| b.anchors.iter().zip(a.anchors.iter()));
        let x = AxisMove::of(anchors().map(|(from, to)| (from.p.x, to.p.x)));
        let y = AxisMove::of(anchors().map(|(from, to)| (from.p.y, to.p.y)));
        let Some((x, y)) = x.zip(y) else { return false };
        let moved = |from: Point, to: Point| x.takes(from.x, to.x) && y.takes(from.y, to.y);
        self.rule == other.rule
            && a.len() == b.len()
            && a.iter().zip(b).all(|(a, b)| {
                a.anchors.len() == b.anchors.len()
                    && a.anchors.iter().zip(b.anchors.iter()).all(|(a, b)| moved(b.p, a.p) && moved(b.h_in, a.h_in) && moved(b.h_out, a.h_out))
            })
    }
}

/// How far an outline moved along one axis, as the anchor nearest to 0 there tells it: its coordinates round
/// the least, so an anchor far away does not hide a change of the others.
struct AxisMove {
    by: f64,
    /// The larger distance from 0 of the two coordinates `by` is the difference of.
    scale: f64,
}

impl AxisMove {
    /// The move of the pairs `anchors`, each a coordinate before and after it. `None` without one.
    fn of(anchors: impl Iterator<Item = (f64, f64)>) -> Option<Self> {
        let moves = anchors.map(|(from, to)| AxisMove { by: to - from, scale: from.abs().max(to.abs()) });
        moves.min_by(|a, b| a.scale.total_cmp(&b.scale))
    }

    /// Whether the move takes the coordinate `from` to `to`: exactly when it moves nothing, else within the
    /// rounding of the coordinates.
    fn takes(&self, from: f64, to: f64) -> bool {
        if self.by == 0.0 {
            return from == to;
        }
        (to - from - self.by).abs() <= (8.0 * f64::EPSILON) * self.scale.max(from.abs()).max(to.abs())
    }
}

/// Recursively collects non-guide subpaths from a node and its descendants for compound path area calculation.
fn collect_compound_subpaths(n: &Node, subs: &mut Vec<SubPath>) {
    if n.is_guide() {
        return;
    }
    match &n.kind {
        NodeKind::Path { path, guide: false, .. } => {
            subs.extend(path.subpaths.clone());
        }
        NodeKind::Compound { children, .. } => {
            for c in children {
                collect_compound_subpaths(c, subs);
            }
        }
        _ => {
            if let Some((pd, _)) = pathops::node_path(n) {
                subs.extend(pd.subpaths);
            }
        }
    }
}

/// Everything inside the compound paths of `roots`, whose area counts with the compound path.
pub(super) fn compound_members<'a>(roots: impl IntoIterator<Item = &'a Node>) -> HashSet<*const Node> {
    let mut members = HashSet::new();
    for root in roots {
        root.walk(&mut |n| {
            if let NodeKind::Compound { children, .. } = &n.kind {
                for c in children {
                    c.walk(&mut |descendant| {
                        members.insert(std::ptr::from_ref(descendant));
                    });
                }
            }
        });
    }
    members
}

/// The measured outlines and their areas, by object. Reused areas keep their measured outlines as the reference.
type MeasuredAreas = HashMap<NodeId, (ClosedOutline, Option<f64>)>;

/// The paths of the selected objects together ([`Session::selection_path_metrics`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PathMetrics {
    /// How many paths and compound paths there are, those in groups and in compound paths included and guides left out.
    pub paths: usize,
    /// Their total length, in points.
    pub length: f64,
    /// The area they enclose under their fill rules, in square points.
    pub area: f64,
    /// How many of them `area` leaves out because their area could not be measured.
    pub unmeasured: usize,
}

impl PathMetrics {
    /// The metrics of the paths in `roots` and the objects they hold, and the areas they are made of. A path that `roots`
    /// reach twice, as a selected group and its selected member do, counts once. The area of a shape that `known` holds is
    /// not measured again.
    fn of(roots: &[&Node], mut known: MeasuredAreas) -> (Self, MeasuredAreas) {
        let members = compound_members(roots.iter().copied());
        let mut seen: HashSet<*const Node> = HashSet::new();
        let (mut paths, mut total, mut areas) = (0, PathArea::default(), MeasuredAreas::new());
        for root in roots {
            root.walk(&mut |n| {
                if !seen.insert(std::ptr::from_ref(n)) {
                    return;
                }
                paths += usize::from(matches!(&n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }));
                if members.contains(&std::ptr::from_ref(n)) {
                    return;
                }
                let Some(outline) = ClosedOutline::of(n) else { return };
                // The outline that was measured is kept, so many small moves do not add up to another shape.
                let (outline, area) = match known.remove(&n.id) {
                    Some((measured, area)) if outline.is_moved(&measured) => (measured, area),
                    _ => {
                        let area = outline.measure();
                        (outline, area)
                    }
                };
                total.count(area);
                areas.insert(n.id, (outline, area));
            });
        }
        let length = object::paths_length(roots.iter().copied());
        (PathMetrics { paths, length, area: total.area, unmeasured: total.unmeasured }, areas)
    }
}

/// What [`Session::selection_path_metrics`] last read, with the document version and the selected objects it belongs
/// to. The document is held weakly, so its address is not reused while this is kept, and an edit in place moves it. The
/// revision also changes when a font is loaded, which can change the outlines of type in a compound path.
struct Reading {
    doc: Weak<Document>,
    revision: u64,
    objects: Vec<NodeId>,
    metrics: PathMetrics,
    areas: MeasuredAreas,
}

impl Reading {
    fn is_of(&self, st: &DocState) -> bool {
        self.doc.as_ptr() == Arc::as_ptr(&st.doc) && self.revision == st.revision && self.objects == st.selection.objects
    }
}

// Not carried: one call sets it and reads it, on one thread.
thread_local! {
    static READING: RefCell<Option<Reading>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many times [`Session::selection_path_metrics`] measured the paths on this thread.
    static MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many areas this thread measured.
    static AREAS_MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times [`Session::selection_path_metrics`] has measured the paths on this thread, and how many areas the
/// thread has measured.
#[cfg(test)]
pub(crate) fn path_metrics_measured() -> (u64, u64) {
    (MEASURED.get(), AREAS_MEASURED.get())
}

impl Session {
    /// The number, length and area of the paths in the selected objects, as `document.info` with `selectionOnly` counts
    /// them, without the rest of its report. `None` without a document. Only the last reading is kept, for its document
    /// version and selection.
    pub fn selection_path_metrics(&self) -> Option<PathMetrics> {
        let Some(st) = self.active() else {
            READING.set(None);
            return None;
        };
        if let Some(metrics) = READING.with_borrow(|kept| kept.as_ref().filter(|k| k.is_of(st)).map(|k| k.metrics)) {
            return Some(metrics);
        }
        #[cfg(test)]
        MEASURED.set(MEASURED.get() + 1);
        let objects = st.selection.objects.clone();
        let paths = st.doc.index_paths(objects.iter().copied());
        let roots: Vec<&Node> = objects.iter().filter_map(|id| st.doc.node_at(paths.get(id)?)).collect();
        let known = READING.take().map(|kept| kept.areas).unwrap_or_default();
        let (metrics, areas) = PathMetrics::of(&roots, known);
        READING.set(Some(Reading { doc: Arc::downgrade(&st.doc), revision: st.revision, objects, metrics, areas }));
        Some(metrics)
    }
}
