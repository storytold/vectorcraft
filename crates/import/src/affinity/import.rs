use vectorcraft_affinity::Limits;
use vectorcraft_doc::source::{Source, SourceError};

use super::portion::{CHUNK_BYTES, MemoryCheck, Portion};
use super::{Builder, Document, Result, err, raster_doc};
use crate::ranges::Ranges;

/// The warning of a document that parts were left out of while the free memory had room for the limits of
/// fewer chunks than the file has.
const LITTLE_MEMORY: &str = "Affinity: there isn't enough free memory for the whole document, so more of it may be left out than with more memory.";

/// What an Affinity file opened as.
pub struct Imported {
    /// The art, or the file's embedded preview.
    pub doc: Document,
    /// What was left out or changed, and why only the preview reads.
    pub warnings: Vec<String>,
    /// Only the embedded preview: never placed, used as a template or mined for styles.
    pub preview_only: bool,
}

/// The art of the Affinity document `file`, which is named `name`, or its preview when only that reads.
/// The parts of the file that neither uses are not read. The limits of the reader hold for each 64 MB of the
/// file that the free memory has room for, as do the limits on overlays and master pages
/// ([`Portion::limits`]). When the memory runs out, the import is an error, also when the file has a preview.
pub fn import(name: &str, file: Source<'_>) -> Result<Imported> {
    import_in_chunks(name, file, Limits::default(), CHUNK_BYTES, Portion::memory_check)
}

/// [`import`] with the reader limits in `one` for each `chunk_bytes` of the file.
fn import_in_chunks(
    name: &str,
    file: Source<'_>,
    one: Limits,
    chunk_bytes: u64,
    memory_check: impl FnOnce(Portion) -> Option<MemoryCheck>,
) -> Result<Imported> {
    let portion = Portion::of(file.len(), chunk_bytes);
    let ranges = Ranges::checked(file, memory_check(portion));
    let read = vectorcraft_affinity::read_from(&ranges, portion.limits(one));
    ranges.check()?;
    match read {
        Ok(d) => {
            let mut b = Builder::in_portion(72.0 / d.dpi, portion);
            let mapped = b.document(&d);
            b.finish()?;
            mapped?;
            b.doc.limit_depth_noting(&mut b.warnings);
            let mut warnings = d.warnings.iter().map(|w| format!("Affinity: not imported or approximated: {w}.")).collect::<Vec<_>>();
            warnings.extend(b.warnings.iter().map(|w| format!("Affinity: {w}.")));
            if d.warnings.iter().chain(&b.warnings).any(|w| portion.may_have_left_out(w)) {
                warnings.push(LITTLE_MEMORY.into());
            }
            Ok(Imported { doc: b.doc, warnings, preview_only: false })
        }
        Err(native) if out_of_memory(&native) => Err(SourceError::Memory.into()),
        Err(native) => {
            let (doc, w) = preview(name, &ranges, &portion.reason(&native))?;
            Ok(Imported { doc, warnings: vec![w], preview_only: true })
        }
    }
}

/// Whether the reader stopped because an allocation failed.
fn out_of_memory(native: &vectorcraft_affinity::Error) -> bool {
    matches!(native, vectorcraft_affinity::Error::Io(std::io::ErrorKind::OutOfMemory))
}

/// The embedded preview, for files whose native document can't be read for the reason `native`.
fn preview(name: &str, file: &Ranges<'_>, native: &str) -> Result<(Document, String)> {
    let unreadable = |e: &dyn std::fmt::Display| err(format!("{native}; its embedded preview can't be read either ({e})"));
    let read = vectorcraft_affinity::preview_from(file);
    file.check()?;
    let p = read.map_err(|e| unreadable(&e))?;
    // `raster_doc` normally probes PNG dimensions and keeps its encoded bytes. Verify this
    // untrusted preview's complete pixels first, so corrupt data cannot create a blank image.
    let mut opts = craft_image_codecs::DecodeOptions::default();
    opts.limits.max_width = 4096;
    opts.limits.max_height = 4096;
    opts.limits.max_alloc = 128 << 20;
    let _pixels = craft_image_codecs::decode_as_with(craft_image_codecs::Format::Png, &p.png, &opts).map_err(|e| unreadable(&e))?;
    let d = raster_doc(name, &p.png).map_err(|e| unreadable(&e))?;
    Ok((
        d,
        format!(
            "The native Affinity document could not be read ({native}). Opened only its embedded {}×{} PNG preview, which may be smaller than the document: no layers, vectors, text or pages. Save a new copy; the Affinity source cannot be saved back. Export SVG or PDF from Affinity for editable vectors.",
            p.width, p.height
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::cancel::{CancelToken, scope};
    use vectorcraft_engine_base::EngineError;

    /// Neither read of a file that can't be read gives the preview or the message of the reader.
    #[test]
    fn a_source_that_isnt_read_gives_its_own_error() {
        let file = vectorcraft_affinity::synth::container(&[], None);
        let token = CancelToken::new();
        token.cancel();
        let document = scope(&token, None, || import("art.af", Source::Borrowed(&file)).map(|i| i.preview_only));
        assert!(matches!(document, Err(EngineError::Cancelled)), "{document:?}");
        let shown = scope(&token, None, || preview("art.af", &Ranges::new(Source::Borrowed(&file)), "no document").map(|(_, w)| w));
        assert!(matches!(shown, Err(EngineError::Cancelled)), "{shown:?}");
    }

    #[test]
    fn undecodable_preview_pixels_keep_the_native_reason() {
        // Valid chunk checksums let the thumbnail reader through to the invalid compressed pixels.
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let header = b"IHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0";
        for chunk in [&header[..], b"IDAT\0\0", b"IEND"] {
            png.extend_from_slice(&((chunk.len() - 4) as u32).to_be_bytes());
            png.extend_from_slice(chunk);
            png.extend_from_slice(&crc32fast::hash(chunk).to_be_bytes());
        }
        let file = vectorcraft_affinity::synth::container(&[], Some(&png));
        let ranges = Ranges::new(Source::Borrowed(&file));
        assert!(vectorcraft_affinity::preview_from(&ranges).is_ok());
        let reason = "native document exceeded its limit";
        let error = preview("art.af", &ranges, reason).err().unwrap().to_string();
        assert!(error.starts_with(&format!("{reason}; its embedded preview can't be read either")), "{error}");
    }

    #[test]
    fn low_memory_while_reading_is_an_error_even_with_a_preview() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let file = vectorcraft_affinity::synth::container(&[], Some(png.get_ref()));
        let source = Source::Borrowed(&file);
        assert!(import("art.af", source).unwrap().preview_only);
        // The import with `free` bytes of free memory, which are checked once, when `due` bytes are taken.
        let checked = |free, due| {
            let memory = |_| Some(MemoryCheck::due_in(due));
            with_free(Some(free), None, || import_in_chunks("art.af", source, Limits::default(), CHUNK_BYTES, memory))
                .map(|i| i.preview_only)
                .map_err(|e| e.to_string())
        };
        let refused = Err(SourceError::Memory.to_string());
        // The reader's first allocation needs more than the reserve.
        assert_eq!(checked(SPARE_MEMORY, 1), refused);
        assert_eq!(checked(2 * SPARE_MEMORY, 1), Ok(true));
        // A read needs only the reserve, for its buffer is allocated by then.
        let read = (2..2 * file.len() as u64).find(|&due| checked(SPARE_MEMORY, due).is_ok()).unwrap();
        assert_eq!(checked(SPARE_MEMORY - 1, read), refused);
    }

    #[test]
    fn a_failed_allocation_of_the_reader_is_not_a_limit_of_the_file() {
        use vectorcraft_affinity::Error;
        assert!(out_of_memory(&Error::Io(std::io::ErrorKind::OutOfMemory)));
        assert!(!out_of_memory(&Error::Limit("too many layers")));
        assert!(!out_of_memory(&Error::Io(std::io::ErrorKind::UnexpectedEof)));
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod chunk_tests {
    use super::super::portion::LOWERED;
    use super::*;
    use vectorcraft_affinity::synth::{self, F, Method, tag};
    use vectorcraft_doc::NodeKind;
    use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

    /// Free memory for the limits of two chunks.
    const ROOM: u64 = SPARE_MEMORY + (8 << 30);

    /// A document of `count` pixel layers of 16 × 16 white pixels, for which it stores no tiles, and the
    /// bytes its layers unpack to.
    fn flat_layers(count: u32, preview: Option<&[u8]>) -> (Vec<u8>, usize) {
        let layer = |i: u32| {
            let mut bitmap = vec![(tag(b"Frmt"), F::Enum(0, 0)), (tag(b"BmpW"), F::I32(16)), (tag(b"BmpH"), F::I32(16))];
            for c in b'1'..=b'4' {
                bitmap.push((tag(&[b'T', b'W', b'i', c]), F::I32(1)));
                bitmap.push((tag(&[b'T', b'H', b'i', c]), F::I32(1)));
                // State 2 is a tile of 0xFF.
                bitmap.push((tag(&[b'S', b't', b'a', c]), F::U8s(vec![2])));
            }
            let name = (tag(b"Desc"), F::Str("Flat".into()));
            F::Def(10 + i, vec![tag(b"Rstr")], vec![name, (tag(b"Bitm"), F::Obj(tag(b"DyBm"), bitmap))])
        };
        let children = F::Shared((0..count).map(layer).collect());
        let spread = F::Def(1, vec![tag(b"Sprd")], vec![(tag(b"SprB"), F::F64s(vec![0.0, 0.0, 100.0, 100.0])), (tag(b"Chld"), children)]);
        let doc = synth::stream(&[(tag(b"DocR"), F::Obj(tag(b"DocN"), vec![(tag(b"Chld"), F::Shared(vec![spread]))]))]);
        (synth::container(&[("doc.dat", &doc, Method::Zlib)], preview), doc.len())
    }

    /// What `file` opens as with the limits `one` for each half of it and `free` bytes of free memory: how
    /// many images, and the warnings.
    fn in_halves(file: &[u8], one: Limits, free: u64) -> std::result::Result<(usize, Vec<String>), String> {
        let half = file.len().div_ceil(2) as u64;
        let read = with_free(Some(free), None, || import_in_chunks("art.af", Source::Borrowed(file), one, half, Portion::memory_check))
            .map_err(|e| e.to_string())?;
        let images = read.doc.layers.iter().filter_map(|l| l.children()).flatten().filter(|n| matches!(n.kind, NodeKind::Image(_))).count();
        Ok((images, read.warnings))
    }

    #[test]
    fn the_pixels_of_the_layers_are_limited_for_each_chunk() {
        let (file, _) = flat_layers(5, None);
        let three = Limits { max_pixel_bytes: 3 * 256 * 4, ..Limits::default() };
        assert_eq!(in_halves(&file, three, ROOM), Ok((5, vec![])));
        let (images, warnings) = in_halves(&file, three, SPARE_MEMORY).unwrap();
        assert_eq!((images, warnings.len()), (3, 2), "{warnings:?}");
        assert!(warnings[0].contains("pixel layers beyond the pixels"), "{warnings:?}");
        assert_eq!(warnings[1], LITTLE_MEMORY);
        // A file of one chunk has the same limit with any amount of free memory.
        let whole =
            with_free(Some(SPARE_MEMORY), None, || import_in_chunks("art.af", Source::Borrowed(&file), three, CHUNK_BYTES, Portion::memory_check))
                .unwrap();
        assert_eq!(whole.warnings, warnings[..1]);
    }

    /// A document that is refused for its size names the free memory when that lowered its limits.
    #[test]
    fn the_unpacked_size_is_limited_for_each_chunk() {
        let (file, unpacked) = flat_layers(1, None);
        let entry = Limits { max_entry: unpacked - 1, ..Limits::default() };
        let total = Limits { max_total: unpacked - 1, ..Limits::default() };
        for one in [entry, total] {
            assert_eq!(in_halves(&file, one, ROOM), Ok((1, vec![])));
            let refused = in_halves(&file, one, SPARE_MEMORY);
            assert!(refused.as_ref().is_err_and(|e| e.contains("too large") && e.contains(LOWERED)), "{refused:?}");
            let whole = import_in_chunks("art.af", Source::Borrowed(&file), one, CHUNK_BYTES, Portion::memory_check)
                .map(|i| i.preview_only)
                .map_err(|e| e.to_string());
            assert!(whole.as_ref().is_err_and(|e| e.contains("too large") && !e.contains(LOWERED)), "{whole:?}");
        }
    }

    /// The counts of a document are limited for each chunk too. A document past the limits of one chunk names the
    /// free memory when that lowered them.
    #[test]
    fn the_counts_of_a_document_are_limited_for_each_chunk() {
        type With = fn(usize) -> Limits;
        let limits: [(&str, With); 6] = [
            ("layer names", |max_layer_name_chars| Limits { max_layer_name_chars, ..Limits::default() }),
            ("entry names", |max_record_name_bytes| Limits { max_record_name_bytes, ..Limits::default() }),
            ("objects", |max_objects| Limits { max_objects, ..Limits::default() }),
            ("values", |max_values| Limits { max_values, ..Limits::default() }),
            ("layers", |max_layers| Limits { max_layers, ..Limits::default() }),
            ("work", |max_work| Limits { max_work, ..Limits::default() }),
        ];
        let (file, _) = flat_layers(5, None);
        let whole = Ok((5, vec![]));
        for (name, with) in limits {
            // The least limit that the document opens whole with.
            let needed = (2..10_000).find(|&most| in_halves(&file, with(most), SPARE_MEMORY) == whole).unwrap();
            let one = with(needed - 1);
            assert_eq!(in_halves(&file, one, ROOM), whole, "{name}");
            let lowered = match in_halves(&file, one, SPARE_MEMORY) {
                Ok((_, warnings)) => warnings.iter().any(|w| w == LITTLE_MEMORY),
                Err(e) => e.contains(LOWERED),
            };
            assert!(lowered, "{name}");
        }
    }

    #[test]
    fn the_preview_warning_names_the_lowered_size_limit() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (file, unpacked) = flat_layers(1, Some(png.get_ref()));
        let one = Limits { max_entry: unpacked - 1, ..Limits::default() };
        let imported = with_free(Some(SPARE_MEMORY), None, || {
            import_in_chunks("art.af", Source::Borrowed(&file), one, file.len().div_ceil(2) as u64, Portion::memory_check)
        })
        .unwrap();
        assert!(imported.preview_only);
        assert!(imported.warnings.iter().any(|w| w.contains("too large") && w.contains(LOWERED)), "{:?}", imported.warnings);
    }
}
