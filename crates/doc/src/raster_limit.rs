//! How much memory the decoded pixels of one image may take.

use std::sync::OnceLock;

/// The least memory the decoded RGBA pixels of one image may take on any computer, and the most
/// where the app doesn't follow the computer's memory ([`follow_memory`]): a 60 in sheet at 300 ppi
/// is ~475 MB. The web app has 4 GB to address and aborts when an allocation fails, so it keeps the
/// decoder's own 512 MB.
pub const MAX_RASTER_ALLOC: u64 = if cfg!(target_arch = "wasm32") { 512 << 20 } else { 2 << 30 };

/// The most RGBA bytes a byte of an image file is taken to stand for past [`MAX_RASTER_ALLOC`]:
/// Flate gives at most 1,032 bytes for a byte, each a gray pixel of four bytes.
const MAX_EXPANSION: u64 = 1032 * 4;

/// Reads the installed memory in bytes; `None` where it isn't known.
type ReadMemory = fn() -> Option<u64>;

static MEMORY: OnceLock<ReadMemory> = OnceLock::new();
static MAX: OnceLock<u64> = OnceLock::new();

/// Lets one image take a fifth of the memory `read` gives, when that is more than
/// [`MAX_RASTER_ALLOC`] ([`max_raster_alloc`]). `read` runs once, when the limit is first asked for.
/// An app calls this as it starts, before it reads an image; later calls are ignored.
pub fn follow_memory(read: ReadMemory) {
    // A second call finds the reader set, and keeps it.
    let _set = MEMORY.set(read);
}

/// The most memory the decoded pixels of one image may take: [`MAX_RASTER_ALLOC`], or with
/// [`follow_memory`] a fifth of the computer's memory when that is more: opening an image and
/// storing it as PNG takes about 3.3 times its RGBA bytes. The web app and 32-bit builds always
/// give [`MAX_RASTER_ALLOC`].
pub fn max_raster_alloc() -> u64 {
    #[cfg(any(test, feature = "image-room"))]
    if let Some(max) = TEST_MAX.get() {
        return max;
    }
    match MEMORY.get() {
        Some(read) if cfg!(all(target_pointer_width = "64", not(target_arch = "wasm32"))) => *MAX.get_or_init(|| for_memory(read())),
        _ => MAX_RASTER_ALLOC,
    }
}

/// [`max_raster_alloc`] on a computer with `memory` bytes.
fn for_memory(memory: Option<u64>) -> u64 {
    memory.map_or(MAX_RASTER_ALLOC, |m| (m / 5).max(MAX_RASTER_ALLOC))
}

/// The most memory decoding the image file `bytes` may take: [`file_allowance`], and at most
/// [`MAX_RASTER_ALLOC`] for a CMYK TIFF or BigTIFF or a gray TIFF with 32-bit offsets whose extra
/// channels don't fit with the rest of the decode, and for a TIFF or JPEG of colors its readers
/// don't know. The image decoder reads gray BigTIFFs with extra channels within the usual allowance.
pub fn raster_allowance(bytes: &[u8]) -> u64 {
    let allowance = file_allowance(bytes);
    if allowance > MAX_RASTER_ALLOC && !samples_fit(bytes, allowance) { MAX_RASTER_ALLOC } else { allowance }
}

/// The most memory an image file as long as `bytes` may take: [`max_raster_alloc`],
/// and past [`MAX_RASTER_ALLOC`] no more than a file of that length can stand for, so a short file
/// that declares a huge size is refused before memory is reserved for it.
fn file_allowance(bytes: &[u8]) -> u64 {
    let max = max_raster_alloc();
    if max <= MAX_RASTER_ALLOC {
        return max;
    }
    allowance_for_len(bytes.len().saturating_mul(pixels_per_byte(bytes)))
}

/// Checks that the build is outside the web app and that the file is long enough for `pixels` pixels.
pub fn reads_in_parts(bytes: &[u8], pixels: u64) -> bool {
    length_reads_in_parts((bytes.len() as u64).saturating_mul(pixels_per_byte(bytes) as u64), pixels)
}

/// [`reads_in_parts`] of a file of `len` bytes whose format has at least a byte for each pixel before
/// it is compressed.
pub fn length_reads_in_parts(len: u64, pixels: u64) -> bool {
    !cfg!(target_family = "wasm") && pixels <= len.saturating_mul(MAX_EXPANSION / 4)
}

/// How many pixels a byte of the samples of image `bytes` holds: 8, 4 or 2 in a PNG, TIFF or PSD of
/// 1, 2 or 4 bits a sample, otherwise 1.
fn pixels_per_byte(bytes: &[u8]) -> usize {
    use craft_image_codecs::Format as F;
    let bits = match craft_image_codecs::detect(bytes) {
        // A PSD or PSB gives its depth in two bytes at 22.
        _ if bytes.starts_with(b"8BPS") => bytes.get(23).copied(),
        Some(F::Png) => bytes.get(24).copied(),
        Some(F::Tiff) => craft_image_codecs::inspect_raster(bytes).ok().flatten().map(|i| i.bits_per_sample),
        _ => None,
    };
    bits.filter(|b| matches!(b, 1 | 2 | 4)).map_or(1, |b| 8 / usize::from(b))
}

/// The most memory decoding the image file `bytes` to draw it may take: [`raster_allowance`] within
/// [`drawn_whole_limit`].
pub fn drawn_allowance(bytes: &[u8]) -> u64 {
    let allowance = raster_allowance(bytes);
    if allowance <= MAX_RASTER_ALLOC {
        return allowance;
    }
    crate::header_size(bytes).map_or(allowance, |(w, h)| drawn_whole_limit(allowance, w, h))
}

/// `allowance` for drawing an image of `w` × `h` pixels: at most [`MAX_RASTER_ALLOC`] when a side is
/// more than 65,535 pixels, the most one piece of pixels has. Such an image is shrunk to fit once it
/// is decoded whole, and is held beside the shrunk one meanwhile.
pub fn drawn_whole_limit(allowance: u64, w: u32, h: u32) -> u64 {
    if w.max(h) > u32::from(u16::MAX) { allowance.min(MAX_RASTER_ALLOC) } else { allowance }
}

/// The most memory decoding `len` bytes of image data may take: [`max_raster_alloc`], and past
/// [`MAX_RASTER_ALLOC`] no more than data of that length can stand for.
pub fn allowance_for_len(len: usize) -> u64 {
    max_raster_alloc().min(most_decoded(len as u64).max(MAX_RASTER_ALLOC))
}

/// The most RGBA bytes that `len` bytes of image data can stand for.
pub fn most_decoded(len: u64) -> u64 {
    len.saturating_mul(MAX_EXPANSION)
}

/// Whether the reader that keeps the inks or the alpha of image `bytes` can take its samples within
/// `allowance` bytes: always for formats other than TIFF and JPEG.
fn samples_fit(bytes: &[u8], allowance: u64) -> bool {
    use craft_image_codecs::{Format as F, RasterColorType as T};
    let format = craft_image_codecs::detect(bytes);
    // The reader of a layered document (PSD or PSB) reads its inks itself.
    if bytes.starts_with(b"8BPS") || !matches!(format, Some(F::Tiff | F::Jpeg)) {
        return true;
    }
    let Some(i) = craft_image_codecs::inspect_raster(bytes).ok().flatten() else { return false };
    match i.color_type {
        T::Cmyk if format == Some(F::Jpeg) => true,
        T::Bitmap | T::Gray if i.channels == 1 => true,
        T::Bitmap | T::Gray | T::Cmyk => crate::cmyk::tiff_samples_fit(bytes, allowance),
        T::Indexed | T::Rgb | T::Lab => true,
        // The other encoding of Lab, ICCLab, has no type of its own here.
        _ => crate::cmyk::tiff_is_icc_lab(bytes),
    }
}

/// What to say of an image of `w` × `h` pixels, `per_pixel` bytes each decoded, that takes more than
/// `allowance` bytes decoded or as RGBA: its size, the memory it needs and the memory it may take.
pub fn too_large_to_draw(w: u32, h: u32, per_pixel: u64, allowance: u64) -> String {
    let needed = (u64::from(w) * u64::from(h)).saturating_mul(per_pixel.max(4));
    let (needed, most) = (size(needed, true), size(allowance, false));
    format!("an image of {w} × {h} pixels is too large to draw: it needs {needed} of memory, and one image can use up to {most}")
}

/// `bytes` in gigabytes with at most one decimal, or in whole megabytes below one gigabyte, rounded
/// `up` or down.
fn size(bytes: u64, up: bool) -> String {
    const GB: u128 = 1 << 30;
    let bytes = u128::from(bytes);
    let units = |n: u128, unit: u128| if up { n.div_ceil(unit) } else { n / unit };
    if bytes < GB {
        return format!("{} MB", units(bytes, 1 << 20));
    }
    let tenths = units(bytes * 10, GB);
    if tenths.is_multiple_of(10) { format!("{} GB", tenths / 10) } else { format!("{}.{} GB", tenths / 10, tenths % 10) }
}

#[cfg(any(test, feature = "image-room"))]
thread_local! {
    static TEST_MAX: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// What `f` gives when [`max_raster_alloc`] is `bytes` on this thread, for tests (the `image-room`
/// feature, dev-dependencies only).
#[cfg(any(test, feature = "image-room"))]
#[doc(hidden)]
pub fn with_max_raster_alloc<T>(bytes: u64, f: impl FnOnce() -> T) -> T {
    struct Outer(Option<u64>);
    impl Drop for Outer {
        fn drop(&mut self) {
            TEST_MAX.set(self.0);
        }
    }
    let _outer = Outer(TEST_MAX.replace(Some(bytes)));
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    /// A TIFF of 8-bit samples whose header alone is there, with `pad` bytes after it.
    fn tiff(photometric: u32, channels: u32, pad: usize) -> Vec<u8> {
        tiff_of(8, photometric, channels, None, pad)
    }

    /// [`tiff`] of `bits` a sample, with the ExtraSamples value `extra`.
    fn tiff_of(bits: u32, photometric: u32, channels: u32, extra: Option<u32>, pad: usize) -> Vec<u8> {
        let mut out = b"II*\0\x08\0\0\0".to_vec();
        let mut entries: Vec<(u16, u16, u32)> = vec![
            (256, 4, 30_000),
            (257, 4, 30_000),
            (258, 3, bits),
            (259, 3, 1),
            (262, 3, photometric),
            (273, 4, 8),
            (277, 3, channels),
            (278, 4, 30_000),
            (279, 4, 0),
        ];
        entries.extend(extra.map(|v| (338, 3, v)));
        out.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(1u32.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        out.resize(out.len() + pad, 0);
        out
    }

    #[test]
    fn the_limit_is_a_fifth_of_the_memory_and_never_below_the_least() {
        assert_eq!(for_memory(None), MAX_RASTER_ALLOC);
        assert_eq!(for_memory(Some(0)), MAX_RASTER_ALLOC);
        assert_eq!(for_memory(Some(5 * MAX_RASTER_ALLOC - 5)), MAX_RASTER_ALLOC);
        assert_eq!(for_memory(Some(80 * GB)), 16 * GB);
    }

    /// The larger limit is for a file long enough to hold the pixels: a header alone gets the usual
    /// one, and a longer file no more than its length can stand for.
    #[test]
    fn a_short_file_does_not_get_the_larger_limit() {
        with_max_raster_alloc(16 * GB, || {
            assert_eq!(raster_allowance(&tiff(2, 3, 0)), MAX_RASTER_ALLOC);
            let some = raster_allowance(&tiff(2, 3, 1 << 20));
            assert!(some > MAX_RASTER_ALLOC && some < 16 * GB, "{some}");
            assert_eq!(raster_allowance(&tiff(2, 3, 8 << 20)), 16 * GB);
            assert_eq!(raster_allowance(&tiff_of(1, 1, 1, None, 1 << 20)), 16 * GB, "eight pixels a byte");
        });
        with_max_raster_alloc(1000, || assert_eq!(raster_allowance(&tiff(2, 3, 8 << 20)), 1000, "a lower limit holds for every file"));
    }

    /// Flate gives at most 1,032 bytes for a byte, each a pixel of 8-bit gray or eight 1-bit pixels.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn an_image_is_read_in_parts_when_its_file_can_hold_the_pixels() {
        for (bits, per_byte) in [(8, 1), (1, 8)] {
            let file = tiff_of(bits, 1, 1, None, 1000);
            let most = file.len() as u64 * 1032 * per_byte;
            assert_eq!([most, most + 1].map(|pixels| reads_in_parts(&file, pixels)), [true, false], "{bits} bits");
        }
    }

    /// A TIFF of any colors gets the larger limit, whichever extra channels it has. One whose
    /// samples don't fit with the pixels made of them keeps the usual limit.
    #[test]
    fn tiffs_get_the_larger_limit_when_their_samples_fit() {
        // 30,000 × 30,000 pixels with one extra channel take 5.0 GiB with their RGBA.
        with_max_raster_alloc(4 * GB, || {
            assert_eq!(raster_allowance(&tiff_of(8, 1, 2, Some(2), 8 << 20)), MAX_RASTER_ALLOC, "gray whose alpha doesn't fit");
        });
        with_max_raster_alloc(3 * GB, || assert_eq!(raster_allowance(&tiff(5, 4, 8 << 20)), 3 * GB, "CMYK"));
        with_max_raster_alloc(16 * GB, || {
            assert_eq!(raster_allowance(&tiff(1, 1, 8 << 20)), 16 * GB, "gray");
            assert_eq!(raster_allowance(&tiff(5, 4, 8 << 20)), 16 * GB, "CMYK");
            assert_eq!(raster_allowance(&tiff(5, 4, 0)), MAX_RASTER_ALLOC, "a short CMYK file");
            assert_eq!(raster_allowance(&tiff(8, 3, 8 << 20)), 16 * GB, "Lab");
            assert_eq!(raster_allowance(&tiff(9, 3, 8 << 20)), 16 * GB, "ICCLab");
            assert_eq!(raster_allowance(&tiff_of(8, 1, 2, Some(2), 8 << 20)), 16 * GB, "gray with alpha");
            assert_eq!(raster_allowance(&tiff_of(8, 1, 2, Some(0), 8 << 20)), 16 * GB, "gray with a channel that isn't alpha");
            assert_eq!(raster_allowance(&tiff_of(8, 2, 4, Some(2), 8 << 20)), 16 * GB, "RGB with alpha");
            assert_eq!(raster_allowance(&tiff_of(8, 2, 4, Some(0), 8 << 20)), 16 * GB, "RGB with a channel that isn't alpha");
            // The header up to the depth and the color mode: 0 is bitmap, 3 is RGB and 4 is CMYK.
            let psd = |depth: u8, mode: u8, len: usize| {
                let mut out = [&b"8BPS\0\x01"[..], &[0; 16], &[0, depth, 0, mode]].concat();
                out.resize(len, 0);
                out
            };
            assert_eq!(raster_allowance(&psd(8, 3, 8 << 20)), 16 * GB, "RGB in layers");
            assert_eq!(raster_allowance(&psd(8, 4, 8 << 20)), 16 * GB, "CMYK in layers");
            assert_eq!(raster_allowance(&psd(1, 0, 1 << 20)), 16 * GB, "bitmap in layers");
        });
    }

    /// The memory needed is rounded up and the limit down, so an image just past the limit doesn't
    /// read as one that fits.
    #[test]
    fn the_message_names_the_memory_needed_and_allowed() {
        assert_eq!(
            too_large_to_draw(23_171, 23_170, 1, 2 * GB),
            "an image of 23171 × 23170 pixels is too large to draw: it needs 2.1 GB of memory, and one image can use up to 2 GB"
        );
        assert!(too_large_to_draw(16_384, 16_384, 8, GB + GB / 2).ends_with("it needs 2 GB of memory, and one image can use up to 1.5 GB"));
        assert!(too_large_to_draw(12_000, 12_000, 3, 512 << 20).ends_with("it needs 550 MB of memory, and one image can use up to 512 MB"));
        assert!(too_large_to_draw(u32::MAX, u32::MAX, 8, GB).contains("too large to draw"), "a size past 64 bits");
    }
}
