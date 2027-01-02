use super::entries::{Drawn, Inputs, LettersGrid, Made, raster_bytes};
use super::work::RasterCharge;
use super::{
    Affine, Document, EdgeMode, Filter, FilterPrimitive, Frame, Node, PixelFx, RasterFx, Rect, RenderContext, Renderer, SmartBlurMode, Vec2, effects,
    peniko,
};
use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::frame::turned_by;

pub(super) use vectorcraft_doc::appearance::MAX_RASTERIZE;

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

/// The largest pixels (document units) that effects on art over `rect` run on when it is drawn in
/// pixels `px` across: larger ones where theirs would be too many ([`PIXEL_BUDGET`],
/// [`crate::MAX_RASTER_SIDE`]).
pub fn effect_pixel(rect: Rect, px: f64) -> f64 {
    // The raster ([`Renderer::pixel_content`]) goes two pixels past the art on each side, and its
    // origin lies on a whole pixel, up to one farther.
    let (w, h) = (rect.width() + 5.0 * px, rect.height() + 5.0 * px);
    px.max((w * h / super::pixels::pixel_content_budget()).sqrt()).max(w.max(h) / f64::from(crate::MAX_RASTER_SIDE))
}

/// The columns and rows of the image Rasterize `r` makes over `rect` (whole pixels of the image,
/// `line` points wide at the document's raster effects resolution). `None` when the image would
/// hold more than [`PIXEL_BUDGET`] pixels or be wider or taller than [`crate::MAX_RASTER_SIDE`].
pub(super) fn image_size(r: &effects::Rasterize, rect: Rect, line: f64) -> Option<(u16, u16)> {
    let cell = r.cell(line);
    let (cols, rows) = ((rect.width() / cell).round(), (rect.height() / cell).round());
    let side = f64::from(crate::MAX_RASTER_SIDE);
    (cols >= 1.0 && rows >= 1.0 && cols <= side && rows <= side && cols * rows <= rasterize_budget()).then_some((cols as u16, rows as u16))
}

/// The view and the edge smoothing that the image Rasterize `r` makes over `rect` draws its art with
/// (`line` points a row at the document's raster effects resolution): the effect's own
/// anti-aliasing, whatever the view or the export draws with.
pub(super) fn image_grid(r: &effects::Rasterize, rect: Rect, line: f64) -> LettersGrid {
    let anti_alias = match (r.anti_alias, r.hinted) {
        (false, _) => crate::AntiAlias::None,
        (true, true) => crate::AntiAlias::Type,
        (true, false) => crate::AntiAlias::Art,
    };
    (r.to_pixels(rect, line), anti_alias)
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

/// Images that hold a Rasterize band fallback, by the address of their encoded bytes (as a number, so
/// that the scope can be carried to another thread: [`band_fallback_images`]), how many fallbacks were
/// given to them, and the ones drawn since. A weak pointer keeps an address from being reused for other
/// bytes while the scope runs.
#[derive(Clone, Default)]
pub(crate) struct BandFallbackImages {
    images: std::collections::HashMap<usize, std::sync::Weak<Vec<u8>>>,
    given: u64,
    drawn: std::collections::HashSet<usize>,
}

/// The address of `bytes`, as a key of [`BandFallbackImages`].
fn band_key(bytes: &std::sync::Arc<Vec<u8>>) -> usize {
    std::sync::Arc::as_ptr(bytes) as usize
}

/// The band fallback images of this thread ([`with_band_fallback_images`]), for [`crate::carry`].
pub(crate) fn band_fallback_images() -> Option<BandFallbackImages> {
    BAND_FALLBACK_IMAGES.with_borrow(|images| images.clone())
}

/// Sets the band fallback images of this thread ([`band_fallback_images`]).
pub(crate) fn set_band_fallback_images(images: Option<BandFallbackImages>) {
    BAND_FALLBACK_IMAGES.replace(images);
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
            && s.images.contains_key(&band_key(from))
        {
            s.drawn.insert(band_key(from));
            s.images.entry(band_key(to)).or_insert_with(|| std::sync::Arc::downgrade(to));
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
                scope.images.entry(band_key(bytes)).or_insert_with(|| std::sync::Arc::downgrade(bytes));
            }
        }
    });
}

/// Whether the image whose encoded bytes are `bytes` holds a Rasterize band fallback
/// ([`give_band_fallbacks`]).
pub fn holds_band_fallback(bytes: &std::sync::Arc<Vec<u8>>) -> bool {
    BAND_FALLBACK_IMAGES.with_borrow(|scope| scope.as_ref().is_some_and(|s| s.images.contains_key(&band_key(bytes))))
}

/// Forgets the images whose encoded bytes are `images`, which the export leaves out: they hold no
/// Rasterize band fallback it writes ([`holds_band_fallback`]) and are not lost
/// ([`band_fallback_image_lost`]).
pub fn leave_out_band_fallback_images<'a>(images: impl IntoIterator<Item = &'a std::sync::Arc<Vec<u8>>>) {
    BAND_FALLBACK_IMAGES.with_borrow_mut(|scope| {
        if let Some(scope) = scope {
            for bytes in images {
                scope.images.remove(&band_key(bytes));
            }
        }
    });
}

/// Whether an image given a Rasterize band fallback ([`give_band_fallbacks`]) has neither been
/// drawn nor has its bytes among `present`: its pixels went into an image the scope did not
/// record. `false` outside [`with_band_fallback_images`].
pub fn band_fallback_image_lost(present: &std::collections::HashSet<*const Vec<u8>>) -> bool {
    BAND_FALLBACK_IMAGES.with_borrow(|scope| {
        scope.as_ref().is_some_and(|s| s.images.keys().any(|k| !s.drawn.contains(k) && !present.contains(&(*k as *const Vec<u8>))))
    })
}

/// Counts a Rasterize band fallback when the image drawn holds one ([`holds_band_fallback`]).
pub(crate) fn note_band_fallback_image<'a>(bytes: impl FnOnce() -> Option<&'a std::sync::Arc<Vec<u8>>>) {
    if !tracks_band_fallback_images() {
        return;
    }
    let Some(bytes) = bytes() else { return };
    let held = BAND_FALLBACK_IMAGES.with_borrow_mut(|scope| {
        scope.as_mut().is_some_and(|s| {
            let key = band_key(bytes);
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

/// The id that tells the Rasterize image of `n` apart from those of other objects ([`TileId::image`]).
/// An [`effects::placed_image_group`] has the id of the path in it, whose own image its image holds.
/// Each such group is told apart by the number of effects on that path, which falls from each group
/// to the one nested in it.
pub(super) fn image_owner(n: &Node) -> u64 {
    // test-lint: allow member-id the objects with the id 0 share this id with or without a member
    match n.children().and_then(|c| c.first()).filter(|c| c.id == n.id) {
        Some(inside) => {
            let mut h = DefaultHasher::new();
            (n.id.0, inside.appearance.effects.len()).hash(&mut h);
            h.finish()
        }
        None => n.id.0,
    }
}

/// [`image_owner`] of the image that holds the first `effects` effects of `n` for a later drawing pass
/// ([`super::entries::Kept::effects`]), or of its Rasterize image when that is 0.
pub(super) fn kept_image_owner(n: &Node, effects: usize) -> u64 {
    if effects == 0 {
        return image_owner(n);
    }
    let mut h = DefaultHasher::new();
    (image_owner(n), effects).hash(&mut h);
    h.finish()
}

/// What a pattern tile or a Rasterize image shows, and whether its bands are planned as for a coverage
/// draw ([`crate::RenderOptions::plans_coverage`]). The live and coverage tiles of one pattern have
/// the same `art`, as do the live and coverage images of one object in the same colors.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct TileId {
    pub(crate) art: u64,
    pub(crate) coverage: bool,
}

impl TileId {
    /// The Rasterize image of the object with [`image_owner`] `node`, drawn in `colors`: the frame's
    /// ink, whether it shows the visible plates, and whether an effect that reads whole colors paints its ink
    /// passes. An object under a shadow with Darkness, or drawn in both ink planes, has an image in
    /// each of its colors.
    pub(super) fn image(node: u64, colors: (super::Ink, bool, bool), coverage: bool) -> Self {
        let mut h = DefaultHasher::new();
        (node, colors).hash(&mut h);
        Self { art: h.finish(), coverage }
    }

    /// The same art in the other opacity mode.
    fn in_other_mode(self) -> Self {
        Self { coverage: !self.coverage, ..self }
    }
}

/// The charge of one shared draw.
#[derive(Clone, Copy, Default)]
pub(crate) struct SharedCharge {
    pixels: u64,
    /// The draw's pixels that repeat others in a coverage pass ([`BandPixels::repeated`]).
    repeated: u64,
    /// Whether all of the draw repeats another one in a coverage pass.
    repeats: bool,
    /// The kinds of [`BitmapPasses`] that charged this draw together with the other pass's own
    /// draws, as a bit set. A later Bitmap with the same kind of passes reuses it free in both.
    paired: u8,
    /// The pattern tile or Rasterize image drawn.
    tile: Option<TileId>,
    /// Whether this is a Rasterize image.
    image: bool,
    /// The draw in the live pass that this one stands for in a coverage pass, unless it is this one.
    live: Option<u64>,
}

impl SharedCharge {
    /// What was drawn, in either opacity mode.
    fn art(&self) -> Option<(u64, bool)> {
        self.tile.map(|tile| (tile.art, self.image))
    }

    /// Whether this is a draw of the pattern tile `tile`.
    fn draws(&self, tile: TileId) -> bool {
        self.tile == Some(tile) && !self.image
    }

    /// Whether `other` draws the same art in the same opacity mode.
    fn redraws(&self, other: &Self) -> bool {
        self.tile.is_some() && (self.tile, self.image) == (other.tile, other.image)
    }

    /// Whether `other` draws the same art in the other opacity mode.
    fn mirrors(&self, other: &Self) -> bool {
        self.image == other.image && self.tile.map(TileId::in_other_mode).is_some_and(|tile| other.tile == Some(tile))
    }
}

/// Whether the live pass of a transparent Bitmap draws once what the numbered draws `a` and `b` show.
fn same_live_draw((a, x): (u64, &SharedCharge), (b, y): (u64, &SharedCharge)) -> bool {
    let (live_a, live_b) = (x.live.unwrap_or(a), y.live.unwrap_or(b));
    x.pixels == y.pixels && (live_a == live_b || live_a == b || live_b == a)
}

/// The charges of shared draws (pattern tiles and Rasterize images), keyed by unique draw number.
/// A clone shares the charges until one of the two changes them.
#[derive(Clone, Default)]
pub(crate) struct SharedCharges(Arc<BTreeMap<u64, SharedCharge>>);

impl std::ops::Deref for SharedCharges {
    type Target = BTreeMap<u64, SharedCharge>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SharedCharges {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl<'a> IntoIterator for &'a SharedCharges {
    type Item = (&'a u64, &'a SharedCharge);
    type IntoIter = btree_map::Iter<'a, u64, SharedCharge>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl<'a> IntoIterator for &'a mut SharedCharges {
    type Item = (&'a u64, &'a mut SharedCharge);
    type IntoIter = btree_map::IterMut<'a, u64, SharedCharge>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

/// Add `charges` to `to`, counting each shared draw once.
fn add_shared(to: &mut SharedCharges, charges: &SharedCharges) {
    for (draw, charge) in charges {
        if let Some(&held) = to.get(draw) {
            let paired = held.paired | charge.paired;
            if paired != held.paired {
                to.insert(*draw, SharedCharge { paired, ..held });
            }
        } else {
            to.insert(*draw, *charge);
        }
    }
}

/// Source pixels planned for Rasterize bands by a frame, ink pass, raster or pattern tile.
/// Each shared draw has a unique charge that cache reuses carry.
///
/// The coverage pass of a transparent Bitmap draws what its live pass drew, and the live pixels of
/// the transparent Bitmaps inside it too. That extra work does not count against the pixels left in
/// the coverage pass, so both passes draw the same images in bands. The draw around the outermost
/// Bitmap is charged for all of it.
#[derive(Clone, Default)]
pub(crate) struct BandPixels {
    /// Pixels planned outside the shared draw charges in `shared`.
    own: u64,
    /// Pixels planned outside `shared` by the live passes of transparent Bitmaps inside a coverage
    /// pass. A coverage pass does not count them: the inner Bitmap's coverage pass plans the same.
    repeated: u64,
    /// The shared draws, each free to reuse in this pass. A draw that plans no pixels of its own has
    /// an entry of its own only when it depends on the pixels that were left.
    shared: SharedCharges,
    /// How many transparent Bitmap passes hold what is being drawn, without the passes of a Bitmap
    /// inside a coverage pass.
    bitmap_depth: u8,
    /// Whether the coverage pass of a transparent Bitmap holds what is being drawn.
    coverage_pass: bool,
    /// Whether that coverage pass draws the art as it is ([`crate::RenderOptions::coverage_bands`]).
    pub(super) coverage_bands: bool,
    /// The shared draws that the live pass before the outermost coverage pass charged.
    live_draws: Arc<SharedCharges>,
}

impl BandPixels {
    /// The coverage opacity and coverage bands options of the other draw of a pattern tile that has
    /// `flags`: the live draw, or the draw of the coverage pass that holds the live one.
    pub(crate) fn other_mode(&self, flags: (bool, bool)) -> (bool, bool) {
        if flags == (false, false) { (!self.coverage_bands, self.coverage_bands) } else { (false, false) }
    }

    /// The pixels these charges take from the allowance.
    fn charged(&self) -> u64 {
        let own = if self.coverage_pass { self.own } else { self.own.saturating_add(self.repeated) };
        self.shared.values().fold(own, |sum, draw| sum.saturating_add(self.cost(draw)))
    }

    /// The pixels shared draw `draw` takes from the allowance of this pass.
    fn cost(&self, draw: &SharedCharge) -> u64 {
        match (self.coverage_pass, draw.repeats) {
            (true, true) => 0,
            (true, false) => draw.pixels,
            (false, _) => draw.pixels.saturating_add(draw.repeated),
        }
    }

    /// Pixels a frame or ink pass with these charges has left for more bands.
    pub(super) fn left(&self) -> u64 {
        frame_banded_pixel_budget().saturating_sub(self.charged())
    }

    /// Whether a pass with these charges has room for `charge`.
    pub(crate) fn admits(&self, charge: &Self) -> bool {
        let pixels = if self.coverage_pass && charge.shared.iter().all(|(draw, c)| self.holds_draw(*draw, &self.in_pass(*draw, c))) {
            charge.own
        } else if self.coverage_pass {
            // Which tiles count depends on the draws of `charge` before them.
            let mut after = self.clone();
            after.add(charge, &BTreeSet::new());
            after.charged().saturating_sub(self.charged())
        } else {
            let new = charge.shared.iter().filter(|(draw, _)| !self.shared.contains_key(*draw));
            new.fold(charge.own.saturating_add(charge.repeated), |sum, (_, draw)| sum.saturating_add(self.cost(draw)))
        };
        pixels == 0 || pixels <= self.left()
    }

    /// Whether these are no charges.
    pub(super) fn is_empty(&self) -> bool {
        self.own == 0 && self.repeated == 0 && self.shared.is_empty()
    }

    /// Whether this pass can reuse every shared draw in `charge` free.
    pub(crate) fn holds(&self, charge: &Self) -> bool {
        charge.shared.iter().all(|(draw, c)| {
            let c = &self.in_pass(*draw, c);
            self.holds_draw(*draw, c) || self.counts_live_draw(*draw, c)
        })
    }

    /// Whether the coverage pass of a transparent Bitmap holds what is being drawn.
    pub(crate) fn in_coverage_pass(&self) -> bool {
        self.coverage_pass
    }

    /// Set the draws charged by the `live` pass that this coverage pass draws again.
    pub(super) fn set_live_draws(&mut self, live: &Self) {
        self.live_draws = Arc::new(live.shared.clone());
    }

    /// The shared draws charged by the live pass that this coverage pass draws again. A coverage tile
    /// stands for one of them when its live tile is no longer kept.
    pub(crate) fn live_pass(&self) -> Self {
        Self { shared: (*self.live_draws).clone(), ..Default::default() }
    }

    /// The charge `c` of shared draw `draw` in this pass. A live tile or image that the live pass
    /// charged stands for itself, whatever it stood for in the pass that a kept raster recorded it in.
    fn in_pass(&self, draw: u64, c: &SharedCharge) -> SharedCharge {
        let itself = c.tile.is_some_and(|tile| !tile.coverage) && self.live_draws.contains_key(&draw);
        SharedCharge { live: c.live.filter(|_| !itself), ..*c }
    }

    /// Whether this pass holds shared draw `draw`. A coverage pass also needs the draw for `c` when
    /// the held one stands for another draw than `c` does and the live pass charged both.
    fn holds_draw(&self, draw: u64, c: &SharedCharge) -> bool {
        let Some(held) = self.shared.get(&draw) else { return false };
        let charged_live = |c: &SharedCharge| self.live_draws.contains_key(&c.live.unwrap_or(draw));
        !self.coverage_pass || held.live == c.live || !charged_live(held) || !charged_live(c)
    }

    /// Whether this is a coverage pass that already counts what shared draw `draw` shows, in either
    /// opacity mode, because the live pass draws both once ([`SharedCharge::live`]).
    fn counts_live_draw(&self, draw: u64, c: &SharedCharge) -> bool {
        let counted = |held: u64, h: &SharedCharge| {
            let same_art = |o: &SharedCharge| h.tile.is_some() && o.art() == h.art();
            !h.repeats || self.shared.iter().any(|(n, o)| !o.repeats && (same_art(o) || same_live_draw((*n, o), (held, h))))
        };
        self.coverage_pass && self.shared.iter().any(|(n, h)| same_live_draw((*n, h), (draw, c)) && counted(*n, h))
    }

    /// Whether these charges already hold a draw in the other opacity mode than shared draw `draw`
    /// that stands for the same live draw or for none.
    fn drew_other_mode(&self, draw: u64, c: &SharedCharge) -> bool {
        let live = c.live.unwrap_or(draw);
        self.shared.values().any(|held| c.mirrors(held) && held.live.is_none_or(|held| held == live))
    }

    /// Whether shared draw `draw`, part of a new draw of a tile, can stand for draw `n` of the kept tile
    /// in the other opacity mode, charged as `o`: these charges hold no other draw of the same art and
    /// mode that stands for the same live draw or for none. A coverage tile can hold a live draw, as
    /// from a Bitmap on its own grid, which can stand for one that this pass drew in the live tile.
    fn can_stand_for(&self, (draw, c): (u64, &SharedCharge), (n, o): (u64, &SharedCharge), coverage: bool) -> bool {
        let live = o.live.unwrap_or(n);
        let stands = |held: u64, h: &SharedCharge| h.live.is_none_or(|l| l == live) && !(coverage && held == live && c.redraws(o));
        !self.shared.iter().any(|(held, h)| *held != draw && c.redraws(h) && stands(*held, h))
    }

    /// Whether this is a coverage pass that counts shared draw `draw` and has not repeated it in the
    /// other opacity mode. What is drawn again in the same mode, as when the tile cache no longer
    /// holds it, is a new draw that counts in full.
    fn can_repeat(&self, draw: u64, c: &SharedCharge) -> bool {
        self.counts_live_draw(draw, c) && !self.drew_other_mode(draw, c)
    }

    /// Whether drawing `tile` in this coverage pass repeats its kept draw in the other opacity mode,
    /// whose charge is `other`.
    pub(crate) fn repeats_tile(&self, tile: TileId, other: &Self) -> bool {
        let id = tile.in_other_mode();
        other.shared.iter().any(|(draw, c)| c.draws(id) && self.can_repeat(*draw, c))
    }

    /// The charges that drawing `tile` starts with. `other` is the charge of the kept tile in the other
    /// opacity mode. What the draw repeats is free: the pixels of the tile itself and those of the
    /// Rasterize images in it, whichever tile showed them first. Both draws then have room for the
    /// same images. The tiles inside `tile` stay counted until they are drawn.
    pub(crate) fn tile_start(&self, tile: TileId, other: &Self) -> Self {
        let mut start = self.clone();
        let id = tile.in_other_mode();
        for (draw, c) in other.shared.iter().filter(|(draw, c)| (c.image || c.draws(id)) && self.can_repeat(**draw, c)) {
            for (n, held) in &mut start.shared {
                let same = same_live_draw((*draw, c), (*n, &*held));
                held.repeats |= same;
            }
        }
        start
    }

    /// The charge of a pattern tile, with each draw standing for the live draw of the same tile or
    /// image in `other`, the charge of the tile in the other opacity mode.
    pub(crate) fn standing_for(&self, other: &Self) -> Self {
        self.standing_for_some(other, |_, _| true)
    }

    /// [`Self::standing_for`], where a draw of this charge stands only for the draws of `other` that
    /// `allows` accepts, given the number and charge of both. A draw in the same opacity mode, as from
    /// a Bitmap on its own grid in both tiles, is matched after those in the other mode.
    fn standing_for_some(&self, other: &Self, allows: impl Fn((u64, &SharedCharge), (u64, &SharedCharge)) -> bool) -> Self {
        let mut charge = self.clone();
        let live_draws: BTreeSet<u64> = other.shared.iter().map(|(n, o)| o.live.unwrap_or(*n)).collect();
        // The live draws that a draw of this charge is or stands for already.
        let mut used: BTreeSet<u64> = self.shared.iter().map(|(draw, c)| c.live.unwrap_or(*draw)).filter(|live| live_draws.contains(live)).collect();
        for same_art in [SharedCharge::mirrors, SharedCharge::redraws] {
            let mut matches = Vec::new();
            for (&draw, c) in &charge.shared {
                if live_draws.contains(&c.live.unwrap_or(draw)) {
                    continue;
                }
                let free = other.shared.iter().filter(|(n, o)| same_art(c, o) && !used.contains(&o.live.unwrap_or(**n)));
                let matching = free.filter(|(n, o)| allows((draw, c), (**n, *o))).min_by_key(|(_, o)| o.pixels != c.pixels);
                if let Some(live) = matching.map(|(n, o)| o.live.unwrap_or(*n)) {
                    used.insert(live);
                    matches.push((draw, SharedCharge { live: Some(live), ..*c }));
                }
            }
            for (draw, matched) in matches {
                charge.shared.insert(draw, matched);
            }
        }
        charge
    }

    /// How many transparent Bitmap passes hold what is being drawn, without the passes of a Bitmap
    /// inside a coverage pass. Pattern tiles that depend on the pixels left are kept apart for each
    /// depth.
    pub(crate) fn bitmap_depth(&self) -> u8 {
        self.bitmap_depth
    }

    /// Charge `pixels` planned outside shared draws.
    pub(super) fn reserve(&mut self, pixels: u64) {
        self.own = self.own.saturating_add(pixels);
    }

    /// The recorded draws that this coverage pass holds as repeats.
    pub(crate) fn repeated_draws(&self, recorded: &Self) -> BTreeSet<u64> {
        if !self.coverage_pass {
            return BTreeSet::new();
        }
        recorded.shared.keys().filter(|&draw| self.shared.get(draw).is_some_and(|c| c.repeats)).copied().collect()
    }

    /// Add `charge`, counting each shared draw once and preserving the nested repeats. A coverage pass
    /// counts once the draws that stand for one live draw, as the live pass does, so a kept draw that
    /// stands for two draws of the live pass counts twice.
    fn add(&mut self, charge: &Self, repeats: &BTreeSet<u64>) {
        self.reserve(charge.own);
        self.repeated = self.repeated.saturating_add(charge.repeated);
        for (draw, c) in &charge.shared {
            let c = &self.in_pass(*draw, c);
            let same = self.holds_draw(*draw, c);
            let repeats = !same && (c.repeats || repeats.contains(draw) || self.counts_live_draw(*draw, c));
            if let Some(&held) = self.shared.get(draw) {
                let paired = held.paired | c.paired;
                if paired != held.paired {
                    self.shared.insert(*draw, SharedCharge { paired, ..held });
                }
                if !same && !repeats {
                    self.shared.insert(next_draw(), SharedCharge { live: Some(c.live.unwrap_or(*draw)), ..*c });
                }
            } else {
                self.shared.insert(*draw, SharedCharge { repeats, ..*c });
            }
        }
    }

    /// Mark the charges of a Bitmap's live pass as repeated by its coverage pass.
    fn repeat(&mut self) {
        self.repeated = self.repeated.saturating_add(std::mem::take(&mut self.own));
        self.shared.values_mut().for_each(|draw| draw.repeats = true);
    }

    /// Count the tiles and Rasterize images that a Bitmap's live pass with these charges, inside the
    /// coverage pass `start`, drew again in the same opacity mode. A redraw is still a repeat when it
    /// matches a draw of the same art and pixels that the Bitmap's coverage pass made and `counted`,
    /// the charges after that pass, counts. Each such draw matches one live draw, including the first
    /// one of its art: the one that it stands for, or else any other.
    /// A draw is also a redraw if `counted` holds its art in its own opacity mode.
    fn count_redraws(&mut self, start: &Self, counted: &Self) {
        let new = counted.shared.iter().filter(|(draw, c)| !c.repeats && !start.shared.contains_key(*draw) && !self.shared.contains_key(*draw));
        let mut matches: Vec<((u64, bool), u64)> = new.filter_map(|(_, c)| Some((c.art()?, c.pixels))).collect();
        let mut drawn: Vec<SharedCharge> = vec![];
        let mut paired = BTreeSet::new();
        for (draw, charge) in &self.shared {
            let Some(art) = charge.art().filter(|_| !counted.shared.contains_key(draw)) else { continue };
            if counted.counts_live_draw(*draw, charge) {
                paired.insert(*draw);
                drawn.push(*charge);
                if let Some(i) = matches.iter().position(|m| *m == (art, charge.pixels)) {
                    matches.swap_remove(i);
                }
            }
        }
        for (draw, charge) in &mut self.shared {
            let Some(art) = charge.art().filter(|_| !counted.shared.contains_key(draw) && !paired.contains(draw)) else { continue };
            let first = !counted.shared.values().chain(&drawn).any(|c| c.redraws(charge));
            if first {
                drawn.push(*charge);
            }
            if let Some(i) = matches.iter().position(|m| *m == (art, charge.pixels)) {
                matches.swap_remove(i);
            } else if !first {
                charge.repeats = false;
            }
        }
    }

    /// Move the charge of shared draw `from` to number `to`.
    pub(super) fn renumber(&mut self, from: u64, to: u64) {
        if from != to
            && let Some(&charge) = self.shared.get(&from)
        {
            self.shared.remove(&from);
            self.shared.entry(to).or_insert(charge);
        }
    }

    /// The charges each of a transparent Bitmap's `passes` starts with: the same pixels are left, and
    /// the only shared draws free to reuse are those an earlier Bitmap charged in both its passes.
    /// The live and coverage passes of a Bitmap inside a coverage pass start with the same charges as
    /// the outer Bitmap's live pass, which draws the inner Bitmap once: every shared draw is free.
    fn bitmap_start(&self, passes: BitmapPasses) -> Self {
        if self.coverage_pass && matches!(passes, BitmapPasses::Coverage) {
            return self.clone();
        }
        let mut start = Self {
            own: self.own,
            repeated: self.repeated,
            shared: SharedCharges::default(),
            bitmap_depth: self.bitmap_depth.saturating_add(1),
            coverage_pass: self.coverage_pass,
            coverage_bands: self.coverage_bands,
            live_draws: self.live_draws.clone(),
        };
        for (draw, charge) in &self.shared {
            if charge.paired & passes as u8 == 0 {
                start.reserve(self.cost(charge));
            } else if self.coverage_pass {
                start.shared.insert(*draw, *charge);
            } else {
                // The pixels that this draw counts stay counted in a coverage pass.
                start.reserve(charge.repeated);
                start.shared.insert(*draw, SharedCharge { repeated: 0, repeats: false, ..*charge });
            }
        }
        if !self.coverage_pass {
            let repeated = std::mem::take(&mut start.repeated);
            start.reserve(repeated);
        }
        start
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
    repeated: u64,
    /// The shared draws in the record around this one.
    outer: SharedCharges,
}

impl Renderer {
    /// Start recording the band pixels that are charged.
    pub(super) fn start_band_record(&mut self) -> BandRecord {
        BandRecord { own: self.band_pixels.own, repeated: self.band_pixels.repeated, outer: std::mem::take(&mut self.band_shared) }
    }

    /// The band pixels charged since `record` started, including shared draws already charged to
    /// this pass.
    pub(super) fn end_band_record(&mut self, record: BandRecord) -> BandPixels {
        let shared = std::mem::replace(&mut self.band_shared, record.outer);
        add_shared(&mut self.band_shared, &shared);
        BandPixels {
            own: self.band_pixels.own.saturating_sub(record.own),
            repeated: self.band_pixels.repeated.saturating_sub(record.repeated),
            shared,
            ..Default::default()
        }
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

    /// [`Self::bitmap_band_pass`] for the coverage draw of [`BitmapPasses::Coverage`].
    pub(super) fn bitmap_coverage_pass<T>(&mut self, start: &BandPixels, draw: impl FnOnce(&mut Self) -> T) -> (T, BandPixels) {
        self.band_pixels = BandPixels { coverage_pass: true, ..start.bitmap_start(BitmapPasses::Coverage) };
        self.record_band_pixels(draw)
    }

    /// Restore the charges in `start` and add those of both `passes` of a transparent Bitmap. Inside
    /// the coverage pass of another Bitmap, the live pass counts only tiles that it alone drew again.
    pub(super) fn charge_bitmap_passes(&mut self, start: &BandPixels, passes: BitmapPasses, [first, second]: [BandPixels; 2]) {
        let charge_pass = |r: &mut Self, mut charge: BandPixels| {
            for draw in charge.shared.values_mut() {
                draw.paired |= passes as u8;
            }
            r.replay_band_pixels(&charge);
        };
        self.band_pixels = start.clone();
        match passes {
            BitmapPasses::Inks => {
                charge_pass(self, first);
                charge_pass(self, second);
            }
            BitmapPasses::Coverage => {
                // A draw that both passes hold is charged by the coverage pass, so it counts.
                charge_pass(self, second);
                let mut live = first;
                live.repeat();
                live.count_redraws(start, &self.band_pixels);
                charge_pass(self, live);
            }
        }
    }

    /// Charge the band pixels of a reused raster, shared Rasterize image or pattern tile.
    pub(crate) fn replay_band_pixels(&mut self, charge: &BandPixels) {
        self.band_pixels.add(charge, &BTreeSet::new());
        add_shared(&mut self.band_shared, &charge.shared);
    }

    /// Charge a pattern tile's band pixels and return the charge for reuse.
    /// Each draw gets a new number for its own pixels and carries the charges of its shared Rasterize
    /// images and nested tiles.
    /// A draw that `depends_on_left` pixels gets a number even when it plans none of its own.
    /// `other` is the charge of the kept tile in the other opacity mode. The tile and images of a
    /// coverage draw stand for those of that live tile. In this pass, those of a live draw that repeat
    /// the coverage tile's stand for the same live draws. What the pass has already drawn in this mode
    /// for a live draw does not stand for it again.
    /// The nested repeats affect only draws the enclosing pass does not already hold.
    pub(crate) fn charge_tile_draw(
        &mut self,
        drawn: BandPixels,
        tile: TileId,
        depends_on_left: bool,
        other: Option<&BandPixels>,
        repeats: &BTreeSet<u64>,
    ) -> BandPixels {
        let (pixels, repeated) = (drawn.own, drawn.repeated);
        let mut charge = BandPixels { own: 0, repeated: 0, ..drawn };
        if pixels > 0 || repeated > 0 || depends_on_left {
            charge.shared.insert(next_draw(), SharedCharge { pixels, repeated, tile: Some(tile), ..Default::default() });
        }
        let pass = &self.band_pixels;
        let standing = other.map(|other| {
            let counts = |n, o: &SharedCharge| tile.coverage || pass.counts_live_draw(n, o);
            charge.standing_for_some(other, |c, (n, o)| pass.can_stand_for(c, (n, o), tile.coverage) && counts(n, o))
        });
        let drawn = standing.as_ref().unwrap_or(&charge);
        self.band_pixels.add(drawn, repeats);
        add_shared(&mut self.band_shared, &drawn.shared);
        if tile.coverage {
            return standing.unwrap_or(charge);
        }
        // Other passes that reuse a kept live tile draw it, and the live draws inside it, for itself.
        for c in charge.shared.values_mut().filter(|c| c.tile.is_some_and(|tile| !tile.coverage)) {
            c.live = None;
        }
        charge
    }

    /// Convert the own pixels of a recorded draw of Rasterize image `image` into a shared charge without
    /// charging them twice, and return the charge with the number of the draw: `freed`'s when it was
    /// charged before.
    pub(super) fn share_recorded_draw(&mut self, drawn: BandPixels, image: TileId, freed: Option<(u64, SharedCharge)>) -> (BandPixels, Option<u64>) {
        self.band_pixels.own = self.band_pixels.own.saturating_sub(drawn.own);
        self.band_pixels.repeated = self.band_pixels.repeated.saturating_sub(drawn.repeated);
        let (pixels, repeated) = (drawn.own, drawn.repeated);
        let numbered = freed.or_else(|| (pixels > 0 || repeated > 0).then(|| (next_draw(), SharedCharge::default())));
        let mut charge = BandPixels { own: 0, repeated: 0, ..drawn };
        if let Some((draw, held)) = numbered {
            let (pixels, repeated) = (held.pixels.max(pixels), held.repeated.max(repeated));
            let held = SharedCharge { pixels, repeated, tile: Some(image), image: true, ..held };
            charge.shared.insert(draw, held);
            self.band_pixels.add(&charge, &BTreeSet::new());
            // What the image repeats in this pass is not part of the record.
            charge.shared.insert(draw, SharedCharge { repeats: false, live: None, ..held });
            add_shared(&mut self.band_shared, &charge.shared);
        } else {
            self.replay_band_pixels(&charge);
        }
        (charge, numbered.map(|(draw, _)| draw))
    }

    /// Free the pixels that this pass charged for shared draw `draw`, to draw it again.
    pub(super) fn take_shared_draw(&mut self, draw: u64) -> (u64, SharedCharge) {
        (draw, self.band_pixels.shared.remove(&draw).unwrap_or_default())
    }

    /// Charge the pixels again that [`Self::take_shared_draw`] freed.
    pub(super) fn restore_shared_draw(&mut self, (draw, charge): (u64, SharedCharge)) {
        if charge.pixels > 0 || charge.repeated > 0 {
            self.band_pixels.shared.insert(draw, charge);
        }
    }
}

#[cfg(test)]
#[test]
fn replay_keeps_shared_charges_until_they_change() {
    let mut renderer = Renderer::new();
    let mut charge = BandPixels::default();
    charge.shared.insert(1, SharedCharge { pixels: 10, ..Default::default() });
    renderer.replay_band_pixels(&charge);
    let pixels = renderer.band_pixels.clone();
    let shared = renderer.band_shared.clone();

    let ((), _) = renderer.record_band_pixels(|renderer| renderer.replay_band_pixels(&charge));
    assert!(Arc::ptr_eq(&renderer.band_pixels.shared.0, &pixels.shared.0));
    assert!(Arc::ptr_eq(&renderer.band_shared.0, &shared.0));

    charge.shared.insert(1, SharedCharge { pixels: 10, paired: BitmapPasses::Inks as u8, ..Default::default() });
    renderer.replay_band_pixels(&charge);
    assert_eq!(renderer.band_pixels.shared[&1].paired, BitmapPasses::Inks as u8);
    assert_eq!(renderer.band_shared[&1].paired, BitmapPasses::Inks as u8);
    assert_eq!(pixels.shared[&1].paired, 0);
    assert_eq!(shared[&1].paired, 0);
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
    /// How many effects [`last_from_whole_color`] has read on this thread.
    pub(crate) static WHOLE_COLOR_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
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

/// Does one of `fx` read the bounds of what the content paints ([`super::entries::Content::bounds`]):
/// Rasterize, whose image is made over them, or De-Interlace, whose picture ends at them?
pub(super) fn reads_bounds(fx: &[RasterFx]) -> bool {
    fx.iter().any(|fx| matches!(fx, RasterFx::Rasterize(_) | RasterFx::Pixel(PixelFx::DeInterlace { .. })))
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
/// filters except Water Paper, which keeps the art's colors, Neon Glow, Colored Pencil,
/// which draws on gray paper, Glowing Edges and Smart Blur's Edge Only mode, which draw bright
/// lines on black, and Cutout, which cuts one set of shapes by tone. On each ink plane alone they
/// would take the ink the plane lacks for white and paint the finished picture once per plane, and
/// Cutout would cut other shapes on each.
pub(super) fn redraws_tones(fx: &PixelFx) -> bool {
    matches!(
        fx,
        PixelFx::BasRelief { .. }
            | PixelFx::ChalkCharcoal { .. }
            | PixelFx::Charcoal { .. }
            | PixelFx::Chrome { .. }
            | PixelFx::ColoredPencil { .. }
            | PixelFx::ConteCrayon { .. }
            | PixelFx::Cutout { .. }
            | PixelFx::GraphicPen { .. }
            | PixelFx::HalftonePattern { .. }
            | PixelFx::NotePaper { .. }
            | PixelFx::Photocopy { .. }
            | PixelFx::Plaster { .. }
            | PixelFx::Reticulation { .. }
            | PixelFx::Stamp { .. }
            | PixelFx::TornEdges { .. }
            | PixelFx::NeonGlow { .. }
            | PixelFx::GlowingEdges { .. }
            | PixelFx::SmartBlur { mode: SmartBlurMode::EdgeOnly, .. }
    )
}

/// Whether a visible effect among those of `effects` that [`Renderer::raster_fx`] draws reads the
/// art's whole color ([`reads_whole_color`]), so that Separations Preview gives it the art in its
/// own colors and shows the finished pixels on the visible plates.
pub(crate) fn draws_from_whole_color(effects: &[vectorcraft_doc::Effect]) -> bool {
    last_from_whole_color(effects).is_some()
}

/// The place in `effects` of the last visible effect that reads the art's whole color, of those
/// [`Renderer::raster_fx`] draws (of the Rasterize effects, the last [`MAX_RASTERIZE`]). Reads each
/// effect at most once.
fn last_from_whole_color(effects: &[vectorcraft_doc::Effect]) -> Option<usize> {
    let mut rasterized = 0;
    effects.iter().enumerate().rev().filter(|(_, e)| e.visible).find_map(|(at, e)| {
        let rasterize = e.id == crate::effects::RASTERIZE;
        let drawn = if rasterize { rasterized < MAX_RASTERIZE } else { crate::effects::PIXEL_EFFECTS.contains(&e.id.as_str()) };
        if !drawn {
            return None;
        }
        #[cfg(test)]
        WHOLE_COLOR_READS.with(|n| n.set(n.get() + 1));
        // The effects around this one can move and scale it, never change what it reads.
        crate::effects::raster_effects(std::slice::from_ref(e))
            .iter()
            .any(|fx| match fx {
                RasterFx::Rasterize(r) => {
                    rasterized += 1;
                    transparent_bitmap(r)
                }
                RasterFx::Pixel(p) => redraws_tones(p),
                _ => false,
            })
            .then_some(at)
    })
}

/// Where `effects` draw from the art's own colors ([`draws_from_whole_color`]), how many of them at
/// the start of the list are drawn in those colors too, with the art: those up to the last visible
/// Rasterize that reads whole colors or has an effect after it that does, as its image holds the
/// shadows and glows before it. A Rasterize before the last [`MAX_RASTERIZE`] makes no image. The
/// other shadows and glows blend with the plates. `None` where the effects draw from the art as the
/// plates show it.
pub(crate) fn effects_in_source_colors(effects: &[vectorcraft_doc::Effect]) -> Option<usize> {
    let reads = last_from_whole_color(effects)?;
    let rasterizes = |e: &&vectorcraft_doc::Effect| e.visible && e.id == crate::effects::RASTERIZE;
    let last = effects[..=reads].iter().rposition(|e| rasterizes(&e));
    let drawn = last.filter(|at| effects[at + 1..].iter().filter(rasterizes).count() < MAX_RASTERIZE);
    Some(drawn.map_or(0, |at| at + 1))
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
/// The distance excludes pixel-size adjustments such as [`RasterFx::narrow_step_extra`]. A Drop
/// Shadow's is around the place its offset takes the content from; [`RasterFx::carries`] counts both.
pub(super) fn looks_around(fx: &RasterFx, line: f64) -> Option<f64> {
    match fx {
        // A blur's three boxes reach three σ together.
        RasterFx::Feather { radius, wide: true } => Some(3.0 * crate::effects::pixel::WIDE_FEATHER_BLUR * radius),
        RasterFx::Feather { radius: blur, .. }
        | RasterFx::GaussianBlur { radius: blur, .. }
        | RasterFx::DropShadow { blur, .. }
        | RasterFx::OuterGlow { blur, .. }
        | RasterFx::InnerGlow { blur, .. } => Some(1.5 * blur + fx.silhouette_growth(line)),
        RasterFx::Pixel(p) => p.reach(line),
        RasterFx::Rasterize(r) => Some(r.reach()),
    }
}

/// Does what `fx` draws depend on the pixels of the content before it? Not for a shadow or glow at
/// zero opacity, nor for an Inner Glow cast by the outline of paths (`from_outline`).
pub(super) fn shows_pixels(fx: &RasterFx, from_outline: bool) -> bool {
    match fx {
        RasterFx::DropShadow { opacity, .. } | RasterFx::OuterGlow { opacity, .. } => *opacity > 0.0,
        RasterFx::InnerGlow { opacity, .. } => *opacity > 0.0 && !from_outline,
        _ => true,
    }
}

/// How far (device pixels, `px` document units wide) around a view of `size` device pixels the
/// raster [`Renderer::pixel_content`] crops to it holds what `effects` look at, with raster grid
/// lines `line` apart. The margin includes two spare device pixels, and a whole pixel of the raster
/// for each step of an effect ([`RasterFx::neighbor_steps`]) narrower than that pixel. Also returns the
/// raster's maximum pixel width in device pixels (1 when no effect looks across pixels whatever
/// their size and no step is narrower than them). `None` when an effect looks anywhere in the object,
/// or when no raster within `budget` holds the pixels the effects look across.
pub(super) fn view_margin<'a>(
    effects: impl IntoIterator<Item = &'a RasterFx>,
    line: f64,
    px: f64,
    size: (f64, f64),
    budget: f64,
) -> Option<(f64, f64)> {
    let (mut margin, mut pixels) = (2.0, 0.0);
    // How far each step of each effect looks, and how much of that the margin holds, in device pixels.
    let mut steps = Vec::new();
    for fx in effects {
        let looks = looks_around(fx, line)? / px;
        margin += looks;
        pixels += fx.pixels_around();
        steps.extend(fx.neighbor_steps(line).into_iter().map(|step| (step / px, looks.min(step / px))));
    }
    let widest = |margin: f64, pixels: f64| widest_pixel((size.0 + 2.0 * margin, size.1 + 2.0 * margin), pixels, budget);
    let Some(mut wide) = widest(margin, pixels) else { return (pixels <= 0.0).then_some((margin, 1.0)) };
    // A step narrower than a pixel reads one pixel instead of its reach. Holding that pixel can make
    // the pixels wider than the next step's reach too, so the narrowest steps come first.
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (reach, held) in steps {
        if wide <= reach {
            break;
        }
        margin -= held;
        pixels += 1.0;
        wide = widest(margin, pixels)?;
    }
    if pixels <= 0.0 {
        return Some((margin, 1.0));
    }
    Some((margin + pixels * wide, wide))
}

/// The view size and the pixels that [`view_margin`] and [`split_window`] take for a raster cropped
/// to a view of `size` device pixels, within `budget` pixels. In a picture drawn in tiles of `tile`
/// pixels a side they are those of a whole tile on the grid of [`tile_scale`], so that a smaller tile
/// at the picture's edge looks as far around as the others.
pub(super) fn margin_view(tile: Option<u32>, size: (f64, f64), budget: f64) -> ((f64, f64), f64) {
    let Some(tile) = tile else { return (size, budget) };
    let side = f64::from(tile) + 2.0;
    // The coarser grid takes a pixel at each end.
    let free = (budget.sqrt() - 2.0).max(0.0);
    ((side, side), free * free)
}

/// How many device pixels wide the pixels of a raster get that covers `w` × `h` device pixels and
/// `pixels` of its own pixels around them, within `budget` pixels and [`crate::MAX_RASTER_SIDE`] a
/// side: 1 or more. `None` when the pixels around alone take up the budget or a side.
pub(super) fn widest_pixel((w, h): (f64, f64), pixels: f64, budget: f64) -> Option<f64> {
    // Two pixels to spare for the rounding of the raster's edges to whole pixels.
    let (w, h, around) = (w + 2.0, h + 2.0, 2.0 * pixels);
    let (free, free_side) = (budget - around * around, f64::from(crate::MAX_RASTER_SIDE) - around);
    if !(free > 0.0 && free_side > 0.0) {
        return None;
    }
    // The width `p` with (w + around × p) × (h + around × p) = budget × p².
    let half = 0.5 * around * (w + h);
    let p = (half + (half * half + free * w * h).sqrt()) / free;
    Some(p.max(w.max(h) / free_side).max(1.0)).filter(|p| p.is_finite())
}

/// The part of the content (document units) that the effects `after` it need to draw `visible` on
/// `grid`: what they paint into it and what they look at around that, or all of the content, which lies
/// in `whole`, when one of them looks anywhere in the object. They look along the axes of their
/// raster, which spans `turned` times as far along those of the document ([`Frame::turned`]).
pub(super) fn carried_window(visible: Rect, whole: Rect, after: &[RasterFx], grid: effects::PixelGrid, turned: f64) -> Rect {
    let window = after.iter().try_fold(visible, |w, fx| {
        let looks = fx.carries(w, grid.line).max(looks_around(fx, grid.line)?);
        let o = turned * (looks + fx.narrow_step_extra(grid) + fx.pixels_around() * grid.px);
        Some(w.inflate(o, o))
    });
    window.unwrap_or(whole)
}

/// How far (document units) around what shows the Inner Glows of `fx` read the content's alpha, with
/// device pixels `px` document units wide. 0 when they follow its outline and not what earlier effects
/// `painted`.
pub(super) fn inner_glows_look_around(painted: bool, fx: &[RasterFx], px: f64) -> f64 {
    let looks = |fx: &RasterFx| match fx {
        RasterFx::InnerGlow { opacity, blur, .. } if painted && *opacity > 0.0 => 2.0 * blur + 4.0 * px,
        _ => 0.0,
    };
    fx.iter().map(looks).fold(0.0, f64::max)
}

/// The part of the content that the effects `after` it need ([`carried_window`]) in a view of
/// `size` device pixels, those of `grid`, which shows `visible`. Their raster goes past
/// the view and holds `budget` pixels, so its pixels can be wider than the view's alone would be.
/// All of the content when no such raster holds what they look at ([`view_margin`]).
pub(super) fn split_window(
    visible: Rect,
    whole: Rect,
    after: &[RasterFx],
    grid: effects::PixelGrid,
    turned: f64,
    size: (f64, f64),
    budget: f64,
) -> Rect {
    match view_margin(after, grid.line, grid.px, size, budget) {
        Some((_, widest)) => carried_window(visible, whole, after, effects::PixelGrid { px: grid.px * widest, ..grid }, turned),
        None => whole,
    }
}

/// Bounds the longer side in pixels of the content that `taken_from` gives for a whole tile of
/// `side` pixels, with `px` document units per pixel before accounting for the view's shape.
/// The inverse view sizes the document window, and the forward view bounds the result in pixels.
pub(super) fn whole_tile_side(side: u32, px: f64, view: Affine, taken_from: impl Fn(Rect) -> Rect) -> u32 {
    let side = f64::from(side) * px * turned_by(view);
    let window = taken_from(Rect::new(0.0, 0.0, side, side));
    (turned_by(view.inverse()) * window.width().max(window.height()) / px).ceil() as u32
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
    /// The part of a pixel that its type was put on whole pixels for ([`Frame::type_phase`]): the
    /// raster is made again at another one. A raster with [`Self::pan`] draws resampled there
    /// instead, and holds the part of the last frame that drew it, as its view copy does.
    pub(super) phase: Option<[i64; 2]>,
    /// The grid that its type was drawn on, when effects clip to that type
    /// ([`super::entries::Letters::seen`]). It lies in the document, so a pan leaves it as it is.
    pub(super) drawn: Option<LettersGrid>,
    /// For a raster with [`Self::pan`], its pixels resampled to the device pixels of the last frame
    /// that drew it, the view, sampling phase and rect they were made for, and their top-left against the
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
    /// Export warnings from making the raster, replayed whenever it is drawn.
    pub(super) warnings: crate::paint::DrawWarnings,
    /// Whether a trimmed stroke fell back to keeping its lobes in the raster.
    pub(super) lobe_fallback: bool,
    /// The pattern tiles in the raster.
    pub(super) nesting: crate::pattern::Nesting,
    /// The banded request the raster was made for: a hit needs the same one.
    pub(super) band_request: Option<BandRasterRequest>,
    /// What drawing the content charged the frame's allowances: each frame that reuses the raster
    /// charges it again.
    pub(super) charge: RasterCharge,
    /// Whether an image in the content failed to draw while the raster was made: each frame that
    /// draws the raster inside opacity-mask art notes it again.
    pub(crate) image_left_out: bool,
    /// The contour gradients in the content, which each draw of this raster counts again.
    pub(super) contours: crate::contour::ContourCounts,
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

/// Draw `image` in the context of `r` as [`paint_scaled`] does, and count it.
pub(super) fn draw_scaled(r: &mut Renderer, ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, at: (f64, f64), k: f64) {
    let rect = Rect::new(0.0, 0.0, f64::from(image.width()), f64::from(image.height()));
    paint_scaled(ctx, image, at, k);
    r.count_image(ctx, scaled_place(at, k), &rect);
}

/// Where an image drawn with its top-left at `at` device pixels, `1 / k` device pixels a pixel, has its
/// pixels.
fn scaled_place(at: (f64, f64), k: f64) -> Affine {
    Affine::translate(at) * Affine::scale(1.0 / k)
}

/// Draw `image` with its top-left at `at` device pixels, `1 / k` device pixels a pixel.
pub(super) fn paint_scaled(ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, at: (f64, f64), k: f64) {
    let (w, h) = (image.width() as f64, image.height() as f64);
    ctx.set_transform(scaled_place(at, k));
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
/// size it is drawn as [`draw_scaled`] draws it. Both count it in the context of `r`.
pub(super) fn draw_placed(r: &mut Renderer, ctx: &mut RenderContext, image: std::sync::Arc<vello_cpu::Pixmap>, xf: Affine) {
    let [a, b, c, d, e, f] = xf.as_coeffs();
    let near = |v: f64, to: f64| (v - to).abs() < 1e-6;
    if near(a, 1.0) && near(b, 0.0) && near(c, 0.0) && near(d, 1.0) && near(e, e.round()) && near(f, f.round()) {
        return draw_scaled(r, ctx, image, (e.round(), f.round()), 1.0);
    }
    let rect = Rect::new(0.0, 0.0, f64::from(image.width()), f64::from(image.height()));
    ctx.set_transform(xf);
    let sampler = peniko::ImageSampler { quality: peniko::ImageQuality::Medium, ..Default::default() };
    ctx.reset_paint_transform();
    ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(image), sampler });
    ctx.fill_rect(&rect);
    ctx.set_transform(Affine::IDENTITY);
    r.count_image(ctx, xf, &rect);
}
