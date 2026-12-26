//! What drawing content charges to a frame's symbol and Rasterize band allowances, as the rasters
//! kept of the content charge it again when they are reused.
//!
//! A frame draws symbol instances and Rasterize bands while its allowances have room, in drawing
//! order. A reused raster charges what drawing its content charged, so the art after it finds the
//! same room whether the raster was made in this frame or kept from an earlier one. The rasters
//! hold no image-stack work: images are stacked only outside art with effects
//! ([`Renderer::stack_of`]).

use std::borrow::Cow;

use vectorcraft_doc::MAX_SYMBOL_NODES;

use super::Renderer;
use super::entries::{Content, Kept, KeptBands, KeptMode};
use super::pixels::DrawWork;
use super::raster::{BandPixels, BandRecord, TileId};

#[cfg(test)]
mod tests;

/// Frame charges for the current symbol instance's raster effects.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RepeatCharge {
    /// The most nested objects drawn in one draw that shares the instance's frame charge.
    pub(super) most: u64,
    /// The frame charges for draws that do not fit in the repeat allowance.
    pub(super) past_limit: u64,
}

impl RepeatCharge {
    pub(super) fn max(self, other: Self) -> Self {
        Self { most: self.most.max(other.most), past_limit: self.past_limit.max(other.past_limit) }
    }
}

/// Symbol totals charged to a frame's allowances. Band pixels are charged as [`BandPixels`], which
/// count each shared draw once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkCounts {
    /// [`Renderer::symbol_nodes`].
    symbols: u64,
    /// [`Renderer::band_extra_symbol_nodes`].
    band_symbols: u64,
    /// [`Renderer::repeat_symbol_nodes`].
    repeat_symbols: u64,
}

impl WorkCounts {
    fn zip(self, other: Self, f: impl Fn(u64, u64) -> u64) -> Self {
        Self {
            symbols: f(self.symbols, other.symbols),
            band_symbols: f(self.band_symbols, other.band_symbols),
            repeat_symbols: f(self.repeat_symbols, other.repeat_symbols),
        }
    }

    fn plus(self, other: Self) -> Self {
        self.zip(other, u64::saturating_add)
    }

    fn since(self, start: Self) -> Self {
        self.zip(start, u64::saturating_sub)
    }

    fn max(self, other: Self) -> Self {
        self.zip(other, u64::max)
    }
}

/// What the content being measured asked of the allowances so far.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WorkAsked {
    /// The highest totals an admitted draw needed room for.
    most: WorkCounts,
    /// Whether a symbol was left out for lack of room, or a repeated draw was charged to the frame for
    /// lack of room among the repeats ([`Renderer::hold_symbol_repeat`]): what the content draws and
    /// charges then depends on the totals it starts from.
    left_out: bool,
}

/// The symbols that drawing some content charged.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RasterWork {
    /// The totals before the content drew.
    start: WorkCounts,
    /// How far the content raised them.
    spent: WorkCounts,
    /// The room past `start` that all of its admitted draws need.
    most: WorkCounts,
    /// [`WorkAsked::left_out`].
    left_out: bool,
}

impl RasterWork {
    fn is_empty(&self) -> bool {
        !self.left_out && self.spent == WorkCounts::default() && self.most == WorkCounts::default()
    }

    /// Whether drawing the content from the totals `now` admits the same symbols.
    fn repeats_at(&self, now: WorkCounts) -> bool {
        if self.left_out && self.start != now {
            return false;
        }
        // Content that asked nothing of an allowance draws whatever is left of it.
        let fits = |most: u64, now: u64| most == 0 || now.saturating_add(most) <= MAX_SYMBOL_NODES;
        fits(self.most.symbols, now.symbols) && fits(self.most.band_symbols, now.band_symbols) && fits(self.most.repeat_symbols, now.repeat_symbols)
    }
}

/// The charge of a [`Kept`] image in the draw it is kept for.
#[derive(Clone, Copy, Debug)]
pub(super) struct ImageCharge {
    /// The totals its content drew from.
    start: WorkCounts,
    /// [`RasterWork::left_out`].
    left_out: bool,
    /// Whether the image is on its own grid, which the placements of a path's image share.
    pub(super) grid: bool,
    /// The number of its shared draw in [`BandPixels`], when it plans Rasterize bands.
    band_draw: Option<u64>,
}

/// The charges of the images that a content's draws keep, by image and [`KeptMode`].
type KeptCharges = [Option<ImageCharge>; 6];

/// Whether draws that find the images charged as `a` and as `b` charge and show the same.
fn same_charges(a: &KeptCharges, b: &KeptCharges) -> bool {
    a.iter().zip(b).all(|pair| match pair {
        (None, None) => true,
        (Some(a), Some(b)) => a.left_out == b.left_out && (!a.left_out || a.start == b.start),
        _ => false,
    })
}

impl Content<'_> {
    /// The charges of the images its draws keep ([`Content::kept`], [`Content::split`]).
    fn kept_charges(&self) -> KeptCharges {
        let of = |kept: Option<&Kept>| KeptMode::ALL.map(|mode| kept.and_then(|k| k.charge(mode).get()));
        let ([a, b, c], [d, e, f]) = (of(self.kept), of(self.split));
        [a, b, c, d, e, f]
    }

    fn set_kept_charges(&self, charges: &KeptCharges) {
        for (kept, charges) in [self.kept, self.split].into_iter().zip(charges.chunks(KeptMode::ALL.len())) {
            let Some(kept) = kept else { continue };
            for (mode, charge) in KeptMode::ALL.into_iter().zip(charges) {
                kept.charge(mode).set(*charge);
            }
        }
    }
}

/// What making a raster charged, kept with it ([`super::PixelEntry`], [`super::ShadowEntry`]).
#[derive(Clone)]
pub(super) struct RasterCharge {
    work: RasterWork,
    /// Source pixels planned for Rasterize bands, with every shared draw the raster holds.
    bands: BandPixels,
    /// The content's [`Kept`] images charged before and after the raster was made.
    before: KeptCharges,
    after: KeptCharges,
}

/// The frame's totals and the charged [`Kept`] images a kept raster is checked against.
pub(super) struct WorkState {
    now: WorkCounts,
    bands: BandPixels,
    charges: KeptCharges,
}

impl RasterCharge {
    /// Whether making the raster again in a frame at `state` charges and shows the same.
    pub(super) fn repeats_in(&self, state: &WorkState) -> bool {
        self.work.repeats_at(state.now) && same_charges(&self.before, &state.charges) && state.bands.admits(&self.bands_in(&state.charges))
    }

    /// The band pixels of the raster where its content's images are charged as `charges`: an image
    /// charged already keeps the number it was charged under.
    fn bands_in(&self, charges: &KeptCharges) -> Cow<'_, BandPixels> {
        let mut bands = Cow::Borrowed(&self.bands);
        for (image, charged) in self.after.iter().zip(charges) {
            if let (Some(image), Some(charged)) = (image, charged)
                && let (Some(from), Some(to)) = (image.band_draw, charged.band_draw)
                && from != to
            {
                bands.to_mut().renumber(from, to);
            }
        }
        bands
    }

    /// The frame's symbol totals the content drew from when it left out a symbol for lack of room, or
    /// charged a repeated draw to the frame ([`WorkAsked::left_out`]).
    pub(super) fn left_out_at(&self) -> Option<(u64, u64, u64)> {
        let WorkCounts { symbols, band_symbols, repeat_symbols } = self.work.start;
        self.work.left_out.then_some((symbols, band_symbols, repeat_symbols))
    }
}

/// A shadow or glow whose silhouette left out a symbol: its place among those made before the one
/// it is drawn into, and [`RasterCharge::left_out_at`], which decide the symbols it shows.
pub(super) type ShortShadow = (usize, (u64, u64, u64));

/// Work being measured: the totals and the charged images it starts from, and what the content
/// around it asked.
pub(super) struct Measure {
    now: WorkCounts,
    charges: KeptCharges,
    outer: WorkAsked,
    bands: BandRecord,
}

impl Renderer {
    fn work_counts(&self) -> WorkCounts {
        WorkCounts { symbols: self.symbol_nodes, band_symbols: self.band_extra_symbol_nodes, repeat_symbols: self.repeat_symbol_nodes }
    }

    fn set_work_counts(&mut self, counts: WorkCounts) {
        (self.symbol_nodes, self.band_extra_symbol_nodes) = (counts.symbols, counts.band_symbols);
        self.repeat_symbol_nodes = counts.repeat_symbols;
    }

    /// Whether a repeated draw fits in the repeat allowance or can charge the frame instead.
    pub(super) fn has_room_for_symbol_repeat(&self, own: u64) -> bool {
        self.repeat_symbol_nodes.saturating_add(own).saturating_add(self.repeat_charge.most) <= MAX_SYMBOL_NODES
            || self.symbol_nodes.saturating_add(own) <= MAX_SYMBOL_NODES
    }

    /// Check room for the instance and its expected nested objects, and count the instance's own
    /// objects now. The nested objects are counted as drawn. Return false if the draw needs to
    /// charge the frame instead.
    pub(super) fn hold_symbol_repeat(&mut self, own: u64, most: u64) -> bool {
        let total = self.repeat_symbol_nodes.saturating_add(own).saturating_add(most);
        if total > MAX_SYMBOL_NODES {
            self.work_asked.left_out = true;
            return false;
        }
        self.work_asked.most = self.work_asked.most.max(WorkCounts { repeat_symbols: total, ..Default::default() });
        self.repeat_symbol_nodes = self.repeat_symbol_nodes.saturating_add(own);
        true
    }

    /// Notes that symbol art was admitted with room for `most` objects past the frame's total,
    /// before it is charged.
    pub(crate) fn note_symbols_admitted(&mut self, most: u64) {
        let asked = WorkCounts { symbols: self.symbol_nodes.saturating_add(most), ..Default::default() };
        self.work_asked.most = self.work_asked.most.max(asked);
    }

    /// Notes that symbol art was left out for lack of room: a Rasterize band that needs it is
    /// discarded.
    pub(crate) fn note_symbol_left_out(&mut self) {
        self.work_asked.left_out = true;
        self.rasterize_band = self.rasterize_band.map(|_| crate::RasterizeBand::WorkDenied);
    }

    /// Notes that Rasterize bands were admitted with `symbols` as the frame's total of repeated
    /// symbol objects.
    pub(super) fn note_bands_admitted(&mut self, symbols: u64) {
        let asked = WorkCounts { band_symbols: symbols, ..Default::default() };
        self.work_asked.most = self.work_asked.most.max(asked);
    }

    /// What a kept raster of `content` is checked against.
    pub(super) fn work_state(&self, content: &Content) -> WorkState {
        WorkState { now: self.work_counts(), bands: self.band_pixels.clone(), charges: content.kept_charges() }
    }

    /// Start measuring what making a raster of `content` charges.
    pub(super) fn start_raster_work(&mut self, content: &Content) -> Measure {
        let now = self.work_counts();
        let outer = std::mem::replace(&mut self.work_asked, WorkAsked { most: now, left_out: false });
        Measure { now, charges: content.kept_charges(), outer, bands: self.start_band_record() }
    }

    /// What making a raster of `content` charged since `measure`.
    pub(super) fn end_raster_work(&mut self, content: &Content, measure: Measure) -> RasterCharge {
        let bands = self.end_band_record(measure.bands);
        let work = self.end_work(measure.now, measure.outer);
        RasterCharge { work, bands, before: measure.charges, after: content.kept_charges() }
    }

    /// What was charged since the totals `start`. The content around it, which asked `outer`
    /// before, asked for that too.
    fn end_work(&mut self, start: WorkCounts, outer: WorkAsked) -> RasterWork {
        let asked = self.work_asked;
        self.work_asked = WorkAsked { most: outer.most.max(asked.most), left_out: outer.left_out || asked.left_out };
        RasterWork { start, spent: self.work_counts().since(start), most: asked.most.since(start), left_out: asked.left_out }
    }

    /// Take back what a drawing of `content` that made no raster charged. Only frames rendered while
    /// interacting do this, and they plan no Rasterize bands ([`super::raster::draws_in_bands`]).
    pub(super) fn undo_raster_work(&mut self, content: &Content, charge: &RasterCharge) {
        self.set_work_counts(charge.work.start);
        content.set_kept_charges(&charge.before);
    }

    /// Charge a reused raster of `content` as making it did.
    pub(super) fn repeat_raster_work(&mut self, content: &Content, charge: &RasterCharge) {
        let now = self.work_counts();
        self.repeat_work(&charge.work);
        let mut charges = content.kept_charges();
        self.replay_band_pixels(&charge.bands_in(&charges));
        // The images it charged start as far into this frame's draw as they did into that one, or as
        // far before the raster ([`Self::charge_with_last_draw`]).
        for (slot, image) in charges.iter_mut().zip(&charge.after) {
            if slot.is_none()
                && let Some(image) = image
            {
                *slot = Some(ImageCharge { start: now.plus(image.start).since(charge.work.start), ..*image });
            }
        }
        content.set_kept_charges(&charges);
    }

    fn repeat_work(&mut self, work: &RasterWork) {
        let now = self.work_counts();
        self.work_asked = WorkAsked { most: self.work_asked.most.max(now.plus(work.most)), left_out: self.work_asked.left_out || work.left_out };
        self.set_work_counts(now.plus(work.spent));
    }

    /// Draw the source of the image `kept` holds, charged once in the draw it is kept for. A
    /// reused raster can have charged it already: it then draws from the totals it was charged at,
    /// and charges nothing more. The placements that share `kept` each draw and charge an image
    /// that it doesn't hold. `image` names the object whose image it is, in any [`KeptMode`].
    pub(super) fn charge_image_once<T>(&mut self, kept: Option<&Kept>, mode: KeptMode, image: TileId, draw: impl FnOnce(&mut Self) -> T) -> T {
        let Some(kept) = kept.filter(|k| k.image(mode).borrow().is_none()) else { return draw(self) };
        let now = self.work_counts();
        let charged = kept.charge(mode).get();
        let start = charged.map_or(now, |c| c.start);
        self.set_work_counts(start);
        let outer = std::mem::replace(&mut self.work_asked, WorkAsked { most: start, left_out: false });
        // The bands charged already are free while the image is drawn, and charged again under the same number.
        let freed = charged.and_then(|c| c.band_draw).map(|draw| self.take_shared_draw(draw));
        let record = self.start_band_record();
        let moved = self.stats.moved;
        let out = draw(self);
        kept.moved(mode).set(self.stats.moved > moved);
        let drawn = self.end_band_record(record);
        let work = self.end_work(start, outer);
        if !kept.shared || kept.image(mode).borrow().is_some() {
            let (pixels, band_draw) = self.share_recorded_draw(drawn, image, freed);
            *kept.bands(mode).borrow_mut() = KeptBands { pixels, draw: band_draw };
            kept.work(mode).set(work);
            let charge = match charged {
                Some(charge) => Some(ImageCharge { band_draw, ..charge }),
                None => (!work.is_empty() || band_draw.is_some()).then(|| ImageCharge {
                    start,
                    left_out: work.left_out,
                    grid: kept.holds_grid(mode),
                    band_draw,
                }),
            };
            kept.charge(mode).set(charge);
        } else if let Some(freed) = freed {
            self.restore_shared_draw(freed);
        }
        if charged.is_some() {
            self.set_work_counts(now);
        }
        out
    }

    /// Draw `content` in `opts` again with `draw`, from the totals its image was charged at when it
    /// keeps one, or when the last draw reused that of a split ([`Content::split`]), else from those in
    /// `before`. The two draws are charged as one, at the larger symbol totals and with the band
    /// pixels of the first.
    pub(super) fn charge_with_last_draw<T>(
        &mut self,
        content: &Content,
        opts: &crate::RenderOptions,
        before: &DrawWork,
        draw: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let (last, drawn) = (self.draw_work(), self.work_counts());
        self.set_draw_work(before);
        let mode = KeptMode::of(opts);
        // The last draw charged nothing when a shadow had charged the image of a split already. When
        // it did charge, it made that image or one in other colors, from the totals in `before`.
        let split = content.split.filter(|_| drawn == self.work_counts());
        if let Some(charge) = [content.kept, split].into_iter().flatten().find_map(|k| k.charge(mode).get()) {
            self.set_work_counts(charge.start);
        }
        let out = draw(self);
        let last = last.with_most_work(&self.draw_work());
        self.set_draw_work(&last);
        out
    }

    /// Charge a reuse of the image `kept` holds. Its symbols are charged when the draw that made it
    /// was taken back ([`Self::undo_raster_work`]). Its band pixels are charged once in each pass and
    /// recorded in every draw that holds the image. A draw of an image made from moved rasters counts
    /// as moved.
    pub(super) fn charge_kept_image(&mut self, kept: &Kept, mode: KeptMode) {
        self.stats.moved += usize::from(kept.moved(mode).get());
        let KeptBands { mut pixels, draw: band_draw } = kept.bands(mode).borrow().clone();
        let charge = kept.charge(mode);
        if let Some(charged) = charge.get() {
            if let (Some(from), Some(to)) = (band_draw, charged.band_draw)
                && from != to
            {
                pixels.renumber(from, to);
            }
        } else {
            let work = kept.work(mode).get();
            if !work.is_empty() || band_draw.is_some() {
                let grid = kept.holds_grid(mode);
                charge.set(Some(ImageCharge { start: self.work_counts(), left_out: work.left_out, grid, band_draw }));
                self.repeat_work(&work);
            }
        }
        self.replay_band_pixels(&pixels);
    }
}
