//! What `shapeBuilder.merge` works out before it changes the document: the new shapes, the outlines
//! that stay of clipped strokes, and where the merged shape goes. The Shape Builder tool does it on
//! another thread for a large selection ([`PreparedMerge`]).

use std::collections::HashSet;

use craft_geom::ParamCurve as _;

use super::clipped::{first_showing, is_clip_input, retain_shown_contours, shown_paths};
use super::lookup::{node_outline, outline_snap, path_contains};
use super::map::{BuilderMap, MergeGeometry, MergeInput, Touched, merge_geometry, merge_inputs};
use super::source::ArtSource;
use super::*;

/// How a Shape Builder merge or delete goes, besides what it touches.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeHow {
    /// The gap distance the merged faces close (0: off).
    pub gap: f64,
    /// Consider Open Filled Paths as Closed.
    pub open_filled_as_closed: bool,
    /// It deletes what it touches.
    pub erase: bool,
    /// Pick Color From Color Swatches: the style comes from the front-most object over the first
    /// touched region that one covers.
    pub swatches: bool,
    /// The merged shape gets a paint, so it needs no fill of a clip group.
    pub painted: bool,
    /// Where the drag started and ended: its first and last point, or the marquee's corners.
    pub ends: [Option<Point>; 2],
    /// Include Live Blends as their evaluated steps (`liveBlendsAsSteps`).
    pub live_blends: bool,
}

/// What a merge or a delete computes from the art and the map.
pub struct MergeParts {
    pub inputs: Vec<MergeInput>,
    pub geometry: MergeGeometry,
    /// For each input that is a closed, stroked path a clipping mask cuts, what stays of its own
    /// outline ([`clipped_stroke_rest`]).
    pub stroke_rests: Vec<Option<PathData>>,
    /// The input whose look the merged shape takes; None when there is no merged shape.
    pub style: Option<usize>,
    /// The input the merged shape goes beside: the style's, or the front-most contributor whose masks
    /// show all of the merged shape. None when no place shows all of it.
    pub place: Option<usize>,
    /// The filled path of the style's clip group that gives the look, with the opacity of the groups
    /// around it in the clip group ([`clip_look`]).
    pub clip_look: Option<(NodeId, f32)>,
}

/// A merge computed on another thread for a Shape Builder click or drag
/// ([`Tool::shape_builder_merge`]): the map, what the gesture touched, how it merges and the art it
/// was computed from, and the result. `shapeBuilder.merge` takes the result when it would compute the
/// same.
pub struct PreparedMerge {
    pub map: Arc<BuilderMap>,
    pub touched: Touched,
    pub how: MergeHow,
    pub parts: MergeParts,
    /// The art read for the map, which the parts come from too.
    pub art: ReadArt,
}

/// The [`MergeParts`] of a gesture over `map` that touched `touched`, with `leaves` the objects of
/// `doc` that the inputs of `map` came from.
pub fn merge_parts(doc: &Document, leaves: &[&Node], map: &BuilderMap, touched: &Touched, how: &MergeHow) -> MergeParts {
    let inputs = merge_inputs(doc, leaves, &map.shapes, how.open_filled_as_closed);
    let geometry = merge_geometry(map, touched, how.gap, &inputs);
    let stroke_rest = |i: usize| {
        geometry.rests.get(i)?.as_ref()?;
        clipped_stroke_rest(doc, leaves.get(i)?, i, map, inputs.get(i)?, touched)
    };
    let stroke_rests = (0..leaves.len()).map(stroke_rest).collect();
    let union = &geometry.union;
    let style = if how.erase || union.is_empty() { None } else { merge_style(map, touched, how).filter(|i| *i < leaves.len()) };
    let place = style.and_then(|style| merge_place(doc, leaves, map, touched, style, union));
    let clip_look = style.and_then(|i| Some((i, *leaves.get(i)?))).filter(|(_, leaf)| is_clip_input(doc, leaf)).and_then(|(i, leaf)| {
        let covered = picked(map, touched).all(|r| r.sources.contains(&i));
        // A clip group that covers the whole shape is copied as it is, unless the shape gets a paint.
        if covered && !how.painted {
            return None;
        }
        clip_look(doc, leaf, how.ends.into_iter().chain([po::interior_point(union)]).flatten())
    });
    MergeParts { inputs, geometry, stroke_rests, style, place, clip_look }
}

/// The regions of `map` in `touched`.
fn picked<'a>(map: &'a BuilderMap, touched: &'a Touched) -> impl Iterator<Item = &'a po::Region> {
    touched.regions.iter().filter_map(|&i| map.regions.get(i).map(|r| &r.0))
}

/// The input whose look a merged shape takes. Pick Color From Artwork: the front-most object under
/// the drag's first point, else under its last point, else the front-most object. Color Swatches: the
/// front-most object over the first region the drag touched that an object covers, else the
/// front-most object.
fn merge_style(map: &BuilderMap, touched: &Touched, how: &MergeHow) -> Option<usize> {
    let top_at = |q: Point| map.region_at(q).and_then(|k| map.regions.get(k)).and_then(|(r, ..)| r.top());
    let covered = if how.swatches { picked(map, touched).find_map(po::Region::top) } else { how.ends.into_iter().flatten().find_map(top_at) };
    covered.or(map.shapes.len().checked_sub(1))
}

/// The style source's place, or the front-most contributor whose masks show the whole union.
fn merge_place(doc: &Document, leaves: &[&Node], map: &BuilderMap, touched: &Touched, style: usize, union: &PathData) -> Option<usize> {
    let sources: HashSet<usize> = picked(map, touched).flat_map(|r| r.sources.iter().copied()).collect();
    let order: Vec<usize> = std::iter::once(style).chain((0..leaves.len()).rev().filter(|i| *i != style && sources.contains(i))).collect();
    let places: Vec<&Node> = order.iter().filter_map(|&i| leaves.get(i).copied()).collect();
    first_showing(doc, &places, union).and_then(|i| order.get(i).copied())
}

/// The front-most filled path clip group `clip` shows at the first point of `at` that has one, else its
/// front-most filled path, with the opacity of the groups around it in the clip group.
fn clip_look(doc: &Document, clip: &Node, at: impl Iterator<Item = Point>) -> Option<(NodeId, f32)> {
    let mut shown = vec![];
    shown_paths(doc, clip, &mut shown);
    shown.retain(|s| s.leaf.opacity * s.group_opacity > 0.0 && s.leaf.appearance.has_drawn_fill());
    let over = |q: Point| shown.iter().rev().find(|s| path_contains(&s.path, s.rule, q));
    at.into_iter().find_map(over).or(shown.last()).map(|look| (look.leaf.id, look.group_opacity))
}

/// Remove touched regions and edges from the outline of a closed, stroked path that a mask cuts.
fn clipped_stroke_rest(doc: &Document, leaf: &Node, i: usize, map: &BuilderMap, input: &MergeInput, touched: &Touched) -> Option<PathData> {
    if !leaf.appearance.has_drawn_stroke() || leaf.opacity <= 0.0 {
        return None;
    }
    // test-lint: allow uncut-outline the regions and edges taken out of it are those that the masks show
    let (outline, rule) = node_outline(leaf)?;
    // The merge input keeps the original outline when its masks leave it whole.
    if input.outline.as_ref()? == &outline || outline.subpaths.iter().any(|sp| !sp.closed) {
        return None;
    }
    let taken = PathData::new(picked(map, touched).filter(|r| r.sources.contains(&i)).flat_map(|r| r.path.subpaths.iter().cloned()).collect());
    let snap = outline_snap(&map.shapes.get(i)?.path);
    let edges = touched.edges.iter().filter_map(|&k| map.edges.get(k)).filter_map(|(e, _)| e.path.subpaths.first());
    let runs: Vec<SubPath> = edges.flat_map(|e| runs_along(e, &outline, snap)).collect();
    let mut rest = if taken.is_empty() {
        outline
    } else {
        po::try_boolean(&outline, rule, &taken, FillRule::NonZero, po::BoolOp::Difference, po::DEFAULT_PRECISION).ok()?
    };
    for run in &runs {
        if let Some(path) = po::cut_out(&rest, run, input.fill_closes, snap) {
            rest = path;
        }
    }
    retain_shown_contours(doc, leaf.id, rest)
}

/// The runs of `edge` that lie along `outline`, within `tol`: an edge of a path that a mask cuts can
/// go on along the mask.
fn runs_along(edge: &SubPath, outline: &PathData, tol: f64) -> Vec<SubPath> {
    let along = |sp: &SubPath, k: usize| outline.nearest(sp.segment(k).eval(0.5)).is_some_and(|(.., d)| d <= tol);
    let on: Vec<bool> = (0..edge.segment_count()).map(|k| along(edge, k)).collect();
    let before = |k: usize| if k > 0 { on.get(k - 1) } else { on.last().filter(|_| edge.closed) };
    let cuts = on.iter().enumerate().filter(|(k, now)| before(*k).is_some_and(|b| b != *now)).map(|(k, _)| k).collect();
    edge.cut_at(&cuts).into_iter().filter(|run| run.segment_count() > 0 && along(run, 0)).collect()
}

/// A Shape Builder merge being computed on another thread: the map key it is for (the document,
/// its revision and the selection), the `shapeBuilder.merge` params that apply it, what it is
/// computed from, and the channel the result arrives on.
pub(super) struct PendingMerge {
    pub(super) key: CacheKey,
    pub(super) params: Value,
    pub(super) map: Arc<BuilderMap>,
    pub(super) touched: Touched,
    pub(super) how: MergeHow,
    pub(super) art: ReadArt,
    pub(super) done: Receiver<MergeParts>,
}

/// What a [`PendingMerge`] is computed from.
pub(super) struct MergeJob {
    pub(super) map: Arc<BuilderMap>,
    pub(super) touched: Touched,
    pub(super) how: MergeHow,
    pub(super) art: ReadArt,
}

impl MergeJob {
    /// The merge for `params` and the map key `key`, whose result arrives on `done`.
    fn pending(&self, key: CacheKey, params: Value, done: Receiver<MergeParts>) -> PendingMerge {
        PendingMerge { key, params, map: Arc::clone(&self.map), touched: self.touched.clone(), how: self.how.clone(), art: self.art.clone(), done }
    }

    /// The parts of the merge, from the art as the map read it.
    fn parts(&self) -> MergeParts {
        let doc = &self.art.source.doc;
        let leaves: Vec<&Node> = self.art.inputs.leaves.iter().filter_map(|id| doc.node(*id)).collect();
        merge_parts(doc, &leaves, &self.map, &self.touched, &self.how)
    }

    /// Computes the merge on a new thread, for `params` and the map key `key`; None when no thread
    /// starts.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn spawn(self, key: CacheKey, params: Value) -> Option<PendingMerge> {
        let (tx, done) = std::sync::mpsc::channel();
        let settings = source::ReadSettings::here();
        #[cfg(feature = "testing")]
        let gate = testing::take(testing::Work::Merge);
        #[cfg(test)]
        let tell = background_finished().tell();
        let pending = self.pending(key, params, done);
        let spawned = std::thread::Builder::new().name("vectorcraft-shape-builder-merge".into()).spawn(move || {
            // The sender goes first, so the count comes after the result or the merge's failure.
            #[cfg(test)]
            let (_tell, tx) = (tell, tx);
            #[cfg(feature = "testing")]
            if let Some(gate) = gate {
                gate.wait();
            }
            let parts = settings.run(&self.art.source.doc, || self.parts());
            // The tool may have dropped the receiver meanwhile (another tool, another document).
            let _ = tx.send(parts);
        });
        spawned.is_ok().then_some(pending)
    }

    /// The web build has no threads: the merge is computed here.
    #[cfg(target_arch = "wasm32")]
    pub(super) fn spawn(self, key: CacheKey, params: Value) -> Option<PendingMerge> {
        let (tx, done) = std::sync::mpsc::channel();
        tx.send(self.parts()).ok()?;
        Some(self.pending(key, params, done))
    }
}

impl PendingMerge {
    /// Is the art of `now` the art this merge is computed from?
    pub(super) fn is_of(&self, now: &ArtSource) -> bool {
        self.art.source.same_art(now)
    }

    /// The merge with its result.
    pub(super) fn with(self, parts: MergeParts) -> (Arc<PreparedMerge>, Value) {
        let Self { map, touched, how, art, params, .. } = self;
        (Arc::new(PreparedMerge { map, touched, how, parts, art }), params)
    }
}
