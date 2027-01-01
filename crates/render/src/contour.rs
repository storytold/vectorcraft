//! Canvas pictures for paints that follow the outline of their geometry.
//!
//! The ramp is sampled at the view's own resolution, on a grid that is fixed to the shape and turned
//! and stretched as the view is, in quarter-octave steps of its scale. Only the cells that the
//! render target can show are sampled. A picture is kept: a move of the shape draws it again, a pan
//! samples only the cells that come into view, and a zoom samples again once the scale passes a
//! step. The edge of the paint is a path, so it is as sharp as that of any other fill, except for the
//! outer edge of a long outline ([`MAX_EDGE_ELEMENTS`]), which fades over the cells that it crosses.
//!
//! A view of a dense outline can take too long to sample ([`MAX_WORK`]). Its picture then has at most
//! a quarter of the cells, mixed bilinearly. For an outline with the most edges that are sampled, the
//! first retry has 8,000 cells over the view, or 2,000 in a frame of an interaction, and for one with
//! fewer edges more. An edge that is a path is still the one for a cell for each pixel.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, Once, Weak};

use craft_geom::kurbo::{Affine, BezPath, PathEl, Rect, Shape as _};
use vectorcraft_color::{ContourGradient, GradientPaint, cms};
use vectorcraft_doc::contour_corners::painted_box;
use vectorcraft_effects::contour::{Cells, ContourField, ContourRasterError};
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko::{Extend, Fill, ImageQuality, ImageSampler};
use vello_cpu::{Image, ImageSource, Pixmap, RenderContext};

use crate::ink::Ink;
use crate::lru::{self, FrameCache};
use crate::renderer::view_cut_tolerance;
use crate::thin::Outline;
use crate::{FillRule, Frame, FrameStats, Renderer, guard};

/// Most cells of a picture. Past it, cells grow beyond a pixel and are mixed bilinearly.
const MAX_CELLS: usize = 4096 * 4096;

/// Most cells sampled for a frame of an interaction ([`crate::RenderOptions::interacting`]), which
/// may change the paint or its path from frame to frame. The still frame after it samples them all.
const DRAFT_CELLS: usize = 2048 * 1024;

/// Most work to sample a picture ([`ContourField::colors`]). A few hundred circles that fill the
/// largest view take a small part of it. Each retry with larger cells has half the work of the
/// attempt before it, so all the attempts at a picture never take more than three times this.
const MAX_WORK: usize = 1 << 27;

/// [`MAX_WORK`] for a frame of an interaction.
const DRAFT_WORK: usize = 1 << 25;

/// Fewest cells to try before the paint falls back to its first stop.
const LEAST_CELLS: usize = 64;

/// The cells in view snap out to multiples of this, so a small pan samples nothing. A picture of
/// few cells snaps to a quarter of its side instead.
const TILE: f64 = 256.0;

/// Path elements up to which the outer edge of an outward gradient is worked out as a path. The
/// edge of a longer path fades over the cells that it crosses.
const MAX_EDGE_ELEMENTS: usize = 256;

/// A contour gradient sampled for the part of it in view.
#[derive(Clone)]
struct ContourArt {
    field: Arc<ContourField>,
    /// The outer edge of an outward gradient, when it is a path.
    outer_edge: Option<Arc<BezPath>>,
    /// The cells `pixels` holds.
    cells: Cells,
    pixels: Arc<Pixmap>,
    /// The frame that last drew it ([`FRAME`]).
    drawn: Rc<Cell<u64>>,
    // Reserves this context's address until the entry is evicted.
    _cms: Weak<cms::Cms>,
}

/// Most pictures of one paint, for copies of a shape that show different parts of it in a frame.
const PARTS: u64 = 4;

/// Most bytes of kept boxes ([`contour_box`]).
const SHARP_BOX_BYTES: usize = 1 << 18;

// Not carried: a cache with its limits, and the frame of the canvas, which no export draws.
thread_local! {
    static PICTURES: RefCell<FrameCache<u64, ContourArt>> = RefCell::new(FrameCache::new(lru::contour_budget(), usize::MAX));
    /// The absolute painted boxes of sharp contours, keyed by exact path and distance bits.
    static SHARP_BOXES: RefCell<FrameCache<u64, Rect>> = RefCell::new(FrameCache::new(SHARP_BOX_BYTES, usize::MAX));
    /// The number of the frame being drawn.
    static FRAME: Cell<u64> = const { Cell::new(0) };
    /// The most cells for the pictures ([`request`]) that took too much work with more.
    static LIMITS: RefCell<FrameCache<u64, usize>> = RefCell::new(FrameCache::new(LIMIT_BYTES * 1024, usize::MAX));
}

/// About how many bytes an entry of [`LIMITS`] takes.
const LIMIT_BYTES: usize = 64;

/// Start a frame: the pictures it draws keep their cells until the next one.
pub(crate) fn begin_frame() {
    FRAME.set(FRAME.get() + 1);
}

#[cfg(test)]
thread_local! {
    static SAMPLED_CELLS: Cell<usize> = const { Cell::new(0) };
    /// [`max_cells`] on this thread.
    static CELL_LIMIT: Cell<usize> = const { Cell::new(MAX_CELLS) };
}

thread_local! {
    /// [`max_work`] on this thread, for still frames and for frames of an interaction.
    static WORK_LIMITS: Cell<(usize, usize)> = const { Cell::new((MAX_WORK, DRAFT_WORK)) };
}

/// Runs `f` with at most `most` work for a picture on this thread, in still frames and in frames of
/// an interaction, for tests of what a draw does with an outline that takes too much. Pictures made
/// before `f` are not drawn in it, nor those that it makes after it.
#[doc(hidden)]
pub fn with_contour_work_limit<R>(most: usize, f: impl FnOnce() -> R) -> R {
    struct Outer((usize, usize));
    impl Drop for Outer {
        fn drop(&mut self) {
            WORK_LIMITS.set(self.0);
            forget_pictures();
        }
    }
    let _outer = Outer(WORK_LIMITS.replace((most, most)));
    forget_pictures();
    f()
}

/// Drop the pictures kept on this thread, and the limits found for them.
fn forget_pictures() {
    PICTURES.with(|pictures| pictures.borrow_mut().clear());
    LIMITS.with(|limits| limits.borrow_mut().clear());
}

/// Run `f` with pictures of at most `limit` cells on this thread.
#[cfg(test)]
pub(crate) fn with_cell_limit<R>(limit: usize, f: impl FnOnce() -> R) -> R {
    let before = CELL_LIMIT.replace(limit);
    let out = f();
    CELL_LIMIT.set(before);
    out
}

/// [`DRAFT_WORK`] for a draft and [`MAX_WORK`] otherwise, or the lower limits that a test sets.
fn max_work(draft: bool) -> usize {
    let (still, moving) = WORK_LIMITS.get();
    if draft { moving } else { still }
}

/// [`MAX_CELLS`], or the lower limit that a test sets.
fn max_cells() -> usize {
    #[cfg(test)]
    return CELL_LIMIT.get();
    #[cfg(not(test))]
    MAX_CELLS
}

#[derive(Clone, Copy, Hash)]
struct Sampling {
    even_odd: bool,
    fill: bool,
    hard_edges: bool,
    ink: Ink,
}

/// The cells of a view: where they are, and which of them it shows.
struct Grid {
    /// From the path's space to cells.
    to_cells: Affine,
    /// Cells along a unit of the path's space, along its larger axis in the view.
    scale: f64,
    /// `scale` with a cell for each pixel, which the edge of the paint is worked out for.
    edge_scale: f64,
    /// The cells the view shows.
    cells: Cells,
    /// The cells the paint has.
    all: Cells,
    /// Most cells of a picture on this grid.
    max_cells: usize,
    /// Whether that limit made the cells larger, so that they depend on the size of the target.
    lowered: bool,
}

impl Grid {
    /// The cells of paint within `bounds` that a render target of size `target` can show through
    /// `view`, at least one for each pixel unless they pass `max_cells`. `None` when it shows none.
    fn new(view: Affine, bounds: Rect, target: Rect, max_cells: usize) -> Option<Self> {
        let [a, b, c, d, _, _] = view.as_coeffs();
        let zoom = a.hypot(b).max(c.hypot(d));
        if !(zoom.is_finite() && zoom > 0.0) {
            return None;
        }
        // In single precision, so views that differ in zoom only keep the same turn and stretch.
        // A nearly flat view keeps its precision, as rounding could leave it no width.
        let exact = [a, b, c, d].map(|v| v / zoom);
        let rounded = exact.map(|v| f64::from(v as f32));
        let [p, q, r, s] = rounded;
        let turn = if p * s == q * r { exact } else { rounded };
        let finest = (4.0 * zoom.log2()).ceil();
        let scale_of = |step: f64| 2.0f64.powf(step / 4.0);
        let tile = TILE.min((max_cells as f64).sqrt() / 4.0).floor().max(1.0);
        let mut step = finest;
        loop {
            let scale = scale_of(step);
            let [a, b, c, d] = turn.map(|v| v * scale);
            let to_cells = Affine::new([a, b, c, d, 0.0, 0.0]);
            // A cell more each way, for the bilinear mix.
            let seen = (to_cells * view.inverse()).transform_rect_bbox(target).inflate(1.0, 1.0);
            let all = to_cells.transform_rect_bbox(bounds).inflate(1.0, 1.0);
            if !(to_cells.inverse().is_finite() && seen.is_finite() && all.is_finite()) {
                return None;
            }
            let down = |v: f64| (v / tile).floor() * tile;
            let up = |v: f64| (v / tile).ceil() * tile;
            let (x0, y0) = (down(seen.x0).max(all.x0), down(seen.y0).max(all.y0));
            let (x1, y1) = (up(seen.x1).min(all.x1), up(seen.y1).min(all.y1));
            if x0 >= x1 || y0 >= y1 {
                return None;
            }
            let cells = Cells::covering(Rect::new(x0, y0, x1, y1));
            if cells.width().max(cells.height()) <= usize::from(u16::MAX) && count(cells) <= max_cells {
                let (edge_scale, all) = (scale_of(finest), Cells::covering(all));
                return Some(Self { to_cells, scale, edge_scale, cells, all, max_cells, lowered: step < finest });
            }
            step -= 1.0;
        }
    }

    /// The cells to keep a picture of once this grid's are in view: they, and as many of the cells
    /// `kept` as it had before, so the strip that a pan exposes extends the picture of the view.
    /// Only this grid's cells when that would sample over twice as many new ones, or pass the limit
    /// of a picture on this grid.
    fn window(&self, kept: Cells) -> Cells {
        let slide = |(k0, k1): (i64, i64), (s0, s1): (i64, i64)| {
            let len = (k1 - k0).max(s1 - s0);
            let start = if s0 < k0 { s0 } else { k0.max(s1 - len) };
            (start, start + len)
        };
        let seen = self.cells;
        let (x0, x1) = slide((kept.x0, kept.x1), (seen.x0, seen.x1));
        let (y0, y1) = slide((kept.y0, kept.y1), (seen.y0, seen.y1));
        let window = Cells { x0, y0, x1, y1 }.intersect(self.all);
        let new = |cells: Cells| count(cells) - count(cells.intersect(kept));
        if count(window) <= self.max_cells && new(window) <= 2 * new(seen) { window } else { seen }
    }
}

fn count(cells: Cells) -> usize {
    cells.width() * cells.height()
}

/// The key of a paint's pictures on `grid`, whichever of its cells they have.
fn key(g: &GradientPaint, path: &BezPath, grid: &Grid, sampling: Sampling, cms: &Arc<cms::Cms>) -> u64 {
    let mut key = DefaultHasher::new();
    (grid.to_cells.as_coeffs().map(f64::to_bits), grid.edge_scale.to_bits(), sampling, Arc::as_ptr(cms)).hash(&mut key);
    if let Some(c) = g.contour() {
        (c.direction as u8, c.corners, c.distance.to_bits()).hash(&mut key);
    }
    (g.gradient.method as u8, g.gradient.dither, g.gradient.midpoints).hash(&mut key);
    for s in &g.gradient.stops {
        (s.offset.to_bits(), s.opacity.to_bits(), s.midpoint.to_bits(), s.color.key()).hash(&mut key);
    }
    // In millionths of a unit, so the rounding of a move does not count as an edit, or in thousandths
    // of a pixel where those are smaller, so an edit that the view shows does.
    let steps = (grid.edge_scale * 1024.0).max(1_048_576.0);
    // Adding 0 gives a step of -0 the bits of 0.
    hash_path(path, &mut key, |v| ((v * steps).round() + 0.0).to_bits());
    key.finish()
}

fn hash_path<T: Hash>(path: &BezPath, key: &mut DefaultHasher, coordinate: impl Fn(f64) -> T) {
    for el in path.elements() {
        std::mem::discriminant(el).hash(key);
        let mut point = |p: &craft_geom::Point| [p.x, p.y].map(&coordinate).hash(key);
        match el {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => point(p),
            PathEl::QuadTo(p, q) => {
                point(p);
                point(q);
            }
            PathEl::CurveTo(p, q, r) => {
                point(p);
                point(q);
                point(r);
            }
            PathEl::ClosePath => {}
        }
    }
}

/// The box around what `contour` paints on `path`, cached for sharp corners.
fn contour_box(contour: ContourGradient, path: &BezPath) -> Rect {
    let shape = path.bounding_box();
    if !contour.is_sharp() {
        return contour.bounds(shape);
    }
    let mut key = DefaultHasher::new();
    contour.distance.to_bits().hash(&mut key);
    hash_path(path, &mut key, f64::to_bits);
    let key = key.finish();
    SHARP_BOXES.with(|boxes| {
        let mut cache = boxes.borrow_mut();
        let tick = cache.tick();
        if let Some(kept) = cache.get(&key, tick) {
            return *kept;
        }
        let painted = painted_box(contour, shape, || path.clone());
        cache.insert(key, painted, std::mem::size_of::<(u64, Rect)>(), tick);
        painted
    })
}

/// How many contour gradients art drew otherwise than at the view's resolution. A raster that is kept
/// holds the counts of the art in it, for each draw of the raster to count again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ContourCounts {
    /// [`FrameStats::contour_fallbacks`].
    fallbacks: usize,
    /// [`FrameStats::contour_reduced`].
    reduced: usize,
}

impl ContourCounts {
    /// One gradient drawn with its first stop.
    pub(crate) const FALLBACK: Self = Self { fallbacks: 1, reduced: 0 };
    /// One gradient drawn at a lower resolution.
    const REDUCED: Self = Self { fallbacks: 0, reduced: 1 };
}

thread_local! {
    /// The contour gradients counted on this thread ([`contour_fallbacks`], [`contour_reductions`]).
    static COUNTED: Cell<ContourCounts> = const { Cell::new(ContourCounts { fallbacks: 0, reduced: 0 }) };
}

/// How many contour gradients have been drawn with their first stop on this thread so far: an export
/// compares the count before and after it draws to say that it did so. A draw that is drawn again,
/// or taken back, can count more than once.
pub fn contour_fallbacks() -> usize {
    COUNTED.get().fallbacks
}

/// How many contour gradients this thread has drawn at a lower resolution to fit the cell or work
/// limit ([`FrameStats::contour_reduced`]), counted as in [`contour_fallbacks`].
pub fn contour_reductions() -> usize {
    COUNTED.get().reduced
}

/// The contour counts of this thread, for [`crate::carry`].
pub(crate) fn counted_contours() -> ContourCounts {
    COUNTED.get()
}

/// Sets the contour counts of this thread ([`counted_contours`]).
pub(crate) fn set_counted_contours(counts: ContourCounts) {
    COUNTED.set(counts);
}

/// The most work for a picture on this thread ([`with_contour_work_limit`]), for [`crate::carry`].
pub(crate) fn work_limits() -> (usize, usize) {
    WORK_LIMITS.get()
}

/// Sets the most work for a picture on this thread ([`work_limits`]).
pub(crate) fn set_work_limits(limits: (usize, usize)) {
    WORK_LIMITS.set(limits);
}

impl FrameStats {
    /// The contour gradients counted so far.
    pub(crate) fn contours(&self) -> ContourCounts {
        ContourCounts { fallbacks: self.contour_fallbacks, reduced: self.contour_reduced }
    }

    /// Those counted since `before`.
    pub(crate) fn contours_since(&self, before: ContourCounts) -> ContourCounts {
        ContourCounts { fallbacks: self.contour_fallbacks - before.fallbacks, reduced: self.contour_reduced - before.reduced }
    }

    /// Go back to `before`, for a draw that the frame does not count, or counts later.
    pub(crate) fn restore_contours(&mut self, before: ContourCounts) {
        (self.contour_fallbacks, self.contour_reduced) = (before.fallbacks, before.reduced);
    }

    /// Count `more` in this frame and on this thread.
    pub(crate) fn add_contours(&mut self, more: ContourCounts) {
        self.contour_fallbacks += more.fallbacks;
        self.contour_reduced += more.reduced;
        let ContourCounts { fallbacks, reduced } = COUNTED.get();
        COUNTED.set(ContourCounts { fallbacks: fallbacks.wrapping_add(more.fallbacks), reduced: reduced.wrapping_add(more.reduced) });
    }
}

impl Renderer {
    /// Draw a contour gradient, widening thin strips that meet a neighbor when `beside` is set.
    pub(crate) fn draw_contour(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        g: &GradientPaint,
        path: &BezPath,
        rule: FillRule,
        (fill, made, beside): (bool, bool, bool),
    ) {
        let sampling = Sampling { even_odd: rule == FillRule::EvenOdd, fill, hard_edges: f.opts.anti_alias == crate::AntiAlias::None, ink: f.ink };
        if draw(ctx, f, g, path, sampling, (self, made, beside)) {
            self.stats.add_contours(ContourCounts::FALLBACK);
        }
    }
}

/// Draw a contour in frame `f`, returning true when it painted its first stop as a fallback. A
/// draft (including one that falls back when sampling exceeds its work limit), a picture whose cells
/// depend on the frame's size, and a reduction to fit the cell or work limit are counted in the renderer's stats.
/// Draw thin shapes with smooth edges or widen them when they meet neighboring strips.
fn draw(
    ctx: &mut RenderContext,
    f: &Frame,
    g: &GradientPaint,
    path: &BezPath,
    mut sampling: Sampling,
    (renderer, made, beside): (&mut Renderer, bool, bool),
) -> bool {
    let Some(contour) = g.contour() else { return false };
    if path.elements().is_empty() || g.has_only_transparent_stops() {
        return false;
    }
    let bounds = contour_box(contour, path);
    let view = *ctx.transform();
    let screen = view.transform_rect_bbox(bounds);
    let target = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
    if !screen.is_finite() || screen.intersect(target).area() <= 0.0 {
        return false;
    }
    let adjusted = f.gradient(&g.gradient).map(|gradient| GradientPaint { gradient, ..g.clone() });
    if adjusted.is_some() {
        sampling.ink = sampling.ink.base();
    }
    let g = adjusted.as_ref().unwrap_or(g);
    let thin = (renderer.shows_thin(f).then_some(view), beside);
    let rule = if sampling.even_odd { FillRule::EvenOdd } else { FillRule::NonZero };
    let first_stop = |ctx: &mut RenderContext, count: (&mut Renderer, bool)| fallback(ctx, g, (path, rule), sampling.ink, thin, count);
    if !contour.valid() || !ContourField::can_sample(path) || !crate::node_checks::device_bounds(screen) {
        return first_stop(ctx, (renderer, made));
    }
    // The cells start at the paint's own corner: a shape that only moved keeps its picture, and its
    // noise moves with it.
    let place = Affine::translate(bounds.origin().to_vec2());
    let own = place.inverse() * path;
    let grid_of = |max_cells| Grid::new(view * place, bounds - bounds.origin().to_vec2(), target, max_cells);
    // The grid with at most `cells` cells, or with fewer when that many took too much work before,
    // and the key of what was asked for.
    let within = |cells: usize, draft: bool| {
        let grid = grid_of(cells)?;
        let asked = request(key(g, &own, &grid, sampling, &cms::active()), &grid, draft);
        match limit_of(asked) {
            Some(fewer) => Some((grid_of(fewer)?, asked, true)),
            None => Some((grid, asked, false)),
        }
    };
    let Some((mut grid, mut asked, known)) = within(max_cells(), false) else { return false };
    let mut drafted = false;
    let draft = f.opts.interacting && !shows(g, &own, &grid, sampling);
    if draft {
        let coarse = grid_of(max_cells()).is_some_and(|finest| count(finest.cells) > DRAFT_CELLS);
        let Some((cells, key, fewer)) = within(if coarse { DRAFT_CELLS } else { max_cells() }, true) else { return false };
        (grid, asked, drafted) = (cells, key, coarse || fewer);
    }
    let mut limit = None;
    let mut work = max_work(draft);
    let art = loop {
        let fewer = match art(g, &own, &grid, sampling, work) {
            Ok(Some(art)) => break art,
            Ok(None) => return false,
            Err(NoPicture::TooMuchWork { fewer }) => fewer.min(count(grid.cells) / 4),
            Err(NoPicture::Failed) => return first_stop(ctx, (renderer, made)),
        };
        let Some(coarser) = (fewer >= LEAST_CELLS).then(|| grid_of(fewer)).flatten() else {
            if draft {
                renderer.stats.drafted += 1;
                renderer.stats.moved += 1;
            }
            return first_stop(ctx, (renderer, made));
        };
        (grid, limit, drafted) = (coarser, Some(fewer), draft);
        work /= 2;
    };
    if let Some(limit) = limit {
        keep_limit(asked, limit);
        static WARNING: Once = Once::new();
        WARNING.call_once(|| {
            log::warn!("A contour gradient on a dense outline is drawn at a lower resolution, and thin parts of it may be missing.");
        });
    }
    // A draft is drawn again once the drag ends, and that frame counts the gradient if it is still
    // drawn at a lower resolution.
    if !draft && (grid.lowered || known || limit.is_some()) {
        renderer.stats.add_contours(ContourCounts::REDUCED);
    }
    if drafted {
        renderer.stats.drafted += 1;
        renderer.stats.moved += 1;
    } else if grid.lowered {
        renderer.stats.view_sized += 1;
    }
    let sampler = ImageSampler { x_extend: Extend::Pad, y_extend: Extend::Pad, quality: ImageQuality::Medium, alpha: 1.0 };
    ctx.set_paint(Image { image: ImageSource::Pixmap(art.pixels), sampler });
    ctx.set_paint_transform(place * grid.to_cells.inverse() * Affine::translate((art.cells.x0 as f64, art.cells.y0 as f64)));
    if let Some(edge) = &art.outer_edge {
        fill_near_shown(ctx, thin, (&(place * edge.as_ref()), FillRule::NonZero), (renderer, made));
    } else if art.field.is_outward() {
        ctx.set_fill_rule(Fill::NonZero);
        fill_near(ctx, &bounds.to_path(0.0), (renderer, made));
    } else {
        fill_near_shown(ctx, thin, (path, rule), (renderer, made));
    }
    ctx.reset_paint_transform();
    false
}

/// Fill a path near the view, with smooth thin shapes or with widened strips that meet.
fn fill_near_shown(
    ctx: &mut RenderContext,
    (view, beside): (Option<Affine>, bool),
    (path, rule): (&BezPath, FillRule),
    (renderer, made): (&mut Renderer, bool),
) {
    let path = near_path(ctx, path);
    if let (Some(view), true) = (view, beside) {
        let (path, rule) = crate::thin::shown(view, path, Outline::Fill(rule));
        ctx.set_fill_rule(crate::paint::fill_rule(rule));
        renderer.fill_counted(ctx, &path, made);
    } else {
        crate::thin::fill(ctx, view, path, Outline::Fill(rule), |ctx, path| renderer.fill_counted(ctx, path, made));
    }
}

/// Fill the part of `path` near the target with the current paint and fill rule.
fn fill_near(ctx: &mut RenderContext, path: &BezPath, (renderer, made): (&mut Renderer, bool)) {
    let path = near_path(ctx, path);
    renderer.fill_counted(ctx, &path, made);
}

/// Cut `path` to the guard band if it reaches far past the render target.
fn near_path<'a>(ctx: &RenderContext, path: &'a BezPath) -> Cow<'a, BezPath> {
    let view = *ctx.transform();
    let control = path.control_box();
    let target = Rect::new(0.0, 0.0, f64::from(ctx.width()), f64::from(ctx.height()));
    let visible = view.inverse().transform_rect_bbox(target);
    if guard::needs_cut(control, view)
        && crate::node_checks::device_bounds(view.transform_rect_bbox(control))
        && visible.is_finite()
        && let Some(tolerance) = view_cut_tolerance(view)
    {
        Cow::Owned(guard::clip_fill(path, guard::band(visible, 0.0), tolerance))
    } else {
        Cow::Borrowed(path)
    }
}

/// The key of a picture of paint `k` ([`key`]) with the cells of `grid`, and whether it is a draft.
fn request(k: u64, grid: &Grid, draft: bool) -> u64 {
    let mut key = DefaultHasher::new();
    let Cells { x0, y0, x1, y1 } = grid.cells;
    (k, [x0, y0, x1, y1], draft).hash(&mut key);
    key.finish()
}

/// The most cells for what `asked` asks for ([`request`]), when it took too much work with more.
fn limit_of(asked: u64) -> Option<usize> {
    LIMITS.with(|limits| {
        let mut limits = limits.borrow_mut();
        let tick = limits.tick();
        limits.get(&asked, tick).copied()
    })
}

/// Keep `cells` as the most cells for what `asked` asks for ([`request`]).
fn keep_limit(asked: u64, cells: usize) {
    LIMITS.with(|limits| {
        let mut limits = limits.borrow_mut();
        let tick = limits.tick();
        limits.insert(asked, cells, LIMIT_BYTES, tick);
    });
}

/// The kept picture of paint `k` that has every one of `cells`.
fn showing(k: u64, cells: Cells) -> Option<ContourArt> {
    PICTURES.with(|pictures| {
        let mut cache = pictures.borrow_mut();
        let frame = FRAME.get();
        (0..PARTS).find_map(|part| cache.get_if(&k.wrapping_add(part), frame, |art| art.cells.intersect(cells) == cells).cloned())
    })
}

/// Where to keep a picture of `cells` of paint `k`, which no kept picture shows, with the picture
/// it replaces: the one with most of the cells, but not one that this frame drew while there is
/// room for another. Copies of a shape that show different parts of it then keep a picture each.
/// Any kept picture of the paint comes last.
fn replaced(k: u64, cells: Cells) -> (u64, Option<ContourArt>, Option<ContourArt>) {
    PICTURES.with(|pictures| {
        let mut cache = pictures.borrow_mut();
        let frame = FRAME.get();
        let (mut any, mut free) = (None, None);
        let mut best: Option<((bool, usize), u64, ContourArt)> = None;
        for part in (0..PARTS).map(|part| k.wrapping_add(part)) {
            let mut art = None;
            // Refused, so that looking at a picture does not keep it longer.
            cache.get_if(&part, frame, |kept| {
                art = Some(kept.clone());
                false
            });
            let Some(art) = art else {
                free = free.or(Some(part));
                continue;
            };
            let rank = (art.drawn.get() != frame, count(art.cells.intersect(cells)));
            any = any.or_else(|| Some(art.clone()));
            if best.as_ref().is_none_or(|(most, ..)| rank > *most) {
                best = Some((rank, part, art));
            }
        }
        match (best, free) {
            (Some(((false, _), ..)) | None, Some(free)) => (free, None, any),
            (Some((_, part, art)), _) => (part, Some(art), any),
            (None, None) => (k, None, any),
        }
    })
}

/// Whether a kept picture of `g` on `path` has every cell of `grid`.
fn shows(g: &GradientPaint, path: &BezPath, grid: &Grid, sampling: Sampling) -> bool {
    showing(key(g, path, grid, sampling, &cms::active()), grid.cells).is_some()
}

/// Why there is no picture.
#[derive(Debug)]
enum NoPicture {
    /// The contour cannot be sampled.
    Failed,
    /// Its cells take more work than allowed; about `fewer` take less than half of it.
    TooMuchWork { fewer: usize },
}

impl From<ContourRasterError> for NoPicture {
    fn from(_: ContourRasterError) -> Self {
        Self::Failed
    }
}

/// The picture of `g` on `path` for the cells of `grid`, from the kept one where it has them, made
/// with at most `max_work`. `Ok(None)` when the path fills nothing.
fn art(g: &GradientPaint, path: &BezPath, grid: &Grid, sampling: Sampling, max_work: usize) -> Result<Option<ContourArt>, NoPicture> {
    let cms = cms::active();
    let k = key(g, path, grid, sampling, &cms);
    if let Some(art) = showing(k, grid.cells) {
        art.drawn.set(FRAME.get());
        return Ok(Some(art));
    }
    let (k, kept, any) = replaced(k, grid.cells);
    let (field, outer_edge) = match &any {
        Some(art) => (art.field.clone(), art.outer_edge.clone()),
        None => {
            let Some(field) = ContourField::new(g, path, sampling.even_odd, grid.scale, sampling.fill, &|c| sampling.ink.rgb(c))? else {
                return Ok(None);
            };
            let wanted = field.is_outward() && (sampling.hard_edges || path.elements().len() <= MAX_EDGE_ELEMENTS);
            let outer_edge = if wanted { field.outer_edge(grid.edge_scale) } else { None };
            // Cells that the edge fades over are not hard ones.
            if outer_edge.is_none() && field.is_outward() && sampling.hard_edges {
                return Err(NoPicture::Failed);
            }
            (Arc::new(field), outer_edge.map(Arc::new))
        }
    };
    let soft = field.is_outward() && outer_edge.is_none();
    let take = |cells, max_work| sample(&field, grid.to_cells, (cells, soft), kept.as_ref(), max_work).map(|pixels| (cells, pixels));
    let window = kept.as_ref().map_or(grid.cells, |art| grid.window(art.cells));
    // Cells past the view, which join it to what the picture had, get half the work. Without them
    // the view alone may be within the limit.
    let joined = (window != grid.cells).then(|| take(window, max_work / 2).ok()).flatten();
    let taken = joined.map_or_else(|| take(grid.cells, max_work), Ok);
    let (cells, pixels) = taken.map_err(|fewer| NoPicture::TooMuchWork { fewer })?;
    let bytes = std::mem::size_of_val(pixels.data()) + field.bytes() + outer_edge.as_deref().map_or(0, lru::path_bytes);
    let art = ContourArt { field, outer_edge, cells, pixels: Arc::new(pixels), drawn: Rc::new(FRAME.get().into()), _cms: Arc::downgrade(&cms) };
    PICTURES.with(|pictures| {
        pictures.borrow_mut().insert(k, art.clone(), bytes, FRAME.get());
    });
    Ok(Some(art))
}

/// `cells` of the grid `to_cells` as pixels. The ones that `kept`, a picture on the same grid, has
/// are copied. With `soft`, the edge of the paint fades over the cells it crosses. The error, when
/// the others take more than `max_work`, is how many cells to take instead with half of it.
fn sample(field: &ContourField, to_cells: Affine, (cells, soft): (Cells, bool), kept: Option<&ContourArt>, max_work: usize) -> Result<Pixmap, usize> {
    let mut data = vec![PremulRgba8 { r: 0, g: 0, b: 0, a: 0 }; count(cells)];
    let shared = kept.map(|art| (art, art.cells.intersect(cells))).filter(|(_, shared)| !shared.is_empty());
    let missing = if let Some((art, shared)) = shared {
        for y in shared.y0..shared.y1 {
            let (from, to) = (art.cells.index(shared.x0, y), cells.index(shared.x0, y));
            let width = shared.width();
            if let (Some(from), Some(to)) = (art.pixels.data().get(from..from + width), data.get_mut(to..to + width)) {
                to.copy_from_slice(from);
            }
        }
        [
            Cells { y1: shared.y0, ..cells },
            Cells { y0: shared.y1, ..cells },
            Cells { x1: shared.x0, y0: shared.y0, y1: shared.y1, ..cells },
            Cells { x0: shared.x1, y0: shared.y0, y1: shared.y1, ..cells },
        ]
    } else {
        let none = Cells { x1: cells.x0, ..cells };
        [cells, none, none, none]
    };
    let mut given = 0usize;
    let mut left = max_work;
    for part in missing {
        let work = field.colors(to_cells, part, soft, left, |x, y, cell| {
            given += 1;
            #[cfg(test)]
            SAMPLED_CELLS.with(|n| n.set(n.get() + 1));
            let [r, g, b, a] = cell.rgba;
            let premul = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
            if let Some(pixel) = data.get_mut(cells.index(x, y)) {
                *pixel = PremulRgba8 { r: premul(r), g: premul(g), b: premul(b), a };
            }
        });
        let Some(work) = work else {
            let all: usize = missing.into_iter().map(count).sum();
            // The next attempt has half the work.
            return Err(field.fewer_cells(count(cells), 0.5 * given as f64 / all.max(1) as f64, max_work / 2));
        };
        left = left.saturating_sub(work);
    }
    // `Grid::new` keeps both sides within `u16`, and `Grid::window` takes each from one of its grids.
    Ok(Pixmap::from_parts(data, cells.width() as u16, cells.height() as u16))
}

/// Fill a path by its rule with the first stop of `g`. Returns true when it painted.
fn fallback(
    ctx: &mut RenderContext,
    g: &GradientPaint,
    (path, rule): (&BezPath, FillRule),
    ink: Ink,
    thin: (Option<Affine>, bool),
    count: (&mut Renderer, bool),
) -> bool {
    let Some(stop) = g.gradient.stops.first() else { return false };
    if !crate::node_checks::device_bounds(ctx.transform().transform_rect_bbox(path.control_box())) {
        return false;
    }
    static WARNING: Once = Once::new();
    WARNING.call_once(|| log::warn!("A contour gradient could not be rasterized. The canvas uses its first stop."));
    ctx.set_paint(ink.color(&stop.color, stop.opacity));
    fill_near_shown(ctx, thin, (path, rule), count);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::{Color, ContourCorners, ContourDirection, Gradient, GradientKind, GradientStop};

    const SAMPLING: Sampling = Sampling { fill: true, even_odd: false, hard_edges: false, ink: Ink::Display };

    fn paint(direction: ContourDirection) -> GradientPaint {
        let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        GradientPaint {
            contour: Some(ContourGradient { distance: 12.0, direction, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
        }
    }

    #[test]
    fn contour_cache_reserves_its_color_context_address_until_eviction() {
        let paint = paint(ContourDirection::Inward);
        let shape = Rect::new(5.0, 5.0, 40.0, 40.0);
        let path = shape.to_path(0.1);
        let grid = Grid::new(Affine::IDENTITY, shape, Rect::new(0.0, 0.0, 50.0, 50.0), MAX_CELLS).unwrap();
        let first = Arc::new(cms::Cms::default());
        let second = Arc::new(cms::Cms::default());
        let render =
            |context: &Arc<cms::Cms>| cms::with_active(context.clone(), || art(&paint, &path, &grid, SAMPLING, MAX_WORK).unwrap().unwrap().pixels);
        let image = render(&first);
        assert!(Arc::ptr_eq(&image, &render(&first)), "the same color context reuses the image");
        assert!(!Arc::ptr_eq(&image, &render(&second)), "a different context gets a new image");
        assert!(Arc::weak_count(&first) > 0, "the cached image keeps the context address reserved");
        assert_eq!(Arc::strong_count(&first), 1, "the cache permits the context itself to be dropped");
    }

    /// On the ink planes, dither's noise adds no cyan or yellow to a magenta gradient.
    #[test]
    fn a_dithered_picture_has_only_the_inks_of_its_gradient() {
        let shape = Rect::new(5.0, 5.0, 45.0, 45.0);
        let grid = Grid::new(Affine::IDENTITY, shape, Rect::new(0.0, 0.0, 50.0, 50.0), MAX_CELLS).unwrap();
        let picture = |dither: bool| {
            let mut g = paint(ContourDirection::Inward);
            g.gradient.dither = dither;
            g.gradient.stops = vec![GradientStop::new(0.0, Color::cmyk(0.0, 1.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.5, 0.0, 0.0))];
            art(&g, &shape.to_path(0.1), &grid, Sampling { ink: Ink::Cmy, ..SAMPLING }, MAX_WORK).unwrap().unwrap().pixels
        };
        let (plain, dithered) = (picture(false), picture(true));
        assert!(plain.data() != dithered.data(), "the magenta has noise");
        assert_eq!(dithered.data().iter().filter(|p| [p.r, p.b] != [p.a; 2]).count(), 0, "cyan and yellow stay without ink");
    }

    /// Round and sharp corners do not share a picture on the same grid.
    #[test]
    fn each_kind_of_corner_has_its_own_picture() {
        let round = paint(ContourDirection::Outward);
        let mut sharp = round.clone();
        sharp.contour = sharp.contour.map(|c| ContourGradient { corners: ContourCorners::Sharp, ..c });
        let shape = Rect::new(20.0, 20.0, 40.0, 40.0);
        let grid = Grid::new(Affine::IDENTITY, shape.inflate(12.0, 12.0), Rect::new(0.0, 0.0, 60.0, 60.0), MAX_CELLS).unwrap();
        let picture = |g| art(g, &shape.to_path(0.1), &grid, SAMPLING, MAX_WORK).unwrap().unwrap().pixels;
        let first = picture(&round);
        assert!(first.data() != picture(&sharp).data(), "the corners differ");
        assert!(Arc::ptr_eq(&first, &picture(&round)), "the round picture is kept");
    }

    /// A square's box grows by the contour distance alone, and a moved shape or another distance has
    /// its own box.
    #[test]
    fn the_box_of_sharp_corners_follows_the_shape() {
        let sharp = |distance| ContourGradient { distance, direction: ContourDirection::Outward, corners: ContourCorners::Sharp };
        let near = |a: Rect, b: Rect| (a.origin() - b.origin()).hypot() < 1e-6 && (a.size() - b.size()).to_vec2().hypot() < 1e-6;
        for (at, distance) in [(0.0, 50.0), (0.0, 20.0), (1000.1, 50.0)] {
            let square = Rect::from_origin_size((at, at), (40.0, 40.0));
            let painted = contour_box(sharp(distance), &square.to_path(0.1));
            assert!(near(painted, square.inflate(distance, distance)), "{painted:?} at {at}, {distance} away");
        }
    }

    /// Cells sampled so far.
    fn sampled_cells() -> usize {
        SAMPLED_CELLS.with(std::cell::Cell::get)
    }

    /// A frame that fills the cache keeps its first two pictures for the next frame.
    #[test]
    fn a_frame_past_the_picture_budget_samples_only_the_missing_picture() {
        let paint = paint(ContourDirection::Inward);
        let target = Rect::new(0.0, 0.0, 160.0, 40.0);
        let squares = [4.0, 54.0, 104.0].map(|x| {
            let bounds = Rect::from_origin_size((x, 4.0), (32.0, 32.0));
            let grid = Grid::new(Affine::IDENTITY, bounds, target, MAX_CELLS).unwrap();
            (bounds.to_path(0.1), grid)
        });
        let (path, grid) = &squares[0];
        let cells = count(grid.cells);
        let field = ContourField::new(&paint, path, false, grid.scale, true, &Color::to_rgb).unwrap().unwrap();
        let bytes = cells * std::mem::size_of::<PremulRgba8>() + field.bytes();
        let context = Arc::new(cms::Cms::default());
        let [a, b, c] = squares.each_ref().map(|(path, grid)| key(&paint, path, grid, SAMPLING, &context));
        assert!(a != b && b != c && a != c);
        let usual = PICTURES.with(|c| c.replace(FrameCache::new(2 * bytes, usize::MAX)));
        let draw = || {
            begin_frame();
            let before = sampled_cells();
            for (path, grid) in &squares {
                art(&paint, path, grid, SAMPLING, MAX_WORK).unwrap().unwrap();
            }
            sampled_cells() - before
        };
        let (first, second) = cms::with_active(context, || (draw(), draw()));
        PICTURES.with(|c| c.replace(usual));
        assert_eq!(first, 3 * cells);
        assert_eq!(second, cells);
    }

    /// A standalone node render lets an earlier node's picture make room in the cache.
    #[test]
    fn a_node_render_can_keep_its_picture_in_a_full_cache() {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, Document, Node};

        let bounds = Rect::new(0.0, 0.0, 32.0, 32.0);
        let shape = craft_geom::shapes::rectangle(bounds);
        let target = Rect::new(0.0, 0.0, 48.0, 48.0);
        let grid = Grid::new(Affine::IDENTITY, bounds, target, MAX_CELLS).unwrap();
        let first = paint(ContourDirection::Inward);
        let field = ContourField::new(&first, &shape.to_bezpath(), false, grid.scale, true, &Color::to_rgb).unwrap().unwrap();
        let bytes = count(grid.cells) * std::mem::size_of::<PremulRgba8>() + field.bytes();
        let mut second = first.clone();
        second.gradient.stops[0].color = Color::WHITE;
        second.gradient.stops[1].color = Color::BLACK;
        let mut doc = Document::new(48.0, 48.0);
        let [a, b] = [first, second].map(|paint| {
            let id = doc.alloc_id();
            let look = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
            doc.insert(doc.default_layer(), 0, Node::path(id, shape.clone(), look)).unwrap();
            id
        });
        let usual = PICTURES.with(|c| c.replace(FrameCache::new(bytes, usize::MAX)));
        let mut renderer = Renderer::new();
        let mut draw = |id| {
            let before = sampled_cells();
            renderer.render_node(&doc, doc.node_arc(id).unwrap(), 48, 48, Affine::IDENTITY).unwrap();
            sampled_cells() - before
        };
        let (first, second, again) = cms::with_active(Arc::new(cms::Cms::default()), || (draw(a), draw(b), draw(b)));
        PICTURES.with(|c| c.replace(usual));
        assert!(first > 0 && second > 0, "each node samples its own gradient");
        assert_eq!(again, 0, "the second node's picture is kept");
    }

    /// The grid of a view of a 300 pt square, 16 times enlarged and panned by `x` pixels, on a target
    /// `width` pixels wide.
    fn enlarged(paint: &GradientPaint, x: f64, width: f64) -> Grid {
        let bounds = paint.contour().unwrap().bounds(Rect::new(0.0, 0.0, 300.0, 300.0));
        Grid::new(Affine::translate((-x, -100.0)) * Affine::scale(16.0), bounds, Rect::new(0.0, 0.0, width, 500.0), MAX_CELLS).unwrap()
    }

    /// A small pan of an enlarged shape samples nothing, a larger one only what comes into view, and
    /// the picture is the one that a view without a kept picture gets.
    #[test]
    fn a_pan_samples_only_the_cells_that_come_into_view() {
        for direction in [ContourDirection::Inward, ContourDirection::Outward] {
            let paint = paint(direction);
            let path = Rect::new(0.0, 0.0, 300.0, 300.0).to_path(0.1);
            let sampled = |x: f64| {
                begin_frame();
                let before = sampled_cells();
                let art = art(&paint, &path, &enlarged(&paint, x, 700.0), SAMPLING, MAX_WORK).unwrap().unwrap();
                (art, sampled_cells() - before)
            };
            let forget = || PICTURES.with(|c| c.borrow_mut().clear());
            forget();
            let (_, first) = sampled(20.0);
            assert_eq!(first, count(enlarged(&paint, 20.0, 700.0).cells), "{direction:?}: the first view samples each cell once");
            assert_eq!(sampled(30.0).1, 0, "{direction:?}: a small pan");
            let (panned, new) = sampled(220.0);
            assert!(new > 0 && new < first / 2, "{direction:?}: a larger pan sampled {new} cells of {first}");
            forget();
            let (fresh, _) = sampled(220.0);
            assert_eq!(panned.cells, fresh.cells);
            assert!(panned.pixels.data() == fresh.pixels.data(), "{direction:?}: the panned picture is the fresh one");
        }
    }

    /// The canvas draws the strip that a pan exposes on a target of its own, and the whole view once
    /// it is still. The strip keeps the picture of the view, so the whole view samples nothing again.
    #[test]
    fn the_strip_of_a_pan_extends_the_picture_of_the_view() {
        let paint = paint(ContourDirection::Inward);
        let path = Rect::new(0.0, 0.0, 300.0, 300.0).to_path(0.1);
        let draw = |grid: &Grid| {
            begin_frame();
            let before = sampled_cells();
            art(&paint, &path, grid, SAMPLING, MAX_WORK).unwrap().unwrap();
            sampled_cells() - before
        };
        let view = draw(&enlarged(&paint, 20.0, 1400.0));
        // The view panned by 300 pixels: its last 320 pixels, then all of it.
        let strip = draw(&enlarged(&paint, 320.0 + 1080.0, 320.0));
        assert!(strip > 0 && strip < view / 2, "the strip sampled {strip} cells of {view}");
        assert_eq!(draw(&enlarged(&paint, 320.0, 1400.0)), 0, "the still view");
        // A small target far from the picture does not sample the cells between them.
        let far = enlarged(&paint, 4000.0, 100.0);
        assert_eq!(draw(&far), count(far.cells), "a view far away");
    }

    /// A document with a square of 400 pt, its corner at `at`, painted with a contour gradient.
    fn square(at: craft_geom::Point) -> vectorcraft_doc::Document {
        filled(craft_geom::shapes::rectangle(Rect::from_origin_size(at, (400.0, 400.0))))
    }

    /// A document with `shape` painted with a contour gradient.
    fn filled(shape: craft_geom::PathData) -> vectorcraft_doc::Document {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, Document, Node};

        let mut doc = Document::new(400.0, 400.0);
        let look = Appearance::basic(Paint::Gradient(Box::new(paint(ContourDirection::Inward))), Paint::None, 0.0);
        let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
        doc.insert(Some(layer), 0, Node::path(id, shape, look)).unwrap();
        doc
    }

    /// A blur over a draft's first-stop fallback is drawn again in the still frame.
    #[test]
    fn a_blurred_draft_fallback_is_drawn_again_in_the_still_frame() {
        let mut doc = filled(craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 76.0, 76.0)));
        let id = doc.layers[0].children().unwrap()[0].id;
        doc.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "blur.gaussian".into(),
            params: serde_json::json!({"radius": 3.0}),
            visible: true,
        });

        let usual = WORK_LIMITS.replace((MAX_WORK, 0));
        forget_pictures();
        let mut renderer = Renderer::new();
        let options = crate::RenderOptions { interacting: true, ..Default::default() };
        renderer.render(&doc, 96, 96, Affine::IDENTITY, &options);
        let draft = renderer.stats;
        renderer.render(&doc, 96, 96, Affine::IDENTITY, &Default::default());
        let still = renderer.stats;
        WORK_LIMITS.set(usual);
        forget_pictures();

        assert!(draft.drafted > 0);
        assert!(draft.contour_fallbacks > 0);
        assert_eq!(still.contour_fallbacks, 0);
    }

    /// A picture that only a later ink pass drew as a draft or with larger cells counts for the frame.
    #[test]
    fn a_draft_of_a_later_ink_pass_counts() {
        let mut renderer = Renderer::new();
        (renderer.stats.drafted, renderer.stats.moved, renderer.stats.view_sized) = (1, 1, 2);
        renderer.stats.contour_reduced = 1;
        renderer.keep_pass_stats(FrameStats::default());
        let stats = renderer.stats;
        assert_eq!((stats.drafted, stats.moved, stats.contour_reduced), (1, 1, 1));
        assert!(stats.view_sized > 0 && stats.view_sized_bounds().is_none(), "the whole frame is drawn again");
        renderer.keep_pass_stats(stats);
        assert_eq!((renderer.stats.drafted, renderer.stats.moved, renderer.stats.view_sized), (1, 1, stats.view_sized), "a pass that adds none");
    }

    /// Long bars that the view squeezes along their length, all about as near to every cell, take
    /// larger cells and not the first color. The next frame knows how many cells it can take, and a
    /// frame of a drag takes fewer.
    #[test]
    fn a_dense_outline_past_the_work_limit_takes_larger_cells() {
        let bar = |i: u32| Rect::from_origin_size((0.0, 2.0 * f64::from(i)), (1e6, 1.0)).to_path(0.1);
        let bars: BezPath = (0..500).flat_map(bar).collect();
        let doc = filled(craft_geom::PathData::from_bezpath(&bars));
        let view = Affine::scale_non_uniform(512e-6, 0.256);
        let frame = |interacting| {
            let before = sampled_cells();
            let options = crate::RenderOptions { interacting, ..Default::default() };
            let mut renderer = Renderer::new();
            renderer.render(&doc, 512, 256, view, &options);
            let stats = renderer.stats;
            (sampled_cells() - before, [stats.view_sized, stats.drafted, stats.moved, stats.contour_fallbacks, stats.contour_reduced])
        };
        let forget = || PICTURES.with(|c| c.borrow_mut().clear());
        forget();
        WORK_LIMITS.with(|l| l.set((1 << 21, 1 << 20)));
        let (first, stats) = frame(false);
        assert!(first > 0 && first < 512 * 256 / 10, "a still frame sampled {first} cells");
        assert_eq!(stats, [1, 0, 0, 0, 1], "a still frame");
        assert_eq!(frame(false), (0, [1, 0, 0, 0, 1]), "the picture is kept");
        assert_eq!(frame(true), (0, [1, 0, 0, 0, 1]), "a drag that leaves the paint as it is");
        forget();
        let (again, stats) = frame(false);
        assert!(again > 0 && again < first, "a frame that knows the limit sampled {again} cells, the first one {first}");
        assert_eq!(stats, [1, 0, 0, 0, 1], "a frame that knows the limit");
        forget();
        let (drag, stats) = frame(true);
        assert!(drag > 0, "a drag samples a picture of its own");
        assert_eq!(stats, [0, 1, 1, 0, 0], "a drag");
        WORK_LIMITS.with(|l| l.set((MAX_WORK, DRAFT_WORK)));
    }

    /// A shape that moved by any distance is drawn from the picture it had.
    #[test]
    fn a_moved_shape_samples_nothing() {
        let sampled = |x: f64, y: f64| {
            let before = sampled_cells();
            Renderer::new().render(&square((x, y).into()), 900, 900, Affine::scale(1.5), &crate::RenderOptions::default());
            sampled_cells() - before
        };
        PICTURES.with(|c| c.borrow_mut().clear());
        assert!(sampled(20.0, 30.0) > 0);
        assert_eq!(sampled(20.0 + 1.0 / 3.0, 30.0 + 0.7), 0);
        assert_eq!(sampled(100.1, 77.7), 0);
        // Far from the origin, the size of a moved shape differs in its last bits.
        let differs = |at: f64| (at + 400.0) - at != 400.0;
        let far: Vec<f64> = (1..200).map(|i| f64::from(i) * 10.7).filter(|at| differs(*at)).take(3).collect();
        assert_eq!(far.len(), 3);
        for at in far {
            let before = sampled_cells();
            let view = Affine::scale(1.5) * Affine::translate((-at, -at));
            Renderer::new().render(&square((at, at).into()), 900, 900, view, &crate::RenderOptions::default());
            assert_eq!(sampled_cells(), before, "moved to {at}");
        }
    }

    /// An edit too small to see keeps the picture, but one that the view enlarges gets its own.
    #[test]
    fn an_edit_that_the_view_shows_gets_a_picture_of_its_own() {
        let paint = paint(ContourDirection::Inward);
        let context = Arc::new(cms::Cms::default());
        let notched = |zoom: f64, x: f64| {
            let mut path = BezPath::new();
            path.move_to((0.0, 0.0));
            [(10.0, 0.0), (10.0, 10.0), (x, 5.0), (0.0, 10.0)].into_iter().for_each(|p| path.line_to(p));
            path.close_path();
            let view = Affine::scale(zoom) * Affine::translate((-0.5, -5.0));
            let grid = Grid::new(view, Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(0.0, 0.0, 100.0, 100.0), MAX_CELLS).unwrap();
            key(&paint, &path, &grid, SAMPLING, &context)
        };
        assert_eq!(notched(1.0, 0.5), notched(1.0, 0.500_000_4), "less than a millionth of a pixel");
        assert_ne!(notched(1e8, 0.5), notched(1e8, 0.500_000_4), "40 pixels");
    }

    /// Two copies of a shape that show different parts of it each keep their picture, so the next
    /// frame samples nothing.
    #[test]
    fn copies_that_show_different_parts_keep_a_picture_each() {
        let mut doc = square((-400.0, 0.0).into());
        let right = square(craft_geom::Point::ORIGIN).layers[0].children().unwrap()[0].clone();
        let mut right = (*right).clone();
        right.id = doc.alloc_id();
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, right).unwrap();
        let mut renderer = Renderer::new();
        let mut sampled = |x: f64| {
            let before = sampled_cells();
            renderer.render(&doc, 900, 900, Affine::translate((450.0 - x, 0.0)) * Affine::scale(5.0), &crate::RenderOptions::default());
            sampled_cells() - before
        };
        PICTURES.with(|c| c.borrow_mut().clear());
        let first = sampled(0.0);
        assert!(first > 0);
        assert_eq!(sampled(0.0), 0, "the same view again");
        let panned = sampled(200.0);
        assert!(panned > 0 && panned < first, "a pan sampled {panned} cells of {first}");
        assert_eq!(sampled(200.0), 0, "the panned view again");
    }

    /// A drag samples a bounded number of cells for each frame, and the still frame after it all of
    /// them. A drag that leaves the paint as it is draws the still picture.
    #[test]
    fn an_interaction_samples_a_draft_until_the_picture_is_kept() {
        let doc = square(craft_geom::Point::ORIGIN);
        let frame = |interacting| {
            let before = sampled_cells();
            let options = crate::RenderOptions { interacting, ..Default::default() };
            let mut renderer = Renderer::new();
            renderer.render(&doc, 2000, 2000, Affine::scale(5.0), &options);
            assert_eq!(renderer.stats.moved, renderer.stats.drafted, "no raster made over a draft is kept for a still frame");
            (sampled_cells() - before, renderer.stats.drafted)
        };
        PICTURES.with(|c| c.borrow_mut().clear());
        let (drag, drafted) = frame(true);
        assert!(drag > 0 && drag <= DRAFT_CELLS && drafted == 1, "a drag sampled {drag} cells for {drafted} drafts");
        let (still, drafted) = frame(false);
        assert!(still >= 2000 * 2000 && drafted == 0, "a still frame has a cell for each pixel");
        assert_eq!(frame(true), (0, 0), "a drag that changes nothing in the paint");
    }

    /// The cells follow the view and not the size of the shape, whatever its turn, and stay within
    /// the limit for the largest render target.
    #[test]
    fn a_grid_holds_the_view_at_its_resolution_within_the_limit() {
        let bounds = Rect::new(-2000.0, -2000.0, 2000.0, 2000.0);
        let (width, height) = (1200.0, 800.0);
        let target = Rect::new(0.0, 0.0, width, height);
        for (zoom, turn) in [(1.0, 0.0), (10.0, 0.0), (640.0, 0.7)] {
            let view = Affine::translate((600.0, 400.0)) * Affine::rotate(turn) * Affine::scale(zoom);
            let grid = Grid::new(view, bounds, target, MAX_CELLS).unwrap();
            assert!(grid.scale >= zoom, "{zoom}: {} cells a unit", grid.scale);
            let room = |pixels: f64| (pixels * 1.2 + 2.0 * TILE + 4.0) as usize;
            assert!(grid.cells.width() <= room(width) && grid.cells.height() <= room(height), "{zoom}: {:?}", grid.cells);
        }
        let side = f64::from(crate::options::MAX_CONTEXT_SIDE);
        let whole = Affine::scale(side / 4000.0) * Affine::translate((2000.0, 2000.0));
        let grid = Grid::new(whole, bounds, Rect::new(0.0, 0.0, side, side), MAX_CELLS).unwrap();
        assert!(count(grid.cells) <= MAX_CELLS && grid.scale < side / 4000.0, "{:?}", grid.cells);
        assert!(Grid::new(Affine::translate((9000.0, 0.0)), bounds, target, MAX_CELLS).is_none(), "off the target");
        assert!(Grid::new(Affine::scale_non_uniform(1.0, 0.0), bounds, target, MAX_CELLS).is_none(), "a flat view");
        let nearly_flat = Affine::new([1.0, 1.0, 1.0, 1.0 + 1e-8, 0.0, 0.0]);
        assert!(Grid::new(nearly_flat, bounds, target, MAX_CELLS).is_some(), "a nearly flat view still shows a strip");
    }

    /// A grid of few cells spends them on the part in view, and keeps the scale of the finest grid
    /// for the edge of the paint.
    #[test]
    fn a_grid_of_few_cells_still_follows_the_view() {
        let bounds = Rect::new(-2000.0, -2000.0, 2000.0, 2000.0);
        let grid = |max_cells| {
            let view = Affine::translate((600.0, 400.0)) * Affine::scale(100.0);
            Grid::new(view, bounds, Rect::new(0.0, 0.0, 1200.0, 800.0), max_cells).unwrap()
        };
        let (fine, coarse) = (grid(MAX_CELLS), grid(10_000));
        // The view is 12 points wide.
        assert!(count(coarse.cells) <= 10_000 && coarse.scale * 12.0 > 40.0, "{} cells a point", coarse.scale);
        assert!(coarse.scale < fine.scale && coarse.lowered);
        assert_eq!(coarse.edge_scale, fine.scale);
    }

    /// A picture that is extended stays within the limit of its grid, so drafts stay small however
    /// the parts in view of the frames of a drag combine.
    #[test]
    fn an_extended_picture_stays_within_the_limit_of_its_grid() {
        let kept = Cells { x0: 0, y0: 0, x1: 1900, y1: 1000 };
        let seen = Cells { x0: 0, y0: 0, x1: 1000, y1: 2000 };
        let all = Cells { x0: 0, y0: 0, x1: 4000, y1: 4000 };
        let window = |max_cells| {
            let grid = Grid { to_cells: Affine::IDENTITY, scale: 1.0, edge_scale: 1.0, cells: seen, all, max_cells, lowered: false };
            grid.window(kept)
        };
        assert_eq!(window(MAX_CELLS), Cells { x0: 0, y0: 0, x1: 1900, y1: 2000 }, "a still picture keeps what it had");
        assert_eq!(window(DRAFT_CELLS), seen, "a draft that keeps it would pass its limit");
    }

    /// A frame reports a contour whose cells grew to fit the limit of a picture: a part of the frame
    /// drawn on its own would have smaller ones.
    #[test]
    fn a_picture_past_the_limit_depends_on_the_frames_size() {
        let doc = square(craft_geom::Point::ORIGIN);
        let counts = |limit| {
            CELL_LIMIT.with(|l| l.set(limit));
            PICTURES.with(|c| c.borrow_mut().clear());
            let mut renderer = Renderer::new();
            let mut frame = |side| {
                renderer.render(&doc, side, side, Affine::scale(1.0), &crate::RenderOptions::default());
                (renderer.stats.view_sized, renderer.stats.contour_reduced)
            };
            let sizes = (frame(400), frame(100));
            CELL_LIMIT.with(|l| l.set(MAX_CELLS));
            sizes
        };
        assert_eq!(counts(MAX_CELLS), ((0, 0), (0, 0)));
        assert_eq!(counts(300 * 300), ((1, 1), (0, 0)), "the whole frame, then a part of it");
    }
}
