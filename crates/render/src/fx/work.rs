//! What drawing content charges to a frame's symbol, made art and Rasterize band allowances, as the
//! rasters kept of the content charge it again when they are reused.
//!
//! A frame draws symbol instances, made art ([`MadeArt`]) and Rasterize bands while its allowances
//! have room, in drawing order. A reused raster charges what drawing its content charged, so the art after it finds the
//! same room whether the raster was made in this frame or kept from an earlier one. The rasters
//! hold no image-stack work: images are stacked only outside art with effects
//! ([`Renderer::stack_of`]).

use std::borrow::Cow;

use vectorcraft_doc::MAX_SYMBOL_NODES;

use super::Renderer;
use super::entries::{Content, Kept, KeptBands, KeptMode};
use super::pixels::DrawWork;
use super::raster::{BandPixels, BandRecord, TileId};
use super::renderer::SymbolRepeats;
use crate::made_art::MadeArt;
use crate::placed_document::{Expansions, PlacementCharge};

#[cfg(test)]
mod tests;

/// How many objects with shadows or glows, one in another or in the art of a symbol that another one
/// shows, each charge the symbols in them once ([`Renderer::repeat_levels`]). The ones nested deeper
/// charge the frame for every draw. Each level can take one draw past the repeat allowance, so this
/// bounds the symbol objects that one pass over the art counts.
pub(super) const MAX_REPEAT_LEVELS: usize = 4;

/// Frame charges for the raster effects of the object being drawn.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RepeatCharge {
    /// The most symbol objects drawn in one draw that shares the object's frame charge.
    pub(super) most: u64,
    /// While a raster of the object is made: `most` before it ([`Self::apart`]).
    before: u64,
    /// The frame charges for draws that do not fit in the repeat allowance.
    pub(super) past_limit: u64,
}

impl RepeatCharge {
    pub(super) fn max(self, other: Self) -> Self {
        Self { most: self.most.max(other.most), before: self.before.max(other.before), past_limit: self.past_limit.max(other.past_limit) }
    }

    /// The most symbol objects that one of the draws so far took, which the next one is expected to take.
    fn expected(self) -> u64 {
        self.most.max(self.before)
    }

    /// This charge with `most` counted from zero, to find what the draws of one raster take.
    fn apart(self) -> Self {
        Self { most: 0, before: self.expected(), ..self }
    }

    /// What was charged since `start`: `most` only when it rose.
    fn since(self, start: Self) -> Self {
        let most = if self.most > start.most { self.most } else { 0 };
        Self { most, before: 0, past_limit: self.past_limit.saturating_sub(start.past_limit) }
    }

    /// This charge after draws that charged `spent` ([`Self::since`]).
    fn plus(self, spent: Self) -> Self {
        Self { most: self.most.max(spent.most), past_limit: self.past_limit.saturating_add(spent.past_limit), ..self }
    }

    /// The frame total after a draw that shares this charge.
    pub(super) fn frame_symbols(self, start: u64, now: u64) -> u64 {
        let charged = start.saturating_add(self.expected()).saturating_add(self.past_limit);
        now.max(charged.min(MAX_SYMBOL_NODES))
    }
}

/// Symbol totals and made art charged to a frame's allowances. Band pixels are charged as
/// [`BandPixels`], which count each shared draw once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkCounts {
    /// [`Renderer::symbol_nodes`].
    symbols: u64,
    /// [`Renderer::band_extra_symbol_nodes`].
    band_symbols: u64,
    /// [`Renderer::repeat_symbol_nodes`].
    repeat_symbols: u64,
    /// [`Renderer::made_art`].
    made: MadeArt,
}

impl WorkCounts {
    fn zip(self, other: Self, f: impl Fn(u64, u64) -> u64) -> Self {
        Self {
            symbols: f(self.symbols, other.symbols),
            band_symbols: f(self.band_symbols, other.band_symbols),
            repeat_symbols: f(self.repeat_symbols, other.repeat_symbols),
            made: self.made.zip(other.made, f),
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

    /// The symbol totals alone.
    fn symbols_only(self) -> Self {
        Self { made: MadeArt::default(), ..self }
    }
}

/// What the content being measured asked of the allowances so far.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct WorkAsked {
    /// The highest totals an admitted draw needed room for.
    most: WorkCounts,
    /// Whether a symbol was left out for lack of room, or a repeated draw was charged to the frame for
    /// lack of room among the repeats ([`Renderer::passes_repeat_limit`]): what the content draws and
    /// charges then depends on the totals it starts from.
    left_out: bool,
}

/// The charges before some content draws.
#[derive(Clone, Copy, Debug, Default)]
struct WorkStart {
    /// The frame's totals.
    now: WorkCounts,
    /// The totals that its symbols find room past. The draws that share one charge
    /// ([`Renderer::draw_symbol_repeat`]) all start from the symbol total before the first of them.
    room: WorkCounts,
    /// Whether the content is one of those draws.
    shared: bool,
    /// [`Renderer::repeat_charge`].
    repeats: RepeatCharge,
}

/// The symbols and made art that drawing some content charged.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct RasterWork {
    /// The charges before the content drew.
    start: WorkStart,
    /// How far the content raised the frame's totals.
    spent: WorkCounts,
    /// What it added to [`Renderer::repeat_charge`] ([`RepeatCharge::since`]).
    repeats: RepeatCharge,
    /// The room past [`WorkStart::room`] that all of its admitted draws need.
    most: WorkCounts,
    /// [`WorkAsked::left_out`].
    left_out: bool,
}

impl RasterWork {
    /// Whether it charged no symbols. An image that is drawn once for several placements is shared
    /// between them only then ([`Kept::made`] counts the made art in it).
    fn is_empty(&self) -> bool {
        !self.left_out && [self.spent, self.most].iter().all(|counts| counts.symbols_only() == WorkCounts::default())
    }

    /// Whether drawing the content from `at` admits the same made art, in a frame that draws `limit` of
    /// it ([`crate::RenderOptions::made_art`]). Content that left some out draws the same only from the
    /// same count. Its raster is used only in the frame that made it, which has one limit
    /// ([`Renderer::begin_frame`]).
    fn repeats_made_at(&self, at: &WorkStart, limit: Option<u64>) -> bool {
        if self.spent.made.left_out > 0 {
            return self.start.now.made.drawn == at.now.made.drawn;
        }
        let most = self.most.made.drawn;
        most == 0 || limit.is_none_or(|limit| at.now.made.drawn.saturating_add(most) <= limit)
    }

    /// Whether drawing the content from `at` admits the same symbols.
    fn repeats_at(&self, at: &WorkStart) -> bool {
        // A shadow or glow also needs the room that the ones before it make it expect.
        let expected = |start: &WorkStart| if start.shared { start.repeats.expected() } else { 0 };
        let (made, now) = (expected(&self.start), expected(at));
        let symbols = |start: &WorkStart| (start.now.symbols_only(), start.room.symbols_only());
        if self.left_out && (symbols(&self.start), made) != (symbols(at), now) {
            return false;
        }
        // Content that asked nothing of an allowance draws whatever is left of it.
        let fits = |most: u64, room: u64| most == 0 || room.saturating_add(most) <= MAX_SYMBOL_NODES;
        let (most, mut room) = (self.most, at.room);
        room.repeat_symbols = room.repeat_symbols.saturating_add(now.saturating_sub(made));
        fits(most.symbols, room.symbols) && fits(most.band_symbols, room.band_symbols) && fits(most.repeat_symbols, room.repeat_symbols)
    }
}

/// The charge of a [`Kept`] image in the draw it is kept for.
#[derive(Clone, Copy, Debug)]
pub(super) struct ImageCharge {
    /// The totals its content drew from.
    start: WorkCounts,
    /// [`Renderer::repeat_charge`] before its content drew.
    repeats: RepeatCharge,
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
    let totals = |charge: &ImageCharge| (charge.start.symbols_only(), charge.repeats.expected());
    a.iter().zip(b).all(|pair| match pair {
        (None, None) => true,
        (Some(a), Some(b)) => a.left_out == b.left_out && (!a.left_out || totals(a) == totals(b)),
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
    /// Complete and replayable nested placement admissions, or None for a refused or complex draw.
    placements: Option<PlacementCharge>,
    /// Source pixels planned for Rasterize bands, with every shared draw the raster holds.
    bands: BandPixels,
    /// The content's [`Kept`] images charged before and after the raster was made.
    before: KeptCharges,
    after: KeptCharges,
}

/// The frame's totals and the charged [`Kept`] images a kept raster is checked against.
pub(super) struct WorkState {
    start: WorkStart,
    bands: BandPixels,
    charges: KeptCharges,
    /// [`crate::RenderOptions::made_art`].
    made_limit: Option<u64>,
    placements: Expansions,
}

impl RasterCharge {
    pub(super) fn placement_bytes(&self) -> usize {
        self.placements.as_ref().map_or(0, PlacementCharge::bytes)
    }

    pub(super) fn reusable(&self) -> bool {
        self.placements.is_some()
    }

    pub(super) fn has_placements(&self) -> bool {
        self.placements.as_ref().is_none_or(|p| !p.is_empty())
    }

    /// Whether making the raster again in a frame at `state` charges and shows the same.
    pub(super) fn repeats_in(&self, state: &WorkState) -> bool {
        self.placements.as_ref().is_some_and(|p| state.placements.admits_footprint(p))
            && self.work.repeats_at(&state.start)
            && self.work.repeats_made_at(&state.start, state.made_limit)
            && same_charges(&self.before, &state.charges)
            && state.bands.admits(&self.bands_in(&state.charges))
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
        let WorkCounts { symbols, band_symbols, repeat_symbols, .. } = self.work.start.now;
        self.work.left_out.then_some((symbols, band_symbols, repeat_symbols))
    }
}

/// A shadow or glow whose silhouette left out a symbol: its place among those made before the one
/// it is drawn into, and [`RasterCharge::left_out_at`], which decide the symbols it shows.
pub(super) type ShortShadow = (usize, (u64, u64, u64));

/// Work being measured: the totals and the charged images it starts from, and what the content
/// around it asked.
pub(super) struct Measure {
    start: WorkStart,
    placements: Expansions,
    placement_visits: u64,
    measured_replays: u64,
    refused_placements: u64,
    charges: KeptCharges,
    outer: WorkAsked,
    bands: BandRecord,
}

impl Renderer {
    fn work_counts(&self) -> WorkCounts {
        WorkCounts {
            symbols: self.symbol_nodes,
            band_symbols: self.band_extra_symbol_nodes,
            repeat_symbols: self.repeat_symbol_nodes,
            made: self.made_art(),
        }
    }

    fn set_work_counts(&mut self, counts: WorkCounts) {
        self.set_made_art(counts.made);
        (self.symbol_nodes, self.band_extra_symbol_nodes) = (counts.symbols, counts.band_symbols);
        self.repeat_symbol_nodes = counts.repeat_symbols;
    }

    /// The charges before drawing `content`.
    fn work_start(&self, content: &Content) -> WorkStart {
        let now = self.work_counts();
        let first = content.instance.filter(|repeats| repeats.once).map(|repeats| repeats.start);
        let room = WorkCounts { symbols: first.unwrap_or(now.symbols), ..now };
        WorkStart { now, room, shared: first.is_some(), repeats: self.repeat_charge }
    }

    /// Whether a shadow or glow needs room for symbols that the repeat allowance does not have.
    pub(super) fn passes_repeat_limit(&self, repeats: &SymbolRepeats) -> bool {
        let need = repeats.own.saturating_add(self.repeat_charge.expected());
        // What the first draw of a group takes is not known before it, so it needs some room. One that
        // draws no symbols shows and charges the same without it.
        self.repeat_symbol_nodes.saturating_add(need.max(1)) > MAX_SYMBOL_NODES
    }

    /// Whether a shadow or glow of a symbol instance is left out whole: it passes the repeat allowance,
    /// and either the instance is in the draws of another object with shadows or glows, or the frame has
    /// no room for the instance's own objects.
    pub(super) fn leaves_out_symbol_repeat(&self, repeats: &SymbolRepeats) -> bool {
        let no_room = repeats.nested || self.symbol_nodes.saturating_add(repeats.own) > MAX_SYMBOL_NODES;
        repeats.own > 0 && no_room && self.passes_repeat_limit(repeats)
    }

    /// Runs `draw`, a shadow or glow past the repeat allowance, with no room for symbols: it shows the
    /// other art of the object. One of a symbol instance, which has `own` objects, is left out whole.
    pub(super) fn draw_without_symbol_room(&mut self, own: u64, draw: impl FnOnce(&mut Self)) {
        if own > 0 {
            self.note_symbol_left_out();
            return;
        }
        let (symbols, asked) = (self.symbol_nodes, self.work_asked.most.symbols);
        self.symbol_nodes = MAX_SYMBOL_NODES;
        draw(self);
        self.symbol_nodes = symbols;
        // It admitted no symbols, so it needs none of the frame's room.
        self.work_asked.most.symbols = asked;
    }

    /// Notes that a shadow or glow past the repeat allowance charged `charged` objects to the frame. The
    /// room that one with symbols finds depends on the draws before it.
    pub(super) fn charge_repeat_past_limit(&mut self, charged: u64) {
        self.repeat_charge.past_limit = self.repeat_charge.past_limit.saturating_add(charged);
        self.work_asked.left_out |= charged > 0;
    }

    /// Counts `drawn` objects that a shadow or glow, admitted at the repeat total `before`, drew again.
    pub(super) fn count_symbol_repeat(&mut self, before: u64, drawn: u64) {
        if drawn > 0 {
            let asked = WorkCounts { repeat_symbols: before.saturating_add(1), ..Default::default() };
            self.work_asked.most = self.work_asked.most.max(asked);
            self.repeat_symbol_nodes = self.repeat_symbol_nodes.saturating_add(drawn);
        }
    }

    /// Asks for the room of a shadow or glow that does not pass the repeat allowance
    /// ([`Self::passes_repeat_limit`]), and counts the `own` objects of an instance in it. The other
    /// objects are counted as drawn ([`Self::count_symbol_repeat`]).
    pub(super) fn hold_symbol_repeat(&mut self, own: u64) {
        let total = self.repeat_symbol_nodes.saturating_add(own).saturating_add(self.repeat_charge.expected());
        self.work_asked.most = self.work_asked.most.max(WorkCounts { repeat_symbols: total, ..Default::default() });
        self.repeat_symbol_nodes = self.repeat_symbol_nodes.saturating_add(own);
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

    /// Notes that made art was admitted where the frame had to have room for `drawn` of it
    /// ([`Self::made_art`]).
    pub(crate) fn note_made_admitted(&mut self, drawn: u64) {
        let asked = WorkCounts { made: MadeArt { drawn, left_out: 0 }, ..Default::default() };
        self.work_asked.most = self.work_asked.most.max(asked);
    }

    /// What a kept raster of `content` is checked against in a frame with the limit `made_limit` on made
    /// art ([`crate::RenderOptions::made_art`]).
    pub(super) fn work_state(&self, content: &Content, made_limit: Option<u64>) -> WorkState {
        WorkState {
            start: self.work_start(content),
            bands: self.band_pixels.clone(),
            charges: content.kept_charges(),
            made_limit,
            placements: self.placed_expanded.snapshot(),
        }
    }

    /// Start measuring what making a raster of `content` charges.
    pub(super) fn start_raster_work(&mut self, content: &Content) -> Measure {
        let start = self.work_start(content);
        let outer = std::mem::replace(&mut self.work_asked, WorkAsked { most: start.room, left_out: false });
        if start.shared {
            self.repeat_charge = start.repeats.apart();
        }
        Measure {
            start,
            placements: self.placed_expanded.snapshot(),
            placement_visits: crate::placed_document::placement_expansion_visits(),
            measured_replays: crate::placed_document::measured_placement_replays(),
            refused_placements: crate::placed_document::refused_placed_expansions(),
            charges: content.kept_charges(),
            outer,
            bands: self.start_band_record(),
        }
    }

    /// What making a raster of `content` charged since `measure`.
    pub(super) fn end_raster_work(&mut self, content: &Content, measure: Measure) -> RasterCharge {
        let bands = self.end_band_record(measure.bands);
        let work = self.end_work(measure.start, measure.outer);
        RasterCharge {
            work,
            placements: (crate::placed_document::refused_placed_expansions() == measure.refused_placements
                && crate::placed_document::measured_placement_replays() == measure.measured_replays)
                .then(|| {
                    self.placed_expanded
                        .snapshot()
                        .footprint(&measure.placements, crate::placed_document::placement_expansion_visits().wrapping_sub(measure.placement_visits))
                })
                .flatten(),
            bands,
            before: measure.charges,
            after: content.kept_charges(),
        }
    }

    /// What was charged since `start`. The content around it, which asked `outer` before, asked for
    /// that too.
    fn end_work(&mut self, start: WorkStart, outer: WorkAsked) -> RasterWork {
        let asked = self.work_asked;
        self.work_asked = WorkAsked { most: outer.most.max(asked.most), left_out: outer.left_out || asked.left_out };
        let repeats = self.repeat_charge.since(if start.shared { start.repeats.apart() } else { start.repeats });
        self.repeat_charge = start.repeats.plus(repeats);
        let spent = self.work_counts().since(start.now);
        RasterWork { start, spent, repeats, most: asked.most.since(start.room), left_out: asked.left_out }
    }

    /// Take back what a drawing of `content` that made no raster charged. Only frames rendered while
    /// interacting do this, and they plan no Rasterize bands ([`super::raster::draws_in_bands`]).
    pub(super) fn undo_raster_work(&mut self, content: &Content, charge: &RasterCharge) {
        self.set_work_counts(charge.work.start.now);
        self.repeat_charge = charge.work.start.repeats;
        content.set_kept_charges(&charge.before);
    }

    /// Charge a reused raster of `content` as making it did.
    pub(super) fn repeat_raster_work(&mut self, content: &Content, charge: &RasterCharge) {
        let start = self.work_start(content);
        if let Some(placements) = &charge.placements {
            self.placed_expanded.replay_footprint(placements);
        }
        self.repeat_work(&charge.work, start);
        let mut charges = content.kept_charges();
        self.replay_band_pixels(&charge.bands_in(&charges));
        // The images it charged start as far into this frame's draw as they did into that one, or as
        // far before the raster ([`Self::charge_with_last_draw`]).
        for (slot, image) in charges.iter_mut().zip(&charge.after) {
            if slot.is_none()
                && let Some(image) = image
            {
                *slot = Some(ImageCharge { start: start.now.plus(image.start).since(charge.work.start.now), ..*image });
            }
        }
        content.set_kept_charges(&charges);
    }

    /// Charge `work` again, from `start`. One of the draws that share a charge raises the frame's symbol
    /// total as [`Self::draw_symbol_repeat`] does, whatever the draws before it took.
    fn repeat_work(&mut self, work: &RasterWork, start: WorkStart) {
        let most = self.work_asked.most.max(start.room.plus(work.most));
        self.work_asked = WorkAsked { most, left_out: self.work_asked.left_out || work.left_out };
        self.repeat_charge = self.repeat_charge.plus(work.repeats);
        let mut counts = start.now.plus(work.spent);
        if start.shared {
            counts.symbols = self.repeat_charge.frame_symbols(start.room.symbols, start.now.symbols);
        }
        self.set_work_counts(counts);
    }

    /// Draw the source of the image `kept` holds, charged once in the draw it is kept for. A
    /// reused raster can have charged it already: it then draws from the totals it was charged at,
    /// and charges nothing more. The placements that share `kept` each draw and charge an image
    /// that it doesn't hold. `image` names the object whose image it is, in any [`KeptMode`].
    pub(super) fn charge_image_once<T>(&mut self, kept: Option<&Kept>, mode: KeptMode, image: TileId, draw: impl FnOnce(&mut Self) -> T) -> T {
        let Some(kept) = kept.filter(|k| k.image(mode).borrow().is_none()) else { return draw(self) };
        let now = self.work_counts();
        let charged = kept.charge(mode).get();
        let around = self.repeat_charge;
        let (start, repeats) = charged.map_or((now, around), |c| (c.start, c.repeats));
        self.set_work_counts(start);
        self.repeat_charge = repeats;
        let outer = std::mem::replace(&mut self.work_asked, WorkAsked { most: start, left_out: false });
        // The bands charged already are free while the image is drawn, and charged again under the same number.
        let freed = charged.and_then(|c| c.band_draw).map(|draw| self.take_shared_draw(draw));
        let record = self.start_band_record();
        let moved = self.stats.moved;
        let out = draw(self);
        kept.moved(mode).set(self.stats.moved > moved);
        let drawn = self.end_band_record(record);
        let work = self.end_work(WorkStart { now: start, room: start, shared: false, repeats }, outer);
        if !kept.shared || kept.image(mode).borrow().is_some() {
            let (pixels, band_draw) = self.share_recorded_draw(drawn, image, freed);
            *kept.bands(mode).borrow_mut() = KeptBands { pixels, draw: band_draw };
            kept.work(mode).set(work);
            let charge = match charged {
                Some(charge) => Some(ImageCharge { band_draw, ..charge }),
                None => (!work.is_empty() || band_draw.is_some()).then(|| ImageCharge {
                    start,
                    repeats,
                    left_out: work.left_out,
                    grid: kept.holds_grid(mode),
                    band_draw,
                }),
            };
            kept.charge(mode).set(charge);
            kept.made(mode).set(self.made_art());
        } else if let Some(freed) = freed {
            self.restore_shared_draw(freed);
        }
        if charged.is_some() {
            self.set_work_counts(now);
            self.repeat_charge = around;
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
        (made, before): (MadeArt, &DrawWork),
        draw: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let (last, drawn) = (self.draw_work(), self.work_counts().symbols_only());
        self.set_draw_work(before);
        let mode = KeptMode::of(opts);
        // The last draw charged no symbols when a shadow had charged the image of a split already. When
        // it did charge, it made that image or one in other colors, from the totals in `before`.
        let split = content.split.filter(|_| drawn == self.work_counts().symbols_only());
        if let Some(charge) = [content.kept, split].into_iter().flatten().find_map(|k| k.charge(mode).get()) {
            self.set_work_counts(charge.start);
            self.repeat_charge = charge.repeats;
        }
        let out = self.drawing_again(made, draw);
        let last = last.with_most_work(&self.draw_work());
        self.set_draw_work(&last);
        out
    }

    /// Charge a reuse of the image `kept` holds. Its symbols are charged when the draw that made it
    /// was taken back ([`Self::undo_raster_work`]). Its band pixels are charged once in each pass and
    /// recorded in every draw that holds the image. Its made art counts in a draw that starts from the
    /// counts before it ([`Self::count_kept_made`]). A draw of an image made from moved rasters counts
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
                let (start, repeats) = (self.work_counts(), self.repeat_charge);
                charge.set(Some(ImageCharge { start, repeats, left_out: work.left_out, grid, band_draw }));
                self.repeat_work(&work, WorkStart { now: start, room: start, shared: false, repeats });
            }
        }
        self.count_kept_made(kept.made(mode).get());
        self.replay_band_pixels(&pixels);
    }
}
