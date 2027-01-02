//! Drawing placed documents ([`PlacedDocument`]).
//!
//! Exactly: the art read from the file ([`vectorcraft_doc::placed_document::read`]) drawn with its
//! own resources, through a view that maps its artboard into the object's box (nothing is copied
//! into the document). Art that an effect or a live object makes of a placed document is drawn with
//! a copy of the document that also holds the file's resources
//! ([`Renderer::with_placed_resources`]).
//!
//! On screen ([`RenderOptions::progressive_placed`]): a placed document can't be edited, so what
//! it shows is cached as a bitmap per file, color context and zoom step (a power of two, in device
//! pixels per point), shared by objects showing that file with the same color settings, profiles,
//! readable files and saved preview ([`shown_key`]). Images inside it whose pixels can't be
//! decoded are drawn as crossed boxes in the bitmap when the frame marks them
//! ([`RenderOptions::mark_undecoded_images`]), and the bitmaps with and without marks are kept
//! apart. A bitmap of a file that draws plug-in effects or type is made again once a plug-in is
//! installed or removed or the fonts change, and is shown until then. A bitmap not made yet is
//! made on a background worker with the requesting frame's color context, while the frame shows
//! another step's bitmap in that context, or a light placeholder;
//! [`generation`] changes when one is ready, [`made_between`] says for which files, and [`busy`]
//! says whether any is coming, so the screen can draw again where those files show
//! ([`crate::placed_area`]). Bitmaps drawn since a frame began are not dropped to make room for
//! the ones it asks for, up to [`MAX_BYTES`], and a bitmap that can't be made is not asked for
//! again. Past [`MAX_SIDE`] pixels, past [`MAX_BYTES`], and in outline, proofing and ink frames,
//! it is drawn exactly. So is a file that was read and whose blend modes reach the art below it, or
//! whose art draws past the bounds the placed document is cropped to ([`painted_past_crop`]), up to
//! [`MOST_EXACT_OBJECTS`] objects ([`draws_past_bitmap`]): its bitmap shows until it is read. An
//! outline frame draws only its box, crossed from corner to corner, unless Document Setup → Show
//! Images in Outline Mode is on.
//!
//! Art that an effect or a live object makes of a placed document needs the file read, not a
//! bitmap. A frame on screen that finds the file not read yet asks a background worker to read it,
//! with the files placed in it, and draws without it; [`generation`], [`made_between`] and [`busy`]
//! tell of that read as they do of a bitmap ([`Renderer::ask_for_placed_files`]). A 3D effect on a file
//! whose stored preview is shown has the file read the same way.
//!
//! A document opened with only its placed documents' previews ([`ImageBlob::is_proxy`]) shows them
//! up to their resolution in the color settings they were made or first drawn in, when drawing from
//! bitmaps. Past that resolution, in other color settings, and in a frame that shows pure CMYK black
//! in another way than the preview ([`preview_black`]), the file is read again
//! in the background ([`vectorcraft_doc::placed_document::full_bytes`]). The preview stands in
//! until then and remains if the file can't be found. A canvas frame that defers its reads
//! ([`reads_later`], not in the browser) and draws the file exactly, as in a pattern tile or in
//! Overprint Preview, has it read at any resolution. It uses cached art or the saved preview while a
//! worker reads the file ([`read_later`]). If the file could not be read, such a frame has it tried
//! again after [`NESTED_READS_PAUSE`]. Placed documents inside a
//! placed document are drawn the same way, up to [`MAX_DEPTH`] deep. Deeper ones show their
//! previews. The bitmap worker and drafts ([`read_for_draft`]) have outer files read whose bytes
//! are unavailable. Exports and their measurements read placed files as needed.

use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

use craft_geom::{Affine, Rect};
use vectorcraft_doc::placed_document::{
    MAX_DEPTH, MAX_PLACED_READS, OutputReads, RESOURCE_PREFIX, ReadDocument, Scoped, capture_scope, output_reads, unnumbered,
};
use vectorcraft_doc::{Document, ImageBlob, Node, NodeKind, PlacedDocument, SymbolBoxes};
use vello_cpu::{Pixmap, RenderContext, kurbo, peniko};

use crate::contour::ContourCounts;
use crate::effects::any_placed_document;
use crate::effects::stroke::{trim_key, trims_inner_lobes, with_trim_inner_lobes};
use crate::ink::Ink;
use crate::{Frame, RenderOptions, Renderer};

/// The longest side of a cached bitmap (pixels); larger steps draw exactly.
pub const MAX_SIDE: f64 = 4096.0;
/// The bytes of bitmaps kept, past which those not drawn since the frame that asks for another
/// one began are dropped.
const BUDGET: usize = 512 << 20;
/// The most bytes of bitmaps kept, those drawn in the frame included: a bitmap that would take
/// them past it is not kept, and its file draws exactly at that zoom step.
const MAX_BYTES: usize = 4 * BUDGET;
/// The smallest zoom step (device pixels per point).
const MIN_STEP: f64 = 1.0 / 64.0;
/// The most placed documents a frame draws inside others: past it they draw as their saved previews.
/// Each placement of a document that places several documents draws all of them again, so
/// placements nested [`vectorcraft_doc::placed_document::MAX_DEPTH`] deep draw their branching to
/// that power; no real page comes near this many.
pub(crate) const MAX_PLACED_EXPANSIONS: u32 = 4096;

/// Multiple passes over the same frame revisit the same nested placements. Keep
/// each placement's admitted multiplicity across passes, even when culling or
/// cached rasters change the visit order. Identical copies in one pass still
/// count individually. Only admitted entries occupy space.
#[derive(Clone, Default)]
pub(crate) struct Expansions {
    admitted: u32,
    // Snapshots before repeated draws share this table until a placement is visited.
    visits: Arc<HashMap<u64, (u32, u32)>>,
    // Placement work already charged by measuring effect art or drawing
    // a shared cached pattern tile, in the ancestry where it was sampled.
    measured: Arc<HashMap<u64, u64>>,
}

thread_local! {
    // Cold pattern tiles render synchronously on this thread, with their own Renderer.
    static EXPANSION_VISITS: Cell<u64> = const { Cell::new(0) };
    static REFUSED_EXPANSIONS: Cell<u64> = const { Cell::new(0) };
    static MEASURED_REPLAYS: Cell<u64> = const { Cell::new(0) };
    static FRAME_EXPANSIONS: std::cell::RefCell<Option<Expansions>> = const { std::cell::RefCell::new(None) };
}

/// Only the outer frame owns the admission table. Drop also resets it on unwind.
pub(crate) struct ExpansionFrame(bool);

impl ExpansionFrame {
    pub(crate) fn begin() -> Self {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| {
            let outer = frame.is_none();
            frame.get_or_insert_with(Expansions::default);
            Self(outer)
        })
    }
}

impl Drop for ExpansionFrame {
    fn drop(&mut self) {
        if self.0 {
            FRAME_EXPANSIONS.with_borrow_mut(|frame| *frame = None);
        }
    }
}

pub(crate) mod refusal;
pub use refusal::{RefusedDefinition, RegionRefusals, with_definition_scope, with_refusal_areas, with_refusal_regions};

/// The number of nested placement visits, including replays and refusals, on this drawing thread.
/// A raster that visits nested placements cannot be replayed without recording their admission work.
pub(crate) fn placement_expansion_visits() -> u64 {
    EXPANSION_VISITS.get()
}

/// Effect art already sampled within this frame can be consumed without new
/// placement visits. A surrounding cached raster still depends on that work.
pub(crate) fn measured_placement_replays() -> u64 {
    MEASURED_REPLAYS.get()
}

/// Mark before measuring or sampling an object's drawing. Both actual
/// placement visits and reuse of already sampled art can depend on its scope.
pub(crate) fn placement_sampling_mark() -> (u64, u64) {
    (placement_expansion_visits(), measured_placement_replays())
}

pub(crate) fn note_measured_placement_replay() {
    MEASURED_REPLAYS.set(MEASURED_REPLAYS.get().wrapping_add(1));
}

/// Whether a bitmap's job starts with the full placement allowance, including on a worker
/// with no surrounding frame. A file that exhausts this cannot improve on the next retry.
fn fresh_expansion_allowance() -> bool {
    FRAME_EXPANSIONS.with_borrow(|frame| frame.as_ref().is_none_or(|e| e.admitted == 0))
}

/// The nested placements refused by the frame allowance on this drawing thread.
pub fn refused_placed_expansions() -> u64 {
    REFUSED_EXPANSIONS.get()
}

pub(crate) fn restore_refused_expansions(before: u64) {
    REFUSED_EXPANSIONS.set(before);
    refusal::rollback(before);
}

#[cfg(test)]
thread_local! {
    pub(crate) static PLACEMENT_LIMIT: Cell<u32> = const { Cell::new(MAX_PLACED_EXPANSIONS) };
}
fn placement_limit() -> u32 {
    #[cfg(test)]
    {
        PLACEMENT_LIMIT.get()
    }
    #[cfg(not(test))]
    {
        MAX_PLACED_EXPANSIONS
    }
}

/// A bounded footprint of visits made by a complete raster. Complex repeated
/// draws whose net visits do not describe all their admission work stay uncached.
#[derive(Clone, Default)]
pub(crate) struct PlacementCharge {
    path: u64,
    visits: Vec<(u64, u32)>,
    // Only a pattern tile is shared by independent uses of the same raster.
    // A tile entry's ticket persists with the image, but paid tickets live
    // in Expansions, which is reset and restored with the frame allowance.
    tile_ticket: Option<u64>,
}

impl PlacementCharge {
    pub(crate) fn is_empty(&self) -> bool {
        self.visits.is_empty()
    }

    pub(crate) fn bytes(&self) -> usize {
        self.visits.capacity() * std::mem::size_of::<(u64, u32)>()
    }

    /// Mark a newly retained complete tile as paid by this draw. A raster
    /// surrounding it cannot keep only its ordinary visit footprint, as that
    /// would omit the fact that it paid for a shared tile.
    pub(crate) fn share_tile(&mut self) {
        if !self.is_empty() {
            self.tile_ticket = Expansions::measured_ticket();
            if self.tile_ticket.is_some() {
                note_measured_placement_replay();
            }
        }
    }
}

impl Expansions {
    pub(crate) fn footprint(&self, before: &Self, visits: u64) -> Option<PlacementCharge> {
        if visits == 0 {
            return Some(PlacementCharge::default());
        }
        let mut keys = Vec::new();
        for (&key, &(allowed, seen)) in self.visits.iter() {
            let (old_allowed, old_seen) = before.visits.get(&key).copied().unwrap_or_default();
            let n = seen.checked_sub(old_seen)?;
            if allowed.checked_sub(old_allowed)? > n {
                return None;
            }
            if n != 0 {
                keys.push((key, n));
            }
        }
        // Repeated draws finish with the maximum multiplicity of each visit, not
        // the sum of their raw visits. The frame cap also bounds this vector.
        Some(PlacementCharge { path: placement_path(), visits: keys, tile_ticket: None })
    }

    pub(crate) fn admits_footprint(&self, footprint: &PlacementCharge) -> bool {
        if !footprint.is_empty() && footprint.path != placement_path() {
            return false;
        }
        if footprint.tile_ticket.is_some_and(|ticket| self.measured.get(&ticket) == Some(&placement_path())) {
            return true;
        }
        let needed: u32 = footprint
            .visits
            .iter()
            .map(|&(key, count)| {
                let (allowed, seen) = self.visits.get(&key).copied().unwrap_or_default();
                count.saturating_sub(allowed.saturating_sub(seen))
            })
            .sum();
        self.admitted.saturating_add(needed) <= placement_limit()
    }

    pub(crate) fn replay_footprint(&mut self, footprint: &PlacementCharge) {
        if footprint.tile_ticket.is_some_and(Self::holds_measured_ticket) {
            note_measured_placement_replay();
            return;
        }
        for &(key, count) in &footprint.visits {
            for _ in 0..count {
                let admitted = self.admit(key);
                debug_assert!(admitted, "a raster footprint must fit before reuse");
            }
        }
        if let Some(ticket) = footprint.tile_ticket
            && Self::remember_measured_ticket(ticket)
        {
            note_measured_placement_replay();
        }
    }
    /// Replay just the content drawn after `before`, preserving both admitted work and visits
    /// by earlier siblings. Repeated draws can admit new kinds of placements within the cap.
    pub(crate) fn replay_from(&mut self, before: &Self) {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| {
            let current = frame.as_mut().unwrap_or(self);
            if !Arc::ptr_eq(&current.visits, &before.visits) {
                for (key, (_, seen)) in Arc::make_mut(&mut current.visits) {
                    *seen = before.visits.get(key).map_or(0, |&(_, seen)| seen);
                }
            }
            current.measured = before.measured.clone();
        });
    }

    /// Retain visits belonging to either repeated draw, including placements drawn only by
    /// the first. Later siblings must not reuse any of those admissions.
    pub(crate) fn finish_repeat(&mut self, first: &Self) {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| frame.as_mut().unwrap_or(self).merge_seen(first));
    }

    /// For a saved snapshot of the latest draw (whose admissions already include earlier
    /// draws), retain the visits consumed by `first` as well.
    pub(crate) fn merge_seen(&mut self, first: &Self) {
        if !Arc::ptr_eq(&self.visits, &first.visits) {
            for (key, (_, seen)) in Arc::make_mut(&mut self.visits) {
                *seen = (*seen).max(first.visits.get(key).map_or(0, |&(_, seen)| seen));
            }
        }
        if !Arc::ptr_eq(&self.measured, &first.measured) {
            let measured = Arc::make_mut(&mut self.measured);
            for (&ticket, &path) in first.measured.iter() {
                if measured.len() >= MAX_PLACED_EXPANSIONS as usize {
                    break;
                }
                measured.insert(ticket, path);
            }
        }
    }

    /// Remember effect art whose measurement has already spent this frame's
    /// placement visits. Only an active frame owns that work; a later frame or
    /// a discarded speculative pass must not treat the ticket as charged.
    pub(crate) fn measured_ticket() -> Option<u64> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        FRAME_EXPANSIONS.with_borrow_mut(|frame| {
            let current = frame.as_mut()?;
            if current.measured.len() >= MAX_PLACED_EXPANSIONS as usize {
                return None;
            }
            let mut ticket = NEXT.load(Ordering::Relaxed);
            while let Err(again) = NEXT.compare_exchange_weak(ticket, ticket.checked_add(1)?, Ordering::Relaxed, Ordering::Relaxed) {
                ticket = again;
            }
            Arc::make_mut(&mut current.measured).insert(ticket, placement_path());
            Some(ticket)
        })
    }

    /// A retained tile that has just replayed its complete footprint can be
    /// shared by later paints of the same tile in this frame. If the bounded
    /// ticket table is full, subsequent paints charge it as an ordinary raster.
    fn remember_measured_ticket(ticket: u64) -> bool {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| {
            let Some(current) = frame.as_mut() else { return false };
            if current.measured.len() >= MAX_PLACED_EXPANSIONS as usize && !current.measured.contains_key(&ticket) {
                return false;
            }
            Arc::make_mut(&mut current.measured).insert(ticket, placement_path());
            true
        })
    }

    pub(crate) fn holds_measured_ticket(ticket: u64) -> bool {
        FRAME_EXPANSIONS.with_borrow(|frame| frame.as_ref().is_some_and(|f| f.measured.get(&ticket) == Some(&placement_path())))
    }

    /// Bands start with the same allowance; only the largest completed band spends it.
    pub(crate) fn snapshot(&self) -> Self {
        FRAME_EXPANSIONS.with_borrow(|frame| frame.as_ref().unwrap_or(self).clone())
    }

    pub(crate) fn restore(&mut self, saved: Self) {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| *frame.as_mut().unwrap_or(self) = saved);
    }

    pub(crate) fn admitted(&self) -> u32 {
        self.admitted
    }

    #[cfg(test)]
    pub(crate) fn replay(&mut self) {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| {
            let current = frame.as_mut().unwrap_or(self);
            for (_, seen) in Arc::make_mut(&mut current.visits).values_mut() {
                *seen = 0;
            }
            current.measured = Default::default();
        });
    }

    pub(crate) fn admit(&mut self, key: u64) -> bool {
        FRAME_EXPANSIONS.with_borrow_mut(|frame| frame.as_mut().unwrap_or(self).charge(key))
    }

    fn charge(&mut self, key: u64) -> bool {
        EXPANSION_VISITS.set(EXPANSION_VISITS.get().wrapping_add(1));
        if self.visits.get(&key).is_some_and(|&(allowed, seen)| seen < allowed)
            && let Some((_, seen)) = Arc::make_mut(&mut self.visits).get_mut(&key)
        {
            *seen += 1;
            return true;
        }
        if self.admitted >= placement_limit() {
            REFUSED_EXPANSIONS.set(REFUSED_EXPANSIONS.get().wrapping_add(1));
            return false;
        }
        self.admitted += 1;
        let (allowed, seen) = Arc::make_mut(&mut self.visits).entry(key).or_default();
        *allowed += 1;
        *seen += 1;
        true
    }
}

#[test]
fn a_raster_footprint_can_replay_only_if_all_its_visits_fit() {
    let limit = PLACEMENT_LIMIT.replace(4);
    let mut cold = Expansions::default();
    assert!(cold.admit(10));
    let before = cold.snapshot();
    let visits = placement_expansion_visits();
    assert!(cold.admit(20));
    assert!(cold.admit(20));
    assert!(cold.admit(30));
    let footprint = cold.footprint(&before, placement_expansion_visits() - visits).unwrap();
    assert!(!footprint.is_empty());

    let mut warm = Expansions::default();
    assert!(warm.admit(10));
    assert!(warm.admits_footprint(&footprint));
    warm.replay_footprint(&footprint);
    assert_eq!(warm.admitted(), 4);
    assert!(!warm.admit(40), "a cache hit leaves no extra allowance for later siblings");
    warm.replay();
    assert!(warm.admit(10));
    assert!(warm.admits_footprint(&footprint));
    warm.replay_footprint(&footprint);
    assert!(!warm.admit(40), "a repeated pass reuses the same admissions");

    let mut short = Expansions::default();
    assert!(short.admit(10));
    assert!(short.admit(11));
    assert!(!short.admits_footprint(&footprint));
    assert_eq!(short.admitted(), 2, "a rejected cache hit spends nothing");
    PLACEMENT_LIMIT.set(limit);
}

#[test]
fn footprint_counts_repeated_visits_once_and_keeps_more_than_128_keys() {
    let limit = PLACEMENT_LIMIT.replace(140);
    let mut budget = Expansions::default();
    let before = budget.snapshot();
    let visits = placement_expansion_visits();
    for key in 0..140 {
        assert!(budget.admit(key));
    }
    let first = budget.snapshot();
    budget.replay_from(&before);
    for key in 0..140 {
        assert!(budget.admit(key));
    }
    budget.finish_repeat(&first);
    let charge = budget.footprint(&before, placement_expansion_visits() - visits).unwrap();
    assert_eq!(charge.visits.len(), 140);
    let mut warm = Expansions::default();
    assert!(warm.admits_footprint(&charge));
    warm.replay_footprint(&charge);
    assert_eq!(warm.admitted(), 140);
    let was = PLACEMENT_PATH.replace(99);
    assert!(!Expansions::default().admits_footprint(&charge), "a raster for another placement ancestry must be redrawn");
    PLACEMENT_PATH.set(was);
    PLACEMENT_LIMIT.set(limit);
}

#[test]
fn cold_tile_renderers_share_the_outer_placement_limit() {
    {
        let _outer = ExpansionFrame::begin();
        for _ in 0..2 {
            let _tile = ExpansionFrame::begin();
            let mut tile = Expansions::default();
            for _ in 0..MAX_PLACED_EXPANSIONS / 2 {
                assert!(tile.admit(1));
            }
        }
        assert!(!Expansions::default().admit(2));
    }
    let _next = ExpansionFrame::begin();
    assert!(Expansions::default().admit(2));
}

#[test]
fn measured_art_tickets_follow_retained_placement_visits() {
    let mut budget = Expansions::default();
    assert!(Expansions::measured_ticket().is_none(), "measuring outside a frame does not charge a later draw");
    let first_ticket = {
        let _frame = ExpansionFrame::begin();
        assert!(budget.admit(1));
        let earlier = Expansions::measured_ticket().unwrap();
        let start = budget.snapshot();
        assert!(budget.admit(2));
        let measured = Expansions::measured_ticket().unwrap();
        assert!(budget.admit(3));
        assert!(Expansions::holds_measured_ticket(measured), "other siblings do not spend the ticket");
        let first = budget.snapshot();
        budget.replay_from(&start);
        assert!(Expansions::holds_measured_ticket(earlier));
        assert!(!Expansions::holds_measured_ticket(measured), "discarded visits must be charged on reuse");
        assert!(budget.admit(2));
        budget.finish_repeat(&first);
        assert!(Expansions::holds_measured_ticket(measured), "retained first-pass visits remain charged");
        budget.restore(start);
        assert!(!Expansions::holds_measured_ticket(measured), "rollback discards the ticket");
        earlier
    };
    let _next = ExpansionFrame::begin();
    assert!(!Expansions::holds_measured_ticket(first_ticket), "the next frame starts without prior measurements");
}

#[test]
fn ink_replays_share_admissions_but_new_placements_still_spend_the_frame_limit() {
    let mut budget = Expansions::default();
    for id in 0..2049 {
        assert!(budget.admit(id));
    }
    for _ in 0..4 {
        budget.replay();
        for id in (0..2049).rev() {
            assert!(budget.admit(id));
        }
    }
    for _ in 2049..MAX_PLACED_EXPANSIONS {
        assert!(budget.admit(3000));
    }
    assert!(!budget.admit(3000));
    assert!(!budget.admit(5000));
    budget.replay();
    assert!(budget.admit(3000));
    assert!(budget.admit(0));
    assert!(!budget.admit(0));
    assert!(!budget.admit(5000));
}

#[test]
fn repeated_content_replays_only_its_visits_and_keeps_both_passes() {
    let _frame = ExpansionFrame::begin();
    let limit = PLACEMENT_LIMIT.replace(5);
    let mut budget = Expansions::default();
    assert!(budget.admit(1)); // earlier sibling
    let before = budget.snapshot();
    assert!(budget.admit(1));
    assert!(budget.admit(2));
    let first = budget.snapshot();
    budget.replay_from(&before);
    assert!(budget.admit(1));
    assert!(budget.admit(3));
    budget.finish_repeat(&first);
    assert_eq!(budget.snapshot().admitted(), 4);
    assert!(budget.admit(2)); // the first pass's different placement is not free
    assert!(!budget.admit(1)); // the earlier sibling was not replayed
    PLACEMENT_LIMIT.set(limit);
}

/// A complete shared tile pays once in the frame that made it, or in the
/// first frame that retrieves it. A discarded band cannot keep that payment.
#[test]
fn shared_tile_admissions_follow_frame_and_band_snapshots() {
    let limit = PLACEMENT_LIMIT.replace(4);
    let mut budget = Expansions::default();
    let tile = {
        let _frame = ExpansionFrame::begin();
        assert!(budget.admit(99));
        let start = budget.snapshot();
        let before_visits = placement_expansion_visits();
        for id in [1, 2, 3] {
            assert!(budget.admit(id));
        }
        let mut tile = budget.snapshot().footprint(&start, placement_expansion_visits() - before_visits).unwrap();
        tile.share_tile();
        for _ in 0..20 {
            assert!(budget.snapshot().admits_footprint(&tile));
            budget.replay_footprint(&tile);
        }
        assert_eq!(budget.snapshot().admitted(), 4);
        assert!(!budget.admit(99), "a shared tile cannot refund a sibling's admission");
        let first = budget.snapshot();
        budget.replay_from(&start);
        assert!(budget.snapshot().admits_footprint(&tile));
        budget.replay_footprint(&tile);
        budget.finish_repeat(&first);
        assert_eq!(budget.snapshot().admitted(), 4);
        budget.restore(start);
        assert_eq!(budget.snapshot().admitted(), 1);
        assert!(budget.snapshot().admits_footprint(&tile));
        budget.replay_footprint(&tile);
        assert_eq!(budget.snapshot().admitted(), 4, "a new band pays for its cached tile");
        tile
    };

    {
        let _frame = ExpansionFrame::begin();
        assert!(budget.admit(99));
        assert!(budget.snapshot().admits_footprint(&tile));
        budget.replay_footprint(&tile);
        let done = budget.snapshot();
        assert_eq!(done.admitted(), 4, "a later frame must pay");
        assert!(done.admits_footprint(&tile));
        let path = PLACEMENT_PATH.replace(99);
        assert!(!budget.snapshot().admits_footprint(&tile), "a different placement ancestry cannot use the ticket");
        PLACEMENT_PATH.set(path);
    }
    {
        let _frame = ExpansionFrame::begin();
        assert!(budget.admit(98));
        assert!(budget.admit(99));
        assert!(!budget.snapshot().admits_footprint(&tile), "the warmed tile cannot bypass a tight new frame");
        assert_eq!(budget.snapshot().admitted(), 2);
    }
    PLACEMENT_LIMIT.set(limit);
}

/// A bitmap's identity: the file shown (its key), the zoom step's bits, and how its images are
/// drawn: whether images whose pixels can't be decoded are marked
/// ([`crate::RenderOptions::mark_undecoded_images`]), whether images are smoothed
/// ([`crate::RenderOptions::smooth_images`]), whether black-and-white colorized images keep
/// hard pixels ([`crate::RenderOptions::hard_image_masks`]) and whether pure CMYK black shows as
/// RGB black ([`crate::RenderOptions::rich_black`]), plus what else decides its colors and files
/// ([`shown_key`]) and the stroke trimming setting in effect.
type BitmapKey = (String, u64, Images, u64, bool);

/// What a bitmap of `p`'s file (`blob`) shows besides the file: the color settings and profile
/// generation of `cms`, the files that the calling thread may read, the folder that the file's links
/// start in, and the saved preview that stands in when the file can't be read.
fn shown_key(cms: &vectorcraft_color::cms::Cms, p: &PlacedDocument, blob: Option<&ImageBlob>) -> u64 {
    use vectorcraft_doc::placed_document::{caller_number, link_folder, saved_preview};
    let preview = blob.and_then(saved_preview).map(preview_id);
    let mut h = DefaultHasher::new();
    (crate::color_settings_key(cms), caller_number(), link_folder(&p.link.path), preview).hash(&mut h);
    h.finish()
}

/// The most buffers whose [`preview_id`] is remembered.
const PREVIEW_IDS: usize = 4096;

/// A number for the contents of a saved preview: equal previews in two buffers have the same one.
fn preview_id(bytes: &Arc<Vec<u8>>) -> u64 {
    /// By the buffer's address, which no other buffer has while the weak pointer is kept.
    type Ids = HashMap<usize, (Weak<Vec<u8>>, u64)>;
    static IDS: LazyLock<Mutex<Ids>> = LazyLock::new(Default::default);
    let at = Arc::as_ptr(bytes).addr();
    if let Some((_, id)) = lock(&IDS).get(&at) {
        return *id;
    }
    let mut h = DefaultHasher::new();
    bytes.hash(&mut h);
    let id = h.finish();
    let mut ids = lock(&IDS);
    if ids.len() >= PREVIEW_IDS {
        ids.retain(|_, (bytes, _)| bytes.strong_count() > 0);
        if ids.len() >= PREVIEW_IDS {
            ids.clear();
        }
    }
    ids.insert(at, (Arc::downgrade(bytes), id));
    id
}

/// The color settings that each saved preview is right in, by the file it shows ([`file_preview`]).
static PREVIEW_COLORS: LazyLock<Mutex<PreviewColors>> = LazyLock::new(Default::default);
/// The most previews whose colors are remembered, and the most color settings of each.
const PREVIEW_COLORS_KEPT: (usize, usize) = (4096, 8);
/// The most previews that are remembered as ones whose colors were dropped.
const PREVIEWS_FORGOTTEN: usize = 65_536;

/// See [`PREVIEW_COLORS`].
#[derive(Default)]
struct PreviewColors {
    /// By [`file_preview`]: when each was looked up last, and its color settings ([`preview_colors`]).
    previews: HashMap<u64, (u64, Vec<u64>)>,
    clock: u64,
    /// The previews whose color settings were dropped for others. They are not taken for new ones, which
    /// would accept colors that they do not have.
    forgotten: HashSet<u64>,
    /// Whether more were dropped than `forgotten` holds: any preview without color settings can be one.
    forgot_more: bool,
}

impl PreviewColors {
    /// Whether the color settings of preview `id` were dropped.
    fn forgot(&self, id: u64) -> bool {
        !self.previews.contains_key(&id) && (self.forgot_more || self.forgotten.contains(&id))
    }

    /// Drop the color settings of preview `id`.
    fn forget(&mut self, id: u64) {
        self.previews.remove(&id);
        if self.forgotten.len() >= PREVIEWS_FORGOTTEN {
            self.forgotten.clear();
            self.forgot_more = true;
        }
        if !self.forgot_more {
            self.forgotten.insert(id);
        }
    }

    /// Whether preview `id` is right in the color settings `now`. One of which nothing was ever known counts as
    /// made with them.
    fn shows_now(&mut self, id: u64, now: u64) -> bool {
        if self.forgot(id) {
            return false;
        }
        let colors = self.of(id);
        if colors.is_empty() {
            colors.push(now);
        }
        colors.contains(&now)
    }

    /// The color settings that preview `id` is right in, marked used.
    fn of(&mut self, id: u64) -> &mut Vec<u64> {
        self.clock += 1;
        if self.previews.len() >= PREVIEW_COLORS_KEPT.0
            && !self.previews.contains_key(&id)
            && let Some(oldest) = self.previews.iter().min_by_key(|(_, (used, _))| *used).map(|(id, _)| *id)
        {
            self.forget(oldest);
        }
        self.forgotten.remove(&id);
        let (used, colors) = self.previews.entry(id).or_default();
        *used = self.clock;
        colors
    }
}

/// What decides the colors of a preview made with `cms`: its RGB and CMYK profiles, the intent and the
/// black point compensation.
fn preview_colors(cms: &vectorcraft_color::cms::Cms) -> u64 {
    use vectorcraft_color::cms::ProfileKind;
    let profiles = [ProfileKind::Rgb, ProfileKind::Cmyk].map(|kind| cms.source_profile_identity(kind));
    let mut h = DefaultHasher::new();
    (profiles, cms.settings().intent, cms.settings().bpc).hash(&mut h);
    h.finish()
}

/// The [`PREVIEW_COLORS`] entry of the saved preview `bytes` of file `key`: another file with an equal
/// preview can show others in the same color settings.
fn file_preview(key: &str, bytes: &Arc<Vec<u8>>) -> u64 {
    let mut h = DefaultHasher::new();
    (key, preview_id(bytes)).hash(&mut h);
    h.finish()
}

/// Remember that the saved preview `bytes` shows file `key` as the color settings `cms` do.
pub fn note_preview_colors(key: &str, bytes: &Arc<Vec<u8>>, cms: &vectorcraft_color::cms::Cms) {
    let (id, now) = (file_preview(key, bytes), preview_colors(cms));
    let mut kept = lock(&PREVIEW_COLORS);
    let colors = kept.of(id);
    if !colors.contains(&now) {
        if colors.len() >= PREVIEW_COLORS_KEPT.1 {
            colors.remove(0);
        }
        colors.push(now);
    }
}

/// Remember of the saved preview `bytes`, stored for file `copy` too, the color settings known of it for
/// file `key`, or that they were dropped, unless some are known for `copy` already.
pub fn copy_preview_colors(key: &str, copy: &str, bytes: &Arc<Vec<u8>>) {
    let (id, copy) = (file_preview(key, bytes), file_preview(copy, bytes));
    let mut kept = lock(&PREVIEW_COLORS);
    if kept.previews.contains_key(&copy) {
        return;
    }
    if kept.previews.contains_key(&id) {
        let colors = kept.of(id).clone();
        *kept.of(copy) = colors;
    } else if kept.forgot(id) {
        kept.forget(copy);
    }
}

/// Whether the saved preview `bytes` shows file `key` as the color settings `cms` do. `None` when
/// nothing was ever known of it ([`note_preview_colors`]). `false` when what was known was dropped for
/// other previews, so that the file is read again.
pub fn preview_shows(key: &str, bytes: &Arc<Vec<u8>>, cms: &vectorcraft_color::cms::Cms) -> Option<bool> {
    let (id, now) = (file_preview(key, bytes), preview_colors(cms));
    let mut kept = lock(&PREVIEW_COLORS);
    if kept.forgot(id) {
        return Some(false);
    }
    kept.previews.contains_key(&id).then(|| kept.of(id).contains(&now))
}

/// The comments that record which black a saved preview shows for pure CMYK black
/// ([`with_black`]): the color of the ink, or RGB black.
const PREVIEW_BLACKS: [&str; 2] = ["VectorCraft accurate black", "VectorCraft rich black"];

/// `preview` (a PNG or JPEG file) with a comment after its header that records whether it shows pure CMYK
/// black as RGB black (`rich`) or in the color of the ink ([`render_inside`]). [`preview_black`] reads it,
/// also from a document saved with the preview. The newest comment comes first, so it takes precedence.
pub fn with_black(preview: Vec<u8>, rich: bool) -> Vec<u8> {
    let comment = PREVIEW_BLACKS[usize::from(rich)];
    if preview.starts_with(&[0xff, 0xd8]) {
        crate::encode::web::jpeg_comment(preview, comment)
    } else {
        crate::encode::png::with_text(preview, &[("Comment", comment.into())])
    }
}

/// Whether the saved preview `bytes` records pure CMYK black as RGB black ([`with_black`]). The
/// comment must be the PNG `Comment` text chunk immediately after IHDR, or the JPEG comment
/// immediately after SOI or its initial APP0 segment. Returns `None` if that comment is missing,
/// cut off, or has other text.
pub fn preview_black(bytes: &[u8]) -> Option<bool> {
    let comment = if let Some(jpeg) = bytes.strip_prefix(b"\xff\xd8") {
        let jpeg = if jpeg.starts_with(b"\xff\xe0") { jpeg_segment(jpeg)?.1 } else { jpeg };
        if !jpeg.starts_with(b"\xff\xfe") {
            return None;
        }
        jpeg_segment(jpeg)?.0
    } else {
        let ihdr = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")?;
        let chunk = ihdr.get(17..)?; // 13 bytes of IHDR data and 4 of CRC.
        let len = usize::try_from(u32::from_be_bytes(chunk.get(..4)?.try_into().ok()?)).ok()?;
        let text = chunk.get(4..)?.strip_prefix(b"tEXt")?;
        let (data, rest) = text.split_at_checked(len)?;
        rest.get(..4)?; // The chunk includes a CRC.
        data.strip_prefix(b"Comment\0")?
    };
    PREVIEW_BLACKS.iter().position(|text| text.as_bytes() == comment).map(|rich| rich == 1)
}

/// A JPEG segment's payload and the bytes after it. The length includes its own two bytes.
fn jpeg_segment(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let len = usize::from(u16::from_be_bytes(bytes.get(2..4)?.try_into().ok()?));
    let (segment, rest) = bytes.get(2..)?.split_at_checked(len)?;
    Some((segment.get(2..)?, rest))
}

/// Whether the saved preview `bytes` shows file `key` as a frame does now that has the active color
/// settings and shows pure CMYK black as RGB black when `rich_black` is set. A preview of which
/// nothing was ever known, as one of a document just opened, counts as made with the color settings it is
/// first drawn in.
fn preview_shows_now(key: &str, bytes: &Arc<Vec<u8>>, rich_black: bool) -> bool {
    let cms = vectorcraft_color::cms::active();
    let (id, now) = (file_preview(key, bytes), preview_colors(&cms));
    let same_colors = lock(&PREVIEW_COLORS).shows_now(id, now);
    same_colors && preview_black(bytes).unwrap_or(false) == rich_black
}

/// How a bitmap's images are drawn: (marked when undecoded, smoothed
/// ([`crate::RenderOptions::image_smoothing`]), image masks kept hard), and whether the art's pure
/// CMYK black shows as RGB black.
type Images = (bool, (bool, bool), bool, bool);

/// What a bitmap's art was drawn with from outside its file: the plug-in revision
/// ([`crate::effects::plugin_revision`]) when the file draws a plug-in effect, and the fonts and
/// hyphenation exceptions ([`vectorcraft_text::shared_layout_inputs`], which leaves out the
/// composite fonts lent on the thread drawing the frame: the file's own are lent while it draws)
/// when it draws type ([`reads_outside`]), the stroke trimming key, and whether the files linked
/// to it were found ([`vectorcraft_doc::placed_document::stand_ins_revision`]). All are taken
/// before the art is drawn. A bitmap whose inputs have changed since, also while it was drawn,
/// is made again, and shown until the new one is ready. A bitmap scaled from the file's saved
/// preview reads none of these. It records whether it stands in for a file that could not be read
/// ([`Bitmaps::keep_drawn`]) and becomes out of date when its read pause ends. A bitmap drawn
/// without an image for want of memory for its inks is never up to date, so the image is drawn once
/// there is memory.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Inputs {
    plugins: Option<u64>,
    fonts: Option<u64>,
    /// The stroke trimming key ([`crate::effects::stroke::trim_key`]) for a
    /// bitmap drawn from its file.
    trim: Option<u64>,
    /// The revision of the art that stands in while a linked file is gone, for a bitmap drawn from
    /// its file.
    stand_ins: Option<u64>,
    /// The number of ended read pauses when drawing began, if it showed art with a paused read.
    ended_pauses: Option<u64>,
    /// Scaled from the preview because the file could not be read.
    unread: bool,
    /// Drawn without a CMYK image, for want of memory for its inks
    /// ([`DecodeFailures::no_memory_for_inks`](crate::DecodeFailures::no_memory_for_inks)).
    no_inks: bool,
    /// Drawn from art that holds objects that can place images ([`ReadDocument::holds_image_places`]).
    image_places: bool,
    /// The contour gradients in the pixels that were not drawn at their resolution.
    contours: ContourCounts,
    /// The [`shown_key`] without a preview, for a bitmap drawn from its file: beside another saved
    /// preview the file shows the same ([`Bitmaps::adopt`]).
    from_file: Option<u64>,
}

impl Inputs {
    /// Are the recorded inputs current, and was there memory for the inks of the images?
    fn current(self) -> bool {
        !self.no_inks
            && self.plugins.is_none_or(|r| r == crate::effects::plugin_revision())
            && self.fonts.is_none_or(|g| g == vectorcraft_text::shared_layout_inputs())
            && self.trim.is_none_or(|g| g == trim_key())
            && self.stand_ins.is_none_or(|g| g == vectorcraft_doc::placed_document::stand_ins_revision())
            && self.ended_pauses.is_none_or(|n| n == pauses_ended())
    }
}

/// The plug-in revision, layout inputs, stroke trimming key and stand-in revision at one time
/// ([`Inputs`]).
type InputsNow = (u64, u64, u64, u64);

struct Bitmap {
    pm: Arc<Pixmap>,
    step: f64,
    used: u64,
    inputs: Inputs,
}

#[derive(Default)]
struct Bitmaps {
    map: HashMap<BitmapKey, Bitmap>,
    clock: u64,
    bytes: usize,
}

static BITMAPS: LazyLock<Mutex<Bitmaps>> = LazyLock::new(Default::default);
/// Bitmaps being made, and files being read ([`read_key`]).
static PENDING: LazyLock<Mutex<HashSet<BitmapKey>>> = LazyLock::new(Default::default);
/// Bitmaps asked for again while being made.
static RETRY: LazyLock<Mutex<HashSet<BitmapKey>>> = LazyLock::new(Default::default);
/// Signaled, under [`PENDING`]'s lock, when the last bitmap being made stops being pending.
static IDLE: Condvar = Condvar::new();
/// Bitmaps that could not be made (neither the file nor a preview could be read): not asked for
/// again.
static FAILED: LazyLock<Mutex<HashSet<BitmapKey>>> = LazyLock::new(Default::default);
/// Bitmaps made but not kept, past [`MAX_BYTES`]: their files draw exactly at those zoom steps.
static UNKEPT: LazyLock<Mutex<HashSet<BitmapKey>>> = LazyLock::new(Default::default);
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// The files of the last [`MADE_KEPT`] bitmaps made, each with the [`generation`] it gave.
static MADE: LazyLock<Mutex<VecDeque<(u64, String)>>> = LazyLock::new(Default::default);
/// How many bitmaps [`MADE`] keeps.
const MADE_KEPT: usize = 256;
/// What came of reading each file for the art that effects and live objects make of it, by
/// [`unread_key`].
static FILE_READS: LazyLock<Mutex<HashMap<(String, String), FileReads>>> = LazyLock::new(Default::default);
/// The most times a file is read in the background after its read was let go, so that files too
/// large to be kept read together are not read without end.
const MOST_READS: u32 = 32;
/// The most files [`FILE_READS`] tells of: more than a document shows at once.
const FILE_READS_KEPT: usize = 65_536;
/// Each background read of a file that has begun (true) or waits for another to end (tests).
#[cfg(test)]
static ARRIVED: Mutex<Vec<(String, bool)>> = Mutex::new(vec![]);
/// Signaled when [`ARRIVED`] grows.
#[cfg(test)]
static ARRIVES: Condvar = Condvar::new();
/// How many bitmaps and reads of each file were asked for (tests).
#[cfg(test)]
static SCHEDULED: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Default::default);
/// The files whose bitmaps [`schedule`] makes on the calling thread, as where no worker starts
/// (tests).
#[cfg(test)]
static MADE_HERE: LazyLock<Mutex<std::collections::HashSet<String>>> = LazyLock::new(Default::default);

/// Make the bitmaps of file `key` on the thread that schedules them (tests).
#[cfg(test)]
pub(crate) fn make_here_for(key: &str) {
    lock(&MADE_HERE).insert(key.to_string());
}

#[cfg(test)]
thread_local! {
    /// Called once after a bitmap's inputs are stamped and its art is drawn on this thread.
    static AFTER_DRAW: Cell<Option<Box<dyn FnOnce()>>> = const { Cell::new(None) };
}

/// Call `f` once after the next bitmap's art is drawn on this thread.
#[cfg(test)]
pub(crate) fn after_draw(f: impl FnOnce() + 'static) {
    AFTER_DRAW.set(Some(Box::new(f)));
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // The caches stay whole if a holder panicked (entries are only inserted and removed).
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Changes when a bitmap or a placed-file read is ready for the canvas ([`made_between`]).
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// The visible file keys affected by bitmap or file reads after [`generation`] `from`, up to `to`.
/// A canvas drawn at `from` draws again where they show ([`crate::placed_area`]).
/// None when they are no longer known (the generation changed more than [`MADE_KEPT`] times since).
pub fn made_between(from: u64, to: u64) -> Option<HashSet<String>> {
    let made = lock(&MADE);
    let oldest = made.front().map_or(u64::MAX, |(g, _)| *g);
    if to > from && oldest > from.saturating_add(1) {
        return None;
    }
    Some(made.iter().filter(|(g, _)| *g > from && *g <= to).map(|(_, key)| key.clone()).collect())
}

/// The key that the document on screen has for the file that shows file `key`: `key` itself, or for
/// a file placed in another ([`PlacedDocument::within`]) that of the outermost one, without the
/// number that the names of its resources can have ([`unnumbered`]).
fn outermost(key: &str) -> &str {
    let inner = key.trim_start_matches(RESOURCE_PREFIX);
    if inner.len() == key.len() {
        return key;
    }
    let outer = inner.split('/').next().unwrap_or(inner);
    unnumbered(outer).unwrap_or(outer)
}

/// A bitmap or the read of file `key` is ready: the generation changes, and [`MADE`] records which
/// file of the document changed it ([`outermost`]). Both happen under [`MADE`]'s lock, so a
/// generation read is in [`MADE`] by the time [`made_between`] reads it.
fn made(key: &str) {
    let mut made = lock(&MADE);
    let g = GENERATION.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    made.push_back((g, outermost(key).to_owned()));
    while made.len() > MADE_KEPT {
        made.pop_front();
    }
}

/// Are bitmaps being made, or files read, in the background?
pub fn busy() -> bool {
    !lock(&PENDING).is_empty() || lock(&NESTED).reading > 0
}

/// Bitmap `key` stops being pending; when none is left, [`IDLE`] is signaled.
fn finish(key: &BitmapKey) {
    let mut pending = lock(&PENDING);
    lock(&RETRY).remove(key);
    pending.remove(key);
    if pending.is_empty() {
        IDLE.notify_all();
    }
}

/// Wait for pending bitmaps and placed-file reads.
#[cfg(test)]
pub(crate) fn wait_idle() {
    let mut pending = lock(&PENDING);
    while !pending.is_empty() {
        pending = IDLE.wait(pending).unwrap_or_else(PoisonError::into_inner);
    }
    drop(pending);
    let mut nested = lock(&NESTED);
    while nested.reading > 0 {
        nested = NESTED_IDLE.wait(nested).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Is a bitmap of file `key` being made?
#[cfg(test)]
pub(crate) fn pending_for(key: &str) -> bool {
    lock(&PENDING).iter().any(|k| k.0 == key)
}

/// How many bitmaps of file `key` were asked for.
#[cfg(test)]
pub(crate) fn scheduled(key: &str) -> usize {
    lock(&SCHEDULED).get(key).copied().unwrap_or(0)
}

/// Mark the bitmaps of `object`'s file (`blob`) at zoom `step`, with and without marks on undecoded
/// images, as not kept past [`MAX_BYTES`].
#[cfg(test)]
pub(crate) fn mark_unkept(object: &PlacedDocument, blob: &ImageBlob, step: f64) {
    for mark in [false, true] {
        for (smooth, hard) in [(false, false), (false, true), (true, false), (true, true)] {
            let shown = shown_key(&vectorcraft_color::cms::active(), object, Some(blob));
            for (shrunk, rich) in [(false, false), (false, true), (true, false), (true, true)] {
                lock(&UNKEPT).insert((object.key.clone(), step.to_bits(), (mark, (smooth, shrunk), hard, rich), shown, trims_inner_lobes()));
            }
        }
    }
}

/// Record that a draft can change the art of file `key`, as when a read of it found so.
#[cfg(test)]
pub(crate) fn mark_draft_sensitive(key: &str) {
    lock(&DRAFT_SENSITIVE).insert(key.to_string(), true);
}

/// `object`'s file (`blob`) as a bitmap of `step` device pixels per point, made here and now.
#[cfg(test)]
pub(crate) fn bitmap(object: &PlacedDocument, blob: &ImageBlob, step: f64, mark_undecoded_images: bool) -> Option<Pixmap> {
    make(&mut Renderer::new(), object, blob, step, (mark_undecoded_images, (true, false), true, false)).map(|(pm, _)| pm)
}

/// The zoom step for `scale` device pixels per point: the power of two at or above it.
pub(crate) fn step(scale: f64) -> Option<f64> {
    (scale.is_finite() && scale > 0.0).then(|| 2f64.powf(scale.log2().ceil()).max(MIN_STEP))
}

impl Bitmaps {
    /// Bitmap `k`, with what its art was drawn with from outside its file.
    fn get(&mut self, k: &BitmapKey) -> Option<(Arc<Pixmap>, Inputs)> {
        self.clock += 1;
        let clock = self.clock;
        let b = self.map.get_mut(k)?;
        b.used = clock;
        Some((b.pm.clone(), b.inputs))
    }

    /// Keep a bitmap drawn from the file beside another saved preview as bitmap `k` too, when there is
    /// no bitmap `k`. `from_file` is what [`Inputs::from_file`] of such a bitmap is.
    fn adopt(&mut self, k: &BitmapKey, from_file: u64) {
        if self.map.contains_key(k) {
            return;
        }
        let same = |other: &BitmapKey| (&other.0, other.1, other.2, other.4) == (&k.0, k.1, k.2, k.4);
        let Some(b) = self.map.iter().find(|(other, b)| b.inputs.from_file == Some(from_file) && same(other)).map(|(_, b)| b) else {
            return;
        };
        let size = b.pm.width() as usize * b.pm.height() as usize * 4;
        if self.bytes + size > MAX_BYTES {
            return;
        }
        self.clock += 1;
        let adopted = Bitmap { pm: b.pm.clone(), step: b.step, used: self.clock, inputs: b.inputs };
        self.bytes += size;
        self.map.insert(k.clone(), adopted);
    }

    /// The nearest zoom step for the same file, image options and color context. Prefer the
    /// requested trimming setting. An exact preview yields only if there is a cross-setting render,
    /// and never to one that lacks an image for want of memory for its inks. The bitmap with its zoom
    /// step and inputs, which tell whether it lacks such an image and count its contour gradients.
    fn nearest(&mut self, key: &BitmapKey, has_exact_preview: bool) -> Option<(Arc<Pixmap>, f64, Inputs)> {
        let (name, step, images, colors, trim) = key;
        let step = f64::from_bits(*step);
        let candidates = self.map.iter().filter(|((k, _, m, c, t), b)| {
            let suits = if has_exact_preview { b.inputs.trim.is_some() && !b.inputs.no_inks } else { b.inputs.trim.is_some() || t == trim };
            k == name && m == images && c == colors && suits
        });
        if has_exact_preview && !candidates.clone().any(|((_, _, _, _, t), _)| t != trim) {
            return None;
        }
        let selected = candidates
            .min_by(|((_, _, _, _, ta), a), ((_, _, _, _, tb), b)| {
                (ta != trim).cmp(&(tb != trim)).then_with(|| (a.step / step).log2().abs().total_cmp(&(b.step / step).log2().abs()))
            })
            .map(|(k, _)| k.clone())?;
        let b = self.map.get_mut(&selected)?;
        self.clock += 1;
        b.used = self.clock;
        Some((b.pm.clone(), b.step, b.inputs))
    }

    /// The bitmap to display, whether to read its file again, and the displayed bitmap's inputs. Keep
    /// the exact read result current in the cache even when an older render supplies the pixels.
    fn for_display(&mut self, key: &BitmapKey) -> Option<(Arc<Pixmap>, bool, Inputs)> {
        let (exact, inputs) = self.get(key)?;
        let (pm, drawn) = if inputs.unread
            && let Some((rendered, _, drawn)) = self.nearest(key, true)
        {
            (rendered, drawn)
        } else {
            (exact, inputs)
        };
        Some((pm, !inputs.current(), drawn))
    }

    /// Keep bitmap `k`, drawn from its file, when the file can't be read to make it again: it
    /// records the plug-in revision, layout inputs, stroke trimming key and stand-in revision read
    /// before the attempt where it recorded them before, so changes during the attempt still make
    /// it out of date. It also records the pause after the failed read. One without an image for
    /// want of memory for its inks counts as up to date during the pause,
    /// since the image can't be drawn without the file. Return its updated inputs, or `None` when
    /// there is no such bitmap, or it was itself scaled from the preview, or it lacks an image and
    /// there is a `preview` to replace it.
    fn keep_drawn(
        &mut self,
        k: &BitmapKey,
        (plugins, fonts, trim, stand_ins): InputsNow,
        preview: bool,
        ended_pauses: Option<u64>,
    ) -> Option<Inputs> {
        let b = self.map.get_mut(k).filter(|b| !(b.inputs.unread || preview && b.inputs.no_inks))?;
        self.clock += 1;
        b.inputs.no_inks = false;
        b.inputs.plugins = b.inputs.plugins.map(|_| plugins);
        b.inputs.fonts = b.inputs.fonts.map(|_| fonts);
        b.inputs.trim = b.inputs.trim.map(|_| trim);
        b.inputs.stand_ins = b.inputs.stand_ins.map(|_| stand_ins);
        b.inputs.ended_pauses = ended_pauses.or_else(|| b.inputs.ended_pauses.map(|_| pauses_ended()));
        b.used = self.clock;
        Some(b.inputs)
    }

    /// Whether bitmap `k` made again as `pm` with `inputs` still lacks an image for want of memory
    /// for its inks, and shows the same pixels as before.
    fn still_lacks_inks(&self, k: &BitmapKey, (pm, inputs): &(Pixmap, Inputs)) -> bool {
        inputs.no_inks && self.map.get(k).is_some_and(|b| b.inputs.no_inks && b.pm.data_as_u8_slice() == pm.data_as_u8_slice())
    }

    /// Keep `pm`, drawn with `inputs`, as bitmap `k` (in place of an older one), and past `budget`
    /// bytes drop the bitmaps drawn least recently, but not those drawn or made since clock `keep`
    /// (when the frame that asked for `k` began), which stay even past it. When the bitmaps would
    /// still be past `max` bytes, `k` is not kept: false.
    fn insert(&mut self, k: BitmapKey, (pm, inputs): (Pixmap, Inputs), step: f64, keep: u64, (budget, max): (usize, usize)) -> bool {
        self.clock += 1;
        let size = pm.width() as usize * pm.height() as usize * 4;
        self.bytes += size;
        if let Some(old) = self.map.insert(k.clone(), Bitmap { pm: Arc::new(pm), step, used: self.clock, inputs }) {
            self.bytes = self.bytes.saturating_sub(old.pm.width() as usize * old.pm.height() as usize * 4);
        }
        while self.bytes > budget {
            let Some(k) = self.map.iter().filter(|(key, b)| b.used <= keep && **key != k).min_by_key(|(_, b)| b.used).map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(b) = self.map.remove(&k) {
                self.bytes = self.bytes.saturating_sub(b.pm.width() as usize * b.pm.height() as usize * 4);
            }
        }
        if self.bytes <= max {
            return true;
        }
        if self.map.remove(&k).is_some() {
            self.bytes = self.bytes.saturating_sub(size);
        }
        false
    }
}

/// What a bitmap is made from.
struct Job {
    key: BitmapKey,
    object: PlacedDocument,
    blob: ImageBlob,
    step: f64,
    /// The bitmap clock when the frame that asked for it began ([`Bitmaps::insert`]). For the read
    /// of a file, its [`reads_state`] when it was asked for.
    keep: u64,
    /// The scheduler's file-access scope, which the worker runs the job in.
    scope: Option<Scoped>,
    /// The color context the requesting frame used to key this bitmap.
    cms: Arc<vectorcraft_color::cms::Cms>,
    /// The bitmap's [`Inputs::from_file`] when it is drawn from the file. 0 for the read of a file.
    from_file: u64,
}

/// Device pixels per point of `object`'s box its preview `bytes` have.
fn preview_density(object: &PlacedDocument, bytes: &[u8]) -> f64 {
    vectorcraft_doc::placed_document::image_size(bytes).map_or(0.0, |(w, _)| w as f64 / object.width.max(1e-9))
}

thread_local! {
    /// How deep inside placed documents this thread is drawing.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    static PLACEMENT_PATH: Cell<u64> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// The placed documents inside placed documents this thread has drawn from their files.
    pub(crate) static EXPANDED: Cell<u64> = const { Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// The deepest this thread has drawn inside placed documents since [`reset_deepest`].
    static DEEPEST: Cell<usize> = const { Cell::new(0) };
}

/// Start counting how deep this thread draws inside placed documents ([`deepest`]).
#[cfg(test)]
pub(crate) fn reset_deepest() {
    DEEPEST.with(|d| d.set(0));
}

/// The deepest this thread has drawn inside placed documents since [`reset_deepest`].
#[cfg(test)]
pub(crate) fn deepest() -> usize {
    DEEPEST.with(Cell::get)
}

/// While alive: drawing inside a placed document, one level deeper.
struct Inside(u64);

impl Inside {
    /// Inside placed file `key`, whose key is kept while it is the outermost one ([`HOST`]).
    fn of(key: &str, identity: u64) -> Self {
        if depth() == 0 {
            HOST.set(Some(key.to_string()));
        }
        let before = Self::enter();
        PLACEMENT_PATH.set(identity);
        before
    }

    fn enter() -> Self {
        DEPTH.with(|d| d.set(d.get() + 1));
        #[cfg(test)]
        DEEPEST.with(|d| d.set(d.get().max(depth())));
        Inside(placement_path())
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        PLACEMENT_PATH.set(self.0);
        if depth() == 0 {
            HOST.set(None);
        }
    }
}

/// While alive, this thread works at another depth ([`depth`]); it holds the depth put back when
/// dropped.
struct AtDepth(usize);

impl AtDepth {
    fn set(depth: usize) -> Self {
        Self(DEPTH.replace(depth))
    }
}

impl Drop for AtDepth {
    fn drop(&mut self) {
        DEPTH.set(self.0);
    }
}

thread_local! {
    /// The outermost placed file that this thread is drawing inside, by the key that the document
    /// drawn shows it by.
    static HOST: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Whether this thread draws or measures a canvas frame whose exact reads go to a worker
    /// ([`CanvasReads`]).
    static CANVAS: Cell<bool> = const { Cell::new(false) };
    /// Whether this thread draws or measures a canvas frame, also one that reads files at once, as in
    /// the browser ([`CanvasReads::frame`]).
    static CANVAS_FRAME: Cell<bool> = const { Cell::new(false) };
    /// [`stand_ins`].
    static STAND_INS: Cell<u64> = const { Cell::new(0) };
    /// The files, by [`unread_key`], that the render or export of this number ([`output_reads`]) has had
    /// read at once for effects and live objects ([`tries_again`]).
    static TRIED: RefCell<(u64, HashSet<(String, String)>)> = RefCell::default();
    /// Whether this thread draws or reads for a later canvas frame ([`CanvasReads::for_canvas`]).
    static FOR_CANVAS: Cell<bool> = const { Cell::new(false) };
    /// How many times drawing on this thread starts or encounters a paused file read or uses a
    /// pattern tile with unread files for a canvas frame.
    static PAUSED_READS: Cell<u64> = const { Cell::new(0) };
}

/// While alive, controls whether exact placed-file reads go to a worker ([`read_later`]).
/// Pattern tiles and sampled art inherit the frame's setting. A file that can't be read is tried once
/// while the outermost one is alive, or once for the export it belongs to ([`OutputReads`]).
#[must_use]
pub(crate) struct CanvasReads {
    /// Whether reads went to a worker before.
    later: bool,
    /// Whether what was drawn before was for a later canvas frame ([`Self::for_canvas`]).
    for_canvas: bool,
    /// Whether what was drawn before was a canvas frame ([`Self::frame`]).
    canvas_frame: bool,
    _output: OutputReads,
}

impl CanvasReads {
    /// Defers reads for a native canvas frame ([`RenderOptions::progressive_placed`]) and
    /// inherits deferral from the enclosing frame.
    pub(crate) fn of(opts: &RenderOptions) -> Self {
        Self::frame(opts.progressive_placed, !cfg!(target_arch = "wasm32"))
    }

    /// For a canvas frame when `progressive`, whose reads go to a worker when it `defers` them. What
    /// is drawn inside a canvas frame belongs to it.
    pub(crate) fn frame(progressive: bool, defers: bool) -> Self {
        let reads = Self::set(reads_later() || (progressive && defers));
        CANVAS_FRAME.set(reads.canvas_frame || progressive);
        reads
    }

    fn set(later: bool) -> Self {
        Self { later: CANVAS.replace(later), for_canvas: FOR_CANVAS.get(), canvas_frame: CANVAS_FRAME.get(), _output: OutputReads::begin() }
    }

    /// Reads files at once for a bitmap or a file that a canvas frame asked for. A file that could not
    /// be read is tried again only once [`NESTED_READS_PAUSE`] is over ([`tries_again`]).
    fn for_canvas() -> Self {
        let reads = Self::set(false);
        FOR_CANVAS.set(true);
        reads
    }
}

impl Drop for CanvasReads {
    fn drop(&mut self) {
        CANVAS.set(self.later);
        FOR_CANVAS.set(self.for_canvas);
        CANVAS_FRAME.set(self.canvas_frame);
    }
}

/// Whether the render on this thread, which reads files at once, reads `p`'s file (`blob`) again when
/// the last read could not read it or a file placed in it: once in each render, or once in all the
/// renders of an export ([`OutputReads`]). A canvas frame that reads files at once does not, since that
/// would read it in every frame.
fn tries_again(p: &PlacedDocument) -> bool {
    if CANVAS_FRAME.get() && !FOR_CANVAS.get() {
        return false;
    }
    let first = output_reads().is_none_or(|output| {
        TRIED.with_borrow_mut(|(of, tried)| {
            if std::mem::replace(of, output) != output {
                tried.clear();
            }
            tried.insert(unread_key(p))
        })
    });
    first && holds_unreadable(p)
}

/// Whether exact placed-file reads go to a worker ([`CanvasReads`]).
pub(crate) fn reads_later() -> bool {
    CANVAS.get()
}

/// Counts draws that fall back while a placed-file read is pending or paused.
/// Rasters drawn during these reads can be refreshed when the art becomes available.
pub(crate) fn stand_ins() -> u64 {
    STAND_INS.get()
}

/// A placed file's key and linked path, whether the file placing it stores only its preview, and
/// whether it is read for effects and live objects, with the files placed in it ([`read_file`]).
type NestedKey = (String, String, bool, bool);

/// Placed files requested by canvas frames.
#[derive(Default)]
struct NestedReads {
    files: HashMap<NestedKey, NestedRead>,
    /// How many of them are being read or wait for a worker.
    reading: usize,
    /// When each pause of [`NESTED_READS_PAUSE`] that has not been counted yet ends, in order.
    pauses: VecDeque<u64>,
    /// [`pauses_ended`].
    ended: u64,
    /// The files of the document drawn that show the preview of a file whose read failed, each with
    /// when the first of the pauses after those reads ends. Up to [`MAX_NESTED_FILES`].
    waiting: HashMap<String, u64>,
}

impl NestedReads {
    /// Counts the pauses that have ended by now. The generation changes for each file of a document
    /// that waits for one of them, so that a screen draws it again and asks for its files.
    fn count_ended(&mut self) {
        let now = crate::clock::now();
        let over = self.pauses.partition_point(|end| *end <= now);
        self.pauses.drain(..over);
        self.ended = self.ended.wrapping_add(over as u64);
        self.waiting.retain(|host, end| {
            let waits = *end > now;
            if !waits {
                made(host);
            }
            waits
        });
    }
}

/// Have `host`, a file of the document drawn, drawn again at `end`, or before, when a pause it waits for
/// already ends earlier ([`NestedReads::waiting`]).
fn wait_for_pause(waiting: &mut HashMap<String, u64>, host: String, end: u64) {
    if waiting.len() < MAX_NESTED_FILES || waiting.contains_key(&host) {
        waiting.entry(host).and_modify(|first| *first = end.min(*first)).or_insert(end);
    }
}

/// Have `host` drawn again once the pause after the last read of the file of `key` ends.
fn wait_for_file(host: String, key: &NestedKey) {
    let mut nested = lock(&NESTED);
    let NestedReads { files, waiting, .. } = &mut *nested;
    if let Some(file) = files.get(key).filter(|file| !file.reading) {
        wait_for_pause(waiting, host, file.last_read.saturating_add(NESTED_READS_PAUSE));
    }
}

/// Have `host` drawn again once the first of the pauses begun so far ends, when its bitmap, made with
/// `inputs`, shows a file whose read is paused: the bitmap is out of date then ([`pauses_ended`]), and is
/// made again. The pauses that end within [`PAUSES_TOGETHER`] of the first count as one. When none is
/// left, a pause begins here: a bitmap that stays because its own file can't be parsed, or may not be
/// read, begins none itself ([`Bitmaps::keep_drawn`]).
fn wait_for_pauses(host: &str, inputs: Option<Inputs>) {
    let Some(shown) = inputs.and_then(|inputs| inputs.ended_pauses) else { return };
    let mut nested = lock(&NESTED);
    let NestedReads { pauses, waiting, ended, .. } = &mut *nested;
    if pauses.is_empty() && shown == *ended {
        pauses.push_back(crate::clock::now().saturating_add(NESTED_READS_PAUSE));
    }
    let Some(first) = pauses.front().copied() else { return };
    let together = first.saturating_add(PAUSES_TOGETHER);
    let end = pauses.iter().copied().take_while(|end| *end <= together).last().unwrap_or(first);
    wait_for_pause(waiting, host.to_owned(), end);
}

/// The file of the document drawn that shows `p` where this thread draws: the outermost file it draws
/// inside, or `p` itself.
fn shown_by(p: &PlacedDocument) -> String {
    HOST.with_borrow(|host| host.clone().unwrap_or_else(|| p.key.clone()))
}

/// Changes the [`generation`] for the files whose pause after a failed read has ended, so that a frame
/// drawn next shows them again and has them read again.
pub fn end_due_pauses() {
    lock(&NESTED).count_ended();
}

/// How long until the first pause ends that a file shown on screen waits for ([`end_due_pauses`]).
/// `None` when none does, and in the browser, which reads no linked file again.
pub fn next_pause_end() -> Option<std::time::Duration> {
    if cfg!(target_arch = "wasm32") {
        return None;
    }
    let first = lock(&NESTED).waiting.values().min().copied()?;
    let left = first.saturating_sub(crate::clock::now()).min(NESTED_READS_PAUSE);
    Some(std::time::Duration::from_micros(left))
}

/// The status of a placed-file read requested by a canvas frame.
#[derive(Default)]
struct NestedRead {
    reading: bool,
    /// The last attempt failed. A frame can request another read after [`NESTED_READS_PAUSE`].
    failed: bool,
    /// How many times it was read, since the last pause of [`NESTED_READS_PAUSE`].
    reads: u8,
    /// When the last read attempt ended, whether it succeeded or failed ([`crate::clock::now`]).
    last_read: u64,
    /// When the pause ends that followed the last failed read for a bitmap ([`read_for_bitmap`]).
    bitmap_pause: u64,
    /// When the pause ends that followed the last read for effects and live objects that failed or
    /// reached the retry limit ([`note_pause`]).
    reshaped_pause: u64,
    /// The files of the document drawn that show it, which draw again once it is read.
    hosts: HashSet<String>,
}

static NESTED: LazyLock<Mutex<NestedReads>> = LazyLock::new(Default::default);
/// Signaled under [`NESTED`]'s lock when the last placed-file read ends.
#[cfg(test)]
static NESTED_IDLE: Condvar = Condvar::new();
/// How many times workers read a placed file before a pause. The pause prevents redraw loops
/// when a frame's files exceed the cache capacity. During it, a frame parses the file itself when
/// its bytes are at hand, and shows its preview otherwise.
const MAX_NESTED_READS: u8 = 4;
/// The pause after a failed read or the last of [`MAX_NESTED_READS`] reads, in microseconds.
const NESTED_READS_PAUSE: u64 = 60_000_000;
/// How far apart the ends of pauses can be, in microseconds, for a bitmap to be made again once for all
/// of them ([`wait_for_pauses`]).
const PAUSES_TOGETHER: u64 = 1_000_000;
/// How many files [`NESTED`] holds before those not being read are forgotten.
const MAX_NESTED_FILES: usize = 4096;

/// A placed file for a worker to read.
struct NestedJob {
    object: PlacedDocument,
    blob: ImageBlob,
    /// As in [`read_later`].
    reshaped: bool,
    /// How many placed documents deep the frame draws where it asks ([`depth`]).
    depth: usize,
    /// The scope the frame reads files in, as in [`Job::scope`].
    scope: Option<Scoped>,
    cms: Arc<vectorcraft_color::cms::Cms>,
}

/// What [`read_later`] finds for a placed file.
enum Later {
    /// A worker reads it.
    Asked,
    /// The last read failed and [`NESTED_READS_PAUSE`] has not elapsed.
    Unreadable,
    /// It was read [`MAX_NESTED_READS`] times: no worker reads it again before the pause ends.
    ReadTooOften,
}

/// The [`NESTED`] entry of `p`, whose stored bytes are `blob`.
fn nested_key(p: &PlacedDocument, blob: &ImageBlob, reshaped: bool) -> NestedKey {
    (p.key.clone(), p.link.path.clone(), blob.is_proxy(), reshaped)
}

/// Requests a worker read for `p` unless a read is pending or paused. With `reshaped` the files
/// placed in it are read too, for the art that effects and live objects make of it ([`read_file`]).
fn read_later(p: &PlacedDocument, blob: &ImageBlob, reshaped: bool) -> Later {
    let key = nested_key(p, blob, reshaped);
    {
        let mut nested = lock(&NESTED);
        if nested.files.len() >= MAX_NESTED_FILES && !nested.files.contains_key(&key) {
            nested.files.retain(|_, file| file.reading);
        }
        let NestedReads { files, waiting, reading, .. } = &mut *nested;
        let file = files.entry(key).or_default();
        if file.failed {
            if crate::clock::now().saturating_sub(file.last_read) < NESTED_READS_PAUSE {
                wait_for_pause(waiting, shown_by(p), file.last_read.saturating_add(NESTED_READS_PAUSE));
                return Later::Unreadable;
            }
            file.failed = false;
        }
        if !file.reading && file.reads >= MAX_NESTED_READS {
            if crate::clock::now().saturating_sub(file.last_read) < NESTED_READS_PAUSE {
                return Later::ReadTooOften;
            }
            file.reads = 0;
        }
        file.hosts.insert(shown_by(p));
        if std::mem::replace(&mut file.reading, true) {
            return Later::Asked;
        }
        *reading += 1;
    }
    let scope = Some(capture_scope());
    let job = NestedJob { object: p.clone(), blob: blob.clone(), reshaped, depth: depth(), scope, cms: vectorcraft_color::cms::active() };
    #[cfg(not(target_arch = "wasm32"))]
    let job = match workers::submit(workers::Work::Nested(Box::new(job))) {
        Ok(()) | Err(workers::Work::Bitmap(_)) => return Later::Asked,
        Err(workers::Work::Nested(job)) => *job,
    };
    // No worker started: read here, as bitmaps are made here then.
    read_nested(job);
    Later::Asked
}

/// Whether [`NESTED_READS_PAUSE`] has elapsed since the file of `key` was read, and no read is pending.
fn pause_over(key: &NestedKey) -> bool {
    let nested = lock(&NESTED);
    nested.files.get(key).is_none_or(|file| !file.reading && crate::clock::now().saturating_sub(file.last_read) >= NESTED_READS_PAUSE)
}

/// How many pauses of placed files ([`NESTED_READS_PAUSE`]) have ended. A bitmap, pattern tile or
/// effect raster made with the preview of such a file is out of date once the number changes.
pub(crate) fn pauses_ended() -> u64 {
    let mut nested = lock(&NESTED);
    nested.count_ended();
    nested.ended
}

/// End the pauses of all files ([`NESTED_READS_PAUSE`]).
#[cfg(test)]
pub(crate) fn end_pauses() {
    let mut nested = lock(&NESTED);
    nested.files.values_mut().for_each(|file| {
        file.last_read = 0;
        file.bitmap_pause = 0;
        file.reshaped_pause = 0;
    });
    nested.pauses.iter_mut().for_each(|end| *end = 0);
    nested.waiting.values_mut().for_each(|end| *end = 0);
}

/// [`wait_for_pauses`] for a bitmap of `host` made now that shows a file whose read is paused.
#[cfg(test)]
pub(crate) fn wait_with_bitmap(host: &str) {
    let ended_pauses = Some(pauses_ended());
    wait_for_pauses(host, Some(Inputs { ended_pauses, ..Inputs::default() }));
}

/// Have a canvas frame that draws `depth` placed documents deep ask for `p`'s file (`blob`) for an
/// effect, and wait for the read: how many files placed in it were read.
#[cfg(test)]
pub(crate) fn files_read_from_depth(p: &PlacedDocument, blob: &ImageBlob, depth: usize) -> usize {
    let inside: Vec<Inside> = (0..depth).map(|_| Inside::of(&p.key, 0)).collect();
    let reads = CanvasReads::set(true);
    leave_reshaped_file(p, blob);
    drop(reads);
    drop(inside);
    wait_idle();
    lock(&FILE_READS).get(&unread_key(p)).map_or(0, |known| known.nested.len())
}

/// Read `job`'s file into the file cache. The generation changes for each file of a document that
/// shows it before the read stops being pending, so a screen that sees nothing pending sees the
/// change.
fn read_nested(mut job: NestedJob) {
    let _reads = CanvasReads::for_canvas();
    // The files placed in it are read up to the depth that the frame can show.
    let _depth = AtDepth::set(job.depth);
    let key = nested_key(&job.object, &job.blob, job.reshaped);
    let scope = job.scope.take();
    let mut found = false;
    // Whether a frame has the file read again after the pause ([`leave_reshaped_file`]).
    let mut again = false;
    let mut body = || {
        found = if job.reshaped {
            // [`wants_read`] tells of a file that could not be read; its saved preview is read then.
            read_file(&job.object, &job.blob, true);
            again = !wants_read(&job.object, true) && wants_read_after_pause(&job.object);
            true
        } else {
            read_in_turn(&job.object, &job.blob).is_some()
        };
    };
    let read_it = || match scope {
        Some(scoped) => scoped(&mut body),
        None => body(),
    };
    // A file whose reading panics keeps its preview.
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| vectorcraft_color::cms::with_active(job.cms.clone(), read_it))).is_ok();
    let done = ended && found;
    loop {
        let hosts = {
            let mut nested = lock(&NESTED);
            nested.count_ended();
            let NestedReads { files, reading, pauses, waiting, .. } = &mut *nested;
            let Some(file) = files.get_mut(&key) else { return };
            let hosts = std::mem::take(&mut file.hosts);
            if !done || hosts.is_empty() {
                file.reading = false;
                file.failed = !done;
                file.reads = file.reads.saturating_add(u8::from(done));
                file.last_read = crate::clock::now();
                if again {
                    file.reshaped_pause = file.last_read.saturating_add(NESTED_READS_PAUSE);
                }
                for host in hosts {
                    wait_for_pause(waiting, host, file.last_read.saturating_add(NESTED_READS_PAUSE));
                }
                if !done || again || file.reads >= MAX_NESTED_READS {
                    pauses.push_back(file.last_read.saturating_add(NESTED_READS_PAUSE));
                }
                *reading -= 1;
                #[cfg(test)]
                if *reading == 0 {
                    NESTED_IDLE.notify_all();
                }
                return;
            }
            if again {
                // A frame can draw them before this read counts as ended ([`wait_for_file`]).
                let end = crate::clock::now().saturating_add(NESTED_READS_PAUSE);
                hosts.iter().for_each(|host| wait_for_pause(waiting, host.clone(), end));
            }
            hosts
        };
        hosts.iter().for_each(|host| made(host));
    }
}

fn placement_path() -> u64 {
    PLACEMENT_PATH.get()
}

fn placement_identity(n: &Node, p: &PlacedDocument) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut key = DefaultHasher::new();
    (placement_path(), depth(), n.id, &p.key, p.link.page, p.bounding, p.page_box as u8).hash(&mut key);
    // The file-local placement transform survives shadow/knockout raster origins.
    p.xf.as_coeffs().map(f64::to_bits).hash(&mut key);
    key.finish()
}

fn depth() -> usize {
    DEPTH.with(Cell::get)
}

/// Is this thread drawing inside a placed document?
pub(crate) fn is_inside() -> bool {
    depth() > 0
}

/// How a frame draws art ([`Renderer::layer_mode`]): whether Layer Options apply (on screen;
/// exports and thumbnails ignore them), whether the art draws in Outline mode, and whether Show
/// Images in Outline Mode is on for it ([`Renderer::shows_outline_images`]). Layers are measured
/// in the mode they draw in, and placed documents are their crossed box in Outline mode without
/// Show Images in Outline Mode ([`vectorcraft_doc::placed_document::Crossed`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LayerMode {
    pub(crate) options: bool,
    pub(crate) outline: bool,
    pub(crate) images: bool,
}

thread_local! {
    /// The mode of the frame being drawn or measured on this thread ([`LayerMode::enter`]).
    static MODE: Cell<Option<LayerMode>> = const { Cell::new(None) };
}

impl LayerMode {
    /// How an export draws art: in Preview, without Layer Options.
    pub(crate) const EXPORT: Self = Self { options: false, outline: false, images: false };

    /// The mode layer `n` draws its art in when its Layer Options change it: a template layer stays
    /// in Preview in Outline mode (#1486), and a layer whose Preview is off draws in outline.
    /// `None` for other objects and for a layer that draws in this mode.
    pub(crate) fn inside(self, n: &Node) -> Option<Self> {
        let vectorcraft_doc::NodeKind::Layer { preview, template, .. } = &n.kind else { return None };
        if !self.options {
            return None;
        }
        let outline = if *template && self.outline {
            false
        } else if !preview && !template && !self.outline {
            true
        } else {
            return None;
        };
        Some(Self { outline, ..self })
    }

    /// The mode of the frame being drawn or measured on this thread, if any.
    pub(crate) fn now() -> Option<Self> {
        MODE.with(Cell::get)
    }

    /// Draw and measure in this mode on this thread until the guard returned is dropped.
    pub(crate) fn enter(self) -> InMode {
        let crossed = vectorcraft_doc::placed_document::Crossed::set(self.outline && !self.images);
        let brushes = vectorcraft_doc::placed_document::BrushOwners::name();
        InMode { was: MODE.with(|m| m.replace(Some(self))), _crossed: crossed, _brushes: brushes }
    }
}

/// While alive: art on this thread is drawn and measured in a [`LayerMode`], and the art made of a
/// placed document with the brushes of its file ([`vectorcraft_doc::placed_document::BrushOwners`]);
/// once dropped, in the mode before it.
#[must_use]
pub(crate) struct InMode {
    was: Option<LayerMode>,
    _crossed: vectorcraft_doc::placed_document::Crossed,
    _brushes: vectorcraft_doc::placed_document::BrushOwners,
}

impl Drop for InMode {
    fn drop(&mut self) {
        MODE.with(|m| m.set(self.was));
    }
}

/// Measure layer `n` in the mode its Layer Options draw it in, inside the mode on this thread
/// ([`LayerMode::inside`]), until the guard returned is dropped; `None` when that is the same mode.
pub(crate) fn enter_layer(n: &Node) -> Option<InMode> {
    LayerMode::now()?.inside(n).map(LayerMode::enter)
}

/// Render `art` of a placed document's file (`doc`, its resources) into `w`×`h` transparent
/// display-color pixels through `view`, matching exact placement in a display frame that shows pure
/// CMYK black as `rich_black` says ([`crate::RenderOptions::rich_black`]), with the placed documents
/// inside it one level deeper.
pub fn render_inside(
    r: &mut Renderer,
    doc: &vectorcraft_doc::Document,
    art: &Arc<Node>,
    w: u16,
    h: u16,
    view: Affine,
    rich_black: bool,
) -> Option<crate::Rendered> {
    render_inside_marked(r, doc, art, w, h, view, (false, (true, false), true, rich_black))
}

/// [`render_inside`], drawing images whose pixels can't be decoded as crossed boxes when
/// `mark_undecoded_images` is set ([`crate::RenderOptions::mark_undecoded_images`]), and images
/// smoothed as `smooth_images` and `smooth_shrunk_images` say ([`crate::RenderOptions::image_smoothing`]), and
/// black-and-white colorized images drawn magnified kept hard when `hard_image_masks` is set
/// ([`crate::RenderOptions::hard_image_masks`]), and pure CMYK black shown as RGB black when
/// `rich_black` is set ([`crate::RenderOptions::rich_black`]).
fn render_inside_marked(
    r: &mut Renderer,
    doc: &vectorcraft_doc::Document,
    art: &Arc<Node>,
    w: u16,
    h: u16,
    view: Affine,
    (mark_undecoded_images, (smooth_images, smooth_shrunk_images), hard_image_masks, rich_black): Images,
) -> Option<crate::Rendered> {
    let _inside = Inside::enter();
    let _reads = doc.use_prepared_placed_reads();
    // The file's own composite fonts, and none of a document drawn on this thread meanwhile.
    let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
    read_reshaped_files(&doc.symbol_boxes(), art);
    let opts =
        crate::RenderOptions { mark_undecoded_images, smooth_images, smooth_shrunk_images, hard_image_masks, rich_black, ..Default::default() };
    // Cached placements are used only in display frames. Keep the source document's mode for
    // effects, and use the display ink inherited by an exact placement in that frame.
    r.render_placed_node(doc, art, w, h, view, &opts)
}

/// `object`'s file (`blob`) as a bitmap of `step` device pixels per point of its box: from its
/// preview when that is all there is, is fine enough and shows the active color settings and the pure
/// CMYK black of `images` ([`preview_shows_now`]), else from the file (read again when needed; the
/// preview when it can't be). Images whose pixels can't be decoded are drawn as crossed boxes when its
/// first flag is set, and images are smoothed when its second is. With it, what the art read from
/// outside the file ([`Inputs`]), taken before the art is drawn.
fn make(r: &mut Renderer, object: &PlacedDocument, blob: &ImageBlob, step: f64, images: Images) -> Option<(Pixmap, Inputs)> {
    let (w, h) = (pixels(object.width * step), pixels(object.height * step));
    let preview = if blob.is_proxy() { Some(blob.bytes.clone()) } else { blob.proxy.clone() };
    let other_colors = preview.as_ref().is_some_and(|preview| !preview_shows_now(&object.key, preview, images.3));
    let wanted_file = !blob.is_proxy() || other_colors || step > preview_density(object, &blob.bytes) * 1.01;
    let stand_ins = Some(vectorcraft_doc::placed_document::stand_ins_revision());
    let (ended, paused) = (pauses_ended(), PAUSED_READS.get());
    let Some(e) = wanted_file.then(|| read_for_bitmap(object, blob, || read_in_turn(object, blob))).flatten() else {
        let ended_pauses = (PAUSED_READS.get() != paused).then_some(ended);
        return crate::paint::decode_pixmap_fit(&preview?, w, h).map(|pm| (pm, Inputs { unread: wanted_file, ended_pauses, ..Inputs::default() }));
    };
    draft_sensitive(&object.key, &e);
    let (draws_plugins, draws_type) = reads_outside(&e);
    let plugins = draws_plugins.then(crate::effects::plugin_revision);
    let fonts = draws_type.then(vectorcraft_text::shared_layout_inputs);
    let trim = Some(trim_key());
    let f = e.frame;
    let (sx, sy) = (w as f64 / f.width(), h as f64 / f.height());
    let view = Affine::scale_non_uniform(sx, sy) * Affine::translate((-f.x0, -f.y0));
    let failed = crate::decode_failures();
    // The renderer's own counts: this thread's also count each tile and raster made for the art, so
    // they would depend on which of those were kept from before.
    let before = r.stats.contours();
    let img = render_inside_marked(r, &e.doc, &e.art, w, h, view, images)?;
    let ended_pauses = (PAUSED_READS.get() != paused).then_some(ended);
    let no_inks = crate::DecodeFailures::since(failed).no_memory_for_inks();
    let contours = r.stats.contours_since(before);
    #[cfg(test)]
    if let Some(f) = AFTER_DRAW.take() {
        f();
    }
    let data = img.pixels.as_chunks::<4>().0.iter().map(|&[r, g, b, a]| vello_cpu::color::PremulRgba8 { r, g, b, a }).collect();
    let image_places = e.holds_image_places();
    // Remembered for a frame that finds the read let go already ([`ask_for_let_go_file`]).
    past_bitmap(object, &e);
    let inputs = Inputs { plugins, fonts, trim, stand_ins, ended_pauses, unread: false, no_inks, image_places, contours, from_file: None };
    Some((Pixmap::from_parts(data, w, h), inputs))
}

/// Whether the art read for a file (`e`) draws a plug-in effect and whether it draws type: in its
/// art, or in its symbols', patterns' or brushes' art. A placed document in it counts as both, since
/// its own file's art can have either.
fn reads_outside(e: &vectorcraft_doc::placed_document::ReadDocument) -> (bool, bool) {
    use crate::node_checks::{draws_type, holds_placed_document, holds_plugin_effect, holds_type};
    let placed = holds_placed_document(&e.art);
    let plugins = placed || holds_plugin_effect(&e.art) || crate::draws_plugin_effects(&e.doc);
    let text = placed || holds_type(&e.art) || draws_type(&e.doc);
    (plugins, text)
}

/// A bitmap side for `v` pixels (at least 1).
fn pixels(v: f64) -> u16 {
    v.round().clamp(1.0, MAX_SIDE) as u16
}

/// Make `job`'s bitmap and keep it (or remember that it was not kept), or remember that it can't
/// be made. The generation changes before the job stops being pending, so a screen that sees
/// nothing pending sees the change. It stays when a bitmap without an image, for want of memory
/// for the image's inks, comes out the same again ([`Bitmaps::still_lacks_inks`]). When the file can't be read and the bitmap drawn from it
/// before stays ([`Bitmaps::keep_drawn`]), its inputs are updated without changing the generation,
/// even when the saved preview is missing or cannot be decoded. The key is not marked as failed.
/// A bitmap asked for again while it is being made, and out of date when it is done (using the
/// kept bitmap's updated inputs when it stays), is made again before it stops being pending, up
/// to four makes in all. Returns true when a draw was refused and exact drawing should be used.
fn run(r: &mut Renderer, mut job: Job) -> bool {
    let mut exact = false;
    let scope = job.scope.take();
    let cms = job.cms.clone();
    let trim = job.key.4;
    let mut body = || {
        if job.key == read_key(&job.object) {
            read_file(&job.object, &job.blob, true);
            note_pause(&job.object, &job.blob);
            // The frame that asked drew without the file, also when something else read it before
            // this job began.
            if reads_state(&job.object) != job.keep {
                made(&job.key.0);
            }
            return finish(&job.key);
        }
        for attempt in 0..4 {
            let stand_ins = vectorcraft_doc::placed_document::stand_ins_revision();
            let inputs_before = (crate::effects::plugin_revision(), vectorcraft_text::shared_layout_inputs(), trim_key(), stand_ins);
            let (ended, paused) = (pauses_ended(), PAUSED_READS.get());
            let refused = refused_placed_expansions();
            let fresh = fresh_expansion_allowance();
            let placements = FRAME_EXPANSIONS.with_borrow(Clone::clone);
            let work_fallbacks = crate::fx::band_work_fallbacks();
            let mut bitmap = make(r, &job.object, &job.blob, job.step, job.key.2);
            // Do not replace a valid bitmap with one truncated by the enclosing frame.
            // With a fresh allowance the file itself is too large: use exact drawing, which
            // can show its saved previews, rather than repeatedly queueing an impossible bitmap.
            if refused_placed_expansions() != refused {
                if let Some(placements) = placements {
                    FRAME_EXPANSIONS.with_borrow_mut(|frame| *frame = Some(placements));
                    restore_refused_expansions(refused);
                    crate::fx::restore_band_work_fallbacks(work_fallbacks);
                }
                exact = true;
                if fresh && lock(&UNKEPT).insert(job.key.clone()) {
                    made(&job.key.0);
                }
                finish(&job.key);
                break;
            }
            if let Some((_, inputs)) = &mut bitmap {
                inputs.from_file = inputs.trim.map(|_| job.from_file);
            }
            let kept = bitmap
                .as_ref()
                .filter(|(_, inputs)| inputs.unread)
                .and_then(|(_, inputs)| lock(&BITMAPS).keep_drawn(&job.key, inputs_before, true, inputs.ended_pauses));
            let inputs = match (bitmap, kept) {
                (_, Some(inputs)) => Some(inputs),
                (Some(made_bitmap), None) => {
                    let inputs = made_bitmap.1;
                    // Telling the screen of it would draw it again, and ask for this bitmap again,
                    // for as long as memory is short.
                    let unchanged = lock(&BITMAPS).still_lacks_inks(&job.key, &made_bitmap);
                    if !lock(&BITMAPS).insert(job.key.clone(), made_bitmap, job.step, job.keep, (BUDGET, MAX_BYTES)) {
                        lock(&UNKEPT).insert(job.key.clone());
                    }
                    if !unchanged {
                        made(&job.key.0);
                    }
                    Some(inputs)
                }
                (None, None) => {
                    let ended_pauses = (PAUSED_READS.get() != paused).then_some(ended);
                    let kept = lock(&BITMAPS).keep_drawn(&job.key, inputs_before, false, ended_pauses);
                    if kept.is_none() {
                        lock(&FAILED).insert(job.key.clone());
                    }
                    kept
                }
            };
            wait_for_pauses(&job.key.0, inputs);
            let mut pending = lock(&PENDING);
            if lock(&RETRY).remove(&job.key) && inputs.is_some_and(|inputs| !inputs.current()) && attempt < 3 {
                continue;
            }
            pending.remove(&job.key);
            if pending.is_empty() {
                IDLE.notify_all();
            }
            break;
        }
    };
    let draw = || match scope {
        Some(scoped) => scoped(&mut body),
        None => body(),
    };
    // The bitmap shows the nested files, also when it is made on the thread drawing the frame.
    let _reads = CanvasReads::for_canvas();
    vectorcraft_color::cms::with_active(cms, || with_trim_inner_lobes(trim, draw));
    exact
}

#[cfg(not(target_arch = "wasm32"))]
mod workers {
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, LazyLock, Mutex};

    use super::{Job, NestedJob};

    /// What a worker does.
    pub(super) enum Work {
        /// Make a bitmap.
        Bitmap(Box<Job>),
        /// Read a placed file.
        Nested(Box<NestedJob>),
    }

    /// The queue the workers take jobs from; `None` when no worker could start.
    static QUEUE: LazyLock<Option<Mutex<Sender<Work>>>> = LazyLock::new(|| {
        let (tx, rx) = channel::<Work>();
        let rx = Arc::new(Mutex::new(rx));
        let n = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
        let mut started = 0;
        for i in 0..n {
            let rx = rx.clone();
            let spawned = std::thread::Builder::new().name(format!("vectorcraft-placed-{i}")).spawn(move || {
                let mut r = crate::Renderer::new();
                r.threads = 0;
                loop {
                    let work = super::lock(&rx).recv();
                    let job = match work {
                        Ok(Work::Bitmap(job)) => job,
                        Ok(Work::Nested(job)) => {
                            super::read_nested(*job);
                            continue;
                        }
                        Err(_) => break,
                    };
                    // A panic loses this bitmap, not the worker; it is not asked for again.
                    let key = job.key.clone();
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::run(&mut r, *job))).is_err() {
                        super::lock(&super::FAILED).insert(key.clone());
                        super::finish(&key);
                    }
                }
            });
            started += usize::from(spawned.is_ok());
        }
        (started > 0).then(|| Mutex::new(tx))
    });

    /// Hand `work` to a worker; back when there is none.
    pub(super) fn submit(work: Work) -> Result<(), Work> {
        match QUEUE.as_ref() {
            Some(q) => super::lock(q).send(work).map_err(|e| e.0),
            None => Err(work),
        }
    }
}

/// Make `job`'s bitmap in the background (here and now where there are no threads).
/// True if an inline make declined the bitmap and the caller should draw exactly.
fn schedule(job: Job) -> bool {
    {
        let mut pending = lock(&PENDING);
        if !pending.insert(job.key.clone()) {
            lock(&RETRY).insert(job.key.clone());
            return false;
        }
    }
    #[cfg(test)]
    {
        *lock(&SCHEDULED).entry(job.key.0.clone()).or_default() += 1;
        if lock(&MADE_HERE).contains(&job.key.0) {
            return run_here(job);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let job = match workers::submit(workers::Work::Bitmap(Box::new(job))) {
        Ok(()) => return false,
        Err(workers::Work::Bitmap(job)) => *job,
        Err(workers::Work::Nested(_)) => return false,
    };
    run_here(job)
}

/// [`run`] `job` on this thread. When it panics, its bitmap failed (it is not asked for again)
/// and stops being pending, and the panic goes on to the caller. As on a worker, the images it could
/// not draw are not counted in the frame that asked for it, which may show another bitmap.
fn run_here(job: Job) -> bool {
    let key = job.key.clone();
    let failures = crate::paint::DecodeMark::now();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut Renderer::new(), job)));
    failures.restore();
    match ran {
        Ok(exact) => exact,
        Err(panic) => {
            lock(&FAILED).insert(key.clone());
            finish(&key);
            std::panic::resume_unwind(panic);
        }
    }
}

/// Make the bitmap of `object`'s file (`blob`) at zoom `step` on this thread, as [`schedule`]
/// does where no worker starts, inside `scope`.
#[cfg(test)]
pub(crate) fn make_here(object: &PlacedDocument, blob: ImageBlob, step: f64, scope: Scoped) {
    let cms = vectorcraft_color::cms::active();
    let shown = shown_key(&cms, object, Some(&blob));
    let key = (object.key.clone(), step.to_bits(), (false, (true, false), true, false), shown, trims_inner_lobes());
    lock(&PENDING).insert(key.clone());
    let from_file = shown_key(&cms, object, None);
    run_here(Job { key, object: object.clone(), blob, step, keep: 0, scope: Some(scope), cms, from_file });
}

/// Whether a bitmap of file `key` is retained.
#[cfg(test)]
pub(crate) fn bitmap_kept_for(key: &str) -> bool {
    lock(&BITMAPS).map.keys().any(|k| k.0 == key)
}

/// Whether the bitmap is intentionally left to exact drawing.
#[cfg(test)]
pub(crate) fn bitmap_unkept_for(key: &str) -> bool {
    lock(&UNKEPT).iter().any(|k| k.0 == key)
}

/// Could a bitmap of file `key` not be made?
#[cfg(test)]
pub(crate) fn failed_for(key: &str) -> bool {
    lock(&FAILED).iter().any(|k| k.0 == key)
}

/// The cached or newly read art for `p`, up to the depth limit. Canvas frames defer pending
/// reads to a worker ([`CanvasReads`]).
fn read_placed(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<vectorcraft_doc::placed_document::ReadDocument>> {
    read_placed_at_depth(p, blob, depth())
}

fn read_placed_at_depth(p: &PlacedDocument, blob: &ImageBlob, depth: usize) -> Option<Arc<vectorcraft_doc::placed_document::ReadDocument>> {
    use vectorcraft_doc::placed_document::{full_bytes, full_bytes_cached, read, read_cached_same_file};
    if depth >= MAX_DEPTH {
        return None;
    }
    if !reads_later() {
        if depth == 0 {
            return read(p, &full_bytes_cached(p, blob)?);
        }
        // No turn is taken: art is drawn here also while another file is read in its turn.
        return read_for_bitmap(p, blob, || read(p, &full_bytes(p, blob)?));
    }
    let bytes = full_bytes_cached(p, blob);
    if depth == 0 {
        bytes.as_ref()?;
    }
    if let Some(read) = bytes.as_ref().and_then(|bytes| read_cached_same_file(p, bytes)) {
        return Some(read);
    }
    read_meanwhile(p, blob, &read_later(p, blob, false), bytes)
}

/// `p`'s file for a canvas frame that draws a placed document of its own document exactly, as pattern
/// tiles and proofing frames do, when only the preview is stored and the bytes are not at hand. A
/// worker reads the file, and `None` shows the preview until then. `None` too when the frame does not
/// defer its reads ([`reads_later`]). A read that ended meanwhile, or was made here because no worker
/// started, is given at once.
fn read_linked_later(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<ReadDocument>> {
    use vectorcraft_doc::placed_document::{full_bytes_cached, read_cached_same_file};
    if !reads_later() {
        return None;
    }
    // A worker was asked to parse bytes at hand ([`read_placed_at_depth`]).
    if let Some(bytes) = full_bytes_cached(p, blob) {
        return read_cached_same_file(p, &bytes);
    }
    read_meanwhile(p, blob, &read_later(p, blob, false), None)
}

/// What a canvas frame shows of `p`'s file (`blob`) after it asked for the file and `later` was the
/// answer: the read made here where no worker started, or one made now of `bytes`, those at hand, when
/// workers read the file too often. `None` shows its preview.
fn read_meanwhile(p: &PlacedDocument, blob: &ImageBlob, later: &Later, bytes: Option<Arc<Vec<u8>>>) -> Option<Arc<ReadDocument>> {
    use vectorcraft_doc::placed_document::{full_bytes_cached, read, read_cached_same_file};
    let found = match later {
        Later::Unreadable => return None,
        Later::Asked => full_bytes_cached(p, blob).and_then(|bytes| read_cached_same_file(p, &bytes)),
        Later::ReadTooOften => bytes.and_then(|bytes| read(p, &bytes)),
    };
    if found.is_none() {
        STAND_INS.set(STAND_INS.get().wrapping_add(1));
    }
    found
}

/// `p`'s file for a frame that draws it exactly in a draft, when it is not kept read and its bytes are
/// not at hand. A canvas frame has a worker read it and shows its preview until then; another frame
/// reads it now. A file that a frame found it could not read is not tried again in the draft
/// ([`DRAFT_TRIES`]).
fn read_for_draft(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<ReadDocument>> {
    use vectorcraft_doc::placed_document::{full_bytes, full_bytes_cached, read};
    let tried = lock(&DRAFT_TRIES).get(&unread_key(p)).copied();
    if tried == Some(true) {
        return None;
    }
    if !reads_later() {
        let bytes = full_bytes(p, blob);
        lock(&DRAFT_TRIES).insert(unread_key(p), bytes.is_none());
        return bytes.and_then(|bytes| read(p, &bytes));
    }
    // A worker was asked to parse bytes at hand ([`read_placed_at_depth`]).
    if full_bytes_cached(p, blob).is_some() {
        return None;
    }
    // A draft does not wait for the pause after the reads made before it.
    if tried.is_none()
        && let Some(file) = lock(&NESTED).files.get_mut(&nested_key(p, blob, false))
    {
        (file.failed, file.reads) = (false, 0);
    }
    let later = read_later(p, blob, false);
    lock(&DRAFT_TRIES).insert(unread_key(p), matches!(later, Later::Unreadable));
    read_meanwhile(p, blob, &later, None)
}

/// `p`'s file (`blob`) read for a background job, as [`vectorcraft_doc::placed_document::read_in_turn`]
/// does: a bitmap, an effect and a scan for plates that ask for one file at once have it read once.
fn read_in_turn(p: &PlacedDocument, blob: &ImageBlob) -> Option<Arc<ReadDocument>> {
    let waits = || {
        #[cfg(test)]
        arrived(&p.key, false);
    };
    vectorcraft_doc::placed_document::read_in_turn(p, blob, waits)
}

/// What `read` gives of `p`'s file (`blob`) for a bitmap. For a canvas bitmap, a file that is linked and
/// could not be read is not tried again before [`NESTED_READS_PAUSE`] is over, unless its bytes are at
/// hand by then, and the bitmap is made again after that ([`Inputs::ended_pauses`]).
fn read_for_bitmap(p: &PlacedDocument, blob: &ImageBlob, read: impl FnOnce() -> Option<Arc<ReadDocument>>) -> Option<Arc<ReadDocument>> {
    use vectorcraft_doc::placed_document::{could_not_be_read, full_bytes_cached};

    if !FOR_CANVAS.get() || !blob.is_proxy() {
        return read();
    }
    let key = nested_key(p, blob, false);
    let mark_paused = || PAUSED_READS.set(PAUSED_READS.get().wrapping_add(1));
    let missing = || full_bytes_cached(p, blob).is_none();
    let end = lock(&NESTED).files.get(&key).map_or(0, |file| file.bitmap_pause);
    if end > crate::clock::now() && missing() {
        mark_paused();
        return None;
    }
    let file = read();
    if file.is_none() && could_not_be_read(p) && missing() {
        let mut nested = lock(&NESTED);
        nested.count_ended();
        if nested.files.len() >= MAX_NESTED_FILES && !nested.files.contains_key(&key) {
            nested.files.retain(|_, file| file.reading);
        }
        let end = crate::clock::now().saturating_add(NESTED_READS_PAUSE);
        nested.files.entry(key).or_default().bitmap_pause = end;
        // In the browser the clock stays at zero, so these pauses have one end.
        if nested.pauses.back() != Some(&end) {
            nested.pauses.push_back(end);
        }
        drop(nested);
        mark_paused();
    }
    file
}

/// Record that a background read of file `key` has begun to load it (`loads`), or waits for another.
#[cfg(test)]
pub(crate) fn arrived(key: &str, loads: bool) {
    lock(&ARRIVED).push((key.to_string(), loads));
    ARRIVES.notify_all();
}

/// Wait until `count` background reads of file `key` have [`arrived`].
#[cfg(test)]
pub(crate) fn wait_arrived(key: &str, count: usize) {
    let mut reads = lock(&ARRIVED);
    while reads.iter().filter(|(k, _)| k == key).count() < count {
        reads = ARRIVES.wait(reads).unwrap_or_else(PoisonError::into_inner);
    }
}

/// How many times file `key` was loaded, of the reads that have [`arrived`].
#[cfg(test)]
pub(crate) fn loads(key: &str) -> usize {
    lock(&ARRIVED).iter().filter(|(k, loads)| k == key && *loads).count()
}

/// Read `p`'s file (`blob`) on this thread as a background job does for an effect ([`read_file`]).
#[cfg(test)]
pub(crate) fn read_for_effect(p: &PlacedDocument, blob: &ImageBlob) {
    read_file(p, blob, true);
}

thread_local! {
    /// The number of the draw of a pattern tile on this thread ([`tile_draw`]), and what the tile
    /// shows without having it read.
    static UNREAD: RefCell<Option<(u64, Unread)>> = const { RefCell::new(None) };
}

/// The keys of placed files that a pattern tile shows without having them read, each with whether
/// it can show the file only while its bytes are at hand too
/// ([`vectorcraft_doc::placed_document::bytes_read_again`]): one drawn as it is, of which only the
/// preview is stored. An effect makes art of the file's read alone.
pub(crate) type Unread = HashMap<String, bool>;

/// Run `draw`, which draws a pattern tile, and list the placed files that it draws from their saved
/// previews, or leaves out, because they are not read ([`out_of_date`]).
pub(crate) fn with_unread<T>(draw: impl FnOnce() -> T) -> (T, Unread) {
    /// The list of the tile around this one, put back when dropped, also when the draw panics.
    struct Outer(Option<(u64, Unread)>);
    impl Drop for Outer {
        fn drop(&mut self) {
            UNREAD.set(self.0.take());
        }
    }
    static DRAWS: AtomicU64 = AtomicU64::new(1);
    let outer = Outer(UNREAD.replace(Some((DRAWS.fetch_add(1, Ordering::Relaxed), Unread::new()))));
    let out = draw();
    let unread = UNREAD.take().map(|(_, unread)| unread).unwrap_or_default();
    drop(outer);
    note_all_unread(&unread);
    (out, unread)
}

/// The number of the draw of a pattern tile that this thread is in ([`with_unread`]), a new one each
/// time a tile is drawn; `None` outside tiles.
pub(crate) fn tile_draw() -> Option<u64> {
    UNREAD.with_borrow(|unread| unread.as_ref().map(|(draw, _)| *draw))
}

/// Is a pattern tile being drawn on this thread ([`with_unread`])?
fn draws_tile() -> bool {
    tile_draw().is_some()
}

/// The tile being drawn on this thread, if any, shows the file of `key` without having it read
/// ([`Unread`]).
fn note_unread(key: &str, needs_bytes: bool) {
    UNREAD.with_borrow_mut(|unread| {
        if let Some((_, unread)) = unread {
            *unread.entry(key.to_string()).or_insert(needs_bytes) &= needs_bytes;
        }
    });
}

/// Records `files` as unread in the enclosing pattern tile, if any. For a canvas frame, a tile
/// with unread files also counts as a paused read.
pub(crate) fn note_all_unread(files: &Unread) {
    if FOR_CANVAS.get() && !files.is_empty() {
        PAUSED_READS.set(PAUSED_READS.get().wrapping_add(1));
    }
    files.iter().for_each(|(key, needs_bytes)| note_unread(key, *needs_bytes));
}

/// Can the file of `key` be shown now ([`Unread`])?
fn can_show(key: &str, needs_bytes: bool) -> bool {
    use vectorcraft_doc::placed_document::{bytes_read_again, read_cached_key};
    read_cached_key(key).is_some_and(|read| !read.is_preview()) && (!needs_bytes || bytes_read_again(key).is_some())
}

/// Can one of `files` be shown now, so that a tile drawn without it is out of date?
fn any_read(files: &Unread) -> bool {
    files.iter().any(|(key, needs_bytes)| can_show(key, *needs_bytes))
}

/// The read mode and number of ended pauses when a pattern tile starts drawing. Outside a canvas frame
/// also the render or export it is drawn in ([`output_reads`]).
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct TileReads(bool, u64, Option<u64>);

/// The [`TileReads`] of a tile whose draw begins now.
pub(crate) fn tile_reads() -> TileReads {
    let canvas = reads_later() || CANVAS_FRAME.get() || FOR_CANVAS.get();
    TileReads(reads_later(), pauses_ended(), if canvas { None } else { output_reads() })
}

/// A tile with unread files is out of date when a file can be shown, a pause ends, or the read mode
/// changes. Outside a canvas frame, only the render or export that draws it uses it.
pub(crate) fn out_of_date(files: &Unread, reads: TileReads) -> bool {
    !files.is_empty() && (any_read(files) || reads != tile_reads())
}

/// What came of reading a file for the art that effects and live objects make of it.
#[derive(Default)]
struct FileReads {
    /// The read whose nested files have been read too.
    whole: Weak<ReadDocument>,
    /// The reads of those nested files, or of the saved preview of a file that could not be read,
    /// each gone once it is let go.
    nested: Vec<Weak<ReadDocument>>,
    /// The keys of the nested files of which only the preview is stored.
    nested_previews: Vec<String>,
    /// The keys of those of the files that could not be read, or are past the limits on them.
    unread: Vec<String>,
    /// Whether a file could not be read, other than one past the limits.
    failed: bool,
    /// How many times it was read in the background, [`MOST_READS`] once it could not be; from then
    /// on, only its saved preview is, as many times again.
    times: u32,
}

/// The [`PENDING`] entry of the read of `p`'s file: no bitmap has a zoom step of 0.
fn read_key(p: &PlacedDocument) -> BitmapKey {
    (p.key.clone(), 0, (false, (false, false), false, false), 0, false)
}

/// `p`'s file as read already, but not its saved preview.
fn read_of_file(p: &PlacedDocument) -> Option<Arc<ReadDocument>> {
    vectorcraft_doc::placed_document::read_cached(p).filter(|read| !read.is_preview())
}

/// Whether `p`'s file is still to be read ([`read_file`]): it is not read, or files can be placed in
/// it that were not read with it or have been let go since. In the `background`, false for a file
/// that could not be read, or that was read [`MOST_READS`] times.
fn wants_read(p: &PlacedDocument, background: bool) -> bool {
    let read = read_of_file(p);
    let known = lock(&FILE_READS);
    let Some(known) = known.get(&unread_key(p)) else {
        // Files placed in it are among its images.
        return read.is_none_or(|read| !read.doc.images.is_empty());
    };
    let again = !background || known.times < MOST_READS;
    match read {
        Some(read) if read.doc.images.is_empty() => false,
        Some(read) if std::ptr::eq(known.whole.as_ptr(), Arc::as_ptr(&read)) => again && known.nested.iter().any(|n| n.strong_count() == 0),
        Some(_) => true,
        // Its saved preview, kept in place of the file, was let go.
        None => again || (known.times < 2 * MOST_READS && known.nested.iter().any(|n| n.strong_count() == 0)),
    }
}

/// Whether the last read of `p`'s file ([`read_file`]) could not read it or a file placed in it.
pub(crate) fn holds_unreadable(p: &PlacedDocument) -> bool {
    lock(&FILE_READS).get(&unread_key(p)).is_some_and(|known| known.failed)
}

/// Whether a canvas frame has `p`'s file read again once [`NESTED_READS_PAUSE`] has elapsed, though
/// nothing else in the background does ([`wants_read`]): the last read could not read it or a file
/// placed in it, or it was read [`MOST_READS`] times and let go.
fn wants_read_after_pause(p: &PlacedDocument) -> bool {
    wants_read(p, false) || holds_unreadable(p)
}

/// Whether the file of `p`, a placed document of `doc`, is to be read again now that the pause after
/// its last read in the background ([`note_pause`]) is over. A read made for another document that does
/// not show in `doc` ([`kept_without_bytes`]) leaves the file to be read again too.
fn retries_after_pause(p: &PlacedDocument, doc: &Document) -> bool {
    !wants_read(p, true)
        && (wants_read_after_pause(p) || kept_without_bytes(p, doc))
        && doc.images.get(&p.key).is_some_and(|blob| pause_over(&nested_key(p, blob, true)))
}

/// Whether the last reshaped read of `p` failed or reached the retry limit.
fn needs_pause(p: &PlacedDocument) -> bool {
    lock(&FILE_READS).get(&unread_key(p)).is_some_and(|known| known.failed || known.times >= MOST_READS)
}

/// Begin [`NESTED_READS_PAUSE`] for `p`'s file (`blob`) when its last reshaped read failed or reached
/// the retry limit.
fn note_pause(p: &PlacedDocument, blob: &ImageBlob) {
    if !needs_pause(p) {
        return;
    }
    // The bitmap of the file that this one is placed in waits for the pause itself ([`wait_for_pauses`]).
    let waits = depth() == 0 && holds_unreadable(p);
    let key = nested_key(p, blob, true);
    let mut nested = lock(&NESTED);
    nested.count_ended();
    if nested.files.len() >= MAX_NESTED_FILES && !nested.files.contains_key(&key) {
        nested.files.retain(|_, file| file.reading);
    }
    let now = crate::clock::now();
    let end = now.saturating_add(NESTED_READS_PAUSE);
    let file = nested.files.entry(key).or_default();
    (file.last_read, file.reshaped_pause) = (now, end);
    nested.pauses.push_back(end);
    if waits {
        wait_for_pause(&mut nested.waiting, p.key.clone(), end);
    }
    drop(nested);
    PAUSED_READS.set(PAUSED_READS.get().wrapping_add(1));
}

/// Whether `doc` stores only the preview of `p`'s file and the file's bytes are not at hand for this
/// caller, so that a read made for another document does not show here
/// ([`PlacedDocument::art_read`]).
fn lacks_bytes(p: &PlacedDocument, doc: &Document) -> bool {
    doc.images.get(&p.key).is_some_and(|blob| vectorcraft_doc::placed_document::full_bytes_cached(p, blob).is_none())
}

/// Whether `p`'s file is kept read, but for another document: `doc` can't show it ([`lacks_bytes`]).
fn kept_without_bytes(p: &PlacedDocument, doc: &Document) -> bool {
    lacks_bytes(p, doc) && read_of_file(p).is_some()
}

/// Whether `doc` still needs the bytes of `p`'s file ([`lacks_bytes`]). False once a background read
/// could not read them, or was tried [`MOST_READS`] times, and in the pause after that read
/// ([`note_pause`]), also when a document that stores the whole file has had it read since.
fn wants_bytes(p: &PlacedDocument, doc: &Document) -> bool {
    let tried = lock(&FILE_READS).get(&unread_key(p)).is_some_and(|known| known.times >= MOST_READS);
    let paused = |blob| lock(&NESTED).files.get(&nested_key(p, blob, true)).is_some_and(|file| crate::clock::now() < file.reshaped_pause);
    !tried && lacks_bytes(p, doc) && !doc.images.get(&p.key).is_some_and(paused)
}

/// Note the files that the last read of `p`'s could not read ([`FileReads::unread`]) for the pattern
/// tile being drawn on this thread ([`note_unread`]), without trying them again.
fn note_known_unread(p: &PlacedDocument) {
    if !draws_tile() {
        return;
    }
    let unread = lock(&FILE_READS).get(&unread_key(p)).map(|known| known.unread.clone()).unwrap_or_default();
    unread.iter().filter(|key| !can_show(key, false)).for_each(|key| note_unread(key, false));
}

/// What effects and live objects make art of `p` from now: a number that changes once its file, or
/// one placed in it, is read or let go of, or once the bytes of such a file, needed to show it where
/// only its preview is stored, are read again or let go of.
pub(crate) fn reads_state(p: &PlacedDocument) -> u64 {
    let mut h = DefaultHasher::new();
    let address = |read: Arc<ReadDocument>| Arc::as_ptr(&read) as usize;
    let bytes_of = |key: &str| vectorcraft_doc::placed_document::bytes_read_again(key).map(|bytes| Arc::as_ptr(&bytes) as usize);
    vectorcraft_doc::placed_document::read_cached(p).map(address).hash(&mut h);
    bytes_of(&p.key).hash(&mut h);
    let mut previews = vec![];
    if let Some(known) = lock(&FILE_READS).get(&unread_key(p)) {
        known.nested.iter().for_each(|read| read.upgrade().map(address).hash(&mut h));
        previews.clone_from(&known.nested_previews);
    }
    previews.iter().for_each(|key| bytes_of(key).hash(&mut h));
    h.finish()
}

/// Read `p`'s file (`blob`), and the files placed in it under the names that art made of `p` shows
/// them by ([`PlacedDocument::within`]), up to [`MAX_DEPTH`] deep from where this thread draws and at
/// most [`MAX_PLACED_READS`] of them. A file that can't be read has its saved preview read. With
/// `background` files are read again where only their previews are stored, as inside another placed
/// document ([`read_placed`]), one job at a time for each file ([`read_in_turn`]), and `p`'s is not
/// tried again when it can't be. A file that can't be read but is kept read for another document
/// counts as one that can't be read: the files placed in it are read, and its bytes are tried again
/// after the pause.
fn read_file(p: &PlacedDocument, blob: &ImageBlob, background: bool) {
    use vectorcraft_doc::placed_document::{full_bytes, full_bytes_cached, read, read_saved_preview};
    let given_up = background && lock(&FILE_READS).get(&unread_key(p)).is_some_and(|k| k.times >= MOST_READS);
    let (mut whole, mut nested, mut unread, mut files) = (None, vec![], vec![], 0);
    let mut nested_previews = vec![];
    let mut seen = HashSet::from([p.key.clone()]);
    let mut left = VecDeque::from([(p.clone(), blob.clone(), depth())]);
    // Those in pattern tiles are read after all others.
    let mut tiles = VecDeque::new();
    // Whether a file that is not at hand was left out, which a background read gets.
    let mut left_out = false;
    let mut failed = false;
    // Whether `p`'s own bytes could not be read, also when its file is kept read for another document.
    let mut outer_without_bytes = false;
    while let Some((q, blob, at)) = left.pop_front().or_else(|| tiles.pop_front()) {
        let outer = q.key == p.key;
        // Used last, it stays read when there is no room for all the files placed in it.
        let _ = read_of_file(p);
        let past_limits = !outer && (at >= MAX_DEPTH || files >= MAX_PLACED_READS);
        if !outer && !past_limits && blob.is_proxy() {
            nested_previews.push(q.key.clone());
        }
        let file = if (outer && given_up) || past_limits {
            None
        } else if background {
            read_in_turn(&q, &blob)
        } else {
            let bytes = if depth() > 0 { full_bytes(&q, &blob) } else { full_bytes_cached(&q, &blob) };
            left_out |= depth() == 0 && bytes.is_none();
            bytes.and_then(|bytes| read(&q, &bytes))
        };
        files += usize::from(!outer);
        let without_bytes = file.is_none() && !past_limits && full_bytes_cached(&q, &blob).is_none();
        failed |= without_bytes;
        outer_without_bytes |= outer && without_bytes;
        let Some(file) = file.or_else(|| read_of_file(&q)) else {
            note_unread(&q.key, false);
            nested.extend(read_saved_preview(&q, &blob).map(|read| Arc::downgrade(&read)));
            unread.push(q.key);
            failed |= !past_limits;
            continue;
        };
        if !file.doc.images.is_empty() {
            let symbols = file.doc.symbol_boxes();
            let mut place = |art: &Node, files: &mut VecDeque<_>| {
                any_placed_document(&symbols, art, &mut |inner| {
                    let named = inner.within(&q, None);
                    if let Some(blob) = file.doc.images.get(&inner.key)
                        && seen.insert(named.key.clone())
                    {
                        files.push_back((named, blob.clone(), at + 1));
                    }
                    false
                });
            };
            place(&file.art, &mut left);
            file.doc.patterns.iter().flat_map(|p| p.art.iter()).for_each(|a| place(a, &mut tiles));
        }
        if outer {
            whole = Some(Arc::downgrade(&file));
        } else {
            nested.push(Arc::downgrade(&file));
        }
    }
    // A canvas worker also remembers a failed read of the outer file so it can pause retries.
    if background || !left_out && (whole.is_some() || FOR_CANVAS.get()) {
        let mut known = lock(&FILE_READS);
        if known.len() >= FILE_READS_KEPT {
            known.clear();
        }
        let k = known.entry(unread_key(p)).or_default();
        k.times = match background {
            true if given_up || whole.is_some() && !outer_without_bytes => k.times.saturating_add(1),
            true => MOST_READS,
            false if FOR_CANVAS.get() && !failed && k.times >= MOST_READS => 0,
            false => k.times,
        };
        (k.whole, k.nested, k.unread, k.failed) = (whole.unwrap_or_default(), nested, unread, failed);
        k.nested_previews = nested_previews;
    }
}

/// Read the files that effects and live objects in `art` make art of ([`read_file`]), where `art` is
/// shown by a placed document or a pattern tile with the resources of `symbols`. Files placed
/// without them are read when they are drawn ([`Renderer::draw_placed`]). For a canvas frame a worker
/// reads them ([`leave_reshaped_file`]).
pub(crate) fn read_reshaped_files(symbols: &SymbolBoxes, art: &Node) {
    let doc = symbols.document();
    if doc.images.is_empty() || depth() >= MAX_DEPTH {
        return;
    }
    let mut found = vec![];
    let mut seen = HashSet::new();
    let mut left = vec![art];
    while let Some(n) = left.pop() {
        if !n.visible {
            continue;
        }
        let live = !matches!(n.kind, NodeKind::PlacedDocument(_)) && vectorcraft_doc::live::is_drawn_live(n);
        if live || crate::fx::has_object_fx(n) || crate::effects::has_pathfinder(n) {
            found.extend(unread_files(symbols, n, reads_later()));
            continue;
        }
        let mut symbol = |name: &str| {
            if let Some(s) = symbols.symbol(name)
                && seen.insert(Arc::as_ptr(&s.art))
            {
                left.push(&s.art);
            }
        };
        match &n.kind {
            NodeKind::SymbolInstance { symbol: name, .. } => symbol(name),
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).for_each(|i| symbol(&i.symbol)),
            _ => {}
        }
        left.extend(n.extras().mask.as_ref().map(|m| &*m.art));
        left.extend(n.children().into_iter().flatten().map(|c| &**c));
    }
    for p in found {
        let Some(blob) = doc.images.get(&p.key) else { continue };
        if reads_later() {
            if !wants_read(&p, true) && kept_without_bytes(&p, doc) {
                leave_file_without_bytes(&p, blob, doc);
            } else {
                leave_reshaped_file(&p, blob);
            }
        } else if FOR_CANVAS.get() && needs_pause(&p) && !pause_over(&nested_key(&p, blob, true)) {
            PAUSED_READS.set(PAUSED_READS.get().wrapping_add(1));
            note_known_unread(&p);
        } else if tries_again(&p) || wants_read(&p, false) {
            read_file(&p, blob, false);
            if FOR_CANVAS.get() {
                note_pause(&p, blob);
            }
        } else {
            note_known_unread(&p);
        }
    }
}

/// Have a worker read `p`'s file (`blob`), which an effect or a live object makes art of, for a later
/// canvas frame. This frame makes that art of the saved preview. A file that a background read has
/// given up on, or that has a file placed in it that could not be read, is tried again once
/// [`NESTED_READS_PAUSE`] has elapsed since.
fn leave_reshaped_file(p: &PlacedDocument, blob: &ImageBlob) {
    let key = nested_key(p, blob, true);
    // The document that shows a file still unread is drawn again once the pause ends.
    let leave = || {
        if holds_unreadable(p) {
            wait_for_file(shown_by(p), &key);
        }
        note_known_unread(p);
    };
    if !wants_read(p, true) {
        if !wants_read_after_pause(p) || !pause_over(&key) {
            return leave();
        }
        if let Some(known) = lock(&FILE_READS).get_mut(&unread_key(p)) {
            known.times = 0;
        }
    }
    read_later(p, blob, true);
    // Read here where no worker started.
    if !wants_read(p, true) {
        return leave();
    }
    STAND_INS.set(STAND_INS.get().wrapping_add(1));
    if read_of_file(p).is_none() {
        note_unread(&p.key, false);
        vectorcraft_doc::placed_document::read_saved_preview(p, blob);
    }
}

/// Have a worker read the bytes of `p`'s file (`blob`) for a later canvas frame, when the file is kept
/// read for another document and `doc` can't show that read ([`kept_without_bytes`]). This frame makes the
/// art of effects and live objects of the saved preview.
fn leave_file_without_bytes(p: &PlacedDocument, blob: &ImageBlob, doc: &Document) {
    // As a file drawn as it is: one whose bytes can't be read has failed, though it is kept read.
    let later = read_later(p, blob, false);
    // Where no worker started, the bytes were read here and are at hand now.
    if !lacks_bytes(p, doc) {
        return;
    }
    note_unread(&p.key, true);
    // As in [`read_meanwhile`].
    if !matches!(later, Later::Unreadable) {
        STAND_INS.set(STAND_INS.get().wrapping_add(1));
    }
}

/// The placed documents that `n` shows ([`any_placed_document`]) whose files are still to be read
/// (in the `background`: [`wants_read`]), one for each file and path that links to it: one path can be
/// broken where another works. Those with a file that could not be read are among them, to be tried
/// again ([`leave_reshaped_file`], [`tries_again`]): in the `background` once the pause is over
/// ([`retries_after_pause`]).
fn unread_files(symbols: &SymbolBoxes, n: &Node, background: bool) -> Vec<PlacedDocument> {
    let mut unread: Vec<PlacedDocument> = vec![];
    let doc = symbols.document();
    any_placed_document(symbols, n, &mut |p| {
        if !unread.iter().any(|u| u.key == p.key && u.link.path == p.link.path) && !doc.prepared_placement(&p.key) {
            let shown_later = if background { kept_without_bytes(p, doc) || retries_after_pause(p, doc) } else { holds_unreadable(p) };
            if wants_read(p, background) || shown_later {
                unread.push(p.clone());
            } else {
                note_known_unread(p);
            }
        }
        false
    });
    unread
}

/// Whether an effect of `a` builds its art from the art of the files placed in `a`, as a 3D effect builds
/// solids. The art of a Transform effect has no placed document left in it, unless the effect moves an
/// image of it, so [`Renderer::ask_for_placed_files`] asks for the file without this.
fn builds_from_files(a: &Node) -> bool {
    use crate::effects::{has_geometry, has_pathfinder, has_revolve, has_solid, has_vector_bevel};
    let reshapes = |e: &vectorcraft_doc::Effect| e.id != "distort.transform" && has_geometry(std::slice::from_ref(e));
    has_solid(a) || has_revolve(a) || has_vector_bevel(a) || has_pathfinder(a) || a.appearance.effects.iter().any(reshapes)
}

/// Whether a bitmap of the file under `key` was made from its preview, which is enough at its zoom step,
/// so that nothing asked for the file.
fn drawn_from_preview(key: &str) -> bool {
    lock(&BITMAPS).map.iter().any(|(k, b)| k.0 == key && b.inputs.trim.is_none() && !b.inputs.unread)
}

/// The art selected for exact bitmap drawing of a placement.
pub enum ExactPlacedArt {
    Document { read: Arc<vectorcraft_doc::placed_document::ReadDocument>, saved_preview: bool },
    Preview(Box<vectorcraft_doc::ImageObject>),
}

/// Resolve the art that exact bitmap drawing uses, including saved previews.
pub fn exact_placed_art(p: &PlacedDocument, blob: &ImageBlob, depth: usize) -> Option<ExactPlacedArt> {
    placed_art(p, blob, depth, || None)
}

/// Read the files that exact drawing of `doc` shows ([`exact_placed_art`]), those placed in their
/// art and in the art of its brushes included, into the cache of files read: what is measured of
/// `doc` before it is drawn then holds the same art as what is measured after, while the cache holds
/// them all ([`vectorcraft_doc::placed_document::read_cached`]). Hidden objects and template layers
/// are left out. Every symbol, pattern and graph design of `doc` counts as drawn.
pub fn read_drawn_files(doc: &Document) {
    /// A file tried at a depth: its key, the path it is linked by, whether just its preview is stored,
    /// and the depth. When it can't be read, another link to it or a copy of its bytes may give it.
    type Tried = (String, String, bool, usize);
    fn read(doc: &Document, art: Option<&Node>, depth: usize, seen: &mut HashSet<Tried>) {
        for p in &drawn_placements(doc, art, false) {
            let Some(blob) = doc.images.get(&p.key) else { continue };
            if !seen.insert((p.key.clone(), p.link.path.clone(), blob.is_proxy(), depth)) {
                continue;
            }
            if let Some(ExactPlacedArt::Document { read: file, saved_preview: false }) = exact_placed_art(p, blob, depth) {
                let _reads = file.doc.use_prepared_placed_reads();
                read(&file.doc, Some(&file.art), depth + 1, seen);
            }
        }
    }
    let _kept = vectorcraft_doc::placed_document::KeptReads::begin();
    // Keep cached root bytes available while reading nested files.
    for p in &drawn_placements(doc, None, false) {
        if let Some(blob) = doc.images.get(&p.key) {
            let _ = vectorcraft_doc::placed_document::full_bytes_cached(p, blob);
        }
    }
    read(doc, None, 0, &mut HashSet::new());
}

/// The placed documents that drawing `doc` and `art` of it shows, without opening their files, as
/// [`read_drawn_files`] counts them; with `hidden_in_brushes`, the hidden ones in the art of the
/// brushes drawn with too.
pub(crate) fn drawn_placements(doc: &Document, art: Option<&Node>, hidden_in_brushes: bool) -> Vec<PlacedDocument> {
    /// The placed documents in `n` that are hidden, by address.
    fn hidden(n: &Node, out: &mut HashSet<*const Node>) {
        let mut placed = |n: &Node, held: bool| {
            if matches!(n.kind, NodeKind::PlacedDocument(_)) {
                if held {
                    out.insert(std::ptr::from_ref(n));
                } else {
                    out.remove(&std::ptr::from_ref(n));
                }
            }
        };
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| placed(c, true));
        vectorcraft_brush::walk_shown(n, false, &mut |c| placed(c, false));
    }
    let drawn: Vec<&Node> = doc.layers.iter().map(Arc::as_ref).chain(art).collect();
    let mut left_out = HashSet::new();
    drawn.iter().for_each(|n| hidden(n, &mut left_out));
    let mut placed = vec![];
    let mut found = |n: &Node, p: &PlacedDocument| {
        if !left_out.contains(&std::ptr::from_ref(n)) {
            placed.push(p.clone());
        }
    };
    doc.visit_placed(&mut found);
    if let Some(art) = art {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if let NodeKind::PlacedDocument(p) = &n.kind {
                found(n, p);
            }
        });
    }
    let resources: Vec<&Node> = doc
        .symbols
        .iter()
        .map(|s| s.art.as_ref())
        .chain(doc.graph_designs.iter().map(|g| g.art.as_ref()))
        .chain(doc.patterns.iter().flat_map(|p| p.art.iter().map(Arc::as_ref)))
        .collect();
    placed.extend(vectorcraft_brush::drawn_brush_dependencies(doc, &drawn, &resources, hidden_in_brushes));
    placed
}

fn placed_art(
    p: &PlacedDocument,
    blob: &ImageBlob,
    depth: usize,
    read_again: impl FnOnce() -> Option<Arc<vectorcraft_doc::placed_document::ReadDocument>>,
) -> Option<ExactPlacedArt> {
    // Found before the file is tried: one read from here on makes a tile drawn without it out of date.
    // One that could be shown already is not tried again and again.
    let needs_bytes = blob.is_proxy();
    let unread = draws_tile() && !can_show(&p.key, needs_bytes);
    if let Some(read) = read_placed_at_depth(p, blob, depth).or_else(read_again) {
        return Some(ExactPlacedArt::Document { read, saved_preview: false });
    }
    if unread {
        note_unread(&p.key, needs_bytes);
    }
    placed_preview_art(p, blob)
}

/// Resolve only the saved preview, without retrying the file or its art.
fn placed_preview_art(p: &PlacedDocument, blob: &ImageBlob) -> Option<ExactPlacedArt> {
    if blob.is_proxy() {
        p.preview_image(&blob.bytes).map(|im| ExactPlacedArt::Preview(Box::new(im)))
    } else {
        vectorcraft_doc::placed_document::read_saved_preview(p, blob).map(|read| ExactPlacedArt::Document { read, saved_preview: true })
    }
}

/// The mean scale of `a`.
fn mean_scale(a: Affine) -> f64 {
    a.determinant().abs().sqrt()
}

/// Whether frame `f` allows placed documents to draw from progressive bitmaps.
pub(crate) fn progressive_bitmaps(f: &Frame) -> bool {
    f.brush_plate.is_none()
        && f.opts.progressive_placed
        && !f.opts.coverage_opacity
        && matches!(f.ink, Ink::Display | Ink::RichBlack)
        && !f.opts.outline
        && f.opts.proof.is_none()
        && !f.opts.overprint_preview
}

/// Whether frame `f` is a draft ([`crate::RenderOptions::three_d_draft`]) that can draw placed
/// document `p` differently from its bitmaps, which are made at the 3D effects' own quality: `p`
/// is then drawn exactly.
fn draft_changes(f: &Frame, p: &PlacedDocument) -> bool {
    if !f.opts.three_d_draft {
        return false;
    }
    if let Some(&known) = lock(&DRAFT_SENSITIVE).get(&p.key) {
        return known;
    }
    f.doc.images.get(&p.key).and_then(|blob| read_placed(p, blob)).is_some_and(|e| draft_sensitive(&p.key, &e))
}

/// Whether the images that Transform effects place around `n`, which shows placed document `p`, count
/// for the images that objects in the file place. The bitmaps are made without such images, so `n` is
/// then drawn exactly. False while the file is not at hand ([`ask_for_let_go_file`]).
fn counts_images_in_file(f: &Frame, n: &Node, p: &PlacedDocument) -> bool {
    let places = || read_at_hand(f, p).is_some_and(|read| read.holds_image_places());
    vectorcraft_doc::symbol_overrides::counts_images_when(n, places)
}

/// `p`'s file as read already from the bytes that `f` can show now, without reading or parsing it.
fn read_at_hand(f: &Frame, p: &PlacedDocument) -> Option<Arc<ReadDocument>> {
    read_in(f.doc, p)
}

/// [`read_at_hand`] for `p` as an object of `doc`.
fn read_in(doc: &Document, p: &PlacedDocument) -> Option<Arc<ReadDocument>> {
    use vectorcraft_doc::placed_document::{full_bytes_cached, read_cached_same_file};
    read_cached_same_file(p, &full_bytes_cached(p, doc.images.get(&p.key)?)?)
}

/// The most objects in a file ([`few_objects`]) that a frame draws exactly because its bitmap would look
/// different ([`draws_past_bitmap`]). A larger file stays drawn from its bitmap.
const MOST_EXACT_OBJECTS: usize = 5_000;

/// What a file's art draws that a bitmap of its box cannot show, as found of one read ([`past_bitmap`]).
#[derive(Clone)]
struct PastBitmap {
    /// The read looked at. What was found of it is remembered after it is let go.
    read: Weak<ReadDocument>,
    inputs: PastInputs,
    /// Blend modes that reach the art below the placed document.
    blends: bool,
    /// The frame of the file, and what its art paints when that reaches past the frame and the placed
    /// document is cropped to it ([`painted_past_crop`]).
    frame: Rect,
    painted: Option<Rect>,
    /// How many files deep `painted` was measured, the file itself included.
    files: usize,
}

/// The plug-in revision, the layout inputs, for a file that places others the revision of the files
/// read, and whether the placed document is cropped to the bounds of the art.
type PastInputs = (u64, u64, Option<u64>, bool);

impl PastBitmap {
    /// Does it change how `n`, which shows the file, draws?
    fn shows_in(&self, n: &Node) -> bool {
        (self.blends && !n.isolate) || self.painted.is_some()
    }

    /// Was it measured no deeper than [`MAX_DEPTH`] files from the outermost file being measured? One that
    /// no file is around always fits.
    fn fits_depth(&self) -> bool {
        let outside = MEASURED.with_borrow(Vec::len);
        outside == 0 || outside + self.files <= MAX_DEPTH
    }

    /// Count the files it was measured from in the measurement under way.
    fn count_depth(&self) {
        let outside = MEASURED.with_borrow(Vec::len);
        MOST_FILES.set(MOST_FILES.get().max(outside + self.files));
    }
}

thread_local! {
    /// The files whose art this thread is measuring, from the outermost file to the current one.
    /// The outermost file counts as the first of up to [`MAX_DEPTH`] files, as it does when drawing.
    static MEASURED: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
    /// How many times this thread skipped measuring a file already on the stack or past [`MAX_DEPTH`].
    static LEFT_OUT: Cell<u64> = const { Cell::new(0) };
    /// The most files deep that the measurement under way went, counted as [`MEASURED`] counts them.
    static MOST_FILES: Cell<usize> = const { Cell::new(0) };
    #[cfg(test)]
    static CROP_MEASUREMENTS: Cell<usize> = const { Cell::new(0) };
}

/// The key of a file in [`MEASURED`] while its art is measured.
struct Measuring;

impl Measuring {
    /// Start measuring the file under `key`. Count it in [`LEFT_OUT`] and return `None` if it is
    /// already being measured or if [`MAX_DEPTH`] files are already being measured.
    fn begin(key: &str) -> Option<Self> {
        MEASURED.with_borrow_mut(|files| {
            if files.len() >= MAX_DEPTH || files.iter().any(|k| k == key) {
                LEFT_OUT.set(LEFT_OUT.get().wrapping_add(1));
                return None;
            }
            files.push(key.to_owned());
            MOST_FILES.set(MOST_FILES.get().max(files.len()));
            Some(Self)
        })
    }
}

impl Drop for Measuring {
    fn drop(&mut self) {
        MEASURED.with_borrow_mut(Vec::pop);
    }
}

/// What the art of `p`'s file, which `doc` shows, paints when `p` is cropped to the bounds of its art
/// and the art reaches past them, in the coordinates that `p` is placed in: those bounds leave out what
/// the own fills, strokes and effects of a layer that does not clip add. `None` when nothing does, in
/// Outline view, before the file is read, and for one of more than [`MOST_EXACT_OBJECTS`] objects, which
/// stays drawn from its bitmap.
pub(crate) fn painted_past_crop(doc: &Document, p: &PlacedDocument) -> Option<Rect> {
    if !p.bounding || doc.images.is_empty() || LayerMode::now().is_some_and(|m| m.outline) {
        return None;
    }
    let past = match read_in(doc, p) {
        Some(read) => past_bitmap(p, &read),
        None => remembered_past(p)?,
    };
    Some(p.art_xf(past.frame)?.transform_rect_bbox(past.painted?))
}

/// What the art of `read`, `p`'s file, paints when that reaches past the frame. Only the own fills,
/// strokes and effects of a layer and the files placed in the file do. `None` if the file is already
/// being measured or is past the depth limit.
fn measured_past_crop(p: &PlacedDocument, read: &ReadDocument) -> Option<Option<Rect>> {
    let paints = |n: &Node| !n.clips() && crate::effects::has_container_appearance(n);
    let own = paints(&read.art) || read.art.children().is_some_and(|c| c.iter().any(|c| paints(c)));
    if !own && !read.places_files() {
        return Some(None);
    }
    let _measuring = Measuring::begin(&p.key)?;
    #[cfg(test)]
    CROP_MEASUREMENTS.set(CROP_MEASUREMENTS.get() + 1);
    // What is found is kept for Preview.
    let _preview = LayerMode::now().filter(|m| m.outline).map(|m| LayerMode { outline: false, ..m }.enter());
    // With the resources of the file, as it is drawn.
    let _reads = read.doc.use_prepared_placed_reads();
    let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts);
    let symbols = read.doc.symbol_boxes();
    let measure = || crate::effects::measuring_effects(|| crate::brush_fx::cull_bounds(&symbols, &read.art));
    let painted = crate::brush_fx::with_brush_art(measure);
    // A hundredth of a point is far below what a screen shows.
    Some(painted.filter(|b| b.is_finite() && !read.frame.inflate(0.01, 0.01).contains_rect(*b)))
}

/// The [`PastBitmap`] of the files looked at last, by [`past_key`], up to [`PAST_BITMAPS_KEPT`]: it also
/// tells of a file whose read was let go ([`ask_for_let_go_file`]). A file has two, one with Layer Options.
static PAST_BITMAPS: LazyLock<Mutex<HashMap<PastKey, PastBitmap>>> = LazyLock::new(Default::default);
const PAST_BITMAPS_KEPT: usize = 2048;

/// The key of a file, the folder it is in, the number of the caller that reads it and whether Layer Options
/// count.
type PastKey = (String, String, u64, bool);

/// The [`PastKey`] of `p`'s file here: equal files in two folders, and the reads of two callers, can show
/// different linked files, and with Layer Options ([`LayerMode::options`]) a layer whose Preview is off
/// paints without its effects and past its clip.
fn past_key(p: &PlacedDocument) -> PastKey {
    use vectorcraft_doc::placed_document::{caller_number, link_folder};
    let options = LayerMode::now().is_some_and(|m| m.options);
    (p.key.clone(), link_folder(&p.link.path).to_owned(), caller_number(), options)
}

/// Whether the bitmap of `p`'s file could not show how `n` draws, as found last with or without Layer
/// Options: the bitmap is made without them, and the canvas draws with them.
fn remembered_past_shows_in(p: &PlacedDocument, n: &Node) -> bool {
    let mut key = past_key(p);
    let known = lock(&PAST_BITMAPS);
    [false, true].into_iter().any(|options| {
        key.3 = options;
        known.get(&key).is_some_and(|past| past.shows_in(n))
    })
}

/// What was found last of `p`'s file ([`past_bitmap`]), also after its read was let go.
fn remembered_past(p: &PlacedDocument) -> Option<PastBitmap> {
    let key = past_key(p);
    let past = lock(&PAST_BITMAPS).get(&key).cloned()?;
    if !past.fits_depth() {
        LEFT_OUT.set(LEFT_OUT.get().wrapping_add(1));
        return None;
    }
    past.count_depth();
    Some(past)
}

/// Whether the art of `p`'s file, which `n` shows, draws what its bitmap cannot show, so that `n` is
/// drawn exactly. False while the file is not at hand, and for one of more than [`MOST_EXACT_OBJECTS`]
/// objects.
fn draws_past_bitmap(f: &Frame, n: &Node, p: &PlacedDocument) -> bool {
    read_at_hand(f, p).is_some_and(|read| past_bitmap(p, &read).shows_in(n))
}

/// The [`PastBitmap`] of `p`'s file as `read`. Only the outermost file checks both Layer Options
/// settings. Each outer measurement asks nested files for the current setting alone. Complete
/// nested results can be remembered for both settings across the two measurements. Remembered
/// results are available after the read is released.
fn past_bitmap(p: &PlacedDocument, read: &Arc<ReadDocument>) -> PastBitmap {
    let found = past_bitmap_now(p, read);
    if MEASURED.with_borrow(Vec::is_empty) {
        let mode = LayerMode::now().unwrap_or(LayerMode::EXPORT);
        let _other = LayerMode { options: !mode.options, ..mode }.enter();
        past_bitmap_now(p, read);
    }
    found
}

/// [`past_bitmap`] for this frame's Layer Options alone. What was found is used again inside another file
/// only when it was measured no deeper than [`MAX_DEPTH`] files from the outermost one.
fn past_bitmap_now(p: &PlacedDocument, read: &Arc<ReadDocument>) -> PastBitmap {
    let revision = read.places_files().then(vectorcraft_doc::placed_document::reads_revision);
    let inputs = (crate::effects::plugin_revision(), vectorcraft_text::shared_layout_inputs(), revision, p.bounding);
    let source = Arc::downgrade(read);
    let outside = MEASURED.with_borrow(Vec::len);
    let current = |known: &&PastBitmap| known.inputs == inputs && Weak::ptr_eq(&known.read, &source) && known.fits_depth();
    let key = past_key(p);
    if let Some(known) = lock(&PAST_BITMAPS).get(&key).filter(current) {
        known.count_depth();
        return known.clone();
    }
    let few = few_objects(read);
    let blends = few && read.art_blends(vectorcraft_brush::is_brush);
    let left_out = LEFT_OUT.get();
    let most = MOST_FILES.replace(outside);
    let measured = if few && p.bounding { measured_past_crop(p, read) } else { Some(None) };
    let files = MOST_FILES.get() - outside;
    MOST_FILES.set(MOST_FILES.get().max(most));
    let found = PastBitmap { read: source, inputs, blends, frame: read.frame, painted: measured.flatten(), files };
    // A nested result can miss art skipped because of a cycle or the depth limit.
    let lacks = LEFT_OUT.get() != left_out && outside > 0;
    if lacks || crate::effects::render_allowance::refused() {
        return found;
    }
    let mut known = lock(&PAST_BITMAPS);
    if known.len() >= PAST_BITMAPS_KEPT && !known.contains_key(&key) {
        // Another file goes, whichever comes first, and the others stay known.
        let other = known.keys().find(|k| (&k.0, &k.1, k.2) != (&key.0, &key.1, key.2)).cloned();
        if let Some(mut other) = other {
            known.remove(&other);
            other.3 = !other.3;
            known.remove(&other);
        }
    }
    known.insert(key, found.clone());
    found
}

/// Whether drawing `read` draws at most [`MOST_EXACT_OBJECTS`] objects: its own
/// ([`ReadDocument::object_count`]) and, for each place that shows one, those of the files placed in it
/// that are read already, up to [`MAX_DEPTH`] deep as they are drawn: a file can place itself.
fn few_objects(read: &Arc<ReadDocument>) -> bool {
    let mut room = MOST_EXACT_OBJECTS;
    let mut left = vec![(read.clone(), 1)];
    while let Some((read, files)) = left.pop() {
        let Some(rest) = room.checked_sub(read.object_count().max(1)) else { return false };
        room = rest;
        if files < MAX_DEPTH && read.places_files() {
            let _reads = read.doc.use_prepared_placed_reads();
            read.visit_placed(|p| left.extend(read_in(&read.doc, p).map(|inner| (inner, files + 1))));
        }
    }
    true
}

/// The key of the bitmap that `f` shows `p` from in the working spaces of `cms`, and its zoom step.
fn bitmap_key(f: &Frame, p: &PlacedDocument, cms: &vectorcraft_color::cms::Cms) -> Option<(BitmapKey, f64)> {
    let step = step(mean_scale(f.view * p.xf))?;
    let images = (f.opts.mark_undecoded_images, f.opts.image_smoothing(), f.opts.hard_image_masks, f.ink == Ink::RichBlack);
    let shown = shown_key(cms, p, f.doc.images.get(&p.key));
    Some(((p.key.clone(), step.to_bits(), images, shown, trims_inner_lobes()), step))
}

/// Have the file of `p` read again in the background when images are around `n`, which `f` just drew
/// from a bitmap of `p`, the bitmap at this zoom step shows objects that can place images, and the file
/// is no longer at hand, and also when the file's art drew what the bitmap cannot show. The next frame
/// then draws it exactly ([`counts_images_in_file`], [`draws_past_bitmap`]). After
/// [`MOST_READS`] reads the bitmap stays, so that files too large to be kept read together are not read
/// without end.
fn ask_for_let_go_file(f: &Frame, n: &Node, p: &PlacedDocument) {
    let places = || {
        let key = bitmap_key(f, p, &vectorcraft_color::cms::active());
        key.is_some_and(|(key, _)| lock(&BITMAPS).map.get(&key).is_some_and(|b| b.inputs.image_places))
    };
    if remembered_past_shows_in(p, n) || vectorcraft_doc::symbol_overrides::counts_images_when(n, places) {
        ask_for_file(f, p.clone(), |p| {
            let times = lock(&FILE_READS).get(&unread_key(p)).map_or(0, |known| known.times);
            times < MOST_READS && read_at_hand(f, p).is_none()
        });
    }
}

/// Have the file of `p` read in the background ([`read_file`]) when `wanted` holds of it, unless it is
/// being read or could not be read.
fn ask_for_file(f: &Frame, p: PlacedDocument, wanted: impl Fn(&PlacedDocument) -> bool) {
    let key = read_key(&p);
    // Found first: a file that something else reads from here on is told of.
    let keep = reads_state(&p);
    // A read that ended since it was found unread is not asked for again.
    if lock(&PENDING).contains(&key) || lock(&FAILED).contains(&key) || !wanted(&p) {
        return;
    }
    let Some(blob) = f.doc.images.get(&p.key).cloned() else { return };
    let (scope, cms) = (Some(capture_scope()), vectorcraft_color::cms::active());
    schedule(Job { key, object: p, blob, step: 0.0, keep, scope, cms, from_file: 0 });
}

/// Whether drafts can change placed documents' art, by key: found once, when a bitmap or a draft
/// first reads a file, so that later drafts do not walk or read it again.
static DRAFT_SENSITIVE: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);

/// Whether a draft can change the art `e` read for the file under `key`, kept for [`draft_changes`].
fn draft_sensitive(key: &str, e: &vectorcraft_doc::placed_document::ReadDocument) -> bool {
    let can = crate::pattern::draft_can_change(&e.doc.symbol_boxes(), std::slice::from_ref(&e.art));
    let mut known = lock(&DRAFT_SENSITIVE);
    if known.len() >= 1024 {
        known.clear();
    }
    known.insert(key.to_string(), can);
    can
}

/// The files a draft tried to read again, by key and linked path, each with whether it could not be
/// read, shared by every renderer so that a draft drawn by several (a canvas worker, the UI thread, a
/// sampler) tries each once. An entry is forgotten when a frame that is not a draft draws that placed
/// file, or when the link changes; a frame that does not draw it leaves it in place. A draft adds at
/// most one entry for each placed link it draws.
static DRAFT_TRIES: LazyLock<Mutex<HashMap<(String, String), bool>>> = LazyLock::new(Default::default);

/// The [`DRAFT_TRIES`] entry of placed document `p`.
fn unread_key(p: &PlacedDocument) -> (String, String) {
    (p.key.clone(), p.link.path.clone())
}

/// Forget that a draft tried `p`'s file, so that the next draft tries it again.
fn forget_draft_try(p: &PlacedDocument) {
    let mut tries = lock(&DRAFT_TRIES);
    if !tries.is_empty() {
        tries.retain(|(key, _), _| *key != p.key);
    }
}

#[derive(Default)]
pub(crate) struct PlacedProof {
    pub(crate) stamp: u64,
    art: Option<crate::proof::Prepared>,
    plates: Option<Arc<crate::proof::PlateLut>>,
    doc: Option<Arc<vectorcraft_doc::Document>>,
    source: Option<Arc<vectorcraft_doc::Document>>,
    /// The swatches of the document showing the file that `source` was made with.
    inks: Option<crate::proof::HostInks>,
    source_art: Option<crate::proof::Prepared>,
}

#[derive(Clone)]
pub(crate) struct CompositeProof {
    read: Weak<ReadDocument>,
    /// Discard White Overprint of the document that shows the file.
    discard_white: bool,
    /// The layout inputs of type with which the marks of a brush decided for a stroke of the file, when any did
    /// ([`crate::proof::Prepared::brush_marks`]).
    brush_marks: Option<u64>,
    /// None when preparation uses the original art unchanged and the file has that setting too.
    doc: Option<Arc<Document>>,
}

impl CompositeProof {
    /// A weak reference keeps the read's allocation, even after its contents have been dropped.
    const OVERHEAD: usize = size_of::<ReadDocument>() + size_of::<Self>() + size_of::<usize>();

    /// Whether this is the proof of `read` in a document whose Discard White Overprint is `discard_white`, as the type
    /// in the marks of its brushes is laid out now.
    fn is_of(&self, read: &Weak<ReadDocument>, discard_white: bool) -> bool {
        Weak::ptr_eq(&self.read, read)
            && self.discard_white == discard_white
            && self.brush_marks.is_none_or(|was| was == vectorcraft_text::layout_inputs())
    }

    /// About how many bytes the proof keeps once its read is dropped. `None` when the estimate cannot
    /// follow every document it keeps.
    fn bytes(&self) -> Option<usize> {
        let Some(doc) = &self.doc else { return Some(Self::OVERHEAD) };
        if doc.retains_unmeasured_proof_art() {
            return None;
        }
        let mut empty = Document::new(1.0, 1.0);
        empty.layers.clear();
        Some(Self::bytes_besides(doc, &empty))
    }

    /// About how many bytes the proof adds while its read is kept, whose art and resources are those of
    /// `file`. `None` when the estimate cannot follow every document it adds.
    fn added_bytes(&self, file: &Document) -> Option<usize> {
        let Some(doc) = &self.doc else { return Some(Self::OVERHEAD) };
        doc.shares_unmeasured_proof_art(file).then(|| Self::bytes_besides(doc, file))
    }

    /// The bytes of `doc` that `other` does not share.
    fn bytes_besides(doc: &Document, other: &Document) -> usize {
        // retained_bytes counts the image records. Count each pixel or source buffer once.
        let mut seen: HashSet<_> = image_buffers(other).map(Arc::as_ptr).collect();
        image_buffers(doc)
            .filter(|buffer| seen.insert(Arc::as_ptr(buffer)))
            .map(|buffer| buffer.capacity())
            .fold(Self::OVERHEAD.saturating_add(doc.retained_bytes(other)), usize::saturating_add)
    }
}

/// The pixel and source buffers of the images in `doc`.
fn image_buffers(doc: &Document) -> impl Iterator<Item = &Arc<Vec<u8>>> {
    doc.images.values().flat_map(|blob| blob.proxy.iter().chain([&blob.bytes]))
}

/// The maximum number of proofs in the frame's retained map.
const MAX_FRAME_PROOFS: usize = 1024;

/// The composite proofs that [`Renderer::placed_composite_proof`] does not take, kept until the frame
/// ends. The frame's reads hold the art and images that a proof shares with its file, so a proof counts
/// with what it adds to them.
pub(crate) struct FrameProofs {
    kept: HashMap<usize, (CompositeProof, usize)>,
    bytes: usize,
    budget: usize,
    most: usize,
    /// The most recent proof that exceeds the count or byte limit of `kept`, or cannot be measured.
    last: Option<CompositeProof>,
}

impl Default for FrameProofs {
    fn default() -> Self {
        Self { kept: HashMap::new(), bytes: 0, budget: crate::lru::FRAME_COMPOSITE_PROOF_BUDGET, most: MAX_FRAME_PROOFS, last: None }
    }
}

impl FrameProofs {
    pub(crate) fn clear(&mut self) {
        self.kept.clear();
        self.bytes = 0;
        self.last = None;
    }

    /// Drop proofs whose reads are gone. Those proofs can still hold art and images excluded from
    /// their byte counts. This checks at most `most` entries in `kept` and one in `last`.
    fn drop_unread(&mut self) {
        let is_live = |proof: &CompositeProof| proof.read.strong_count() > 0;
        self.kept.retain(|_, (proof, bytes)| {
            let keep = is_live(proof);
            if !keep {
                self.bytes -= *bytes;
            }
            keep
        });
        self.last = self.last.take().filter(is_live);
    }

    /// Let go of the proof of `read`, whose drawing ends, when nothing else holds the read: the kept
    /// reads can let it go while it is drawn, for a file that it shows.
    fn drawn(&mut self, read: &Arc<ReadDocument>) {
        if Arc::strong_count(read) > 1 {
            return;
        }
        let key = Arc::as_ptr(read);
        if let Some((_, bytes)) = self.kept.remove(&(key as usize)) {
            self.bytes -= bytes;
        }
        self.last = self.last.take().filter(|proof| proof.read.as_ptr() != key);
    }

    /// The proof kept of `read` in a document whose Discard White Overprint is `discard_white`.
    fn get(&self, read: &Weak<ReadDocument>, discard_white: bool) -> Option<&CompositeProof> {
        let same = |kept: &CompositeProof| kept.is_of(read, discard_white);
        if self.last.as_ref().is_some_and(same) {
            return self.last.as_ref();
        }
        self.kept.get(&(read.as_ptr() as usize)).map(|(proof, _)| proof).filter(|proof| same(proof))
    }

    /// Keep `proof`, prepared from `file`.
    fn insert(&mut self, proof: CompositeProof, file: &Document) {
        if self.kept.len() < self.most
            && let Some(bytes) = proof.added_bytes(file).filter(|&bytes| self.bytes.saturating_add(bytes) <= self.budget)
        {
            let key = proof.read.as_ptr() as usize;
            if let Some((_, previous_bytes)) = self.kept.insert(key, (proof, bytes)) {
                self.bytes -= previous_bytes;
            }
            self.bytes += bytes;
        } else {
            self.last = Some(proof);
        }
    }
}

/// What the art an effect or a live object makes of `a` is drawn with when `a` shows a placed
/// document: the document of `symbols` with the resources of the files read
/// ([`SymbolBoxes::placed_resources`]). `None` when `a` shows no placed document or the document of
/// `symbols` holds those resources.
pub(crate) fn shown_resources(symbols: &SymbolBoxes, a: &Node) -> Option<Arc<Document>> {
    if !crate::effects::shows_placed_document(symbols, a) {
        return None;
    }
    symbols.placed_resources()
}

/// Prepare only the appended symbols and patterns, with the mounted document's inks and images.
/// The layers and preexisting resources already have the paints and blends for this frame.
#[inline(never)]
fn proof_mounted_resources(
    mounted: &mut Arc<Document>,
    base: &Document,
    opts: &RenderOptions,
    kept: &mut Option<crate::proof::Prepared>,
    source_colors: bool,
) {
    if mounted.symbols.len() == base.symbols.len() && mounted.patterns.len() == base.patterns.len() {
        return;
    }
    let mut added = (**mounted).clone();
    added.layers.clear();
    added.symbols = added.symbols.split_off(base.symbols.len());
    added.patterns = added.patterns.split_off(base.patterns.len());
    let prepared = if source_colors {
        crate::proof::source_colors(&added, opts, kept).unwrap_or(std::borrow::Cow::Borrowed(&added))
    } else {
        crate::proof::prepare(&added, opts, kept)
    };
    let doc = Arc::make_mut(mounted);
    for (symbol, prepared) in doc.symbols[base.symbols.len()..].iter_mut().zip(&prepared.symbols) {
        symbol.art = prepared.art.clone();
    }
    for (pattern, prepared) in doc.patterns[base.patterns.len()..].iter_mut().zip(&prepared.patterns) {
        pattern.art.clone_from(&prepared.art);
    }
}

impl Renderer {
    /// Calls `draw` with the frame that draws the art made of `a` by its effects or its evaluation:
    /// `f`, with the resources of the placed files that `a` shows added to its documents
    /// ([`shown_resources`]). Those files' images, patterns and symbols have names of their own in
    /// that art, which `f`'s documents do not hold.
    pub(crate) fn with_placed_resources(&mut self, f: &Frame, a: &Node, draw: impl FnOnce(&mut Self, &Frame)) {
        match shown_resources(f.symbols, a) {
            Some(doc) => self.with_resources_of(doc, f, draw),
            None => draw(self, f),
        }
    }

    /// [`Self::with_placed_resources`] with `doc`, the resources of the placed files that the object
    /// shows. Its frame and documents take stack only while such an object is drawn: the functions
    /// that call it are on the stack once for each file placed in another.
    #[inline(never)]
    fn with_resources_of(&mut self, mut doc: Arc<Document>, f: &Frame, draw: impl FnOnce(&mut Self, &Frame)) {
        fn boxes(doc: &Option<Arc<Document>>, darkens_files: bool) -> Option<SymbolBoxes<'_>> {
            doc.as_deref().map(|d| d.symbol_boxes().quick().with_darkened_files(darkens_files).with_brush_check(vectorcraft_brush::is_brush))
        }
        let mut sources = [f.unseparated, f.bitmap_source, f.mask_source].map(|s| s.and_then(SymbolBoxes::placed_resources));
        let overprints = self.mask_art_depth == 0 && crate::proof::overprints(f.opts);
        if overprints {
            proof_mounted_resources(&mut doc, f.symbols.document(), f.opts, &mut self.mounted_proof_art, false);
            if let (Some(bitmap), Some(base)) = (&mut sources[1], f.bitmap_source) {
                proof_mounted_resources(bitmap, base.document(), f.opts, &mut self.mounted_proof_source_art, true);
            }
        }
        let symbols = doc
            .symbol_boxes()
            .quick()
            .with_darkened_files(overprints)
            .with_brush_plate(f.brush_plate.is_some_and(|plate| !plate.is_postscript()))
            .with_brush_check(vectorcraft_brush::is_brush);
        let [unseparated, bitmap_source, mask_source] = [boxes(&sources[0], false), boxes(&sources[1], true), boxes(&sources[2], false)];
        let frame = Frame {
            doc: &doc,
            symbols: &symbols,
            unseparated: unseparated.as_ref().or(f.unseparated),
            bitmap_source: bitmap_source.as_ref().or(f.bitmap_source),
            mask_source: mask_source.as_ref().or(f.mask_source),
            ..*f
        };
        let (inputs, images) = (std::mem::take(&mut self.doc_inputs), self.live.images.take());
        draw(self, &frame);
        // What was found for these documents is found by their addresses, which other documents can
        // take once these are dropped.
        (self.doc_inputs, self.live.images) = (inputs, images);
        self.brushes.forget_document();
    }

    /// On screen, have the files read in the background ([`read_file`]) that `art`, what the effects
    /// or the evaluation of `a` made of it, was made without. A file whose placed document is still
    /// one in `art` is left out: it draws from its bitmap ([`Self::draw_placed`]). It is read when an
    /// effect of `a` would build art from it ([`builds_from_files`]) and that bitmap shows its preview.
    #[inline(never)]
    pub(crate) fn ask_for_placed_files(&mut self, f: &Frame, a: &Node, art: &[Arc<Node>]) {
        if !f.opts.progressive_placed || depth() > 0 || f.doc.images.is_empty() || self.crosses_placed(f) {
            return;
        }
        let mut unread = unread_files(f.symbols, a, true);
        for n in art {
            if unread.is_empty() {
                return;
            }
            any_placed_document(f.symbols, n, &mut |p| {
                unread.retain(|u| u.key != p.key || (builds_from_files(a) && drawn_from_preview(&p.key)));
                unread.is_empty()
            });
        }
        for p in unread {
            ask_for_file(f, p, |p| {
                let again = retries_after_pause(p, f.doc);
                if again && let Some(known) = lock(&FILE_READS).get_mut(&unread_key(p)) {
                    known.times = 0;
                }
                again || wants_read(p, true) || wants_bytes(p, f.doc)
            });
        }
    }

    /// Clear addresses added during a prepared placement's draw and keep the cached input values.
    fn clear_placed_input_addresses(&mut self, input_keys: Option<[Option<(u64, usize)>; 2]>) {
        if let Some(input_keys) = input_keys {
            for (key, _) in self.doc_inputs.iter_mut().flatten() {
                if !input_keys.contains(&Some(*key)) {
                    key.1 = 0;
                }
            }
        }
    }

    /// Draw placed document `p`, which `n` shows, in frame `f`: from a cached bitmap on screen, else
    /// exactly; in Outline mode without Document Setup → Show Images in Outline Mode, its box crossed
    /// from corner to corner ([`Self::draw_crossed_box`]) and none of its art. The images that the art
    /// places count those around `n` ([`vectorcraft_doc::symbol_overrides::shared_art_in_images`]).
    pub(crate) fn draw_placed(&mut self, ctx: &mut RenderContext, f: &Frame, n: &Node, p: &PlacedDocument) {
        if self.crosses_placed(f) {
            return self.draw_crossed_placed(ctx, f, p);
        }
        if !f.opts.three_d_draft && depth() == 0 {
            forget_draft_try(p);
        }
        let mounted = f.doc.mounted_placement(p);
        let bitmaps = mounted.is_none()
            && progressive_bitmaps(f)
            && depth() == 0
            && !counts_images_in_file(f, n, p)
            && !draws_past_bitmap(f, n, p)
            && !draft_changes(f, p);
        if bitmaps && self.draw_placed_bitmap(ctx, f, p) {
            return ask_for_let_go_file(f, n, p);
        }
        let Some(blob) = f.doc.images.get(&p.key) else { return };
        // A draft draws the file exactly, read again when it is no longer kept read, rather than from
        // its bitmap.
        // A canvas frame that is not a draft asks a worker to read a linked file it draws exactly.
        let read_again = || match depth() {
            0 if f.opts.three_d_draft => read_for_draft(p, blob),
            0 => read_linked_later(p, blob),
            _ => None,
        };
        let (mut e, saved_preview) = if let Some(read) = mounted {
            (read.clone(), read.is_preview())
        } else {
            match placed_art(p, blob, depth(), read_again) {
                Some(ExactPlacedArt::Document { read, saved_preview }) => (read, saved_preview),
                Some(ExactPlacedArt::Preview(im)) => return self.draw_image(ctx, f, &im, None),
                None => return,
            }
        };
        let transform = |read: &ReadDocument| {
            let m = p.art_xf(read.frame)?;
            let k = mean_scale(m);
            (k.is_finite() && k > 1e-12).then_some((m, k))
        };
        let Some((mut m, mut k)) = transform(&e) else { return };
        // Only an actual expansion of nested file art consumes the frame's allowance.
        // Missing links (including mounted or embedded previews) and invalid transforms
        // do not expand art. Refusal chooses the saved preview without reading the file again.
        let expands = depth() > 0 && (depth() < MAX_DEPTH || mounted.is_some()) && !saved_preview && !e.is_preview();
        let identity = placement_identity(n, p);
        let spent = expands && !self.placed_expanded.admit(identity);
        self.stats.view_sized += usize::from(spent);
        if spent {
            // Ordinary placements map through the final output transform. A
            // pattern tile or a raster effect may repeat or spread its ink
            // beyond that rectangle; in that case the reach is conservative.
            refusal::record(
                || {
                    let uncertain =
                        crate::pattern::tile_depth() > 0 || self.fx_casting || self.filter_effect_owner.is_some() || self.rasterize_band.is_some();
                    let bounds = f.output.transform_rect_bbox(p.bounds()).inflate(1.0, 1.0);
                    (!uncertain && bounds.is_finite()).then_some(bounds)
                },
                refused_placed_expansions(),
            );
        }
        #[cfg(test)]
        if expands {
            EXPANDED.with(|n| n.set(n.get() + u64::from(!spent)));
        }
        // Pixel effects, shadows and pattern tiles already reject frame-dependent
        // raster fallbacks. A refused nested placement is equally frame-dependent.
        crate::fx::note_band_work_fallback(spent);
        let mounted = mounted.filter(|_| !spent);
        if spent {
            e = match placed_preview_art(p, blob) {
                Some(ExactPlacedArt::Document { read, .. }) => read,
                Some(ExactPlacedArt::Preview(im)) => return self.draw_image(ctx, f, &im, None),
                None => return,
            };
            let Some(preview_transform) = transform(&e) else { return };
            (m, k) = preview_transform;
        }
        if let Some(art) = e.replaced_art() {
            // The art as this document prints it, with the resources mounted here.
            let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&e.doc.composite_fonts);
            let visible = m.inverse().transform_rect_bbox(f.visible);
            // The IDs in it can be those of this document's own objects.
            let source = f.unseparated.and_then(|symbols| symbols.document().mounted_placement(p)?.replaced_art());
            let source = source.map(|art| crate::frame::SourceArt::new(art));
            let unseparated_art = source.as_ref().map(|art| art as &dyn crate::frame::SourceNodes);
            let inner = Frame { exact_pans: true, view: f.view * m, visible, px: f.px / k, output: f.output * m, unseparated_art, ..*f };
            return self.draw_art_inside(ctx, f, &inner, n, (&p.key, identity, art));
        }
        // The art in its own coordinates, with its own resources (its composite fonts included, and
        // none of the host document's).
        let _reads = e.doc.use_prepared_placed_reads();
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&e.doc.composite_fonts);
        let mut proof_doc = None;
        let mut source = None;
        let mut bitmap_source_doc = None;
        let mut child_plates = None;
        let separates = crate::proof::separates(f.opts);
        let overprints = self.mask_art_depth == 0 && crate::proof::overprints(f.opts);
        if separates {
            let kept = self.placed_proof_art.entry(p.key.clone()).or_default();
            kept.stamp = self.stamp;
            // The file's colors take the inks its swatch names have in the document that shows it.
            let inks = crate::proof::HostInks::of(f.doc);
            let current = kept.inks.as_ref() == Some(&inks);
            if !current || kept.source.as_ref().is_none_or(|doc| !Arc::ptr_eq(&doc.layers[0], &e.art)) {
                let mut doc = inks.applied_to(&e.doc);
                doc.layers.push(e.art.clone());
                kept.source = Some(Arc::new(doc));
                kept.inks = Some(inks);
            }
            source = kept.source.clone();
            if let Some(original) = source.as_ref() {
                let prepared = crate::proof::prepare(original, f.opts, &mut kept.art).into_owned();
                proof_doc = Some(kept.doc.insert(Arc::new(prepared)).clone());
                bitmap_source_doc = crate::proof::source_colors(original, f.opts, &mut kept.source_art).map(|prepared| match prepared {
                    std::borrow::Cow::Owned(doc) => Arc::new(doc),
                    std::borrow::Cow::Borrowed(_) => original.clone(),
                });
            }
            child_plates = crate::proof::plate_lut_kept(f.opts, source.as_deref().unwrap_or(&e.doc), kept.plates.as_ref());
            kept.plates.clone_from(&child_plates);
        } else if overprints {
            proof_doc = self.composite_placed_proof(&e, f.doc.setup.discard_white_overprint, f.opts);
        } else if crate::proof::overprints(f.opts) {
            // The art of an opacity mask is not prepared, but reading its files can let other reads go.
            self.frame_placed_composite_proofs.drop_unread();
        }
        let doc = proof_doc.as_deref().unwrap_or(&e.doc);
        let art = proof_doc.as_ref().map_or(&e.art, |d| &d.layers[0]);
        // Brushed strokes in the file are drawn with this frame's plate, which the file does not name.
        let symbols = doc
            .symbol_boxes()
            .quick()
            .with_darkened_files(overprints)
            .with_brush_plate(f.brush_plate.is_some_and(|plate| !plate.is_postscript()))
            .with_brush_check(vectorcraft_brush::is_brush);
        let visible = m.inverse().transform_rect_bbox(f.visible);
        let unseparated = source.as_deref().map(|doc| doc.symbol_boxes().quick().with_brush_check(vectorcraft_brush::is_brush));
        let bitmap_source = bitmap_source_doc
            .as_deref()
            .map(|doc| doc.symbol_boxes().quick().with_darkened_files(true).with_brush_check(vectorcraft_brush::is_brush));
        let inner = Frame {
            exact_pans: true,
            doc,
            symbols: &symbols,
            view: f.view * m,
            visible,
            px: f.px / k,
            output: f.output * m,
            plates: child_plates.as_deref().or(f.plates),
            unseparated: unseparated.as_ref(),
            bitmap_source: bitmap_source.as_ref(),
            mask_source: unseparated.as_ref(),
            unseparated_art: None,
            ..*f
        };
        if mounted.is_none() {
            let _inside = Inside::of(&p.key, identity);
            read_reshaped_files(&symbols, art);
        }
        // The host keeps the read document alive while it is placed. The prepared proof document
        // can be replaced between draws in a frame, so clear new input addresses after its draw
        // while keeping the inputs for comparison in later frames.
        let input_keys = proof_doc.is_some().then(|| self.doc_inputs.each_ref().map(|entry| entry.as_ref().map(|(key, _)| *key)));
        self.draw_art_inside(ctx, f, &inner, n, (&p.key, identity, art));
        self.clear_placed_input_addresses(input_keys);
        if !separates && proof_doc.is_some() {
            // The cache can evict this document, or its size may have kept it out of the cache.
            self.brushes.forget_document();
            self.frame_placed_composite_proofs.drawn(&e);
        }
    }

    /// Prepare composite overprints with the file's own swatches and the Discard White Overprint
    /// `discard_white` of the document that shows the file, reusing unchanged node identities.
    fn composite_placed_proof(&mut self, read: &Arc<ReadDocument>, discard_white: bool, opts: &RenderOptions) -> Option<Arc<Document>> {
        let key = Arc::as_ptr(read) as usize;
        let weak = Arc::downgrade(read);
        if let Some(kept) = self.frame_placed_composite_proofs.get(&weak, discard_white) {
            return kept.doc.clone();
        }
        if let Some(kept) = self.placed_composite_proof.get_if(&key, self.stamp, |kept| kept.is_of(&weak, discard_white)) {
            return kept.doc.clone();
        }

        self.frame_placed_composite_proofs.drop_unread();
        let mut file = (*read.doc).clone();
        file.drop_editable_read();
        file.setup.discard_white_overprint = discard_white;
        file.layers = vec![read.art.clone()];
        let mut kept = None;
        let prepared = match crate::proof::prepare(&file, opts, &mut kept) {
            std::borrow::Cow::Owned(prepared) => Some(prepared),
            std::borrow::Cow::Borrowed(_) => None,
        };
        let brush_marks = kept.and_then(|kept| kept.brush_marks);
        // Characters and the files placed in this one read the setting as they are drawn.
        let doc = prepared.or_else(|| (read.doc.setup.discard_white_overprint != discard_white).then(|| file.clone())).map(Arc::new);
        let proof = CompositeProof { read: weak, discard_white, brush_marks, doc: doc.clone() };
        let bytes = proof.bytes().filter(|&bytes| bytes <= crate::lru::PLACED_COMPOSITE_PROOF_BUDGET);
        let cached = bytes.is_some_and(|bytes| self.placed_composite_proof.insert(key, proof.clone(), bytes, self.stamp));
        if !cached {
            self.frame_placed_composite_proofs.insert(proof, &file);
        }
        doc
    }

    /// Draw `art`, that of the placed document `n` of file `key` in frame `f`, in frame `inner`. The
    /// images that it places count those around `n`.
    fn draw_art_inside(&mut self, ctx: &mut RenderContext, f: &Frame, inner: &Frame, n: &Node, (key, identity, art): (&str, u64, &Arc<Node>)) {
        let _inside = Inside::of(key, identity);
        // Its art follows this document's Show Images in Outline Mode, not the file's.
        let host = self.host_outline_images.replace(self.shows_outline_images(f));
        // The placed document has its own node IDs. Save the host's image hash too.
        let (stage_instance, images) = (self.fx_stage_instance.take(), self.live.images.take());
        match vectorcraft_doc::symbol_overrides::shared_art_in_images(art, n) {
            Some(counted) => self.draw_placed_art(ctx, inner, &Arc::new(counted), false),
            None => self.draw_arc(ctx, inner, art),
        }
        (self.fx_stage_instance, self.live.images) = (stage_instance, images);
        self.host_outline_images = host;
    }

    /// Draw placed document `p` as its box crossed from corner to corner ([`Self::crosses_placed`]).
    /// Its file is still read when its bytes are at hand: once the frame shows images again, the art
    /// its effects and its group's effects make comes from the read kept. The box alone does not have
    /// a linked file read from disk.
    pub(crate) fn draw_crossed_placed(&mut self, ctx: &mut RenderContext, f: &Frame, p: &PlacedDocument) {
        if let Some(blob) = f.doc.images.get(&p.key) {
            let _ = read_placed(p, blob);
        }
        self.draw_crossed_box(ctx, f, p.corners());
    }

    /// Whether `f` draws a placed document as its box crossed from corner to corner and none of
    /// its art: in Outline mode without Show Images in Outline Mode ([`Self::shows_outline_images`]).
    pub(crate) fn crosses_placed(&self, f: &Frame) -> bool {
        f.opts.outline && !self.shows_outline_images(f)
    }

    /// Draw `p` from its bitmap at this zoom step, or (while that is made, or when it can't be)
    /// another step's, or a placeholder. False when bitmaps don't suit (too large, or not kept
    /// past [`MAX_BYTES`]), and in a draft whose file a draft can change or whose answer is no
    /// longer kept.
    fn draw_placed_bitmap(&mut self, ctx: &mut RenderContext, f: &Frame, p: &PlacedDocument) -> bool {
        let m = f.view * p.xf;
        let cms = vectorcraft_color::cms::active();
        let Some((key, step)) = bitmap_key(f, p, &cms) else { return false };
        if p.width * step > MAX_SIDE || p.height * step > MAX_SIDE {
            return false;
        }
        let Some(blob) = f.doc.images.get(&p.key).cloned() else { return true };
        // Not kept past [`MAX_BYTES`]: drawn exactly.
        if lock(&UNKEPT).contains(&key) {
            return false;
        }
        let known = lock(&BITMAPS).map.contains_key(&key);
        let from_file = (!known).then(|| shown_key(&cms, p, None));
        let (found, nearest, keep) = {
            let mut b = lock(&BITMAPS);
            if let Some(from_file) = from_file {
                b.adopt(&key, from_file);
            }
            // The clock when this frame first drew a placed document's bitmap.
            let keep = *self.placed_frame.get_or_insert(b.clock);
            let found = b.for_display(&key);
            let nearest = if found.is_none() { b.nearest(&key, false).map(|(pm, _, drawn)| (pm, drawn)) } else { None };
            (found, nearest, keep)
        };
        // Each bitmap with its inputs: whether it lacks an image for want of memory for its inks, and
        // its contour gradients that were not drawn at their resolution.
        // A bitmap drawn with older inputs is made again and shown until the new one is ready.
        let (found, stale) = match found {
            Some((pm, stale, drawn)) => (Some((pm, drawn)), stale),
            None => (None, false),
        };
        let shown = match found {
            Some(shown) if !stale => Some(shown),
            // It can't be made: the one made before, another step's, or the placeholder. Another
            // step's doesn't count as lacking an image: drawing again wouldn't make it either.
            _ if lock(&FAILED).contains(&key) => found.or(nearest.map(|(pm, drawn)| (pm, Inputs { no_inks: false, ..drawn }))),
            _ => {
                let from_file = shown_key(&cms, p, None);
                if schedule(Job { key: key.clone(), object: p.clone(), blob, step, keep, scope: Some(capture_scope()), cms, from_file }) {
                    // An inline make ran out of the frame's allowance. Exact drawing gets
                    // the restored allowance and can use the nested files' previews.
                    return false;
                }
                // Made here and now (no threads), or meanwhile the one made before or another step's,
                // or one made now that is already out of date.
                let mut b = lock(&BITMAPS);
                let (made, stale) = match b.for_display(&key) {
                    Some((pm, stale, drawn)) => (Some((pm, drawn)), stale),
                    None => (None, false),
                };
                if stale { found.or(nearest).or(made) } else { made.or(found).or(nearest) }
            }
        };
        // A draft of a file first read by the job just scheduled draws it exactly once that read
        // finds that a draft can change its art ([`draft_changes`]), or when that answer is no
        // longer kept.
        if f.opts.three_d_draft && lock(&DRAFT_SENSITIVE).get(&p.key).copied().unwrap_or(true) {
            return false;
        }
        let rect = Rect::new(0.0, 0.0, p.width, p.height);
        match shown {
            Some((pm, Inputs { no_inks, contours, .. })) => {
                // A raster kept with a bitmap that lacks an image for want of memory for its inks,
                // another step's too, is drawn again, as one that lacks the image itself is.
                if no_inks {
                    crate::paint::refuse_inks(&Arc::from(p.key.as_str()));
                }
                let (sx, sy) = (p.width / pm.width().max(1) as f64, p.height / pm.height().max(1) as f64);
                // With image smoothing off a bitmap (or a saved preview standing in for the file)
                // keeps hard pixel edges when it is scaled.
                let smooth = f.opts.smooths_image(m * Affine::scale_non_uniform(sx, sy));
                let quality = if smooth { peniko::ImageQuality::Medium } else { peniko::ImageQuality::Low };
                let sampler = peniko::ImageSampler { quality, ..Default::default() };
                self.stats.add_contours(contours);
                ctx.set_paint(vello_cpu::Image { image: vello_cpu::ImageSource::Pixmap(pm), sampler });
                ctx.set_transform(m);
                ctx.set_paint_transform(Affine::scale_non_uniform(sx, sy));
                ctx.fill_rect(&kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1));
                self.count_image(ctx, m, &rect);
                ctx.reset_paint_transform();
            }
            None => {
                // Coming, or it can't be made: a light box where it shows.
                ctx.set_transform(m);
                ctx.set_paint(peniko::Color::from_rgba8(128, 128, 128, 40));
                ctx.fill_rect(&kurbo::Rect::new(rect.x0, rect.y0, rect.x1, rect.y1));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::placed_document::{serial, white_preview};

    /// A placement of file `key`, linked by `path`.
    fn linked_placement(key: &str, path: &str) -> PlacedDocument {
        PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new(path),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        }
    }

    /// A file whose read was let go before a frame found it is read again when its bitmap cannot show its
    /// blend mode.
    #[test]
    fn a_blending_file_let_go_before_the_next_frame_is_read_again() {
        use vectorcraft_doc::NodeId;

        let _serial = serial();
        let mut d = crate::tests::placed_document::doc_with("blends-let-go-early", b"multiply early");
        let red = vectorcraft_doc::Appearance::basic(
            vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0)),
            vectorcraft_color::Paint::None,
            0.0,
        );
        let below = Node::path(NodeId(70), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), red);
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, below).unwrap();
        let opts = RenderOptions { background: Some([255; 4]), progressive_placed: true, ..Default::default() };
        let frame = || {
            let pixel = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &opts).pixel(50, 30);
            wait_idle();
            pixel
        };
        frame();
        vectorcraft_doc::placed_document::with_previews(|| drop(d.with_placed_art()));
        assert_eq!([frame(), frame()], [[0, 0, 255, 255], [0, 0, 0, 255]], "the bitmap, then the file");
    }

    /// Of equal files in two folders, whose linked files differ, one blends with the art below. What was
    /// found of each is remembered for its own folder, whichever was looked at last.
    #[test]
    fn what_a_file_draws_past_its_bitmap_is_remembered_for_its_folder() {
        use vectorcraft_color::{BlendMode, Color, Paint};
        use vectorcraft_doc::placed_document::{prime, read_cached_file};
        use vectorcraft_doc::{Appearance, NodeId};

        let _serial = serial();
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let blob = ImageBlob::new("application/json", b"past-in-two-folders".to_vec());
        let reads = [("/art/one/card.vectorcraft", BlendMode::Multiply), ("/art/two/card.vectorcraft", BlendMode::Normal)].map(|(path, blend)| {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut page = Node::path(NodeId(3), craft_geom::shapes::rectangle(frame), look);
            page.blend = blend;
            let mut file = Document::new(40.0, 20.0);
            // A file with images can link to them, so its read counts for one folder only.
            file.images.insert("linked".into(), ImageBlob::new("image/png", path.as_bytes().to_vec()));
            let p = linked_placement("past-in-two-folders", path);
            prime(&p, blob.bytes.clone(), (file, Node::group(NodeId(1), vec![Arc::new(page)]), frame));
            let read = read_cached_file(&p, &blob.bytes).expect("the read");
            (p, read)
        });
        for (p, read) in &reads {
            past_bitmap(p, read);
        }
        assert_eq!(reads.each_ref().map(|(p, _)| remembered_past(p).map(|past| past.blends)), [Some(true), Some(false)]);
    }

    /// What the art of a file paints past its crop is found again for a frame with the other Layer Options
    /// setting: a layer whose Preview is off paints past its clip on screen, and an export clips it.
    #[test]
    fn what_a_file_paints_past_its_crop_follows_the_layer_options() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, NodeId};

        let _serial = serial();
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let page = |id, x: f64, fill| {
            let shape = craft_geom::shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 20.0));
            Arc::new(Node::path(NodeId(id), shape, Appearance::basic(fill, Paint::None, 0.0)))
        };
        let mut layer = Node::layer(NodeId(2), "Outlined", vectorcraft_doc::LayerColor::Preset(0));
        let NodeKind::Layer { children, clip, preview, .. } = &mut layer.kind else { panic!("a layer") };
        *children = vec![page(3, 0.0, Paint::None), page(4, 500.0, Paint::solid(Color::BLACK))];
        (*clip, *preview) = (true, false);
        let mut file = Document::new(40.0, 20.0);
        file.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outlined".into(), art: Arc::new(layer) });
        let instance = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Outlined".into(), xf: Affine::IDENTITY });
        // Files with a layer that has effects of its own are measured.
        let mut shadowed = Node::group(NodeId(6), vec![page(7, 0.0, Paint::solid(Color::BLACK))]);
        let params = serde_json::json!({"x": 14, "y": 10, "blur": 1, "opacity": 100});
        shadowed.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        let art = Node::group(NodeId(1), vec![Arc::new(shadowed), Arc::new(instance)]);
        let key = "past-layer-options";
        let p = PlacedDocument { bounding: true, ..linked_placement(key, "/art/options.vectorcraft") };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, frame));
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(key.into(), blob);

        for options in [false, true, false] {
            let _mode = LayerMode { options, ..LayerMode::EXPORT }.enter();
            let painted = painted_past_crop(&host, &p).expect("the shadow reaches past the crop");
            assert_eq!(painted.x1 > 500.0, options, "with Layer Options {options}: {painted:?}");
        }
    }

    /// The shadow of a layer whose Preview is off reaches past the crop only where Layer Options do not count:
    /// in outline, the layer draws without its effects. Measured for one of the two, both are remembered.
    #[test]
    fn what_a_layer_without_preview_draws_past_the_crop_is_remembered_for_layer_options() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::placed_document::{prime, read_cached_file};
        use vectorcraft_doc::{Appearance, NodeId};

        let _serial = serial();
        let key = "past-crop-layer-options";
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut file = Document::new(40.0, 20.0);
        let id = file.layers[0].id;
        file.insert(Some(id), 0, Node::path(NodeId(3), craft_geom::shapes::rectangle(frame), look)).unwrap();
        let layer = Arc::make_mut(&mut file.layers[0]);
        let params = serde_json::json!({"x": 14, "y": 10, "blur": 1, "opacity": 100});
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        let NodeKind::Layer { preview, .. } = &mut layer.kind else { panic!("a layer") };
        *preview = false;
        let art = Node::group(NodeId(90), vec![file.layers[0].clone()]);

        let p = PlacedDocument { bounding: true, ..linked_placement(key, "/art/layer-options.vectorcraft") };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        prime(&p, blob.bytes.clone(), (file, art, frame));
        let read = read_cached_file(&p, &blob.bytes).expect("the read");
        let mode = |options: bool| LayerMode { options, ..LayerMode::EXPORT }.enter();
        {
            let _mode = mode(false);
            assert!(past_bitmap(&p, &read).painted.is_some_and(|b| b.x1 > 53.0), "measured without Layer Options");
        }
        for options in [false, true] {
            let _mode = mode(options);
            assert_eq!(remembered_past(&p).unwrap().painted.is_some(), !options, "remembered with Layer Options {options}");
        }
    }

    /// The art of a file is not measured again while it is being measured, so that a file whose art shows
    /// the file itself is measured to an end.
    #[test]
    fn art_is_not_measured_again_while_it_is_measured() {
        let _serial = serial();
        let d = crate::tests::placed_document::doc_with("measured-once", b"shadowed");
        let NodeKind::PlacedDocument(p) = &d.node(vectorcraft_doc::NodeId(50)).unwrap().kind else { panic!("expected a placed document") };
        let read = vectorcraft_doc::placed_document::read(p, &d.images[&p.key].bytes).expect("the read");
        let measured = || measured_past_crop(p, &read).map(|painted| painted.is_some());
        let within = {
            let _measuring = Measuring::begin(&p.key).expect("nothing is measured yet");
            measured()
        };
        assert_eq!([within, measured()], [None, Some(true)], "while it is measured, then after");
    }

    /// Of two files that place each other, each is found to paint past the box it is cropped to, whichever
    /// is measured first.
    #[test]
    fn files_that_place_each_other_are_both_measured_past_their_crops() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, NodeId};

        let _serial = serial();
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let cropped = |key: &str| PlacedDocument { bounding: true, ..linked_placement(key, "/art/mutual.vectorcraft") };
        let place = |key: &str| Arc::new(Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(cropped(key)))));
        // The layer that casts a shadow past the page is in one file only.
        let page = Node::path(NodeId(3), craft_geom::shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut layer = Node::group(NodeId(4), vec![Arc::new(page)]);
        let params = serde_json::json!({"x": 14, "y": 10, "blur": 1, "opacity": 100});
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
        let keys = ["mutual-shadow", "mutual-plain"];
        let blobs = keys.map(|key| ImageBlob::new("application/json", key.as_bytes().to_vec()));
        let mut host = Document::new(100.0, 100.0);
        host.images.extend(keys.map(String::from).into_iter().zip(blobs.clone()));
        let arts = [vec![Arc::new(layer), place(keys[1])], vec![place(keys[0])]];
        for ((key, blob), art) in keys.iter().zip(&blobs).zip(arts) {
            let mut file = Document::new(40.0, 20.0);
            file.images.clone_from(&host.images);
            vectorcraft_doc::placed_document::prime(&cropped(key), blob.bytes.clone(), (file, Node::group(NodeId(1), art), frame));
        }
        assert_eq!(keys.map(|key| painted_past_crop(&host, &cropped(key)).is_some()), [true, true]);
    }

    /// What a file placed in another one paints past its crop is found when only the outer file holds its read.
    #[test]
    fn a_nested_file_that_only_its_file_holds_is_measured_past_the_crop() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, NodeId};

        let _serial = serial();
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let cropped = |key: &str| PlacedDocument { bounding: true, ..linked_placement(key, "/art/held-by-its-file.vectorcraft") };
        let [outer, inner] = ["past-crop-outer", "past-crop-inner"].map(cropped);
        let [outer_blob, inner_blob] = [&outer, &inner].map(|p| ImageBlob::new("application/json", p.key.as_bytes().to_vec()));
        // A layer with a stroke of its own that reaches past the page.
        let page = Node::path(NodeId(3), craft_geom::shapes::rectangle(frame), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut layer = Node::group(NodeId(4), vec![Arc::new(page)]);
        layer.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0).into();
        let mut file = Document::new(40.0, 20.0);
        file.images.insert(inner.key.clone(), inner_blob.clone());
        file.keep_placed_read(&inner, inner_blob.bytes, (Document::new(40.0, 20.0), Node::group(NodeId(1), vec![Arc::new(layer)]), frame));
        let placed = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(inner)));
        let art = Node::group(NodeId(1), vec![Arc::new(placed)]);
        vectorcraft_doc::placed_document::prime(&outer, outer_blob.bytes.clone(), (file, art, frame));
        let mut host = Document::new(100.0, 100.0);
        host.images.insert(outer.key.clone(), outer_blob);
        assert!(painted_past_crop(&host, &outer).is_some_and(|b| b.x1 > 43.0));
    }

    #[test]
    fn rings_of_cropped_files_are_measured_once_per_layer_options_setting() {
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::NodeId;
        use vectorcraft_doc::placed_document::read_cached_file;

        let _serial = serial();
        let _mode = LayerMode::EXPORT.enter();
        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let page = Node::path(NodeId(3), craft_geom::shapes::rectangle(frame), look);
        // The eight-file ring fits in MAX_DEPTH. Its next placement points back to the first file.
        for (size, expected) in [(2, 4), (4, 8), (8, 16)] {
            let ring: Vec<_> = (0..size)
                .map(|i| {
                    let key = format!("past-crop-measurement-ring-{size}-{i}");
                    let p = PlacedDocument { bounding: true, ..linked_placement(&key, "/art/measurement-ring.vectorcraft") };
                    let blob = ImageBlob::new("application/json", key.into_bytes());
                    (p, blob)
                })
                .collect();
            for (i, (p, blob)) in ring.iter().enumerate() {
                let (next, next_blob) = &ring[(i + 1) % ring.len()];
                let mut file = Document::new(40.0, 20.0);
                let id = file.layers[0].id;
                file.insert(Some(id), 0, page.clone()).unwrap();
                Arc::make_mut(&mut file.layers[0]).appearance =
                    vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0).into();
                file.images.insert(next.key.clone(), next_blob.clone());
                let placed = Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(next.clone())));
                let art = Node::group(NodeId(90), vec![file.layers[0].clone(), Arc::new(placed)]);
                vectorcraft_doc::placed_document::prime(p, blob.bytes.clone(), (file, art, frame));
            }
            let (first, blob) = &ring[0];
            let read = read_cached_file(first, &blob.bytes).expect("the read");
            CROP_MEASUREMENTS.set(0);
            past_bitmap(first, &read);
            let count = CROP_MEASUREMENTS.replace(0);
            let remembered = [false, true].map(|options| {
                let _mode = LayerMode { options, ..LayerMode::EXPORT }.enter();
                remembered_past(first).is_some_and(|past| past.painted.is_some_and(|b| b.x1 > 43.0))
            });
            {
                let mut known = lock(&PAST_BITMAPS);
                for (p, _) in &ring {
                    let mut key = past_key(p);
                    known.remove(&key);
                    key.3 = true;
                    known.remove(&key);
                }
            }
            assert_eq!(count, expected, "{size} files");
            assert_eq!(remembered, [true, true], "both Layer Options results for the first of {size} files");
        }
    }

    /// The objects of the files placed in a file count for each place that shows them, also when a file
    /// was read from another buffer with the same bytes. A file that places itself counts as deep as it is drawn.
    #[test]
    fn the_objects_of_nested_files_count_for_each_place() {
        use vectorcraft_doc::placed_document::{prime, read_cached_file};

        let frame = Rect::new(0.0, 0.0, 40.0, 20.0);
        let blob = |key: &str| ImageBlob::new("application/json", key.as_bytes().to_vec());
        let read_as = |key: &str, art: Vec<Arc<Node>>, images: &[&str]| {
            let mut file = Document::new(40.0, 20.0);
            file.images.extend(images.iter().map(|key| (key.to_string(), blob(key))));
            let p = linked_placement(key, "/art/counted.vectorcraft");
            let bytes = blob(key).bytes;
            prime(&p, bytes.clone(), (file, Node::group(vectorcraft_doc::NodeId(1), art), frame));
            read_cached_file(&p, &bytes).expect("the read")
        };
        let place = |key: &str| {
            Arc::new(Node::new(vectorcraft_doc::NodeId(2), NodeKind::PlacedDocument(Box::new(linked_placement(key, "/art/counted.vectorcraft")))))
        };
        let object = Arc::new(Node::group(vectorcraft_doc::NodeId(3), vec![]));
        let half = read_as("counted-half", vec![object; MOST_EXACT_OBJECTS / 2], &[]);
        let once = read_as("counted-once", vec![place("counted-half")], &["counted-half"]);
        let twice = read_as("counted-twice", vec![place("counted-half"); 2], &["counted-half"]);
        assert_eq!([&half, &once, &twice].map(few_objects), [true, true, false]);
        // Each level of the second file shows four times as many as the one around it.
        let itself = read_as("counted-itself", vec![place("counted-itself")], &["counted-itself"]);
        let often = read_as("counted-often", vec![place("counted-often"); 4], &["counted-often"]);
        assert_eq!([&itself, &often].map(few_objects), [true, false], "files that place themselves");
    }

    /// The files placed in the art of a stored brush or graph design of a file count, and so do the objects
    /// beside them there.
    #[test]
    fn the_files_placed_in_the_brushes_and_graph_designs_of_a_file_count() {
        use vectorcraft_doc::NodeId;
        use vectorcraft_doc::placed_document::{prime, read_cached_file};

        let blob = |key: &str| ImageBlob::new("application/json", key.as_bytes().to_vec());
        let read_as = |key: &str, art: Vec<Arc<Node>>, file: Document| {
            let p = linked_placement(key, "/art/resources.vectorcraft");
            let bytes = blob(key).bytes;
            prime(&p, bytes.clone(), (file, Node::group(NodeId(1), art), Rect::new(0.0, 0.0, 40.0, 20.0)));
            read_cached_file(&p, &bytes).expect("the read")
        };
        let object = || Arc::new(Node::group(NodeId(3), vec![]));
        let _half = read_as("resource-half", vec![object(); MOST_EXACT_OBJECTS / 2], Document::new(40.0, 20.0));
        let place = || {
            let p = linked_placement("resource-half", "/art/resources.vectorcraft");
            Arc::new(Node::new(NodeId(2), NodeKind::PlacedDocument(Box::new(p))))
        };
        for in_brush in [true, false] {
            let holder = |places: usize| {
                let mut file = Document::new(40.0, 20.0);
                file.images.insert("resource-half".into(), blob("resource-half"));
                let art = Arc::new(Node::group(NodeId(4), vec![place(); places]));
                if in_brush {
                    file.mounted_art.push((art, serde_json::Value::Null));
                } else {
                    file.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Design".into(), art });
                }
                read_as(&format!("resource-{in_brush}-{places}"), vec![object()], file)
            };
            let [once, twice] = [1, 2].map(holder);
            assert!(once.places_files(), "in a brush {in_brush}");
            // The file's group and the object in it, the group in the resource and the placed file.
            assert_eq!(once.object_count(), 4, "in a brush {in_brush}");
            assert_eq!([&once, &twice].map(few_objects), [true, false], "in a brush {in_brush}");
        }
    }

    /// A preview whose color settings were dropped for those of others is not taken for a new one, which would
    /// show it as right in any settings, until its colors are noted again.
    #[test]
    fn a_preview_whose_colors_were_dropped_is_not_taken_for_a_new_one() {
        let mut kept = PreviewColors::default();
        let (first, other) = (1, 2);
        assert!(kept.shows_now(0, first), "a new preview has the colors it is first shown in");
        assert!(!kept.shows_now(0, other));
        for id in 1..=PREVIEW_COLORS_KEPT.0 as u64 {
            kept.of(id).push(first);
        }
        assert_eq!([kept.shows_now(0, first), kept.shows_now(0, other)], [false, false], "dropped for the last one");
        assert!(kept.shows_now(u64::MAX, other), "one of which nothing was known");
        kept.of(0).push(other);
        assert_eq!([kept.shows_now(0, first), kept.shows_now(0, other)], [false, true], "noted again");
        // Past the limit on what is remembered, one that is not known can be one that was dropped.
        for id in 0..=PREVIEWS_FORGOTTEN as u64 {
            kept.forget(1_000_000 + id);
        }
        assert!(!kept.shows_now(u64::MAX - 1, other));
        assert!(kept.forgotten.is_empty());
    }

    /// A linked file that workers read too often is not read again before the pause ends. Art made with
    /// its preview, drawn as it is or with an effect, counts as standing in for the file.
    #[test]
    fn a_linked_file_read_too_often_shows_its_preview_in_the_pause() {
        let _serial = serial();
        let (p, blob) = (linked_placement("linked-too-often", "/art/linked-too-often.vectorcraft"), white_preview());
        let key = nested_key(&p, &blob, false);
        // Saturating subtraction keeps the pause from ending during this test.
        lock(&NESTED).files.insert(key.clone(), NestedRead { reads: MAX_NESTED_READS, last_read: u64::MAX, ..Default::default() });
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert(p.key.clone(), blob.clone());
        let _reads = CanvasReads::set(true);
        let before = stand_ins();
        assert!(read_linked_later(&p, &blob).is_none(), "the preview");
        assert_eq!(stand_ins(), before + 1, "drawn as it is");
        let ((), unread) = with_unread(|| leave_file_without_bytes(&p, &blob, &doc));
        assert_eq!(unread, HashMap::from([(p.key.clone(), true)]), "a tile with an effect on it lists it");
        assert_eq!(stand_ins(), before + 2, "with an effect");
        let entry = lock(&NESTED).files.remove(&key).expect("the entry");
        assert!(!entry.reading, "no worker reads it");
    }

    /// Two links to one file are both asked for, since one of them can be broken; a repeated link is
    /// asked for once.
    #[test]
    fn unread_files_lists_each_path_that_links_to_a_file() {
        let key = "unread-by-two-links";
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert(key.into(), white_preview());
        let paths = ["/art/first.vectorcraft", "/art/second.vectorcraft"];
        let placed = [paths[0], paths[1], paths[0]]
            .map(|path| Arc::new(Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(linked_placement(key, path))))));
        let group = Node::group(doc.alloc_id(), placed.to_vec());
        let unread = unread_files(&doc.symbol_boxes(), &group, true);
        let mut found: Vec<&str> = unread.iter().map(|p| p.link.path.as_str()).collect();
        found.sort_unstable();
        assert_eq!(found, paths);
    }

    #[test]
    fn zoom_steps_are_powers_of_two_at_or_above_the_scale() {
        assert_eq!(step(1.0), Some(1.0));
        assert_eq!(step(1.2), Some(2.0));
        assert_eq!(step(0.3), Some(0.5));
        assert_eq!(step(5.0), Some(8.0));
        assert_eq!(step(1e-9), Some(MIN_STEP));
        assert_eq!(step(f64::NAN), None);
        assert_eq!(step(0.0), None);
    }

    /// Each render outside a canvas frame reads a file that could not be read again once. A canvas
    /// frame that reads files at once, as in the browser, does not read it again.
    #[test]
    fn only_a_render_outside_a_canvas_frame_tries_an_unreadable_file_again() {
        let p = PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/tried-again.vectorcraft"),
            key: "tried-again".into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let tries = |canvas: bool| {
            let _reads = CanvasReads::frame(canvas, false);
            [tries_again(&p), tries_again(&p)]
        };
        assert_eq!(tries(false), [false; 2], "nothing is known of the file");
        lock(&FILE_READS).insert(unread_key(&p), FileReads { failed: true, ..FileReads::default() });
        for _ in 0..2 {
            assert_eq!(tries(false), [true, false], "once in each render");
            assert_eq!(tries(true), [false; 2], "a canvas frame");
        }
    }

    /// A file placed in other files is told of under the key of the one the document holds.
    #[test]
    fn a_nested_file_is_made_for_the_outermost_one() {
        for key in ["a-1", "placed:a-1/b-1", "placed:placed:a-1/b-1/c-1", "placed:a-1~2/b-1", "placed:placed:a-1~2/b-1~3/c-1"] {
            assert_eq!(outermost(key), "a-1", "{key}");
        }
    }

    /// Past the budget, the bitmaps drawn least recently are dropped, but not those drawn since
    /// the frame that asked for the new one began; past the most, the new one is not kept.
    #[test]
    fn bitmaps_drawn_in_the_frame_stay_up_to_the_most_kept() {
        let mut b = Bitmaps::default();
        // 400 bytes each: a budget of 1,000 bytes and at most 2,000.
        let limits = (1000, 2000);
        let key = |name: &str| (name.to_string(), 1f64.to_bits(), (false, (true, false), true, false), 0, false);
        let pm = || (Pixmap::new(10, 10), Inputs::default());
        for name in ["a", "b", "c"] {
            assert!(b.insert(key(name), pm(), 1.0, 0, limits));
        }
        assert_eq!(b.bytes, 1200, "all made in the frame: kept past the budget");
        // The next frame begins and draws "a", then asks for "d".
        let frame = b.clock;
        assert!(b.get(&key("a")).is_some());
        assert!(b.insert(key("d"), pm(), 1.0, frame, limits));
        let mut kept: Vec<&str> = b.map.keys().map(|(name, _, _, _, _)| name.as_str()).collect();
        kept.sort_unstable();
        assert_eq!((kept, b.bytes), (vec!["a", "d"], 800), "b and c, not drawn since, are dropped");
        for name in ["e", "f", "g"] {
            assert!(b.insert(key(name), pm(), 1.0, frame, limits), "{name}");
        }
        assert_eq!(b.bytes, 2000);
        assert!(!b.insert(key("h"), pm(), 1.0, frame, limits), "past the most: not kept");
        assert!(!b.map.contains_key(&key("h")) && b.bytes == 2000);
    }

    /// While a bitmap is made, another step's bitmap stands in only when it has the same marks on
    /// undecoded images, image smoothing and color context.
    #[test]
    fn a_stand_in_bitmap_has_the_same_marks() {
        let mut b = Bitmaps::default();
        let limits = (BUDGET, MAX_BYTES);
        assert!(b.insert(
            ("a".into(), 1f64.to_bits(), (false, (true, false), true, false), 0, false),
            (Pixmap::new(10, 10), Inputs::default()),
            1.0,
            0,
            limits
        ));
        assert!(b.insert(
            ("a".into(), 4f64.to_bits(), (true, (true, false), true, false), 0, false),
            (Pixmap::new(40, 40), Inputs::default()),
            4.0,
            0,
            limits
        ));
        let other = ("a".into(), 4f64.to_bits(), (false, (true, false), true, false), 1, false);
        assert!(b.insert(other.clone(), (Pixmap::new(40, 40), Inputs::default()), 4.0, 0, limits));
        let own = b.get(&other).unwrap().0;
        let mut nearest = |name: &str, images, colors| b.nearest(&(name.into(), 2f64.to_bits(), images, colors, false), false);
        assert_eq!(nearest("a", (false, (true, false), true, false), 0).map(|n| n.1), Some(1.0));
        assert_eq!(nearest("a", (true, (true, false), true, false), 0).map(|n| n.1), Some(4.0));
        assert!(nearest("b", (false, (true, false), true, false), 0).is_none());
        assert!(nearest("a", (false, (false, false), true, false), 0).is_none(), "smoothed bitmaps don't stand in for hard-edged ones");
        assert!(Arc::ptr_eq(&own, &nearest("a", (false, (true, false), true, false), 1).unwrap().0), "the matching context supplies the stand-in");
        assert!(nearest("a", (false, (true, false), true, false), 2).is_none(), "another color context cannot supply a stand-in");
    }

    #[test]
    fn displayed_stand_ins_survive_insertions_in_the_same_frame() {
        for exact_preview in [false, true] {
            let mut b = Bitmaps::default();
            let key = |name: &str, zoom: f64, trim| (name.to_string(), zoom.to_bits(), (false, (true, false), true, false), 0, trim);
            let current = key("linked", 1.0, true);
            let other = key("linked", 2.0, !exact_preview);
            let inputs = Inputs { trim: Some(trim_key()), contours: ContourCounts::FALLBACK, ..Inputs::default() };
            let limits = (800, 1600);
            assert!(b.insert(other.clone(), (Pixmap::new(10, 10), inputs), 2.0, 0, limits));
            if exact_preview {
                let unread = Inputs { unread: true, ..Inputs::default() };
                assert!(b.insert(current.clone(), (Pixmap::new(10, 10), unread), 1.0, 0, limits));
            } else {
                assert!(b.for_display(&current).is_none());
                assert!(b.insert(key("unused", 1.0, true), (Pixmap::new(10, 10), inputs), 1.0, 0, limits));
            }
            let frame = b.clock;
            let render = b.map[&other].pm.clone();
            let displayed = if exact_preview { b.for_display(&current) } else { b.nearest(&current, false).map(|(pm, _, drawn)| (pm, false, drawn)) };
            let (pm, _, Inputs { contours, .. }) = displayed.unwrap();
            assert!(Arc::ptr_eq(&pm, &render));
            assert!(b.insert(key("new", 1.0, true), (Pixmap::new(10, 10), inputs), 1.0, frame, limits));
            assert!(b.map.get(&other).is_some_and(|b| Arc::ptr_eq(&b.pm, &render)), "the displayed render survives eviction");
            if exact_preview {
                assert!(b.map.get(&current).is_some_and(|b| b.inputs.unread), "the completed read attempt survives eviction");
                let (shown, stale, drawn) = b.for_display(&current).unwrap();
                assert!(!stale && Arc::ptr_eq(&shown, &render), "the next frame can use the same render without another read");
                assert_eq!(drawn.contours, inputs.contours);
            }
            assert!(b.insert(other.clone(), (Pixmap::new(10, 10), Inputs::default()), 2.0, frame, limits));
            assert!(!Arc::ptr_eq(&b.map[&other].pm, &pm));
            assert_eq!(contours, inputs.contours, "the displayed bitmap keeps its counts after replacement");
        }
    }

    /// An unread file shows a render with matching trimming first, then any render, then its preview.
    #[test]
    fn an_unread_file_keeps_its_render_across_a_trim_change() {
        let mut b = Bitmaps::default();
        let limits = (BUDGET, MAX_BYTES);
        let key = |step: f64, trim| ("a".into(), step.to_bits(), (false, (true, false), true, false), 0, trim);
        let current = key(1.0, true);
        let old = Inputs { trim: Some(with_trim_inner_lobes(false, trim_key)), ..Inputs::default() };
        assert!(b.insert(key(1.0, false), (Pixmap::new(10, 10), old), 1.0, 0, limits));
        let other = b.get(&key(1.0, false)).unwrap().0;
        assert!(b.get(&current).is_none());
        assert!(Arc::ptr_eq(&other, &b.nearest(&current, false).unwrap().0));

        let unread = Inputs { unread: true, ..Inputs::default() };
        let off_zoom = key(2.0, false);
        assert!(b.insert(off_zoom.clone(), (Pixmap::new(20, 20), unread), 2.0, 0, limits));
        let preview = b.get(&off_zoom).unwrap().0;
        assert!(Arc::ptr_eq(&preview, &b.for_display(&off_zoom).unwrap().0));

        assert!(b.insert(current.clone(), (Pixmap::new(10, 10), unread), 1.0, 0, limits));
        assert!(b.insert(key(2.0, true), (Pixmap::new(20, 20), unread), 2.0, 0, limits));
        assert!(Arc::ptr_eq(&other, &b.for_display(&current).unwrap().0));
        let preview_only = ("preview".into(), 1f64.to_bits(), (false, (true, false), true, false), 0, true);
        assert!(b.insert(preview_only.clone(), (Pixmap::new(10, 10), unread), 1.0, 0, limits));
        let preview = b.get(&preview_only).unwrap().0;
        assert!(Arc::ptr_eq(&preview, &b.for_display(&preview_only).unwrap().0));

        with_trim_inner_lobes(true, || {
            let fresh = Inputs { trim: Some(trim_key()), contours: ContourCounts::FALLBACK, ..Inputs::default() };
            assert!(b.insert(key(4.0, true), (Pixmap::new(40, 40), fresh), 4.0, 0, limits));
            let matching = b.get(&key(4.0, true)).unwrap().0;
            assert!(Arc::ptr_eq(&matching, &b.for_display(&current).unwrap().0));

            assert!(b.insert(current.clone(), (Pixmap::new(10, 10), fresh), 1.0, 0, limits));
            let (shown, stale, drawn) = b.for_display(&current).unwrap();
            assert!(!stale);
            assert_eq!(drawn.contours, fresh.contours);
            assert!(Arc::ptr_eq(&shown, &b.get(&current).unwrap().0));
            assert!(!Arc::ptr_eq(&shown, &matching));
        });
    }

    /// A bitmap without an image, for want of memory for its inks, gives way to the saved preview when
    /// the file can't be read to draw the image. Without a preview it stays, up to date.
    #[test]
    fn an_unread_file_shows_its_preview_rather_than_a_bitmap_without_an_image() {
        let mut b = Bitmaps::default();
        let limits = (BUDGET, MAX_BYTES);
        let key = |step: f64| ("a".into(), step.to_bits(), (false, (true, false), true, false), 0, false);
        let lacking = Inputs { trim: Some(trim_key()), no_inks: true, ..Inputs::default() };
        assert!(b.insert(key(1.0), (Pixmap::new(10, 10), lacking), 1.0, 0, limits));
        let unread = Inputs { unread: true, ..Inputs::default() };
        assert!(b.insert(key(2.0), (Pixmap::new(20, 20), unread), 2.0, 0, limits));
        let (shown, stale, drawn) = b.for_display(&key(2.0)).unwrap();
        assert_eq!((shown.width(), stale, drawn.no_inks), (20, false, false), "the preview, not the other step's bitmap");
        assert!(b.for_display(&key(1.0)).unwrap().2.no_inks, "that one lacks an image");
        let stand_ins = vectorcraft_doc::placed_document::stand_ins_revision();
        let now = (crate::effects::plugin_revision(), vectorcraft_text::shared_layout_inputs(), trim_key(), stand_ins);
        assert!(b.keep_drawn(&key(1.0), now, true, None).is_none(), "the preview replaces it");
        assert!(!b.map[&key(1.0)].inputs.current(), "nothing changed yet");
        let kept = b.keep_drawn(&key(1.0), now, false, None).expect("there is nothing better to show");
        assert!(kept.current() && !b.for_display(&key(1.0)).unwrap().1, "it is not made again for nothing");
    }

    /// A bitmap drawn before the stroke trimming setting changed is out of date, even if the
    /// setting has since changed back. A bitmap scaled from the preview reads no such setting.
    #[test]
    fn a_bitmap_drawn_with_the_other_lobe_trimming_setting_is_out_of_date() {
        let now = trim_key();
        assert!(Inputs { trim: Some(now), ..Inputs::default() }.current());
        assert!(!Inputs { trim: Some(now.wrapping_sub(4)), ..Inputs::default() }.current());
        assert!(Inputs { trim: None, ..Inputs::default() }.current());
    }

    /// A bitmap drawn from the file whose fonts changed stays when the file cannot be read, and
    /// is not asked for again until the fonts change again. A preview used on purpose replaces it,
    /// and one drawn from the file replaces a bitmap scaled from the preview.
    #[test]
    fn an_unread_file_keeps_its_bitmap_but_a_preview_used_on_purpose_replaces_it() {
        let mut b = Bitmaps::default();
        let limits = (BUDGET, MAX_BYTES);
        let k: BitmapKey = ("a".into(), 1f64.to_bits(), (false, (true, false), true, false), 0, false);
        assert!(b.keep_drawn(&k, (7, 9, 3, 5), true, None).is_none(), "there is no bitmap to keep");
        let then = 8;
        let out_of_date = Inputs { fonts: Some(then), trim: Some(2), stand_ins: Some(4), ..Inputs::default() };
        assert!(b.insert(k.clone(), (Pixmap::new(10, 10), out_of_date), 1.0, 0, limits));
        let unread = Inputs { unread: true, ..Inputs::default() };
        let kept = b.keep_drawn(&k, (7, 9, 3, 5), true, None).expect("the bitmap drawn from the file stays");
        assert_eq!(kept.fonts, Some(9), "the font inputs read before the attempt are stored");
        assert_eq!(kept.trim, Some(3), "and the stroke trimming key");
        assert_eq!(kept.stand_ins, Some(5), "and the revision of the art that stands in");
        assert_eq!(kept.plugins, None);
        assert!(!kept.unread);
        let (pm, inputs) = b.get(&k).expect("kept");
        assert_eq!((pm.width(), pm.height()), (10, 10), "the bitmap drawn from the file stays");
        assert_eq!(inputs, kept, "the updated inputs are stored");
        assert_eq!(b.bytes, 400);
        b.map.clear();
        b.bytes = 0;
        assert!(b.insert(k.clone(), (Pixmap::new(4, 4), unread), 1.0, 0, limits));
        assert!(b.keep_drawn(&k, (7, 9, 4, 5), true, None).is_none(), "the bitmap itself is unread");
        assert!(b.insert(k.clone(), (Pixmap::new(10, 10), Inputs::default()), 1.0, 0, limits));
        assert_eq!(b.get(&k).map(|(pm, _)| pm.width()), Some(10), "drawn from the file in place of the preview");
        assert_eq!(b.bytes, 400);
        assert!(b.insert(k.clone(), (Pixmap::new(10, 10), out_of_date), 1.0, 0, limits));
        let preview = Inputs { unread: false, ..Inputs::default() };
        assert!(b.insert(k.clone(), (Pixmap::new(4, 4), preview), 1.0, 0, limits));
        let (pm, inputs) = b.get(&k).expect("kept");
        assert_eq!((pm.width(), inputs), (4, preview), "a preview used on purpose replaces the bitmap drawn from the file");
        assert_eq!(b.bytes, 64);
    }

    /// A placed document showing file `key`.
    fn placed_file(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/overprint.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        }
    }

    /// The read of `file` showing one square that overprints, held by nothing else.
    fn overprinting_read(key: &str, file: Document) -> Arc<ReadDocument> {
        use vectorcraft_color::{Color, Paint};
        let mut look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb8(0, 0, 255)), Paint::None, 0.0);
        look.fill_mut().expect("a fill").overprint = true;
        let square = Node::path(vectorcraft_doc::NodeId(1), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        read_of(key, file, square)
    }

    /// The read of `file` showing `art`, held by nothing else.
    fn read_of(key: &str, file: Document, art: Node) -> Arc<ReadDocument> {
        let placed = placed_file(key);
        let mut host = Document::new(100.0, 100.0);
        host.keep_placed_read(&placed, Arc::new(key.as_bytes().to_vec()), (file, art, Rect::new(0.0, 0.0, 40.0, 20.0)));
        let _reads = host.use_prepared_placed_reads();
        placed.art_read(Some(&host)).0.expect("the read kept by the host")
    }

    /// A file that holds more image bytes than the proofs kept between frames may.
    fn large_file() -> Document {
        let mut file = Document::new(40.0, 20.0);
        let bytes = Vec::with_capacity(crate::lru::PLACED_COMPOSITE_PROOF_BUDGET + 1);
        file.images.insert("photo".into(), ImageBlob::new("image/png", bytes));
        file
    }

    /// The proof of `read` that `renderer` draws in Overprint Preview.
    fn overprint_proof(renderer: &mut Renderer, read: &Arc<ReadDocument>) -> Arc<Document> {
        let opts = RenderOptions { overprint_preview: true, ..Default::default() };
        renderer.composite_placed_proof(read, false, &opts).expect("overprinting art is prepared")
    }

    /// How many proofs drawing `reads` in turn, three times in one frame, prepares.
    fn proofs_prepared(renderer: &mut Renderer, reads: &[Arc<ReadDocument>]) -> usize {
        // The proofs stay alive, so that each one prepared has an address of its own.
        let drawn: Vec<_> = (0..3).flat_map(|_| reads).map(|read| overprint_proof(renderer, read)).collect();
        drawn.iter().map(Arc::as_ptr).collect::<HashSet<_>>().len()
    }

    /// Files that alternate in a frame are each prepared once, whether their proofs are past the budget
    /// between frames or hold files placed in them. What the proofs keep is let go as the frame ends.
    #[test]
    fn alternating_files_reuse_their_overprint_proofs_in_a_frame() {
        let nesting_file = || {
            let mut file = Document::new(40.0, 20.0);
            let inner = (Document::new(40.0, 20.0), Node::group(vectorcraft_doc::NodeId(2), vec![]), Rect::new(0.0, 0.0, 40.0, 20.0));
            file.keep_placed_read(&placed_file("overprint-inner"), Arc::new(b"inner".to_vec()), inner);
            file
        };
        let cases: [(&str, &dyn Fn() -> Document); 2] = [("large files", &large_file), ("files with files placed in them", &nesting_file)];
        for (case, file) in cases {
            let reads = ["overprint-a", "overprint-b", "overprint-c"].map(|key| overprinting_read(key, file()));
            let mut renderer = Renderer::new();
            renderer.begin_frame();
            assert_eq!(proofs_prepared(&mut renderer, &reads), 3, "{case}: one for each file");
            assert_eq!(renderer.placed_composite_proof.len(), 0, "{case}: none is kept between frames");

            let kept = reads.each_ref().map(|read| Arc::downgrade(&overprint_proof(&mut renderer, read)));
            assert_eq!(kept.each_ref().map(Weak::strong_count), [1; 3], "{case}: kept in the frame");
            renderer.begin_frame();
            assert_eq!(kept.each_ref().map(Weak::strong_count), [0; 3], "{case}: let go for the next one");
        }
    }

    /// Past the budget of a frame, its earlier proofs stay and one more is kept at a time.
    #[test]
    fn overprint_proofs_past_the_budget_of_a_frame_are_prepared_again() {
        let [first, second, third] = ["overprint-first", "overprint-second", "overprint-third"].map(|key| overprinting_read(key, large_file()));
        let mut renderer = Renderer::new();
        renderer.begin_frame();
        let kept = overprint_proof(&mut renderer, &first);
        let budget = renderer.frame_placed_composite_proofs.bytes;
        assert!((1..crate::lru::FRAME_COMPOSITE_PROOF_BUDGET).contains(&budget), "the image of the file is not counted: {budget}");

        renderer.begin_frame();
        assert_eq!(renderer.frame_placed_composite_proofs.bytes, 0);
        renderer.frame_placed_composite_proofs.budget = budget + budget / 2;
        let again = overprint_proof(&mut renderer, &first);
        assert!(!Arc::ptr_eq(&kept, &again), "a frame does not take the proofs of the one before");
        let dropped = Arc::downgrade(&overprint_proof(&mut renderer, &second));
        assert_eq!(dropped.strong_count(), 1, "the last proof is kept past the budget");
        let last = overprint_proof(&mut renderer, &third);
        assert_eq!(dropped.strong_count(), 0, "until the next one past the budget");
        assert!(Arc::ptr_eq(&last, &overprint_proof(&mut renderer, &third)));
        assert!(Arc::ptr_eq(&again, &overprint_proof(&mut renderer, &first)));
        assert_eq!(renderer.frame_placed_composite_proofs.bytes, budget);

        drop(first);
        let second_proof = overprint_proof(&mut renderer, &second);
        assert!(Arc::ptr_eq(&last, &overprint_proof(&mut renderer, &third)));
        assert!(Arc::ptr_eq(&second_proof, &overprint_proof(&mut renderer, &second)), "the second proof uses the freed room");
        assert_eq!(renderer.frame_placed_composite_proofs.bytes, budget);
    }

    /// Past the number of proofs that a frame keeps, one more is kept at a time.
    #[test]
    fn overprint_proofs_past_the_most_of_a_frame_are_kept_one_at_a_time() {
        let file = large_file();
        let first = overprinting_read("overprint-first", file.clone());
        let second = overprinting_read("overprint-second", file);
        let mut renderer = Renderer::new();
        renderer.begin_frame();
        renderer.frame_placed_composite_proofs.most = 1;
        let kept = overprint_proof(&mut renderer, &first);
        let last = overprint_proof(&mut renderer, &second);

        let proofs = &renderer.frame_placed_composite_proofs;
        assert_eq!(proofs.kept.len(), 1);
        let last_doc = proofs.last.as_ref().and_then(|proof| proof.doc.as_ref()).expect("the overflow proof is kept in last");
        assert!(Arc::ptr_eq(&last, last_doc));
        assert!(Arc::ptr_eq(&kept, &overprint_proof(&mut renderer, &first)));
    }

    /// A cache miss releases the images held by a proof whose read is gone, even when the new proof
    /// fits in the cache between frames.
    #[test]
    fn an_overprint_proof_goes_with_its_read_on_a_cache_miss() {
        let gone = overprinting_read("overprint-gone", large_file());
        let next = overprinting_read("overprint-next", Document::new(40.0, 20.0));
        let mut renderer = Renderer::new();
        renderer.begin_frame();
        let photo = Arc::downgrade(&gone.doc.images["photo"].bytes);
        overprint_proof(&mut renderer, &gone);
        drop(gone);
        assert_eq!(photo.strong_count(), 1, "the proof keeps the image");
        overprint_proof(&mut renderer, &next);
        assert_eq!(photo.strong_count(), 0);
        assert_eq!(renderer.frame_placed_composite_proofs.bytes, 0);
        assert_eq!(renderer.placed_composite_proof.len(), 1, "the other proof is kept between frames");
    }

    /// The proof of a read that only its drawing still holds goes as the drawing ends.
    #[test]
    fn an_overprint_proof_goes_as_the_last_drawing_of_its_read_ends() {
        let read = overprinting_read("overprint-evicted", large_file());
        let mut renderer = Renderer::new();
        renderer.begin_frame();
        let proof = Arc::downgrade(&overprint_proof(&mut renderer, &read));
        let elsewhere = read.clone();
        renderer.frame_placed_composite_proofs.drawn(&read);
        assert_eq!(proof.strong_count(), 1, "the read is held elsewhere");
        drop(elsewhere);
        renderer.frame_placed_composite_proofs.drawn(&read);
        assert_eq!(proof.strong_count(), 0);
        assert_eq!(renderer.frame_placed_composite_proofs.bytes, 0);
    }

    /// A font that is added later can draw a white letter of a brush as a color glyph. A white stroke of a placed file then
    /// overprints by that mark, so the proof kept from an earlier frame is prepared again.
    #[test]
    fn an_added_font_prepares_the_overprint_proof_of_a_brushed_file_again() {
        use craft_geom::Point;
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::text::{CharStyle, TextObject};
        use vectorcraft_doc::{Appearance, NodeId};
        use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_PPEM, colour_bitmap_font_as, solid_png};

        let _adding = crate::tests_fontchange::adding_fonts();
        let family = "Placed Brush Overprint Font Change";
        let white = Paint::solid(Color::gray(0.0));
        let style = CharStyle { font_family: family.into(), fill: white.clone(), ..Default::default() };
        let letter = TextObject::point(Point::ZERO, &COLOUR_CHAR.to_string(), style);
        let art = Node::new(NodeId(1), NodeKind::Text(Box::new(letter)));
        let mut file = Document::new(40.0, 20.0);
        let kind = BrushKind::Scatter(Scatter { art, ..Default::default() });
        vectorcraft_brush::store(&mut file, &[Brush { name: "Letter".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, white, 1.0);
        let stroke = look.stroke_mut().expect("a stroke");
        (stroke.brush, stroke.overprint) = (Some("Letter".into()), true);
        let line = Node::path(NodeId(2), craft_geom::shapes::line(Point::new(0.0, 10.0), Point::new(40.0, 10.0)), look);
        let read = read_of("overprint-letter", file, line);

        let opts = RenderOptions { overprint_preview: true, ..Default::default() };
        let mut renderer = Renderer::new();
        let mut darkens = || {
            renderer.begin_frame();
            let proof = renderer.composite_placed_proof(&read, true, &opts);
            proof.is_some_and(|proof| proof.layers[0].appearance.stroke().is_some_and(|stroke| stroke.darkened))
        };
        assert!(!darkens(), "the white letter knocks out with the stroke");
        let png = solid_png(COLOUR_PPEM.into(), [0, 255, 255, 255]);
        assert!(vectorcraft_text::FontDb::global().add_font(colour_bitmap_font_as(family, true, &png).unwrap()) > 0);
        assert!(darkens(), "the color glyph overprints");
    }

    /// A file drawn in the art of an opacity mask is not prepared, but reading it can let earlier reads go.
    #[test]
    fn drawing_a_placed_file_in_an_opacity_mask_drops_a_proof_without_its_read() {
        use vectorcraft_color::{Color, Paint};

        let mut doc = Document::new(40.0, 20.0);
        let visible = Rect::new(0.0, 0.0, 40.0, 20.0);
        let placed = placed_file("overprint-mask");
        let blob = ImageBlob::new("application/json", b"mask file".to_vec());
        let white = vectorcraft_doc::Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let art = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(visible), white);
        doc.keep_placed_read(&placed, blob.bytes.clone(), (Document::new(40.0, 20.0), art, visible));
        doc.images.insert(placed.key.clone(), blob);
        let shown = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(placed.clone())));

        let opts = RenderOptions { overprint_preview: true, ..Default::default() };
        let symbols = doc.symbol_boxes().quick();
        let frame = Frame {
            mt: false,
            exact_pans: true,
            patch: None,
            doc: &doc,
            brush_plate: None,
            unseparated: None,
            bitmap_source: None,
            mask_source: None,
            symbols: &symbols,
            view: Affine::IDENTITY,
            visible,
            px: 1.0,
            coarser: 1.0,
            opts: &opts,
            hidden_inputs: Frame::hidden_inputs(&opts),
            ink: Ink::Display,
            output: Affine::IDENTITY,
            plates: None,
            neutral_editor_marks: false,
            editor_reference: 255,
            unseparated_art: None,
            editor_marks: None,
            blended_editor_marks: None,
            blending_editor_marks: false,
            editor_probe: None,
        };
        let mut renderer = Renderer::new();
        renderer.begin_frame();
        let read = overprinting_read("overprint-before-mask", large_file());
        let proof = Arc::downgrade(&overprint_proof(&mut renderer, &read));
        drop(read);
        assert_eq!(proof.strong_count(), 1);

        let _reads = doc.use_prepared_placed_reads();
        let mut ctx = frame.offscreen_context(40, 20);
        renderer.mask_art_depth = 1;
        renderer.draw_placed(&mut ctx, &frame, &shown, &placed);
        assert_eq!(proof.strong_count(), 0);
    }
}
