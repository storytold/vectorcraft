//! The limits of the reader on a whole document hold for each 64 MB of its file, as far as the free memory
//! goes. The limit on the nodes of one curve or outline is the same for a file of any size.

use std::sync::atomic::{AtomicU64, Ordering};

use vectorcraft_affinity::Limits;
use vectorcraft_doc::raster_allowance;
use vectorcraft_doc::source::{Chunks, SPARE_MEMORY, SourceError, free_memory, need_memory};

use super::master_copies::{copy_cost, own_cost};
use super::{Builder, Kind, af};

/// The bytes of a file that make one chunk, for which the import limits hold.
pub(super) const CHUNK_BYTES: u64 = 64 << 20;
/// The memory for one chunk: about the most that its largest unpacked entry, the pixels of its layers, and the
/// objects and values of its document stream take. A file gets the limits of no more chunks than the free
/// memory has room for.
const CHUNK_MEMORY: u64 = 4 << 30;
/// The bytes taken between two checks of the free memory.
const CHECK_BYTES: u64 = 16 << 20;
/// About the bytes that one object of the document takes.
const OBJECT_MEMORY: u64 = 1 << 10;
/// About the bytes that one segment or character takes.
const WORK_MEMORY: u64 = 64;
/// About the bytes that storing one pixel takes: its value and the encoded copy.
const PIXEL_MEMORY: u64 = 8;

/// What the reader calls the limits that grow with the chunks and that it refuses a document for.
const REFUSED_FOR: [&str; 9] = [
    "archive entry too large",
    "document too large",
    "too many archive entries",
    "archive entry names too long",
    "too many objects",
    "too many values in the document stream",
    "too many layers",
    "too much shared geometry or page data",
    "embedded images beyond the pixels one document may hold",
];
/// What the reader says of an embedded document it refused for one of the limits in [`REFUSED_FOR`], up to the
/// name of the limit.
const EMBEDDED_REFUSED: &str = "embedded documents that could not be read (Affinity file exceeds a safety limit: ";
/// Said when free memory lowered the limit that refused the document.
pub(super) const LOWERED: &str = "the limits would be higher with more free memory";
/// What the reader and the import say of parts that were left out for a limit that grows with the chunks.
/// The reader says the one about compound outlines for the limit on one outline too, which does not grow.
const LEFT_OUT: [&str; 12] = [
    "compound outlines exceeding the geometry work limit",
    "pixel layers beyond the pixels one document may hold",
    "pixel layers too large to read (left out)",
    "embedded documents beyond the size limit (left out)",
    "tables beyond the cells one document may hold (left out)",
    "text beyond the work one document may hold (truncated)",
    "text beyond the characters one document may hold (truncated)",
    "lists beyond the work one document may take (left out)",
    "layer names beyond the characters one document may hold (cut)",
    "pressure strokes beyond the pressure points one document may hold (imported as plain strokes)",
    "overlay effects beyond the work one import may take (left out)",
    super::document::MASTERS_CUT,
];

/// The chunks that a file gets the import limits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Portion {
    /// The chunks whose limits the file gets after the free memory lowered them.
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

    /// The reader limits for the file: those in `one` for each of its chunks, except the one on the nodes of a
    /// curve or outline (`max_outline_nodes`).
    pub(super) fn limits(self, one: Limits) -> Limits {
        let all = |limit| self.chunks.count(limit);
        Limits {
            max_entry: all(one.max_entry),
            max_total: all(one.max_total),
            max_pixel_bytes: all(one.max_pixel_bytes),
            max_records: all(one.max_records),
            max_record_name_bytes: all(one.max_record_name_bytes),
            max_objects: all(one.max_objects),
            max_values: all(one.max_values),
            max_layers: all(one.max_layers),
            max_outline_nodes: one.max_outline_nodes,
            max_chars: all(one.max_chars),
            max_cells: all(one.max_cells),
            max_pressure_points: all(one.max_pressure_points),
            max_work: all(one.max_work),
            max_layer_name_chars: all(one.max_layer_name_chars),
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
        let embedded = |warning: &str| {
            let why = warning.split_once(EMBEDDED_REFUSED).map(|(_, why)| why);
            why.is_some_and(|why| REFUSED_FOR.iter().any(|limit| why.starts_with(limit)))
        };
        self.short && (LEFT_OUT.iter().any(|w| warning.contains(w)) || embedded(warning))
    }
}

/// Checks the free memory as a file of more than one chunk is read and mapped.
#[derive(Debug, Default)]
pub(crate) struct MemoryCheck {
    /// The bytes taken since the last check.
    taken: AtomicU64,
}

impl MemoryCheck {
    /// A check that is due with the next byte.
    #[cfg(test)]
    pub(crate) fn due() -> Self {
        Self::due_in(1)
    }

    /// A check that is due when `bytes` more are taken.
    #[cfg(test)]
    pub(crate) fn due_in(bytes: u64) -> Self {
        Self { taken: AtomicU64::new(CHECK_BYTES.saturating_sub(bytes)) }
    }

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
    /// Whether the memory ran out or the import was canceled.
    pub(super) fn stopped(&self) -> bool {
        self.no_memory || vectorcraft_doc::cancel::is_cancelled()
    }

    /// Whether mapping goes on to node `n` after checking the memory it takes.
    pub(super) fn goes_on_to(&mut self, n: &af::Node) -> bool {
        if self.stopped() {
            return false;
        }
        if self.memory.is_some() {
            let cells = if let Kind::Table(t) = &n.kind { t.cells.len() as u64 } else { 0 };
            let objects = OBJECT_MEMORY.saturating_mul(1 + cells);
            let bytes = objects.saturating_add(own_cost(n).work.saturating_mul(WORK_MEMORY));
            self.take_memory(bytes, bytes);
        }
        !self.stopped()
    }

    /// Whether there is memory for the subtree copy that the overlays are baked into.
    pub(super) fn has_memory_for_overlays(&mut self, n: &af::Node) -> bool {
        if self.memory.is_some()
            && n.effects
                .iter()
                .any(|e| matches!(e, af::Effect::ColorOverlay { opacity, .. } | af::Effect::GradientOverlay { opacity, .. } if *opacity > 0.0))
            && overlay_copy_work(n, self.overlay_work, 0) <= self.overlay_work
        {
            let cost = copy_cost(n, 0);
            let bytes =
                cost.pixels.saturating_mul(PIXEL_MEMORY).saturating_add(cost.work.saturating_mul(WORK_MEMORY)).saturating_add(encoded_copy_bytes(n));
            self.take_memory(bytes, bytes);
        }
        !self.no_memory
    }

    /// Whether there is memory to store `img`.
    pub(super) fn has_memory_for(&mut self, img: &af::Image) -> bool {
        if self.stopped() {
            return false;
        }
        if self.memory.is_none() {
            return true;
        }
        let pixels = |w, h| (u64::from(w) * u64::from(h)).saturating_mul(PIXEL_MEMORY);
        let bytes = match &img.pixels {
            af::Pixels::Encoded(file) if crate::load::keeps_without_pixels(file) => (file.len() as u64).saturating_mul(2),
            af::Pixels::Encoded(file) => {
                let decoded = if let Some((_, w, h, per_pixel)) = crate::load::header_layout(file) {
                    let needed = (u64::from(w) * u64::from(h)).saturating_mul(per_pixel.max(4));
                    // The raster reader refuses an image past its allowance before decoding.
                    if needed > raster_allowance(file) { 0 } else { pixels(w, h) }
                } else {
                    let (w, h) = vectorcraft_doc::header_size(file).unwrap_or((img.width, img.height));
                    pixels(w, h)
                };
                decoded.saturating_add(file.len() as u64)
            }
            _ => pixels(img.width, img.height),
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

/// The encoded image and pixel mask bytes copied with the subtree.
fn encoded_copy_bytes(n: &af::Node) -> u64 {
    let len = |img: &af::Image| match &img.pixels {
        af::Pixels::Encoded(file) => file.len() as u64,
        _ => 0,
    };
    let image = if let Kind::Image(img) = &n.kind { len(img) } else { 0 };
    let own = image.saturating_add(n.pixel_mask.as_ref().map_or(0, len));
    n.children.iter().fold(own, |bytes, child| bytes.saturating_add(encoded_copy_bytes(child)))
}

/// The work that `overlay::apply` charges for copying the subtree, counted up to the first excess.
fn overlay_copy_work(n: &af::Node, limit: u64, depth: usize) -> u64 {
    if depth > 256 {
        return 0;
    }
    let mut cost: u64 = match &n.kind {
        Kind::Image(img) => (u64::from(img.width) * u64::from(img.height)).saturating_add(1),
        Kind::Text(t) => (t.runs.len() as u64).saturating_add(1),
        Kind::Table(t) => (t.cells.len() as u64).saturating_add(1),
        _ => 1,
    };
    for child in &n.children {
        if cost > limit {
            break;
        }
        cost = cost.saturating_add(overlay_copy_work(child, limit - cost, depth + 1));
    }
    cost
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use vectorcraft_doc::source::with_free;

    use super::*;

    const MIB: u64 = 1 << 20;

    fn node(kind: Kind, effects: Vec<af::Effect>, children: Vec<af::Node>) -> af::Node {
        af::Node {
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
        }
    }

    fn raw_image(side: u32) -> af::Image {
        af::Image { width: side, height: side, pixels: af::Pixels::Rgba8(Vec::new()), transform: af::Affine::IDENTITY }
    }

    fn two_chunks() -> Portion {
        Portion { chunks: Chunks::of(2, 1), short: false }
    }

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
        let three = Limits {
            max_entry: 3 * one.max_entry,
            max_total: 3 * one.max_total,
            max_pixel_bytes: 3 * one.max_pixel_bytes,
            max_records: 3 * one.max_records,
            max_record_name_bytes: 3 * one.max_record_name_bytes,
            max_objects: 3 * one.max_objects,
            max_values: 3 * one.max_values,
            max_layers: 3 * one.max_layers,
            max_outline_nodes: one.max_outline_nodes,
            max_chars: 3 * one.max_chars,
            max_cells: 3 * one.max_cells,
            max_pressure_points: 3 * one.max_pressure_points,
            max_work: 3 * one.max_work,
            max_layer_name_chars: 3 * one.max_layer_name_chars,
        };
        assert_eq!(portion(200 * MIB, room(3)).limits(one), three);
        assert_eq!(Portion::default().limits(one), one);
    }

    #[test]
    fn an_embedded_document_refused_for_a_limit_names_the_free_memory() {
        let short = Portion { chunks: Chunks::default(), short: true };
        let refused = |e: vectorcraft_affinity::Error| format!("embedded documents that could not be read ({e})");
        for limit in ["too many layers", "embedded images beyond the pixels one document may hold"] {
            let limited = refused(vectorcraft_affinity::Error::Limit(limit));
            assert!(short.may_have_left_out(&limited), "{limit}");
            assert!(!two_chunks().may_have_left_out(&limited), "the file got all its limits: {limit}");
        }
        assert!(!short.may_have_left_out(&refused(vectorcraft_affinity::Error::Limit("objects nested too deeply"))));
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
        let group = |effects| node(Kind::Group, effects, vec![node(Kind::Image(raw_image(4096)), vec![], vec![])]);
        let overlay = |opacity| af::Effect::ColorOverlay {
            color: vectorcraft_affinity::paint::Color::Rgb { r: 1.0, g: 0.0, b: 0.0, a: 1.0 },
            opacity,
            blend: af::Blend::Normal,
        };
        let mut b = Builder::in_portion(1.0, two_chunks());
        with_free(Some(SPARE_MEMORY), None, || {
            assert!(b.has_memory_for_overlays(&group(vec![])), "nothing is copied");
            assert!(b.has_memory_for_overlays(&group(vec![overlay(0.0)])), "a transparent overlay copies nothing");
            let work = b.overlay_work;
            b.overlay_work = 4096 * 4096 + 1;
            assert!(b.has_memory_for_overlays(&group(vec![overlay(1.0)])), "the subtree costs more work than is left");
            b.overlay_work = work;
            assert!(!b.has_memory_for_overlays(&group(vec![overlay(1.0)])));
        });
    }

    #[test]
    fn overlay_work_and_master_copies_grow_with_the_chunks() {
        let one = Builder::in_portion(1.0, Portion::default());
        let two = Builder::in_portion(1.0, two_chunks());
        assert_eq!(two.overlay_work, 2 * one.overlay_work);
        assert_eq!(two.copy_left.work, 2 * one.copy_left.work);
        assert_eq!(two.copy_left.pixels, 2 * one.copy_left.pixels);
    }

    #[test]
    fn only_embedded_images_read_as_pixels_need_room_for_pixels() {
        use image::ImageFormat::{Bmp, Jpeg, Png};

        for (format, turned) in [(Png, false), (Jpeg, false), (Jpeg, true), (Bmp, false)] {
            let mut out = std::io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(32, 64).write_to(&mut out, format).unwrap();
            let mut file = out.into_inner();
            if turned {
                let exif = crate::tests::exif_block(6, (72, 72));
                let len = u16::try_from(exif.len() + 8).unwrap().to_be_bytes();
                let app1 = [&[0xff, 0xe1][..], &len, b"Exif\0\0", &exif].concat();
                drop(file.splice(2..2, app1));
            }
            let copies = file.len() as u64 * 2;
            assert!(copies < 32 * 64 * PIXEL_MEMORY);
            let img = af::Image { width: 32, height: 64, pixels: af::Pixels::Encoded(file), transform: af::Affine::IDENTITY };
            let mut b = Builder::in_portion(1.0, two_chunks());
            b.memory = Some(MemoryCheck::due());
            let fits = with_free(Some(SPARE_MEMORY + copies), None, || b.has_memory_for(&img));
            assert_eq!(fits, !turned && format != Bmp, "{format:?}, turned: {turned}");
        }

        let side = 30_000u32;
        let mut file = vec![0; 54];
        file[..2].copy_from_slice(b"BM");
        file[2..6].copy_from_slice(&54u32.to_le_bytes());
        file[10..14].copy_from_slice(&54u32.to_le_bytes());
        file[14..18].copy_from_slice(&40u32.to_le_bytes());
        file[18..22].copy_from_slice(&side.to_le_bytes());
        file[22..26].copy_from_slice(&side.to_le_bytes());
        file[26..28].copy_from_slice(&1u16.to_le_bytes());
        file[28..30].copy_from_slice(&24u16.to_le_bytes());
        let room = SPARE_MEMORY + file.len() as u64;
        let img = af::Image { width: side, height: side, pixels: af::Pixels::Encoded(file), transform: af::Affine::IDENTITY };
        let mut b = Builder::in_portion(1.0, two_chunks());
        b.memory = Some(MemoryCheck::due());
        vectorcraft_doc::with_max_raster_alloc(4 << 30, || {
            with_free(Some(room), None, || {
                assert!(b.has_memory_for(&img), "the header fits without the pixels");
                assert!(b.image(&img, super::super::Affine::IDENTITY).is_none());
            });
        });
        assert!(b.warnings.iter().any(|w| w.contains("an embedded image that could not be decoded was left out")));
        assert!(b.finish().is_ok());
    }

    #[test]
    fn mapping_stops_when_the_memory_runs_out() {
        use super::super::Affine;

        let mut b = Builder::in_portion(1.0, two_chunks());
        let child = node(Kind::Image(raw_image(4096)), vec![], vec![]);
        let shape = Kind::Shape { path: af::Path::default(), fills: vec![], strokes: vec![], even_odd: false };
        let parent = node(shape, vec![], vec![child]);
        with_free(Some(SPARE_MEMORY), None, || {
            assert!(b.finish().is_ok());
            assert!(b.node(&parent, Affine::IDENTITY, &mut Vec::new(), false, 0).is_none(), "the parent isn't mapped");
            assert!(!b.has_memory_for(&raw_image(16)), "it stays stopped");
        });
        let error = b.finish().unwrap_err().to_string();
        assert_eq!(error, SourceError::Memory.to_string());
    }

    #[test]
    fn nodes_check_for_room_for_their_own_data() {
        let mut b = Builder::in_portion(1.0, two_chunks());
        b.memory = Some(MemoryCheck::due());
        let n = node(Kind::Group, vec![], vec![]);
        with_free(Some(SPARE_MEMORY), None, || assert!(!b.goes_on_to(&n)));
    }

    #[test]
    fn out_of_range_shapes_and_masks_do_not_charge_memory() {
        use super::super::Affine;

        let path =
            af::Path { subpaths: vec![af::SubPath { start: af::Point { x: crate::MAX_COORD + 1.0, y: 0.0 }, segments: vec![], closed: false }] };
        let shape = Kind::Shape { path: path.clone(), fills: vec![], strokes: vec![], even_odd: false };
        let group = node(Kind::Group, vec![], vec![]);
        let mut masked = group.clone();
        masked.mask = Some(path);
        for n in [node(shape, vec![], vec![]), masked] {
            let mut b = Builder::in_portion(1.0, two_chunks());
            b.memory = Some(MemoryCheck::due());
            with_free(Some(SPARE_MEMORY), None, || {
                assert!(b.node(&n, Affine::IDENTITY, &mut Vec::new(), false, 0).is_none());
            });
            assert!(b.warnings.iter().any(|w| w.contains("objects beyond the document range VectorCraft supports")));
            assert!(b.finish().is_ok());
            with_free(Some(SPARE_MEMORY + MIB), None, || {
                assert!(b.node(&group, Affine::IDENTITY, &mut Vec::new(), false, 0).is_some());
            });
        }
    }

    #[test]
    fn a_node_is_left_unmapped_when_its_pixel_mask_does_not_fit() {
        use super::super::Affine;

        let mut b = Builder::in_portion(1.0, two_chunks());
        b.memory = Some(MemoryCheck::due());
        let mut n = node(Kind::Group, vec![], vec![]);
        with_free(Some(SPARE_MEMORY + MIB), None, || {
            assert!(b.node(&n, Affine::IDENTITY, &mut Vec::new(), false, 0).is_some());
            n.pixel_mask = Some(raw_image(4096));
            assert!(b.node(&n, Affine::IDENTITY, &mut Vec::new(), false, 0).is_none());
        });
        assert_eq!(b.finish().unwrap_err().to_string(), SourceError::Memory.to_string());
    }

    #[test]
    fn a_master_page_is_left_unmapped_when_one_of_its_objects_does_not_fit() {
        let instance = node(Kind::MasterInstance { master: 0, page: 0, master_page: 0, count: 1 }, vec![], vec![]);
        let mut small = raw_image(1);
        small.pixels = af::Pixels::Rgba8(vec![255; 4]);
        let objects = vec![node(Kind::Image(small), vec![], vec![]), node(Kind::Image(raw_image(4096)), vec![], vec![])];
        let bounds = af::Rect { x0: 0.0, y0: 0.0, x1: 4096.0, y1: 4096.0 };
        let spread = |nodes| af::Spread { bounds, pages: vec![bounds], transparent: false, nodes };
        let doc = af::Document {
            dpi: 72.0,
            spreads: vec![spread(vec![instance])],
            masters: vec![spread(vec![node(Kind::Layer, vec![], objects)])],
            saved_by: None,
            warnings: vec![],
            cmyk_profile: None,
        };
        let mut b = Builder::in_portion(1.0, two_chunks());
        with_free(Some(SPARE_MEMORY + MIB), None, || b.document(&doc)).unwrap();
        assert_eq!(b.doc.images.len(), 1);
        assert!(b.masters.is_empty());
        assert_eq!(b.finish().unwrap_err().to_string(), SourceError::Memory.to_string());
    }

    #[test]
    fn canceling_mapping_leaves_later_nodes_and_master_pages_unmapped() {
        use super::super::Affine;
        use vectorcraft_doc::cancel::{CancelToken, scope};

        let n = node(Kind::Group, vec![], vec![]);
        let instance = node(Kind::MasterInstance { master: 0, page: 0, master_page: 0, count: 1 }, vec![], vec![]);
        let bounds = af::Rect { x0: 0.0, y0: 0.0, x1: 10.0, y1: 10.0 };
        let spread = |nodes| af::Spread { bounds, pages: vec![bounds], transparent: false, nodes };
        let doc = af::Document {
            dpi: 72.0,
            spreads: vec![spread(vec![n.clone()]), spread(vec![instance])],
            masters: vec![spread(vec![n.clone()])],
            saved_by: None,
            warnings: vec![],
            cmyk_profile: None,
        };
        let mut b = Builder::in_portion(1.0, Portion::default());
        let token = CancelToken::new();
        scope(&token, None, || {
            let map = |b: &mut Builder| b.node(&n, Affine::IDENTITY, &mut Vec::new(), false, 0);
            assert!(map(&mut b).is_some());
            token.cancel();
            assert!(map(&mut b).is_none());
            b.document(&doc).unwrap();
            assert!(b.master_parts.is_empty());
            assert!(matches!(b.finish(), Err(crate::EngineError::Cancelled)));
        });
    }
}
