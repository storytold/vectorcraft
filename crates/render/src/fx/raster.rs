use super::entries::{Drawn, Inputs, Made, raster_bytes};
use super::work::RasterCharge;
use super::{
    Affine, Document, EdgeMode, Filter, FilterPrimitive, Frame, PixelFx, RasterFx, Rect, RenderContext, Renderer, SmartBlurMode, Vec2, effects,
    peniko,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) fn shadow_filter(dx: f64, dy: f64, blur: f64, color: peniko::Color) -> Filter {
    Filter::from_primitive(FilterPrimitive::DropShadowOnly {
        dx: dx as f32,
        dy: dy as f32,
        std_deviation: (blur / 2.0).max(0.0) as f32,
        color,
        edge_mode: EdgeMode::None,
    })
}

/// The layer filter of a drop shadow with Darkness: source paints are adjusted before blur.
pub(super) fn shade_filter(blur: f64) -> Filter {
    Filter::from_primitive(FilterPrimitive::GaussianBlur { std_deviation: (blur / 2.0).max(0.0) as f32, edge_mode: EdgeMode::None })
}

/// What a shadow or glow raster is made from ([`Made::pixels`]): the silhouette's alpha, or its
/// premultiplied RGBA when the shadow takes the object's own colors (Darkness).
pub(super) fn silhouette(pm: &vello_cpu::Pixmap, colored: bool) -> Vec<u8> {
    if colored { pm.data().iter().flat_map(|p| [p.r, p.g, p.b, p.a]).collect() } else { pm.data().iter().map(|p| p.a).collect() }
}

pub(super) fn effect_rgb(f: &Frame, color: vectorcraft_doc::color::Color) -> [f32; 3] {
    f.ink.rgb(&crate::proof::effect_color(f.doc, f.opts, color))
}

pub(super) fn effect_paint(f: &Frame, color: vectorcraft_doc::color::Color) -> peniko::Color {
    let [r, g, b] = effect_rgb(f, color);
    peniko::Color::new([r, g, b, 1.0])
}

/// Most pixels the raster of [`Renderer::pixel_content`] holds (a 4K screen's): larger content is
/// cropped to the view when its effects only look nearby, else rendered at a lower resolution.
pub(crate) const PIXEL_BUDGET: f64 = 8.4e6;

/// Most Rasterize effects of one stack that [`Renderer::raster_fx`] draws (the last ones): each
/// draws the content again inside the one after it.
pub(super) const MAX_RASTERIZE: usize = 16;

/// The columns and rows of the image Rasterize `r` makes over `rect` (whole pixels of the image,
/// `line` points wide at the document's raster effects resolution). `None` when the image would
/// hold more than [`PIXEL_BUDGET`] pixels or be wider or taller than [`crate::MAX_RASTER_SIDE`].
pub(super) fn image_size(r: &effects::Rasterize, rect: Rect, line: f64) -> Option<(u16, u16)> {
    let cell = r.cell(line);
    let (cols, rows) = ((rect.width() / cell).round(), (rect.height() / cell).round());
    let side = f64::from(crate::MAX_RASTER_SIDE);
    (cols >= 1.0 && rows >= 1.0 && cols <= side && rows <= side && cols * rows <= rasterize_budget()).then_some((cols as u16, rows as u16))
}

#[cfg(test)]
thread_local! {
    pub(crate) static RASTERIZE_BUDGET: std::cell::Cell<f64> = const { std::cell::Cell::new(PIXEL_BUDGET) };
    pub(super) static FILTER_PIXEL_BUDGET: std::cell::Cell<f64> = const { std::cell::Cell::new(PIXEL_BUDGET) };
}

pub(super) fn rasterize_budget() -> f64 {
    #[cfg(test)]
    {
        RASTERIZE_BUDGET.get()
    }
    #[cfg(not(test))]
    {
        PIXEL_BUDGET
    }
}

thread_local! {
    static BAND_WORK_FALLBACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static RASTERIZE_BAND_FALLBACKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The images that hold a Rasterize band fallback while [`with_band_fallback_images`] runs.
    static BAND_FALLBACK_IMAGES: std::cell::RefCell<Option<BandFallbackImages>> = const { std::cell::RefCell::new(None) };
}

/// Images that hold a Rasterize band fallback, by the address of their encoded bytes, how many
/// fallbacks were given to them, and the ones drawn since. A weak pointer keeps an address from
/// being reused for other bytes while the scope runs.
#[derive(Default)]
struct BandFallbackImages {
    images: std::collections::HashMap<*const Vec<u8>, std::sync::Weak<Vec<u8>>>,
    given: u64,
    drawn: std::collections::HashSet<*const Vec<u8>>,
}

/// Runs `f` while the images made in it record whether they hold a Rasterize band fallback
/// ([`give_band_fallbacks`]). Drawing a recorded image counts as a fallback again
/// ([`rasterize_band_fallbacks`]), so an image made from it holds one too, and the recolored copy
/// that a color adjustment makes of a recorded image holds its fallbacks.
pub fn with_band_fallback_images<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<BandFallbackImages>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BAND_FALLBACK_IMAGES.replace(self.0.take());
        }
    }
    let _restore = Restore(BAND_FALLBACK_IMAGES.replace(Some(BandFallbackImages::default())));
    crate::effects::with_recolored_images(carry_band_fallback, f)
}

/// Records that `to`, the encoded bytes of a recolored copy of the image whose bytes are `from`,
/// holds the Rasterize band fallbacks of `from`, whose pixels count as drawn into it.
fn carry_band_fallback(from: &std::sync::Arc<Vec<u8>>, to: &std::sync::Arc<Vec<u8>>) {
    BAND_FALLBACK_IMAGES.with_borrow_mut(|scope| {
        if let Some(s) = scope
            && s.images.contains_key(&std::sync::Arc::as_ptr(from))
        {
            s.drawn.insert(std::sync::Arc::as_ptr(from));
            s.images.entry(std::sync::Arc::as_ptr(to)).or_insert_with(|| std::sync::Arc::downgrade(to));
        }
    });
}

/// Whether [`with_band_fallback_images`] is running on this thread.
pub fn tracks_band_fallback_images() -> bool {
    BAND_FALLBACK_IMAGES.with_borrow(Option::is_some)
}

/// How many Rasterize band fallbacks [`give_band_fallbacks`] gave to images since
/// [`with_band_fallback_images`] began; 0 outside it.
pub fn band_fallbacks_given() -> u64 {
    BAND_FALLBACK_IMAGES.with_borrow(|scope| scope.as_ref().map_or(0, |s| s.given))
}

/// Records that the images whose encoded bytes are `images` hold `count` more Rasterize band
/// fallbacks. Does nothing outside [`with_band_fallback_images`] or when `count` is 0.
pub fn give_band_fallbacks<'a>(count: u64, images: impl IntoIterator<Item = &'a std::sync::Arc<Vec<u8>>>) {
    BAND_FALLBACK_IMAGES.with_borrow_mut(|scope| {
        if let Some(scope) = scope
            && count > 0
        {
            scope.given = scope.given.wrapping_add(count);
            for bytes in images {
                scope.images.entry(std::sync::Arc::as_ptr(bytes)).or_insert_with(|| std::sync::Arc::downgrade(bytes));
            }
        }
    });
}

/// Whether the image whose encoded bytes are `bytes` holds a Rasterize band fallback
/// ([`give_band_fallbacks`]).
pub fn holds_band_fallback(bytes: &std::sync::Arc<Vec<u8>>) -> bool {
    BAND_FALLBACK_IMAGES.with_borrow(|scope| scope.as_ref().is_some_and(|s| s.images.contains_key(&std::sync::Arc::as_ptr(bytes))))
}

/// Forgets the images whose encoded bytes are `images`, which the export leaves out: they hold no
/// Rasterize band fallback it writes ([`holds_band_fallback`]) and are not lost
/// ([`band_fallback_image_lost`]).
pub fn leave_out_band_fallback_images<'a>(images: impl IntoIterator<Item = &'a std::sync::Arc<Vec<u8>>>) {
    BAND_FALLBACK_IMAGES.with_borrow_mut(|scope| {
        if let Some(scope) = scope {
            for bytes in images {
                scope.images.remove(&std::sync::Arc::as_ptr(bytes));
            }
        }
    });
}

/// Whether an image given a Rasterize band fallback ([`give_band_fallbacks`]) has neither been
/// drawn nor has its bytes among `present`: its pixels went into an image the scope did not
/// record. `false` outside [`with_band_fallback_images`].
pub fn band_fallback_image_lost(present: &std::collections::HashSet<*const Vec<u8>>) -> bool {
    BAND_FALLBACK_IMAGES.with_borrow(|scope| scope.as_ref().is_some_and(|s| s.images.keys().any(|k| !s.drawn.contains(k) && !present.contains(k))))
}

/// Counts a Rasterize band fallback when the image drawn holds one ([`holds_band_fallback`]).
pub(crate) fn note_band_fallback_image<'a>(bytes: impl FnOnce() -> Option<&'a std::sync::Arc<Vec<u8>>>) {
    if !tracks_band_fallback_images() {
        return;
    }
    let Some(bytes) = bytes() else { return };
    let held = BAND_FALLBACK_IMAGES.with_borrow_mut(|scope| {
        scope.as_mut().is_some_and(|s| {
            let key = std::sync::Arc::as_ptr(bytes);
            s.images.contains_key(&key) && {
                s.drawn.insert(key);
                true
            }
        })
    });
    if held {
        add_rasterize_band_fallbacks(1);
    }
}

/// Counts frame-dependent Rasterize fallbacks that prevent caching the resulting raster.
pub(crate) fn band_work_fallbacks() -> u64 {
    BAND_WORK_FALLBACKS.get()
}

pub(crate) fn restore_band_work_fallbacks(before: u64) {
    BAND_WORK_FALLBACKS.set(before);
}

pub(crate) fn note_band_work_fallback(fell_back: bool) {
    BAND_WORK_FALLBACKS.set(BAND_WORK_FALLBACKS.get().wrapping_add(u64::from(fell_back)));
}

/// Rasterize images drawn at frame resolution on this thread after eligible bands are skipped
/// or discarded. The count includes replays and pattern tiles drawn with their own renderer.
pub fn rasterize_band_fallbacks() -> u64 {
    RASTERIZE_BAND_FALLBACKS.get()
}

/// Lets `draw` read its fallback count without contributing to the enclosing draw's count.
pub fn without_rasterize_band_fallbacks<R>(draw: impl FnOnce() -> R) -> R {
    struct Restore(u64);
    impl Drop for Restore {
        fn drop(&mut self) {
            restore_rasterize_band_fallbacks(self.0);
        }
    }
    let _restore = Restore(rasterize_band_fallbacks());
    draw()
}

pub(crate) fn add_rasterize_band_fallbacks(count: u64) {
    RASTERIZE_BAND_FALLBACKS.set(rasterize_band_fallbacks().wrapping_add(count));
}

pub(crate) fn restore_rasterize_band_fallbacks(before: u64) {
    RASTERIZE_BAND_FALLBACKS.set(before);
}

/// Most pixels of a Rasterize image that frames drawing for output ([`draws_in_bands`]) draw on
/// the image's own grid, a band at a time ([`image_bands`]), when it holds more than
/// [`PIXEL_BUDGET`]: Object › Rasterize's limit. The bands together draw at most twice as many.
pub(super) const BANDED_PIXELS: f64 = 64.0e6;

/// Allowance of source pixels planned for Rasterize bands in a frame or ink pass, pattern tiles
/// included. The passes of a transparent Bitmap start with the same pixels left and are all charged,
/// so the last such Bitmap can go past it.
const FRAME_BANDED_PIXELS: u64 = 256_000_000;

#[cfg(test)]
thread_local! {
    pub(crate) static FRAME_BANDED_PIXEL_BUDGET: std::cell::Cell<u64> = const { std::cell::Cell::new(FRAME_BANDED_PIXELS) };
}

pub(super) fn frame_banded_pixel_budget() -> u64 {
    #[cfg(test)]
    {
        FRAME_BANDED_PIXEL_BUDGET.get()
    }
    #[cfg(not(test))]
    {
        FRAME_BANDED_PIXELS
    }
}

/// The two passes in which a transparent Bitmap draws its content.
#[derive(Clone, Copy)]
pub(super) enum BitmapPasses {
    /// The CMY and K planes ([`Renderer::paint_in_inks`]).
    Inks = 1,
    /// The live and coverage draws ([`Renderer::bitmap_passes`]).
    Coverage = 2,
}

/// The charge of one shared draw.
#[derive(Clone, Copy, Default)]
pub(crate) struct SharedCharge {
    pixels: u64,
    /// The kinds of [`BitmapPasses`] that charged this draw together with the other pass's own
    /// draws, as a bit set. A later Bitmap with the same kind of passes reuses it free in both.
    paired: u8,
}

/// The charges of shared draws (pattern tiles and Rasterize images), keyed by unique draw number.
pub(crate) type SharedCharges = BTreeMap<u64, SharedCharge>;

/// Add `charges` to `to`, counting each shared draw once.
fn add_shared(to: &mut SharedCharges, charges: &SharedCharges) {
    for (draw, charge) in charges {
        to.entry(*draw).or_insert(*charge).paired |= charge.paired;
    }
}

/// Source pixels planned for Rasterize bands by a frame, ink pass, raster or pattern tile.
/// Each shared draw has a unique charge that cache reuses carry.
#[derive(Clone, Default)]
pub(crate) struct BandPixels {
    /// Pixels planned outside the shared draw charges in `shared`.
    own: u64,
    /// The shared draws, each free to reuse in this pass. A draw that plans no pixels of its own has
    /// an entry of its own only when it depends on the pixels that were left.
    shared: SharedCharges,
    /// How many transparent Bitmap passes hold what is being drawn.
    bitmap_depth: u8,
}

impl BandPixels {
    /// Pixels a frame or ink pass with these charges has left for more bands.
    pub(super) fn left(&self) -> u64 {
        let charged = self.shared.values().fold(self.own, |sum, draw| sum.saturating_add(draw.pixels));
        frame_banded_pixel_budget().saturating_sub(charged)
    }

    /// Whether a pass with these charges has room for `charge`.
    pub(crate) fn admits(&self, charge: &Self) -> bool {
        let pixels = charge
            .shared
            .iter()
            .filter(|(draw, _)| !self.shared.contains_key(*draw))
            .fold(charge.own, |sum, (_, draw)| sum.saturating_add(draw.pixels));
        pixels == 0 || pixels <= self.left()
    }

    /// Whether this pass can reuse every shared draw in `charge` free.
    pub(crate) fn holds(&self, charge: &Self) -> bool {
        charge.shared.keys().all(|draw| self.shared.contains_key(draw))
    }

    /// How many transparent Bitmap passes hold what is being drawn. Pattern tiles that depend on the
    /// pixels left are kept apart for each depth.
    pub(crate) fn bitmap_depth(&self) -> u8 {
        self.bitmap_depth
    }

    /// Charge `pixels` planned outside shared draws.
    pub(super) fn reserve(&mut self, pixels: u64) {
        self.own = self.own.saturating_add(pixels);
    }

    /// Add `charge`, counting each shared draw once.
    fn add(&mut self, charge: &Self) {
        self.reserve(charge.own);
        add_shared(&mut self.shared, &charge.shared);
    }

    /// Move the charge of shared draw `from` to number `to`.
    pub(super) fn renumber(&mut self, from: u64, to: u64) {
        if let Some(charge) = self.shared.remove(&from) {
            self.shared.entry(to).or_insert(charge);
        }
    }

    /// The charges each of a transparent Bitmap's `passes` starts with: the same pixels are left, and
    /// the only shared draws free to reuse are those an earlier Bitmap charged in both its passes.
    fn bitmap_start(&self, passes: BitmapPasses) -> Self {
        let (shared, charged): (SharedCharges, SharedCharges) = self.shared.iter().partition(|(_, draw)| draw.paired & passes as u8 != 0);
        let own = charged.values().fold(self.own, |sum, draw| sum.saturating_add(draw.pixels));
        Self { own, shared, bitmap_depth: self.bitmap_depth.saturating_add(1) }
    }
}

/// The number for a new shared draw.
fn next_draw() -> u64 {
    static NEXT_DRAW: AtomicU64 = AtomicU64::new(1);
    NEXT_DRAW.fetch_add(1, Ordering::Relaxed)
}

/// The start of a record of band pixels ([`Renderer::start_band_record`]).
pub(super) struct BandRecord {
    own: u64,
    /// The shared draws in the record around this one.
    outer: SharedCharges,
}

impl Renderer {
    /// Start recording the band pixels that are charged.
    pub(super) fn start_band_record(&mut self) -> BandRecord {
        BandRecord { own: self.band_pixels.own, outer: std::mem::take(&mut self.band_shared) }
    }

    /// The band pixels charged since `record` started, including shared draws already charged to
    /// this pass.
    pub(super) fn end_band_record(&mut self, record: BandRecord) -> BandPixels {
        let shared = std::mem::replace(&mut self.band_shared, record.outer);
        add_shared(&mut self.band_shared, &shared);
        BandPixels { own: self.band_pixels.own.saturating_sub(record.own), shared, ..Default::default() }
    }

    /// Run `draw` and return the band pixels it charges, including shared draws already charged
    /// to this pass.
    pub(crate) fn record_band_pixels<T>(&mut self, draw: impl FnOnce(&mut Self) -> T) -> (T, BandPixels) {
        let record = self.start_band_record();
        let out = draw(self);
        (out, self.end_band_record(record))
    }

    /// Run one of a transparent Bitmap's `passes`, starting from the charges in `start`, and return
    /// the band pixels it charges.
    pub(super) fn bitmap_band_pass<T>(&mut self, start: &BandPixels, passes: BitmapPasses, draw: impl FnOnce(&mut Self) -> T) -> (T, BandPixels) {
        self.band_pixels = start.bitmap_start(passes);
        self.record_band_pixels(draw)
    }

    /// Restore the charges in `start` and add those of both `passes` of a transparent Bitmap.
    pub(super) fn charge_bitmap_passes(&mut self, start: BandPixels, passes: BitmapPasses, drawn: [BandPixels; 2]) {
        self.band_pixels = start;
        for mut charge in drawn {
            for draw in charge.shared.values_mut() {
                draw.paired |= passes as u8;
            }
            self.replay_band_pixels(&charge);
        }
    }

    /// Charge the band pixels of a reused raster, shared Rasterize image or pattern tile.
    pub(crate) fn replay_band_pixels(&mut self, charge: &BandPixels) {
        self.band_pixels.add(charge);
        add_shared(&mut self.band_shared, &charge.shared);
    }

    /// Charge a shared draw's band pixels and return the charge for reuse.
    /// Each draw gets a new number for its own pixels and carries the charges of nested shared draws.
    /// A draw that `depends_on_left` pixels gets a number even when it plans none of its own.
    pub(crate) fn charge_shared_draw(&mut self, drawn: BandPixels, depends_on_left: bool) -> BandPixels {
        let mut charge = BandPixels { own: 0, ..drawn };
        if drawn.own > 0 || depends_on_left {
            charge.shared.insert(next_draw(), SharedCharge { pixels: drawn.own, paired: 0 });
        }
        self.replay_band_pixels(&charge);
        charge
    }

    /// Convert a recorded draw's own pixels into a shared charge without charging them twice, and
    /// return the charge with the number of the draw: `freed`'s when it was charged before.
    pub(super) fn share_recorded_draw(&mut self, drawn: BandPixels, freed: Option<(u64, SharedCharge)>) -> (BandPixels, Option<u64>) {
        self.band_pixels.own = self.band_pixels.own.saturating_sub(drawn.own);
        let numbered = freed.or_else(|| (drawn.own > 0).then(|| (next_draw(), SharedCharge::default())));
        let mut charge = BandPixels { own: 0, ..drawn };
        if let Some((draw, held)) = numbered {
            charge.shared.insert(draw, SharedCharge { pixels: held.pixels.max(drawn.own), ..held });
        }
        self.replay_band_pixels(&charge);
        (charge, numbered.map(|(draw, _)| draw))
    }

    /// Free the pixels that this pass charged for shared draw `draw`, to draw it again.
    pub(super) fn take_shared_draw(&mut self, draw: u64) -> (u64, SharedCharge) {
        (draw, self.band_pixels.shared.remove(&draw).unwrap_or_default())
    }

    /// Charge the pixels again that [`Self::take_shared_draw`] freed.
    pub(super) fn restore_shared_draw(&mut self, (draw, charge): (u64, SharedCharge)) {
        if charge.pixels > 0 {
            self.band_pixels.shared.insert(draw, charge);
        }
    }
}

/// Maximum number of bands drawn for one Rasterize image.
const MAX_BANDS: usize = 32;

/// Whether frames drawn with `opts` draw a Rasterize image over [`PIXEL_BUDGET`] pixels on its own
/// grid in bands ([`crate::RenderOptions::rasterize_bands`]), not while interacting or dragging.
pub(crate) fn draws_in_bands(opts: &crate::RenderOptions) -> bool {
    opts.rasterize_bands && !opts.interacting && !opts.dragging
}

/// The request for a cached raster in a banded draw. It can contain several Rasterize images,
/// each with its own grid and crop. An identical request reuses the planned charge. A different
/// request redraws the raster so each image plans its bands for the current crop.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct BandRasterRequest {
    view: Affine,
    output: Affine,
    px: f64,
    visible: Rect,
    screen: Rect,
}

impl BandRasterRequest {
    pub(super) fn new(f: &Frame, screen: Rect) -> Option<Self> {
        draws_in_bands(f.opts).then_some(Self { view: f.view, output: f.output, px: f.px, visible: f.visible, screen })
    }
}

/// The bands in which a raster `w` × `h` pixels lying in the document as `to_doc` says reads the
/// image of a Rasterize over `rect` (whole pixels of the image, `cell` wide): for each, the rows of
/// the raster it decides and the part of the image those rows read, at most `budget` pixels and
/// [`crate::MAX_RASTER_SIDE`] a side. Rows that read none of the image
/// are in no band. `None` when the image holds more than [`BANDED_PIXELS`] pixels or is wider than
/// [`crate::MAX_RASTER_SIDE`], when one row of the raster reads more of it than a band holds, or
/// when the plan needs more than [`MAX_BANDS`] bands (32) or draws more than twice
/// [`BANDED_PIXELS`] pixels across all bands.
pub(super) fn image_bands(rect: Rect, cell: f64, to_doc: Affine, (w, h): (usize, usize), budget: f64) -> Option<Vec<(std::ops::Range<usize>, Rect)>> {
    let (cols, rows) = ((rect.width() / cell).round(), (rect.height() / cell).round());
    let side = f64::from(crate::MAX_RASTER_SIDE);
    if !(cols >= 1.0 && rows >= 1.0 && cols * rows <= BANDED_PIXELS && cols <= side) {
        return None;
    }
    // The part of the image that rows y0..y1 of the raster read, and its pixels (infinitely many
    // when it is wider or taller than the renderer draws).
    let part = |y0: usize, y1: usize| {
        let b = to_doc.transform_rect_bbox(Rect::new(0.0, y0 as f64, w as f64, y1 as f64));
        let (c0, c1) = (((b.x0 - rect.x0) / cell).floor().clamp(0.0, cols), ((b.x1 - rect.x0) / cell).ceil().clamp(0.0, cols));
        let (r0, r1) = (((b.y0 - rect.y0) / cell).floor().clamp(0.0, rows), ((b.y1 - rect.y0) / cell).ceil().clamp(0.0, rows));
        if c1 <= c0 || r1 <= r0 {
            return (Rect::ZERO, 0.0);
        }
        let (n, m) = ((c1 - c0).max(0.0), (r1 - r0).max(0.0));
        let pixels = if (n * m).is_finite() && n <= side && m <= side { n * m } else { f64::INFINITY };
        (Rect::new(rect.x0 + c0 * cell, rect.y0 + r0 * cell, rect.x0 + c1 * cell, rect.y0 + r1 * cell), pixels)
    };
    let (mut bands, mut drawn) = (vec![], 0.0);
    let mut y = 0;
    while y < h {
        let fits = |n: usize| part(y, y + n).1 <= budget;
        if !fits(1) {
            return None;
        }
        // The most rows from `y` that fit: doubled while they fit, then grown by halving steps.
        let mut n = 1;
        while y + n < h && fits((2 * n).min(h - y)) {
            n = (2 * n).min(h - y);
        }
        let mut step = n / 2;
        while step > 0 {
            if y + n + step <= h && fits(n + step) {
                n += step;
            }
            step /= 2;
        }
        let (at, pixels) = part(y, y + n);
        if pixels >= 1.0 {
            drawn += pixels;
            if bands.len() == MAX_BANDS || drawn > 2.0 * BANDED_PIXELS {
                return None;
            }
            bands.push((y..y + n, at));
        }
        y += n;
    }
    Some(bands)
}

#[cfg(test)]
thread_local! {
    /// How many times a Rasterize has drawn the content before it on this thread.
    pub(crate) static RASTERIZED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// How many of those draws used the frame's resolution.
    pub(super) static RASTERIZED_FROM_FRAME: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Document Raster Effects Settings › Resolution of `doc`, in ppi (1 to 2400; 72 when it isn't a
/// number).
pub(super) fn doc_raster_ppi(doc: &Document) -> f64 {
    doc.raster_ppi()
}

/// The effects [`Renderer::pixel_content`] runs on the content's pixels (those changing the
/// content itself), in stack order.
pub(super) fn content_changing(fx: &&RasterFx) -> bool {
    matches!(fx, RasterFx::Feather { .. } | RasterFx::GaussianBlur { .. } | RasterFx::Pixel(_) | RasterFx::Rasterize(_))
}

/// Is the content drawn with hard edges for `chain` into a raster of pixels `px` wide (document
/// units): does it go first through a Rasterize with anti-aliasing off whose pixels are no
/// smaller? (Smaller ones show as the share of each raster pixel they cover, as smooth edges do.)
pub(super) fn hard_edged(chain: &[&RasterFx], px: f64) -> bool {
    matches!(chain.first(), Some(RasterFx::Rasterize(r)) if !r.anti_alias && r.cell(72.0) >= px)
}

/// The destination ink plane or black coverage when `chain` holds an effect that reads whole
/// colors ([`reads_whole_color`]). The effects run in screen colors using a source that may be
/// blended in both ink planes. The finished raster is converted into the destination plane.
pub(super) fn separated_plane(ink: super::Ink, chain: &[&RasterFx]) -> Option<super::Ink> {
    ((ink.is_plane() || ink.base() == super::Ink::BlackCoverage) && chain.iter().any(|fx| reads_whole_color(fx))).then_some(ink)
}

/// Whether `fx` decides its pixels from the art's whole color, which one ink plane or one plate
/// alone does not show: a Rasterize to a transparent Bitmap, and the filters that draw the art
/// again from its tones ([`redraws_tones`]).
pub(super) fn reads_whole_color(fx: &RasterFx) -> bool {
    match fx {
        RasterFx::Rasterize(r) => transparent_bitmap(r),
        RasterFx::Pixel(p) => redraws_tones(p),
        _ => false,
    }
}

/// Whether `fx` draws the art again from its tones instead of adjusting its colors: the Sketch
/// filters except Plaster and Water Paper, which keep the art's colors, Neon Glow, and Glowing
/// Edges and Smart Blur's Edge Only mode, which draw bright lines on black. On each ink plane
/// alone they would take the ink the plane lacks for white and paint the finished picture once
/// per plane.
pub(super) fn redraws_tones(fx: &PixelFx) -> bool {
    match fx {
        // Without pressure or without either area, the art stays as it is.
        PixelFx::ChalkCharcoal { chalk, charcoal, pressure } => *pressure > 0.0 && (*chalk > 0.0 || *charcoal > 0.0),
        PixelFx::BasRelief { .. }
        | PixelFx::Charcoal { .. }
        | PixelFx::Chrome { .. }
        | PixelFx::ConteCrayon { .. }
        | PixelFx::GraphicPen { .. }
        | PixelFx::HalftonePattern { .. }
        | PixelFx::NotePaper { .. }
        | PixelFx::Photocopy { .. }
        | PixelFx::Reticulation { .. }
        | PixelFx::Stamp { .. }
        | PixelFx::TornEdges { .. }
        | PixelFx::NeonGlow { .. }
        | PixelFx::GlowingEdges { .. }
        | PixelFx::SmartBlur { mode: SmartBlurMode::EdgeOnly, .. } => true,
        _ => false,
    }
}

/// Whether a visible effect among those of `effects` that [`Renderer::raster_fx`] draws reads the
/// art's whole color ([`reads_whole_color`]), so that Separations Preview gives it the art in its
/// own colors and shows the finished pixels on the visible plates.
pub(crate) fn draws_from_whole_color(effects: &[vectorcraft_doc::Effect]) -> bool {
    draws_transparent_bitmap(effects)
        || (effects.iter().any(|e| e.visible && crate::effects::PIXEL_EFFECTS.contains(&e.id.as_str()))
            && crate::effects::raster_effects(effects).iter().any(|fx| matches!(fx, RasterFx::Pixel(p) if redraws_tones(p))))
}

/// Whether a Rasterize to a Bitmap on a transparent background is among the visible Rasterize
/// effects of `effects` that [`Renderer::raster_fx`] draws (the last [`MAX_RASTERIZE`]).
pub fn draws_transparent_bitmap(effects: &[vectorcraft_doc::Effect]) -> bool {
    if !effects.iter().any(|e| e.visible && e.id == crate::effects::RASTERIZE) {
        return false;
    }
    crate::effects::raster_effects(effects)
        .iter()
        .rev()
        .filter_map(|fx| match fx {
            RasterFx::Rasterize(r) => Some(r),
            _ => None,
        })
        .take(MAX_RASTERIZE)
        .any(transparent_bitmap)
}

/// Whether this Rasterize clears light pixels on a transparent background.
pub(super) fn transparent_bitmap(r: &crate::effects::Rasterize) -> bool {
    !r.white && r.color_model == vectorcraft_doc::RasterColorModel::Bitmap
}

/// Separate `pixels`, premultiplied RGBA8 in screen colors, into `plane` when there is one
/// ([`separated_plane`]).
pub(super) fn separate_pixels(plane: Option<super::Ink>, pixels: &mut [u8]) {
    if let Some(plane) = plane {
        plane.separate(pixels);
    }
}

/// How far (document units) from a pixel the content deciding it after `fx` lies, with the
/// document's raster grid lines `line` apart; `None` when anywhere in the object.
pub(super) fn looks_around(fx: &RasterFx, line: f64) -> Option<f64> {
    match fx {
        RasterFx::Feather { radius } | RasterFx::GaussianBlur { radius, .. } => Some(1.5 * radius),
        RasterFx::Pixel(p) => p.reach(line),
        RasterFx::Rasterize(r) => Some(r.reach()),
        _ => Some(0.0),
    }
}

/// The content of an object with Photoshop-style effects as filtered pixels, drawn at
/// (`anchor`'s view position + `rel`) scaled by 1 / `k` (see [`Renderer::pixel_content`]).
pub(crate) struct PixelEntry {
    pub(super) node: Drawn,
    pub(super) linear: [u64; 4],
    pub(super) anchor: craft_geom::Point,
    pub(super) rel: (f64, f64),
    pub(super) k: f64,
    pub(crate) image: std::sync::Arc<vello_cpu::Pixmap>,
    /// For a raster of the content's whole reach at full size, or at a lower resolution with its
    /// pans kept in [`Self::pan`], `None`: it draws after a pan too. For one cropped to the view,
    /// or another raster made at a lower resolution (of an image kept for one placement, or kept
    /// by a drag), the view and the rect it was made for: it draws only there, so dragging other
    /// art over the object keeps it (a wide blur, or any blur zoomed in, reaches past the pixel
    /// budget).
    pub(super) view: Option<ViewCrop>,
    /// For a raster a drag's frame kept of content cropped to the view, the device pixels (against
    /// the anchor's view position) whose pixels the effects decided with all they look at: the
    /// drag's later frames move the raster with its object while what they show of it lies within
    /// ([`Renderer::move_pixel_content`]). `None` for other rasters.
    pub(super) valid: Option<Rect>,
    /// For a raster of the content's whole reach made at a lower resolution than the view's, the
    /// pans of the view and output it was made through, and the output's linear coefficients. While
    /// the output's linear coefficients stay the same, it draws on whole pixels when both grids pan
    /// by whole pixels ([`panned_exactly_whole`]), its rounded origin matches a fresh render's
    /// floored origin, its scale is bit-identical to a fresh render's, and its size matches a fresh
    /// render's. After other pans it draws resampled at the pan's offset only when the frame that
    /// made it did not require exact pans and the drawing frame is a top-level screen view
    /// (`exact_pans` off, which every frame of a supersampled render sets,
    /// `image_mips` on, `precise` and `skip_templates` off), the output moved with the view
    /// ([`panned_together`]) and a fresh raster would also be made at a lower resolution. Its
    /// pixels then keep the sampling phase the raster was made at, which a fresh render of the
    /// panned view does not share, and lie between the pixels it draws after the whole-pixel pans
    /// on either side. `None` for other rasters.
    pub(super) pan: Option<(Vec2, Vec2, [u64; 4])>,
    /// Whether the frame that made this raster was exact ([`Frame::exact_pans`]). Such a raster is
    /// drawn again after whole-pixel pans only, never resampled at a fractional offset.
    pub(super) exact_pans: bool,
    /// For such a raster, its pixels resampled to the device pixels of the last frame that drew it,
    /// the view, sampling phase and rect they were made for, and their top-left against the
    /// anchor's view position: a frame they serve copies them ([`Renderer::draw_kept`]). Copies
    /// that alone exceed the cache budget are not made. When the cache exceeds its budget,
    /// [`Renderer::trim_fx_rasters`] goes through the frames least recently drawn first, and
    /// replaces a frame's whole rasters with their view copies before it evicts that frame's
    /// entries.
    pub(super) shown: Option<(ViewCrop, std::sync::Arc<vello_cpu::Pixmap>, (f64, f64))>,
    pub(super) made: Made,
    /// What the content read when the raster was made, with the channels the effects ran on and,
    /// under De-Interlace, the raster resolution.
    pub(super) inputs: Inputs,
    /// Made for the object before it moved ([`Renderer::move_pixel_content`]), or made over
    /// rasters made before their objects moved: only a frame rendered while interacting draws
    /// it.
    pub(super) moved: bool,
    /// The images in the content that failed to decode while the raster was made: each frame that
    /// draws the raster counts them again ([`crate::paint::DecodeFailures::count_again`]). The raster
    /// is made again when there is more room for them ([`crate::paint::DecodeFailures::has_more_room`]).
    pub(super) failed: crate::paint::DecodeFailures,
    /// Whether a trimmed stroke fell back to keeping its lobes in the raster.
    pub(super) lobe_fallback: bool,
    /// How many Rasterize band fallbacks each draw of this raster reports.
    pub(super) rasterize_band_fallbacks: u64,
    /// The banded request the raster was made for: a hit needs the same one.
    pub(super) band_request: Option<BandRasterRequest>,
    /// What drawing the content charged the frame's allowances: each frame that reuses the raster
    /// charges it again.
    pub(super) charge: RasterCharge,
    /// Whether an image in the content failed to draw while the raster was made: each frame that
    /// draws the raster inside opacity-mask art notes it again.
    pub(crate) image_left_out: bool,
    pub(super) contour_fallbacks: usize,
    pub(crate) stamp: u64,
}

impl PixelEntry {
    /// The bytes it holds, for [`FX_RASTER_BUDGET`].
    pub(crate) fn bytes(&self) -> usize {
        raster_bytes(&self.image) + self.shown.as_ref().map_or(0, |(_, copy, _)| raster_bytes(copy)) + self.made.bytes()
    }

    /// For a raster of the whole content at a lower resolution, whether it draws in frame `f`,
    /// whose own raster of the content would be made at scale `k`, `w` × `h` pixels, with its
    /// top-left at (`x0`, `y0`) device pixels, under the rules of [`Self::pan`]. Offscreen input
    /// frames, previews, region output and exports draw it only after whole-pixel pans.
    pub(super) fn draws_after_pan(&self, f: &Frame, k: f64, (w, h): (f64, f64), (x0, y0): (f64, f64)) -> bool {
        let (view, output) = (f.view, f.output);
        let Some((pan, output_pan, output_linear)) = self.pan else { return false };
        if output_linear != linear_key(output) {
            return false;
        }
        if !on_grid(pan, output_pan, view, output) {
            return k < 1.0
                && f.opts.image_mips
                && !f.opts.precise
                && !f.opts.skip_templates
                && !f.exact_pans
                && !self.exact_pans
                && panned_together(pan, output_pan, view, output);
        }
        let p = view * self.anchor;
        self.k.to_bits() == k.to_bits()
            && f64::from(self.image.width()) == w
            && f64::from(self.image.height()) == h
            && (p.x + self.rel.0).round() == x0
            && (p.y + self.rel.1).round() == y0
    }

    /// The device position of its top-left in a frame through `view` onto `output` that draws
    /// it: on the nearest whole pixel, except for a raster of the whole content at a lower
    /// resolution after a pan by part of a pixel ([`on_grid`]).
    pub(super) fn top_left(&self, view: Affine, output: Affine) -> (f64, f64) {
        let p = view * self.anchor;
        let (x, y) = (p.x + self.rel.0, p.y + self.rel.1);
        if self.pan.is_none_or(|(pan, output_pan, _)| on_grid(pan, output_pan, view, output)) { (x.round(), y.round()) } else { (x, y) }
    }
}

/// Have `view` and `output` both panned by whole device pixels from a view whose pan was `pan` and
/// an output whose pan was `output_pan` ([`panned_exactly_whole`])?
fn on_grid(pan: Vec2, output_pan: Vec2, view: Affine, output: Affine) -> bool {
    panned_exactly_whole(pan, view) && panned_exactly_whole(output_pan, output)
}

/// Is `view` panned by whole device pixels from a view whose pan was `pan`?
pub(super) fn panned_whole(pan: Vec2, view: Affine) -> bool {
    let d = view.translation() - pan;
    (d - Vec2::new(d.x.round(), d.y.round())).hypot() < 1e-6
}

/// Is `view` panned by whole device pixels from `pan`, allowing floating-point rounding
/// with a tolerance between 1e-9 and 1e-6 device pixels per axis and a combined error
/// below 1e-6 device pixels, as required by [`panned_whole`]?
pub(super) fn panned_exactly_whole(pan: Vec2, view: Affine) -> bool {
    let at = view.translation();
    let whole = |a: f64, b: f64| {
        let d = b - a;
        (d - d.round()).abs() <= (f64::EPSILON * 64.0 * (a.abs() + b.abs())).clamp(1e-9, 1e-6)
    };
    panned_whole(pan, view) && whole(pan.x, at.x) && whole(pan.y, at.y)
}

/// Have `view` and `output` moved by the same document offset from a view whose pan was `pan`
/// and an output whose pan was `output_pan`, each with the zoom and rotation it has now?
fn panned_together(pan: Vec2, output_pan: Vec2, view: Affine, output: Affine) -> bool {
    let then = output.with_translation(output_pan) * view.with_translation(pan).inverse();
    let now = output * view.inverse();
    (then.translation() - now.translation()).hypot() < 1e-6
}

/// The four linear coefficients of `view` (zoom and rotation, not the pan), as cache keys.
pub(crate) fn linear_key(view: Affine) -> [u64; 4] {
    let c = view.as_coeffs();
    [c[0].to_bits(), c[1].to_bits(), c[2].to_bits(), c[3].to_bits()]
}

/// The pan of the view a raster was cropped for, or made at a lower resolution than the view's, and
/// the device-pixel rect it was made for in that view: the frame's, or around it the margin of
/// [`pan_margin`] ([`PixelEntry::view`], [`ShadowEntry::view`]). Resampled view copies also record
/// the subpixel phase of the source placement.
#[derive(Clone, Copy, Debug)]
pub(super) struct ViewCrop {
    pan: Vec2,
    screen: Rect,
    phase: Option<(f64, f64)>,
}

impl ViewCrop {
    pub(super) fn of(view: Affine, screen: Rect) -> Self {
        Self { pan: view.translation(), screen, phase: None }
    }

    /// The view crop of a copy sampled with its source placed at `at` device pixels.
    pub(super) fn sampled(view: Affine, screen: Rect, at: (f64, f64)) -> Self {
        Self { phase: Some((at.0.rem_euclid(1.0), at.1.rem_euclid(1.0))), ..Self::of(view, screen) }
    }

    /// Whether an exact-pan frame can draw this crop: an unsampled crop or a copy sampled with
    /// its source on whole pixels, including copies kept alone after trimming.
    pub(super) fn allows_exact_pans(&self) -> bool {
        self.phase.is_none_or(|phase| phase == (0.0, 0.0))
    }

    /// Does the raster draw in a frame through `view` (of the same zoom and rotation) onto
    /// `screen`? When the view is panned by whole pixels and the frame's rect, panned back, lies
    /// within the one the raster was made for: the same pixels in the same places, as when a frame
    /// is drawn again only in a part of it. Resampled copies require an exact whole-pixel delta,
    /// except that outside exact-pan frames (`exact_pans`) a copy sampled on whole pixels takes a
    /// delta that is whole up to rounding ([`panned_exactly_whole`]): a frame draws a copy only at
    /// the sampling phase it was made at, before and after cache trimming.
    pub(super) fn serves(&self, view: Affine, screen: Rect, exact_pans: bool) -> bool {
        let d = view.translation() - self.pan;
        let whole = Vec2::new(d.x.round(), d.y.round());
        let s = screen - whole;
        let phase_kept = match self.phase {
            None => true,
            Some((0.0, 0.0)) if !exact_pans => panned_exactly_whole(self.pan, view),
            Some(_) => d == whole,
        };
        phase_kept
            && panned_whole(self.pan, view)
            && s.x0 >= self.screen.x0
            && s.y0 >= self.screen.y0
            && s.x1 <= self.screen.x1
            && s.y1 <= self.screen.y1
    }

    /// The rect the raster was made for, in the device pixels of a frame through `view` that it
    /// serves ([`Self::serves`]).
    pub(super) fn served(&self, view: Affine) -> Rect {
        let d = view.translation() - self.pan;
        self.screen + Vec2::new(d.x.round(), d.y.round())
    }
}

/// How far (device pixels, on each side) past a `w` × `h` view a raster cropped to it, and `m`
/// pixels around that, is made when it is made again at the same zoom and rotation, so that later
/// pans of up to that many pixels draw it: the most that keeps the raster within `budget` pixels and
/// `side` pixels a side, with two pixels to spare for rounding, and at most half the view's longer
/// side. 0 when the view and the `m` pixels around it alone leave no room.
pub(super) fn pan_margin((w, h): (f64, f64), m: f64, budget: f64, side: f64) -> f64 {
    let (a, b) = (w + 2.0 * m, h + 2.0 * m);
    // The largest `e` with (a + 2e) × (b + 2e) within the budget, less two pixels for the rounding
    // of the raster's edges to whole pixels.
    let e = (((a - b).powi(2) + 4.0 * budget).sqrt() - (a + b)) / 4.0 - 2.0;
    // (Also for a view or spread that isn't a number.)
    if !e.is_finite() {
        return 0.0;
    }
    e.min((side - a.max(b)) / 2.0 - 2.0).min(w.max(h) / 2.0).floor().max(0.0)
}

/// Most pixels a raster of [`Renderer::pixel_content`] or [`Renderer::with_filters`] holds while
/// [`crate::RenderOptions::dragging`] (a 1000 × 1000 raster's), when the frame does not draw a raster
/// kept from an earlier frame instead (#2558).
pub(super) const DRAG_PIXEL_BUDGET: f64 = 1.0e6;

/// The scale (raster pixels a device pixel) for content of `rw` × `rh` device pixels that would
/// render at scale `k`, when a drag lowers it to stay within [`DRAG_PIXEL_BUDGET`]; `None` when it
/// does not (`dragging` off, or content within the budget at `k`).
pub(super) fn drag_scale(dragging: bool, (rw, rh): (f64, f64), k: f64) -> Option<f64> {
    let d = (DRAG_PIXEL_BUDGET / (rw * rh)).sqrt();
    (dragging && d < k).then_some(d)
}

/// The raster a shadow or glow blurred by `blur` device pixels is filtered in, for content
/// reaching `reach` (device pixels) in a view of `screen` pixels: (left, top, width, height,
/// scale). It covers what of the reach can show in the view, the blur's spread around it
/// included, at `scale` raster pixels a device pixel: 1, or less to stay within
/// [`PIXEL_BUDGET`] and [`crate::options::MAX_CONTEXT_SIDE`] pixels a side. At a high zoom the
/// spread of a wide blur is tens of thousands of pixels a side, whatever the size of the view
/// (#1706). In a picture drawn in tiles of `tile` pixels a side, the scale is that of all its tiles
/// ([`tile_scale`]), and the pixels lie on one grid through `origin`, the view's translation
/// ([`grid_start`]). `None`: nothing to draw.
pub(super) fn filter_region(reach: Rect, screen: (u16, u16), blur: f64, tile: Option<u32>, origin: Vec2) -> Option<(f64, f64, u16, u16, f64)> {
    #[cfg(test)]
    let budget = FILTER_PIXEL_BUDGET.get();
    #[cfg(not(test))]
    let budget = PIXEL_BUDGET;
    let spread = filter_spread(blur);
    filter_region_up_to(reach, screen, blur, budget, tile_scale(tile, spread, reach.inflate(spread, spread), budget), origin)
}

/// The region [`filter_region`] returns, within `budget` pixels instead of [`PIXEL_BUDGET`].
pub(super) fn filter_region_within(reach: Rect, screen: (u16, u16), blur: f64, budget: f64) -> Option<(f64, f64, u16, u16, f64)> {
    filter_region_up_to(reach, screen, blur, budget, 1.0, Vec2::ZERO)
}

/// The scale all the tiles of a picture draw an effect at, for one that looks `margin` pixels
/// around, reaches `whole` and is drawn within `budget` pixels: what the largest tile and its
/// margins fit at, or all of `whole` when that is more. A tile at the edge of the effect fits at
/// more, and would be sharper than the ones beside it. 1 when the picture isn't drawn in tiles
/// (`side`: the pixels of a tile's longer side).
pub(super) fn tile_scale(side: Option<u32>, margin: f64, whole: Rect, budget: f64) -> f64 {
    let Some(side) = side else { return 1.0 };
    let most = f64::from(crate::MAX_RASTER_SIDE);
    let fit = |w: f64, h: f64| {
        if w * h <= budget && w <= most && h <= most {
            return 1.0;
        }
        // On a coarser grid a region starts on the pixel before it ([`grid_start`]) and ends on the
        // one after it: `k` solves (w × k + 2) × (h × k + 2) = `budget`.
        let (sum, area) = (w + h, w * h);
        let k = ((sum * sum + area * (budget - 4.0)).sqrt() - sum) / area;
        k.min((most - 2.0) / w).min((most - 2.0) / h)
    };
    // The regions start and end on whole pixels.
    let tile = f64::from(side) + 2.0 * margin + 4.0;
    fit(tile, tile).max(fit(whole.width() + 2.0, whole.height() + 2.0))
}

/// Where a raster whose pixels are `step` device pixels wide starts to hold `v`: on a grid through
/// `origin`, a point fixed in the picture. The tiles of a picture draw an effect on one grid this
/// way, so that the pixels two tiles draw of it are the same ones.
pub(super) fn grid_start(v: f64, origin: f64, step: f64) -> f64 {
    origin + ((v - origin) / step).floor() * step
}

/// The longer side, at most, of the rasters that all the tiles of a picture draw an effect in at
/// scale `k` ([`tile_scale`]): of a tile with `margin` pixels around it, or of all of `whole` when
/// that is less or `margin` is `None`. What the raster's own art draws effects in is sized by it.
/// `None` when the picture isn't drawn in tiles.
pub(super) fn tile_raster_side(side: Option<u32>, margin: Option<f64>, whole: Rect, k: f64) -> Option<u32> {
    let side = f64::from(side?);
    let all = whole.width().max(whole.height()) + 2.0;
    let longest = margin.map_or(all, |m| all.min(side + 2.0 * m + 4.0));
    // A coarser grid adds a pixel at each end ([`tile_scale`]).
    let ends = if k < 1.0 { 2.0 } else { 0.0 };
    Some((longest * k + ends).ceil().max(1.0) as u32)
}

#[cfg(test)]
thread_local! {
    /// The grids the effects of the tiles of a picture were drawn on: the scale, and how far into a
    /// grid pixel the view's origin lies, in millionths across and down.
    pub(super) static TILE_GRIDS: std::cell::RefCell<Vec<(f64, [i64; 2])>> = const { std::cell::RefCell::new(vec![]) };
}

/// Adds the grid of a raster at `scale` that starts at `start` to [`TILE_GRIDS`] when the picture is
/// drawn in tiles. `origin` is the view's translation.
#[cfg(test)]
pub(super) fn note_tile_grid(tile: Option<u32>, scale: f64, start: (f64, f64), origin: Vec2) {
    if tile.is_some() {
        let into = |start: f64, origin: f64| (((origin - start) * scale).rem_euclid(1.0) * 1e6).round() as i64 % 1_000_000;
        TILE_GRIDS.with_borrow_mut(|grids| grids.push((scale, [into(start.0, origin.x), into(start.1, origin.y)])));
    }
}

/// How far a blur of `blur` pixels spreads: 3σ of the Gaussian (σ = blur / 2), plus a pixel of
/// antialiasing.
pub(super) fn filter_spread(blur: f64) -> f64 {
    blur.max(0.0) * 1.5 + 2.0
}

/// [`filter_region_within`] at a scale of at most `most`: when that is below 1, on a grid through
/// `origin` ([`grid_start`]).
fn filter_region_up_to(reach: Rect, screen: (u16, u16), blur: f64, budget: f64, most: f64, origin: Vec2) -> Option<(f64, f64, u16, u16, f64)> {
    let spread = filter_spread(blur);
    let screen = Rect::new(0.0, 0.0, f64::from(screen.0), f64::from(screen.1)).inflate(spread, spread);
    let r = reach.inflate(spread, spread).intersect(screen);
    let (x0, y0) =
        if most < 1.0 { (grid_start(r.x0, origin.x, 1.0 / most), grid_start(r.y0, origin.y, 1.0 / most)) } else { (r.x0.floor(), r.y0.floor()) };
    let (rw, rh) = (r.x1.ceil() - x0, r.y1.ceil() - y0);
    // (Also false for a reach or a blur that isn't a number.)
    if !(rw >= 1.0 && rh >= 1.0 && rw.is_finite() && rh.is_finite()) {
        return None;
    }
    let side = f64::from(crate::options::MAX_CONTEXT_SIDE);
    let k = (budget / (rw * rh)).sqrt().min(side / rw).min(side / rh).min(most);
    let (w, h) = ((rw * k).floor().clamp(1.0, side), (rh * k).floor().clamp(1.0, side));
    Some((x0, y0, w as u16, h as u16, k))
}

/// Draw `image` with its top-left at (`x`, `y`) device pixels, `1 / k` device pixels a pixel.
pub(super) fn draw_scaled(ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, (x, y): (f64, f64), k: f64) {
    let (w, h) = (image.width() as f64, image.height() as f64);
    ctx.set_transform(Affine::translate((x, y)) * Affine::scale(1.0 / k));
    // On whole pixels at full size the cheapest sampler is exact.
    let quality = if k < 1.0 { peniko::ImageQuality::Medium } else { peniko::ImageQuality::Low };
    let sampler = peniko::ImageSampler { quality, ..Default::default() };
    // The raster maps 1:1 onto the rect: a paint transform left by an earlier fill (a pattern,
    // radial or freeform gradient) would resample it (#1536).
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(image), sampler });
    ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
    ctx.set_transform(Affine::IDENTITY);
}

/// Draw `image` with its pixels placed by `xf` (pixels to device pixels). On whole pixels at full
/// size it is drawn as [`draw_scaled`] draws it.
pub(super) fn draw_placed(ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, xf: Affine) {
    let [a, b, c, d, e, f] = xf.as_coeffs();
    let near = |v: f64, to: f64| (v - to).abs() < 1e-6;
    if near(a, 1.0) && near(b, 0.0) && near(c, 0.0) && near(d, 1.0) && near(e, e.round()) && near(f, f.round()) {
        return draw_scaled(ctx, image, (e.round(), f.round()), 1.0);
    }
    let (w, h) = (image.width() as f64, image.height() as f64);
    ctx.set_transform(xf);
    let sampler = peniko::ImageSampler { quality: peniko::ImageQuality::Medium, ..Default::default() };
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(image), sampler });
    ctx.fill_rect(&Rect::new(0.0, 0.0, w, h));
    ctx.set_transform(Affine::IDENTITY);
}
