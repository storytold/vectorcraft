//! Path Length: how long the selected paths are together, and `object.setLength`, which scales the
//! selection to a length.
//!
//! The length is the one Document Info › Objects lists as Path Length: the outline length of every
//! path in the objects, a compound path's pieces and the paths of groups, blends, envelopes and
//! repeats included, whether they show or not, and guides left out. Strokes and effects do not count.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

use serde_json::{Value, json};
use vectorcraft_doc::hit::{HeldKeys, drawn_transforms};
use vectorcraft_doc::{AnchorRef, AngledGuides, Document, Node, NodeId, NodeKind, Scaling, SegmentRef, Selection, TransformedMasks};

use super::pixelgrid::{in_aligned_compound, keep_compound_aligned_drawn, snap_crossing};
use super::transform::{
    TRANSFORM_SWITCHES, about, angled_guides, apply_checked_transform, check_origin, guide_options, is_translation, objects_origin, scaling_options,
    transform_node_in_frame, transform_selected_guides, transforms_ruler_guides,
};
use super::{Affine, Point, Result, Session, Vec2, bad, bool_or, check_switches, duplicate_beside, f64_req, selected_roots_to_transform};
use crate::DocState;
use crate::cmd::oncanvas::{is_drawn, stored_transform_in};
use crate::sanity::{doc_sane, objects_in_range};
use crate::session::finish_snap_candidate;

const C: &str = "object.setLength";

/// The shortest length `object.setLength` takes, in points.
const SHORTEST: f64 = 0.01;

/// The measurement budget for each search phase, before and after looking for snap intervals.
/// Up to two endpoints are measured for each of the [`NEAR_JUMP`] snap intervals.
const MOST_SCALES: usize = 120;

/// The part of a scale at which a range of scales counts as closed: a length that still differs
/// from one end to the other jumps there.
const CLOSED: f64 = 1e-9;

/// The target number of crossings in the window and the most snap intervals measured.
const NEAR_JUMP: usize = 400;

const NO_SELECTION: &str = "nothing selected";
const NO_PATH: &str = "the selection has no path to measure";
const SOME_POINTS: &str = "only some points of a path are selected: select the whole path to set its length";
const UNREACHABLE: &str =
    "found no scale that gives the selected paths that length: edges aligned to the pixel grid stay on it, and art stays inside the drawing area";

/// The outline length of the paths in `roots` and the objects they hold, in points: see the module's
/// description. A path that `roots` reach twice, as a selected group and its selected member do,
/// counts once.
pub(crate) fn paths_length<'a>(roots: impl IntoIterator<Item = &'a Node>) -> f64 {
    let mut seen: HashSet<*const Node> = HashSet::new();
    let mut length = 0.0;
    let mut stack: Vec<&Node> = vec![];
    for root in roots {
        stack.push(root);
        while let Some(n) = stack.pop() {
            if !seen.insert(std::ptr::from_ref(n)) {
                continue;
            }
            if let NodeKind::Path { path, guide: false, .. } = &n.kind {
                let l = path.length();
                if l.is_finite() {
                    length += l;
                }
            }
            if let Some(children) = n.children() {
                stack.extend(children.iter().rev().map(|c| &**c));
            }
        }
    }
    length
}

/// Whether Direct Selection picked part of a path or of another object: some of its anchor points,
/// or some of its segments.
fn picks_part(st: &DocState) -> bool {
    let sel = &st.selection;
    if sel.anchors.is_empty() && sel.segments.is_empty() {
        return false;
    }
    let paths = st.doc.index_paths(sel.anchors.keys().chain(sel.segments.keys()).copied());
    let node = |id: &NodeId| paths.get(id).and_then(|at| st.doc.node_at(at));
    let some_anchors = sel
        .anchors
        .iter()
        .filter_map(|(id, picked)| Some((node(id)?, picked)))
        .any(|(n, picked)| n.anchor_path().is_none_or(|path| path.anchors().any(|(si, ai, _)| !picked.contains(&(si, ai)))));
    some_anchors
        || sel.segments.iter().filter_map(|(id, picked)| Some((node(id)?, picked))).any(|(n, picked)| {
            n.anchor_path().is_none_or(|path| {
                path.subpaths.iter().enumerate().any(|(si, sub)| (0..sub.segment_count()).any(|segment| !picked.contains(&(si, segment))))
            })
        })
}

/// What [`Session::selection_path_length`] last read, with the document version and the selection it
/// belongs to. The document is held weakly, so its address is not reused while this is kept, and an
/// edit in place moves it.
struct Reading {
    doc: Weak<Document>,
    objects: Vec<NodeId>,
    anchors: BTreeMap<NodeId, BTreeSet<AnchorRef>>,
    segments: BTreeMap<NodeId, BTreeSet<SegmentRef>>,
    length: std::result::Result<f64, &'static str>,
}

impl Reading {
    fn is_of(&self, st: &DocState) -> bool {
        let sel = &st.selection;
        self.doc.as_ptr() == Arc::as_ptr(&st.doc) && self.objects == sel.objects && self.anchors == sel.anchors && self.segments == sel.segments
    }
}

// Not carried: one call sets it and reads it, on one thread.
thread_local! {
    static READING: RefCell<Option<Reading>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many times [`Session::selection_path_length`] measured the paths on this thread.
    static MEASURED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times [`Session::selection_path_length`] has measured the paths on this thread.
#[cfg(test)]
pub(crate) fn lengths_measured() -> u64 {
    MEASURED.get()
}

/// The length of the paths in `roots`, the selected objects of `st`, or why `object.setLength` cannot set it.
fn measure(st: &DocState, roots: &[NodeId]) -> std::result::Result<f64, &'static str> {
    if st.selection.is_empty() {
        return Err(NO_SELECTION);
    }
    if picks_part(st) {
        return Err(SOME_POINTS);
    }
    let length = objects_length(&st.doc, roots);
    if length > 0.0 { Ok(length) } else { Err(NO_PATH) }
}

fn objects_length(doc: &Document, ids: &[NodeId]) -> f64 {
    let paths = doc.index_paths(ids.iter().copied());
    paths_length(ids.iter().filter_map(|id| paths.get(id)).filter_map(|at| doc.node_at(at)))
}

impl Session {
    /// The length of the selected paths together, in points, or why `object.setLength` cannot set it.
    /// A selected layer adds nothing. Only the last reading is kept, for its document version and selection.
    pub fn selection_path_length(&self) -> std::result::Result<f64, String> {
        let st = self.active().ok_or("no document open")?;
        let roots = || selected_roots_to_transform(self).map_err(|e| e.to_string());
        if st.selection.symbol_part.is_some() {
            roots()?;
        }
        let kept = READING.with_borrow(|kept| kept.as_ref().filter(|k| k.is_of(st)).map(|k| k.length));
        if let Some(length) = kept {
            return length.map_err(str::to_string);
        }
        #[cfg(test)]
        MEASURED.set(MEASURED.get() + 1);
        let length = measure(st, &roots()?);
        let sel = &st.selection;
        let (objects, anchors, segments) = (sel.objects.clone(), sel.anchors.clone(), sel.segments.clone());
        READING.set(Some(Reading { doc: Arc::downgrade(&st.doc), objects, anchors, segments, length }));
        length.map_err(str::to_string)
    }
}

/// How far a length may be from the one asked for and still count as it, in points.
fn tolerance(length: f64) -> f64 {
    (length * 1e-6).max(1e-5)
}

fn is_length(measured: f64, wanted: f64) -> bool {
    (measured - wanted).abs() <= tolerance(wanted)
}

/// The scale at which `measure` gives the length `wanted`, starting from `first`: the scale itself
/// for art whose outline grows with it. Live corners that keep their radius and edges that snap to
/// the pixel grid grow by another amount, so the scale is then searched for between one that gives
/// less and one that gives more; one whose art leaves the drawing area measures as infinitely long.
/// Where the length jumps past `wanted`, give `near` the jump's scale and search the intervals it lists.
/// Edges that snap can make an outline shorter at a larger scale.
fn scale_for(wanted: f64, first: f64, near: impl FnOnce(f64) -> Vec<(f64, f64)>, mut measure: impl FnMut(f64) -> Result<f64>) -> Result<Option<f64>> {
    let mut short = (0.0, 0.0);
    let mut long = None;
    let mut budget = MOST_SCALES;
    if let Some(scale) = search_scales(wanted, first, &mut short, &mut long, &mut budget, &mut measure)? {
        return Ok(Some(scale));
    }
    let Some((at, _)) = long else { return Ok(None) };
    let mut budget = MOST_SCALES;
    for (low, high) in near(at).into_iter().take(NEAR_JUMP) {
        let below = measure(low)?;
        let above = measure(high)?;
        if is_length(below, wanted) {
            return Ok(Some(low));
        }
        if is_length(above, wanted) {
            return Ok(Some(high));
        }
        if below < wanted && above > wanted {
            let mut short = (low, below);
            let mut long = Some((high, above));
            if let Some(scale) = search_scales(wanted, low.midpoint(high), &mut short, &mut long, &mut budget, &mut measure)? {
                return Ok(Some(scale));
            }
        }
    }
    Ok(None)
}

/// The scale from `scale` on that gives the length `wanted`, between `short` and `long`, the scales
/// with the nearest lengths below and above it so far. Both move closer with each scale measured:
/// with no `long` yet the scale doubles, and then interpolation and halving take turns. `None` when
/// the range closes on a jump or `budget` runs out.
fn search_scales(
    wanted: f64,
    mut scale: f64,
    short: &mut (f64, f64),
    long: &mut Option<(f64, f64)>,
    budget: &mut usize,
    measure: &mut impl FnMut(f64) -> Result<f64>,
) -> Result<Option<f64>> {
    for tried in 0..*budget {
        if !scale.is_finite() || scale <= short.0 || long.is_some_and(|(at, _)| scale >= at || at - short.0 <= at * CLOSED) {
            break;
        }
        *budget -= 1;
        let length = measure(scale)?;
        if is_length(length, wanted) {
            return Ok(Some(scale));
        }
        if length < wanted {
            *short = (scale, length);
        } else {
            *long = Some((scale, length));
        }
        scale = match *long {
            None => scale * 2.0,
            Some((at, length)) if tried % 2 == 0 && length.is_finite() => {
                let next = short.0 + (at - short.0) * ((wanted - short.1) / (length - short.1));
                if next > short.0 && next < at { next } else { short.0.midpoint(at) }
            }
            Some((at, _)) => short.0.midpoint(at),
        };
    }
    Ok(None)
}

/// The document `object.setLength` will change, for measuring the paths at a scale as the edit leaves them.
struct Trial<'a> {
    st: &'a DocState,
    /// The document with the copies when copies scale, and the selection the edit leaves.
    doc: Arc<Document>,
    selection: Selection,
    /// What the selected ruler guides become when they are turned; `None` when none scale with the objects.
    guides: Option<AngledGuides>,
    /// The objects that scale, with their places in `doc` and the transform a blend draws each one with.
    objects: Vec<(NodeId, Vec<usize>, Affine)>,
    held_keys: HeldKeys,
    copied_keys: Option<HeldKeys>,
    origin: Point,
    scaling: Scaling,
}

impl<'a> Trial<'a> {
    fn new(s: &'a Session, p: &Value, ids: &[NodeId], origin: Point) -> Result<Self> {
        let st = s.doc()?;
        let (mut doc, mut selection) = (st.doc.clone(), st.selection.clone());
        let guides = (transforms_ruler_guides(p) && !selection.guides.is_empty()).then(|| {
            let (turn_box, guide_lines) = guide_options(s, p);
            angled_guides(turn_box, guide_lines)
        });
        let drawn = is_drawn(p);
        let frames: HashMap<NodeId, Affine> = if drawn { drawn_transforms(&doc, ids.iter().copied()).into_iter().collect() } else { HashMap::new() };
        let held_keys = HeldKeys::of(&doc, ids.iter().copied().filter(|_| drawn));
        let mut copied_keys = None;
        let scaled = if bool_or(p, "copy", false) {
            let d = Arc::make_mut(&mut doc);
            let copies = duplicate_beside(d, &mut selection, ids, Affine::IDENTITY, false)?;
            if guides.is_some() {
                let guide_copies: Vec<_> = st.selection.guides.iter().filter_map(|&id| d.ruler_guide(id)).collect();
                selection.guides = guide_copies.iter().map(|g| d.add_ruler_guide(g)).collect();
            }
            if !held_keys.is_empty() {
                let pairs: Vec<_> = ids.iter().copied().zip(copies.iter().copied()).collect();
                copied_keys = Some(HeldKeys::of(&st.doc, ids.iter().copied()).of_copies(&pairs));
            }
            copies
        } else {
            ids.to_vec()
        };
        let mut places = doc.index_paths(scaled.iter().copied());
        let frame = |id| frames.get(id).copied().unwrap_or(Affine::IDENTITY);
        let objects = ids.iter().zip(scaled).filter_map(|(from, id)| Some((id, places.remove(&id)?, frame(from)))).collect();
        Ok(Self { st, doc, selection, guides, objects, held_keys, copied_keys, origin, scaling: scaling_options(s, p) })
    }

    /// How far each anchor of the pixel-aligned paths is from the origin along x and along y, with
    /// the origin's coordinate on that axis, each once, and the number of segments on those paths.
    fn aligned_offsets(&self) -> (Vec<(f64, f64)>, usize) {
        let mut offsets = vec![];
        let mut segments = 0;
        for (_, at, frame) in &self.objects {
            let Some(root) = self.doc.node_at(at) else { continue };
            let mut stack = vec![(root, in_aligned_compound(&self.doc, at))];
            while let Some((n, inside)) = stack.pop() {
                let aligned = n.extras().pixel_aligned;
                if let NodeKind::Path { path, guide: false, .. } = &n.kind
                    && (aligned || inside)
                {
                    segments += path.subpaths.iter().map(|sub| sub.segment_count()).sum::<usize>();
                    for (_, _, a) in path.anchors() {
                        let p = *frame * a.p;
                        offsets.extend([(p.x - self.origin.x, self.origin.x), (p.y - self.origin.y, self.origin.y)]);
                    }
                }
                let inside = aligned && matches!(n.kind, NodeKind::Compound { .. });
                stack.extend(n.children().into_iter().flatten().map(|c| (&**c, inside)));
            }
        }
        offsets.retain(|(d, _)| d.abs() > 1e-9);
        offsets.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        offsets.dedup();
        (offsets, segments)
    }

    /// Scale intervals between pixel-grid crossings near `at`, nearest first. `current` is the
    /// length at scale 1. Edges snap to whole or half points, so the window includes crossings at
    /// each half point. The window targets about [`NEAR_JUMP`] crossings, and the search checks at
    /// most that many intervals, nearest the jump first. A length that only occurs in a farther
    /// interval is missed.
    /// The intervals do not split where a stroke's rounded weight changes the grid its edges snap to.
    /// A scale that takes art outside the drawing area always sends the search to smaller scales.
    /// The command refuses a length missed for either reason and leaves the document unchanged.
    fn snapped_intervals(&self, at: f64, current: f64) -> Vec<(f64, f64)> {
        let (offsets, segments) = self.aligned_offsets();
        // Allow 2 pt of length change per aligned segment. The smooth length grows by at least
        // `current` per unit of scale, and the jump and the solution can stray in opposite directions.
        let stray = 2.0 * segments as f64;
        let reach = 2.0 * stray / current;
        let crossings: f64 = offsets.iter().map(|(d, _)| 4.0 * d.abs() * reach).sum();
        let reach = reach * ((NEAR_JUMP as f64) / crossings).min(1.0);
        let (low, high) = ((at - reach).max(0.0), at + reach);
        if offsets.is_empty() || !high.is_finite() || low >= high {
            return vec![];
        }
        let mut ends = vec![low, high];
        for (d, origin) in offsets {
            let (a, b) = (2.0 * (origin + low * d), 2.0 * (origin + high * d));
            // Include the neighboring indices because snapping shifts the crossings slightly.
            let (start, end) = (a.min(b).floor(), a.max(b).ceil());
            for step in 0..=NEAR_JUMP + 2 {
                let half = start + step as f64;
                if half > end {
                    break;
                }
                let scale = (snap_crossing(half) - origin) / d;
                if scale > low && scale < high {
                    ends.push(scale);
                }
            }
        }
        ends.sort_by(f64::total_cmp);
        let mut intervals: Vec<_> = ends
            .windows(2)
            .filter_map(|w| {
                // Move inside each crossing to allow for rounding during the transform.
                let inset = (w[1] - w[0]) * 1e-7;
                let low = (w[0] + inset).max(w[0].next_up());
                let high = (w[1] - inset).min(w[1].next_down());
                (low < high).then_some((low, high))
            })
            .collect();
        let distance = |&(low, high): &(f64, f64)| (low - at).max(at - high).max(0.0);
        intervals.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
        intervals
    }

    /// Whether the scaled objects stay in the drawing area, as the edit requires of them.
    fn in_range(&self, doc: &Document) -> bool {
        let ids: Vec<NodeId> = self.objects.iter().map(|(id, ..)| *id).collect();
        objects_in_range(doc, &ids)
    }

    /// The length of the paths scaled by `scale`, with the pixel grid and the art that the edit
    /// rebuilds taken in; infinite when they leave the drawing area.
    fn length(&self, scale: f64) -> Result<f64> {
        let xf = about(self.origin, Affine::scale(scale));
        let mut after = self.doc.clone();
        let doc = Arc::make_mut(&mut after);
        let mut masks = TransformedMasks::default();
        for (_, at, frame) in &self.objects {
            if let Some(n) = doc.node_mut_at(at) {
                transform_node_in_frame(n, stored_transform_in(*frame, xf), xf, *frame, self.scaling, true, &mut masks);
            }
        }
        if let Some(keys) = &self.copied_keys {
            keys.hold(doc);
        }
        for (id, at, frame) in &self.objects {
            if in_aligned_compound(doc, at) {
                keep_compound_aligned_drawn(doc, *id, self.scaling, *frame, &mut masks);
            }
        }
        let mut selection = self.selection.clone();
        if let Some(angled) = self.guides {
            let c = xf.as_coeffs();
            let delta = is_translation(xf).then(|| Vec2::new(c[4], c[5]));
            transform_selected_guides(doc, &mut selection, xf, angled, delta);
        }
        if !finish_snap_candidate(self.st, &mut after, &mut selection, None, Some(&self.held_keys))?
            || !self.in_range(&after)
            || (self.guides.is_some() && !doc_sane(&after, &selection))
        {
            return Ok(f64::INFINITY);
        }
        Ok(paths_length(self.objects.iter().filter_map(|(id, at, _)| after.node_at(at).filter(|node| node.id == *id).or_else(|| after.node(*id)))))
    }
}

/// `object.setLength` scales whole objects to within one millionth of the requested length or
/// 0.00001 pt, whichever is greater. A selected layer adds no length and stays in place.
/// Without `origin`, the center of the box including selected ruler guides that scale with the objects stays in place.
/// With `corners` false, absolute radii stay and relative radii scale with the shape.
/// With `copy`, even an already-matching length makes copies and adds an undo step.
/// A path with all its points picked scales and becomes selected as a whole object.
/// A Repeater scales whole, whatever `repeaterResizeChangesCount` is: a resize of its boundary alone
/// would leave the paths it repeats as long as they were.
pub(super) fn set_length(s: &mut Session, p: &Value) -> Result<Value> {
    for key in ["objects", "typeAreas", "repeaterExtent", "repeaterExtentDefault"] {
        if p.get(key).is_some() {
            return Err(bad(C, format!("unknown parameter `{key}`")));
        }
    }
    let wanted = f64_req(p, "length", C)?;
    if !wanted.is_finite() || wanted < SHORTEST {
        return Err(bad(C, format!("`length` must be {SHORTEST} pt or more")));
    }
    check_switches(p, &TRANSFORM_SWITCHES, C)?;
    check_origin(p, C)?;
    let ids = selected_roots_to_transform(s)?;
    let current = s.selection_path_length().map_err(|why| bad(C, why))?;
    let copy = bool_or(p, "copy", false);
    if !copy && (current - wanted).abs() <= (wanted * 1e-9).max(1e-5) {
        return Ok(json!({ "ids": ids.iter().map(|id| id.0).collect::<Vec<_>>(), "length": current }));
    }
    // Picked points would count as dragged by hand, which detaches a connector from the objects it joins.
    let (selection, now) = (s.doc()?.selection.clone(), Arc::as_ptr(&s.doc()?.doc));
    s.doc_mut()?.selection.clear_path_picks();
    let reply = scale_to_length(s, p, ids, current, wanted);
    let st = s.doc_mut()?;
    if reply.is_err() {
        st.selection = selection;
    } else if !(selection.anchors.is_empty() && selection.segments.is_empty())
        && let Some(step) = st.history.undo.last_mut()
        && Arc::as_ptr(&step.doc) == now
    {
        // Undo brings the picked points back.
        step.selection = Arc::new(selection);
    }
    reply
}

/// [`set_length`] for the whole objects `ids`, `current` points long together.
fn scale_to_length(s: &mut Session, p: &Value, ids: Vec<NodeId>, current: f64, wanted: f64) -> Result<Value> {
    let origin = objects_origin(s, p, &ids)?;
    let scale = {
        let trial = Trial::new(s, p, &ids, origin)?;
        let near = |at| trial.snapped_intervals(at, current);
        scale_for(wanted, wanted / current, near, |scale| trial.length(scale))?.ok_or_else(|| bad(C, UNREACHABLE))?
    };
    let measured = Cell::new(0.0);
    let check = |doc: &Document, targets: &[NodeId]| {
        let length = objects_length(doc, targets);
        if !is_length(length, wanted) {
            return Err(bad(C, UNREACHABLE));
        }
        measured.set(length);
        Ok(())
    };
    let mut whole = p.clone();
    whole["repeaterExtent"] = json!(false);
    let mut reply = apply_checked_transform(s, "Set Length", ids, about(origin, Affine::scale(scale)), &whole, &check)?;
    reply["length"] = json!(measured.get());
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`scale_for`] with how many lengths it measured, for art without edges that snap.
    fn found(wanted: f64, first: f64, length: impl Fn(f64) -> f64) -> (Option<f64>, usize) {
        let mut measured = 0;
        let near = |_| vec![];
        let scale = scale_for(wanted, first, near, |scale| {
            measured += 1;
            Ok(length(scale))
        });
        (scale.unwrap(), measured)
    }

    #[test]
    fn an_outline_that_grows_with_the_scale_is_measured_once() {
        assert_eq!(found(300.0, 3.0, |scale| 100.0 * scale), (Some(3.0), 1));
    }

    /// The first scale gives too much or too little, and the search meets a bend or a jump on the way.
    #[test]
    fn a_length_that_grows_unevenly_is_found_from_either_side() {
        let bent = |scale: f64| if scale < 1.0 { 80.0 * scale } else { 80.0 + 100.0 * (scale - 1.0) };
        let steps = |scale: f64| 40.0 * scale.round();
        for (wanted, first) in [(60.0, 3.0), (60.0, 0.1), (180.0, 9.0), (180.0, 0.1)] {
            let (scale, _) = found(wanted, first, bent);
            assert!(is_length(bent(scale.unwrap()), wanted), "{wanted} from {first}: {scale:?}");
        }
        let (scale, _) = found(120.0, 9.0, steps);
        assert_eq!(steps(scale.unwrap()), 120.0);
    }

    #[test]
    fn a_length_no_scale_gives_is_not_found() {
        assert_eq!(found(100.0, 2.5, |scale| 40.0 * scale.round()).0, None, "between two steps");
        assert_eq!(found(100.0, 2.0, |scale| scale.min(50.0)).0, None, "longer than any scale gives");
        assert_eq!(found(1.0, f64::INFINITY, |_| 0.0), (None, 0), "paths without a length");
    }

    #[test]
    fn a_length_inside_a_snap_interval_is_found() {
        let length = |scale: f64| if (0.5..1.0).contains(&scale) { 20.0 + scale } else { 10.0 * scale };
        let near = |_| vec![(0.51, 0.9), (1.0, 1.9)];
        let scale = scale_for(12.0, 0.75, near, |scale| Ok(length(scale))).unwrap().unwrap();
        assert!(is_length(length(scale), 12.0), "{scale}");
    }

    /// The first scale takes the art out of the drawing area, and a smaller one gives the length.
    #[test]
    fn a_scale_past_the_drawing_area_is_followed_by_smaller_ones() {
        let length = |scale: f64| if scale <= 2.0 { 300.0 * scale - 100.0 } else { f64::INFINITY };
        let (scale, _) = found(350.0, 3.5, length);
        assert!(is_length(length(scale.unwrap()), 350.0), "{scale:?}");
        assert_eq!(found(600.0, 6.0, length).0, None, "no scale inside the area is large enough");
    }
}
