//! How much of a drawing is read: the import limits hold for each 64 MB of its file, as far as the free
//! memory goes.

use std::cell::Cell;

use craft_cdr::Limits;
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, free_memory, need_memory};

/// The bytes of a drawing that make one chunk, for which the import limits hold.
pub(super) const CHUNK_BYTES: u64 = 64 << 20;
/// The memory for one chunk: about the most that its decompressed data and its bitmaps take. A drawing
/// gets the limits of no more chunks than the free memory has room for, so that what the reader makes
/// between two checks of the free memory fits.
const CHUNK_MEMORY: u64 = 2 << 30;
/// The bytes read, or made of bitmaps, between two checks of the free memory. On macOS a check starts a
/// process.
pub(super) const CHECK_BYTES: u64 = 16 << 20;

/// The chunks that a drawing gets the import limits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Portion {
    /// The chunks the drawing gets limits for, which can be fewer than the file has.
    pub(super) chunks: Chunks,
    /// The free memory has room for fewer chunks than the file has.
    pub(super) short: bool,
    /// The most bytes the file may have, when that is more than one read takes ([`Limits::input`]).
    input: Option<u64>,
}

impl Portion {
    /// The chunks of `chunk_bytes` that a file of `len` bytes gets. In the web app, and where the free
    /// memory isn't known, that is one. An error when a file longer than one read takes has no room in
    /// the free memory.
    pub(super) fn of(len: u64, chunk_bytes: u64) -> Result<Self, SourceError> {
        let chunks = Chunks::of(len, chunk_bytes).most(1);
        if chunks == 1 {
            return Ok(Self::default());
        }
        let Some(free) = free_memory() else { return Ok(Self::default()) };
        let input = (len > Limits::default().input as u64).then_some(len);
        if input.is_some() {
            need_memory(len)?;
        }
        let fit = (free.saturating_sub(SPARE_MEMORY) / CHUNK_MEMORY).clamp(1, chunks);
        Ok(Self { chunks: Chunks::of(fit, 1), short: fit < chunks, input })
    }

    /// Whether the drawing may take more than one chunk does, so that its reads check the free memory.
    pub(super) fn is_checked(self) -> bool {
        self.chunks != Chunks::default() || self.input.is_some()
    }

    /// The reader's limits for a file of `len` bytes. Those of one image, one record, the nesting depth and
    /// the members of a package don't grow with the chunks; an image gets the raster allowance of a file of
    /// that length. The input limit also holds for the drawing inside a package.
    pub(super) fn limits(self, len: usize) -> Limits {
        let one = Limits::default();
        let all = |limit| self.chunks.count(limit);
        let mut limits = Limits {
            input: all(one.input).max(self.input.map_or(0, |len| usize::try_from(len).unwrap_or(usize::MAX))),
            inflated: all(one.inflated),
            member: all(one.member),
            blend_bytes: all(one.blend_bytes),
            shared_bytes: all(one.shared_bytes),
            members: one.members,
            depth: one.depth,
            chunks: all(one.chunks),
            objects: all(one.objects),
            coordinates: all(one.coordinates),
            arguments: one.arguments,
            dashes: all(one.dashes),
            clipped_chunks: all(one.clipped_chunks),
            image_bytes: one.image_bytes,
            bitmap_bytes: all(one.bitmap_bytes),
            tile_bytes: all(one.tile_bytes),
            fountain_stops: all(one.fountain_stops),
            text: all(one.text),
        };
        let allowance = vectorcraft_doc::allowance_for_len(len);
        if allowance > vectorcraft_doc::MAX_RASTER_ALLOC
            && let Ok(allowance) = usize::try_from(allowance)
        {
            limits.image_bytes = limits.image_bytes.max(allowance);
            limits.bitmap_bytes = limits.bitmap_bytes.max(allowance);
            limits.tile_bytes = limits.tile_bytes.max(allowance);
        }
        limits
    }
}

/// Checks the free memory as a drawing of more than one chunk is read and mapped.
#[derive(Default)]
pub(super) struct MemoryCheck {
    /// The bytes taken since the last check.
    taken: Cell<u64>,
}

impl MemoryCheck {
    /// Counts `bytes` that are taken next, and fails when a check is due and the free memory has no room
    /// for `need` more bytes.
    pub(super) fn take(&self, bytes: u64, need: u64) -> Result<(), SourceError> {
        let taken = self.taken.get().saturating_add(bytes);
        if taken < CHECK_BYTES {
            self.taken.set(taken);
            return Ok(());
        }
        self.taken.set(0);
        need_memory(need)
    }
}

#[cfg(test)]
#[cfg(not(target_family = "wasm"))]
mod tests {
    use vectorcraft_doc::source::with_free;

    use super::*;

    const MIB: u64 = 1 << 20;

    fn portion(len: u64, free: Option<u64>) -> Portion {
        with_free(free, None, || Portion::of(len, CHUNK_BYTES)).unwrap()
    }

    #[test]
    fn a_drawing_gets_the_limits_of_each_chunk_that_the_free_memory_has_room_for() {
        let room = |chunks| Some(SPARE_MEMORY + chunks * CHUNK_MEMORY);
        assert_eq!(portion(64 * MIB, room(9)), Portion::default(), "one chunk");
        assert_eq!(portion(200 * MIB, None), Portion::default(), "the free memory isn't known");
        for (free, chunks, short) in [(room(9), 4, false), (room(4), 4, false), (room(3), 3, true), (Some(0), 1, true)] {
            let got = portion(200 * MIB, free);
            assert_eq!((got.chunks.most(1), got.short), (chunks, short), "{free:?}");
            assert_eq!(got.is_checked(), chunks > 1, "{free:?}");
        }
    }

    #[test]
    fn a_drawing_longer_than_one_read_takes_needs_free_memory_for_its_bytes() {
        let len = Limits::default().input as u64 + 1;
        let fits = portion(len, Some(len + SPARE_MEMORY));
        assert!(fits.is_checked());
        assert_eq!((fits.chunks, fits.short), (Chunks::default(), true));
        assert_eq!(fits.limits(100).input as u64, len);
        let refused = with_free(Some(len + SPARE_MEMORY - 1), None, || Portion::of(len, CHUNK_BYTES));
        assert!(matches!(refused, Err(SourceError::Memory)), "{refused:?}");
        assert_eq!(portion(len, None).limits(100), Limits::default(), "the reader refuses it");
    }

    #[test]
    fn totals_grow_with_the_chunks_and_the_limits_of_one_part_do_not() {
        let one = Limits::default();
        assert_eq!(Portion::default().limits(100), one);
        let three = Portion { chunks: Chunks::of(3, 1), ..Portion::default() }.limits(100);
        let expected = Limits {
            input: 3 * one.input,
            inflated: 3 * one.inflated,
            member: 3 * one.member,
            blend_bytes: 3 * one.blend_bytes,
            shared_bytes: 3 * one.shared_bytes,
            chunks: 3 * one.chunks,
            objects: 3 * one.objects,
            coordinates: 3 * one.coordinates,
            dashes: 3 * one.dashes,
            clipped_chunks: 3 * one.clipped_chunks,
            bitmap_bytes: 3 * one.bitmap_bytes,
            tile_bytes: 3 * one.tile_bytes,
            fountain_stops: 3 * one.fountain_stops,
            text: 3 * one.text,
            ..one
        };
        assert_eq!(three, expected);
    }

    /// An image gets the raster allowance of a long file, and all images together at least as much.
    #[test]
    fn bitmap_limits_follow_the_larger_raster_allowance_for_long_files() {
        use vectorcraft_doc::{MAX_RASTER_ALLOC, with_max_raster_alloc};
        let one = Limits::default();
        let limits = |len| Portion::default().limits(len);
        let long = 2 << 20;
        let large = 4u64 << 30;
        assert_eq!(with_max_raster_alloc(MAX_RASTER_ALLOC, || limits(long)), one);
        with_max_raster_alloc(large, || {
            let raised = |bytes| Limits { image_bytes: bytes, bitmap_bytes: bytes, tile_bytes: bytes, ..one };
            assert_eq!(limits(long), usize::try_from(large).map_or(one, raised));
            assert_eq!(limits(100), one);
        });
    }

    #[test]
    fn a_read_ends_when_the_memory_runs_out() {
        let check = MemoryCheck::default();
        with_free(Some(SPARE_MEMORY - 1), None, || {
            assert!(check.take(CHECK_BYTES - 1, 0).is_ok(), "no check is due");
            assert!(matches!(check.take(1, 0), Err(SourceError::Memory)));
        });
        with_free(Some(SPARE_MEMORY), None, || {
            assert!(check.take(CHECK_BYTES, 0).is_ok());
            assert!(matches!(check.take(CHECK_BYTES, 1), Err(SourceError::Memory)));
        });
    }
}
