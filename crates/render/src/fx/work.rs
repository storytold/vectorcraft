//! What drawing content charges to a frame's symbol and Rasterize band allowances, as the rasters
//! kept of the content charge it again when they are reused.
//!
//! A frame draws symbol instances and Rasterize bands while its allowances have room, in drawing
//! order. A reused raster charges what drawing its content charged, so the art after it finds the
//! same room whether the raster was made in this frame or kept from an earlier one. The rasters
//! hold no image-stack work: images are stacked only outside art with effects
//! ([`Renderer::stack_of`]).

use vectorcraft_doc::MAX_SYMBOL_NODES;

use super::Renderer;
use super::entries::{Content, Kept};
use super::raster::frame_banded_pixel_budget;

#[cfg(test)]
mod tests;

/// Totals charged to a frame's allowances.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkCounts {
    /// [`Renderer::symbol_nodes`].
    symbols: u64,
    /// [`Renderer::band_extra_symbol_nodes`].
    band_symbols: u64,
    /// [`Renderer::banded_pixels`].
    band_pixels: u64,
}

impl WorkCounts {
    fn zip(self, other: Self, f: impl Fn(u64, u64) -> u64) -> Self {
        Self {
            symbols: f(self.symbols, other.symbols),
            band_symbols: f(self.band_symbols, other.band_symbols),
            band_pixels: f(self.band_pixels, other.band_pixels),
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

    fn same_symbols(self, other: Self) -> bool {
        (self.symbols, self.band_symbols) == (other.symbols, other.band_symbols)
    }
}

/// What the content being measured asked of the allowances so far.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WorkAsked {
    /// The highest totals an admitted draw needed room for.
    most: WorkCounts,
    /// Whether a symbol was left out for lack of room.
    left_out: bool,
}

/// What drawing some content charged.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RasterWork {
    /// The totals before the content drew.
    start: WorkCounts,
    /// How far the content raised them.
    spent: WorkCounts,
    /// The room past `start` that all of its admitted draws need.
    most: WorkCounts,
    /// Whether it left out a symbol for lack of room.
    left_out: bool,
}

impl RasterWork {
    fn is_empty(&self) -> bool {
        !self.left_out && self.spent == WorkCounts::default() && self.most == WorkCounts::default()
    }

    /// Whether drawing the content from the totals `now` admits the same symbols and bands.
    fn repeats_at(&self, now: WorkCounts) -> bool {
        if self.left_out && !self.start.same_symbols(now) {
            return false;
        }
        // Content that asked nothing of an allowance draws whatever is left of it.
        let fits = |most: u64, now: u64, limit: u64| most == 0 || now.saturating_add(most) <= limit;
        fits(self.most.symbols, now.symbols, MAX_SYMBOL_NODES)
            && fits(self.most.band_symbols, now.band_symbols, MAX_SYMBOL_NODES)
            && fits(self.most.band_pixels, now.band_pixels, frame_banded_pixel_budget())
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
}

/// The charges of the images that a content's draws keep, by image and opacity mode.
type KeptCharges = [Option<ImageCharge>; 4];

/// Whether draws that find the images charged as `a` and as `b` charge and show the same.
fn same_charges(a: &KeptCharges, b: &KeptCharges) -> bool {
    a.iter().zip(b).all(|pair| match pair {
        (None, None) => true,
        (Some(a), Some(b)) => a.left_out == b.left_out && (!a.left_out || a.start.same_symbols(b.start)),
        _ => false,
    })
}

impl Content<'_> {
    /// The charges of the images its draws keep ([`Content::kept`], [`Content::split`]).
    fn kept_charges(&self) -> KeptCharges {
        let of = |kept: Option<&Kept>, mode| kept.and_then(|k| k.charge(mode).get());
        [of(self.kept, false), of(self.kept, true), of(self.split, false), of(self.split, true)]
    }

    fn set_kept_charges(&self, charges: &KeptCharges) {
        for (i, charge) in charges.iter().enumerate() {
            if let Some(kept) = if i < 2 { self.kept } else { self.split } {
                kept.charge(i % 2 == 1).set(*charge);
            }
        }
    }
}

/// What making a raster charged, kept with it ([`super::PixelEntry`], [`super::ShadowEntry`]).
#[derive(Clone, Copy, Debug)]
pub(super) struct RasterCharge {
    work: RasterWork,
    /// The content's [`Kept`] images charged before and after the raster was made.
    before: KeptCharges,
    after: KeptCharges,
}

/// The frame's totals and the charged [`Kept`] images a kept raster is checked against.
pub(super) struct WorkState {
    now: WorkCounts,
    charges: KeptCharges,
}

impl RasterCharge {
    /// Whether making the raster again in a frame at `state` charges and shows the same.
    pub(super) fn repeats_in(&self, state: &WorkState) -> bool {
        self.work.repeats_at(state.now) && same_charges(&self.before, &state.charges)
    }

    /// The frame's symbol totals the content drew from when it left out a symbol for lack of room.
    pub(super) fn left_out_at(&self) -> Option<(u64, u64)> {
        self.work.left_out.then_some((self.work.start.symbols, self.work.start.band_symbols))
    }
}

/// A shadow or glow whose silhouette left out a symbol: its place among those made before the one
/// it is drawn into, and [`RasterCharge::left_out_at`], which decide the symbols it shows.
pub(super) type ShortShadow = (usize, (u64, u64));

/// Work being measured: the totals and the charged images it starts from, and what the content
/// around it asked.
pub(super) struct Measure {
    state: WorkState,
    outer: WorkAsked,
}

impl Renderer {
    fn work_counts(&self) -> WorkCounts {
        WorkCounts { symbols: self.symbol_nodes, band_symbols: self.band_extra_symbol_nodes, band_pixels: self.banded_pixels }
    }

    fn set_work_counts(&mut self, counts: WorkCounts) {
        (self.symbol_nodes, self.band_extra_symbol_nodes, self.banded_pixels) = (counts.symbols, counts.band_symbols, counts.band_pixels);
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
    /// symbol objects, and with its band pixels as they are now.
    pub(super) fn note_bands_admitted(&mut self, symbols: u64) {
        let asked = WorkCounts { band_symbols: symbols, band_pixels: self.banded_pixels, ..Default::default() };
        self.work_asked.most = self.work_asked.most.max(asked);
    }

    /// What a kept raster of `content` is checked against.
    pub(super) fn work_state(&self, content: &Content) -> WorkState {
        WorkState { now: self.work_counts(), charges: content.kept_charges() }
    }

    /// Start measuring what making a raster of `content` charges.
    pub(super) fn start_raster_work(&mut self, content: &Content) -> Measure {
        let state = self.work_state(content);
        let outer = std::mem::replace(&mut self.work_asked, WorkAsked { most: state.now, left_out: false });
        Measure { state, outer }
    }

    /// What making a raster of `content` charged since `measure`.
    pub(super) fn end_raster_work(&mut self, content: &Content, measure: Measure) -> RasterCharge {
        let work = self.end_work(measure.state.now, measure.outer);
        RasterCharge { work, before: measure.state.charges, after: content.kept_charges() }
    }

    /// What was charged since the totals `start`. The content around it, which asked `outer`
    /// before, asked for that too.
    fn end_work(&mut self, start: WorkCounts, outer: WorkAsked) -> RasterWork {
        let asked = self.work_asked;
        self.work_asked = WorkAsked { most: outer.most.max(asked.most), left_out: outer.left_out || asked.left_out };
        RasterWork { start, spent: self.work_counts().since(start), most: asked.most.since(start), left_out: asked.left_out }
    }

    /// Take back what a drawing of `content` that made no raster charged.
    pub(super) fn undo_raster_work(&mut self, content: &Content, charge: &RasterCharge) {
        self.set_work_counts(charge.work.start);
        content.set_kept_charges(&charge.before);
    }

    /// Charge a reused raster of `content` as making it did.
    pub(super) fn repeat_raster_work(&mut self, content: &Content, charge: &RasterCharge) {
        let now = self.work_counts();
        self.repeat_work(&charge.work);
        // The images it charged start as far into this frame's draw as they did into that one.
        let mut charges = content.kept_charges();
        for (slot, image) in charges.iter_mut().zip(&charge.after) {
            if slot.is_none()
                && let Some(image) = image
            {
                *slot = Some(ImageCharge { start: now.plus(image.start.since(charge.work.start)), ..*image });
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
    /// that it doesn't hold.
    pub(super) fn charge_image_once<T>(&mut self, kept: Option<&Kept>, coverage_opacity: bool, draw: impl FnOnce(&mut Self) -> T) -> T {
        let Some(kept) = kept.filter(|k| k.image(coverage_opacity).borrow().is_none()) else { return draw(self) };
        let now = self.work_counts();
        let charged = kept.charge(coverage_opacity).get();
        let start = charged.map_or(now, |c| c.start);
        self.set_work_counts(start);
        let outer = std::mem::replace(&mut self.work_asked, WorkAsked { most: start, left_out: false });
        let out = draw(self);
        let work = self.end_work(start, outer);
        if !kept.shared || kept.image(coverage_opacity).borrow().is_some() {
            kept.work(coverage_opacity).set(work);
            if charged.is_none() && !work.is_empty() {
                let grid = kept.holds_grid(coverage_opacity);
                kept.charge(coverage_opacity).set(Some(ImageCharge { start, left_out: work.left_out, grid }));
            }
        }
        if charged.is_some() {
            self.set_work_counts(now);
        }
        out
    }

    /// Charge the image `kept` holds when the draw that made it was taken back
    /// ([`Self::undo_raster_work`]).
    pub(super) fn charge_kept_image(&mut self, kept: &Kept, coverage_opacity: bool) {
        let work = kept.work(coverage_opacity).get();
        if kept.charge(coverage_opacity).get().is_none() && !work.is_empty() {
            let grid = kept.holds_grid(coverage_opacity);
            kept.charge(coverage_opacity).set(Some(ImageCharge { start: self.work_counts(), left_out: work.left_out, grid }));
            self.repeat_work(&work);
        }
    }
}
