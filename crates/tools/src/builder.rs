//! Shape Builder (Shift+M), Live Paint Bucket (K), Fill Area and Live Paint Selection (Shift+L).
//!
//! The tools only emit commands (`shapeBuilder.merge`, `shapeBuilder.copyRegion`, `livePaint.fill`,
//! `livePaint.strokeEdge`, `select.*`); the planar arrangement comes from `craft_pathops::shape_builder` (Shape
//! Builder) and `craft_pathops::live_paint` (Live Paint).
//!
//! **Live Paint groups** are ordinary groups (no special node kind): the group stores Gap Options or
//! its name starts with [`LIVE_PAINT_PREFIX`]; its first child is a hidden group named
//! [`SOURCES_NAME`] holding the original paths (the planar map's inputs, kept for Release / Merge /
//! re-computation), followed by the face paths (named [`FACE_NAME`], fill only) and the edge paths
//! (named [`EDGE_NAME`], stroke only, open). Everything else in the document sees a plain group of
//! paths, so rendering, export, transforms and undo need no special cases.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use craft_geom::{BezPath, FillRule, PathData, Point, Rect, Shape as _, SubPath};
use craft_pathops as po;
use serde_json::{Value, json};
use vectorcraft_color::{Paint, Swatch};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind};

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey, json_ids};

// ---------- Shape Builder ----------

pub use po::SHAPE_BUILDER_MAX_GAP;

mod cache;
mod clipped;
mod fill_area;
mod live_paint;
mod lookup;
mod map;
mod mask;

#[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
pub mod testing;

use cache::{BACKGROUND_SEGMENTS, CacheKey, RegionCache};
pub use clipped::{
    ShownPath, builder_takes, clip_area, clip_inputs, clips_by_own_outline, first_showing, is_clip_input, retain_shown_contours, shown_paths,
};
pub use fill_area::{AreaFinder, EnclosedArea, FillAreaTool, every_layer, fill_area_roots};
#[cfg(test)]
use live_paint::LpHover;
pub use live_paint::{
    LP_BUCKET_EDGE_FRACTION, LP_BUCKET_WIDTH, LP_BUCKET_WIDTH_RANGE, LP_FILL_CHUNK_POINTS, LP_SELECT_WIDTH, LP_SELECT_WIDTH_RANGE,
    LivePaintBucketTool, LivePaintSelectionTool,
};
use live_paint::{check_live_paint_options, lp_color, lp_rgb_color};
pub use lookup::{
    EDGE_NAME, FACE_NAME, Face, LIVE_PAINT_NAME, LIVE_PAINT_PREFIX, LP_JOIN_TOL, SOURCES_NAME, builder_members, connected_edges,
    connected_edges_through, drawn_outlines, edge_near, edges, face_at, faces, fill_closes, flood_faces, has_live_paint_outline, is_live_group,
    is_live_paint, live_paint_at, live_paint_takes, lp_stroke_paint, node_outline, outline_snap, path_contains, same_lp_paint, shape_builder_shapes,
    shapes_for, sources, visible_edge_near, visible_edge_near_where, visible_edges_along, visible_face_at,
};
pub use map::{
    BuilderMap, HATCH, HIGHLIGHT_RED, Hit, MergeGeometry, MergeInput, PreparedMerge, Rest, Touched, gap_search_limited, gap_searches, hatch,
    maps_built, merge_geometry, merge_inputs, merges_computed, sample_polyline, sorted_roots,
};
/// Small, Medium and Large gap lengths in points.
pub const GAP_LENGTHS: [f64; 3] = [3.0, 6.0, 12.0];

/// Shape Builder Tool Options (double-click the tool; `tool.setOption`), kept across tool switches
/// and saved with the preferences.
#[derive(Clone, Debug, PartialEq)]
pub struct ShapeBuilderOptions {
    /// Consider Open Filled Paths as Closed (`openFilledAsClosed`, on): a filled open path bounds a
    /// region as if an invisible edge closed it. When it is off, the path cuts the regions it crosses
    /// as a line does.
    pub open_filled_as_closed: bool,
    /// Pick Color From Color Swatches (`pickColorFrom: "swatches"`, on; off: `"artwork"`): a merge
    /// fills the new shape with the current fill, and the Left and Right arrow keys step the current
    /// fill through the document's color swatches. With Artwork, the shape takes the look of the
    /// object where the drag starts, else of the one where it ends, else of the front-most selected
    /// object. A saved `pickColorFrom` is kept, except that preferences saved by an earlier version
    /// read a saved Artwork as Color Swatches once; preferences without one take Color Swatches.
    pub swatches: bool,
    /// Cursor Swatch Preview (`cursorSwatchPreview`, off): with Color Swatches, the current fill
    /// and the swatches before and after it show as chips above the pointer while no drag is on.
    pub cursor_swatch_preview: bool,
    /// Selection Straight Line (`selection: "straightLine"`; off: `"freeform"`): a drag touches
    /// what the straight line from where it started to the pointer crosses, not what the pointer
    /// passed over.
    pub straight_line: bool,
    /// Highlight Fill (`highlightFill`, on): in merge mode, the regions under the pointer or
    /// touched by the drag are shaded with a gray mesh. When it is off, they are not highlighted.
    pub highlight_fill: bool,
    /// Close gaps up to `gap_length` while finding regions.
    pub gap_detection: bool,
    /// Gap Length in points (at most [`SHAPE_BUILDER_MAX_GAP`]).
    pub gap_length: f64,
    /// In Merge Mode, Clicking Stroke Splits the Path (`clickStrokeSplitsPath`, off): in merge mode,
    /// a click on a stroke splits its path into the run under the pointer
    /// ([`BuilderMap::stroke_at`]) and the rest, and the pointer shows scissors over such a stroke,
    /// unless the command refuses it ([`GAPS_LIMITED`]).
    pub click_stroke_splits: bool,
    /// Highlight Stroke When Editable (`highlightStroke`, on): with `click_stroke_splits`, the run
    /// of stroke a click would split is drawn in `stroke_color` while the pointer is over it. A
    /// refused one is not.
    pub highlight_stroke: bool,
    /// The color of that highlight (`highlightColor`: `#rrggbb` or a layer color's name; the layer
    /// color Red by default).
    pub stroke_color: [u8; 3],
}

/// The color Highlight Stroke When Editable draws in by default: the layer color Red.
pub const STROKE_HIGHLIGHT: [u8; 3] = [0xff, 0x4f, 0x4f];

impl Default for ShapeBuilderOptions {
    fn default() -> Self {
        Self {
            open_filled_as_closed: true,
            swatches: true,
            cursor_swatch_preview: false,
            straight_line: false,
            highlight_fill: true,
            gap_detection: false,
            gap_length: GAP_LENGTHS[0],
            click_stroke_splits: false,
            highlight_stroke: true,
            stroke_color: STROKE_HIGHLIGHT,
        }
    }
}

/// The document's color swatches in the Swatches panel's order (the swatches outside groups, then
/// each group's): the solid colors, without None.
pub fn color_swatches(doc: &Document) -> Vec<&Swatch> {
    let groups = doc.swatch_groups.iter().flat_map(|g| &g.swatches);
    doc.swatches.iter().chain(groups).filter(|s| matches!(s.paint, Paint::Solid { .. })).collect()
}

/// Is `fill` swatch `s`: linked to it by name, or the same paint?
fn is_swatch(s: &Swatch, fill: &Paint) -> bool {
    s.paint == *fill || matches!(fill, Paint::Solid { swatch: Some(name), tint, .. } if *tint >= 1.0 && *name == s.name)
}

/// The index in `list` of the swatch `fill` is: `last` (the swatch picked last) while `fill` is still
/// that swatch, so swatches of the same color are each reached in turn; otherwise the first swatch
/// it is.
fn swatch_index(list: &[&Swatch], fill: &Paint, last: Option<usize>) -> Option<usize> {
    last.filter(|&i| list.get(i).is_some_and(|s| is_swatch(s, fill))).or_else(|| list.iter().position(|s| is_swatch(s, fill)))
}

/// The index after (`forward`) or before the current swatch (see [`swatch_index`]), wrapping
/// around a list of `n` swatches; the first or last one when there is no current match.
fn step_swatch(n: usize, current: Option<usize>, forward: bool) -> Option<usize> {
    match (current, forward) {
        (Some(i), true) => Some((i + 1) % n),
        (Some(i), false) => Some((i + n - 1) % n),
        (None, true) => (n > 0).then_some(0),
        (None, false) => n.checked_sub(1),
    }
}

/// Is no Shift, Alt, Cmd or Ctrl held? The arrows step swatches, and the number keys set a Bristle
/// brush's paint opacity, only then.
pub(crate) fn plain(mods: Mods) -> bool {
    !(mods.shift || mods.alt || mods.cmd || mods.ctrl)
}

/// The color swatch the Right (`forward`) or Left arrow key picks for the current `paint`, with its
/// index in [`color_swatches`] (see [`step_swatch`]); None when the document has no color swatch.
fn pick_swatch(doc: &Document, paint: &Paint, last: Option<usize>, forward: bool) -> Option<(usize, String)> {
    let list = color_swatches(doc);
    step_swatch(list.len(), swatch_index(&list, paint, last), forward).and_then(|i| Some((i, list.get(i)?.name.clone())))
}

/// The cursor swatch preview for the current `paint` with the pointer at `at`: the swatch before
/// it, `paint` itself (ringed, while it is a solid color) and the swatch after it, side by side above
/// the pointer. With `matched_only`, the swatches beside it show only while `paint` is one of the
/// color swatches; otherwise the last and the first swatch stand beside a color that is none of them.
fn swatch_chips(cx: &ToolContext, at: Point, paint: &Paint, last: Option<usize>, matched_only: bool) -> Vec<Overlay> {
    let list = color_swatches(cx.doc);
    let rgba = |p: &Paint| match p {
        Paint::Solid { color, .. } => Some(color.to_rgba8(1.0)),
        _ => None,
    };
    let current = swatch_index(&list, paint, last);
    let beside = !matched_only || current.is_some();
    let chip = |forward| beside.then(|| step_swatch(list.len(), current, forward)).flatten().and_then(|i| rgba(&list.get(i)?.paint));
    let (before, after) = (chip(false), chip(true));
    let y = at.y - cx.tol(22.0);
    [(before, -16.0, false), (rgba(paint), 0.0, true), (after, 16.0, false)]
        .into_iter()
        .filter_map(|(color, dx, selected)| Some(Overlay::Swatch { p: Point::new(at.x + cx.tol(dx), y), color: color?, selected }))
        .collect()
}

/// Shape Builder tool: drag across regions to merge them. Holding Alt (Option) switches to erase
/// mode while it is held: the pointer shows a minus, what a click or drag would delete highlights in
/// red, and the gesture deletes the regions it touches, the pieces of open paths and the edges
/// (outline pieces between the points where paths meet) it passes over. With Shift held at the
/// press, the drag draws a rectangular marquee and touches the regions it reaches (see
/// [`BuilderMap::regions_in_marquee`]): they merge, or with Alt they are deleted. Escape during a
/// drag cancels it. When the gap search passes its work limit, the command refuses every gesture:
/// nothing highlights, a tooltip over what a click would touch gives the reason ([`GAPS_LIMITED`]),
/// and so does the status bar after a gesture that touched something. Its options are
/// [`ShapeBuilderOptions`].
#[derive(Default)]
pub struct ShapeBuilderTool {
    cache: RegionCache,
    hover: Option<Hit>,
    points: Vec<Point>,
    touched: Touched,
    dragging: bool,
    /// A Shift-drag's marquee: where the drag started and where the pointer is.
    marquee: Option<(Point, Point)>,
    /// Erase mode: Alt held while hovering, or when the drag started.
    alt: bool,
    /// Where the pointer last moved (the cursor swatch preview sits above it).
    at: Option<Point>,
    /// The index in [`color_swatches`] of the swatch the arrow keys picked last.
    picked: Option<usize>,
    opts: ShapeBuilderOptions,
    /// With In Merge Mode, Clicking Stroke Splits the Path: the run of stroke under the pointer,
    /// which a click splits off.
    stroke: Option<SubPath>,
    /// The pointer went more than [`CLICK_TOL_PX`] from the press during the drag, so the gesture
    /// is not a click.
    far: bool,
    /// The merge of the last gesture over a large selection, being computed on another thread.
    merging: Option<PendingMerge>,
    /// That merge once computed, for `shapeBuilder.merge` ([`Tool::shape_builder_merge`]).
    prepared: Option<Arc<PreparedMerge>>,
    /// A gesture made while the map of a large selection is being built on another thread.
    deferred: Option<Deferred>,
    /// The button went down with nothing selected: the release says what to select.
    empty_press: bool,
    /// The last gesture put one of [`SHAPE_BUILDER_STATUS`] in the status bar: the next gesture that
    /// builds something clears it.
    diagnosed: bool,
}

/// The status a Shape Builder gesture gives when the selection holds no path or compound path.
pub const SELECT_PATHS: &str = "Shape Builder: select paths or compound paths";

/// The status a Shape Builder gesture that touched nothing gives when it ends over a path or
/// compound path that is not selected.
pub const SELECT_ALL_PATHS: &str = "Shape Builder: select all paths you want to merge";

/// The status a Shape Builder gesture that touched nothing gives anywhere else.
pub const NO_REGION: &str = "Shape Builder: no region under the pointer";

/// Why the Shape Builder and Fill Area refuse a region or an area when the gap search passes its
/// work limit ([`BuilderMap::gaps_limited`]): the tools' tooltip and status, and their commands'
/// error.
pub const GAPS_LIMITED: &str = "Shape Builder: the paths have too many segments or pieces to close every gap";

/// The status messages the Shape Builder tool gives.
pub const SHAPE_BUILDER_STATUS: [&str; 4] = [SELECT_PATHS, SELECT_ALL_PATHS, NO_REGION, GAPS_LIMITED];

/// The [`GAPS_LIMITED`] tooltip for the pointer at `at`.
fn gaps_limited_tip(cx: &ToolContext, at: Point) -> Overlay {
    Overlay::HoverText { center: at, radius: cx.tol(10.0), text: GAPS_LIMITED }
}

/// A Shape Builder gesture made while the map of the selection was being built on another
/// thread: the map key and the inputs it was made over, its pointer events, which [`Tool::poll`]
/// replays once the map is there, and whether the release has come.
struct Deferred {
    key: CacheKey,
    shapes: Vec<po::Shape>,
    clip_inputs: Vec<usize>,
    events: Vec<PointerEvent>,
    released: bool,
}

/// A Shape Builder merge being computed on another thread: the map key it is for (the document,
/// its revision and the selection), the `shapeBuilder.merge` params that apply it, what it was
/// computed from, and the channel the result arrives on.
struct PendingMerge {
    key: CacheKey,
    params: Value,
    map: Arc<BuilderMap>,
    touched: Touched,
    gap: f64,
    inputs: Vec<MergeInput>,
    done: Receiver<MergeGeometry>,
}

/// Computes [`merge_geometry`] on a new thread; None when no thread starts.
#[cfg(not(target_arch = "wasm32"))]
fn spawn_merge(map: Arc<BuilderMap>, touched: Touched, gap: f64, inputs: Vec<MergeInput>) -> Option<Receiver<MergeGeometry>> {
    let (tx, done) = std::sync::mpsc::channel();
    #[cfg(feature = "testing")]
    let gate = testing::take();
    #[cfg(test)]
    let tell = background_finished().tell();
    let spawned = std::thread::Builder::new().name("vectorcraft-shape-builder-merge".into()).spawn(move || {
        // The sender goes first, so the count comes after the result or the merge's failure.
        #[cfg(test)]
        let (_tell, tx) = (tell, tx);
        #[cfg(feature = "testing")]
        if let Some(gate) = gate {
            gate.wait();
        }
        // The tool may have dropped the receiver meanwhile (another tool, another document).
        let _ = tx.send(merge_geometry(&map, &touched, gap, &inputs));
    });
    spawned.is_ok().then_some(done)
}

/// The web build has no threads: the merge runs in the command.
#[cfg(target_arch = "wasm32")]
fn spawn_merge(_map: Arc<BuilderMap>, _touched: Touched, _gap: f64, _inputs: Vec<MergeInput>) -> Option<Receiver<MergeGeometry>> {
    None
}

/// How many of the map builds and merges a thread started on other threads have finished: sent
/// their result, or failed without one.
#[cfg(test)]
#[derive(Clone, Default)]
struct Finished(std::sync::Arc<(std::sync::Mutex<usize>, std::sync::Condvar)>);

#[cfg(test)]
impl Finished {
    /// Counts one more finished when the returned value is dropped, by the thread doing the work.
    fn tell(self) -> Tell {
        Tell(self)
    }

    /// How many have finished so far.
    fn seen(&self) -> usize {
        *self.0.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether more than `seen` have finished, waiting up to `wait` for the next one.
    fn more_than(&self, seen: usize, wait: std::time::Duration) -> bool {
        let (n, changed) = &*self.0;
        let n = n.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (n, _) = changed.wait_timeout_while(n, wait, |n| *n <= seen).unwrap_or_else(std::sync::PoisonError::into_inner);
        *n > seen
    }
}

/// Counts one more [`Finished`] when dropped.
#[cfg(test)]
struct Tell(Finished);

#[cfg(test)]
impl Drop for Tell {
    fn drop(&mut self) {
        let (n, changed) = &*self.0.0;
        *n.lock().unwrap_or_else(std::sync::PoisonError::into_inner) += 1;
        changed.notify_all();
    }
}

#[cfg(test)]
thread_local! {
    /// The map builds and merges this thread started on other threads that have finished.
    static FINISHED: Finished = Finished::default();
}

/// The count of map builds and merges started on this thread that have finished.
#[cfg(test)]
fn background_finished() -> Finished {
    FINISHED.with(Finished::clone)
}

/// How close (screen px) the pointer must come to a line piece or an edge to delete it.
const LINE_TOL_PX: f64 = 4.0;

/// [`LINE_TOL_PX`] in points, as a command's `tolerance`: at most the 1000 pt the commands accept,
/// which the view reaches below 0.4% zoom.
fn line_tolerance(cx: &ToolContext) -> f64 {
    cx.tol(LINE_TOL_PX).min(1000.0)
}

/// How far (screen px) the pointer may move between press and release for the gesture to be a
/// click, which with In Merge Mode, Clicking Stroke Splits the Path splits the stroke at the press.
const CLICK_TOL_PX: f64 = 3.0;

impl ShapeBuilderTool {
    fn gap(&self) -> f64 {
        if self.opts.gap_detection { self.opts.gap_length } else { 0.0 }
    }

    /// With In Merge Mode, Clicking Stroke Splits the Path and not in erase mode (`alt`): the run of
    /// stroke a click at `p` splits off ([`BuilderMap::stroke_at`]).
    fn stroke_at(&mut self, cx: &ToolContext, p: Point, alt: bool) -> Option<SubPath> {
        if alt || !self.opts.click_stroke_splits {
            return None;
        }
        self.cache.get(cx, self.opts.open_filled_as_closed);
        self.cache.map.stroke_at(&self.cache.outlines, p, line_tolerance(cx)).map(|(_, run)| run)
    }

    /// What the pointer at `p` is over: a stroke a click would split, else what a gesture there
    /// touches. While the map of a large selection is being built on another thread, nothing.
    fn hover_at(&mut self, cx: &ToolContext, p: Point) {
        if self.cache.ready(cx, self.opts.open_filled_as_closed).is_none() {
            self.stroke = None;
            self.hover = None;
            return;
        }
        // Over a stroke a click would split, the tool highlights the stroke and not the region.
        self.stroke = self.stroke_at(cx, p, self.alt);
        self.hover = match self.stroke {
            Some(_) => None,
            None => self.cache.get(cx, self.opts.open_filled_as_closed).builder_hit(p, Self::line_tol(cx, self.alt)),
        };
    }

    /// Hovers where the pointer is now ([`Self::hover_at`]); nothing when it hovers nothing.
    fn rehover(&mut self, cx: &ToolContext) {
        (self.hover, self.stroke) = (None, None);
        if let Some(at) = self.at {
            self.hover_at(cx, at);
        }
    }

    /// Is the map, and with it what the pointer is over, still for the document and the selection of
    /// `cx`? Not after a command changed one of them, or an option put the map away, until the
    /// pointer moves.
    fn map_current(&self, cx: &ToolContext) -> bool {
        self.cache.is_current(cx, self.opts.open_filled_as_closed)
    }

    /// Would the command refuse what the pointer is over, or what the drag has touched (or, still a
    /// click, the stroke it would split), because the map's gap search passed its work limit? The
    /// hover only counts over a map that is current ([`Self::map_current`]); a drag keeps the map it
    /// started on, unless an option put it away.
    fn refused(&self, cx: &ToolContext) -> bool {
        let dragged = self.dragging && (self.far || self.marquee.is_some_and(|(a, b)| a != b));
        let split = self.stroke.is_some() && !dragged;
        let over = split || if self.dragging { !self.touched.is_empty() } else { self.hover.is_some() };
        let kept = if self.dragging { self.cache.key.is_some() } else { self.map_current(cx) };
        over && kept && self.cache.map.gaps_limited()
    }

    fn line_tol(cx: &ToolContext, alt: bool) -> Option<f64> {
        alt.then(|| line_tolerance(cx))
    }

    /// Starts computing the merge `params` describe on another thread when the map of the
    /// selection is current and has more than [`BACKGROUND_SEGMENTS`] segments; `false` when it
    /// did not (small selections, the web build), and the command computes it.
    fn start_merge(&mut self, cx: &ToolContext, params: &Value) -> bool {
        let key = RegionCache::key_for(cx, self.opts.open_filled_as_closed);
        if cfg!(target_arch = "wasm32") || params.get("splitStroke").is_some() || self.cache.key.as_ref() != Some(&key) {
            return false;
        }
        let map = Arc::clone(&self.cache.map);
        let segments: usize = map.shapes.iter().map(|s| s.path.subpaths.iter().map(|sp| sp.segment_count()).sum::<usize>()).sum();
        if segments <= BACKGROUND_SEGMENTS {
            return false;
        }
        // What the command reads from its params, read the same way.
        let num = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
        let pts: Vec<Point> = params["points"].as_array().map(|a| a.iter().map(|q| Point::new(num(&q[0]), num(&q[1]))).collect()).unwrap_or_default();
        let marquee = params["rect"].as_array().filter(|r| r.len() == 4).map(|r| {
            let (x, y) = (num(&r[0]), num(&r[1]));
            (Point::new(x, y), Point::new(x + num(&r[2]), y + num(&r[3])))
        });
        let piece_tol = (params["erase"] == json!(true)).then(|| params["tolerance"].as_f64().unwrap_or(2.0).clamp(0.0, 1000.0));
        let touched = map.merge_touched(&pts, marquee, piece_tol);
        if touched.is_empty() {
            return false;
        }
        let roots = sorted_roots(cx.doc, &cx.selection.objects);
        let (_, leaves) = shape_builder_shapes(cx.doc, &roots, self.opts.open_filled_as_closed);
        let inputs = merge_inputs(cx.doc, &leaves, &map.shapes, self.opts.open_filled_as_closed);
        let gap = self.gap();
        let Some(done) = spawn_merge(Arc::clone(&map), touched.clone(), gap, inputs.clone()) else { return false };
        self.merging = Some(PendingMerge { key, params: params.clone(), map, touched, gap, inputs, done });
        true
    }

    /// Takes the merge being computed on another thread once it has arrived, or with `wait` once
    /// it arrives: the action that applies it, while the document, the selection and its inputs are
    /// those it was computed for. When one of them changed (an edit or a selection made other than
    /// by a command, which applies the merge first), the merge is dropped at once, without waiting
    /// for the thread. A copy of the document (a save stamping its dates) and a new revision that leaves
    /// the inputs as they were keep the merge. When the thread failed, the command computes the
    /// merge and reports what went wrong.
    fn poll_merge(&mut self, cx: &ToolContext, wait: bool) -> Vec<Action> {
        let Some(mut m) = self.merging.take() else { return vec![] };
        let now = RegionCache::key_for(cx, m.key.3);
        if (now.1.0, &now.2) != (m.key.1.0, &m.key.2) {
            return vec![];
        }
        // A new revision that leaves the selection's inputs as they were (a view setting or a
        // preference that redraws the document) keeps the merge.
        if now.1 != m.key.1 {
            if !self.inputs_are(cx, m.key.3, &m.map.shapes, &m.map.clip_inputs) {
                return vec![];
            }
            m.key = now;
        }
        let got = if wait { m.done.recv().map_err(|_| TryRecvError::Disconnected) } else { m.done.try_recv() };
        let geometry = match got {
            Ok(g) => Some(g),
            Err(TryRecvError::Empty) => {
                self.merging = Some(m);
                return vec![];
            }
            Err(TryRecvError::Disconnected) => None,
        };
        self.prepared = geometry.map(|geometry| Arc::new(PreparedMerge { map: m.map, touched: m.touched, gap: m.gap, inputs: m.inputs, geometry }));
        vec![Action::Exec("shapeBuilder.merge".into(), m.params)]
    }

    /// Is the map of the selection being built on another thread (it is not current yet)?
    fn map_building(&mut self, cx: &ToolContext) -> bool {
        self.cache.ready(cx, self.opts.open_filled_as_closed).is_none() && self.cache.pending.is_some()
    }

    /// Do the current shape and clip group inputs match the gesture's inputs?
    fn inputs_are(&mut self, cx: &ToolContext, open_filled_as_closed: bool, shapes: &[po::Shape], clips: &[usize]) -> bool {
        let _ = self.cache.rekey(cx, open_filled_as_closed);
        let key = RegionCache::key_for(cx, open_filled_as_closed);
        if self.cache.key.as_ref() == Some(&key) {
            return self.cache.shapes == shapes && self.cache.map.clip_inputs == clips;
        }
        if let Some(p) = self.cache.pending.as_ref().filter(|p| p.key == key) {
            return p.shapes == shapes && p.clip_inputs == clips;
        }
        let (current, _, clip_inputs) = self.cache.inputs(cx, open_filled_as_closed);
        current == shapes && clip_inputs == clips
    }

    /// Is a gesture made while the map was being built released and waiting for the map?
    fn deferred_released(&self) -> bool {
        self.deferred.as_ref().is_some_and(|d| d.released)
    }

    /// Replays the released gesture made while the map was being built once the map is there, or
    /// with `wait` once it is built, and with `wait` also waits for the merge it starts: the
    /// actions the gesture gives. When the document, the selection or its inputs changed since the
    /// gesture, it is dropped; a new revision that leaves them as they were keeps it.
    fn replay_deferred(&mut self, cx: &ToolContext, wait: bool) -> Vec<Action> {
        if !self.deferred_released() {
            return vec![];
        }
        let ofac = self.opts.open_filled_as_closed;
        let now = RegionCache::key_for(cx, ofac);
        if let Some(mut d) = self.deferred.take() {
            if (d.key.1.0, &d.key.2) != (now.1.0, &now.2) || (d.key.1 != now.1 && !self.inputs_are(cx, ofac, &d.shapes, &d.clip_inputs)) {
                return vec![];
            }
            d.key = now;
            self.deferred = Some(d);
        }
        if wait {
            self.cache.get(cx, self.opts.open_filled_as_closed);
        } else if self.map_building(cx) {
            return vec![];
        }
        let Some(d) = self.deferred.take() else { return vec![] };
        let mut acts = vec![];
        let (at, alt) = (self.at, self.alt);
        for ev in &d.events {
            acts.extend(self.pointer(cx, ev));
        }
        // The pointer may have moved on since the gesture, with Alt pressed or released.
        (self.at, self.alt) = (at, alt);
        // After a gesture that built nothing, the hover is for where the pointer is now.
        if self.merging.is_none() && !acts.iter().any(|a| matches!(a, Action::Exec(..))) {
            self.rehover(cx);
        }
        if wait {
            acts.extend(self.poll_merge(cx, true));
        }
        acts
    }

    /// Adds what the drag from `from` to `to` touches, picked as `shapeBuilder.merge` picks it.
    fn touch(&mut self, cx: &ToolContext, from: Option<Point>, to: Point) {
        let pts: Vec<Point> = from.into_iter().chain([to]).collect();
        let tol = Self::line_tol(cx, self.alt);
        let touched = self.cache.get(cx, self.opts.open_filled_as_closed).builder_hits_along(&pts, tol);
        self.touched.extend(&touched);
    }

    /// Selection Straight Line: the drag touches what the line from its first point to `p` crosses.
    fn straight_to(&mut self, cx: &ToolContext, p: Point) {
        let Some(&start) = self.points.first() else { return };
        self.touched = Touched::default();
        if start == p {
            self.points = vec![start];
            self.touch(cx, None, start);
        } else {
            self.points = vec![start, p];
            self.touch(cx, Some(start), p);
        }
    }

    /// A Shift-drag: the drag touches the regions the marquee from where it started to `p` reaches;
    /// while the pointer is where the drag started, what a click there touches.
    fn marquee_to(&mut self, cx: &ToolContext, p: Point) {
        let Some((start, _)) = self.marquee else { return };
        self.marquee = Some((start, p));
        self.touched = Touched::default();
        if start == p {
            self.touch(cx, None, start);
        } else {
            self.touched.regions = self.cache.get(cx, self.opts.open_filled_as_closed).regions_in_marquee(start, p);
        }
    }

    /// Why a gesture released at `p` that touched nothing built nothing: the selection gives no path
    /// or compound path ([`SELECT_PATHS`]); the pointer is over a path or compound path that a click
    /// can pick and that is neither selected nor inside a selected object ([`SELECT_ALL_PATHS`]); or
    /// neither ([`NO_REGION`]).
    fn nothing_built(&mut self, cx: &ToolContext, p: Point) -> Action {
        self.diagnosed = true;
        if self.cache.get(cx, self.opts.open_filled_as_closed).shapes.is_empty() {
            return Action::Status(SELECT_PATHS.into());
        }
        let unselected = vectorcraft_doc::hit::hit_test(cx.doc, p, cx.hit_options()).is_some_and(|h| {
            let chain: Vec<NodeId> = h.ancestry.iter().copied().chain([h.leaf]).collect();
            let path = chain
                .iter()
                .filter_map(|id| cx.doc.node(*id))
                .any(|n| matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }));
            path && !chain.iter().any(|id| cx.selection.contains(*id))
        });
        if unselected { Action::Status(SELECT_ALL_PATHS.into()) } else { Action::Status(NO_REGION.into()) }
    }

    /// The cursor swatch preview: the swatch before the current fill, the current fill (ringed)
    /// and the swatch after it, side by side above the pointer.
    fn swatch_chips(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.at.map(|at| swatch_chips(cx, at, &cx.paint.fill, self.picked, false)).unwrap_or_default()
    }
}

impl Tool for ShapeBuilderTool {
    fn id(&self) -> &'static str {
        "shapeBuilder"
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        // The command has taken the merge computed for the last gesture by now.
        self.prepared = None;
        match ev.kind {
            PointerKind::Move => {
                self.alt = ev.mods.alt;
                self.at = Some(p);
                self.hover_at(cx, p);
                vec![]
            }
            PointerKind::Down => {
                // While a merge is being computed, a press starts no gesture. With nothing
                // selected, the release says what to select.
                self.empty_press = cx.selection.is_empty() && !self.editing();
                if cx.selection.is_empty() || self.editing() {
                    return vec![];
                }
                self.dragging = true;
                self.alt = ev.mods.alt;
                self.marquee = ev.mods.shift.then_some((p, p));
                self.points = vec![p];
                self.far = false;
                self.touched = Touched::default();
                self.stroke = None;
                // While the map is being built on another thread, the gesture is recorded and
                // replayed once the map is there.
                if self.map_building(cx) {
                    let key = RegionCache::key_for(cx, self.opts.open_filled_as_closed);
                    let (shapes, clip_inputs) = match self.cache.pending.as_ref().filter(|p| p.key == key) {
                        Some(p) => (p.shapes.clone(), p.clip_inputs.clone()),
                        None => {
                            let (shapes, _, clip_inputs) = self.cache.inputs(cx, self.opts.open_filled_as_closed);
                            (shapes, clip_inputs)
                        }
                    };
                    self.deferred = Some(Deferred { key, shapes, clip_inputs, events: vec![*ev], released: false });
                    return vec![];
                }
                self.touch(cx, None, p);
                // The press may be off the last hover, or in the other mode.
                self.stroke = self.stroke_at(cx, p, self.alt);
                vec![]
            }
            PointerKind::Drag if self.dragging => {
                self.at = Some(p);
                if let Some(d) = &mut self.deferred {
                    // The drag's line or marquee shows meanwhile.
                    d.events.push(*ev);
                    if let Some((a, _)) = self.marquee {
                        self.marquee = Some((a, p));
                    } else if self.opts.straight_line {
                        self.points.truncate(1);
                        self.points.push(p);
                    } else if self.points.last().is_none_or(|q| q.distance(p) >= cx.tol(1.0)) {
                        self.points.push(p);
                    }
                    return vec![];
                }
                if self.points.first().is_some_and(|s| s.distance(p) > cx.tol(CLICK_TOL_PX)) {
                    self.far = true;
                }
                if self.marquee.is_some() {
                    self.marquee_to(cx, p);
                    return vec![];
                }
                if self.opts.straight_line {
                    self.straight_to(cx, p);
                    return vec![];
                }
                let last = self.points.last().copied();
                if last.is_none_or(|q| q.distance(p) >= cx.tol(1.0)) {
                    self.touch(cx, last, p);
                    self.points.push(p);
                }
                vec![]
            }
            PointerKind::Up if self.dragging => {
                self.dragging = false;
                // The release may be past the last drag event.
                self.at = self.at.map(|_| p);
                if let Some(d) = &mut self.deferred {
                    d.events.push(*ev);
                    d.released = true;
                    self.points.clear();
                    self.marquee = None;
                    // The replay takes the press's mode from its events; the hover follows the key.
                    self.alt = ev.mods.alt;
                    return vec![];
                }
                if self.marquee.is_some() {
                    self.marquee_to(cx, p);
                } else if self.opts.straight_line {
                    self.straight_to(cx, p);
                } else if self.points.last().is_none_or(|q| *q != p) {
                    let last = self.points.last().copied();
                    self.touch(cx, last, p);
                    self.points.push(p);
                }
                let points = std::mem::take(&mut self.points);
                // The mode the drag started in, which its highlight showed.
                let erase = self.alt;
                // A marquee of no size is a click.
                let marquee = self.marquee.take().filter(|(a, b)| a != b);
                // With In Merge Mode, Clicking Stroke Splits the Path, a click on a stroke splits it
                // where the press was; a marquee splits nothing.
                let press = points.first().copied().filter(|s| marquee.is_none() && !self.far && s.distance(p) <= cx.tol(CLICK_TOL_PX));
                let split = press.filter(|q| self.stroke_at(cx, *q, erase).is_some());
                let limited = self.cache.get(cx, self.opts.open_filled_as_closed).gaps_limited();
                let nothing = std::mem::take(&mut self.touched).is_empty() && split.is_none();
                if limited || nothing {
                    // Nothing is built, so the hover is for where the drag ended, in the mode of the
                    // key as it is at the release.
                    self.alt = ev.mods.alt;
                    self.rehover(cx);
                }
                if nothing {
                    return vec![self.nothing_built(cx, p)];
                }
                if limited {
                    self.diagnosed = true;
                    return vec![Action::Status(GAPS_LIMITED.into())];
                }
                self.stroke = None;
                let roots = sorted_roots(cx.doc, &cx.selection.objects);
                let mut params = json!({ "ids": json_ids(&roots), "points": null, "erase": erase, "gap": self.gap() });
                if let Some((a, b)) = marquee
                    && let Some(o) = params.as_object_mut()
                {
                    o.remove("points");
                    o.insert("rect".into(), json!([a.x, a.y, b.x - a.x, b.y - a.y]));
                } else {
                    let points = split.map_or(points, |q| vec![q]);
                    params["points"] = Value::Array(points.iter().map(|q| json!([q.x, q.y])).collect());
                }
                if erase || split.is_some() {
                    params["tolerance"] = json!(line_tolerance(cx));
                }
                if split.is_some() {
                    params["splitStroke"] = json!(true);
                }
                if !self.opts.open_filled_as_closed {
                    params["openFilledAsClosed"] = json!(false);
                }
                if self.opts.swatches {
                    params["pickColorFrom"] = json!("swatches");
                }
                // The gesture builds something: the reason the last one built nothing goes.
                let mut acts: Vec<Action> = std::mem::take(&mut self.diagnosed).then(|| Action::Status(String::new())).into_iter().collect();
                // A large selection's merge is computed on another thread; `poll` applies it.
                if !self.start_merge(cx, &params) {
                    acts.push(Action::Exec("shapeBuilder.merge".into(), params));
                }
                acts
            }
            PointerKind::Up if std::mem::take(&mut self.empty_press) => {
                self.diagnosed = true;
                vec![Action::Status(SELECT_PATHS.into())]
            }
            _ => vec![],
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = vec![];
        // While a merge is being computed, what its gesture touched stays highlighted.
        let map = self.merging.as_ref().map_or(&self.cache.map, |m| &m.map);
        // The mode of the gesture being merged, else the drag's or the hover's.
        let alt = self.merging.as_ref().filter(|_| !self.dragging).map_or(self.alt, |m| m.params["erase"] == json!(true));
        let color = if alt { HIGHLIGHT_RED } else { HATCH };
        let touched = if self.dragging { Some(&self.touched) } else { self.merging.as_ref().map(|m| &m.touched) };
        let limited = map.gaps_limited();
        let show: Vec<Hit> = if limited {
            vec![]
        } else if let Some(t) = touched {
            let regions = t.regions.iter().map(|&i| Hit::Region(i));
            regions.chain(t.lines.iter().map(|&i| Hit::Line(i))).chain(map.erased_edges(t).into_iter().map(Hit::Edge)).collect()
        } else {
            self.hover.into_iter().filter(|_| self.map_current(cx)).collect()
        };
        for hit in show {
            match hit {
                // Highlight Fill off: merge mode leaves the regions as they are.
                Hit::Region(_) if !alt && !self.opts.highlight_fill => {}
                Hit::Region(i) => {
                    if let Some((_, bp, _)) = map.regions.get(i) {
                        out.push(Overlay::Path { path: hatch(bp, cx.tol(4.0)), color, width: 1.0, dashed: false });
                        out.push(Overlay::Path { path: bp.clone(), color, width: 1.0, dashed: false });
                    }
                }
                Hit::Line(i) | Hit::Edge(i) => {
                    let pieces = if matches!(hit, Hit::Line(_)) { &map.lines } else { &map.edges };
                    if let Some((l, _)) = pieces.get(i) {
                        out.push(Overlay::Path { path: l.path.to_bezpath(), color: HIGHLIGHT_RED, width: 3.0, dashed: false });
                    }
                }
            }
        }
        if self.dragging
            && let Some((a, b)) = self.marquee.filter(|(a, b)| a != b)
        {
            out.push(Overlay::Marquee(Rect::from_points(a, b)));
        }
        if self.dragging && self.points.len() > 1 {
            let mut bp = BezPath::new();
            bp.move_to(self.points[0]);
            for q in &self.points[1..] {
                bp.line_to(*q);
            }
            out.push(Overlay::Path { path: bp, color, width: 1.0, dashed: false });
        }
        if self.opts.swatches && self.opts.cursor_swatch_preview && !self.dragging {
            out.extend(self.swatch_chips(cx));
        }
        // Highlight Stroke When Editable draws the stroke a click would split.
        if let Some(run) = self.stroke.as_ref().filter(|_| self.opts.highlight_stroke && !self.dragging && !limited && self.map_current(cx)) {
            let mut path = BezPath::new();
            run.to_bezpath_into(&mut path);
            out.push(Overlay::Path { path, color: self.opts.stroke_color, width: 3.0, dashed: false });
        }
        if !self.dragging && !self.editing() && self.refused(cx) {
            out.extend(self.at.map(|at| gaps_limited_tip(cx, at)));
        }
        out
    }

    fn cursor(&self, cx: &ToolContext, _p: Point, m: Mods) -> Cursor {
        // A drag keeps the mode it started in; hovering follows the key.
        let erase = if self.dragging { self.alt } else { m.alt };
        if self.editing() {
            // The merge of the last gesture, or the map it waits for, is being computed.
            Cursor::Busy
        } else if self.refused(cx) {
            Cursor::NotAllowed
        } else if erase {
            Cursor::ShapeBuilderErase
        } else if self.stroke.is_some() && !self.dragging && self.map_current(cx) {
            // Over a stroke a click splits.
            Cursor::Scissors
        } else {
            Cursor::ShapeBuilder
        }
    }

    fn busy(&self) -> bool {
        self.dragging
    }

    fn waiting(&self) -> bool {
        self.cache.waiting() || self.merging.is_some() || self.deferred.is_some()
    }

    fn editing(&self) -> bool {
        self.merging.is_some() || self.deferred_released()
    }

    fn finish_edit(&mut self, cx: &ToolContext) -> Vec<Action> {
        let mut acts = self.replay_deferred(cx, true);
        acts.extend(self.poll_merge(cx, true));
        acts
    }

    /// Escape drops the merge being computed, or the released gesture that waits for the map. The map
    /// itself goes on being built for the next gesture.
    fn cancel_edit(&mut self) -> bool {
        let canceled = self.editing();
        if canceled {
            self.merging = None;
            self.deferred = None;
            (self.hover, self.stroke) = (None, None);
        }
        canceled
    }

    /// Choosing another tool or another document applies the merge being computed first.
    fn deactivate(&mut self, cx: &ToolContext) -> Vec<Action> {
        self.empty_press = false;
        self.finish_edit(cx)
    }

    /// The pointer hovers nothing for the tool: its highlight, the stroke a click would split and
    /// the cursor swatch preview go, and a map that arrives afterwards highlights nothing.
    fn hover_ended(&mut self, _cx: &ToolContext) {
        self.hover = None;
        self.stroke = None;
        self.at = None;
    }

    fn poll(&mut self, cx: &ToolContext, wait: bool) -> Vec<Action> {
        let mut acts = self.poll_merge(cx, wait);
        if !acts.is_empty() || self.dragging {
            return acts;
        }
        // The map that arrives may be for an earlier revision; the hover then starts the current
        // one's, which `wait` waits for too.
        while self.cache.waiting() {
            self.cache.settle(wait);
            if let Some(p) = self.at {
                self.hover_at(cx, p);
            }
            if !wait {
                break;
            }
        }
        // A gesture made while the map was being built goes on once it is there.
        acts.extend(self.replay_deferred(cx, wait));
        acts
    }

    fn shape_builder_map(&self) -> Option<(Arc<BuilderMap>, f64)> {
        self.cache.key.is_some().then(|| (Arc::clone(&self.cache.map), self.cache.gap))
    }

    fn shape_builder_merge(&self) -> Option<Arc<PreparedMerge>> {
        self.prepared.clone()
    }

    /// With Pick Color From Color Swatches, the Left and Right arrow keys pick the color swatch
    /// before or after the current fill. Escape during a drag cancels it: the release after it
    /// merges and deletes nothing, and Escape while a press with nothing selected is held keeps its
    /// release from showing a status. Escape while a merge is being computed cancels the merge
    /// ([`Tool::cancel_edit`]).
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        (self.opts.swatches && !self.dragging && matches!(key, ToolKey::Left | ToolKey::Right))
            || ((self.dragging || self.empty_press || self.editing()) && key == ToolKey::Escape)
    }

    /// The arrows pick swatches only without modifiers; Shift, Alt and Cmd/Ctrl arrows keep their
    /// shortcuts.
    fn claims_key_with(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> bool {
        self.claims_key(cx, key) && (key == ToolKey::Escape || plain(mods))
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        // While a merge is being computed, the arrows leave the current fill it takes as it was.
        if !self.claims_key_with(cx, key, mods) || self.editing() {
            return vec![];
        }
        if key == ToolKey::Escape {
            self.dragging = false;
            self.empty_press = false;
            self.points.clear();
            self.touched = Touched::default();
            // A gesture recorded while the map is being built is canceled with it.
            self.deferred = None;
            (self.marquee, self.hover, self.stroke, self.far) = (None, None, None, false);
            return vec![];
        }
        let Some((i, name)) = pick_swatch(cx.doc, &cx.paint.fill, self.picked, key == ToolKey::Right) else {
            return vec![];
        };
        self.picked = Some(i);
        // The current fill only (no `ids`): the selected art keeps its own.
        vec![Action::Exec("paint.setFill".into(), json!({ "swatch": name, "ids": [] }))]
    }

    fn options(&self) -> Value {
        let o = &self.opts;
        let [r, g, b] = o.stroke_color;
        json!({
            "openFilledAsClosed": o.open_filled_as_closed,
            "pickColorFrom": if o.swatches { "swatches" } else { "artwork" },
            "cursorSwatchPreview": o.cursor_swatch_preview,
            "selection": if o.straight_line { "straightLine" } else { "freeform" },
            "highlightFill": o.highlight_fill,
            "gapDetection": o.gap_detection,
            "gapLength": o.gap_length,
            "clickStrokeSplitsPath": o.click_stroke_splits,
            "highlightStroke": o.highlight_stroke,
            "highlightColor": format!("#{r:02x}{g:02x}{b:02x}"),
        })
    }

    fn set_option(&mut self, key: &str, v: &Value) {
        let o = &mut self.opts;
        match key {
            "openFilledAsClosed" => o.open_filled_as_closed = v.as_bool().unwrap_or(o.open_filled_as_closed),
            "pickColorFrom" => o.swatches = v.as_str().map_or(o.swatches, |s| s == "swatches"),
            "cursorSwatchPreview" => o.cursor_swatch_preview = v.as_bool().unwrap_or(o.cursor_swatch_preview),
            "selection" => o.straight_line = v.as_str().map_or(o.straight_line, |s| s == "straightLine"),
            "highlightFill" => o.highlight_fill = v.as_bool().unwrap_or(o.highlight_fill),
            "gapDetection" => o.gap_detection = v.as_bool().unwrap_or(o.gap_detection),
            "gapLength" => {
                if let Some(n) = v.as_f64().filter(|n| n.is_finite()) {
                    o.gap_length = n.clamp(0.0, SHAPE_BUILDER_MAX_GAP);
                }
            }
            "clickStrokeSplitsPath" => o.click_stroke_splits = v.as_bool().unwrap_or(o.click_stroke_splits),
            "highlightStroke" => o.highlight_stroke = v.as_bool().unwrap_or(o.highlight_stroke),
            "highlightColor" => o.stroke_color = lp_color(v).unwrap_or(o.stroke_color),
            _ => {}
        }
        self.stroke = None;
        self.cache.clear();
        self.cache.gap = self.gap();
    }
    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        check_builder_options(self.id(), &serde_json::Map::from_iter([(key.to_string(), v.clone())]))
    }
}

/// Why `tool.setOption` cannot give the builder-family tool `tool` the options `values`, checked
/// before any of them is set. For `shapeBuilder`: an option the tool does not have, a switch that
/// is not true or false, a `pickColorFrom` other than `artwork` or `swatches`, a `selection` other
/// than `freeform` or `straightLine`, a `highlightColor` that is not an RGB color without an alpha
/// part and a `gapLength` that is not a finite number are errors. A finite gap length out of 0 to
/// [`SHAPE_BUILDER_MAX_GAP`] is not an error: the tool clamps it. `fillArea` takes only
/// `gapDetection`, `gapLength` and `openFilledAsClosed`, checked the same way. The Live Paint tools
/// are checked by [`check_live_paint_options`]; Ok for every other tool. Saved settings go to the
/// tools' `set_option` instead, which skips a value it cannot read.
pub fn check_builder_options(tool: &str, values: &serde_json::Map<String, Value>) -> Result<(), String> {
    if tool == "fillArea" {
        if let Some(key) = values.keys().find(|k| !matches!(k.as_str(), "gapDetection" | "gapLength" | "openFilledAsClosed")) {
            return Err(format!("unknown Fill Area option `{key}`"));
        }
    } else if tool != "shapeBuilder" {
        return check_live_paint_options(tool, values);
    }
    let one_of = |key: &str, v: &Value, names: &[&str]| {
        (!v.as_str().is_some_and(|s| names.contains(&s))).then(|| format!("`{key}` must be one of {}", names.join(", ")))
    };
    for (key, v) in values {
        let error = match key.as_str() {
            "openFilledAsClosed" | "cursorSwatchPreview" | "highlightFill" | "gapDetection" | "clickStrokeSplitsPath" | "highlightStroke" => {
                (!v.is_boolean()).then(|| format!("`{key}` must be true or false"))
            }
            "pickColorFrom" => one_of(key, v, &["artwork", "swatches"]),
            "selection" => one_of(key, v, &["freeform", "straightLine"]),
            "gapLength" => (!v.as_f64().is_some_and(f64::is_finite)).then(|| format!("`{key}` must be a number")),
            "highlightColor" => (!lp_rgb_color(v)).then(|| format!("`{key}` must be a #rrggbb color or a layer color name")),
            _ => Some(format!("unknown Shape Builder option `{key}`")),
        };
        if let Some(e) = error {
            return Err(e);
        }
    }
    Ok(())
}

/// Create a builder-family tool by id (None = not one of ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    Some(match id {
        "shapeBuilder" => Box::new(ShapeBuilderTool::default()),
        "livePaintBucket" => Box::new(LivePaintBucketTool::default()),
        "livePaintSelection" => Box::new(LivePaintSelectionTool::default()),
        "fillArea" => Box::new(FillAreaTool::new()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
