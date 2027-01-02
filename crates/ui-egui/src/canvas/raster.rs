use craft::behavior::{CanvasView, PixelSize};
use craft::platform::clock::monotonic_ms;
use craft::theme::{Srgba, Tokens};
use craft::ui::canvas::{AppPaint, CanvasSpace, RasterDisplay};
use craft::ui::contract::Show as _;
use craft::ui::primitives::ContentPainterCx;
use craft::ui::runtime::env::Env;
use craft::ui::runtime::frame;
use craft::ui::style::StyleCx;
use craft_geom::{Affine, Point, Rect, Vec2};
use egui::{Color32, Ui, pos2, vec2};
pub(crate) use vectorcraft_ui_dialogs::canvas::raster::color_image_owned;
#[cfg(test)]
pub(crate) use vectorcraft_ui_dialogs::canvas::raster::{assert_handed_over, clear_handed_over};

use super::artboards::{artboard_paper, paper_color, shows_artboards, shows_transparency_grid};
use super::cursor::{INKS_RETRY_SECS, STILL_SECS, still_wait};
use super::fill::fill_uncovered;
use super::grid::textured_quad;
use super::guides::guide_color;
use super::{BodyKind, in_gesture};
use crate::doc_windows::Win;
use crate::{CacheKey, VectorcraftApp, caches::PatchCache};

const WORKER_PATCH_BUDGET_MS: f64 = 8.0;
const RENDER_FAILED: &str = "The canvas couldn't draw the document in this view";

/// Whether a CMYK image was left out of what this thread drew since
/// [`vectorcraft_render::decode_failures`] was `failed`, for want of memory for its inks.
fn lacks_inks(failed: u64) -> bool {
    vectorcraft_render::DecodeFailures::since(failed).no_memory_for_inks()
}

/// The pixels of the `w`×`h` frame through `view` to render again for `doc`, when only the document
/// changed, or placed documents' bitmaps were made, since the frame shown (its key `key` but for
/// the revision and [`CacheKey::placed`], and its render options `opts`), and no frame of another
/// document, or of this revision or a later one, is on its way from the worker: those it changed
/// in, and those the objects showing those bitmaps' files cover (`Some(None)`: none), grown to
/// whole eighths of the frame, as long as they are at most half of it. None: render the whole
/// frame. A frame the worker rendered is drawn again here too, so an edit (a Pen drag's curve)
/// shows in the frame it is made in, subject to the measured UI patch budget ([`draw_frame`]).
/// Until there is a UI patch sample, the part's share of the last whole render time must be at
/// most 8 ms. Patching is also skipped when the frame drew raster effects from rasters made before their
/// objects moved ([`crate::CanvasCache::moved`]) or holds pixels copied from the worker's last frame
/// ([`crate::CanvasCache::reused`]): the worker's renderer keeps the rasters of the art's effects,
/// and this thread's doesn't. A web frame with known view-sensitive output bounds can still be
/// patched outside them, accounting for the patch's rounding. Otherwise view-sensitive art or
/// an earlier rejected patch requires a whole render ([`crate::CanvasCache::whole_frames`]).
/// A frame that drew nothing from moved rasters or at a
/// drag's lower resolution can supply the unchanged pixels when a Pen press starts an interaction
/// over a worker frame, even when [`CacheKey::interacting`] and [`CacheKey::dragging`] change.
/// Leaving an interaction still replaces the whole frame. What changed is measured by this thread's renderer: it keeps what
/// it measures (a 3D effect's art) to draw the part again.
pub(super) fn changed_pixels(
    app: &mut VectorcraftApp,
    key: &CacheKey,
    doc: &vectorcraft_doc::Document,
    opts: &vectorcraft_render::RenderOptions,
    view: Affine,
    w: u32,
    h: u32,
) -> Option<Option<[u32; 4]>> {
    let shown_key = app.canvas.key.as_ref()?;
    // The worker keeps its still rasters while the UI thread draws the first edit. Rendering only
    // part of a UI-thread frame could evict its own still rasters before a drag needs them.
    let starting = app.canvas.from_worker && !app.canvas.moved && key.interacting && !shown_key.interacting;
    let (shown, _) = app.canvas.shown.as_ref().filter(|(_, o)| {
        o == opts || starting && vectorcraft_render::RenderOptions { interacting: opts.interacting, dragging: opts.dragging, ..o.clone() } == *opts
    })?;
    // A viewed opacity mask shows its coverage wherever its art reaches, past its object's bounds.
    if opts.mask_view.is_some() {
        return None;
    }
    // The art shown outside a clipping path reaches past the bounds of its clip group, which the
    // changes are measured by.
    if (!std::ptr::eq(std::sync::Arc::as_ptr(shown), doc) || shown_key.placed != key.placed)
        && (opts.shows_clipped_art(shown) || opts.shows_clipped_art(doc))
    {
        return None;
    }
    let (interacting, dragging) = if starting { (shown_key.interacting, shown_key.dragging) } else { (key.interacting, key.dragging) };
    let same_view = *shown_key == CacheKey { revision: shown_key.revision, placed: shown_key.placed, interacting, dragging, ..key.clone() };
    // A frame waiting to render whole (copied pixels, stacks left for later or an image without its
    // inks, drawn here or by the worker) is not patched or kept as it is: it renders whole.
    let worker_kept = app.canvas.from_worker && app.canvas.moved || app.canvas.reused.is_some() || app.canvas.no_inks.is_some();
    // A frame on its way of an older revision is not shown when it arrives ([`show_worker_frame`]).
    let on_its_way = app.canvas.worker.as_ref().and_then(|w| w.pending.as_ref()).is_some_and(|p| p.doc != key.doc || p.revision >= key.revision);
    if !same_view || app.canvas.texture.is_none() || worker_kept || on_its_way {
        return None;
    }
    // The placed documents' files whose bitmaps were made since the frame shown.
    let entry = app.session.documents().iter().find(|d| d.uid as usize == key.doc).and_then(|d| app.canvas.placed_keys.get(&d.uid));
    let placed = placed_changes(entry, shown_key.placed, key.placed, doc, vectorcraft_render::placed_document::made_between)?;
    // Estimate the first worker-frame patch from the whole render. With a sample, draw_frame
    // applies the measured budget after the patch passes the visibility and area checks.
    let budget = if app.canvas.from_worker && app.canvas.patch_renderer.as_ref().and_then(|cache| cache.last_ms).is_none() {
        WORKER_PATCH_BUDGET_MS / app.canvas.last_ms
    } else {
        0.5
    };
    let px = 1.0 / view.determinant().abs().sqrt().max(1e-12);
    match app.canvas.renderer.changed_at(shown, doc, opts, px).and(placed) {
        vectorcraft_render::Changed::Nothing => Some(None),
        vectorcraft_render::Changed::Area(area) => match vectorcraft_render::view_pixels(area, view, w, h) {
            None => Some(None),
            Some([x0, y0, x1, y1]) => {
                let ((x0, x1), (y0, y1)) = (in_steps(x0, x1, w), in_steps(y0, y1, h));
                let patch = Rect::new(f64::from(x0), f64::from(y0), f64::from(x1), f64::from(y1));
                if app.canvas.whole_frames && app.canvas.view_sized_bounds.is_none_or(|bounds| !bounds.intersect(patch).is_zero_area()) {
                    return None;
                }
                // A full draw can use 3D art measured here. Do not rebuild it in the scratch renderer.
                if app.canvas.view_sized_bounds.is_some() && app.canvas.renderer.measured_bytes() > 0 {
                    return None;
                }
                let share = (f64::from(x1 - x0) * f64::from(y1 - y0)) / (f64::from(w) * f64::from(h));
                (share <= budget.min(0.5)).then_some(Some([x0, y0, x1, y1]))
            }
        },
        vectorcraft_render::Changed::Everything => None,
    }
}

fn patch_renderer(slot: &mut Option<PatchCache>) -> &mut vectorcraft_render::Renderer {
    slot.get_or_insert_with(PatchCache::default).renderer.get_or_insert_with(|| {
        let mut renderer = vectorcraft_render::Renderer::new();
        renderer.threads = 0;
        Box::new(renderer)
    })
}

/// `a..b` of `0..n`, grown to whole eighths of `n` and moved back into `0..n`: the parts of a
/// frame rendered again come in few sizes, which keep the contexts the renderer keeps.
fn in_steps(a: u32, b: u32, n: u32) -> (u32, u32) {
    let step = n.div_ceil(8).max(1);
    let len = (b - a).max(1).div_ceil(step).saturating_mul(step).min(n);
    let a = a.min(n - len);
    (a, a + len)
}

/// The most bytes of the last frame the render worker keeps, and of a drag's layers together
/// ([`DragPixels`]): 16 million pixels. A larger frame is not kept, and every frame after it
/// renders whole.
const MAX_KEPT_BYTES: usize = 64 << 20;

/// How far the view of a frame may be from a whole device pixel, in device pixels, for the frame's
/// pixels to be copied.
const WHOLE_PIXEL: f64 = 1e-6;

/// The render worker's last frame, which its next frame can copy pixels from when it holds them,
/// with the document it shows and the layers of the drag in progress ([`DragLayers`]), if any.
pub(crate) struct KeptFrame {
    key: CacheKey,
    opts: vectorcraft_render::RenderOptions,
    view: Affine,
    doc: std::sync::Arc<vectorcraft_doc::Document>,
    pub(crate) pixels: Option<Vec<u8>>,
    tiles: Option<CanvasTiles>,
    drag: Option<Drag>,
}

/// A tool's drag that only moves objects, as the render worker draws it ([`drag_frame`]).
enum Drag {
    /// Its frames are made from these layers.
    Layers(Box<DragLayers>),
    /// Layers can't make the frames of these objects that move, found for the frame with this key:
    /// the drag's frames render whole until the key differs in more than the revision and the
    /// position of the view (after a zoom, say).
    Whole(Vec<vectorcraft_doc::NodeId>, Box<CacheKey>),
}

/// What the frames of a tool's drag that only moves objects are made from ([`drag_frame`]): the
/// frame without the objects that move, rendered once, and those objects rendered once on their own
/// in the part of the frame around them. Each frame of the drag draws that part over the frame
/// without them where the objects have moved to, at the nearest whole device pixel, as
/// [`vectorcraft_render::RenderOptions::interacting`] draws an object's cached effect rasters.
struct DragLayers {
    /// The document the objects were measured in, which the documents of later frames are compared
    /// with.
    doc: std::sync::Arc<vectorcraft_doc::Document>,
    /// The objects that move ([`vectorcraft_render::moved_rigidly`]).
    moved: vectorcraft_render::Moved,
    /// The font and hyphenation inputs before the layers were measured.
    layout_inputs: u64,
    /// The key, render options, view and size of the frame the objects were measured for.
    key: CacheKey,
    opts: vectorcraft_render::RenderOptions,
    view: Affine,
    w: u32,
    h: u32,
    /// The box of the objects that move, in device pixels, grown by a pixel for their anti-aliased
    /// edges.
    art: [i64; 4],
    /// The box of each object drawn after the first object that moves, which does not move itself,
    /// in device pixels: where the objects that move show under one, the frame renders whole.
    above: Vec<[i64; 4]>,
    /// None until a frame shows the objects that move with none of `above` over them, in a part of
    /// the frame small enough to keep ([`drag_part`]).
    pixels: Option<DragPixels>,
}

/// The rendered pixels of [`DragLayers`].
struct DragPixels {
    /// The frame without the objects that move, a pixel a word.
    back: Vec<u32>,
    /// The objects that move, on their own, in the part `at` of the frame, a pixel a word.
    layer: Vec<u32>,
    /// The part of the frame `layer` holds, in device pixels (x0, y0, x1, y1), which can reach past
    /// the frame's edges.
    at: [i64; 4],
    /// The frame without the objects that move drew art in a way that depends on its size
    /// ([`vectorcraft_render::FrameStats::view_sized`]), or either holds a draft of a contour
    /// gradient ([`vectorcraft_render::FrameStats::drafted`]).
    view_sized: bool,
    /// Either draws a contour gradient at a lower resolution than the view's
    /// ([`vectorcraft_render::FrameStats::contour_reduced`]).
    contour_reduced: bool,
}

/// Why [`DragLayers::frame`] made no frame.
enum Past {
    /// The layers don't hold all that shows of the objects that move: new layers make the frame.
    Edge,
    /// The objects that move show under an object that does not move, or no pixels are rendered yet
    /// and the objects are out of view or have no part of the frame ([`drag_part`]): the frame
    /// renders whole.
    Whole,
}

impl DragLayers {
    /// Can the layers show `job` with the moved objects in their new positions?
    fn shows(&self, job: &crate::render_worker::Job) -> bool {
        CacheKey { revision: self.key.revision, ..job.key.clone() } == self.key
            && job.opts == self.opts
            && job.view == self.view
            && (job.w, job.h) == (self.w, self.h)
            && self.layout_inputs == vectorcraft_text::layout_inputs()
    }

    /// The frame with the objects that move moved by `by`, in points, from where they are in
    /// [`Self::doc`], at the nearest whole device pixel: their layer drawn over the frame without
    /// them.
    fn frame(&self, by: Vec2) -> Result<Vec<u32>, Past> {
        let [a, b, c, d, _, _] = self.view.as_coeffs();
        let whole = |v: f64| (v.is_finite() && v.abs() < f64::from(u16::MAX)).then(|| v.round() as i64);
        let (Some(dx), Some(dy)) = (whole(a * by.x + c * by.y), whole(b * by.x + d * by.y)) else {
            return Err(Past::Edge);
        };
        let shift = |[x0, y0, x1, y1]: [i64; 4]| [x0 + dx, y0 + dy, x1 + dx, y1 + dy];
        let Some(shown) = overlap(shift(self.art), [0, 0, i64::from(self.w), i64::from(self.h)]) else {
            return self.pixels.as_ref().map(|p| p.back.clone()).ok_or(Past::Whole);
        };
        if self.above.iter().any(|&b| overlap(b, shown).is_some()) {
            return Err(Past::Whole);
        }
        let Some(pixels) = &self.pixels else {
            return Err(if drag_part(self.w, self.h, shift(self.art)).is_some() { Past::Edge } else { Past::Whole });
        };
        let at = shift(pixels.at);
        if !(at[0] <= shown[0] && at[1] <= shown[1] && shown[2] <= at[2] && shown[3] <= at[3]) {
            return Err(Past::Edge);
        }
        let mut words = pixels.back.clone();
        draw_over(&mut words, self.w, &pixels.layer, at, shown);
        Ok(words)
    }
}

/// The part two boxes (x0, y0, x1, y1) share; None when they share none.
fn overlap(a: [i64; 4], b: [i64; 4]) -> Option<[i64; 4]> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[0] < r[2] && r[1] < r[3]).then_some(r)
}

/// The device pixels `rect`, a box in points, covers through `view`, grown by a pixel for the
/// antialiased edges, as x0, y0, x1, y1. None when the box is unbounded or a side is 10⁹ pixels
/// or more from the origin.
fn device_box(view: Affine, rect: Rect) -> Option<[i64; 4]> {
    if !rect.is_finite() {
        return None;
    }
    let r = view.transform_rect_bbox(rect).inflate(1.0, 1.0);
    let sides = [r.x0.floor(), r.y0.floor(), r.x1.ceil(), r.y1.ceil()];
    sides.iter().all(|c| c.is_finite() && c.abs() < 1e9).then(|| sides.map(|c| c as i64))
}

/// Draw the part `shown` of `layer`, which holds the part `at` of a frame `w` pixels wide, over the
/// same part of `words`, that frame: each pixel premultiplied, the layer's over the frame's.
fn draw_over(words: &mut [u32], w: u32, layer: &[u32], at: [i64; 4], shown: [i64; 4]) {
    let (stride, row, n) = (w as usize, (at[2] - at[0]) as usize, (shown[2] - shown[0]) as usize);
    for y in shown[1]..shown[3] {
        let from = (y - at[1]) as usize * row + (shown[0] - at[0]) as usize;
        let to = y as usize * stride + shown[0] as usize;
        for (d, s) in words[to..to + n].iter_mut().zip(&layer[from..from + n]) {
            *d = over(*s, *d);
        }
    }
}

/// The premultiplied pixel `s` over `d`, each a word whose bytes are red, green, blue and alpha
/// ([`vectorcraft_render::Renderer::render_words`]).
fn over(s: u32, d: u32) -> u32 {
    if s == 0 {
        return d;
    }
    let (s, d) = (s.to_ne_bytes(), d.to_ne_bytes());
    let keep = 255 - u32::from(s[3]);
    if keep == 0 || d == [0; 4] {
        return u32::from_ne_bytes(s);
    }
    // d × keep / 255, rounded, added to s. Each color of a premultiplied pixel is at most its
    // alpha, so the sum is at most 255.
    let blend = |s: u8, d: u8| {
        let t = u32::from(d) * keep + 128;
        (u32::from(s) + ((t + (t >> 8)) >> 8)).min(255) as u8
    };
    u32::from_ne_bytes([blend(s[0], d[0]), blend(s[1], d[1]), blend(s[2], d[2]), blend(s[3], d[3])])
}

/// Can the frame of `job` be made from layers ([`DragLayers`]): not Pixel Preview's, and drawn
/// without an opacity mask shown, isolation mode, Trim View, a proof, Overprint Preview,
/// Separations Preview's single plate, floating-point compositing, supersampling, a background,
/// artboards, shadows alone, opacity drawn as coverage or Rasterize images drawn in bands?
fn draws_in_layers(job: &crate::render_worker::Job) -> bool {
    let o = &job.opts;
    job.key.pixel.is_none()
        && o.mask_view.is_none()
        && o.isolated.is_none()
        && !o.trim
        && o.proof.is_none()
        && !o.color_single_plate
        && !o.overprint_preview
        && !o.precise
        && !o.supersample
        && o.background.is_none()
        && !o.artboards
        && !o.shadows_only
        && !o.coverage_opacity
        && !o.rasterize_bands
}

/// The frame of `job`, a frame of a tool's drag, made from the layers in `drag` ([`DragLayers`])
/// when only the objects they hold moved since they were rendered, all by the same distance
/// ([`vectorcraft_render::moved_rigidly`]). New layers are rendered for the frame when those
/// objects show past the part of the frame their layer holds, or when the view, the frame's size,
/// its options or its key but for the revision changed. With no layers, they are rendered when only
/// objects that draw the same wherever they are moved since `kept`, the frame before it, of the same
/// document, unless `drag` notes that layers can't make the frames of those objects. None when the
/// frame renders whole: it is over [`MAX_KEPT_BYTES`], `job` may not keep a frame or copy from one,
/// it draws in a way layers can't
/// ([`draws_in_layers`]), something else changed, the objects that move show under an object that
/// does not move, or no layers were made ([`drag_layers`]). The layers stay in `drag` while a later
/// frame of the drag can use them.
fn drag_frame(
    r: &mut vectorcraft_render::Renderer,
    kept: Option<&KeptFrame>,
    drag: &mut Option<Drag>,
    job: &crate::render_worker::Job,
) -> Option<Vec<u32>> {
    let fits = (job.w as usize).saturating_mul(job.h as usize).saturating_mul(4) <= MAX_KEPT_BYTES;
    if !(job.key.dragging && job.may_keep && fits && draws_in_layers(job)) {
        *drag = None;
        return None;
    }
    // A frame shown again renders whole once still ([`crate::CanvasCache::reused`]); the layers
    // stay for the next frame of the drag.
    if !job.may_copy {
        return None;
    }
    let tried = match drag.take() {
        Some(Drag::Layers(layers)) => {
            let moved = if std::sync::Arc::ptr_eq(&layers.doc, &job.doc) {
                Some(Vec2::ZERO)
            } else {
                vectorcraft_render::moved_rigidly(&layers.doc, &job.doc).filter(|m| m.ids.is_empty() || m.ids == layers.moved.ids).map(|m| m.by)
            };
            if let Some(by) = moved {
                if layers.shows(job) {
                    match layers.frame(by) {
                        Ok(words) => {
                            *drag = Some(Drag::Layers(layers));
                            return Some(words);
                        }
                        Err(Past::Whole) => {
                            *drag = Some(Drag::Layers(layers));
                            return None;
                        }
                        Err(Past::Edge) => {}
                    }
                }
                return drag_layers(r, job, layers.moved, drag);
            }
            None
        }
        Some(Drag::Whole(ids, key)) => {
            let same = CacheKey { revision: key.revision, cx: key.cx, cy: key.cy, ..job.key.clone() } == *key;
            same.then_some((ids, key))
        }
        None => None,
    };
    let kept = kept.filter(|k| k.key.doc == job.key.doc)?;
    if std::sync::Arc::ptr_eq(&kept.doc, &job.doc) {
        *drag = tried.map(|(ids, key)| Drag::Whole(ids, key));
        return None;
    }
    let moved = vectorcraft_render::moved_rigidly(&kept.doc, &job.doc)?;
    if let Some((ids, key)) = tried.filter(|(ids, _)| moved.ids.is_empty() || *ids == moved.ids) {
        *drag = Some(Drag::Whole(ids, key));
        return None;
    }
    if moved.ids.is_empty() {
        return None;
    }
    drag_layers(r, job, moved, drag)
}

/// Render new layers into `drag` for the frame of `job` ([`DragLayers`]), with `moved`, the objects
/// that move, and return the frame they make. None when those objects are out of view, show under an
/// object drawn after them that does not move, or cover too much of the frame ([`drag_part`]):
/// `drag` then holds where they are and what is drawn after them without pixels, and the frames
/// after it are not measured until one where none of this is so. None, with `drag` noting those
/// objects ([`Drag::Whole`]), when they draw nothing, when more than two of their translucent paints
/// draw over each other ([`vectorcraft_render::DrawnAround::stacked`]) or when [`drag_pixels`] needs
/// a whole frame. If the background leaves stacks for later, `drag` stays empty so a later frame retries.
fn drag_layers(
    r: &mut vectorcraft_render::Renderer,
    job: &crate::render_worker::Job,
    moved: vectorcraft_render::Moved,
    drag: &mut Option<Drag>,
) -> Option<Vec<u32>> {
    let (w, h, view) = (job.w, job.h, job.view);
    #[cfg(test)]
    counted(&DRAG_MEASURES);
    let px = 1.0 / view.determinant().abs().sqrt().max(1e-12);
    let layout_inputs = vectorcraft_text::layout_inputs();
    let around = r.drawn_around(&job.doc, &moved, &job.opts, px);
    let art = around.art.filter(|_| !around.stacked).and_then(|a| device_box(view, a));
    let above = around.above.into_iter().map(|b| device_box(view, b)).collect::<Option<Vec<_>>>();
    let (Some(art), Some(above)) = (art, above) else {
        *drag = Some(Drag::Whole(moved.ids, Box::new(job.key.clone())));
        return None;
    };
    let (key, opts) = (job.key.clone(), job.opts.clone());
    let mut layers = DragLayers { doc: job.doc.clone(), moved, layout_inputs, key, opts, view, w, h, art, above, pixels: None };
    if matches!(layers.frame(Vec2::ZERO), Err(Past::Whole)) {
        *drag = Some(Drag::Layers(Box::new(layers)));
        return None;
    }
    let pixels = match drag_pixels(r, job, &layers.moved, art) {
        Ok(pixels) => pixels,
        Err(DragPixelsError::Deferred) => return None,
        Err(DragPixelsError::Whole) => {
            *drag = Some(Drag::Whole(layers.moved.ids, Box::new(layers.key)));
            return None;
        }
    };
    layers.pixels = Some(pixels);
    let words = layers.frame(Vec2::ZERO).ok();
    *drag = Some(Drag::Layers(Box::new(layers)));
    words
}

/// The part of a `w`×`h` frame that the layer of objects whose box is `art` holds, in device
/// pixels: `art` within the frame and an eighth of it more on each side, so a drag in from past the
/// frame's edge shows them. None when that is empty, or when it and the frame together are over
/// [`MAX_KEPT_BYTES`].
pub(super) fn drag_part(w: u32, h: u32, art: [i64; 4]) -> Option<[i64; 4]> {
    let (mx, my) = (i64::from(w.div_ceil(8)), i64::from(h.div_ceil(8)));
    let at = overlap(art, [-mx, -my, i64::from(w) + mx, i64::from(h) + my])?;
    let pixels = (at[2] - at[0]).saturating_mul(at[3] - at[1]).saturating_add(i64::from(w) * i64::from(h));
    (pixels <= (most_layer_bytes() / 4) as i64).then_some(at)
}

/// The most bytes a drag's layers hold together: [`MAX_KEPT_BYTES`].
#[cfg(not(test))]
fn most_layer_bytes() -> usize {
    MAX_KEPT_BYTES
}

/// [`most_layer_bytes`] in unit tests: the number [`TEST_LAYER_BYTES`] holds.
#[cfg(test)]
fn most_layer_bytes() -> usize {
    TEST_LAYER_BYTES.get()
}

enum DragPixelsError {
    Deferred,
    Whole,
}

/// Render the background and the moved objects whose device box is `art`. Retry when the
/// background leaves stacks for later, or either leaves out a CMYK image for want of memory for its
/// inks. Draw whole if the layers do not fit, a raster is stale,
/// or a contour gradient falls back to its first color. The moved objects also need a whole
/// frame if they leave stacks for later or depend on the frame's size or drag resolution. Drafts of
/// contour gradients stay in the layers until the drag ends. A separate renderer draws the moved
/// objects so `r` keeps the background's effect rasters.
fn drag_pixels(
    r: &mut vectorcraft_render::Renderer,
    job: &crate::render_worker::Job,
    moved: &vectorcraft_render::Moved,
    art: [i64; 4],
) -> Result<DragPixels, DragPixelsError> {
    let (w, h, view) = (job.w, job.h, job.view);
    let at = drag_part(w, h, art).ok_or(DragPixelsError::Whole)?;
    let aw = u32::try_from(at[2] - at[0]).map_err(|_| DragPixelsError::Whole)?;
    let ah = u32::try_from(at[3] - at[1]).map_err(|_| DragPixelsError::Whole)?;
    #[cfg(test)]
    counted(&WHOLE_RENDERS);
    let failed = vectorcraft_render::decode_failures();
    let back = r.render_words(&moved.without(&job.doc), w, h, view, &job.opts);
    let s = r.stats;
    if s.moved > s.drafted || s.contour_fallbacks > 0 || s.placement_refusals > 0 || (back.width, back.height) != (w, h) {
        return Err(DragPixelsError::Whole);
    }
    if s.stacks_deferred > 0 {
        return Err(DragPixelsError::Deferred);
    }
    let mut alone = vectorcraft_render::Renderer::new();
    alone.threads = 0;
    let hidden = job.opts.hidden.union(&moved.others(&job.doc)).copied().collect();
    let opts = vectorcraft_render::RenderOptions { hidden, ..job.opts.clone() };
    #[cfg(test)]
    counted(&LAYER_RENDERS);
    let layer = alone.render_words(&job.doc, aw, ah, Affine::translate((-at[0] as f64, -at[1] as f64)) * view, &opts);
    if lacks_inks(failed) {
        return Err(DragPixelsError::Deferred);
    }
    let t = alone.stats;
    let clean = t.moved == t.drafted && t.view_sized == 0 && t.previewed == 0 && t.stacks_deferred == 0 && t.contour_fallbacks == 0;
    let view_sized = s.view_sized > 0 || s.drafted > 0 || t.drafted > 0;
    let contour_reduced = s.contour_reduced + t.contour_reduced > 0;
    let pixels = DragPixels { back: back.pixels, layer: layer.pixels, at, view_sized, contour_reduced };
    (clean && (layer.width, layer.height) == (aw, ah)).then_some(pixels).ok_or(DragPixelsError::Whole)
}

// The cache is worker-local and resets with the last frame's content or device transform.
const TILE_SIDE: i64 = 256;
const TILE_LIMIT: usize = 64;

#[derive(Default)]
struct CanvasTiles {
    tiles: std::collections::VecDeque<((i64, i64), Vec<u32>)>,
    /// The tiles at the edge of the view that could not be rendered whole from the pixels already
    /// made ([`Self::draw`]). Until a stack's pixels are made, only parts in view are rendered.
    in_part: Vec<TilePart>,
}

/// The part of tile `at` last rendered.
struct TilePart {
    at: (i64, i64),
    /// `[x0, y0, x1, y1]`, in device pixels on the grid of the tiles.
    area: [i64; 4],
    pixels: Vec<u32>,
}

/// The part `[x0, y0, x1, y1]` of `job`'s art, in device pixels on the grid of the tiles. None when
/// the part is not the same pixels in the whole frame, or a later frame draws it otherwise.
fn tile_part(
    renderer: &mut vectorcraft_render::Renderer,
    job: &crate::render_worker::Job,
    (fx, fy): (f64, f64),
    [x0, y0, x1, y1]: [i64; 4],
) -> Option<Vec<u32>> {
    let (w, h) = (u32::try_from(x1 - x0).ok()?, u32::try_from(y1 - y0).ok()?);
    let mut view = job.view.as_coeffs();
    view[4] = fx - x0 as f64;
    view[5] = fy - y0 as f64;
    let failed = vectorcraft_render::decode_failures();
    let part = renderer.render_words(&job.doc, w, h, Affine::new(view), &job.opts);
    let stats = &renderer.stats;
    let usable = !lacks_inks(failed)
        && stats.view_sized == 0
        && stats.stacks_deferred == 0
        && stats.contour_fallbacks == 0
        && stats.contour_reduced == 0
        && stats.moved == 0
        && stats.previewed == 0
        && part.pixels.len() == w as usize * h as usize;
    usable.then_some(part.pixels)
}

fn tile_origin(view: Affine) -> Option<(i64, i64, f64, f64)> {
    let [_, _, _, _, x, y] = view.as_coeffs();
    let origin = |v: f64| (v.is_finite() && v.abs() < (1u64 << 50) as f64).then(|| (v.floor() as i64, v.rem_euclid(1.0)));
    let (x, fx) = origin(x)?;
    let (y, fy) = origin(y)?;
    Some((x, y, fx, fy))
}

/// The columns and rows of the tiles `job`'s view shows; `None` when they are more than the cache
/// holds.
fn tiles_in_view(job: &crate::render_worker::Job) -> Option<(std::ops::Range<i64>, std::ops::Range<i64>)> {
    let (x, y, ..) = tile_origin(job.view)?;
    if job.w == 0 || job.h == 0 || u64::from(job.w) * u64::from(job.h) * 4 > MAX_KEPT_BYTES as u64 {
        return None;
    }
    let axis = |start: i64, size| {
        let start = -start;
        start.div_euclid(TILE_SIDE)..(start + i64::from(size) - 1).div_euclid(TILE_SIDE) + 1
    };
    let (xs, ys) = (axis(x, job.w), axis(y, job.h));
    ((xs.end - xs.start) * (ys.end - ys.start) <= TILE_LIMIT as i64).then_some((xs, ys))
}

impl CanvasTiles {
    /// Keep the pixels of tile `at`, whole or only their part `area`. A full cache, parts included,
    /// drops the oldest tile outside the view of `xs` by `ys` first, so a tile the view still needs
    /// stays.
    fn keep(&mut self, at: (i64, i64), area: Option<[i64; 4]>, pixels: Vec<u32>, (xs, ys): (&std::ops::Range<i64>, &std::ops::Range<i64>)) {
        if self.tiles.len() + self.in_part.len() >= TILE_LIMIT {
            let index = self.tiles.iter().position(|((tx, ty), _)| !xs.contains(tx) || !ys.contains(ty)).unwrap_or(0);
            self.tiles.remove(index);
        }
        match area {
            Some(area) => self.in_part.push(TilePart { at, area, pixels }),
            None => self.tiles.push_back((at, pixels)),
        }
    }

    /// Keep the tiles that lie whole in the frame of `job`, cut from its pixels `words`.
    fn fill(&mut self, job: &crate::render_worker::Job, words: &[u32]) {
        // The whole frame may have made the stacks these tiles waited for.
        self.in_part.clear();
        let (Some((x, y, ..)), Some((xs, ys))) = (tile_origin(job.view), tiles_in_view(job)) else { return };
        for ty in ys.clone() {
            for tx in xs.clone() {
                let (left, top) = (x + tx * TILE_SIDE, y + ty * TILE_SIDE);
                let inside = left >= 0 && top >= 0 && left + TILE_SIDE <= i64::from(job.w) && top + TILE_SIDE <= i64::from(job.h);
                if !inside || self.tiles.iter().any(|(key, _)| *key == (tx, ty)) {
                    continue;
                }
                let rows = words.chunks_exact(job.w as usize).skip(top as usize).take(TILE_SIDE as usize);
                let pixels = rows.flat_map(|row| &row[left as usize..(left + TILE_SIDE) as usize]).copied().collect();
                self.keep((tx, ty), None, pixels, (&xs, &ys));
            }
        }
    }

    /// The frame of `job` composed from tiles, when some of them are kept: the others are rendered.
    /// They share the stack budget of `renderer`, and so does what it draws after them, until
    /// [`vectorcraft_render::Renderer::set_stack_spent`] is given 0.
    ///
    /// A tile whole in view is rendered and kept. A tile at the edge of the view is too, so the
    /// next steps of a pan copy it, when every stack in it has its pixels made already. When one
    /// does not, only the part of the tile in view is rendered, with the frame's budget: a stack
    /// that the frame rendered whole would cull uses none of it. That part is not kept as a tile.
    /// The next frames copy it while it covers what they show of the tile, and render the part they
    /// show when it does not.
    fn draw(
        &mut self,
        renderer: &mut vectorcraft_render::Renderer,
        job: &crate::render_worker::Job,
    ) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
        let (x, y, fx, fy) = tile_origin(job.view)?;
        let (xs, ys) = tiles_in_view(job)?;
        if !self.tiles.iter().any(|((tx, ty), _)| xs.contains(tx) && ys.contains(ty)) {
            self.in_part.clear();
            return None;
        }
        self.in_part.retain(|part| xs.contains(&part.at.0) && ys.contains(&part.at.1));
        let mut spent = 0;
        let mut words = vec![0; job.w as usize * job.h as usize];
        for ty in ys.clone() {
            for tx in xs.clone() {
                let at = (tx, ty);
                let (dx, dy) = (x + tx * TILE_SIDE, y + ty * TILE_SIDE);
                let left = dx.max(0);
                let top = dy.max(0);
                let right = (dx + TILE_SIDE).min(i64::from(job.w));
                let bottom = (dy + TILE_SIDE).min(i64::from(job.h));
                if right <= left || bottom <= top {
                    continue;
                }
                let whole = [dx - x, dy - y, dx - x + TILE_SIDE, dy - y + TILE_SIDE];
                let shown = [left - x, top - y, right - x, bottom - y];
                let kept = if let Some(index) = self.tiles.iter().position(|(key, _)| *key == at) {
                    Some((self.tiles.remove(index)?.1, whole))
                } else if let Some(index) = self.in_part.iter().position(|part| part.at == at) {
                    let TilePart { area, pixels, .. } = self.in_part.swap_remove(index);
                    let covers = area[0] <= shown[0] && area[1] <= shown[1] && area[2] >= shown[2] && area[3] >= shown[3];
                    covers.then_some((pixels, area))
                } else if shown != whole {
                    renderer.set_made_stacks_only(true);
                    let tile = tile_part(renderer, job, (fx, fy), whole);
                    renderer.set_made_stacks_only(false);
                    tile.map(|pixels| (pixels, whole))
                } else {
                    None
                };
                let mut made = false;
                let (pixels, area) = match kept {
                    Some(kept) => kept,
                    None => {
                        let part = tile_part(renderer, job, (fx, fy), shown);
                        made = renderer.stack_work() > spent;
                        if made {
                            // A stack was made: the tiles that wait for it are tried whole again.
                            self.in_part.clear();
                            spent = renderer.stack_work();
                            renderer.set_stack_spent(spent);
                        }
                        let Some(pixels) = part else {
                            *self = Self::default();
                            return None;
                        };
                        (pixels, shown)
                    }
                };
                let (from_x, from_y, stride) = (area[0] + x, area[1] + y, area[2] - area[0]);
                for row in top..bottom {
                    let from = ((row - from_y) * stride + left - from_x) as usize;
                    let to = (row * i64::from(job.w) + left) as usize;
                    let len = (right - left) as usize;
                    words[to..to + len].copy_from_slice(&pixels[from..from + len]);
                }
                if area == whole {
                    self.keep(at, None, pixels, (&xs, &ys));
                } else if !made {
                    self.keep(at, Some(area), pixels, (&xs, &ys));
                }
            }
        }
        Some(vectorcraft_render::Rendered { width: job.w, height: job.h, pixels: words })
    }
}

/// A frame the render worker finished.
pub(crate) struct WorkerFrame {
    pub(crate) img: vectorcraft_render::Rendered<Vec<u32>>,
    pub(crate) contour_fallback: bool,
    /// The full frame drew nested placements from previews or left them out at the drawing limit.
    pub(crate) placement_refusal: bool,
    /// The frame drew a contour gradient at a lower resolution than the view's
    /// ([`vectorcraft_render::FrameStats::contour_reduced`]).
    pub(crate) contour_reduced: bool,
    /// [`vectorcraft_render::FrameStats::moved`] of the renders that made the frame.
    pub(crate) moved: usize,
    /// The frame holds pixels copied from the last frame, or drawn from a drag's layers
    /// ([`DragLayers`]).
    pub(crate) reused: bool,
    /// The frame drew art in a way that depends on its size
    /// ([`vectorcraft_render::FrameStats::view_sized`]), or a draft of a contour gradient
    /// ([`vectorcraft_render::FrameStats::drafted`]).
    pub(crate) view_sized: bool,
    /// The frame drew stacked images each on its own, past the frame's budget for making their
    /// pixels ([`vectorcraft_render::FrameStats::stacks_deferred`]): it is rendered again.
    pub(crate) deferred: bool,
    /// The frame leaves out a CMYK image there isn't enough memory for the inks of: it is rendered
    /// again later.
    pub(crate) no_inks: bool,
}

/// The frame shown before isolation mode last changed (entered, left, or moved to another group or
/// layer), with what [`crate::CanvasCache`] holds about it. When the canvas goes back to the
/// isolation that frame was rendered with, it shows that frame again and draws only what changed
/// since, as for an edit ([`changed_pixels`]), instead of rendering the whole canvas: the dimming
/// of the art around an isolated group changes every pixel of the frame (#11360).
pub(crate) struct IsolationFrame {
    texture: egui::TextureHandle,
    contour_fallback: bool,
    contour_reduced: bool,
    placement_refusal: bool,
    key: CacheKey,
    shown: (std::sync::Arc<vectorcraft_doc::Document>, vectorcraft_render::RenderOptions),
    last_ms: f64,
    moved: bool,
    from_worker: bool,
    whole_frames: bool,
    view_sized_bounds: Option<Rect>,
    reused: Option<f64>,
    no_inks: Option<f64>,
}

impl crate::CanvasCache {
    /// Drops what the renderers on this thread keep, and the frames of documents that are not in `open`, by uid. The frame
    /// shown of an open document stays.
    pub(crate) fn release_closed(&mut self, open: &[u64]) {
        self.renderer.release();
        if let Some(patches) = &mut self.patch_renderer {
            patches.renderer = None;
        }
        let closed = |key: &CacheKey| open.iter().all(|uid| *uid as usize != key.doc);
        self.fill.take_if(|fill| closed(&fill.key));
        self.isolation_frame.take_if(|frame| closed(&frame.key));
        self.still.take_if(|(key, _)| closed(key));
        // A frame asked for again has no key that names its document.
        if self.key.as_ref().is_none_or(closed) {
            (self.key, self.shown, self.texture, self.plugin_overlays) = (None, None, None, None);
        }
    }
}

impl IsolationFrame {
    /// The frame `canvas` shows; None while it shows none.
    fn of(canvas: &crate::CanvasCache) -> Option<Self> {
        Some(IsolationFrame {
            texture: canvas.texture.clone()?,
            contour_fallback: canvas.contour_fallback,
            placement_refusal: canvas.placement_refusal,
            contour_reduced: canvas.contour_reduced,
            key: canvas.key.clone()?,
            shown: canvas.shown.clone()?,
            last_ms: canvas.last_ms,
            moved: canvas.moved,
            from_worker: canvas.from_worker,
            whole_frames: canvas.whole_frames,
            view_sized_bounds: canvas.view_sized_bounds,
            reused: canvas.reused,
            no_inks: canvas.no_inks,
        })
    }

    /// Shows this frame on `canvas`.
    fn show(self, canvas: &mut crate::CanvasCache) {
        canvas.texture = Some(self.texture);
        canvas.contour_fallback = self.contour_fallback;
        canvas.placement_refusal = self.placement_refusal;
        canvas.contour_reduced = self.contour_reduced;
        canvas.key = Some(self.key);
        canvas.shown = Some(self.shown);
        canvas.last_ms = self.last_ms;
        canvas.moved = self.moved;
        canvas.from_worker = self.from_worker;
        canvas.whole_frames = self.whole_frames;
        canvas.view_sized_bounds = self.view_sized_bounds;
        canvas.reused = self.reused;
        canvas.no_inks = self.no_inks;
    }
}

/// The frame `key` asks for has another isolation than the frame shown. When the frame kept from
/// before isolation mode last changed ([`IsolationFrame`]) has the isolation of `key` and differs
/// from it only in the document, and only a part of it, or nothing, needs drawing again
/// ([`changed_pixels`]), it is shown again, the frame shown is kept instead, and that part is
/// returned. Otherwise the frame shown is kept, and stays shown until the new frame is drawn.
/// [`picture`] drops a kept frame of another document than the one shown.
fn isolation_changed(
    app: &mut VectorcraftApp,
    key: &CacheKey,
    doc: &vectorcraft_doc::Document,
    opts: &vectorcraft_render::RenderOptions,
    view: Affine,
    (w, h): (u32, u32),
) -> Option<Option<[u32; 4]>> {
    let shown = app.canvas.key.as_ref()?;
    if shown.doc != key.doc || shown.isolated == key.isolated {
        return None;
    }
    let current = IsolationFrame::of(&app.canvas)?;
    let back =
        app.canvas.isolation_frame.take_if(|kept| CacheKey { revision: kept.key.revision, placed: kept.key.placed, ..key.clone() } == kept.key);
    if let Some(kept) = back {
        // The kept isolation must use its own whole-frame estimate.
        let patch_cache = app.canvas.patch_renderer.take();
        kept.show(&mut app.canvas);
        if let Some(region) = changed_pixels(app, key, doc, opts, view, w, h) {
            app.canvas.isolation_frame = Some(current);
            return Some(region);
        }
        // Too much changed: the whole frame renders, and the frame shown stays until it is drawn.
        current.show(&mut app.canvas);
        app.canvas.patch_renderer = patch_cache;
        app.canvas.isolation_frame = IsolationFrame::of(&app.canvas);
        return None;
    }
    if app.canvas.isolation_frame.as_ref().is_none_or(|kept| kept.key != current.key) {
        app.canvas.isolation_frame = Some(current);
    }
    None
}

/// After [`isolation_changed`] showed the kept frame again for `key`: when what changed since was
/// drawn into it (`drawn`), say which contour gradients in it are not drawn at the view's resolution,
/// as for a new frame ([`report_contours`]), where the frame shown before it had none (`before`, its
/// [`crate::CanvasCache::contour_fallback`] and [`crate::CanvasCache::contour_reduced`]). Otherwise
/// the frame shown before it is shown again until the whole frame is drawn.
fn went_back(app: &mut VectorcraftApp, key: &CacheKey, drawn: bool, before: (bool, bool, bool)) {
    if drawn {
        let kept = (app.canvas.contour_fallback, app.canvas.contour_reduced);
        let placement_refusal = app.canvas.placement_refusal;
        (app.canvas.contour_fallback, app.canvas.contour_reduced, app.canvas.placement_refusal) = before;
        report_contours(app, key, kept);
        report_placement_refusal(app, key, placement_refusal);
        return;
    }
    let now = IsolationFrame::of(&app.canvas);
    if let Some(was) = app.canvas.isolation_frame.take() {
        was.show(&mut app.canvas);
    }
    app.canvas.isolation_frame = now;
}

/// The frame kept from before isolation mode last changed shares the texture of the frame shown
/// ([`isolation_changed`]) until the new frame is drawn.
fn texture_kept(canvas: &crate::CanvasCache) -> bool {
    canvas.isolation_frame.as_ref().zip(canvas.texture.as_ref()).is_some_and(|(kept, tex)| kept.texture.id() == tex.id())
}

/// Nothing but the position of the view differs between the frame `kept` and the job `job`, in
/// their keys, render options and views, and the frame is not Pixel Preview's and shows no opacity
/// mask.
fn only_position_differs(kept: &KeptFrame, job: &crate::render_worker::Job) -> bool {
    let (a, b) = (&kept.key, &job.key);
    let same_scale = a.zoom == b.zoom && a.rot == b.rot && a.ppp == b.ppp && (a.w, a.h) == (b.w, b.h) && (job.w, job.h) == (b.w, b.h);
    same_scale
        && super::cursor::only_view_differs(a, b)
        && a.pixel.is_none()
        && b.pixel.is_none()
        && kept.opts == job.opts
        && job.opts.mask_view.is_none()
        && kept.view.as_coeffs()[..4] == job.view.as_coeffs()[..4]
}

/// How many whole device pixels the art moves between the frame `kept` and the job `job`, when
/// `job` can copy pixels from it: `job` allows it, nothing but the position of the view differs
/// ([`only_position_differs`]), and the art moves by whole device pixels.
fn whole_pixel_pan(kept: &KeptFrame, job: &crate::render_worker::Job) -> Option<(i64, i64)> {
    if !job.may_copy || !only_position_differs(kept, job) {
        return None;
    }
    let (from, to) = (kept.view.as_coeffs(), job.view.as_coeffs());
    let whole = |d: f64| (d.is_finite() && (d - d.round()).abs() <= WHOLE_PIXEL && d.abs() < f64::from(u16::MAX)).then_some(d.round() as i64);
    Some((whole(to[4] - from[4])?, whole(to[5] - from[5])?))
}

/// The parts `[x0, y0, x1, y1]` of a `w`×`h` frame that a pan by `(dx, dy)` device pixels exposes,
/// grown to whole eighths of the frame. None when they cover more than half of it.
fn exposed_parts(w: u32, h: u32, (dx, dy): (i64, i64)) -> Option<Vec<[u32; 4]>> {
    // How much of 0..n a move by `d` exposes, at the start for a positive `d`, else at the end.
    let span = |d: i64, n: u32| {
        let len = u32::try_from(d.unsigned_abs()).ok()?.min(n);
        Some(in_steps(if d > 0 { 0 } else { n - len }, if d > 0 { len } else { n }, n))
    };
    let mut parts = Vec::with_capacity(2);
    if dx != 0 {
        let (x0, x1) = span(dx, w)?;
        parts.push([x0, 0, x1, h]);
    }
    if dy != 0 {
        let (y0, y1) = span(dy, h)?;
        parts.push([0, y0, w, y1]);
    }
    let area: u64 = parts.iter().map(|[x0, y0, x1, y1]| u64::from(x1 - x0) * u64::from(y1 - y0)).sum();
    (area * 2 <= u64::from(w) * u64::from(h)).then_some(parts)
}

/// `pixels` of a `w`×`h` frame with the art moved by `(dx, dy)` device pixels. The pixels the art
/// does not reach stay transparent. The result holds a pixel a word, as
/// [`vectorcraft_render::Renderer::render_words`] returns a frame.
fn moved_pixels(pixels: &[u8], w: u32, h: u32, (dx, dy): (i64, i64)) -> Vec<u32> {
    let (w, h) = (i64::from(w), i64::from(h));
    let mut words = vec![0u32; pixels.len() / 4];
    let out: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    let (x0, x1) = (dx.max(0), (w + dx).min(w));
    if x1 > x0 {
        for y in dy.max(0)..(h + dy).min(h) {
            let (from, to, n) = (((y - dy) * w + x0 - dx) as usize * 4, (y * w + x0) as usize * 4, (x1 - x0) as usize * 4);
            out[to..to + n].copy_from_slice(&pixels[from..from + n]);
        }
    }
    words
}

/// The frame of `job` from `pixels`, the last frame's moved by the pan, and the exposed `parts`
/// rendered on their own, with its [`vectorcraft_render::FrameStats::moved`]. None when a part draws
/// art in a way that depends on the frame's size ([`vectorcraft_render::FrameStats::view_sized`]),
/// draws a draft of a contour gradient ([`vectorcraft_render::FrameStats::drafted`]) or leaves
/// stacked images for a later frame ([`vectorcraft_render::FrameStats::stacks_deferred`]), or a CMYK
/// image out for want of memory for its inks.
/// The parts share the stack budget of `r` as tiles do ([`CanvasTiles::draw`]).
fn composed_frame(
    r: &mut vectorcraft_render::Renderer,
    mut words: Vec<u32>,
    parts: Vec<[u32; 4]>,
    job: &crate::render_worker::Job,
) -> Option<(vectorcraft_render::Rendered<Vec<u32>>, usize)> {
    let mut moved = 0;
    let stride = job.w as usize * 4;
    let pixels: &mut [u8] = bytemuck::cast_slice_mut(&mut words);
    let failed = vectorcraft_render::decode_failures();
    for [x0, y0, x1, y1] in parts {
        let view = Affine::translate((-f64::from(x0), -f64::from(y0))) * job.view;
        let part = r.render(&job.doc, x1 - x0, y1 - y0, view, &job.opts);
        r.set_stack_spent(r.stack_work());
        // A part that left stacks for a later frame would keep their wrong pixels in the next pans.
        // So would one that lacks an image and a draft of a contour gradient. A copied frame does not say
        // that it holds a contour gradient drawn with its first stop or at a lower resolution, so such a
        // part is not copied.
        let contours = r.stats.contour_fallbacks + r.stats.contour_reduced;
        if r.stats.view_sized > 0 || r.stats.drafted > 0 || r.stats.stacks_deferred > 0 || contours > 0 || lacks_inks(failed) {
            return None;
        }
        moved += r.stats.moved;
        let row = (x1 - x0) as usize * 4;
        for (i, line) in part.pixels.chunks_exact(row).enumerate() {
            let to = (y0 as usize + i) * stride + x0 as usize * 4;
            pixels[to..to + row].copy_from_slice(line);
        }
    }
    Some((vectorcraft_render::Rendered { width: job.w, height: job.h, pixels: words }, moved))
}

/// Render the frame of `job`. A pan by whole device pixels copies the pixels that stay on screen
/// from `kept`, the frame before it, and renders only the parts it exposes. Any other frame renders
/// whole, and so does a pan when a part it exposes draws art in a way that depends on the frame's
/// size ([`vectorcraft_render::FrameStats::view_sized`]). A copied frame can differ from the same
/// frame rendered whole (by at most one level in the tests), so the canvas renders a frame whole
/// once it has been shown for [`super::STILL_SECS`] with the view unmoved
/// ([`crate::CanvasCache::reused`]). `kept` becomes this frame when `job` allows keeping it, it is
/// at most [`MAX_KEPT_BYTES`], it draws no raster from before its object moved, and it draws nothing
/// in a way that depends on its size. That whole frame is kept too, so the first step of the next
/// pan copies from it. A kept frame holds its pixels only when the worker kept no frame before it or
/// nothing but the position of the view differs from that frame. A frame after a zoom or an edit
/// holds none, so it costs no copy, and the first pan step after it renders whole. Nor does a frame
/// kept with the pixels of a drag's layers. A frame of a tool's drag that can't be copied from is
/// kept without its pixels, for the next frame of the drag to find what moved. On an infinite
/// canvas a frame rendered whole also fills the tiles ([`CanvasTiles::fill`]), and a pan that shows
/// some of them copies them and renders only the others.
///
/// A frame of a tool's drag that only moves objects is made from the drag's layers instead
/// ([`drag_frame`]): it holds no pixels of its own to copy, is kept with the layers, and counts as
/// copied (it can differ from the frame rendered whole by at most two levels in the tests), so it
/// too renders whole once still. The frame after the drag renders whole.
pub(crate) fn render_job(r: &mut vectorcraft_render::Renderer, kept: &mut Option<KeptFrame>, job: &crate::render_worker::Job) -> WorkerFrame {
    r.set_stack_budget(canvas_stack_budget());
    let mut drag = kept.as_mut().and_then(|k| k.drag.take());
    if let Some(words) = drag_frame(r, kept.as_ref(), &mut drag, job) {
        let pixels = match &drag {
            Some(Drag::Layers(layers)) => layers.pixels.as_ref(),
            _ => None,
        };
        let (view_sized, contour_reduced) = pixels.map_or((false, false), |p| (p.view_sized, p.contour_reduced));
        let (key, opts) = (job.key.clone(), job.opts.clone());
        *kept = Some(KeptFrame { key, opts, view: job.view, doc: job.doc.clone(), pixels: None, tiles: None, drag });
        let mut img = vectorcraft_render::Rendered { width: job.w, height: job.h, pixels: words };
        crate::display_profile::convert_over(job.display.as_deref(), bytemuck::cast_slice_mut(&mut img.pixels), job.w, job.view, job.key.over());
        r.set_stack_budget(u64::MAX);
        return WorkerFrame {
            img,
            contour_fallback: false,
            placement_refusal: false,
            contour_reduced,
            moved: 0,
            reused: true,
            view_sized,
            deferred: false,
            no_inks: false,
        };
    }
    let layered = matches!(&drag, Some(Drag::Layers(layers)) if layers.pixels.is_some());
    let mut holds_pixels = !layered && kept.as_ref().is_none_or(|k| only_position_differs(k, job));
    let mut tiles = kept.as_mut().and_then(|k| {
        let same_grid = tile_origin(k.view).zip(tile_origin(job.view)).is_some_and(|(a, b)| (a.2, a.3) == (b.2, b.3));
        (same_grid && only_position_differs(k, job)).then(|| k.tiles.take()).flatten()
    });
    let has_tiles = job.doc.canvas.is_infinite() && job.key.pixel.is_none() && !job.key.interacting && job.opts.mask_view.is_none() && job.may_keep;
    let tiled = tiles.as_mut().filter(|_| has_tiles && job.may_copy).and_then(|t| t.draw(r, job));
    let copied = tiled.map(|img| (img, 0)).or_else(|| {
        kept.as_ref().and_then(|k| {
            let pan = whole_pixel_pan(k, job)?;
            let parts = exposed_parts(job.w, job.h, pan)?;
            composed_frame(r, moved_pixels(k.pixels.as_ref()?, job.w, job.h, pan), parts, job)
        })
    });
    let reused = copied.is_some();
    let failed = vectorcraft_render::decode_failures();
    let (mut img, moved) = copied.unwrap_or_else(|| {
        #[cfg(test)]
        counted(&WHOLE_RENDERS);
        let img = r.render_words(&job.doc, job.w, job.h, job.view, &job.opts);
        let moved = r.stats.moved;
        (img, moved)
    });
    // A copied frame's parts draw nothing that depends on the frame's size ([`composed_frame`]).
    let view_sized = !reused && (r.stats.view_sized > 0 || r.stats.drafted > 0);
    // A copied frame's parts leave no stacks for later ([`composed_frame`]).
    let deferred = !reused && r.stats.stacks_deferred > 0;
    // Nor do they lack an image ([`composed_frame`], [`tile_part`]).
    let no_inks = lacks_inks(failed);
    let contour_fallback = !reused && r.stats.contour_fallbacks > 0;
    let placement_refusal = !reused && r.stats.placement_refusals > 0;
    let contour_reduced = !reused && r.stats.contour_reduced > 0;
    let keeps = job.may_keep
        && moved == 0
        && (reused || r.stats.view_sized == 0)
        && !deferred
        && !no_inks
        && !contour_fallback
        && !placement_refusal
        && !contour_reduced
        && img.pixels.len().saturating_mul(4) <= MAX_KEPT_BYTES
        && (img.width, img.height) == (job.w, job.h);
    holds_pixels &= keeps;
    // A frame rendered whole gives the next pan its tiles, under the same rule as its pixels.
    if has_tiles && holds_pixels && !reused {
        tiles.get_or_insert_with(CanvasTiles::default).fill(job, &img.pixels);
    }
    *kept = (keeps || job.may_keep && job.key.dragging).then(|| KeptFrame {
        key: job.key.clone(),
        opts: job.opts.clone(),
        view: job.view,
        doc: job.doc.clone(),
        pixels: holds_pixels.then(|| bytemuck::cast_slice(&img.pixels).to_vec()),
        tiles: tiles.filter(|_| keeps),
        drag,
    });
    // The kept frame stays sRGB, so the next frame's copied pixels are converted only once.
    let width = img.width;
    crate::display_profile::convert_over(job.display.as_deref(), bytemuck::cast_slice_mut(&mut img.pixels), width, job.view, job.key.over());
    r.set_stack_budget(u64::MAX);
    r.set_stack_spent(0);
    WorkerFrame { img, contour_fallback, placement_refusal, contour_reduced, moved, reused, view_sized, deferred, no_inks }
}

/// [`vectorcraft_render::Renderer::set_stack_budget`] for a frame of the canvas, which draws again:
/// [`vectorcraft_render::STACK_WORK_BUDGET`]. A renderer is limited only while it draws such a
/// frame ([`render_job`], [`draw_changed`], [`draw_frame`]), so whatever else it draws (a PNG
/// render for automation, an import preview) draws every stack whole.
#[cfg(not(test))]
fn canvas_stack_budget() -> u64 {
    vectorcraft_render::STACK_WORK_BUDGET
}

/// [`canvas_stack_budget`] in unit tests: the budget [`TEST_STACK_BUDGET`] holds.
#[cfg(test)]
fn canvas_stack_budget() -> u64 {
    TEST_STACK_BUDGET.with(std::cell::Cell::get)
}

/// Draw with `r` as a frame of the canvas draws ([`canvas_stack_budget`]), then without a limit again.
fn canvas_render<T>(r: &mut vectorcraft_render::Renderer, draw: impl FnOnce(&mut vectorcraft_render::Renderer) -> T) -> T {
    r.set_stack_budget(canvas_stack_budget());
    let out = draw(r);
    r.set_stack_budget(u64::MAX);
    out
}

/// Upload the art's raster into the canvas texture in the buffer it was rendered into, without
/// copying its pixels; Pixel Preview's document pixels keep hard edges when magnified.
pub(super) fn upload(app: &mut VectorcraftApp, ctx: &egui::Context, img: vectorcraft_render::Rendered<Vec<u32>>, pixel: bool) {
    let color = color_image_owned(img);
    let options = if pixel { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
    // The frame kept from before isolation mode changed keeps its pixels.
    let kept = texture_kept(&app.canvas);
    match &mut app.canvas.texture {
        Some(tex) if !kept => tex.set(color, options),
        _ => app.canvas.texture = Some(ctx.load_texture("canvas", color, options)),
    }
}

/// The device pixels a point that the art's frame of a canvas `size` points across renders at:
/// the display's `ppp`, lowered when a side of the frame would be more than `max_side` pixels, the
/// largest texture side the display supports (egui's `max_texture_side`). The frame is then drawn
/// scaled up over the canvas, at a lower resolution.
pub(crate) fn frame_ppp(size: egui::Vec2, ppp: f32, max_side: usize) -> f32 {
    let longest = size.x.max(size.y) * ppp;
    let max = max_side.clamp(1, usize::from(u16::MAX)) as f32;
    if longest.round() <= max { ppp } else { ppp * (max / longest) }
}

fn frame_size(size: egui::Vec2, ppp: f32) -> (u32, u32) {
    // Match Renderer::render_as before recording the cache extent or building its view.
    let side = |length: f32| ((length * ppp).round().max(1.0) as u32).min(u32::from(u16::MAX));
    (side(size.x), side(size.y))
}

/// Where a frame drawn `size` points across from `min` goes on a display of `device_ppp` pixels a
/// point: `min` moved to the nearest device pixel, the size unchanged. A canvas whose corner falls
/// between device pixels would otherwise draw every pixel of the frame across two device pixels,
/// and each edge in the art would show as a soft double line.
pub(super) fn snapped_rect(min: egui::Pos2, size: egui::Vec2, device_ppp: f32) -> egui::Rect {
    if !(device_ppp.is_finite() && device_ppp > 0.0) {
        return egui::Rect::from_min_size(min, size);
    }
    let snap = |c: f32| (c * device_ppp).round() / device_ppp;
    egui::Rect::from_min_size(pos2(snap(min.x), snap(min.y)), size)
}

/// Whether a view smooths the bitmaps it draws larger than their pixels. While Pixel Preview draws
/// its own pixel raster, it follows User Interface › Canvas › Display Bitmaps as Anti-aliased Images in Pixel Preview.
/// This requires a document pixel larger than a screen pixel and a region within the display's texture limit.
/// Otherwise it follows User Interface › Canvas › Display Bitmaps as Anti-aliased Images. Off, each pixel of an enlarged
/// image shows as a hard-edged square, in pattern tiles and placed documents too. An image marked pixelated is never smoothed (the renderer checks it).
pub(super) fn smooth_images(prefs: &vectorcraft_engine::Prefs, pixel_preview: bool) -> bool {
    if pixel_preview { prefs.anti_aliased_bitmaps } else { prefs.smooth_bitmaps }
}

/// Pixel Preview: the whole document pixels (x0, y0, x1, y1) under the canvas, rotated view
/// included. None when the view is degenerate, or when a side of the region is more than
/// `max_side` pixels, the largest texture side the display supports.
pub(super) fn pixel_region(view: &CanvasView, max_side: usize) -> Option<[i64; 4]> {
    let r = view.rect;
    let corners = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|p| view.to_doc(p));
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in corners {
        (x0, y0, x1, y1) = (x0.min(p.x), y0.min(p.y), x1.max(p.x), y1.max(p.y));
    }
    let (x0, y0, x1, y1) = (x0.floor(), y0.floor(), x1.ceil(), y1.ceil());
    // A document pixel is bigger than a screen pixel here, so the region is about canvas-sized.
    let max = max_side.min(16384) as f64;
    let ok = [x0, y0, x1, y1].iter().all(|c| c.is_finite() && c.abs() < 1e9) && x1 > x0 && y1 > y0 && x1 - x0 <= max && y1 - y0 <= max;
    ok.then_some([x0 as i64, y0 as i64, x1 as i64, y1 as i64])
}

/// The canvas's artwork picture in `space`: `Live` renders the current document through the render
/// worker (or this thread) and draws the frame shown, reprojected while the next one is on its
/// way; `Pane` hands over to the pane's own picture.
pub(super) fn picture(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, win: Win, kind: BodyKind) {
    if kind == BodyKind::Pane {
        return super::panes::pane_picture(app, ui, space, win);
    }
    let view = space.view;
    let rect = view.rect;
    let env = Env::of(ui);
    let Some(st) = app.session.active() else { return };
    let (doc, effects, mask_view) = (st.doc.clone(), st.plugin_effects.clone(), st.shown_mask());
    let device_ppp = ui.ctx().pixels_per_point();
    let max_side = ui.ctx().input(|i| i.max_texture_side);
    let ppp = frame_ppp(rect.size(), device_ppp, max_side);
    let (w, h) = frame_size(rect.size(), ppp);
    // View › Pixel Preview: the art as it rasterizes, one pixel per point, while a document pixel
    // is bigger than a screen pixel (below that the screen render already shows it).
    let pixel = (app.ui.view.pixel_preview && view.zoom * device_ppp as f64 > 1.0).then(|| pixel_region(&view, max_side)).flatten();
    let smooth_images = smooth_images(&app.session.prefs, pixel.is_some());
    let followed = followed_keys(&mut app.canvas, &app.session, st);
    let made = vectorcraft_render::placed_document::generation();
    let placed = placed_key(&mut app.canvas.placed_keys, &app.session, st);
    let key = cache_key(app, ui.ctx(), st, env.tokens.tokens(), &view, (w, h, ppp), (pixel, smooth_images, followed, placed));
    begin_canvas_notices(app, key.doc);
    poll_worker(app, ui, key.doc);
    // A frame kept from before isolation mode of another document than the one shown is dropped,
    // with its texture and document, also when the worker's frame for this document is shown
    // without drawing a frame here.
    if app.canvas.isolation_frame.as_ref().is_some_and(|kept| kept.key.doc != key.doc) {
        app.canvas.isolation_frame = None;
    }
    // With `waits_for_still` set (the web build, which has no render worker), a heavy document is
    // not rendered while only the view changes: the frame shown is drawn reprojected, and the
    // first frame after the view has been still for STILL_SECS renders. An edit meanwhile is drawn
    // into the frame shown ([`edit_in_frame_shown`]).
    let wait = if app.canvas.waits_for_still {
        edit_in_frame_shown(app, &key, &doc, &effects, &view, (mask_view, smooth_images));
        let slow = app.canvas.last_ms > 8.0 && app.canvas.texture.is_some();
        still_wait(&mut app.canvas.still, app.canvas.key.as_ref(), &key, slow, frame::clock(ui.ctx()))
    } else {
        None
    };
    if let Some(secs) = wait {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(secs));
    }
    // A frame with copied pixels renders whole once it has been shown for STILL_SECS with the view
    // unmoved, and one that leaves out an image for want of memory for its inks after INKS_RETRY_SECS.
    let same_frame = app.canvas.key.as_ref() == Some(&key);
    let due = |shown: Option<f64>, secs: f64| {
        shown.filter(|_| same_frame).is_some_and(|at| {
            let waited = frame::clock(ui.ctx()) - at;
            // The clock went back (a new egui context): don't wait for it to catch up.
            let waiting = (0.0..secs).contains(&waited);
            if waiting {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(secs - waited));
            }
            !waiting
        })
    };
    let settle = due(app.canvas.reused, STILL_SECS) || due(app.canvas.no_inks, INKS_RETRY_SECS);
    if wait.is_none() && (!same_frame || app.canvas.texture.is_none() || settle) {
        let (fw, fh, frame) = frame_view(pixel, (w, h), &view, ppp);
        let opts = frame_options(app, &key, mask_view, smooth_images);
        draw_frame(app, ui, Frame { key: &key, doc: &doc, effects: &effects, size: (fw, fh), view: frame, opts, pixel });
    }
    // Placed documents' bitmaps are being made, or files placed in them read, also those that a frame
    // drawn here asked for: draw again when they are ready, or now when some are since `key` was made.
    if vectorcraft_render::placed_document::busy() || vectorcraft_render::placed_document::generation() != made {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(30));
    }
    report_deferred(app, &effects);
    // The status bar reports each image that a renderer (this thread's or the worker's) could not
    // decode, once per image in the process.
    let undecoded = vectorcraft_render::newly_undecodable(doc.images.values());
    if undecoded > 0 {
        canvas_notice(
            app,
            crate::i18n::msg_n(
                undecoded as u64,
                "{n} image couldn't be decoded and shows as a crossed box",
                "{n} images couldn't be decoded and show as crossed boxes",
                &[],
            ),
        );
    }
    if app.canvas.key.as_ref() == Some(&key) {
        // Another view that failed is asked for again when the canvas goes to it.
        for worker in [&mut app.canvas.worker, &mut app.canvas.fill_worker].into_iter().flatten() {
            worker.forget_other(&key);
        }
        if app.ui.status == RENDER_FAILED && !app.canvas.worker.as_ref().is_some_and(|w| w.gave_up(&key)) {
            app.status("");
        }
    }
    // After the other messages, which it replaces: the canvas shows an earlier frame.
    if app.canvas.worker.as_mut().is_some_and(|w| w.take_gave_up(&key)) {
        app.status(RENDER_FAILED);
    }
    finish_canvas_notices(app);
    // The pages carry the transparency grid, so the display draws no checkerboard of its own.
    // PLAN: assumed the display's document space is the frame's pixels (Pixel Preview's region
    // size, else the canvas's frame size), as `RasterDisplay::painted` takes a `PixelSize`.
    let (pw, ph) = pixel.map_or((w, h), |[x0, y0, x1, y1]| ((x1 - x0) as u32, (y1 - y0) as u32));
    let size = PixelSize::new(pw.max(1), ph.max(1));
    let ctx = ui.ctx().clone();
    let paint = AppPaint::new(|cx: &ContentPainterCx<'_>, at: CanvasView| {
        fill_uncovered(app, &ctx, &cx.painter, &key, &doc, at.rect, &at);
        reproject_frame(app, &cx.painter, &at, at.rect, (key.doc, at.rotation));
    });
    RasterDisplay::painted(tl!("Artwork"), size, paint).picture().show_at(ui, rect);
}

/// Outline and the held Image Trace source for a live canvas or a display-only pane.
pub(super) fn canvas_trace_inputs(app: &VectorcraftApp, pane: Option<Win>) -> (bool, Option<std::sync::Arc<Vec<vectorcraft_doc::NodeId>>>) {
    match pane {
        Some(win) => (crate::doc_windows::view(app, win).is_some_and(|view| view.outline), None),
        None => (app.outline_view(), app.ui.trace_hold_source.clone()),
    }
}

/// What the cached frame depends on.
pub(super) fn cache_key(
    app: &VectorcraftApp,
    ctx: &egui::Context,
    st: &vectorcraft_engine::DocState,
    t: &Tokens,
    v: &CanvasView,
    (w, h, ppp): (u32, u32, f32),
    (pixel, smooth_images, [plugins, fonts, stand_ins], placed): (Option<[i64; 4]>, bool, [u64; 3], u64),
) -> CacheKey {
    // Paths made into guides are drawn as the ruler guides are (Preferences › Guides & Grid).
    let [r, g, b, _] = guide_color(&app.session.prefs, t).0;
    let (outline, trace_source) = canvas_trace_inputs(app, None);
    CacheKey {
        guide: ([r, g, b], app.session.prefs.guide_style == "dots"),
        doc: st.uid as usize,
        revision: st.revision,
        interacting: st.interaction.is_some(),
        zoom: v.zoom,
        cx: v.center.x,
        cy: v.center.y,
        w,
        h,
        outline,
        trim: app.ui.view.trim_view,
        templates: app.ui.view.templates,
        guides: app.ui.view.guides_shown(),
        ppp,
        hidden: vec![],
        rot: v.rotation,
        anti_alias: app.session.prefs.anti_aliased_artwork,
        highlight_alternate_glyphs: app.session.prefs.highlight_alternate_glyphs,
        highlight_substituted_fonts: app.session.prefs.highlight_substituted_fonts,
        trim_inner_stroke_lobes: vectorcraft_render::effects::stroke::trims_inner_lobes(),
        placed,
        placed_inks: if !st.doc.images.is_empty() && vectorcraft_render::proof::view().separations.is_some() { app.plate_reads.redraws } else { 0 },
        plugins,
        fonts,
        stand_ins,
        pixel,
        smooth_images,
        isolated: st.isolation.map(|id| id.0),
        clipped_art: st.isolation.is_some() && app.session.prefs.show_clipped_art_in_isolation,
        isolation_dim: if st.isolation.is_some() {
            (app.ui.isolation_dim_drag.unwrap_or(app.session.prefs.isolation_dim_opacity).clamp(0.0, 100.0) * 10.0).round() as u16
        } else {
            0
        },
        // Appearance of Black › On Screen: Display All Blacks as Rich Black.
        rich_black: app.session.prefs.black_on_screen == "rich",
        // A tool's drag on the canvas, during an interaction (not a dialog's preview).
        dragging: app.session.in_interaction() && in_gesture(app, ctx),
        three_d_draft: crate::panels::three_d::drafting(app) && app.session.active().is_some_and(|active| active.uid == st.uid),
        trace_source,
        // Preferences › User Interface › Use Monitor Profile for Canvas.
        display: app.display_profile.key(app.session.prefs.monitor_profile_display),
        backdrop: backdrop(app, st, app.outline_view()),
        color: color_key(),
    }
}

/// [`CacheKey::color`] now: the active color settings, the working color settings and the loaded
/// profiles' generation.
fn color_key() -> (vectorcraft_color::cms::ColorSettings, vectorcraft_color::cms::ColorSettings, u64) {
    (vectorcraft_color::cms::active_settings(), vectorcraft_color::cms::working_settings(), vectorcraft_color::cms::profiles_generation())
}

/// [`CacheKey::plugins`], [`CacheKey::fonts`] and [`CacheKey::stand_ins`] of document `st`, one of the
/// documents open in `session`.
pub(super) fn followed_keys(canvas: &mut crate::CanvasCache, session: &vectorcraft_engine::Session, st: &vectorcraft_engine::DocState) -> [u64; 3] {
    [
        plugin_key(&mut canvas.plugin_keys, session, st),
        font_key(&mut canvas.font_keys, session, st),
        stand_in_key(&mut canvas.stand_in_keys, session, st),
    ]
}

/// [`CacheKey::plugins`] of document `st`, one of the documents open in `session`. `keys` holds each
/// document's value and the plug-in revision it was checked at, so a document is looked through only
/// once after each change of the plug-in revision.
pub(super) fn plugin_key(
    keys: &mut std::collections::HashMap<u64, (u64, u64)>,
    session: &vectorcraft_engine::Session,
    st: &vectorcraft_engine::DocState,
) -> u64 {
    follow_key(keys, session, st, vectorcraft_render::effects::plugin_revision(), vectorcraft_render::draws_plugin_effects)
}

/// [`CacheKey::fonts`] of document `st`, one of the documents open in `session`. `keys` holds each
/// document's value and the layout inputs it was checked at, so a document is looked through only
/// once after each change of the fonts or the hyphenation exceptions.
pub(super) fn font_key(
    keys: &mut std::collections::HashMap<u64, (u64, u64)>,
    session: &vectorcraft_engine::Session,
    st: &vectorcraft_engine::DocState,
) -> u64 {
    follow_key(keys, session, st, vectorcraft_text::shared_layout_inputs(), vectorcraft_render::draws_placed_documents)
}

/// [`CacheKey::stand_ins`] of document `st`, one of the documents open in `session`. `keys` holds each
/// document's value and the revision it was checked at.
fn stand_in_key(
    keys: &mut std::collections::HashMap<u64, (u64, u64)>,
    session: &vectorcraft_engine::Session,
    st: &vectorcraft_engine::DocState,
) -> u64 {
    follow_key(keys, session, st, vectorcraft_doc::placed_document::stand_ins_revision(), vectorcraft_render::draws_placed_documents)
}

/// A key field of document `st`, one of the documents open in `session`: when `st` was not checked
/// at `now`, it becomes `now` if `follows` is true of its document and otherwise stays as it was (0
/// until it first becomes `now`). `keys` holds each document's value and the `now` it was checked
/// at.
pub(super) fn follow_key(
    keys: &mut std::collections::HashMap<u64, (u64, u64)>,
    session: &vectorcraft_engine::Session,
    st: &vectorcraft_engine::DocState,
    now: u64,
    follows: impl FnOnce(&vectorcraft_doc::Document) -> bool,
) -> u64 {
    match keys.get(&st.uid) {
        Some(&(checked, key)) if checked == now => key,
        seen => {
            let key = if follows(&st.doc) { now } else { seen.map_or(0, |&(_, key)| key) };
            keys.retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid));
            keys.insert(st.uid, (now, key));
            key
        }
    }
}

/// [`CacheKey::placed`] of document `st`, one of the documents open in `session`. `keys` holds each
/// document's value and the placed-document bitmap generations it was checked at
/// ([`vectorcraft_render::placed_document::generation`]).
pub(super) fn placed_key(
    keys: &mut std::collections::HashMap<u64, crate::PlacedKey>,
    session: &vectorcraft_engine::Session,
    st: &vectorcraft_engine::DocState,
) -> u64 {
    placed_key_at(keys, session, st, vectorcraft_render::placed_document::generation(), vectorcraft_render::placed_document::made_between)
}

/// [`placed_key`] at generation `now`, with `made` giving the files whose bitmaps were made between
/// two generations ([`vectorcraft_render::placed_document::made_between`]). The value becomes `now`
/// when `st` shows a placed document of a file whose bitmap was made since the last check, or when
/// `made` no longer knows which files they were and `st` shows a placed document of a file in its
/// images, as [`vectorcraft_render::placed_area`] decides (every file shows while a pattern is
/// edited). Otherwise it stays: a bitmap made for another document, or for a file `st` keeps only
/// for Undo, leaves this document's frame as it is. A document checked for the first time takes
/// `now`.
pub(super) fn placed_key_at(
    keys: &mut std::collections::HashMap<u64, crate::PlacedKey>,
    session: &vectorcraft_engine::Session,
    st: &vectorcraft_engine::DocState,
    now: u64,
    made: impl FnOnce(u64, u64) -> Option<std::collections::HashSet<String>>,
) -> u64 {
    let entry = match keys.get(&st.uid).copied() {
        Some(p) if p.checked == now => return p.key,
        None => crate::PlacedKey { checked: now, key: now, before: (now, now) },
        Some(p) => {
            let images = &st.doc.images;
            // The files made that `st` holds: a placed document of one of them may show.
            let files: std::collections::HashSet<String> = if images.is_empty() {
                Default::default()
            } else {
                match made(p.checked, now) {
                    Some(files) => files.into_iter().filter(|f| images.contains_key(f)).collect(),
                    None => images.keys().cloned().collect(),
                }
            };
            let stays = matches!(vectorcraft_render::placed_area(&st.doc, &files), vectorcraft_render::Changed::Nothing);
            if stays { crate::PlacedKey { checked: now, ..p } } else { crate::PlacedKey { checked: now, key: now, before: (p.key, p.checked) } }
        }
    };
    keys.retain(|uid, _| session.documents().iter().any(|d| d.uid == *uid));
    keys.insert(st.uid, entry);
    entry.key
}

/// The generation after which the bitmaps made decide what a frame shown at [`CacheKey::placed`]
/// value `shown` draws again at value `key`, with `entry` the document's [`crate::PlacedKey`]. When
/// the value changed once since `shown`, it is the last generation `shown` was checked at: no
/// bitmap of the document's placed documents was made between `shown` and that generation.
/// Otherwise it is `shown`.
pub(super) fn placed_since(entry: Option<&crate::PlacedKey>, shown: u64, key: u64) -> u64 {
    entry.filter(|p| p.key == key && p.before.0 == shown).map_or(shown, |p| p.before.1)
}

/// What placed documents' bitmaps change in `doc` between a frame shown at [`CacheKey::placed`]
/// value `shown` and the frame at value `key`: where `doc` shows the files whose bitmaps were made
/// after [`placed_since`], with `entry` the document's [`crate::PlacedKey`] and `made` giving the
/// files whose bitmaps were made between two generations
/// ([`vectorcraft_render::placed_document::made_between`]). None when those files are no longer
/// known.
pub(super) fn placed_changes(
    entry: Option<&crate::PlacedKey>,
    shown: u64,
    key: u64,
    doc: &vectorcraft_doc::Document,
    made: impl FnOnce(u64, u64) -> Option<std::collections::HashSet<String>>,
) -> Option<vectorcraft_render::Changed> {
    if shown == key {
        return Some(vectorcraft_render::Changed::Nothing);
    }
    Some(vectorcraft_render::placed_area(doc, &made(placed_since(entry, shown, key), key)?))
}

/// Gather the notices of one canvas pass before publishing them as one
/// status. The status bar draws earlier in the UI pass, so replacing one
/// notice with another here would otherwise lose the first.
fn begin_canvas_notices(app: &mut VectorcraftApp, doc: usize) {
    if app.canvas.notices.as_ref().is_none_or(|(pending_doc, _)| *pending_doc != doc) {
        app.canvas.notices = Some((doc, Vec::new()));
    }
    app.canvas.collecting_notices = true;
}

fn canvas_notice(app: &mut VectorcraftApp, notice: impl Into<String>) {
    let notice = notice.into();
    if app.canvas.collecting_notices
        && let Some((_, notices)) = &mut app.canvas.notices
    {
        if !notices.contains(&notice) {
            notices.push(notice);
        }
    } else {
        // The individual frame reporters also run without picture() in tests.
        app.status(notice);
    }
}

fn finish_canvas_notices(app: &mut VectorcraftApp) {
    app.canvas.collecting_notices = false;
    // A failed view keeps its existing, higher-priority message. Retain
    // the other notices until a frame can show them; do not lose them just
    // because its shown-frame warning flags have already been updated.
    if app.ui.status == RENDER_FAILED {
        return;
    }
    if let Some((_, notices)) = app.canvas.notices.take()
        && !notices.is_empty()
    {
        app.status_with_command_warnings(&notices.iter().map(String::as_str).collect::<Vec<_>>());
    }
}

/// Once the first view of a document has been drawn, the status bar says how many plug-in effect
/// stages it left deferred, if any.
fn report_deferred(app: &mut VectorcraftApp, effects: &vectorcraft_plugins::deferred::Deferrals) {
    if let Some(n) = effects.take_report().filter(|n| *n > 0) {
        canvas_notice(
            app,
            crate::i18n::msg_n(
                n as u64,
                "Opened with {n} plug-in effect deferred. Effect › Refresh Deferred Effects runs it.",
                "Opened with {n} plug-in effects deferred. Effect › Refresh Deferred Effects runs them.",
                &[],
            ),
        );
    }
}

/// Start the render worker, and upload the frame it finished. In unit tests no worker thread
/// starts and every frame renders on this thread, as with `VECTORCRAFT_SYNC_RENDER` set: a test
/// that needs a worker gives the canvas one whose frames it finishes itself
/// ([`crate::render_worker::Worker::test_channel`]).
pub(super) fn poll_worker(app: &mut VectorcraftApp, ui: &Ui, key_doc: usize) {
    if !app.canvas.worker_started {
        app.canvas.worker_started = true;
        if !crate::under_test() && std::env::var_os("VECTORCRAFT_SYNC_RENDER").is_none() {
            app.canvas.worker = crate::render_worker::Worker::spawn(ui.ctx().clone());
            app.canvas.fill_worker = crate::render_worker::Worker::spawn(ui.ctx().clone());
        }
    }
    if let Some(worker) = app.canvas.fill_worker.as_mut() {
        worker.look();
    }
    if let Some(done) = app.canvas.worker.as_mut().and_then(|w| w.poll()) {
        show_worker_frame(app, ui.ctx(), done, key_doc);
    }
    if app.canvas.worker.as_ref().is_some_and(crate::render_worker::Worker::disconnected) {
        app.canvas.worker = None;
    }
}

/// Upload frame `done` from the render worker when it is of document `key_doc` and not older than
/// the frame shown. This prevents canvas freezes during continuous edits (drags, arrow nudges, MCP
/// command bursts) while ensuring obsolete out-of-order frames are dropped. A frame whose color key
/// ([`CacheKey::color`]) is not the current one is dropped too: the worker converted its colors
/// with the settings in force while it rendered, which may not be the ones in its key, and the next
/// frame renders again with the current ones. A frame drawn with a different stroke trimming
/// setting ([`CacheKey::trim_inner_stroke_lobes`]) is also dropped.
pub(super) fn show_worker_frame(app: &mut VectorcraftApp, ctx: &egui::Context, done: crate::render_worker::Done, key_doc: usize) {
    let not_older = app.canvas.key.as_ref().filter(|k| k.doc == done.key.doc).is_none_or(|k| done.key.revision >= k.revision);
    if done.key.doc != key_doc
        || !not_older
        || done.key.color != color_key()
        || done.key.trim_inner_stroke_lobes != vectorcraft_render::effects::stroke::trims_inner_lobes()
    {
        return;
    }
    // The frame replaces the one the failure was about, also when the canvas has moved on from this frame's view. A
    // deferred frame of the view that failed leaves it given up.
    if app.ui.status == RENDER_FAILED && !app.canvas.worker.as_ref().is_some_and(crate::render_worker::Worker::gave_any_up) {
        app.status("");
    }
    report_contours(app, &done.key, (done.contour_fallback, done.contour_reduced));
    report_placement_refusal(app, &done.key, done.placement_refusal);
    report_no_inks(app, ctx, done.key.doc, done.no_inks);
    upload(app, ctx, done.img, done.key.pixel.is_some());
    if let Some(d) = app.session.documents().iter().find(|d| d.uid as usize == done.key.doc) {
        d.plugin_effects.first_view_done();
    }
    // Drop scratch rasters on a new worker frame, but keep the cost across edits in the same view.
    // A cost over budget is dropped once when the document's whole frames become fast.
    // A frame with copied pixels or stacks left for later does not show what a whole one costs.
    let fast_frame = !done.reused && !done.deferred && done.ms <= WORKER_PATCH_BUDGET_MS;
    app.canvas.patch_renderer = app.canvas.patch_renderer.take().and_then(|cache| {
        let last_ms = cache.last_ms?;
        let shown = app.canvas.key.as_ref()?;
        let became_fast = last_ms > WORKER_PATCH_BUDGET_MS && cache.slow_frame && fast_frame;
        (!became_fast
            && app.canvas.from_worker
            && *shown
                == CacheKey {
                    revision: shown.revision,
                    placed: shown.placed,
                    interacting: shown.interacting,
                    dragging: shown.dragging,
                    ..done.key.clone()
                })
        .then_some(PatchCache { renderer: None, ..cache })
    });
    app.canvas.key = Some(done.key);
    app.canvas.shown = Some((done.doc, done.opts));
    app.perf.render_ms = done.ms;
    // A frame with copied pixels leaves `last_ms` at the whole frame's.
    if !done.reused {
        app.canvas.last_ms = done.ms;
    }
    // Copied pixels, or stacks left for a later frame: rendered whole again once still.
    app.canvas.reused = (done.reused || done.deferred).then(|| frame::clock(ctx));
    app.canvas.moved = done.moved > 0;
    app.canvas.from_worker = true;
    app.canvas.whole_frames = done.view_sized;
    app.canvas.view_sized_bounds = None;
}

/// Tell when the shown document first reaches its nested-placement drawing
/// allowance, without repeating the status on every redraw.
fn report_placement_refusal(app: &mut VectorcraftApp, key: &CacheKey, refused: bool) {
    let same_doc = app.canvas.key.as_ref().is_some_and(|shown| shown.doc == key.doc);
    if refused && !(same_doc && app.canvas.placement_refusal) {
        canvas_notice(app, "The canvas reached its drawing limit for nested placed documents. Some show previews or are missing.");
    }
    app.canvas.placement_refusal = refused;
}

/// Keep whether the frame of `key`, about to be shown, drew a contour gradient with its first stop
/// (`fallback`) or at a lower resolution than the view's (`reduced`), and say so in the status when
/// the frame shown did not.
fn report_contours(app: &mut VectorcraftApp, key: &CacheKey, (fallback, reduced): (bool, bool)) {
    let same_doc = app.canvas.key.as_ref().is_some_and(|shown| shown.doc == key.doc);
    let (had_fallback, had_reduced) = (same_doc && app.canvas.contour_fallback, same_doc && app.canvas.contour_reduced);
    // A frame of an interaction draws drafts, which it does not count as reduced: the still frame
    // after it tells, without saying again what the one before it said.
    let reduced = reduced || key.interacting && had_reduced;
    match (fallback && !had_fallback, reduced && !had_reduced) {
        (true, true) => canvas_notice(
            app,
            "A contour gradient could not be rasterized, and the canvas displays its first color stop. \
             Another is drawn at a lower resolution, and thin parts of it may be missing.",
        ),
        (true, false) => canvas_notice(app, "A contour gradient could not be rasterized. The canvas displays its first color stop."),
        (false, true) => canvas_notice(app, "A contour gradient is drawn at a lower resolution, and thin parts of it may be missing."),
        (false, false) => {}
    }
    app.canvas.contour_fallback = fallback;
    app.canvas.contour_reduced = reduced;
}

/// Note whether the new frame of document `doc` leaves out a CMYK image there isn't enough memory for
/// the inks of (`lacks`), to render it again later ([`crate::CanvasCache::no_inks`]), and say so when
/// the frame before it left none out.
fn report_no_inks(app: &mut VectorcraftApp, ctx: &egui::Context, doc: usize, lacks: bool) {
    let same_doc = app.canvas.key.as_ref().is_some_and(|key| key.doc == doc);
    if lacks && (app.canvas.no_inks.is_none() || !same_doc) {
        canvas_notice(app, "There isn't enough memory for the inks of a CMYK image, so it isn't shown.");
    }
    app.canvas.no_inks = lacks.then(|| frame::clock(ctx));
}

/// Ask for a frame when the placed documents' bitmap generation
/// ([`vectorcraft_render::placed_document::generation`]) went from `before` to `after` while a
/// picture ([`picture`]), or the part of it an edit changed, was drawn. Without workers the drawing
/// made the bitmap itself, so none is pending afterwards, and it may have shown another in its place.
pub(super) fn show_bitmaps_made(ctx: &egui::Context, before: u64, after: u64) {
    if after != before {
        ctx.request_repaint();
    }
}

/// The size and view matrix of the frame to render: the pixel region in Pixel Preview, else the whole canvas.
pub(super) fn frame_view(pixel: Option<[i64; 4]>, (w, h): (u32, u32), v: &CanvasView, ppp: f32) -> (u32, u32, Affine) {
    match pixel {
        Some([x0, y0, x1, y1]) => ((x1 - x0) as u32, (y1 - y0) as u32, Affine::translate((-x0 as f64, -y0 as f64))),
        None => (
            w,
            h,
            Affine::translate((w as f64 / 2.0, h as f64 / 2.0))
                * Affine::rotate(v.rotation.to_radians())
                * Affine::scale(v.zoom * ppp as f64)
                * Affine::translate(-v.center.to_vec2()),
        ),
    }
}

/// The options the canvas renders the document with.
pub(super) fn frame_options(
    app: &VectorcraftApp,
    key: &CacheKey,
    mask_view: Option<vectorcraft_doc::NodeId>,
    smooth_images: bool,
) -> vectorcraft_render::RenderOptions {
    let opts = trace_options(key.outline, key.trace_source.clone());
    vectorcraft_render::RenderOptions {
        background: None,
        artboards: false,
        proof: vectorcraft_render::proof::active_proof(),
        color_single_plate: vectorcraft_render::proof::color_single_plate(),
        overprint_preview: vectorcraft_render::proof::overprint_preview_on(),
        trim: app.ui.view.trim_view,
        hide_templates: !app.ui.view.templates,
        hide_guides: !app.ui.view.guides_shown(),
        tile_edge: vectorcraft_color::Color::from_hex(&app.session.prefs.pattern_tile_edge_color).map_or(opts.tile_edge, |c| {
            let [r, g, b, _] = c.to_rgba8(1.0);
            [r, g, b]
        }),
        guide: key.guide,
        mask_view,
        highlight_substitutions: true,
        // Type › Highlight Alternate Glyphs (#394): pink behind OpenType substitutions.
        highlight_alternate_glyphs: app.session.prefs.highlight_alternate_glyphs,
        // Type › Highlight Substituted Fonts: pink behind text in a substitute font.
        highlight_substituted_fonts: app.session.prefs.highlight_substituted_fonts,
        // General › Anti-aliased Artwork: off, edges are hard on screen (raster effects and
        // pattern tiles stay smooth).
        anti_alias: if app.session.prefs.anti_aliased_artwork { vectorcraft_render::AntiAlias::Art } else { vectorcraft_render::AntiAlias::None },
        progressive_placed: true,
        smooth_images,
        // Out of Pixel Preview only enlarged images show their pixels.
        smooth_shrunk_images: key.pixel.is_none(),
        // Isolation mode: the art around the isolated group or layer is dimmed (#833).
        isolated: key.isolated.map(vectorcraft_doc::NodeId),
        // General › Show Clipped Art in Isolation Mode.
        clipped_art_in_isolation: key.clipped_art,
        clipped_art_outlines: key.clipped_art,
        isolation_dim: (f32::from(key.isolation_dim) / 1000.0).clamp(0.0, 1.0),
        // Images far smaller on screen than they are sample their mip levels (#1244).
        image_mips: true,
        // An image whose pixels can't be decoded shows as a crossed box, and the status message
        // below reports it.
        mark_undecoded_images: true,
        // During a drag or a dialog's preview, objects that only moved draw their raster
        // effects from the cached rasters of an earlier frame (#1257).
        interacting: key.interacting,
        // During a tool's drag, raster effects without a cached raster to draw render at a
        // lower resolution (#2558); the frame after the drag renders them as a still frame does.
        dragging: key.dragging,
        // While a 3D and Materials panel control is dragged in this document, rendered 3D effects draw at Low
        // quality; the frame after the drag draws them at the quality each holds.
        three_d_draft: key.three_d_draft,
        rich_black: key.rich_black,
        ..opts
    }
}

/// Image Trace options shared by the canvas frame and its object center overlay.
pub(super) fn trace_options(outline: bool, trace_source: Option<std::sync::Arc<Vec<vectorcraft_doc::NodeId>>>) -> vectorcraft_render::RenderOptions {
    vectorcraft_render::RenderOptions { outline, trace_views: true, trace_source, ..Default::default() }
}

/// Samples one pixel of the canvas artwork and the paper under it in sRGB. Display monitor
/// conversion, selection outlines, and other controls are outside the artwork composite.
pub(super) fn sample_color(app: &mut VectorcraftApp, ui: &Ui, view: &CanvasView, at: Point) -> Option<Srgba> {
    if !view.rect.contains(view.to_screen(at)) {
        return None;
    }
    let st = app.session.active()?;
    let env = Env::of(ui);
    let ppp = ui.ctx().pixels_per_point();
    let max_side = ui.ctx().input(|i| i.max_texture_side);
    let pixel = (app.ui.view.pixel_preview && view.zoom * f64::from(ppp) > 1.0).then(|| pixel_region(view, max_side)).flatten();
    let ppp = frame_ppp(view.rect.size(), ppp, max_side);
    let (w, h) = frame_size(view.rect.size(), ppp);
    let smooth = smooth_images(&app.session.prefs, pixel.is_some());
    let key = cache_key(app, ui.ctx(), st, env.tokens.tokens(), view, (w, h, ppp), (pixel, smooth, [0; 3], 0));
    let mut opts = frame_options(app, &key, st.shown_mask(), smooth);
    opts.clipped_art_outlines = false;
    let (w, h, matrix) = frame_view(pixel, (w, h), view, ppp);
    let point = matrix * at;
    if !Rect::new(0.0, 0.0, f64::from(w), f64::from(h)).contains(point) {
        return None;
    }
    let (x, y) = (point.x.floor() as u32, point.y.floor() as u32);
    let paper = if key.outline {
        [255; 3]
    } else {
        // Pixel Preview magnifies artwork texels but draws the paper separately in screen space.
        let paper_at = if pixel.is_some() { at } else { matrix.inverse() * Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5) };
        sample_paper(&artwork_backdrop(app, st), view, paper_at).unwrap_or_else(|| {
            let c = super::artboards::pasteboard_color(app, st, false)
                .fill()
                .map_or_else(|| StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.surface.canvas).egui(), |c| c.0);
            [c.r(), c.g(), c.b()]
        })
    };
    // Keep neighboring pixels for gradient mesh edges, which spread color out from their filled pixels.
    const MARGIN: u32 = 3;
    let (left, top) = (x.saturating_sub(MARGIN), y.saturating_sub(MARGIN));
    let (right, bottom) = (w.min(x + MARGIN + 1), h.min(y + MARGIN + 1));
    let sample = Affine::translate((-f64::from(left), -f64::from(top))) * matrix;
    let renderer = patch_renderer(&mut app.canvas.patch_renderer);
    let image = st.plugin_effects.view(|| canvas_render(renderer, |r| r.render(&st.doc, right - left, bottom - top, sample, &opts)));
    let offset = (4 * ((y - top) * image.width + x - left)) as usize;
    let &[r, g, b, a] = image.pixels.get(offset..)?.first_chunk::<4>()?;
    let under = 255 - u32::from(a);
    let mix = |art, paper| (u32::from(art) + (u32::from(paper) * under + 127) / 255).min(255) as f32 / 255.0;
    Some(Srgba::rgb(mix(r, paper[0]), mix(g, paper[1]), mix(b, paper[2])))
}

fn sample_paper(backdrop: &crate::display_profile::Backdrop, view: &CanvasView, at: Point) -> Option<[u8; 3]> {
    let Some((colors, cell)) = backdrop.grid else { return backdrop.paper_at(at, view.zoom) };
    let Some((board, _)) = backdrop.artboards.iter().rev().find(|(board, _)| board.abs().contains(at)) else {
        return backdrop.everywhere;
    };
    // The checker is anchored at the projected artboard origin, with cells along the screen axes.
    let offset = view.to_screen(at) - view.to_screen(board.abs().origin());
    let cells = (offset.x / cell).floor() + (offset.y / cell).floor();
    Some(colors[usize::from(cells.rem_euclid(2.0) >= 1.0)])
}

/// A frame to render: here, or on the worker.
struct Frame<'a> {
    key: &'a CacheKey,
    doc: &'a std::sync::Arc<vectorcraft_doc::Document>,
    /// The document's deferred plug-in effect stages: the frame renders inside their view.
    effects: &'a vectorcraft_plugins::deferred::Deferrals,
    size: (u32, u32),
    view: Affine,
    opts: vectorcraft_render::RenderOptions,
    pixel: Option<[i64; 4]>,
}

/// How long the UI thread waits for a document's first frame from the render worker before it
/// shows the document's paper without the art: about a frame at 60 Hz.
pub(crate) const FIRST_FRAME_GRACE: std::time::Duration = std::time::Duration::from_millis(16);

/// How long a render on this thread that began at `t0` ([`monotonic_ms`]) took, in milliseconds. In the crates that hold
/// this crate's tests it is the time `TEST_RENDER_MS` starts with.
#[cfg(not(test))]
fn render_ms(t0: f64) -> f64 {
    if crate::under_test() { 1.0 } else { monotonic_ms() - t0 }
}

/// How long the UI thread waits for a document's first frame: [`FIRST_FRAME_GRACE`], and not at all in the crates that
/// hold this crate's tests.
#[cfg(not(test))]
fn first_frame_grace() -> std::time::Duration {
    if crate::under_test() { std::time::Duration::ZERO } else { FIRST_FRAME_GRACE }
}

#[cfg(test)]
thread_local! {
    /// The time a render on the UI thread takes in unit tests, in milliseconds: what a frame's
    /// time decides (whether the next frame is slow) is the same on every run. A test
    /// can set it to make the canvas's renders slow or fast.
    pub(crate) static TEST_RENDER_MS: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
    /// How long the UI thread waits for a document's first frame in unit tests: none, so only a
    /// frame the test finished before it lands in the wait. A test that answers the job from
    /// another thread sets [`std::time::Duration::MAX`] to wait for that answer.
    pub(crate) static TEST_FIRST_FRAME_GRACE: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) };
    /// Run once in unit tests by the next wait for a document's first frame, after the job is
    /// queued and before the wait: a test can finish the job and end the worker there.
    pub(crate) static TEST_BEFORE_FIRST_FRAME_WAIT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// The budget for making stacks' pixels a frame of the canvas has in unit tests
    /// ([`canvas_stack_budget`]). A test can set a small one to make the canvas defer stacks.
    pub(crate) static TEST_STACK_BUDGET: std::cell::Cell<u64> = const { std::cell::Cell::new(vectorcraft_render::STACK_WORK_BUDGET) };
    /// The most bytes a drag's layers hold together in unit tests ([`most_layer_bytes`]).
    pub(crate) static TEST_LAYER_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_KEPT_BYTES) };
    /// How many whole frames [`render_job`] rendered on this thread, the frames without the objects
    /// a drag moves ([`DragLayers`]) included.
    pub(crate) static WHOLE_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times [`render_job`] rendered the objects a drag moves on their own ([`DragLayers`])
    /// on this thread.
    pub(crate) static LAYER_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times [`render_job`] measured the objects a drag moves and those drawn after them
    /// ([`drag_layers`]) on this thread.
    pub(crate) static DRAG_MEASURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count one more in `counter` ([`WHOLE_RENDERS`], [`LAYER_RENDERS`], [`DRAG_MEASURES`]).
#[cfg(test)]
fn counted(counter: &'static std::thread::LocalKey<std::cell::Cell<usize>>) {
    counter.with(|c| c.set(c.get() + 1));
}

/// [`render_ms`] in unit tests: the time [`TEST_RENDER_MS`] holds.
#[cfg(test)]
fn render_ms(_t0: f64) -> f64 {
    TEST_RENDER_MS.with(std::cell::Cell::get)
}

/// [`first_frame_grace`] in unit tests: the time [`TEST_FIRST_FRAME_GRACE`] holds, after running
/// [`TEST_BEFORE_FIRST_FRAME_WAIT`].
#[cfg(test)]
fn first_frame_grace() -> std::time::Duration {
    if let Some(before) = TEST_BEFORE_FIRST_FRAME_WAIT.with(|hook| hook.borrow_mut().take()) {
        before();
    }
    TEST_FIRST_FRAME_GRACE.with(std::cell::Cell::get)
}

/// Draw `region` of `frame` again, into the texture of the frame shown, which then shows `frame`'s
/// key: only the document changed since the frame shown, in that part of it
/// ([`changed_pixels`]). `None`: nothing in view changed. `last_ms` stays the whole frame's.
///
/// A part that drew art in a way that depends on the frame's size
/// ([`vectorcraft_render::FrameStats::view_sized`]), draws effects at a drag's lower resolution
/// ([`vectorcraft_render::FrameStats::previewed`]), leaves out a CMYK image for want of memory for
/// its inks, or uses this thread's moved rasters over a worker frame, could differ from the frame around it. It is not drawn, false is returned,
/// and the edits after it render whole until the next whole frame is
/// shown ([`crate::CanvasCache::whole_frames`]).
fn draw_changed(app: &mut VectorcraftApp, frame: &Frame, region: Option<[u32; 4]>) -> bool {
    let Frame { key, doc, effects, view, opts, pixel, .. } = frame;
    let t0 = monotonic_ms();
    if region.is_none() {
        // Nothing in view to draw again: what was made to measure the edit isn't drawn.
        app.canvas.renderer.finish_measurement_only();
    } else if texture_kept(&app.canvas) {
        // The part is drawn into the texture the frame kept from before isolation mode changed
        // shares, so that frame no longer holds its own pixels.
        app.canvas.isolation_frame = None;
    }
    let display = app.display_profile.transform(app.session.prefs.monitor_profile_display);
    if let (Some([x0, y0, x1, y1]), Some(tex)) = (region, &mut app.canvas.texture) {
        let part_view = Affine::translate((-f64::from(x0), -f64::from(y0))) * *view;
        let plain_patch = app.canvas.view_sized_bounds.is_some();
        let renderer = if plain_patch { patch_renderer(&mut app.canvas.patch_renderer) } else { &mut app.canvas.renderer };
        let failed = vectorcraft_render::decode_failures();
        let part = effects.view(|| {
            canvas_render(renderer, |renderer| {
                if plain_patch {
                    renderer.render_plain_patch_words(doc, x1 - x0, y1 - y0, part_view, opts)
                } else {
                    Some(renderer.render_words(doc, x1 - x0, y1 - y0, part_view, opts))
                }
            })
        });
        let Some(mut part) = part else {
            app.canvas.view_sized_bounds = None;
            return false;
        };
        if renderer.stats.view_sized > 0
            || renderer.stats.previewed > 0
            || renderer.stats.drafted > 0
            || renderer.stats.stacks_deferred > 0
            || renderer.stats.contour_fallbacks + renderer.stats.contour_reduced > 0
            || lacks_inks(failed)
            || app.canvas.contour_fallback
            || app.canvas.contour_reduced
            || app.canvas.placement_refusal
            || app.canvas.from_worker && renderer.stats.moved > 0
        {
            app.canvas.whole_frames = true;
            app.canvas.view_sized_bounds = None;
            return false;
        }
        let width = part.width;
        crate::display_profile::convert_over(display.as_deref(), bytemuck::cast_slice_mut(&mut part.pixels), width, part_view, key.over());
        let color = color_image_owned(part);
        let options = if pixel.is_some() { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
        tex.set_partial([x0 as usize, y0 as usize], color, options);
        app.canvas.moved |= renderer.stats.moved > 0;
        if plain_patch {
            app.canvas.renderer.finish_measurement_only();
        }
    }
    app.canvas.key = Some((*key).clone());
    app.canvas.shown = Some(((*doc).clone(), opts.clone()));
    app.perf.render_ms = render_ms(t0);
    true
}

/// With `waits_for_still` set (the web build) and the last render slow, an edit while the view
/// moves (a tool's drag that scrolls the view at an edge of the canvas, or a wheel scroll during a
/// drag) is drawn into the frame shown, at the view it was rendered for: the part the edit changed
/// only ([`changed_pixels`]). The frame shown then stays drawn reprojected with the view, and the
/// canvas renders whole once the view has been still for [`STILL_SECS`], as for a view change
/// without an edit (#8688). When more than the view and the document differ from the frame shown,
/// or the edit changed more than half of it, nothing is drawn here: the frame renders whole.
fn edit_in_frame_shown(
    app: &mut VectorcraftApp,
    key: &CacheKey,
    doc: &std::sync::Arc<vectorcraft_doc::Document>,
    effects: &vectorcraft_plugins::deferred::Deferrals,
    drawn: &CanvasView,
    (mask_view, smooth_images): (Option<vectorcraft_doc::NodeId>, bool),
) {
    let slow = app.canvas.last_ms > 8.0 && app.canvas.texture.is_some();
    let Some(shown) = app.canvas.key.clone().filter(|_| slow) else { return };
    let at_shown = CacheKey {
        zoom: shown.zoom,
        cx: shown.cx,
        cy: shown.cy,
        w: shown.w,
        h: shown.h,
        ppp: shown.ppp,
        rot: shown.rot,
        pixel: shown.pixel,
        ..key.clone()
    };
    if at_shown == shown || at_shown == *key || shown.pixel.is_some() != key.pixel.is_some() {
        return;
    }
    let mut v = *drawn;
    (v.center, v.zoom, v.rotation) = (Point::new(shown.cx, shown.cy), shown.zoom, shown.rot);
    let (w, h, view) = frame_view(at_shown.pixel, (at_shown.w, at_shown.h), &v, at_shown.ppp);
    let opts = frame_options(app, &at_shown, mask_view, smooth_images);
    if let Some(region) = changed_pixels(app, &at_shown, doc, &opts, view, w, h) {
        draw_changed(app, &Frame { key: &at_shown, doc, effects, size: (w, h), view, opts, pixel: at_shown.pixel }, region);
    }
}

fn draw_frame(app: &mut VectorcraftApp, ui: &Ui, frame: Frame) {
    let Frame { key, doc, effects, size: (w, h), view, opts, pixel } = frame;
    // The frame shown stays when the worker gave this one up, and the status bar says so ([`picture`]).
    if app.canvas.worker.as_ref().is_some_and(|w| w.gave_up(key)) {
        return;
    }
    // After either worker fails, let the main worker draw the document if it is available.
    let failing =
        app.canvas.worker.as_ref().is_some_and(|w| w.failed_in(key.doc) || app.canvas.fill_worker.as_ref().is_some_and(|w| w.failed_in(key.doc)));
    let patch_start = monotonic_ms();
    // Going back to an isolation shows the frame kept from before it changed, when only a part of
    // it needs drawing again.
    let warnings_shown = (app.canvas.contour_fallback, app.canvas.contour_reduced, app.canvas.placement_refusal);
    let back = if failing { None } else { isolation_changed(app, key, doc, &opts, view, (w, h)) };
    // Frames that would be slow on this thread (the last one took over 8 ms) go
    // to the worker. An interaction's frames stay on the worker once it drew the frame shown:
    // its renderer keeps the rasters of the art's effects that make those frames fast, and this
    // thread's renderer has none, so a frame fast on the worker would be slow here. An edit in a
    // part of the frame shown is drawn again here, unless that part would differ ([`draw_changed`]).
    let same_doc = app.canvas.key.as_ref().is_some_and(|k| k.doc == key.doc);
    if !same_doc {
        app.canvas.patch_renderer = None;
    }
    let settling = app.canvas.moved && !key.interacting;
    let staying = key.interacting && app.canvas.from_worker;
    // A document's first frame (opened, or its tab chosen) renders on the worker too: how long it
    // takes is not known yet, and a heavy one froze the window for seconds (#4155). Its paper and
    // artboards show meanwhile.
    let first = app.canvas.texture.is_none() || !same_doc;
    // After a patch over budget, the worker draws every edit, and this thread doesn't measure what
    // changed, until a worker frame of another view shows or whole frames become fast
    // ([`show_worker_frame`]).
    let over_budget =
        app.canvas.from_worker && app.canvas.patch_renderer.as_ref().and_then(|cache| cache.last_ms).is_some_and(|ms| ms > WORKER_PATCH_BUDGET_MS);
    let heavy = doc.canvas.is_infinite() || first || app.canvas.last_ms > 8.0 || settling || staying || over_budget || failing;
    let changed = back.or_else(|| if over_budget || failing { None } else { changed_pixels(app, key, doc, &opts, view, w, h) });
    // A new view can copy from the worker's last frame. The frame shown asked for again renders
    // whole. The worker keeps either one for the next pan to copy from.
    let may_copy = app.canvas.key.as_ref() != Some(key);
    let display = app.display_profile.transform(app.session.prefs.monitor_profile_display);
    let mut landed = None;
    // Only the document changed since the frame shown, in a part of it: that part is rendered
    // again, here, into the texture. `last_ms` stays the whole frame's.
    let part = Frame { key, doc, effects, size: (w, h), view, opts, pixel };
    let worker_patch = app.canvas.from_worker && changed.flatten().is_some();
    let drawn = changed.is_some_and(|region| draw_changed(app, &part, region));
    if worker_patch {
        // Even a patch rejected after drawing spent time here. Include change measurement,
        // rasterization, display conversion and the texture update when it was accepted.
        let slow_frame = app.canvas.last_ms > WORKER_PATCH_BUDGET_MS;
        let cache = app.canvas.patch_renderer.get_or_insert_with(PatchCache::default);
        (cache.last_ms, cache.slow_frame) = (Some(render_ms(patch_start)), slow_frame);
    }
    if back.is_some() {
        went_back(app, key, drawn, warnings_shown);
    }
    let Frame { opts, .. } = part;
    let rendered_inline = match (&mut app.canvas.worker, heavy, drawn) {
        (_, _, true) => false,
        (Some(worker), true, false) => {
            // The worker draws the frame: what this thread's renderer made to measure the edit
            // isn't drawn here.
            app.canvas.renderer.finish_measurement_only();
            let queued = worker.submit(crate::render_worker::Job {
                key: key.clone(),
                doc: doc.clone(),
                w,
                h,
                view,
                opts: opts.clone(),
                scope: vectorcraft_engine::file_access::ScopeHandle::capture(),
                fonts: vectorcraft_text::FontWait::current(),
                effects: effects.clone(),
                may_copy,
                may_keep: true,
                display: display.clone(),
            });
            // A light document's first frame is ready within the grace and shows in this frame,
            // with no frame of bare paper. Waited for once, when the frame is queued.
            if first && queued {
                landed = worker.wait(first_frame_grace());
            }
            // This frame, landed as the worker ended, still shows; the next pass drops the worker.
            // Any other frame is drawn here instead.
            worker.disconnected() && landed.as_ref().is_none_or(|done| done.key != *key)
        }
        _ => true,
    };
    if rendered_inline {
        if app.canvas.worker.as_ref().is_some_and(crate::render_worker::Worker::disconnected) {
            app.canvas.worker = None;
        }
        let t0 = monotonic_ms();
        let renderer = &mut app.canvas.renderer;
        let failed = vectorcraft_render::decode_failures();
        let mut img = effects.view(|| canvas_render(renderer, |renderer| renderer.render_words(doc, w, h, view, &opts)));
        effects.first_view_done();
        let width = img.width;
        crate::display_profile::convert_over(display.as_deref(), bytemuck::cast_slice_mut(&mut img.pixels), width, view, key.over());
        upload(app, ui.ctx(), img, pixel.is_some());
        let stats = app.canvas.renderer.stats;
        report_contours(app, key, (stats.contour_fallbacks > 0, stats.contour_reduced > 0));
        report_placement_refusal(app, key, stats.placement_refusals > 0);
        report_no_inks(app, ui.ctx(), key.doc, lacks_inks(failed));
        if app.canvas.no_inks.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(INKS_RETRY_SECS));
        }
        app.canvas.key = Some(key.clone());
        app.canvas.shown = Some((doc.clone(), opts.clone()));
        app.perf.render_ms = render_ms(t0);
        app.canvas.last_ms = app.perf.render_ms;
        app.canvas.moved = app.canvas.renderer.stats.moved > 0;
        let stats = app.canvas.renderer.stats;
        // A patch over a draft or a preview would have other pixels than the frame around it.
        let coarse = stats.previewed > 0 || stats.drafted > 0;
        app.canvas.whole_frames = stats.view_sized > 0 || coarse;
        app.canvas.view_sized_bounds = if app.canvas.waits_for_still && !coarse { stats.view_sized_bounds() } else { None };
        if app.canvas.view_sized_bounds.is_none() {
            app.canvas.patch_renderer = None;
        } else if let Some(cache) = &mut app.canvas.patch_renderer {
            cache.last_ms = None;
        }
        app.canvas.from_worker = false;
        // Stacks left for a later frame: rendered whole again once still.
        app.canvas.reused = (stats.stacks_deferred > 0).then(|| frame::clock(ui.ctx()));
        // With nothing else to draw, a pass still comes to render it whole once still: the
        // wait for it was looked at earlier in this pass, before this frame was drawn. A worker frame is
        // shown before that wait is looked at, which asks for the pass itself.
        if stats.stacks_deferred > 0 {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(STILL_SECS));
        }
    }
    if !rendered_inline && let Some(done) = landed {
        show_worker_frame(app, ui.ctx(), done, key.doc);
    }
}

/// The paper [`super::paint_paper`] draws for document `st`, which translucent art is blended with
/// before the display profile's conversion. None without a display profile, and in Outline
/// (`outline`), whose white canvas is the interface's.
pub(super) fn backdrop(
    app: &VectorcraftApp,
    st: &vectorcraft_engine::DocState,
    outline: bool,
) -> Option<std::sync::Arc<crate::display_profile::Backdrop>> {
    if outline || app.display_profile.transform(app.session.prefs.monitor_profile_display).is_none() {
        return None;
    }
    Some(std::sync::Arc::new(artwork_backdrop(app, st)))
}

fn artwork_backdrop(app: &VectorcraftApp, st: &vectorcraft_engine::DocState) -> crate::display_profile::Backdrop {
    let rgb = |c: Color32| [c.r(), c.g(), c.b()];
    let setup = &st.doc.setup;
    let paper = paper_color(setup);
    if shows_artboards(app) {
        crate::display_profile::Backdrop {
            // In Overprint Preview the canvas around the artboards is white paper.
            everywhere: vectorcraft_render::proof::overprint_preview_on().then_some([255; 3]),
            artboards: st.doc.artboards.iter().map(|ab| (ab.rect, rgb(artboard_paper(ab, paper)))).collect(),
            grid: shows_transparency_grid(st, app.session.prefs.transparency_grid_by_default).then(|| {
                let (size, colors) = app.session.prefs.transparency_grid_appearance(setup);
                (colors.map(|c| rgb(crate::panels::c32(&c))), size.cell())
            }),
        }
    } else {
        crate::display_profile::Backdrop { everywhere: Some(rgb(paper)), artboards: vec![], grid: None }
    }
}

/// The last rendered frame, placed through the current view `view` while a new one is on its way.
fn reproject_frame(app: &VectorcraftApp, painter: &egui::Painter, view: &CanvasView, rect: egui::Rect, (key_doc, rotation): (usize, f64)) {
    if let (Some(tex), Some(k)) = (&app.canvas.texture, &app.canvas.key)
        && k.doc == key_doc
    {
        // The frame being shown covers the canvas rect it was rendered for. While a panel is
        // dragged that rect is a different size, so reprojecting the frame through the *current*
        // rect stretches the art to the new size until the worker's frame arrives, then it snaps
        // back. Rebuild the rect it was rendered for from the key's own pixel size instead.
        let old_rect = {
            let ppp = if k.ppp > 0.0 { k.ppp } else { 1.0 };
            egui::Rect::from_center_size(rect.center(), vec2(k.w as f32 / ppp, k.h as f32 / ppp))
        };
        match k.pixel {
            // Document pixels: placed over the document rect they cover, turning with the view.
            Some([x0, y0, x1, y1]) => {
                textured_quad(painter, tex.id(), &view.quad(Rect::new(x0 as f64, y0 as f64, x1 as f64, y1 as f64)), (1.0, 1.0));
            }
            None if (k.rot - rotation).abs() < 1e-9 => {
                // Reproject the last frame if it was rendered for a different view.
                let old = CanvasView::new(old_rect, Point::new(k.cx, k.cy), k.zoom).rotation(rotation);
                let a = view.to_screen(old.to_doc(old_rect.min));
                let b = view.to_screen(old.to_doc(old_rect.max));
                // A frame shown for the view, size and pixel density it was rendered for lands on
                // whole device pixels so its strokes stay sharp. A cached frame shown while the
                // canvas is panned, zoomed, resized or moved to another display keeps its exact
                // document mapping until the replacement arrives.
                let device_ppp = painter.pixels_per_point();
                let current = (k.ppp - device_ppp).abs() < 1e-4
                    && (k.cx, k.cy, k.zoom) == (view.center.x, view.center.y, view.zoom)
                    && (old_rect.size() - rect.size()).abs().max_elem() < 1.0;
                let placed = if current { snapped_rect(a, b - a, device_ppp) } else { egui::Rect::from_min_max(a, b) };
                painter.image(tex.id(), placed, egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            // The view turned after the last frame was rendered, and the worker renders the frame at
            // the new angle. Until it arrives, the last frame is drawn turned into this view: each
            // corner goes where this view puts the document point that the corner showed.
            None => {
                let old = CanvasView::new(old_rect, Point::new(k.cx, k.cy), k.zoom).rotation(k.rot);
                let q = [old_rect.left_top(), old_rect.right_top(), old_rect.right_bottom(), old_rect.left_bottom()]
                    .map(|c| view.to_screen(old.to_doc(c)));
                textured_quad(painter, tex.id(), &q, (1.0, 1.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::NodeKind;
    use vectorcraft_engine::Session;

    use super::*;

    #[test]
    fn infinite_canvas_tiles_follow_integer_pans_and_discard_an_earlier_revision() {
        let mut fixture = OverWorkerFrame::new(12.0);
        fixture.app.run("document.setup", json!({"canvas":"infinite"})).unwrap();
        fixture.look_at(1.0, Point::new(200.0, 150.0));
        fixture.frame(12.0);
        let mut job = fixture.jobs.try_recv().expect("infinite canvas queues a frame");
        job.may_copy = true;
        let mut renderer = vectorcraft_render::Renderer::new();
        let mut kept: Option<KeptFrame> = None;
        // A cold view is rendered whole, so it is not rendered again once still.
        let first = render_job(&mut renderer, &mut kept, &job);
        assert!(!first.reused);
        // Only the tiles hold pixels to copy from now on.
        let frame = kept.as_mut().unwrap();
        frame.pixels = None;
        assert!(frame.tiles.as_ref().is_some_and(|t| !t.tiles.is_empty()), "the whole frame fills the tiles");

        job.view = Affine::translate((-256.0, 0.0)) * job.view;
        job.key.cx += 256.0;
        let panned = render_job(&mut renderer, &mut kept, &job);
        assert!(panned.reused);
        let fresh = |renderer: &mut vectorcraft_render::Renderer, job: &crate::render_worker::Job| {
            let mut pixels = renderer.render_words(&job.doc, job.w, job.h, job.view, &job.opts).pixels;
            crate::display_profile::convert_over(job.display.as_deref(), bytemuck::cast_slice_mut(&mut pixels), job.w, job.view, job.key.over());
            pixels
        };
        let pixels = fresh(&mut renderer, &job);
        assert_eq!(panned.img.pixels, pixels);

        // An edit to art that stays in view: no tile of the earlier revision is shown.
        let center = (job.key.cx, job.key.cy);
        fixture.app.run("shape.rectangle", json!({"x": center.0 - 150.0, "y": center.1 - 100.0, "width": 300, "height": 200})).unwrap();
        job.doc = fixture.app.session.active().unwrap().doc.clone();
        job.key.revision += 1;
        let edited = render_job(&mut renderer, &mut kept, &job);
        assert!(!edited.reused && kept.as_ref().unwrap().key.revision == job.key.revision);
        let edited_pixels = fresh(&mut renderer, &job);
        assert_ne!(edited_pixels, pixels, "the edit shows in view");
        assert_eq!(edited.img.pixels, edited_pixels);
    }

    /// A one-tile pan of a view that fills the tile cache renders only the tiles it exposes: the
    /// tiles the view still shows stay in the cache while the new ones are added.
    #[test]
    fn a_pan_of_a_full_tile_cache_keeps_the_tiles_still_in_view() {
        let mut fixture = OverWorkerFrame::new(12.0);
        fixture.app.run("document.setup", json!({"canvas":"infinite"})).unwrap();
        fixture.look_at(1.0, Point::new(200.0, 150.0));
        fixture.frame(12.0);
        let mut job = fixture.jobs.try_recv().expect("infinite canvas queues a frame");
        // An aligned 2048 by 2048 view: 64 tiles, the cache's limit.
        let side = TILE_SIDE as u32 * 8;
        (job.w, job.h) = (side, side);
        let mut coeffs = job.view.as_coeffs();
        (coeffs[4], coeffs[5]) = (0.0, 0.0);
        job.view = Affine::new(coeffs);
        let mut renderer = vectorcraft_render::Renderer::new();
        let mut tiles = CanvasTiles::default();
        // Pixels no render draws mark what comes from the cache.
        let mark = 0x0102_0304;
        let tile = (TILE_SIDE * TILE_SIDE) as usize;
        tiles.fill(&job, &vec![mark; side as usize * side as usize]);
        assert_eq!(tiles.tiles.len(), TILE_LIMIT);

        // The art moves right: the column exposed on the left comes first in each row.
        job.view = Affine::translate((TILE_SIDE as f64, 0.0)) * job.view;
        let panned = tiles.draw(&mut renderer, &job).expect("plain artwork can be tiled");
        let cached = panned.pixels.iter().filter(|p| **p == mark).count();
        assert_eq!(cached, (TILE_LIMIT - 8) * tile, "only the exposed column is rendered");
        assert_eq!(tiles.tiles.len(), TILE_LIMIT);
    }

    /// Two stacks of two images on an infinite canvas, the upper one `dx` to the right of the
    /// lower one, in a color of `tone`.
    fn stacks_apart(canvas: vectorcraft_doc::CanvasKind, dx: f64, tone: f32) -> std::sync::Arc<vectorcraft_doc::Document> {
        let mut doc = crate::testing::two_stacks();
        doc.canvas = canvas;
        let mut images = Vec::new();
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(n.id);
            }
        });
        assert_eq!(images.len(), 4);
        for (i, id) in images.into_iter().enumerate() {
            let node = doc.node_mut(id).unwrap();
            let color = vectorcraft_color::Color::rgb(0.3, tone, if i % 2 == 0 { 0.2 } else { 0.8 });
            node.extras_mut().colorize = Some(Box::new(vectorcraft_color::Paint::solid(color)));
            if let NodeKind::Image(image) = &mut node.kind
                && i >= 2
            {
                image.xf = Affine::translate((dx, 0.0)) * image.xf;
            }
        }
        std::sync::Arc::new(doc)
    }

    /// A tile cache that holds tile `at` with no art in it.
    fn kept_tile(at: (i64, i64)) -> CanvasTiles {
        CanvasTiles { tiles: [(at, vec![0; (TILE_SIDE * TILE_SIDE) as usize])].into(), ..CanvasTiles::default() }
    }

    /// A stack in the part of an edge tile that is out of view uses none of the frame's budget, so
    /// a stack in view that fits the budget alone is made. The tile is kept whole once its stack is
    /// made; until then a pan copies its part in view while that part covers what the pan shows.
    #[test]
    fn a_stack_outside_the_view_uses_none_of_the_tiles_budget() {
        let mut fixture = OverWorkerFrame::new(12.0);
        fixture.app.run("document.setup", json!({"canvas":"infinite"})).unwrap();
        fixture.look_at(1.0, Point::new(200.0, 150.0));
        fixture.frame(12.0);
        let mut job = fixture.jobs.try_recv().expect("infinite canvas queues a frame");
        // The lower stack covers 0 to 100 of the first tile, which the view shows from 192. The
        // upper stack covers 300 to 400, in the second tile, whole in view. The third is kept.
        let edge = 192;
        (job.w, job.h) = (TILE_SIDE as u32 * 3 - edge, TILE_SIDE as u32);
        job.view = Affine::translate((-f64::from(edge), 0.0));
        job.doc = stacks_apart(job.doc.canvas, 300.0, 0.41);
        let (lower, upper) = (400 * 400 * 2, 200 * 200 * 2);
        let mut tiles = kept_tile((2, 0));
        let kept = |tiles: &CanvasTiles, at| tiles.tiles.iter().any(|(key, _)| *key == at);
        let mut renderer = vectorcraft_render::Renderer::new();
        renderer.set_stack_budget(lower);
        let drawn = tiles.draw(&mut renderer, &job).expect("the stack in view fits the budget");
        assert_eq!(renderer.stack_work(), upper, "only the stack in view is made");
        assert!(!kept(&tiles, (0, 0)), "the part of the edge tile in view is not kept as a tile");
        assert!(kept(&tiles, (1, 0)));

        // Drawn whole without a limit, the frame shows the same pixels: the stack in view is
        // composited.
        let whole = vectorcraft_render::Renderer::new().render_words(&job.doc, job.w, job.h, job.view, &job.opts);
        let (drawn, whole): (&[u8], &[u8]) = (bytemuck::cast_slice(&drawn.pixels), bytemuck::cast_slice(&whole.pixels));
        assert!(drawn.iter().any(|v| *v != 0), "the stack shows");
        assert!(drawn.iter().zip(whole).all(|(a, b)| a.abs_diff(*b) <= 1), "the stack in view is composited");

        // A pan that shows less of the edge tile copies its part from the last frame, marked here
        // with pixels no render draws.
        renderer.set_stack_spent(0);
        tiles.draw(&mut renderer, &job).expect("no stack in view is left to make");
        let mark = 0x0102_0304;
        assert_eq!((tiles.tiles.len(), tiles.in_part.len()), (2, 1));
        tiles.in_part[0].pixels.fill(mark);
        let shift = 8;
        job.view = Affine::translate((-f64::from(edge + shift), 0.0));
        renderer.set_stack_spent(0);
        let panned = tiles.draw(&mut renderer, &job).expect("no stack in view is left to make");
        let marked = panned.pixels.iter().filter(|p| **p == mark).count();
        assert_eq!(marked, ((TILE_SIDE as u32 - edge - shift) * job.h) as usize, "the edge tile is not rendered again");
        job.view = Affine::translate((-f64::from(edge), 0.0));

        // The first tile comes whole into view: its stack is made and the tile is kept.
        job.doc = stacks_apart(job.doc.canvas, 300.0, 0.43);
        let mut tiles = kept_tile((2, 0));
        renderer.set_stack_spent(0);
        tiles.draw(&mut renderer, &job).expect("the stack in view fits the budget");
        job.view = Affine::IDENTITY;
        renderer.set_stack_spent(0);
        tiles.draw(&mut renderer, &job).expect("the lower stack fits the next frame's budget");
        assert_eq!(renderer.stack_work(), lower, "the lower stack is made once it is in view");
        assert!(kept(&tiles, (0, 0)));

        // With its stack made, the tile is kept whole from the edge of the view too.
        job.view = Affine::translate((-f64::from(edge), 0.0));
        let mut tiles = kept_tile((2, 0));
        renderer.set_stack_spent(0);
        tiles.draw(&mut renderer, &job).expect("no stack is made");
        assert!(kept(&tiles, (0, 0)), "the next steps of a pan copy the tile");
    }

    /// A stack that shows in part at the edge of the view is made in the frame's budget, and the
    /// edge tile it lies in is kept from the next frame on.
    #[test]
    fn an_edge_tile_is_kept_once_its_stack_is_made() {
        let mut fixture = OverWorkerFrame::new(12.0);
        fixture.app.run("document.setup", json!({"canvas":"infinite"})).unwrap();
        fixture.look_at(1.0, Point::new(200.0, 150.0));
        fixture.frame(12.0);
        let mut job = fixture.jobs.try_recv().expect("infinite canvas queues a frame");
        (job.w, job.h) = (TILE_SIDE as u32, TILE_SIDE as u32);
        job.view = Affine::translate((-50.0, 0.0));
        job.doc = stacks_apart(job.doc.canvas, 0.0, 0.45);
        let both = 400 * 400 * 2 + 200 * 200 * 2;
        let mut tiles = kept_tile((1, 0));
        let mut renderer = vectorcraft_render::Renderer::new();
        renderer.set_stack_budget(both);
        tiles.draw(&mut renderer, &job).expect("both stacks fit the budget");
        assert_eq!(renderer.stack_work(), both);
        assert_eq!(tiles.tiles.len(), 1, "the part in view is not kept");
        renderer.set_stack_spent(0);
        tiles.draw(&mut renderer, &job).expect("the stacks are made");
        assert_eq!(tiles.tiles.len(), 2, "the whole edge tile is kept");
    }

    /// The tiles of a frame share its stack budget: a tile may use what the tiles before it left,
    /// so stacks that fit the budget in a whole frame fit it in tiles too, and stacks past it do
    /// not, whether one tile or two show them. The two parts a diagonal pan exposes share it too.
    #[test]
    fn the_tiles_of_a_frame_share_its_stack_budget() {
        let mut fixture = OverWorkerFrame::new(12.0);
        fixture.app.run("document.setup", json!({"canvas":"infinite"})).unwrap();
        fixture.look_at(1.0, Point::new(200.0, 150.0));
        fixture.frame(12.0);
        let mut job = fixture.jobs.try_recv().expect("infinite canvas queues a frame");
        (job.w, job.h) = (TILE_SIDE as u32 * 8, TILE_SIDE as u32 * 8);
        job.view = Affine::IDENTITY;
        // The page of two stacks lies in the first of the 64 tiles; the upper stack `dx` to its
        // right. Every document has its own `tone`, so no stack's pixels are kept from another's.
        let canvas = job.doc.canvas;
        let stacks = |dx: f64, tone: f32| stacks_apart(canvas, dx, tone);
        // The last tile, which shows no art, is kept: the others are rendered.
        let tiles = || kept_tile((7, 7));
        // Two images 400 pixels square, and two 200 pixels square.
        let lower = 400 * 400 * 2;
        let both = lower + 200 * 200 * 2;
        for (dx, tone) in [(0.0, 0.31), (TILE_SIDE as f64 + 50.0, 0.33)] {
            job.doc = stacks(dx, tone);
            let mut renderer = vectorcraft_render::Renderer::new();
            renderer.set_stack_budget(both);
            let drawn = tiles().draw(&mut renderer, &job);
            assert!(drawn.is_some(), "both stacks fit the frame's budget, the upper one {dx} to the right");
            assert_eq!(renderer.stack_work(), both);

            job.doc = stacks(dx, tone + 0.01);
            let mut renderer = vectorcraft_render::Renderer::new();
            renderer.set_stack_budget(both - 1);
            let drawn = tiles().draw(&mut renderer, &job);
            assert!(drawn.is_none(), "both stacks pass the frame's budget, the upper one {dx} to the right");
            // Drawn whole after the tiles, the frame has what they left: the upper stack waits.
            renderer.render_words(&job.doc, job.w, job.h, job.view, &job.opts);
            assert!(renderer.stats.stacks_deferred > 0, "the upper stack waits for a later frame");
            assert_eq!(renderer.stack_work(), lower, "the upper stack is not made");
        }
        // The next frame has its whole budget again.
        TEST_STACK_BUDGET.with(|b| b.set(both - 1));
        (job.key.w, job.key.h, job.may_copy) = (job.w, job.h, true);
        job.doc = stacks(0.0, 0.35);
        let mut renderer = vectorcraft_render::Renderer::new();
        let (key, opts, view) = (job.key.clone(), job.opts.clone(), job.view);
        let mut kept = Some(KeptFrame { key, opts, view, doc: job.doc.clone(), pixels: None, tiles: Some(tiles()), drag: None });
        assert!(render_job(&mut renderer, &mut kept, &job).deferred, "the upper stack waits");
        assert!(!render_job(&mut renderer, &mut kept, &job).deferred, "the next frame makes it");

        // A pan right and down exposes a column and a row: the lower stack lies in both, the upper
        // one only in the row.
        for (budget, tone) in [(both, 0.37), (both - 1, 0.39)] {
            TEST_STACK_BUDGET.with(|b| b.set(budget));
            job.doc = stacks(TILE_SIDE as f64 + 50.0, tone);
            let mut renderer = vectorcraft_render::Renderer::new();
            let (key, opts, view) = (job.key.clone(), job.opts.clone(), Affine::translate((-10.0, -10.0)) * job.view);
            let pixels = Some(vec![0; job.w as usize * job.h as usize * 4]);
            let mut kept = Some(KeptFrame { key, opts, view, doc: job.doc.clone(), pixels, tiles: None, drag: None });
            let panned = render_job(&mut renderer, &mut kept, &job);
            let fits = budget == both;
            assert_eq!((panned.reused, panned.deferred), (fits, !fits), "a budget of {budget} for {both} pixels");
            assert_eq!(renderer.stack_work(), if fits { both } else { lower });
        }
        TEST_STACK_BUDGET.with(|b| b.set(vectorcraft_render::STACK_WORK_BUDGET));
    }

    #[test]
    fn a_disconnected_render_worker_draws_the_changed_view_inline() {
        with_default_colors(|| {
            let mut fixture = OverWorkerFrame::new(12.0);
            let before = fixture.picture.clone().unwrap();
            // The frame a working worker is asked for in the changed view, rendered on its own.
            fixture.look_at(2.0, Point::new(220.0, 150.0));
            fixture.frame(12.0);
            let job = fixture.jobs.try_recv().expect("the worker is asked for the changed view");
            let mut renderer = vectorcraft_render::Renderer::new();
            renderer.threads = 0;
            let fresh = color_image_owned(crate::render_worker::render(&mut renderer, &mut None, job).img);
            assert!(fresh != before, "the view shows other pixels");

            let (worker, jobs, done) = crate::render_worker::Worker::test_channel();
            fixture.app.canvas.worker = Some(worker);
            drop(jobs);
            drop(done);
            assert_eq!(fixture.frame(12.0), 0, "the whole frame is drawn");
            assert!(fixture.app.canvas.worker.is_none() && !fixture.app.canvas.from_worker);
            let key = fixture.app.canvas.key.as_ref().unwrap();
            assert_eq!((key.zoom, key.cx, key.cy), (2.0, 220.0, 150.0));
            assert!(fixture.picture.as_ref() == Some(&fresh), "the changed view's pixels show");
        });
    }

    /// A view whose render fails on the worker is asked for once more. When that fails too, the last
    /// frame stays, this thread does not draw the view, and the status bar says so once. The next
    /// view is drawn on the worker as before. Returning to the first view lets the failed view retry.
    #[test]
    fn a_view_whose_render_fails_twice_keeps_the_last_frame_until_the_view_changes() {
        with_default_colors(|| {
            for newer_message in [None, Some("A newer message")] {
                let mut fixture = OverWorkerFrame::new(12.0);
                let before = fixture.picture.clone().unwrap();
                let shown = fixture.app.canvas.key.clone();
                fixture.app.status("");
                fixture.look_at(2.0, Point::new(220.0, 150.0));
                fixture.frame(12.0);
                for said in ["", RENDER_FAILED] {
                    let job = fixture.jobs.try_recv().expect("the worker is asked for the view");
                    assert_eq!(job.key.zoom, 2.0);
                    fixture.completed.fail(job.key).unwrap();
                    fixture.frame(12.0);
                    assert_eq!(fixture.app.ui.status, said);
                }
                if let Some(message) = newer_message {
                    fixture.app.status(message);
                }
                fixture.frame(12.0);
                assert!(fixture.jobs.try_recv().is_err(), "not asked for a third time");
                assert_eq!(fixture.app.ui.status, newer_message.unwrap_or(RENDER_FAILED), "said once");
                assert!(fixture.app.canvas.key == shown && fixture.app.canvas.from_worker);
                assert!(fixture.picture.as_ref() == Some(&before), "the last frame stays");

                fixture.look_at(1.0, Point::new(200.0, 150.0));
                fixture.frame(12.0);
                assert!(fixture.jobs.try_recv().is_err(), "the first view is already drawn");
                assert_eq!(fixture.app.ui.status, newer_message.unwrap_or(""), "the first view clears only the render failure");

                fixture.look_at(2.0, Point::new(220.0, 150.0));
                fixture.frame(12.0);
                let job = fixture.jobs.try_recv().expect("the worker is asked for the failed view again");
                assert_eq!((job.key.zoom, job.key.cx, job.key.cy), (2.0, 220.0, 150.0));

                fixture.look_at(2.0, Point::new(200.0, 150.0));
                fixture.frame(12.0);
                fixture.finish(12.0);
                assert_eq!(fixture.app.canvas.key.as_ref().map(|k| (k.zoom, k.cx)), Some((2.0, 200.0)));
                assert!(fixture.picture.as_ref() != Some(&before), "the next view shows");
                assert_eq!(fixture.app.ui.status, newer_message.unwrap_or(""));
            }
        });
    }

    /// After a failed view, the frame of the next view takes the failure from the status bar also when
    /// the canvas has gone on to a third view by the time it is done.
    #[test]
    fn a_frame_of_a_view_left_behind_clears_the_render_failure() {
        with_default_colors(|| {
            for (newer_message, deferred) in [(None, false), (None, true), (Some("A newer message"), false)] {
                let mut fixture = OverWorkerFrame::new(12.0);
                fixture.app.status("");
                fixture.look_at(2.0, Point::new(220.0, 150.0));
                fixture.frame(12.0);
                for _ in 0..2 {
                    let job = fixture.jobs.try_recv().expect("the worker is asked for the view");
                    fixture.completed.fail(job.key).unwrap();
                    fixture.frame(12.0);
                }
                assert_eq!(fixture.app.ui.status, RENDER_FAILED);
                if let Some(message) = newer_message {
                    fixture.app.status(message);
                }
                fixture.look_at(2.0, Point::new(210.0, 150.0));
                fixture.frame(12.0);
                let job = fixture.jobs.try_recv().expect("the worker is asked for the next view");
                let mut renderer = vectorcraft_render::Renderer::new();
                renderer.threads = 0;
                let done = crate::render_worker::render(&mut renderer, &mut None, job);
                assert_eq!(fixture.app.ui.status, newer_message.unwrap_or(RENDER_FAILED), "nothing new shows yet");

                fixture.look_at(2.0, Point::new(200.0, 150.0));
                fixture.completed.send(crate::render_worker::Done { deferred, ..done }).unwrap();
                fixture.frame(12.0);
                assert_eq!(fixture.app.canvas.key.as_ref().map(|key| key.cx), Some(210.0), "the view left behind shows");
                assert_eq!(fixture.app.ui.status, newer_message.unwrap_or(""));
            }
        });
    }

    /// Once a render of a document has failed on the worker, the worker draws the document's views
    /// and edits, however fast they are, also after it has finished a frame again.
    #[test]
    fn a_failed_render_of_a_fast_document_is_not_tried_on_this_thread() {
        with_default_colors(|| {
            let mut fixture = OverWorkerFrame::new(1.0);
            assert_eq!(fixture.edit(1.0), 1, "this thread draws an edit of a fast document");
            let shown = fixture.app.canvas.key.clone();
            // The worker's render of a view asked for earlier failed.
            let failed = CacheKey { zoom: 3.0, ..shown.clone().unwrap() };
            fixture.completed.fail(failed).unwrap();
            fixture.look_at(2.0, Point::new(200.0, 150.0));
            fixture.frame(1.0);
            let job = fixture.jobs.try_recv().expect("the worker is asked for the view");
            assert!(fixture.app.canvas.key == shown, "nothing is drawn on this thread");
            fixture.completed.fail(job.key).unwrap();
            assert_eq!(fixture.edit(1.0), 0, "the edit goes to the worker");
            fixture.finish(1.0);
            assert_eq!(fixture.edit(1.0), 0, "the next edit goes there too");
            assert!(fixture.jobs.try_recv().is_ok());
        });
    }

    #[test]
    fn a_failed_fill_of_a_fast_document_sends_the_next_edit_to_the_main_worker() {
        with_default_colors(|| {
            let mut fixture = OverWorkerFrame::new(1.0);
            assert_eq!(fixture.edit(1.0), 1, "this thread draws an edit of a fast document");

            let (fill_worker, _fill_jobs, fill_completed) = crate::render_worker::Worker::test_channel();
            let key = CacheKey { zoom: 3.0, ..fixture.app.canvas.key.clone().unwrap() };
            fill_completed.fail(key).unwrap();
            fixture.app.canvas.fill_worker = Some(fill_worker);

            assert_eq!(fixture.edit(1.0), 0, "the edit goes to the main worker");
            fixture.finish(1.0);
        });
    }

    /// Run the normal canvas caller and apply the actual egui uploads, counting partial updates.
    fn frame(app: &mut VectorcraftApp, ctx: &egui::Context, ms: f64, picture: &mut Option<egui::ColorImage>) -> usize {
        let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))), ..Default::default() };
        let previous = TEST_RENDER_MS.replace(ms);
        let mut out = ctx.run_ui(raw, |ui| crate::canvas::show(app, ui));
        TEST_RENDER_MS.set(previous);
        let mut patches = 0;
        if let Some(updates) = app.canvas.texture.as_ref().and_then(|tex| out.textures_delta.set.get(&tex.id())) {
            for update in updates {
                let egui::ImageData::Color(image) = &update.image;
                if let Some([x, y]) = update.pos {
                    patches += 1;
                    let composed = picture.as_mut().expect("the worker's texture precedes its patches");
                    for row in 0..image.height() {
                        let start = (y + row) * composed.width() + x;
                        let source = row * image.width();
                        composed.pixels[start..start + image.width()].copy_from_slice(&image.pixels[source..source + image.width()]);
                    }
                } else {
                    *picture = Some(image.as_ref().clone());
                }
            }
        }
        out.textures_delta.clear();
        patches
    }

    /// A canvas that shows a frame its render worker drew, whose jobs the test finishes itself.
    struct OverWorkerFrame {
        app: VectorcraftApp,
        ctx: egui::Context,
        jobs: crate::render_worker::Jobs,
        completed: crate::render_worker::TestDoneSender,
        square: serde_json::Value,
        offscreen: serde_json::Value,
        picture: Option<egui::ColorImage>,
        edits: u32,
    }

    impl OverWorkerFrame {
        /// The worker reports that its first frame took `whole_ms`.
        fn new(whole_ms: f64) -> Self {
            let mut app = VectorcraftApp::new(Session::new(), Default::default());
            app.run("file.new", json!({"width": 400, "height": 300, "colorMode": "rgb"})).unwrap();
            app.ui.task_bar = false;
            app.ui.view.rulers = false;
            app.canvas.renderer.threads = 0;
            let square = app.run("shape.rectangle", json!({"x": 150, "y": 110, "width": 12, "height": 12})).unwrap()["id"].clone();
            let offscreen = app.run("shape.rectangle", json!({"x": 5000, "y": 5000, "width": 12, "height": 12})).unwrap()["id"].clone();
            app.run("select.none", json!({})).unwrap();
            let (worker, jobs, completed) = crate::render_worker::Worker::test_channel();
            app.canvas.worker_started = true;
            app.canvas.worker = Some(worker);
            let mut canvas = Self { app, ctx: crate::testing::ui_context(), jobs, completed, square, offscreen, picture: None, edits: 0 };
            // An integer view keeps byte equality independent of fractional-crop rounding.
            canvas.look_at(1.0, Point::new(200.0, 150.0));
            canvas.frame(1.0);
            canvas.finish(whole_ms);
            assert!(canvas.picture.is_some() && canvas.app.canvas.from_worker);
            assert!(canvas.jobs.try_recv().is_err());
            canvas
        }

        fn look_at(&mut self, zoom: f64, center: Point) {
            let view = self.app.view_mut().unwrap();
            (view.zoom, view.center) = (zoom, center);
            view.fitted = true;
        }

        /// Draw a canvas pass in which a render on this thread takes `ms`: the patches it uploaded.
        fn frame(&mut self, ms: f64) -> usize {
            frame(&mut self.app, &self.ctx, ms, &mut self.picture)
        }

        /// The worker draws the frame queued, in `ms`, and the canvas shows it.
        fn finish(&mut self, ms: f64) {
            self.finish_frame(ms, false);
        }

        /// [`Self::finish`], with `deferred` saying that the frame leaves stacks for a later one.
        fn finish_frame(&mut self, ms: f64, deferred: bool) {
            let job = self.jobs.try_recv().expect("the whole frame was queued");
            let mut renderer = vectorcraft_render::Renderer::new();
            renderer.threads = 0;
            let done = crate::render_worker::render(&mut renderer, &mut None, job);
            assert!(!done.reused && !done.deferred);
            self.completed.send(crate::render_worker::Done { ms, deferred, ..done }).unwrap();
            assert_eq!(self.frame(1.0), 0, "a worker frame replaces the whole texture");
            assert!(self.shows_latest() && self.app.canvas.from_worker);
        }

        /// Give the square a new fill and draw a pass in which its patch takes `ms`: the patches
        /// this thread drew. An edit without one is on its way from the worker.
        fn edit(&mut self, ms: f64) -> usize {
            self.edits += 1;
            let color = format!("#{:02x}40c0", self.edits * 16 % 256);
            self.app.run("paint.setFill", json!({"ids": [self.square], "color": color})).unwrap();
            let patches = self.frame(ms);
            assert_eq!(self.shows_latest(), patches == 1, "an edit shows in its own frame only when this thread patches it");
            patches
        }

        /// [`Self::edit`], then the worker's frame when the edit went there, which took `whole_ms`.
        fn edit_and_finish(&mut self, ms: f64, whole_ms: f64) -> usize {
            let patches = self.edit(ms);
            if patches == 0 {
                self.finish(whole_ms);
            }
            patches
        }

        fn fill_offscreen(&mut self) {
            self.app.run("paint.setFill", json!({"ids": [self.offscreen], "color": "#00ff00"})).unwrap();
        }

        fn shows_latest(&self) -> bool {
            self.app.canvas.key.as_ref().unwrap().revision == self.app.session.active().unwrap().revision
        }
    }

    fn with_default_colors(test: fn()) {
        let _proof = crate::testing::DefaultProofView::new();
        vectorcraft_color::cms::with_active(vectorcraft_color::cms::active(), test);
    }

    #[test]
    fn edits_stay_on_the_worker_after_a_patch_over_budget() {
        with_default_colors(|| {
            let mut canvas = OverWorkerFrame::new(40.0);
            assert_eq!(canvas.edit(20.0), 1, "the first visible edit is measured on this thread");
            let patches: usize = (1..10).map(|_| canvas.edit_and_finish(20.0, 40.0)).sum();
            assert_eq!(patches, 0, "the nine edits after the measured one are drawn by the worker");

            // This thread doesn't measure where an edit changed the art either, which can be slow.
            canvas.fill_offscreen();
            assert_eq!(canvas.frame(20.0), 0);
            canvas.finish(40.0);
        });
    }

    #[test]
    fn patches_within_the_budget_stay_on_this_thread() {
        with_default_colors(|| {
            let mut canvas = OverWorkerFrame::new(40.0);
            let mut patches = canvas.edit(8.0);
            // The whole frame's time would reject the patch. The measured time replaces that estimate.
            canvas.app.canvas.last_ms = 40_000.0;
            patches += (1..10).map(|_| canvas.edit(8.0)).sum::<usize>();
            assert_eq!(patches, 10, "every edit shows in the frame it is made in");
            canvas.fill_offscreen();
            assert_eq!(canvas.frame(8.0), 0, "the offscreen edit uploads no pixels");
            assert!(canvas.shows_latest());
            assert!(canvas.jobs.try_recv().is_err(), "no edit waits for the worker");

            // Ask for a whole frame of the same revision and view, and compare the actual uploads.
            let settled = canvas.picture.take().unwrap();
            canvas.app.canvas.key = None;
            canvas.frame(1.0);
            canvas.finish(40.0);
            let whole = canvas.picture.unwrap();
            assert_eq!(settled.size, whole.size);
            assert!(settled.pixels == whole.pixels, "the settled texture must match a whole redraw");
        });
    }

    #[test]
    fn a_zoom_or_a_pan_measures_one_patch_again() {
        with_default_colors(|| {
            let mut canvas = OverWorkerFrame::new(40.0);
            assert_eq!([canvas.edit_and_finish(20.0, 40.0), canvas.edit_and_finish(20.0, 40.0)], [1, 0]);
            for (what, zoom, center) in [("zoom", 2.0, Point::new(200.0, 150.0)), ("pan", 2.0, Point::new(180.0, 140.0))] {
                canvas.look_at(zoom, center);
                assert_eq!(canvas.frame(20.0), 0, "the {what} goes to the worker");
                canvas.finish(40.0);
                let patches = [(); 3].map(|()| canvas.edit_and_finish(20.0, 40.0));
                assert_eq!(patches, [1, 0, 0], "one patch is measured after the {what}");
            }
            canvas.look_at(1.0, Point::new(200.0, 150.0));
            canvas.frame(1.0);
            canvas.finish(40.0);
            let patches = [(); 3].map(|()| canvas.edit_and_finish(1.0, 40.0));
            assert_eq!(patches, [1, 1, 1], "a patch that became cheap stays on this thread");
        });
    }

    #[test]
    fn a_document_that_became_light_measures_one_patch_again() {
        with_default_colors(|| {
            let mut canvas = OverWorkerFrame::new(40.0);
            assert_eq!(canvas.edit(20.0), 1);
            assert_eq!(canvas.edit_and_finish(20.0, 4.0), 0, "the worker draws the edit, now quickly");
            assert_eq!(canvas.edit(20.0), 1, "a patch is measured for the light document");
            // Whole frames on either side of the budget don't measure a patch again each time.
            let patches = [4.0, 40.0, 4.0, 40.0].map(|whole_ms| canvas.edit_and_finish(20.0, whole_ms));
            assert_eq!(patches, [0; 4]);
        });
    }

    #[test]
    fn a_fast_frame_with_stacks_left_for_later_measures_no_patch() {
        with_default_colors(|| {
            let mut canvas = OverWorkerFrame::new(40.0);
            assert_eq!([canvas.edit(20.0), canvas.edit(20.0)], [1, 0]);
            canvas.finish_frame(4.0, true);
            // As after the stacks were drawn: edits can be patched again.
            canvas.app.canvas.reused = None;
            assert_eq!(canvas.edit(20.0), 0, "the fast frame was not a whole one");
        });
    }

    #[test]
    fn a_light_frame_the_worker_is_drawing_is_not_drawn_here_too() {
        with_default_colors(|| {
            let mut canvas = OverWorkerFrame::new(4.0);
            assert_eq!([canvas.edit(20.0), canvas.edit(20.0)], [1, 0]);
            assert_eq!(canvas.frame(20.0), 0);
            assert!(!canvas.shows_latest(), "the next pass waits for the frame that is on its way");
            canvas.finish(4.0);

            // An edit too large to patch, whose whole frame would take longer here than the patch.
            canvas.app.run("shape.rectangle", json!({"x": -200, "y": -200, "width": 900, "height": 800})).unwrap();
            assert_eq!(canvas.frame(20.0), 0);
            assert!(!canvas.shows_latest(), "the worker draws an edit of the whole view");
            canvas.finish(4.0);
        });
    }
}
