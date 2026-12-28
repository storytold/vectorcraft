//! How much of an Affinity file is read: the import limits hold for each 64 MB of it, as far as the free
//! memory goes.

use std::sync::atomic::{AtomicU64, Ordering};

use vectorcraft_affinity::Limits;
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, free_memory, need_memory};

use super::master_copies::{copy_cost, own_cost};
use super::{Builder, Kind, af};

/// The bytes of a file that make one chunk, for which the import limits hold.
pub(super) const CHUNK_BYTES: u64 = 64 << 20;
/// The memory for one chunk: about the most that its unpacked entries and the pixels of its layers take. A
/// file gets the limits of no more chunks than the free memory has room for.
const CHUNK_MEMORY: u64 = 3 << 30;
/// The bytes taken between two checks of the free memory. On macOS a check starts a process.
const CHECK_BYTES: u64 = 16 << 20;
/// About the bytes that one object of the document takes.
const OBJECT_MEMORY: u64 = 1 << 10;
/// About the bytes that one segment or character takes.
const WORK_MEMORY: u64 = 64;
/// About the bytes that storing one pixel takes: its value and the encoded copy.
const PIXEL_MEMORY: u64 = 8;

/// What the reader calls the limits that grow with the chunks and that it refuses a document for.
const REFUSED_FOR: [&str; 3] = ["archive entry too large", "document too large", "embedded image pixels"];
/// Said of a document that is refused with fewer chunks' limits than its file has chunks. A single embedded
/// image that is too large is refused with any amount of memory, and the reader gives the same error for it.
pub(super) const LOWERED: &str = "the limits would be higher with more free memory";
/// What the reader and the import say of parts that were left out for a limit that grows with the chunks.
const LEFT_OUT: [&str; 6] = [
    "pixel layers beyond the pixels one document may hold",
    "pixel layers too large to read (left out)",
    "embedded documents beyond the size limit (left out)",
    "embedded documents that could not be read (Affinity file exceeds a safety limit",
    "overlay effects beyond the work one import may take (left out)",
    super::document::MASTERS_CUT,
];

/// The chunks that a file gets the import limits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Portion {
    pub(super) chunks: Chunks,
    /// The free memory has room for fewer chunks than the file has.
    short: bool,
}

impl Portion {
    /// The chunks of `chunk_bytes` that a file of `len` bytes gets. In the web app, and where the free
    /// memory isn't known, that is one.
    pub(super) fn of(len: u64, chunk_bytes: u64) -> Self {
        let chunks = Chunks::of(len, chunk_bytes).most(1);
        if chunks == 1 {
            return Self::default();
        }
        let Some(free) = free_memory() else { return Self::default() };
        let fit = (free.saturating_sub(SPARE_MEMORY) / CHUNK_MEMORY).clamp(1, chunks);
        Self { chunks: Chunks::of(fit, 1), short: fit < chunks }
    }

    /// The reader's limits, of which one chunk gets `one`.
    pub(super) fn limits(self, one: Limits) -> Limits {
        Limits {
            max_entry: self.chunks.count(one.max_entry),
            max_total: self.chunks.count(one.max_total),
            max_pixel_bytes: self.chunks.count(one.max_pixel_bytes),
        }
    }

    /// The check of the free memory for a file that gets the limits of more than one chunk.
    pub(super) fn memory_check(self) -> Option<MemoryCheck> {
        (self.chunks != Chunks::default()).then(MemoryCheck::default)
    }

    /// Why the document was refused with `native`, with the free memory where it lowered the limit.
    pub(super) fn reason(self, native: &vectorcraft_affinity::Error) -> String {
        match native {
            vectorcraft_affinity::Error::Limit(what) if self.short && REFUSED_FOR.contains(what) => format!("{native}; {LOWERED}"),
            _ => native.to_string(),
        }
    }

    /// Whether the parts that `warning` names might have been read with more free memory.
    pub(super) fn may_have_left_out(self, warning: &str) -> bool {
        self.short && LEFT_OUT.iter().any(|w| warning.contains(w))
    }
}

/// Checks the free memory as a file of more than one chunk is read and mapped.
#[derive(Debug, Default)]
pub(crate) struct MemoryCheck {
    /// The bytes taken since the last check.
    taken: AtomicU64,
}

impl MemoryCheck {
    /// Counts `bytes` that are taken next, and fails when a check is due and the free memory has no room
    /// for `need` more bytes.
    pub(crate) fn take(&self, bytes: u64, need: u64) -> Result<(), SourceError> {
        let before = self.taken.fetch_add(bytes, Ordering::Relaxed);
        if before.saturating_add(bytes) < CHECK_BYTES {
            return Ok(());
        }
        self.taken.store(0, Ordering::Relaxed);
        need_memory(need)
    }
}

impl Builder {
    /// Whether mapping goes on to node `n`: not once the memory ran out or the import was canceled.
    pub(super) fn goes_on_to(&mut self, n: &af::Node) -> bool {
        if self.memory.is_some() {
            let cells = if let Kind::Table(t) = &n.kind { t.cells.len() as u64 } else { 0 };
            let objects = OBJECT_MEMORY.saturating_mul(1 + cells);
            self.take_memory(objects.saturating_add(own_cost(n).work.saturating_mul(WORK_MEMORY)), 0);
        }
        !self.no_memory && !vectorcraft_doc::cancel::is_cancelled()
    }

    /// Whether there is memory for the copy of `n` and its children that its overlays are baked into. It is
    /// not asked for when `n` has none.
    pub(super) fn has_memory_for_overlays(&mut self, n: &af::Node) -> bool {
        let overlaid = n.effects.iter().any(|e| matches!(e, af::Effect::ColorOverlay { .. } | af::Effect::GradientOverlay { .. }));
        if overlaid && self.memory.is_some() {
            let cost = copy_cost(n, 0);
            let bytes = cost.pixels.saturating_mul(PIXEL_MEMORY).saturating_add(cost.work.saturating_mul(WORK_MEMORY));
            self.take_memory(bytes, bytes);
        }
        !self.no_memory
    }

    /// Whether there is memory to store `img`.
    pub(super) fn has_memory_for(&mut self, img: &af::Image) -> bool {
        let bytes = match &img.pixels {
            // Kept as it is embedded, with one more copy while it is stored.
            af::Pixels::Encoded(file) => (file.len() as u64).saturating_mul(2),
            _ => u64::from(img.width).saturating_mul(u64::from(img.height)).saturating_mul(PIXEL_MEMORY),
        };
        self.take_memory(bytes, bytes);
        !self.no_memory
    }

    fn take_memory(&mut self, bytes: u64, need: u64) {
        self.no_memory = self.no_memory || self.memory.as_ref().is_some_and(|memory| memory.take(bytes, need).is_err());
    }

    /// Fails when the mapping stopped before its end.
    pub(super) fn finish(&self) -> crate::Result<()> {
        vectorcraft_doc::cancel::check()?;
        if self.no_memory { Err(SourceError::Memory.into()) } else { Ok(()) }
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use vectorcraft_doc::source::with_free;

    use super::*;

    const MIB: u64 = 1 << 20;

    #[test]
    fn a_file_gets_the_limits_of_each_chunk_that_the_free_memory_has_room_for() {
        let portion = |len, free| with_free(free, None, || Portion::of(len, CHUNK_BYTES));
        let room = |chunks| Some(SPARE_MEMORY + chunks * CHUNK_MEMORY);
        assert_eq!(portion(64 * MIB, room(9)), Portion::default(), "one chunk");
        for (free, chunks, short) in [(room(9), 4, false), (room(4), 4, false), (room(3), 3, true), (Some(0), 1, true)] {
            let got = portion(200 * MIB, free);
            assert_eq!((got.chunks.most(1), got.short), (chunks, short), "{free:?}");
            assert_eq!(got.memory_check().is_some(), chunks > 1, "{free:?}");
        }
        let one = Limits::default();
        let three = Limits { max_entry: 3 * one.max_entry, max_total: 3 * one.max_total, max_pixel_bytes: 3 * one.max_pixel_bytes };
        assert_eq!(portion(200 * MIB, room(3)).limits(one), three);
        assert_eq!(Portion::default().limits(one), one);
    }

    #[test]
    fn a_check_is_due_after_as_many_bytes() {
        let check = MemoryCheck::default();
        with_free(Some(SPARE_MEMORY), None, || {
            assert!(check.take(CHECK_BYTES - 1, 1).is_ok(), "no check is due");
            assert!(matches!(check.take(1, 1), Err(SourceError::Memory)));
            assert!(check.take(CHECK_BYTES - 1, 1).is_ok(), "the count starts again");
            assert!(check.take(1, 0).is_ok());
        });
    }

    /// The copy that overlays are baked into takes the pixels of all that is under them.
    #[test]
    fn overlays_need_memory_for_the_pixels_under_them() {
        let node = |kind, effects, children| af::Node {
            class: vectorcraft_affinity::stream::Tag::of(b"GrpN"),
            name: String::new(),
            visible: true,
            locked: false,
            opacity: 1.0,
            blend: af::Blend::Normal,
            kind,
            mask: None,
            pixel_mask: None,
            effects,
            children,
        };
        let pixels = af::Image { width: 4096, height: 4096, pixels: af::Pixels::Rgba8(Vec::new()), transform: af::Affine::IDENTITY };
        let group = |effects| node(Kind::Group, effects, vec![node(Kind::Image(pixels.clone()), vec![], vec![])]);
        let overlay = af::Effect::ColorOverlay {
            color: vectorcraft_affinity::paint::Color::Rgb { r: 1.0, g: 0.0, b: 0.0, a: 1.0 },
            opacity: 1.0,
            blend: af::Blend::Normal,
        };
        let mut b = Builder::in_portion(1.0, Portion { chunks: Chunks::of(2, 1), short: false });
        with_free(Some(SPARE_MEMORY), None, || {
            assert!(b.has_memory_for_overlays(&group(vec![])), "nothing is copied");
            assert!(!b.has_memory_for_overlays(&group(vec![overlay])));
        });
    }

    #[test]
    fn mapping_stops_when_the_memory_runs_out() {
        let mut b = Builder::in_portion(1.0, Portion { chunks: Chunks::of(2, 1), short: false });
        let img = |side| af::Image { width: side, height: side, pixels: af::Pixels::Rgba8(Vec::new()), transform: af::Affine::IDENTITY };
        with_free(Some(SPARE_MEMORY), None, || {
            assert!(b.has_memory_for(&img(16)));
            let embedded = af::Image { pixels: af::Pixels::Encoded(vec![0; 100]), ..img(4096) };
            assert!(b.has_memory_for(&embedded), "it is stored without its pixels");
            assert!(b.finish().is_ok());
            assert!(!b.has_memory_for(&img(4096)));
            assert!(!b.has_memory_for(&img(16)), "it stays stopped");
        });
        let error = b.finish().unwrap_err().to_string();
        assert_eq!(error, SourceError::Memory.to_string());
    }
}
