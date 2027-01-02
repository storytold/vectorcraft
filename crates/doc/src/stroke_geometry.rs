//! Stroke geometry shared by the canvas, the PDF/SVG exporters and Outline Stroke, so every
//! consumer paints the same shapes:
//!
//! - [`stroke_pieces`]: the centre line (trimmed under the arrowheads) and the arrowheads as
//!   filled outlines (hollow kinds are rings), placed by [`ArrowAlign`](crate::ArrowAlign);
//! - [`dash`]: the dash pattern, exact or fitted to corners and path ends; zero-length dashes
//!   become [`Dot`]s that a round or projecting cap turns into discs or squares ([`dot_outline`]);
//! - [`expand`]: constant-width strokes, whose parts add up where they overlap;
//! - [`width_outline`]: variable-width (profile) strokes, with the stroke's joins at corners;
//! - [`line_outline`]: the line part of a stroke as one filled outline (profile, dashes, dots,
//!   caps and joins);
//! - [`for_writer`] and [`outline_region`]: strokes for the SVG/PDF writers and Outline Stroke.
//!   An Outline Stroke body that exceeds the union limit retries with its lobes, with a
//!   fallback report for commands that bake the outline;
//! - [`outside_clip`]: the clip of an outside stroke, for file formats without masks;
//! - [`enlarged_for_writer`]: a stroke shown larger than its own space, outlined at about the size
//!   it is shown at;
//! - [`gradient_slices`] and [`gradient_meshes`]: gradients laid along or across a stroke;
//! - [`stretched`]: lines a file draws under a transform, as strokes or as their outlines.

mod dash;
mod dash_caps;
mod enlarged;
mod expand;
mod gradient;
mod kept_region;
mod outline;
mod outside;
pub mod stretched;
mod width;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use crate::arrow;
use crate::process_setting::{ProcessSetting, SavedSetting, Setter};
use crate::segment_length::segment_length;
use crate::{LineCap, LineJoin, StrokeAlign, StrokeLayer, WidthProfile};
pub(crate) use craft_geom::bez::{kink, segments, subpaths, tangent, unit};
use kurbo::{BezPath, ParamCurve, ParamCurveDeriv, ParamCurveNearest, PathEl, PathSeg, Rect, Shape};

pub(crate) use arrow::push_seg;
pub use arrow::{Arrow, StrokePieces, cap_extent, stroke_pieces};
pub use dash::MIN_ENTRY as MIN_DASH_ENTRY;
pub use dash::{Dashed, Dot, dash, dash_count, dash_kept, dot_outline};
#[cfg(test)]
pub(crate) use dash_caps::DASH_CAP_BUILDS;
pub(crate) use dash_caps::{DashCap, any_dash_cap};
pub use enlarged::{EnlargedStroke, enlarged_for_writer, writes_outline};
pub use expand::expand;
pub use gradient::gradient_meshes_reserving;
pub use gradient::{Slice, WrittenSlices, gradient_meshes, gradient_slices, written_slices, written_slices_in_inks, written_slices_placed};
pub use kept_region::{RegionAdder, RegionsAhead, kept_region, regions_made};
pub(crate) use outline::{
    Corner, PROBE_TOL, corner_outline_hit, corner_outline_hit_segment, ends_at_side, fill_edges, flattened_starts, flattens_to_a_line, paints_near,
    probe_on_side, segment_meets_outline,
};
pub use outline::{
    OUTLINE_TOL, TooComplex, Written, WrittenShape, contour_region, contour_region_placed, for_writer, for_writer_placed, is_plain, is_plain_along,
    is_plain_along_placed, outline_region, outline_region_placed, outline_region_untrimmed, placed_width_scale, trimmed_stroke_hit,
    trimmed_stroke_hit_segment, try_outline_region, try_outline_region_placed, written_region,
};
#[cfg(test)]
pub(crate) use outline::{PROBE_SPLITS, WINDING_EDGES, WINDING_STRETCHES};
pub use outside::{OUTSIDE_CLIP_INEXACT, even_odd_shape, outside_clip};
pub(crate) use width::end_cap;
pub use width::round_cap_support;

/// Export warning when a simpler filled outline keeps a stroke's inner lobes.
pub const STROKE_OUTLINE_LOBES: &str = "a stroke's trimmed outline was too complex to fill, so its inner lobes may be visible";

/// The widest stroke an importer makes an outline of (document points): from anywhere on the canvas
/// it covers all of it. The outline's coordinates still resolve the importers' tolerance, a
/// hundredth of a point; past that, every curve splits into as many pieces as the stroker allows.
pub const MAX_IMPORT_OUTLINE_WIDTH: f64 = 1e8;

/// Arc-length accuracy for dashing and trimming (document points).
const ARCLEN_ACCURACY: f64 = 1e-6;

/// The stroke trimming setting, locked while a change is published to readers.
static TRIM_INNER_LOBES: Mutex<ProcessSetting<bool>> = Mutex::new(ProcessSetting::new(false));

/// The published stroke trimming setting and its generation. Odd generations trim inner lobes.
static TRIM_GENERATION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The stroke trimming setting for the current operation on this thread, if captured.
    static SCOPED_TRIM: Cell<Option<bool>> = const { Cell::new(None) };

    /// How far the inner side of a turn of a constant-width stroke runs backward before its lobe is
    /// trimmed on this thread. It is [`OUTLINE_TOL`] times how much larger than its own size the
    /// stroke is outlined, also when nothing is trimmed.
    static LOBE_CUTOFF: Cell<f64> = const { Cell::new(OUTLINE_TOL) };

    /// Whether the current fallback scope saw an outline that had to keep its lobes.
    static LOBE_FALLBACK: Cell<Option<bool>> = const { Cell::new(None) };

    /// Whether an outline in the current preview measurement lost any lobes.
    static TRIMMED_OUTLINE: Cell<Option<bool>> = const { Cell::new(None) };

    /// A baked node can carry its own fallback to a writer that filters the resulting art.
    static BAKED_LOBE_FALLBACKS: Cell<bool> = const { Cell::new(false) };

    /// A raster image can carry an outlining fallback through cloning, cropping and reuse.
    static RASTER_LOBE_FALLBACKS: RefCell<Option<RasterLobeFallbacks>> = const { RefCell::new(None) };
}

/// Keyed by the address of each image's bytes, as a number so that the scope can be carried to another
/// thread ([`OutlineState`]).
type RasterLobeFallbacks = HashMap<usize, Weak<Vec<u8>>>;

/// The outlining state of this thread that [`crate::depth::with_deep_stack`] carries to the thread that
/// runs the work, and reads back when it ends: what the operation set or noted here.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone)]
pub(crate) struct OutlineState {
    scoped_trim: Option<bool>,
    lobe_cutoff: f64,
    lobe_fallback: Option<bool>,
    trimmed: Option<bool>,
    baked: bool,
    raster: Option<RasterLobeFallbacks>,
}

/// This thread's [`OutlineState`].
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn outline_state() -> OutlineState {
    OutlineState {
        scoped_trim: SCOPED_TRIM.get(),
        lobe_cutoff: LOBE_CUTOFF.get(),
        lobe_fallback: LOBE_FALLBACK.get(),
        trimmed: TRIMMED_OUTLINE.get(),
        baked: BAKED_LOBE_FALLBACKS.get(),
        raster: RASTER_LOBE_FALLBACKS.with_borrow(|raster| raster.clone()),
    }
}

/// Puts `state` on this thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn set_outline_state(state: &OutlineState) {
    SCOPED_TRIM.set(state.scoped_trim);
    LOBE_CUTOFF.set(state.lobe_cutoff);
    LOBE_FALLBACK.set(state.lobe_fallback);
    TRIMMED_OUTLINE.set(state.trimmed);
    BAKED_LOBE_FALLBACKS.set(state.baked);
    RASTER_LOBE_FALLBACKS.replace(state.raster.clone());
}

/// Attach fallback reports to the geometry produced by baking, so a writer can report them
/// when it visits that artwork. Ignore reports outside the scope of a baked object.
pub fn with_baked_lobe_fallbacks<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);

    impl Drop for Restore {
        fn drop(&mut self) {
            BAKED_LOBE_FALLBACKS.set(self.0);
        }
    }

    let _restore = Restore(BAKED_LOBE_FALLBACKS.replace(true));
    without_lobe_fallback(f)
}

pub fn tracks_baked_lobe_fallbacks() -> bool {
    BAKED_LOBE_FALLBACKS.get() || tracks_raster_lobe_fallbacks()
}

/// Track fallback provenance through the encoded image bytes for one export.
pub fn with_raster_lobe_fallbacks<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<RasterLobeFallbacks>);

    impl Drop for Restore {
        fn drop(&mut self) {
            RASTER_LOBE_FALLBACKS.replace(self.0.take());
        }
    }

    let _restore = Restore(RASTER_LOBE_FALLBACKS.replace(Some(HashMap::new())));
    f()
}

/// Whether an export is tracking provenance of raster fallbacks.
pub fn tracks_raster_lobe_fallbacks() -> bool {
    RASTER_LOBE_FALLBACKS.with_borrow(Option::is_some)
}

/// Record a raster result that contains a fallback. A weak pointer reserves its identity even
/// if preparation discards the result and frees its pixels.
pub fn record_raster_lobe_fallback(bytes: &Arc<Vec<u8>>) {
    RASTER_LOBE_FALLBACKS.with_borrow_mut(|scope| {
        if let Some(images) = scope {
            images.entry(Arc::as_ptr(bytes) as usize).or_insert_with(|| Arc::downgrade(bytes));
        }
    });
}

/// Report the fallback when the image's pixels are actually drawn or written.
pub fn note_raster_lobe_fallback<'a>(bytes: impl FnOnce() -> Option<&'a Arc<Vec<u8>>>) {
    let fallback = RASTER_LOBE_FALLBACKS.with_borrow(|scope| {
        scope.as_ref().is_some_and(|images| !images.is_empty() && bytes().is_some_and(|bytes| images.contains_key(&(Arc::as_ptr(bytes) as usize))))
    });
    if fallback {
        note_lobe_fallback();
    }
}

/// Report a fallback in geometry that is being drawn or written after baking.
pub fn note_baked_lobe_fallback(n: &crate::Node) {
    if n.extras().baked_stroke_lobes && !matches!(n.kind, crate::NodeKind::Layer { template: true, .. }) {
        note_lobe_fallback();
    }
}

/// Report the paths used by a compound's full outline, including its hidden members.
pub fn note_baked_compound_lobe_fallback(n: &crate::Node) {
    if LOBE_FALLBACK.get() != Some(false) {
        return;
    }
    if let crate::NodeKind::Compound { children, .. } = &n.kind {
        for member in children {
            if member.path_data().is_some_and(|path| !path.is_empty()) {
                note_baked_lobe_fallback(member);
            }
        }
    }
}

/// Sets whether the stroke outlines of [`line_outline`], [`outline_region`] and [`for_writer`]
/// leave out the inner lobes of tight turns, for the whole process (Preferences › General › Trim
/// Inner Stroke Lobes on Tight Curves, off by default). For a solid, centered stroke, a
/// turn whose radius is less than half the stroke width sweeps past its center and can
/// paint a lobe there. With trimming on, the inner side of a qualifying turn stops at
/// the center of curvature. Outlining can still retain the full stroke if a trimmed
/// outline cannot be filled.
pub fn set_trim_inner_lobes(on: bool) {
    change_trim_inner_lobes(|trim| trim.set(on, None));
}

/// [`set_trim_inner_lobes`] by `setter`, which can take it back ([`take_back_trim_inner_lobes`]).
pub fn set_trim_inner_lobes_by(on: bool, setter: Setter) {
    change_trim_inner_lobes(|trim| trim.set(on, Some(setter)));
}

/// This time, for [`take_back_trim_inner_lobes`] of what `setter` sets from now on.
pub fn save_trim_inner_lobes(setter: Setter) -> SavedSetting {
    locked_trim_inner_lobes().save(setter, |saved| locked_trim_inner_lobes().close(saved))
}

/// Takes back what the setter of `saved` set since ([`ProcessSetting::take_back`]).
pub fn take_back_trim_inner_lobes(saved: &SavedSetting) {
    change_trim_inner_lobes(|trim| {
        trim.take_back(saved);
    });
}

fn locked_trim_inner_lobes() -> MutexGuard<'static, ProcessSetting<bool>> {
    TRIM_INNER_LOBES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `change` on the locked setting and publishes what it changed.
fn change_trim_inner_lobes(change: impl FnOnce(&mut ProcessSetting<bool>)) {
    let mut trim = locked_trim_inner_lobes();
    let before = *trim.get();
    change(&mut trim);
    if *trim.get() != before {
        TRIM_GENERATION.fetch_add(1, Ordering::Release);
    }
}

/// Whether stroke outlines on this thread leave out the inner lobes of tight turns.
pub fn trims_inner_lobes() -> bool {
    SCOPED_TRIM.with(Cell::get).unwrap_or_else(trims_inner_lobes_globally)
}

/// Whether the published process setting leaves out inner lobes, ignoring scoped overrides.
pub fn trims_inner_lobes_globally() -> bool {
    trim_generation() & 1 != 0
}

/// Run `f` with the captured stroke trimming setting on this thread, then restore the previous setting.
pub fn with_trim_inner_lobes<R>(on: bool, f: impl FnOnce() -> R) -> R {
    /// Restores the previous override when the operation returns or unwinds.
    struct Restore(Option<bool>);

    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPED_TRIM.with(|trim| trim.set(self.0));
        }
    }

    let _restore = Restore(SCOPED_TRIM.with(|trim| trim.replace(Some(on))));
    f()
}

/// Run `f`, which outlines strokes of constant width enlarged by `scale`, trimming the inner lobes
/// that the strokes lose at their own size. The canvas trims character strokes so, whatever the
/// type's transform. The previous cutoff returns afterwards.
pub fn with_enlarged_lobe_cutoff<R>(scale: f64, f: impl FnOnce() -> R) -> R {
    /// Restores the previous cutoff when the operation returns or unwinds.
    struct Restore(f64);

    impl Drop for Restore {
        fn drop(&mut self) {
            LOBE_CUTOFF.set(self.0);
        }
    }

    let _restore = Restore(LOBE_CUTOFF.replace(OUTLINE_TOL * scale));
    f()
}

/// Restores the enclosing scope, passing on a nested fallback when it was collecting warnings.
struct RestoreLobeFallback(Option<bool>);

impl Drop for RestoreLobeFallback {
    fn drop(&mut self) {
        LOBE_FALLBACK.with(|fallback| {
            let reported = fallback.get() == Some(true);
            fallback.set(self.0.map(|previous| previous || reported));
        });
    }
}

/// Run `f` and report whether outlining fell back to keeping lobes. Restore the previous
/// scope on return or unwind, passing any fallback on to it.
pub fn with_lobe_fallback<R>(f: impl FnOnce() -> R) -> (R, bool) {
    let _restore = RestoreLobeFallback(LOBE_FALLBACK.replace(Some(false)));
    let result = f();
    (result, LOBE_FALLBACK.get() == Some(true))
}

/// Run preliminary work without counting its outlining fallbacks as output warnings.
pub fn without_lobe_fallback<R>(f: impl FnOnce() -> R) -> R {
    let _restore = RestoreLobeFallback(LOBE_FALLBACK.replace(None));
    f()
}

/// Report a fallback to the current scope, including one reported by a nested command.
pub fn note_lobe_fallback() {
    LOBE_FALLBACK.with(|fallback| {
        if fallback.get().is_some() {
            fallback.set(Some(true));
        }
    });
}

/// Keep measured art when it was already needed or one of its outlines lost a lobe.
pub fn with_trimmed_outline<R>(f: impl FnOnce() -> Option<(R, bool)>) -> Option<R> {
    /// Restore the enclosing measurement's report.
    struct Restore(Option<bool>);

    impl Drop for Restore {
        fn drop(&mut self) {
            TRIMMED_OUTLINE.set(self.0);
        }
    }

    let restore = Restore(TRIMMED_OUTLINE.replace(Some(false)));
    let (art, trim_only) = f()?;
    let trimmed = TRIMMED_OUTLINE.get() == Some(true);
    drop(restore);
    if trimmed {
        note_trimmed_outline();
    }
    (!trim_only || trimmed).then_some(art)
}

/// Report an outline that lost lobes to the active preview measurement.
fn note_trimmed_outline() {
    TRIMMED_OUTLINE.with(|trimmed| {
        if trimmed.get().is_some() {
            trimmed.set(Some(true));
        }
    });
}

/// The generation of the process-wide stroke trimming setting.
pub fn trim_generation() -> u64 {
    TRIM_GENERATION.load(Ordering::Acquire)
}

/// A cache key for stroke geometry: the process-wide generation and the setting in effect on this
/// thread ([`trims_inner_lobes`]), so work drawn with the same setting, scoped or not, shares it.
/// It also tells whether [`crate::blend::SingleStrokes`] is on, so art an export evaluates with it
/// is not kept as what the canvas draws, nor the other way around.
pub fn trim_key() -> u64 {
    (trim_generation() << 2) | (u64::from(crate::blend::single_strokes()) << 1) | u64::from(trims_inner_lobes())
}

/// [`expand`] without the inner lobes of tight turns.
fn expand_trimmed(path: &BezPath, style: &kurbo::Stroke, tol: f64) -> BezPath {
    expand::expand_lobes(path, style, tol, true).0
}

/// What outlines the constant-width parts of a stroke's line, leaving out inner lobes if `trim` is set.
fn line_stroker(trim: bool) -> Stroker {
    if trim { expand_trimmed } else { expand }
}

/// Whether an undashed, constant-width stroke could have an inner lobe. A negative result
/// rules out lobes using the expander's curvature bound, without fitting any offsets.
pub fn may_have_inner_lobe(line: &BezPath, st: &StrokeLayer, width: f64) -> bool {
    if st.profile.is_some() || !(width > 0.0 && width.is_finite()) || line.elements().is_empty() {
        return false;
    }
    if !matches!(line.elements().first(), Some(PathEl::MoveTo(_))) {
        return true;
    }
    line.segments().any(|seg| {
        let c = match seg {
            PathSeg::Quad(q) => q.raise(),
            PathSeg::Cubic(c) => c,
            PathSeg::Line(_) => return false,
        };
        curve_may_have_inner_lobe(c, width / 2.0)
    })
}

/// Whether a cubic could have an inner lobe at the given half width.
pub fn curve_may_have_inner_lobe(curve: kurbo::CubicBez, half_width: f64) -> bool {
    expand::may_turn_tightly(&curve, &curve.deriv(), half_width)
}

/// Whether the constant-width stroke along `line` has an inner lobe at `width`.
/// The fitting tolerance `tol` does not set the lobe cutoff.
pub fn has_inner_lobe(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> bool {
    st.profile.is_none() && lobe_outline(line, st, width, tol).is_some()
}

/// Whether a brushless stroke loses a lobe on this path, after arrowhead shortening and dashing.
pub fn loses_inner_lobe(bp: &BezPath, st: &StrokeLayer) -> bool {
    let width = aligned_width(st, is_closed(bp));
    (st.profile.is_some() || may_have_inner_lobe(bp, st, width)) && lobe_outline(&stroke_pieces(bp, st).line, st, width, OUTLINE_TOL).is_some()
}

/// Whether trimming removes an inner lobe when a centered stroke of constant `width` follows
/// the full path with its dash pattern applied.
pub fn centered_stroke_loses_inner_lobe(bp: &BezPath, st: &StrokeLayer, width: f64) -> bool {
    let centered = StrokeLayer { align: StrokeAlign::Center, profile: None, ..st.clone() };
    has_inner_lobe(bp, &centered, width, OUTLINE_TOL)
}

/// The trimmed [`line_outline`] of `st` along `line` at `width` and `tol`, when trimming leaves out
/// an inner lobe of a tight turn. Includes width profiles, dashes, and dots.
pub(crate) fn lobe_outline(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> Option<BezPath> {
    if let Some(profile) = &st.profile {
        let (out, lobes) = profile_outline(line, profile, st, width, tol, true);
        return lobes.then_some(out);
    }
    if !may_have_inner_lobe(line, st, width) {
        return None;
    }
    let tol = tol.max(1e-4);
    let style = style(st, width);
    // As `outline_by` outlines a stroke without a width profile: the dashes or the line, then the
    // dots.
    let (path, dots) = match st.dash.as_ref().and_then(|d| dash(line, d)) {
        Some(d) => (Cow::Owned(d.path), d.dots),
        None => (Cow::Borrowed(line), point_dots(line)),
    };
    let (mut out, lobes) = expand::expand_lobes(&path, &style, tol, true);
    lobes.then(|| {
        out.extend(dot_outline(&dots, width, st.cap, tol).iter());
        out
    })
}

/// Does the path a stroke follows along all of `paths`, one after another, end closed ([`is_closed`])?
pub fn ends_closed<'a>(paths: impl DoubleEndedIterator<Item = &'a craft_geom::PathData>) -> bool {
    paths.rev().flat_map(|path| path.subpaths.iter().rev()).find(|sp| !sp.anchors.is_empty()).is_some_and(|sp| sp.closed)
}

/// Does `bp` end with a `ClosePath`?
pub fn is_closed(bp: &BezPath) -> bool {
    bp.elements().last().is_some_and(|e| matches!(e, PathEl::ClosePath))
}

/// The width actually stroked: inside/outside strokes of closed paths are drawn twice as wide
/// and clipped to one side; open paths always stroke centred.
pub fn aligned_width(st: &StrokeLayer, closed: bool) -> f64 {
    match st.align {
        StrokeAlign::Inside | StrokeAlign::Outside if closed => st.width * 2.0,
        _ => st.width,
    }
}

/// The stroke style (cap, join, miter limit) of `st` at `width`, without dashes.
pub fn style(st: &StrokeLayer, width: f64) -> kurbo::Stroke {
    kurbo::Stroke::new(width)
        .with_join(match st.join {
            LineJoin::Miter => kurbo::Join::Miter,
            LineJoin::Round => kurbo::Join::Round,
            LineJoin::Bevel => kurbo::Join::Bevel,
        })
        .with_caps(match st.cap {
            LineCap::Butt => kurbo::Cap::Butt,
            LineCap::Round => kurbo::Cap::Round,
            LineCap::Square => kurbo::Cap::Square,
        })
        .with_miter_limit(st.miter_limit)
}

/// The filled outline of the line part of `st` along `line` (usually [`StrokePieces::line`]) at
/// `width` (see [`aligned_width`]), flattened/fitted to `tol`: the dash pattern with its dots and
/// the width profile (each dash and dot as wide as the profile where it sits along the path), with
/// the stroke's caps and joins. Fill it with the non-zero rule. Arrowheads are not included.
pub fn line_outline(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    let trim = trims_inner_lobes();
    outline_by(line_stroker(trim), line, st, width, tol, trim)
}

/// [`line_outline`] with the inner lobes of tight turns kept, including for width profiles,
/// regardless of [`trims_inner_lobes`]. Use for geometry a file defines (PostScript `strokepath`).
pub fn line_outline_untrimmed(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    outline_by(expand, line, st, width, tol, false)
}

/// Filled outline of `bp` stroked with `width` scaled by `profile`, with the caps, joins and miter
/// limit of `st`, flattened to `tol`.
pub fn width_outline(bp: &BezPath, width: f64, profile: &WidthProfile, st: &StrokeLayer, tol: f64) -> BezPath {
    width::width_outline(bp, width, profile, st, tol, trims_inner_lobes()).0
}

/// [`width_outline`] with the full swept area. Use for geometry other than a stroke's appearance,
/// such as the Blob Brush's swept tip.
pub fn width_outline_untrimmed(bp: &BezPath, width: f64, profile: &WidthProfile, st: &StrokeLayer, tol: f64) -> BezPath {
    width::width_outline(bp, width, profile, st, tol, false).0
}

/// Outline the profiled line, including its dashes and dots, and report whether it had inner lobes.
fn profile_outline(line: &BezPath, profile: &WidthProfile, st: &StrokeLayer, width: f64, tol: f64, trim: bool) -> (BezPath, bool) {
    if line.elements().is_empty() || width <= 0.0 || !width.is_finite() {
        return (BezPath::new(), false);
    }
    let tol = tol.max(1e-4);
    let Some(d) = st.dash.as_ref().and_then(|d| dash(line, d)) else {
        return width::width_outline(line, width, profile, st, tol, trim);
    };
    let (mut out, lobes) = width::outline_spans(&d.path, (&d.spans, &d.span_closed), width, profile, st, tol, trim);
    for dot in &d.dots {
        // The dot spans the profile's left and right widths there (at a shifted seam, the
        // widths the outline draws either side of it).
        let (l, r) = st.profile_width_at(profile, dot.t, dot.closed);
        let (l, r) = (l.max(0.0), r.max(0.0));
        let at = dot.at + width::left(dot.dir) * (width * (l - r) / 4.0);
        out.extend(dot_outline(&[Dot { at, ..*dot }], width * (l + r) / 2.0, st.cap, tol).iter());
    }
    (out, lobes)
}

/// What outlines a constant-width stroke: the path, the stroke's style and the tolerance.
type Stroker = fn(&BezPath, &kurbo::Stroke, f64) -> BezPath;

/// [`line_outline`], with `stroker` outlining the parts of one width and `trim` used for width profiles.
fn outline_by(
    stroker: impl FnOnce(&BezPath, &kurbo::Stroke, f64) -> BezPath,
    line: &BezPath,
    st: &StrokeLayer,
    width: f64,
    tol: f64,
    trim: bool,
) -> BezPath {
    // A zero-reach profile would only trace coincident edges, even at the display width floor.
    if line.elements().is_empty() || width <= 0.0 || !width.is_finite() || st.profile_max() == 0.0 {
        return BezPath::new();
    }
    if let Some(profile) = &st.profile {
        return profile_outline(line, profile, st, width, tol, trim).0;
    }
    let tol = tol.max(1e-4);
    match st.dash.as_ref().and_then(|d| dash(line, d)) {
        Some(d) => dashed_outline(stroker, &d, st, width, tol),
        None => {
            let mut out = stroker(line, &style(st, width), tol);
            out.extend(dot_outline(&point_dots(line), width, st.cap, tol).iter());
            out
        }
    }
}

/// [`line_outline`] of a stroke without a width profile as pieces whose union is the whole outline.
/// After dashing, cut runs once they have at least `per` segments and reach the stroke width,
/// or have at least [`MAX_RUN_SEGMENTS`] segments and reach [`MIN_SPLIT_WIDTH`]. Merge a short
/// tail if it has fewer than `per` segments, is shorter than [`MIN_SPLIT_WIDTH`], or is shorter
/// than the stroke width and fits in the previous run within the segment cap.
/// Skip stationary segments and include the preceding segment for the join at each cut.
/// Cuts use butt caps. Open subpath ends keep the stroke's caps. Uncut subpaths share batches
/// with dots (see [`dot_outline`]). The subpaths of strokes thinner than [`MIN_SPLIT_WIDTH`]
/// stay uncut.
/// Returns `None` for strokes with a width profile, whose widths are measured along the whole line.
pub(crate) fn line_outline_pieces(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, per: usize) -> Option<Vec<BezPath>> {
    if st.profile.is_some() {
        return None;
    }
    if line.elements().is_empty() || width <= 0.0 || !width.is_finite() {
        return Some(vec![]);
    }
    let (tol, per) = (tol.max(1e-4), per.max(1));
    let arclen_accuracy = (width * 1e-2).max(1e-3);
    let style = style(st, width);
    let (path, dots) = match st.dash.as_ref().and_then(|d| dash(line, d)) {
        Some(d) => (d.path, d.dots),
        None => (line.clone(), point_dots(line)),
    };
    let els = path.elements();
    let mut out = vec![];
    // Batch whole subpath outlines so one cleanup call can handle many small subpaths.
    let mut batch = BezPath::new();
    let mut add = |out: &mut Vec<BezPath>, outline: BezPath| {
        batch.extend(outline.iter());
        if batch.elements().len() >= BATCH_ELEMENTS {
            out.push(std::mem::take(&mut batch));
        }
    };
    for (r, closed) in subpaths(&path) {
        let Some(sub) = els.get(r) else { continue };
        if width < MIN_SPLIT_WIDTH {
            add(&mut out, expand(&BezPath::from_vec(sub.to_vec()), &style, tol));
            continue;
        }
        // Segments that never leave their start draw nothing and have no direction: a cut next to
        // one would lose the join or the cap there.
        let segs: Vec<PathSeg> = kurbo::segments(sub.iter().copied()).filter(|s| !still(s)).collect();
        let n = segs.len();
        let mut cuts = vec![0];
        let (mut count, mut run) = (0, 0.0);
        for (i, s) in segs.iter().enumerate() {
            count += 1;
            run += segment_length(s, arclen_accuracy);
            let full = (count >= per && run >= width) || (count >= MAX_RUN_SEGMENTS && run >= MIN_SPLIT_WIDTH);
            if full && i + 1 < n {
                cuts.push(i + 1);
                (count, run) = (0, 0.0);
            }
        }
        if let [.., previous, _] = cuts.as_slice()
            && (run < MIN_SPLIT_WIDTH || count < per || (run < width && n - *previous <= MAX_RUN_SEGMENTS))
        {
            cuts.pop();
        }
        cuts.push(n);
        if cuts.len() <= 2 {
            add(&mut out, expand(&BezPath::from_vec(sub.to_vec()), &style, tol));
            continue;
        }
        for w in cuts.windows(2) {
            let [start, end] = [w[0], w[1]];
            // The segment before the piece, for the join at its start: the closing segment for the
            // first piece of a closed subpath, none at the start of an open one.
            let before = match start {
                0 if closed => segs.last(),
                0 => None,
                _ => segs.get(start - 1),
            };
            let mut piece = BezPath::new();
            let Some(first) = before.or(segs.get(start)) else { continue };
            piece.move_to(first.start());
            for s in before.into_iter().chain(segs.get(start..end).unwrap_or_default()) {
                push_seg(&mut piece, s);
            }
            let mut cut = style.clone();
            if closed || start > 0 {
                cut.start_cap = kurbo::Cap::Butt;
            }
            if closed || end < n {
                cut.end_cap = kurbo::Cap::Butt;
            }
            out.push(expand(&piece, &cut, tol));
        }
    }
    for d in &dots {
        add(&mut out, dot_outline(std::slice::from_ref(d), width, st.cap, tol));
    }
    out.push(batch);
    out.retain(|o| !o.elements().is_empty());
    Some(out)
}

/// Minimum stroke width for cutting into runs. Short pieces of thinner strokes can have a mean
/// width below [`craft_pathops::DEFAULT_PRECISION`] and be discarded as slivers during cleanup.
const MIN_SPLIT_WIDTH: f64 = 5.0 * craft_pathops::DEFAULT_PRECISION;

/// Segment count that triggers a cut once the run is long enough to survive cleanup.
const MAX_RUN_SEGMENTS: usize = 64;

/// Element count at which [`line_outline_pieces`] flushes a batch of whole subpath outlines and dots.
const BATCH_ELEMENTS: usize = 1024;

/// Does segment `s` stay at its start point, control points included?
fn still(s: &PathSeg) -> bool {
    match s {
        PathSeg::Line(l) => l.p1 == l.p0,
        PathSeg::Quad(q) => q.p1 == q.p0 && q.p2 == q.p0,
        PathSeg::Cubic(c) => c.p1 == c.p0 && c.p2 == c.p0 && c.p3 == c.p0,
    }
}

/// The variable-width outline near `near`, with its profile positions measured on the whole
/// undashed line. Returns `None` when no segment is omitted or the stroke is dashed.
pub fn line_outline_profile_near(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, near: Rect) -> Option<BezPath> {
    if st.dash.is_some() || line.elements().is_empty() || width <= 0.0 || !width.is_finite() {
        return None;
    }
    width::width_outline_near(line, width, st.profile.as_ref()?, st, tol, near, trims_inner_lobes())
}

/// [`line_outline`] of a dashed line without a width profile, made of only the dashes and dots on
/// the segments of `line` that `keep` accepts ([`dash_kept`]). `None` when `st` has no dash
/// pattern or has a width profile, or when its pattern draws the line solid.
pub fn dashed_line_outline_kept(line: &BezPath, st: &StrokeLayer, width: f64, tol: f64, keep: &dyn Fn(&PathSeg) -> bool) -> Option<BezPath> {
    if st.profile.is_some() {
        return None;
    }
    let d = dash_kept(line, st.dash.as_ref()?, keep)?;
    if width <= 0.0 || !width.is_finite() {
        return Some(BezPath::new());
    }
    Some(dashed_outline(line_stroker(trims_inner_lobes()), &d, st, width, tol.max(1e-4)))
}

/// The filled outline of the dashes and dots `d` of a stroke `st` without a width profile, at
/// `width` and flattened/fitted to `tol`, the dashes outlined by `stroker`.
fn dashed_outline(stroker: impl FnOnce(&BezPath, &kurbo::Stroke, f64) -> BezPath, d: &Dashed, st: &StrokeLayer, width: f64, tol: f64) -> BezPath {
    let mut out = stroker(&d.path, &style(st, width), tol);
    out.extend(dot_outline(&d.dots, width, st.cap, tol).iter());
    out
}

/// kurbo offsets a closed subpath to both sides, as two contours. Once half the weight is more
/// than the shape can hold (its inradius), the inner one has crossed the middle and comes out
/// the far side: wound against the outer contour it would cut a hole where the pen in fact
/// overlaps itself (#1396). Such a contour is left out, so the stroke paints solid.
pub(super) fn plain_outline(line: &BezPath, style: &kurbo::Stroke, tol: f64) -> BezPath {
    let stroke = |els: &[PathEl]| kurbo::stroke(els.iter().copied(), style, &kurbo::StrokeOpts::default(), tol);
    let els = line.elements();
    // Only a stroke at least as wide as a closed subpath's bounds can cross over: everything
    // else takes the one call it always did.
    let may_cross = |sub: &[PathEl]| {
        let b = BezPath::from_vec(sub.to_vec()).bounding_box();
        style.width >= b.width().min(b.height())
    };
    let subs = subpaths(line);
    if !subs.iter().any(|(r, closed)| *closed && els.get(r.clone()).is_some_and(may_cross)) {
        return stroke(els);
    }
    let reach = style.width / 2.0 - 2.0 * tol;
    let mut out = BezPath::new();
    for (r, closed) in subs {
        let Some(sub) = els.get(r) else { continue };
        let outline = stroke(sub);
        if !(closed && may_cross(sub)) {
            out.extend(outline.iter());
            continue;
        }
        let sub = BezPath::from_vec(sub.to_vec());
        for (c, _) in subpaths(&outline) {
            let Some(contour) = outline.elements().get(c) else { continue };
            if reaches_edge(contour, &sub, reach) {
                out.extend(contour.iter().copied());
            }
        }
    }
    out
}

/// Whether some point of `contour` lies at least `reach` from `path`: an offset contour that
/// never does is nowhere the edge of the stroke.
fn reaches_edge(contour: &[PathEl], path: &BezPath, reach: f64) -> bool {
    let far = |p: kurbo::Point| path.segments().all(|s| s.nearest(p, 1e-6).distance_sq >= reach * reach);
    kurbo::segments(contour.iter().copied()).any(|s| far(s.eval(0.0)) || far(s.eval(0.5)))
}

/// The subpaths of `line` that never leave their first point (`m` then `L` to the same point, as
/// `.ai` files write dots, #1613), as dots: kurbo strokes nothing for them, where PDF and SVG
/// viewers paint the cap. They lie along the x axis, which a projecting cap's square follows
/// (SVG 2, "Path data": zero-length path segments).
fn point_dots(line: &BezPath) -> Vec<Dot> {
    let els = line.elements();
    subpaths(line)
        .into_iter()
        .filter_map(|(r, _)| {
            let sub = els.get(r)?;
            let at = sub.first()?.end_point()?;
            let still = sub.iter().all(|e| match e {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => *p == at,
                PathEl::QuadTo(a, b) => *a == at && *b == at,
                PathEl::CurveTo(a, b, c) => *a == at && *b == at && *c == at,
                PathEl::ClosePath => true,
            });
            still.then_some(Dot { at, dir: kurbo::Vec2::new(1.0, 0.0), t: 0.0, closed: false })
        })
        .collect()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_arrows;
#[cfg(test)]
mod tests_enlarged;
#[cfg(test)]
mod tests_fit;
#[cfg(test)]
mod tests_gradient;
#[cfg(test)]
mod tests_outside;
#[cfg(test)]
mod tests_reach;
#[cfg(test)]
mod tests_stretched;
#[cfg(test)]
mod tests_union;
