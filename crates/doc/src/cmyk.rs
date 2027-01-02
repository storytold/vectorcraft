//! CMYK images: the ink amounts of image blobs that hold CMYK samples.
//!
//! Two encodings hold them: a four-component JPEG, whose samples are stored inverted with Adobe's
//! marker (the convention JPEG readers and PDF writers take a CMYK JPEG to follow), and a CMYK
//! TIFF (8 or 16 bits, ink amounts as they are, each pixel's inks together or one plane per ink;
//! one of 32-bit or 64-bit unsigned integers is read at 16 bits), with 32-bit offsets or 64-bit ones
//! (a BigTIFF). [`ImageBlob::cmyk_tiff`] writes the latter, inks together, Deflate-compressed, as a
//! BigTIFF when the inks could pass the 4 GiB that 32-bit offsets reach. Every other image
//! decodes to RGB(A) only.

use std::borrow::Cow;
use std::io::Cursor;
use std::ops::ControlFlow;
use std::sync::Arc;

use crate::ImageBlob;
use crate::source::{Chunks, need_memory};
use crate::tiff_page::{ShownPage, later_shown_page, shown_page};

/// The pixels a CMYK image may have on any computer: as many as [`crate::MAX_RASTER_ALLOC`] holds
/// at four bytes a pixel (536,870,912 on the desktop, 134,217,728 in the web app).
/// [`max_cmyk_pixels`] is this computer's limit.
pub const MAX_CMYK_PIXELS: u64 = crate::MAX_RASTER_ALLOC / 4;

/// Most pixels a CMYK image is decoded with on this computer: as many as
/// [`crate::max_raster_alloc`] holds at four bytes a pixel. Larger ones aren't read as inks.
pub fn max_cmyk_pixels() -> u64 {
    crate::max_raster_alloc() / 4
}

/// The limits the inks of image file `bytes` are decoded within ([`crate::raster_allowance`]).
fn ink_limits(bytes: &[u8]) -> craft_image_codecs::Limits {
    let max_alloc = crate::raster_allowance(bytes);
    craft_image_codecs::Limits { max_pixels: max_alloc / 4, max_alloc, ..craft_image_codecs::Limits::default() }
}

/// The ink amounts of a CMYK image: C, M, Y and K bytes per pixel, 0 is no ink.
#[derive(Clone, Debug, PartialEq)]
pub struct Inks {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// A gradient mesh sample with straight ink amounts and opacity, all in 0 to 1.
pub type MeshInkSample = ([f32; 4], f32);

impl Inks {
    /// `data` as a `width` × `height` image; `None` when it doesn't hold that many pixels, the
    /// image is empty or it has more than [`max_cmyk_pixels`].
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let n = pixels(width, height)?;
        (data.len() as u64 == n * 4).then_some(Self { width, height, data })
    }

    /// [`ImageBlob::cmyk_tiff_with_icc_at`] of these inks, without a second copy of them in memory.
    pub fn into_cmyk_tiff(self, icc: Option<&[u8]>, ppi: Option<(f64, f64)>) -> Option<ImageBlob> {
        let icc = icc.filter(|icc| icc_color_space(icc) == Some(*b"CMYK"));
        let tiff = write_cmyk_tiff(self.width, self.height, Samples::Eight(self.data), ppi, icc)?.ok()?;
        Some(ImageBlob::new("image/tiff", tiff))
    }
}

/// `width` × `height` when it is a CMYK image's size: not empty, at most [`max_cmyk_pixels`].
fn pixels(width: u32, height: u32) -> Option<u64> {
    let n = width as u64 * height as u64;
    (n > 0 && n <= max_cmyk_pixels()).then_some(n)
}

/// There isn't enough memory for the pixels of an image.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[error("{}", TooLarge::MESSAGE)]
pub struct TooLarge;

impl TooLarge {
    /// The error's text, for the readers whose errors are text.
    pub const MESSAGE: &'static str = "the image is too large to read";
}

#[cfg(any(test, feature = "image-room"))]
thread_local! {
    static IMAGE_ROOM: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// What `f` gives when [`reserved`] and [`zeroed`] have no memory for more than `bytes` bytes at a
/// time on this thread, for tests (the `image-room` feature, dev-dependencies only).
#[cfg(any(test, feature = "image-room"))]
#[doc(hidden)]
pub fn with_image_room<T>(bytes: usize, f: impl FnOnce() -> T) -> T {
    let before = IMAGE_ROOM.replace(bytes);
    let out = f();
    IMAGE_ROOM.set(before);
    out
}

/// The bytes [`with_image_room`] leaves on this thread, for a thread that works for it.
#[cfg(any(test, feature = "image-room"))]
pub(crate) fn image_room() -> usize {
    IMAGE_ROOM.get()
}

/// An empty buffer with room for `len` samples of an image, or [`TooLarge`] when there isn't
/// enough memory, where `Vec::with_capacity` would end the app.
pub fn reserved<T>(len: usize) -> Result<Vec<T>, TooLarge> {
    #[cfg(any(test, feature = "image-room"))]
    test_room::<T>(len)?;
    let mut samples = Vec::new();
    samples.try_reserve_exact(len).map_err(|_| TooLarge)?;
    Ok(samples)
}

/// `len` samples of 0, or [`TooLarge`] when there isn't enough memory. The system gives the memory
/// zeroed, so a damaged file that declares a large size uses only what its data fills.
pub fn zeroed<T: bytemuck::Zeroable>(len: usize) -> Result<Vec<T>, TooLarge> {
    #[cfg(any(test, feature = "image-room"))]
    test_room::<T>(len)?;
    bytemuck::try_zeroed_vec(len).map_err(|()| TooLarge)
}

#[cfg(test)]
thread_local! {
    /// The bytes [`reserved`] and [`zeroed`] were asked for on this thread, refused ones included.
    static BYTES_ASKED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The refusal [`with_image_room`] asks for.
#[cfg(any(test, feature = "image-room"))]
fn test_room<T>(len: usize) -> Result<(), TooLarge> {
    #[cfg(test)]
    BYTES_ASKED.set(BYTES_ASKED.get().saturating_add(len.saturating_mul(size_of::<T>()) as u64));
    if len.saturating_mul(size_of::<T>()) > IMAGE_ROOM.get() { Err(TooLarge) } else { Ok(()) }
}

/// A copy of `samples`, or [`TooLarge`] when there isn't enough memory.
pub fn copied<T: Copy>(samples: &[T]) -> Result<Vec<T>, TooLarge> {
    let mut copy = reserved(samples.len())?;
    copy.extend_from_slice(samples);
    Ok(copy)
}

/// 16-bit `samples` at 8 bits each, rounded to the nearest.
fn eight_bit(samples: &[u16]) -> Result<Vec<u8>, TooLarge> {
    let mut out = reserved(samples.len())?;
    out.extend(samples.iter().map(|&s| rounded(s)));
    Ok(out)
}

/// 16-bit sample `s` at 8 bits, rounded to the nearest.
pub(crate) fn rounded(s: u16) -> u8 {
    u8::try_from((u32::from(s) + 128) / 257).unwrap_or(u8::MAX)
}

/// 16-bit samples, given as their bytes in this computer's order, at 8 bits each.
fn rounded_pairs(samples: &[u8]) -> impl Iterator<Item = u8> {
    samples.as_chunks::<2>().0.iter().map(|&pair| rounded(u16::from_ne_bytes(pair)))
}

/// Is there memory for the inks of an image of `size` (width, height), `sample_bytes` bytes each?
/// Asked before a decoder that doesn't say when it has none. A size past `limits` ([`ink_limits`])
/// passes: the decoder refuses it itself. `held` is the most bytes held at once for 16-bit inks
/// ([`check_deep_inks_room`]); it isn't read for 8-bit ones.
fn room_for_inks((width, height): (u32, u32), sample_bytes: u64, held: u64, limits: &craft_image_codecs::Limits) -> Result<(), TooLarge> {
    let bytes = pixels(width, height).map(|n| n * 4 * sample_bytes).filter(|&bytes| bytes <= limits.max_alloc);
    let Some(bytes) = bytes else { return Ok(()) };
    if sample_bytes == 2 {
        check_deep_inks_room(bytes, held)?;
    }
    reserved::<u8>(usize::try_from(bytes).map_err(|_| TooLarge)?).map(drop)
}

/// Checks the peak `held` against the current limit when the samples `bytes` exceed the usual limit.
fn check_deep_inks_room(bytes: u64, held: u64) -> Result<(), TooLarge> {
    if bytes <= crate::MAX_RASTER_ALLOC || held <= crate::max_raster_alloc() { Ok(()) } else { Err(TooLarge) }
}

/// Did the codec stop because the system had no memory for a buffer? It reports that as a limit, as
/// it does a side or a strip past its own limits, which other readers can take.
fn refused_memory(e: &craft_image_codecs::CodecError) -> bool {
    matches!(e, craft_image_codecs::CodecError::LimitExceeded(why) if why.starts_with("cannot allocate"))
}

/// The number of colour components of JPEG `bytes` (its frame header); `None` when they aren't a
/// JPEG.
pub fn jpeg_components(bytes: &[u8]) -> Option<usize> {
    craft_image_codecs::jpeg_inks::jpeg_components(bytes)
}

/// The format encoded image `bytes` are in, by their signature: [`image::guess_format`], which
/// doesn't know a BigTIFF's, and TIFF for a BigTIFF.
pub fn image_format(bytes: &[u8]) -> Option<image::ImageFormat> {
    if crate::ppi::is_big_tiff(bytes) { Some(image::ImageFormat::Tiff) } else { image::guess_format(bytes).ok() }
}

/// The reader of encoded image `bytes` in the format they are in ([`image_format`]), a TIFF's with
/// the image the file is shown as first ([`shown_image`]). `None` for an [`oversized_tiff`].
pub fn image_reader(bytes: &[u8]) -> Option<image::ImageReader<Patched<'_>>> {
    let mut reader = image::ImageReader::new(shown_image(bytes)?);
    if let Some(format) = image_format(bytes) {
        reader.set_format(format);
    }
    Some(reader)
}

/// What [`jpeg_frames`] found in a JPEG's headers.
enum Frames {
    /// Every frame header declares a size the check accepts, or there is none.
    Fit,
    /// The width and height of the first frame header the check refuses.
    Misfit(u16, u16),
    /// No steps are left ([`header_steps`]).
    OverBudget,
}

/// The steps that reading the JPEG headers of `chunks` strips or tiles may take:
/// [`MAX_JPEG_HEADER_STEPS`] for every [`MAX_TIFF_CHUNKS`] of them.
fn header_steps(chunks: u64) -> u64 {
    Chunks::of(chunks, MAX_TIFF_CHUNKS).most(MAX_JPEG_HEADER_STEPS)
}

/// Takes one of the steps `left`; `false` when there is none.
fn step(left: &mut u64) -> bool {
    let next = left.checked_sub(1);
    *left = next.unwrap_or(0);
    next.is_some()
}

/// Checks the width and height each 8-bit baseline, extended or progressive frame header in the
/// headers of a JPEG declares with `fits`. The JPEG is the bytes after its start-of-image marker:
/// `parts[0]` followed by `parts[1]`. The headers are read as the decoder reads them, up to the
/// first start-of-scan or end-of-image marker: every other marker is followed by its segment's
/// length, and bytes between segments are passed over, as are fill bytes (0xFF, and 0x00 after
/// one) before a marker. Each byte looked at and each segment passed over takes one of the steps `left`.
fn jpeg_frames(parts: [&[u8]; 2], left: &mut u64, fits: impl Fn(u16, u16) -> bool) -> Frames {
    let byte = |i: usize| match i.checked_sub(parts[0].len()) {
        None => parts[0].get(i).copied(),
        Some(j) => parts[1].get(j).copied(),
    };
    let u16_at = |i: usize| Some(u16::from_be_bytes([byte(i)?, byte(i.checked_add(1)?)?]));
    let mut p = 0usize;
    loop {
        if !step(left) {
            return Frames::OverBudget;
        }
        let Some(b) = byte(p) else { return Frames::Fit };
        p += 1;
        if b != 0xFF {
            continue;
        }
        while matches!(byte(p), Some(0xFF | 0)) {
            p += 1;
            if !step(left) {
                return Frames::OverBudget;
            }
        }
        let Some(marker) = byte(p) else { return Frames::Fit };
        p += 1;
        if matches!(marker, 0xDA | 0xD9) {
            return Frames::Fit;
        }
        // Length (2 bytes), then for a frame header its precision, height and width.
        let Some(len) = u16_at(p) else { return Frames::Fit };
        if matches!(marker, 0xC0..=0xC2)
            && byte(p.saturating_add(2)) == Some(8)
            && let (Some(h), Some(w)) = (u16_at(p.saturating_add(3)), u16_at(p.saturating_add(5)))
            && !fits(w, h)
        {
            return Frames::Misfit(w, h);
        }
        if len < 2 {
            return Frames::Fit;
        }
        p = p.saturating_add(usize::from(len));
    }
}

/// Most strips or tiles an image of a TIFF may have without a look at the free memory
/// ([`chunk_tables_fit`]): VectorCraft's own limit, 1/1024 of [`crate::MAX_RASTER_ALLOC`] (524,288 in
/// the web app, 2,097,152 on the desktop). The decoder reads an offset and a byte count for every one
/// into memory before anything else.
pub const MAX_TIFF_CHUNKS: u64 = crate::MAX_RASTER_ALLOC / 1024;

/// The bytes held at once for each strip or tile while a table is read again beside the decoder's: 8
/// each for the offset and the byte count the decoder keeps, 32 for a value it reads, and 8 for the
/// value given.
const CHUNK_TABLE_BYTES: u64 = 56;

/// Most strips or tiles whose tables the decoder reads: its first directory's values take at most 256 MiB,
/// 32 bytes each, whatever the limits it is given.
const MAX_DECODER_CHUNKS: u64 = (256 << 20) / 32;

/// Whether the tables of `chunks` strips or tiles may be read into memory: those of up to
/// [`MAX_TIFF_CHUNKS`] always, those of up to [`MAX_DECODER_CHUNKS`] when that much memory is known to be
/// free, so never in the web app.
pub(crate) fn chunk_tables_fit(chunks: u64) -> bool {
    chunks <= MAX_TIFF_CHUNKS || (chunks <= MAX_DECODER_CHUNKS && need_memory(chunks * CHUNK_TABLE_BYTES).is_ok())
}

/// Most pixels the JPEG of a JPEG-compressed TIFF tile may declare when it declares more pixels
/// than the whole image has: VectorCraft's own limit (2048 × 2048, 16 MB as CMYK).
pub const MAX_JPEG_TILE_PIXELS: u64 = 1 << 22;

/// Most steps reading the JPEG headers of [`MAX_TIFF_CHUNKS`] strips or tiles of a TIFF may take (a
/// byte looked at, a segment passed over or a strip offset read): VectorCraft's own limit.
const MAX_JPEG_HEADER_STEPS: u64 = 1 << 24;

/// The width and height of the image TIFF or BigTIFF `bytes` are shown as when it is too large for
/// the decoder. The images before it, reduced copies and masks, are not opened and don't count. An
/// image is too large when it has more strips or tiles than the `tiff` decoder can count: strips
/// per plane times planes past `u32::MAX`, or tiles per plane times planes past `usize::MAX`. A file
/// that stores one plane per channel (PlanarConfiguration 2) has a plane for each channel; other
/// files have one. The decoder
/// multiplies these counts without a check, which panics where overflow checks are on. Such an
/// image, when it is at least a pixel wide, claims at least 2^32 samples.
/// It also gives them for an image with more than [`MAX_TIFF_CHUNKS`] strips or tiles, counted from
/// its size or from the number of values its StripOffsets and StripByteCounts tags hold, or its
/// TileOffsets and TileByteCounts tags for a tiled image, unless the file holds both of its tables
/// whole and there is memory for them ([`chunk_tables_fit`]). An image the decoder reads as strips (it
/// has both strip tables and neither tile table) counts strips, and one it reads as tiles counts
/// tiles; the decoder refuses an image with any other mix of these tags before it reads a table.
/// For a JPEG-compressed image (Compression 7) it gives the width and height a strip's or tile's
/// JPEG declares in a frame header (in the JPEGTables, or in the strip or tile before its first
/// scan) when they are wider or taller than the strip or tile, or, for a tile, when they make more
/// than [`MAX_JPEG_TILE_PIXELS`] pixels and more than the image has. The decoder allocates the
/// pixels the JPEG declares. It gives the image's width and height when reading those headers
/// takes more than 16,777,216 steps (a byte looked at, a segment passed over or a strip offset
/// read) for every [`MAX_TIFF_CHUNKS`] strips or tiles, when the strip or tile offsets are of a type other than BYTE, UNDEFINED, SHORT, LONG,
/// IFD, LONG8 or IFD8, and when the image's width and height, a striped image's RowsPerStrip or a
/// tiled image's tile size isn't a single value of one of those types.
/// Where a tag repeats, the value giving the most strips or tiles counts, and the JPEG check uses
/// the last entry of a field type the decoder knows, as the decoder does. `None` for other images
/// and for bytes that aren't a TIFF.
pub fn oversized_tiff(bytes: &[u8]) -> Option<(u32, u32)> {
    oversized_page(bytes, shown_page(bytes))
}

/// [`oversized_tiff`] of the image `shown`, the one [`shown_page`] gives for `bytes`; of the first
/// directory's image without one.
fn oversized_page(bytes: &[u8], shown: Option<ShownPage>) -> Option<(u32, u32)> {
    let le = bytes.starts_with(b"II");
    let head = bytes.get(..4)?;
    // A BigTIFF counts and points with 8 bytes where a TIFF uses 4, so its entries are 20 bytes.
    let big = if head == b"II*\0" || head == b"MM\0*" {
        false
    } else if head == b"II+\0" || head == b"MM\0+" {
        true
    } else {
        return None;
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let u64_at = |at: usize| -> Option<u64> {
        let b: [u8; 8] = bytes.get(at..at.checked_add(8)?)?.try_into().ok()?;
        Some(if le { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
    };
    let word_len: usize = if big { 8 } else { 4 };
    let word = |at: usize| if big { u64_at(at) } else { u32_at(at).map(u64::from) };
    // The bytes one value of each field type takes; 0 for types the decoder doesn't know.
    let width_of = |ty: u16| -> usize {
        match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 | 16..=18 => 8,
            _ => 0,
        }
    };
    let ifd = match shown {
        Some(page) => page.ifd,
        None => usize::try_from(word(if big { 8 } else { 4 })?).ok()?,
    };
    let entries = if big { u64_at(ifd)? } else { u64::from(u16_at(ifd)?) };
    let first = ifd.checked_add(if big { 8 } else { 2 })?;
    // (tag, field type, number of values, where the values are: in the entry when they fit in its
    // last word, otherwise where that word points)
    let entry = |i: usize| -> Option<(u16, u16, u64, Option<usize>)> {
        let e = first.checked_add(i.checked_mul(4 + 2 * word_len)?)?;
        let (tag, ty, count) = (u16_at(e)?, u16_at(e.checked_add(2)?)?, word(e.checked_add(4)?)?);
        let at = e.checked_add(4 + word_len)?;
        let fits = u64::try_from(width_of(ty)).ok()?.checked_mul(count).is_some_and(|n| n <= word_len as u64);
        let values = if fits { Some(at) } else { word(at).and_then(|p| usize::try_from(p).ok()) };
        Some((tag, ty, count, values))
    };
    // Value `i` of an entry's BYTE, UNDEFINED, SHORT, LONG, IFD, LONG8 or IFD8 values at `at`.
    let nth = |ty: u16, at: usize, i: u64| -> Option<u64> {
        let p = at.checked_add(usize::try_from(i).ok()?.checked_mul(width_of(ty))?)?;
        match ty {
            1 | 7 => bytes.get(p).map(|&b| u64::from(b)),
            3 => u16_at(p).map(u64::from),
            4 | 13 => u32_at(p).map(u64::from),
            16 | 18 => u64_at(p),
            _ => None,
        }
    };
    let (mut width, mut height, mut planes, mut planar) = (0u32, 0u32, 1u32, false);
    let (mut rows, mut tile_w, mut tile_h) = (None::<u32>, None::<u32>, None::<u32>);
    // The most values a strip table and a tile table hold.
    let (mut strip_chunks, mut tile_chunks) = (0u64, 0u64);
    // The decoder keeps the last entry of a tag whose field type it knows. These are the last such
    // entries (type, count, where) of the tags `LAST` lists.
    const LAST: [u16; 11] = [256, 257, 259, 278, 322, 323, 273, 279, 324, 325, 347];
    let mut last = [None::<(u16, u64, Option<usize>)>; LAST.len()];
    let least = |was: Option<u32>, v: u32| Some(was.map_or(v, |w| w.min(v)));
    // The entry's single BYTE, UNDEFINED, SHORT, LONG or IFD value, or its single LONG8 or IFD8
    // value when that fits in 32 bits.
    let single = |ty: u16, count: u64, at: Option<usize>| at.filter(|_| count == 1).and_then(|at| nth(ty, at, 0)).and_then(|v| u32::try_from(v).ok());
    for i in 0..usize::try_from(entries).unwrap_or(usize::MAX) {
        let Some((tag, ty, count, at)) = entry(i) else { break };
        match tag {
            273 | 279 => strip_chunks = strip_chunks.max(count),
            324 | 325 => tile_chunks = tile_chunks.max(count),
            _ => {}
        }
        if width_of(ty) > 0
            && let Some(slot) = LAST.iter().position(|&t| t == tag).and_then(|k| last.get_mut(k))
        {
            *slot = Some((ty, count, at));
        }
        let Some(v) = single(ty, count, at) else { continue };
        match tag {
            256 => width = width.max(v),
            257 => height = height.max(v),
            277 => planes = planes.max(v),
            278 => rows = least(rows, v),
            284 => planar |= v == 2,
            322 => tile_w = least(tile_w, v),
            323 => tile_h = least(tile_h, v),
            _ => {}
        }
    }
    let planes = if planar { u128::from(planes) } else { 1 };
    let tiled = match (tile_w, tile_h) {
        (Some(tw @ 1..), Some(th @ 1..)) => u128::from(width.div_ceil(tw)) * u128::from(height.div_ceil(th)) * planes,
        _ => 0,
    };
    let tiles = tiled > usize::MAX as u128;
    let rows = rows.unwrap_or(height);
    let striped = height.saturating_sub(1).checked_div(rows).map_or(0, |n| u128::from(n + 1) * planes);
    let strips = striped > u128::from(u32::MAX);
    if tiles || strips {
        return Some((width, height));
    }
    let last_of = |tag: u16| LAST.iter().position(|&t| t == tag).and_then(|k| last.get(k).copied().flatten());
    // The single value the decoder reads from the last entry of `tag`: `None` without one, and
    // `Some(None)` when that entry doesn't hold a single value read here.
    let value_of = |tag: u16| last_of(tag).map(|(ty, count, at)| single(ty, count, at));
    // The decoder reads strips when the image has both strip tables and neither tile table, tiles
    // in the opposite case, and refuses every other image before it reads a table.
    let layout = match [273, 279, 324, 325].map(|tag| last_of(tag).is_some()) {
        [true, true, false, false] => Some((273, 279, striped.max(u128::from(strip_chunks)))),
        [false, false, true, true] => Some((324, 325, tiled.max(u128::from(tile_chunks)))),
        _ => None,
    };
    let (offsets_tag, lengths_tag, chunks) = layout?;
    // Whether the file holds a value of `tag` for each strip or tile.
    let held = |tag: u16| {
        last_of(tag).is_some_and(|(ty, count, at)| {
            let len = usize::try_from(count).ok().and_then(|count| count.checked_mul(width_of(ty)));
            let end = at.zip(len).and_then(|(at, len)| at.checked_add(len));
            u128::from(count) == chunks && end.is_some_and(|end| end <= bytes.len())
        })
    };
    let fit = |count| count <= MAX_TIFF_CHUNKS || (held(offsets_tag) && held(lengths_tag) && chunk_tables_fit(count));
    if !u64::try_from(chunks).is_ok_and(fit) {
        return Some((width, height));
    }
    if value_of(259) != Some(Some(7)) {
        return None;
    }
    // The JPEG check uses the sizes the decoder reads. A size it needs that isn't a single value
    // read here refuses the image.
    let (Some(Some(w_img)), Some(Some(h_img))) = (value_of(256), value_of(257)) else { return Some((width, height)) };
    let tile = offsets_tag == 324;
    // RowsPerStrip, which the decoder reads only for strips.
    let rows = if tile { Some(h_img) } else { value_of(278).unwrap_or(Some(h_img)) };
    let Some(rows) = rows else { return Some((width, height)) };
    let (tw, th) = match (value_of(322).flatten(), value_of(323).flatten()) {
        (Some(tw), Some(th)) => (tw, th),
        _ if tile => return Some((width, height)),
        _ => (0, 0),
    };
    // A strip is as wide as the image and RowsPerStrip tall (at most the image's height); a tile's
    // JPEG may be as large as the tile, which the edge tiles of the image overhang.
    let fits = |w: u16, h: u16| {
        let (w, h) = (u32::from(w), u32::from(h));
        if tile {
            let pixels = u64::from(w) * u64::from(h);
            w <= tw && h <= th && (pixels <= MAX_JPEG_TILE_PIXELS || pixels <= u64::from(w_img) * u64::from(h_img))
        } else {
            w <= w_img && h <= rows.min(h_img)
        }
    };
    // The decoder reads the JPEGTables after their start-of-image marker and without their last two
    // bytes, followed by each strip or tile after its first two bytes; without JPEGTables, each
    // strip or tile after its start-of-image marker.
    let tables = last_of(347)
        .and_then(|(_, count, at)| {
            let at = at?;
            let end = at.checked_add(usize::try_from(count).ok()?)?.min(bytes.len());
            bytes.get(at.checked_add(2)?..end.checked_sub(2)?)
        })
        .unwrap_or_default();
    let (ty, count, at) = last_of(offsets_tag)?;
    let at = at?;
    // The decoder also takes offsets of other types (a RATIONAL or ASCII value), which aren't read
    // here: such an image is refused.
    if !matches!(ty, 1 | 3 | 4 | 7 | 13 | 16 | 18) {
        return Some((width, height));
    }
    let mut left = header_steps(count);
    for i in 0..count {
        // Reading the headers finds that none is left.
        let _taken = step(&mut left);
        let Some(at) = nth(ty, at, i).and_then(|o| usize::try_from(o).ok()) else { break };
        let part = bytes.get(at.saturating_add(2)..).unwrap_or_default();
        match jpeg_frames([tables, part], &mut left, fits) {
            Frames::Fit => {}
            Frames::Misfit(w, h) => return Some((u32::from(w), u32::from(h))),
            Frames::OverBudget => return Some((width, height)),
        }
    }
    None
}

/// A decoder of the image a TIFF is shown as ([`shown_first`]).
pub(crate) type ShownDecoder<'a> = tiff::decoder::Decoder<Patched<'a>>;

/// The decoder of the image TIFF or BigTIFF `bytes` are shown as ([`shown_page`]), so that
/// everything read with it is about the image whose pixels show; `None` for other bytes and
/// [`oversized_tiff`] images.
fn tiff_decoder(bytes: &[u8]) -> Option<ShownDecoder<'_>> {
    let page = shown_page(bytes)?;
    if oversized_page(bytes, Some(page)).is_some() {
        return None;
    }
    tiff::decoder::Decoder::new(shown_first(bytes, page)?).ok()
}

/// The color type of TIFF or BigTIFF `bytes` and its decoder; `None` for [`oversized_tiff`] images
/// too.
pub(crate) fn tiff(bytes: &[u8]) -> Option<(tiff::ColorType, ShownDecoder<'_>)> {
    let mut d = tiff_decoder(bytes)?;
    Some((d.colortype().ok()?, d))
}

/// Whether TIFF `bytes` stores the colors of the page that is shown as RGB, as YCbCr or in a palette
/// of RGB colors, by its PhotometricInterpretation (2, 6 or 3). That page is the one the decoder
/// opens ([`craft_image_codecs::tiff_default_page`]). Reads only the file's tags; no for other
/// images.
pub fn tiff_is_rgb(bytes: &[u8]) -> bool {
    matches!(shown_photometric(bytes), Some(2 | 3 | 6))
}

/// Whether TIFF `bytes` stores the colors of the page that is shown as ICCLab, the Lab encoding
/// whose a and b are not signed (PhotometricInterpretation 9). Reads only the file's tags.
pub(crate) fn tiff_is_icc_lab(bytes: &[u8]) -> bool {
    shown_photometric(bytes) == Some(9)
}

/// The PhotometricInterpretation of the page TIFF `bytes` are shown as; `None` for other bytes.
fn shown_photometric(bytes: &[u8]) -> Option<u16> {
    let value = ShownEntries::new(bytes)?.first_uint(bytes, 262)?;
    u16::try_from(value).ok()
}

/// The ColorSpace tag in the Exif directory of the page TIFF or BigTIFF `bytes` are shown as. `None` for
/// other bytes, when the page has no such directory, or one that is cut short or lacks the tag, and when
/// the tag has more than one value or one of another field type. Reads only the file's tags.
pub(crate) fn tiff_exif_color_space(bytes: &[u8]) -> Option<u16> {
    let only = |directory: &ShownEntries<'_>, tag, types: &[u16]| {
        let entry = directory.iter().find(|e| e.tag == tag)?;
        (entry.count == 1 && types.contains(&entry.ty)).then(|| directory.first_uint(bytes, tag))?
    };
    let directory = ShownEntries::new(bytes)?;
    // LONG, IFD, and in a BigTIFF LONG8 and IFD8.
    let pointers: &[u16] = if directory.word() == 8 { &[4, 13, 16, 18] } else { &[4, 13] };
    let exif = only(&directory, 34665, pointers)?;
    // SHORT and LONG.
    let value = only(&ShownEntries::at(bytes, usize::try_from(exif).ok()?)?, 40961, &[3, 4])?;
    u16::try_from(value).ok()
}

/// How many channels of the image TIFF or BigTIFF `bytes` are shown as its readers leave out: the
/// samples of a pixel that are neither its color nor the alpha the image is shown with, such as a
/// spot color or a second alpha. 0 for other images. Reads only its tags.
pub fn tiff_channels_left_out(bytes: &[u8]) -> usize {
    use tiff::tags::Tag;
    let Some(mut d) = tiff_decoder(bytes) else { return 0 };
    let mut value = |tag| d.find_tag_unsigned::<u16>(tag).ok().flatten();
    let color = match value(Tag::PhotometricInterpretation) {
        Some(0 | 1) => 1,
        Some(2 | 8 | 9) => 3,
        Some(5) => 4,
        // A palette or YCbCr image with a sample left out isn't read at all.
        _ => return 0,
    };
    let extra = usize::from(value(Tag::SamplesPerPixel).unwrap_or(1)).saturating_sub(color);
    let extras = extra_samples(&mut d);
    let alpha = if extras.is_empty() {
        // One more sample than the color is alpha without a tag that says so, except in a gray
        // image [`extra_samples_tiff_image`] reads: one it takes, within the allowance.
        let read_opaque = |mut t: ExtraTiff<'_>| {
            t.alpha.is_none() && bytes_held(&mut t.d, t.n, t.samples, t.bits, 4).is_some_and(|held| held <= crate::raster_allowance(bytes))
        };
        extra == 1 && !extra_tiff(bytes).is_some_and(read_opaque)
    } else {
        named_extra_alpha(&extras).is_some_and(|(at, _)| at < extra)
    };
    extra - usize::from(alpha)
}

/// The Orientation tag of the image TIFF or BigTIFF `bytes` are shown as, of any unsigned type;
/// `None` for other images and files without one. Reads only its header, for any color type.
pub fn tiff_orientation(bytes: &[u8]) -> Option<u16> {
    tiff_decoder(bytes)?.find_tag_unsigned::<u16>(tiff::tags::Tag::Orientation).ok().flatten()
}

/// The EXIF orientation of encoded image `bytes` when it turns or flips the pixels; `None` when
/// it leaves them as stored, or the image has none. A TIFF the image decoder can't open (one with
/// extra samples) has its Orientation tag read by [`tiff_orientation`]. Reads only
/// the image's header and metadata; `None` for an [`oversized_tiff`], which no decoder opens.
pub fn exif_orientation(bytes: &[u8]) -> Option<image::metadata::Orientation> {
    use image::ImageDecoder as _;
    use image::metadata::Orientation;
    let reader = image_reader(bytes)?;
    let decoded = || reader.into_decoder().ok()?.orientation().ok();
    let tagged = || tiff_orientation(bytes).and_then(|v| Orientation::from_exif(u8::try_from(v).ok()?));
    decoded().or_else(tagged).filter(|o| *o != Orientation::NoTransforms)
}

/// TIFF bytes as a reader sees them with some of them replaced. Each patch replaces one to four
/// bytes at its offset. Patches are in order of offset without overlaps. The file is not copied.
/// Without patches, any file as it is.
pub struct Patched<'a> {
    bytes: Cursor<&'a [u8]>,
    patches: Vec<(usize, Vec<u8>)>,
}

impl Patched<'_> {
    /// The offset the next byte is read at.
    fn at(&self) -> usize {
        usize::try_from(self.bytes.position()).unwrap_or(usize::MAX)
    }

    /// Puts the patches in `got`, the bytes the file has from offset `start`.
    fn patch(&self, start: usize, got: &mut [u8]) {
        let end = start.saturating_add(got.len());
        // The patches are in order and apart, and each is at most four bytes long.
        let first = self.patches.partition_point(|(at, _)| at.saturating_add(4) <= start);
        for (at, with) in self.patches.get(first..).unwrap_or_default().iter().take_while(|(at, _)| *at < end) {
            for (k, &b) in with.iter().enumerate() {
                if let Some(slot) = at.checked_add(k).and_then(|i| i.checked_sub(start)).and_then(|i| got.get_mut(i)) {
                    *slot = b;
                }
            }
        }
    }
}

impl std::io::Read for Patched<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let start = self.at();
        let read = std::io::Read::read(&mut self.bytes, buf)?;
        self.patch(start, buf.get_mut(..read).unwrap_or_default());
        Ok(read)
    }

    /// Reserves the bytes that are left and no more, as a cursor does.
    fn read_to_end(&mut self, buf: &mut Vec<u8>) -> std::io::Result<usize> {
        let (start, held) = (self.at(), buf.len());
        let read = std::io::Read::read_to_end(&mut self.bytes, buf)?;
        self.patch(start, buf.get_mut(held..).unwrap_or_default());
        Ok(read)
    }
}

impl std::io::BufRead for Patched<'_> {
    /// The bytes up to the next patch, or those of the patch the next byte is in.
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        let start = self.at();
        let rest = std::io::BufRead::fill_buf(&mut self.bytes)?;
        let next = self.patches.iter().find(|(at, with)| at.saturating_add(with.len()) > start);
        Ok(match next {
            Some((at, with)) if *at <= start => {
                let left = with.get(start - at..).unwrap_or_default();
                left.get(..rest.len()).unwrap_or(left)
            }
            Some((at, _)) => rest.get(..at - start).unwrap_or(rest),
            None => rest,
        })
    }

    fn consume(&mut self, amount: usize) {
        std::io::BufRead::consume(&mut self.bytes, amount);
    }
}

impl std::io::Seek for Patched<'_> {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        std::io::Seek::seek(&mut self.bytes, to)
    }
}

/// TIFF or BigTIFF `bytes` read with `page`, the image [`shown_page`] gives for them, first. The
/// header's first directory offset is replaced with that image's directory offset. Returns `None`
/// for other formats.
fn shown_first(bytes: &[u8], page: ShownPage) -> Option<Patched<'_>> {
    let big = match bytes.get(..4) {
        Some(b"II*\0" | b"MM\0*") => false,
        Some(b"II+\0" | b"MM\0+") => true,
        _ => return None,
    };
    let le = bytes.starts_with(b"II");
    let patches = if big {
        let ifd = page.ifd as u64;
        let offset = if le { ifd.to_le_bytes() } else { ifd.to_be_bytes() };
        vec![(8, offset[..4].to_vec()), (12, offset[4..].to_vec())]
    } else {
        let ifd = u32::try_from(page.ifd).ok()?;
        let offset = if le { ifd.to_le_bytes() } else { ifd.to_be_bytes() };
        vec![(4, offset.to_vec())]
    };
    Some(Patched { bytes: Cursor::new(bytes), patches })
}

/// Encoded image `bytes` for a decoder. TIFF and BigTIFF files are read with the shown image
/// first. Other formats and TIFF files whose directory can't be read are given as they are.
/// Returns `None` for an [`oversized_tiff`].
pub fn shown_image(bytes: &[u8]) -> Option<Patched<'_>> {
    let page = shown_page(bytes);
    if oversized_page(bytes, page).is_some() {
        return None;
    }
    Some(page.and_then(|page| shown_first(bytes, page)).unwrap_or(Patched { bytes: Cursor::new(bytes), patches: Vec::new() }))
}

/// TIFF `bytes` read as [`shown_first`] reads them, with the PhotometricInterpretation (tag 262)
/// of the image they are shown as set to 1 (black is zero) in each of its entries that holds one SHORT or LONG
/// value. The decoder gives every sample of a grayscale image's pixels, in the order the file
/// stores them, where it gives a CMYK image's inks and at most the first extra sample, and doesn't
/// read a white-is-zero image with extra samples. `None` for bytes that aren't a TIFF or a BigTIFF
/// and when that image has no such entry.
fn as_black_is_zero(bytes: &[u8]) -> Option<Patched<'_>> {
    let entries = ShownEntries::new(bytes)?;
    let mut patched = shown_first(bytes, shown_page(bytes)?)?;
    let header = patched.patches.len();
    for entry in entries.iter().filter(|entry| entry.tag == 262 && matches!(entry.ty, 3 | 4) && entry.count == 1) {
        let Some(one) = entries.one(&entry) else { continue };
        patched.patches.push((entry.value_at, one.to_vec()));
    }
    (patched.patches.len() > header).then_some(patched)
}

/// TIFF or BigTIFF `bytes` with the Orientation (tag 274) of the image they are shown as set to 1
/// and every other byte as it was. `None` when that image has none from 2 to 8, and for other bytes.
pub(crate) fn tiff_without_orientation(bytes: &[u8]) -> Option<Vec<u8>> {
    let entries = ShownEntries::new(bytes)?;
    let mut out = None;
    for entry in entries.iter().filter(|entry| entry.tag == 274 && entry.count == 1) {
        let Some(one) = entries.one(&entry) else { continue };
        let value = entry.value_at..entry.value_at + one.len();
        if bytes.get(value.clone()).is_some_and(|v| (2..=8).contains(&uint(v, entries.le))) {
            out.get_or_insert_with(|| bytes.to_vec()).get_mut(value)?.copy_from_slice(one);
        }
    }
    out
}

/// The ExtraSamples values of the image `d` reads, one for each sample after its color, in order:
/// 0 not alpha, 1 associated alpha, 2 unassociated alpha. Empty without the tag.
fn extra_samples(d: &mut ShownDecoder<'_>) -> Vec<u16> {
    d.find_tag_unsigned_vec::<u16>(tiff::tags::Tag::ExtraSamples).ok().flatten().unwrap_or_default()
}

/// The first extra sample named as alpha: its offset after the colorants and whether it is associated.
fn named_extra_alpha(extras: &[u16]) -> Option<(usize, bool)> {
    extras.iter().enumerate().find(|&(_, &sample)| matches!(sample, 1 | 2)).map(|(i, &sample)| (i, sample == 1))
}

/// Return the sample depth of a CMYK TIFF from its tags. For 32-bit and 64-bit files, require
/// unsigned inks, no alpha among the available samples, and sample counts and metadata within
/// the limits. [`tiff_source`] reads these deeper inks at 16 bits.
fn cmyk_bits(bytes: &[u8], d: &mut ShownDecoder<'_>) -> Option<u8> {
    use tiff::tags::{Tag, Type};
    if let Ok(tiff::ColorType::CMYK(bits @ (8 | 16))) = d.colortype() {
        return Some(bits);
    }
    if d.find_tag_unsigned::<u16>(Tag::PhotometricInterpretation).ok()? != Some(5) {
        return None;
    }
    let all = usize::from(d.find_tag_unsigned::<u16>(Tag::SamplesPerPixel).ok()??);
    if !(4..=MAX_EXTRA_SAMPLES_PIXEL).contains(&all) {
        return None;
    }
    let depths = d.find_tag_unsigned_vec::<u8>(Tag::BitsPerSample).ok()??;
    let bits = *depths.first().filter(|bits| matches!(bits, 32 | 64))?;
    let unsigned = d.find_tag_unsigned_vec::<u16>(Tag::SampleFormat).ok()?.is_none_or(|format| format.iter().all(|&f| f == 1));
    let extras = extra_samples(d);
    let extra_count = all - 4;
    let alpha = named_extra_alpha(&extras[..extras.len().min(extra_count)]).is_some();
    let inks = if extra_count > 0 && !extras.is_empty() && !planar(d) {
        // The codec reads all samples together and takes the first four as inks. It rewrites
        // the photometric tag for that read and only supports a single SHORT or LONG value there.
        let photometric = d.image_ifd().find_entry(Tag::PhotometricInterpretation)?;
        photometric.count() == 1 && matches!(photometric.field_type(), Type::SHORT | Type::LONG)
    } else {
        // The codec uses the original color type here, which needs four samples left as inks.
        extra_count == extras.len()
    };
    let metadata_fits = || shown_page(bytes).is_some_and(|page| !oversized_tiff_metadata(bytes, page.ifd));
    (inks && unsigned && !alpha && metadata_fits()).then_some(bits)
}

/// Open a TIFF with a known color type, with a palette, or with deep CMYK inks recognized from its
/// tags.
fn tiff_with_color(bytes: &[u8]) -> Option<ShownDecoder<'_>> {
    let mut d = tiff_decoder(bytes)?;
    let palette = |d: &mut ShownDecoder<'_>| d.find_tag_unsigned::<u16>(tiff::tags::Tag::PhotometricInterpretation).ok().flatten() == Some(3);
    (d.colortype().is_ok() || palette(&mut d) || cmyk_bits(bytes, &mut d).is_some()).then_some(d)
}

/// Legacy files can have more samples than the decoder will recognize as a CMYK color type.
fn has_legacy_cmyk_samples(d: &mut ShownDecoder<'_>, extras: &[u16]) -> bool {
    d.find_tag_unsigned::<u16>(tiff::tags::Tag::SamplesPerPixel)
        .ok()
        .flatten()
        .and_then(|all| usize::from(all).checked_sub(extras.len()))
        .is_some_and(|uncounted| uncounted > 5)
}

/// Most samples a pixel of a TIFF is read with, its color and extra samples included, as the
/// file's SamplesPerPixel counts them: VectorCraft's own limit.
const MAX_EXTRA_SAMPLES_PIXEL: usize = 64;

/// The bytes a pixel of the 8-bit inks and the alpha that [`extra_samples_tiff_inks`] makes.
const INKS_AND_ALPHA: u64 = 5;

/// The bytes of the row the decoder of the TIFF `d` reads takes before it reads each strip or tile
/// of a file that stores a pixel's samples together and has more of them (its SamplesPerPixel)
/// than the decoder gives: one row of the strip or tile, every sample of each pixel. 0 for other
/// files. `None` when the file has more than [`MAX_EXTRA_SAMPLES_PIXEL`] samples a pixel, when its
/// samples aren't unsigned integers (a SampleFormat other than 1, which the readers don't take, and
/// which the floating-point predictor needs) and when its color type isn't read. Reads only the
/// file's tags.
fn row_buffer<R: std::io::Read + std::io::Seek>(d: &mut tiff::decoder::Decoder<R>) -> Option<u64> {
    use tiff::tags::Tag;
    let kind = d.colortype().ok()?;
    let all = d.find_tag_unsigned::<u16>(Tag::SamplesPerPixel).ok()?.unwrap_or(1);
    if usize::from(all) > MAX_EXTRA_SAMPLES_PIXEL {
        return None;
    }
    if d.find_tag_unsigned_vec::<u16>(Tag::SampleFormat).ok()?.is_some_and(|f| f.iter().any(|&f| f != 1)) {
        return None;
    }
    if all <= kind.num_samples() || planar(d) {
        return Some(0);
    }
    // A strip is as wide as the image, a tile as its TileWidth.
    let width = match d.get_chunk_type() {
        tiff::decoder::ChunkType::Tile => d.find_tag_unsigned::<u32>(Tag::TileWidth).ok()??,
        tiff::decoder::ChunkType::Strip => d.dimensions().ok()?.0,
    };
    u64::from(width).checked_mul(u64::from(all))?.checked_mul(u64::from(kind.bit_depth().div_ceil(8)))
}

/// `d`, the decoder of a TIFF of `file` bytes, set to decode `n` pixels of `per` samples of `bits`
/// bits each into RGBA. `None` when the file has more than [`MAX_EXTRA_SAMPLES_PIXEL`] samples a
/// pixel, when its samples aren't unsigned integers (a SampleFormat other than 1), and when the
/// decoded samples, the copy that puts a planar file's samples pixel by pixel, the row the decoder
/// reads each strip or tile into ([`row_buffer`]) and the RGBA pixels together take more than
/// [`crate::MAX_RASTER_ALLOC`]. The decoder may then decode no more than those samples, and read no
/// strip or tile of more compressed bytes than the file holds (nor more than its own limit of
/// 128 MiB).
#[cfg(test)]
fn with_room<R: std::io::Read + std::io::Seek>(
    d: tiff::decoder::Decoder<R>,
    file: usize,
    n: usize,
    per: usize,
    bits: u8,
) -> Option<tiff::decoder::Decoder<R>> {
    with_output_room(d, file, n, per, bits, 4, crate::MAX_RASTER_ALLOC)
}

/// The bytes reading `n` pixels of `per` samples of `bits` bits from the TIFF `d` reads holds at
/// once: the decoded samples, the copy that puts a planar file's samples pixel by pixel, the row the
/// decoder reads each strip or tile into ([`row_buffer`]), and `output` bytes a pixel made of them.
/// `None` for a file that isn't read: one [`row_buffer`] gives `None` for, or one of more than
/// [`MAX_EXTRA_SAMPLES_PIXEL`] samples a pixel.
fn bytes_held<R: std::io::Read + std::io::Seek>(d: &mut tiff::decoder::Decoder<R>, n: usize, per: usize, bits: u8, output: u64) -> Option<u64> {
    if per > MAX_EXTRA_SAMPLES_PIXEL {
        return None;
    }
    let row = row_buffer(d)?;
    let n = u64::try_from(n).ok()?;
    let copies = if per > 1 && planar(d) { 2 } else { 1 };
    let samples = n.checked_mul(per as u64)?.checked_mul(u64::from(bits.div_ceil(8)))?.checked_mul(copies)?;
    samples.checked_add(n.checked_mul(output)?)?.checked_add(row)
}

/// Reserve room, `most` bytes at most, for decoded samples and either RGBA (four bytes) or inks
/// plus alpha (five).
fn with_output_room<R: std::io::Read + std::io::Seek>(
    mut d: tiff::decoder::Decoder<R>,
    file: usize,
    n: usize,
    per: usize,
    bits: u8,
    output: u64,
    most: u64,
) -> Option<tiff::decoder::Decoder<R>> {
    if bytes_held(&mut d, n, per, bits, output)? > most {
        return None;
    }
    let mut limits = tiff::decoder::Limits::default();
    limits.decoding_buffer_size = n.checked_mul(per)?.checked_mul(usize::from(bits.div_ceil(8)))?;
    limits.intermediate_buffer_size = limits.intermediate_buffer_size.min(file);
    Some(d.with_limits(limits))
}

/// Does the TIFF `d` reads store one plane per channel (PlanarConfiguration 2)?
fn planar<R: std::io::Read + std::io::Seek>(d: &mut tiff::decoder::Decoder<R>) -> bool {
    d.find_tag_unsigned::<u16>(tiff::tags::Tag::PlanarConfiguration).ok().flatten().is_some_and(|p| p != 1)
}

/// The samples of the `n` pixels of the 8-bit gray image the TIFF `d` reads. `None` when they don't
/// decode to that many samples, and for the files [`read_samples_at_depth`] refuses before any
/// decoding. An error when there isn't enough memory for them.
pub(crate) fn gray_samples(d: &mut ShownDecoder<'_>, n: usize) -> Option<Result<Vec<u8>, TooLarge>> {
    match read_samples_at_depth(d, n, 1)? {
        Ok(Samples::Eight(v)) => Some(Ok(v)),
        Ok(Samples::Sixteen(_)) => None,
        Err(e) => Some(Err(e)),
    }
}

/// Samples of an image, pixel by pixel, at the depth its file stores them.
#[derive(Clone, Debug, PartialEq)]
enum Samples {
    Eight(Vec<u8>),
    Sixteen(Vec<u16>),
}

impl Samples {
    fn as_slice(&self) -> SampleSlice<'_> {
        match self {
            Self::Eight(v) => SampleSlice::Eight(v),
            Self::Sixteen(v) => SampleSlice::Sixteen(v),
        }
    }
}

/// [`Samples`], borrowed.
#[derive(Clone, Copy, Debug)]
enum SampleSlice<'a> {
    Eight(&'a [u8]),
    Sixteen(&'a [u16]),
}

/// The samples of the `n` pixels of the TIFF `d` reads, `per` to a pixel (the number its color
/// type has), pixel by pixel, at the 8 or 16 bits the file has, whether it stores each pixel's
/// samples together or one plane per channel. `None` when they don't decode to that many samples,
/// and, before any decoding, for samples of more than the decoder's limit (256 MiB), files with
/// more than [`MAX_EXTRA_SAMPLES_PIXEL`] samples a pixel, files whose samples aren't unsigned
/// integers (a SampleFormat other than 1) and ones whose samples with the row the decoder reads each
/// strip or tile into ([`row_buffer`]) take more than [`crate::MAX_RASTER_ALLOC`] or
/// [`crate::max_raster_alloc`]. An error when there isn't enough memory for them.
fn read_samples_at_depth<R: std::io::Read + std::io::Seek>(
    d: &mut tiff::decoder::Decoder<R>,
    n: usize,
    per: usize,
) -> Option<Result<Samples, TooLarge>> {
    // Checked from the tags, before anything is decoded.
    depth_buffers(d, n, per)?;
    decode_samples(d, n, per)
}

/// The bytes of the samples [`read_samples_at_depth`] decodes and of the decoder's row beside them
/// ([`row_buffer`]); `None` for the files it refuses before any decoding. Reads only the file's tags.
fn depth_buffers<R: std::io::Read + std::io::Seek>(d: &mut tiff::decoder::Decoder<R>, n: usize, per: usize) -> Option<(u64, u64)> {
    let row = row_buffer(d)?;
    let bytes = u64::from(d.colortype().ok()?.bit_depth().div_ceil(8));
    let need = u64::try_from(n).ok()?.checked_mul(u64::try_from(per).ok()?)?.checked_mul(bytes)?;
    let decoded = u64::try_from(tiff::decoder::Limits::default().decoding_buffer_size).ok()?;
    let most = crate::MAX_RASTER_ALLOC.min(crate::max_raster_alloc());
    (need <= decoded && need.checked_add(row)? <= most).then_some((need, row))
}

/// [`read_samples_at_depth`] without its checks, for a decoder that [`with_output_room`] made. Its tags
/// can't be read once its limits are set: the decoder holds a tag's values to its decoding limit.
fn decode_samples<R: std::io::Read + std::io::Seek>(d: &mut tiff::decoder::Decoder<R>, n: usize, per: usize) -> Option<Result<Samples, TooLarge>> {
    use tiff::decoder::{DecodingResult, DecodingSampleType};
    let layout = d.image_buffer_layout().ok()?;
    let len = n.checked_mul(per)?;
    let sample_bytes = match layout.sample_type? {
        DecodingSampleType::U8 => 1,
        DecodingSampleType::U16 => 2,
        _ => return None,
    };
    if Some(layout.complete_len) != len.checked_mul(sample_bytes) {
        return None;
    }
    // The decoder reads into this buffer: one it makes itself ends the app without the memory.
    let buf = if sample_bytes == 1 { zeroed(len).map(DecodingResult::U8) } else { zeroed(len).map(DecodingResult::U16) };
    let mut buf = match buf {
        Ok(buf) => buf,
        Err(e) => return Some(Err(e)),
    };
    d.read_image_bytes(buf.as_buffer(0).as_bytes_mut()).ok()?;
    match buf {
        DecodingResult::U8(v) => chunky(v, layout.planes, n, per).map(|v| v.map(Samples::Eight)),
        DecodingResult::U16(v) => chunky(v, layout.planes, n, per).map(|v| v.map(Samples::Sixteen)),
        _ => None,
    }
}

/// `data`, the samples of `n` pixels, `per` to a pixel, stored in `planes` planes, as the samples
/// pixel by pixel; `None` when it doesn't hold that many samples or a plane per sample. The copy
/// of a planar file's samples is allocated once, at its length; an error when there isn't enough
/// memory for it.
fn chunky<T: Copy>(data: Vec<T>, planes: usize, n: usize, per: usize) -> Option<Result<Vec<T>, TooLarge>> {
    if Some(data.len()) != n.checked_mul(per) {
        return None;
    }
    if planes <= 1 {
        return Some(Ok(data));
    }
    if planes != per {
        return None;
    }
    let mut out = match reserved(data.len()) {
        Ok(out) => out,
        Err(e) => return Some(Err(e)),
    };
    let planes: Vec<&[T]> = data.chunks_exact(n).collect();
    for i in 0..n {
        for p in &planes {
            out.push(*p.get(i)?);
        }
    }
    Some(Ok(out))
}

/// The color space an ICC profile's header names (bytes 16 to 19, such as `RGB `, `GRAY` or
/// `CMYK`); `None` when `icc` is shorter than a header.
pub fn icc_color_space(icc: &[u8]) -> Option<[u8; 4]> {
    if icc.len() < 128 {
        return None;
    }
    icc.get(16..20)?.try_into().ok()
}

/// The most bytes an ICC profile carried by an image is written or read with (16 MiB).
pub const MAX_ICC: usize = 16 << 20;

/// Is `icc` a profile an image of color space `space` (`GRAY`, `RGB ` or `CMYK`) can be tagged
/// with: at most [`MAX_ICC`] bytes, the size its header declares, the `acsp` signature, an input,
/// display, output or color space profile of `space` colors, and a tag table whose tags lie
/// within it?
pub fn valid_icc(icc: &[u8], space: [u8; 4]) -> bool {
    let be = |at: usize| icc.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let fits = |at: u32, len: u32| u64::from(at) + u64::from(len) <= icc.len() as u64;
    if icc.len() > MAX_ICC || be(0).and_then(|n| usize::try_from(n).ok()) != Some(icc.len()) {
        return false;
    }
    let class = icc.get(12..16);
    if icc.get(36..40) != Some(b"acsp".as_slice())
        || icc.get(16..20) != Some(space.as_slice())
        || ![b"scnr", b"mntr", b"prtr", b"spac"].iter().any(|c| class == Some(c.as_slice()))
    {
        return false;
    }
    let Some(count) = be(128) else { return false };
    if !fits(132, count.saturating_mul(12)) {
        return false;
    }
    (0..count as usize).all(|i| {
        let at = 132 + i * 12;
        matches!((be(at + 4), be(at + 8)), (Some(offset), Some(len)) if fits(offset, len))
    })
}

/// The most bytes of an ICC profile a TIFF's tag 34675 is read with (16 MiB).
const MAX_TIFF_ICC: u64 = MAX_ICC as u64;

/// The ICC profile of TIFF tag 34675 (ICCProfile, of type UNDEFINED or BYTE) of the image `d`
/// reads, as its bytes; `None` without one and for one over [`MAX_TIFF_ICC`] bytes.
fn tiff_icc(d: &mut ShownDecoder<'_>) -> Option<Vec<u8>> {
    use tiff::tags::{Tag, Type, ValueBuffer};
    tiff_icc_len(d)?;
    let mut ifd = d.image_ifd();
    let mut buf = ValueBuffer::empty(Type::UNDEFINED);
    ifd.find_tag_buf(Tag::IccProfile, &mut buf).ok()??;
    Some(buf.as_bytes().to_vec())
}

/// JPEG strip or tile storage of the image TIFF `bytes` are shown as: the largest decoded chunk's
/// bytes outside the decoder's limits, and its compressed bytes plus tables within the limits.
/// The declared chunk length is clamped to the file's length. When any chunk's JPEG (its
/// JPEGTables followed by the chunk) is progressive, or its first scan carries fewer components
/// than its frame, the decoder also holds two bytes a coefficient for each component of the whole
/// chunk, with sides rounded up to 32 (the largest MCU); those bytes are outside the limits too.
/// Returns `(0, 0)` for other compressions, and `None` when the JPEG headers can't be read within
/// the steps [`oversized_tiff`] allows.
pub fn tiff_jpeg_chunk_bytes(bytes: &[u8]) -> Option<(u64, u64)> {
    use tiff::decoder::ChunkType;
    use tiff::tags::Tag;
    let mut d = tiff_decoder(bytes)?;
    let (compression, compressed) = tiff_chunk_bytes(&mut d, bytes.len() as u64)?;
    if compression != 7 {
        return Some((0, 0));
    }
    let (w, h) = d.chunk_dimensions();
    let samples = if planar(&mut d) { 1 } else { d.find_tag_unsigned::<u64>(Tag::SamplesPerPixel).ok()?.unwrap_or(1) };
    let chunk_type = d.get_chunk_type();
    // A strip may declare more rows than the image has.
    let h = match chunk_type {
        ChunkType::Strip => h.min(d.dimensions().ok()?.1),
        ChunkType::Tile => h,
    };
    let tables = d.image_ifd().find_entry(Tag::JPEGTables).map_or(0, |entry| entry.count());
    // The decoder reads the JPEGTables without their first and last two bytes, followed by each
    // chunk after its first two bytes. The tables are read where the file holds them, without a
    // copy; tables of another field type, or that run past the end of the file, can't be read.
    let table_bytes = match last_entry(bytes, 347) {
        None => &[][..],
        Some((1 | 7, count, at)) => bytes.get(at..at.checked_add(usize::try_from(count).ok()?)?)?,
        Some(_) => return None,
    };
    let table_part = table_bytes.get(2..table_bytes.len().saturating_sub(2)).unwrap_or_default();
    let offsets = d.get_tag_u64_vec(match chunk_type {
        ChunkType::Strip => Tag::StripOffsets,
        ChunkType::Tile => Tag::TileOffsets,
    });
    let offsets = offsets.ok()?;
    let mut left = header_steps(offsets.len() as u64);
    let mut components = None::<u8>;
    for at in offsets {
        let part = usize::try_from(at).ok().and_then(|at| bytes.get(at.checked_add(2)?..)).unwrap_or_default();
        if let Some(n) = jpeg_coefficient_components([table_part, part], &mut left)? {
            components = Some(components.map_or(n, |c| c.max(n)));
        }
    }
    let decoded = u64::from(w).checked_mul(u64::from(h))?.checked_mul(samples)?;
    let pad = |n: u32| u64::from(n).div_ceil(32) * 32;
    let coefficients = match components {
        Some(n) => (pad(w) * pad(h)).checked_mul(2 * u64::from(n).max(samples))?,
        None => 0,
    };
    Some((decoded.checked_add(coefficients)?, compressed.checked_add(tables)?))
}

/// The frame's component count when the JPEG decoder keeps coefficients for the whole image: a
/// progressive frame, or a sequential one whose first scan carries fewer components than the
/// frame. `Some(None)` for an interleaved sequential frame and for headers without a frame and a
/// scan. The JPEG is the bytes after its start-of-image marker, `parts[0]` followed by `parts[1]`,
/// read as [`jpeg_frames`] reads them; `None` when no steps are `left`.
fn jpeg_coefficient_components(parts: [&[u8]; 2], left: &mut u64) -> Option<Option<u8>> {
    let byte = |i: usize| match i.checked_sub(parts[0].len()) {
        None => parts[0].get(i).copied(),
        Some(j) => parts[1].get(j).copied(),
    };
    let u16_at = |i: usize| Some(u16::from_be_bytes([byte(i)?, byte(i.checked_add(1)?)?]));
    let mut p = 0usize;
    // The frame's components, and whether it is progressive.
    let mut frame = None::<(u8, bool)>;
    loop {
        if !step(left) {
            return None;
        }
        let Some(b) = byte(p) else { return Some(None) };
        p += 1;
        if b != 0xFF {
            continue;
        }
        while matches!(byte(p), Some(0xFF | 0)) {
            p += 1;
            if !step(left) {
                return None;
            }
        }
        let Some(marker) = byte(p) else { return Some(None) };
        p += 1;
        if marker == 0xD9 {
            return Some(None);
        }
        if marker == 0xDA {
            // Length (2 bytes), then the number of components in the scan.
            let (Some((components, progressive)), Some(scan)) = (frame, byte(p.saturating_add(2))) else { return Some(None) };
            return Some((progressive || scan < components).then_some(components));
        }
        let Some(len) = u16_at(p) else { return Some(None) };
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
            && let Some(components) = byte(p.saturating_add(7))
        {
            frame = Some((components, matches!(marker, 0xC2 | 0xC6 | 0xCA | 0xCE)));
        }
        if len < 2 {
            return Some(None);
        }
        p = p.saturating_add(usize::from(len));
    }
}

/// The largest declared strip or tile length of the image TIFF `bytes` are shown as when it is
/// uncompressed, clamped to the file's length; zero for other compressions. Compression 1 and an
/// absent tag are uncompressed. `tiff` checks this length against its intermediate limit even
/// though it streams these bytes into its output without allocating a chunk buffer.
pub fn tiff_uncompressed_chunk_bytes(bytes: &[u8]) -> Option<u64> {
    let (compression, largest) = tiff_chunk_bytes(&mut tiff_decoder(bytes)?, bytes.len() as u64)?;
    Some(if compression == 1 { largest } else { 0 })
}

/// The compression and largest declared chunk length, at most `file_len`, of the image `d` reads.
fn tiff_chunk_bytes(d: &mut ShownDecoder<'_>, file_len: u64) -> Option<(u16, u64)> {
    use tiff::decoder::ChunkType;
    use tiff::tags::Tag;
    let compression = d.find_tag_unsigned::<u16>(Tag::Compression).ok()?.unwrap_or(1);
    let tag = match d.get_chunk_type() {
        ChunkType::Strip => Tag::StripByteCounts,
        ChunkType::Tile => Tag::TileByteCounts,
    };
    Some((compression, d.get_tag_u64_vec(tag).ok()?.into_iter().max()?.min(file_len)))
}

/// The ICC profile tag (34675) of the image TIFF `bytes` are shown as (the first with a size that
/// is not a reduced copy or a mask, or the first directory's when there is none), when it has a
/// known color type, a palette or recognized deep CMYK inks.
/// Returns `None` if the tag can't be read or exceeds [`MAX_TIFF_ICC`] bytes.
pub fn tiff_icc_profile(bytes: &[u8]) -> Option<Vec<u8>> {
    tiff_icc(&mut tiff_with_color(bytes)?)
}

/// Whether the image TIFF `bytes` are shown as declares an ICC profile tag, even if its value cannot
/// be read.
pub fn tiff_has_icc_tag(bytes: &[u8]) -> bool {
    // The decoder drops entries with an unknown field type. Read the tag IDs directly.
    ShownEntries::new(bytes).is_some_and(|entries| entries.iter().any(|entry| entry.tag == 34675))
}

/// The byte length of a supported ICC tag, without reading its payload.
fn tiff_icc_len(d: &mut ShownDecoder<'_>) -> Option<u64> {
    use tiff::tags::{Tag, Type};
    let ifd = d.image_ifd();
    let entry = ifd.find_entry(Tag::IccProfile)?;
    (matches!(entry.field_type(), Type::UNDEFINED | Type::BYTE) && (1..=MAX_TIFF_ICC).contains(&entry.count())).then_some(entry.count())
}

/// The length of the ICC profile tag in the TIFFs accepted by [`tiff_icc_profile`].
/// Reads the tag's type and count without reading its value. Returns `None` for absent or
/// unsupported tags and profiles over [`MAX_TIFF_ICC`] bytes.
pub fn tiff_icc_profile_len(bytes: &[u8]) -> Option<u64> {
    tiff_icc_len(&mut tiff_with_color(bytes)?)
}

/// [`tiff_icc_profile_len`] when the profile's bytes lie within the file: held in the entry
/// itself (four bytes or fewer, eight in a BigTIFF), or at an offset where all of them can be read.
/// The decoder uses the last ICCProfile entry of the image's directory, so its offset is read from
/// that entry.
/// `None` for a profile that [`tiff_icc_profile_len`] does not give and for one that runs past
/// the end of the file.
pub fn tiff_icc_profile_stored_len(bytes: &[u8]) -> Option<u64> {
    let len = tiff_icc_profile_len(bytes)?;
    let (_, _, at) = last_entry(bytes, 34675)?;
    (u64::try_from(at).ok()?.checked_add(len)? <= bytes.len() as u64).then_some(len)
}

/// The TIFF tags besides Photoshop's whose values are copied when a page opens in bands: the ICC
/// profile, the XMP packet, and the description, make, model, software, date, artist and copyright.
const COPIED_TAGS: [u16; 9] = [34675, 700, 270, 271, 272, 305, 306, 315, 33432];

/// Bytes of the ICC, XMP, text, layer and resource payloads copied when the default TIFF page opens in
/// bands. Reads the tag entries without copying their values. The values of the Exif and GPS
/// directories are not counted.
pub fn tiff_band_metadata_bytes(bytes: &[u8]) -> Option<u64> {
    let page = craft_image_codecs::tiff_default_page(bytes).ok()?;
    let entries = ShownEntries::at(bytes, usize::try_from(page.ifd_offset).ok()?)?;
    let size = |tag| entries.byte_tag_len(bytes, tag);
    let (resources, layers) = if page.index == 0 {
        let (resources, layers) = craft_image_codecs::tiff_photoshop_tags(bytes);
        (resources.map_or(0, |b| b.len() as u64), layers.map_or(0, |b| b.len() as u64))
    } else {
        (size(34377), size(37724))
    };
    Some(COPIED_TAGS.into_iter().map(size).fold(resources.saturating_add(layers), u64::saturating_add))
}

/// The entries of the directory of the image a TIFF or BigTIFF is shown as ([`shown_page`]).
struct ShownEntries<'a> {
    /// The offset of the first entry.
    first: usize,
    /// All the entries, `len` bytes each.
    raw: &'a [u8],
    len: usize,
    /// Whether the file's numbers have their low byte first.
    le: bool,
}

/// One entry of a directory ([`ShownEntries`]).
struct TiffEntry {
    tag: u16,
    /// The field type of its values.
    ty: u16,
    /// How many values it has.
    count: u64,
    /// The offset of its last word, which holds the values that fit in it.
    value_at: usize,
    /// That word read as an offset, where the values that don't fit in it are.
    points_to: u64,
}

impl<'a> ShownEntries<'a> {
    /// `None` for bytes that aren't a TIFF or a BigTIFF, and for a directory cut off by the end of
    /// the file.
    fn new(bytes: &'a [u8]) -> Option<Self> {
        Self::at(bytes, shown_page(bytes)?.ifd)
    }

    fn at(bytes: &'a [u8], ifd: usize) -> Option<Self> {
        // A BigTIFF counts and points with 8 bytes where a TIFF uses 2 and 4.
        let (count_len, len) = if crate::ppi::is_big_tiff(bytes) { (8, 20) } else { (2, 12) };
        let first = ifd.checked_add(count_len)?;
        let le = bytes.starts_with(b"II");
        let count = usize::try_from(uint(bytes.get(ifd..first)?, le)).ok()?;
        let raw = bytes.get(first..first.checked_add(count.checked_mul(len)?)?)?;
        Some(Self { first, raw, len, le })
    }

    /// Length of the first recognized entry for a byte tag, when its payload fits in the file.
    fn byte_tag_len(&self, bytes: &[u8], tag: u16) -> u64 {
        let Some(entry) = self.iter().find(|e| e.tag == tag && matches!(e.ty, 1..=13 | 16..=18)) else { return 0 };
        let at = if entry.count <= self.word() as u64 { entry.value_at as u64 } else { entry.points_to };
        if matches!(entry.ty, 1 | 2 | 6 | 7) && at.checked_add(entry.count).is_some_and(|end| end <= bytes.len() as u64) { entry.count } else { 0 }
    }

    /// The bytes of the number 1 as the value of `entry`, which sits in the entry in the file's byte
    /// order. `None` unless its values are BYTE, SHORT, LONG or, in a BigTIFF, LONG8.
    fn one(&self, entry: &TiffEntry) -> Option<&'static [u8]> {
        match (entry.ty, self.le) {
            (1, _) => Some(&[1]),
            (3, true) => Some(&[1, 0]),
            (3, false) => Some(&[0, 1]),
            (4, true) => Some(&[1, 0, 0, 0]),
            (4, false) => Some(&[0, 0, 0, 1]),
            (16, true) if self.word() == 8 => Some(&[1, 0, 0, 0, 0, 0, 0, 0]),
            (16, false) if self.word() == 8 => Some(&[0, 0, 0, 0, 0, 0, 0, 1]),
            _ => None,
        }
    }

    /// The first value of the first recognized entry for `tag`; `None` when it is not an unsigned
    /// integer or lies outside the file.
    fn first_uint(&self, bytes: &[u8], tag: u16) -> Option<u64> {
        let entry = self.iter().find(|e| e.tag == tag && matches!(e.ty, 1..=13 | 16..=18))?;
        let size = match entry.ty {
            1 => 1,
            3 => 2,
            4 | 13 => 4,
            16 | 18 => 8,
            _ => return None,
        };
        if entry.count == 0 {
            return None;
        }
        let fits = entry.count.checked_mul(size as u64).is_some_and(|len| len <= self.word() as u64);
        let at = if fits { entry.value_at } else { usize::try_from(entry.points_to).ok()? };
        Some(uint(bytes.get(at..at.checked_add(size)?)?, self.le))
    }

    /// How many bytes an entry's word has: 4 in a TIFF, 8 in a BigTIFF.
    fn word(&self) -> usize {
        (self.len - 4) / 2
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = TiffEntry> + '_ {
        let word = self.word();
        self.raw.chunks_exact(self.len).enumerate().map(move |(i, entry)| {
            let (head, words) = entry.split_at(4);
            let (count, value) = words.split_at(word);
            let (tag, ty) = head.split_at(2);
            TiffEntry {
                tag: uint(tag, self.le) as u16,
                ty: uint(ty, self.le) as u16,
                count: uint(count, self.le),
                value_at: self.first + i * self.len + 4 + word,
                points_to: uint(value, self.le),
            }
        })
    }
}

/// `bytes` (at most 8) as an unsigned number, the low byte first when `le`.
fn uint(bytes: &[u8], le: bool) -> u64 {
    let add = |v: u64, &b: &u8| (v << 8) | u64::from(b);
    if le { bytes.iter().rev().fold(0, add) } else { bytes.iter().fold(0, add) }
}

/// The last entry of `tag` whose field type the decoder knows, in the directory of the image TIFF
/// or BigTIFF `bytes` are shown as, which is the entry the decoder keeps: its field type, its number
/// of values, and where its values are (in the entry when they fit in its last word, otherwise where
/// that word points). `None` without one, and for bytes that aren't a TIFF.
fn last_entry(bytes: &[u8], tag: u16) -> Option<(u16, u64, usize)> {
    let entries = ShownEntries::new(bytes)?;
    // The bytes one value of each field type takes; 0 for types the decoder doesn't know.
    let width_of = |ty: u16| -> u64 {
        match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 | 16..=18 => 8,
            _ => 0,
        }
    };
    let entry = entries.iter().rfind(|entry| entry.tag == tag && width_of(entry.ty) > 0)?;
    let held = width_of(entry.ty).checked_mul(entry.count).is_some_and(|bytes| bytes <= entries.word() as u64);
    let at = if held { entry.value_at } else { usize::try_from(entry.points_to).ok()? };
    Some((entry.ty, entry.count, at))
}

/// The ICC profile of a JPEG, put together from all its numbered `ICC_PROFILE` APP2 segments;
/// `None` without one.
fn jpeg_icc(bytes: &[u8]) -> Option<Vec<u8>> {
    craft_image_codecs::jpeg_inks::jpeg_icc_profile(bytes)
}

#[cfg(test)]
const ICC_SEGMENT: &[u8; 12] = b"ICC_PROFILE\0";

/// JPEG `bytes` carrying `icc` in place of the ICC profile they carry, if any: every
/// `ICC_PROFILE` APP2 segment before the scan taken out, `icc` written as numbered APP2 segments
/// after the leading application segments, and the other segments and the scan as they are. `None`
/// for bytes whose segments before the scan can't be read, an empty `icc`, and one longer than 255
/// segments hold.
pub fn jpeg_with_icc(bytes: &[u8], icc: &[u8]) -> Option<Vec<u8>> {
    craft_image_codecs::jpeg_inks::jpeg_with_icc(bytes, icc)
}

/// JPEG `bytes` without the ICC profile they carry: every `ICC_PROFILE` APP2 segment before the
/// scan taken out, and the other segments and the scan as they are. `None` for bytes whose
/// segments before the scan can't be read.
pub fn jpeg_without_icc(bytes: &[u8]) -> Option<Vec<u8>> {
    craft_image_codecs::jpeg_inks::jpeg_without_icc(bytes)
}

/// `icc` when it is a profile of CMYK colors, which the samples of a CMYK image are in.
fn cmyk_icc(icc: Option<Vec<u8>>) -> Option<Vec<u8>> {
    icc.filter(|icc| icc_color_space(icc) == Some(*b"CMYK"))
}

/// The CMYK samples of a CMYK image at the depth its file stores them, and its ICC profile.
struct CmykSource {
    width: u32,
    height: u32,
    samples: Samples,
    icc: Option<Vec<u8>>,
}

/// Do the ICC, XMP, Photoshop and descriptive text tags in the directory at `ifd` of TIFF `bytes`
/// declare more than [`MAX_TIFF_ICC`] bytes together, or does the directory have more than 4,096
/// entries? Checked for the image that is decoded before `craft_image_codecs` opens the file, so
/// its metadata reader, which copies the tags of that image alone, cannot allocate oversized
/// payloads for a small raster. A stored spot PSD budgets its composite description (including its
/// hex-encoded clipping path) separately from the ICC profile.
fn oversized_tiff_metadata(bytes: &[u8], ifd: usize) -> bool {
    let le = bytes.starts_with(b"II");
    let big = match bytes.get(..4) {
        Some(b"II*\0" | b"MM\0*") => false,
        Some(b"II+\0" | b"MM\0+") => true,
        _ => return false,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let u64_at = |at: usize| -> Option<u64> {
        let b: [u8; 8] = bytes.get(at..at.checked_add(8)?)?.try_into().ok()?;
        Some(if le { u64::from_le_bytes(b) } else { u64::from_be_bytes(b) })
    };
    let word_len: usize = if big { 8 } else { 4 };
    let word = |at: usize| if big { u64_at(at) } else { u32_at(at).map(u64::from) };
    let width_of = |ty: u16| -> u64 {
        match ty {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 | 16..=18 => 8,
            _ => 1,
        }
    };
    const MAX_ENTRIES: usize = 4096;
    let Some(entries) = (if big { u64_at(ifd) } else { u16_at(ifd).map(u64::from) }) else {
        return false;
    };
    let Some(count) = usize::try_from(entries).ok().filter(|&count| count <= MAX_ENTRIES) else {
        return true;
    };
    let Some(first) = ifd.checked_add(if big { 8 } else { 2 }) else {
        return false;
    };
    let entry_len = 4 + 2 * word_len;
    let mut total = 0u64;
    let (mut extended_description, mut saw_description) = (false, false);
    for i in 0..count {
        let Some(e) = i.checked_mul(entry_len).and_then(|d| first.checked_add(d)) else {
            return false;
        };
        let (Some(tag), Some(ty), Some(tag_count)) = (u16_at(e), e.checked_add(2).and_then(u16_at), e.checked_add(4).and_then(word)) else {
            return false;
        };
        if tag == 270 {
            // Match the actual IFD entry being counted. A second description must not
            // change what the decoder considers the directory's description.
            if extended_description {
                return true;
            }
            if ty == 2
                && tag_count > word_len as u64
                && tag_count <= crate::separated::MAX_DESCRIPTION as u64
                && let Some(offset) = e.checked_add(4 + word_len).and_then(word).and_then(|o| usize::try_from(o).ok())
                && let Ok(len) = usize::try_from(tag_count)
                && let Some(description) = offset.checked_add(len).and_then(|end| bytes.get(offset..end))
                && crate::separated::psd_description(description)
            {
                if saw_description {
                    return true;
                }
                extended_description = true;
                continue;
            }
            saw_description = true;
        }
        if matches!(tag, 270 | 271 | 272 | 305 | 306 | 315 | 700 | 33432 | 34377 | 34675 | 37724) {
            total = total.saturating_add(tag_count.saturating_mul(width_of(ty)));
            if total > MAX_TIFF_ICC {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
thread_local! {
    static CMYK_TIFF_PIXELS_STARTED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static CANCEL_AFTER_INK_ROWS: std::cell::Cell<Option<crate::cancel::CancelToken>> = const { std::cell::Cell::new(None) };
}

/// The image of a TIFF whose inks [`decoded_tiff`] and [`DeepRead`] read.
struct CmykPage {
    /// Its index among the pages [`craft_image_codecs::tiff_info`] lists.
    index: usize,
    /// The bytes a sample takes decoded and the image's width and height, when its tags give a CMYK
    /// image ([`cmyk_bits`]).
    inks: Option<(u64, (u32, u32))>,
}

impl CmykPage {
    /// The width and height of an image decoded at 16 bits a sample.
    fn deep_size(&self) -> Option<(u32, u32)> {
        self.inks.filter(|(sample_bytes, _)| *sample_bytes == 2).map(|(_, size)| size)
    }
}

/// The image TIFF or BigTIFF `bytes` are shown as, unless its tags say that it isn't CMYK or its
/// metadata is too large to read. Reads only the file's tags.
fn cmyk_page(bytes: &[u8]) -> Option<CmykPage> {
    // Header and metadata readers use the shown page; keep samples on the same page.
    let page = shown_page(bytes)?;
    if oversized_page(bytes, Some(page)).is_some() || oversized_tiff_metadata(bytes, page.ifd) {
        return None;
    }
    let mut header = tiff::decoder::Decoder::new(shown_first(bytes, page)?).ok();
    let photometric = header.as_mut().and_then(|header| header.find_tag_unsigned::<u16>(tiff::tags::Tag::PhotometricInterpretation).ok().flatten());
    // Keep the codec fallback for unfamiliar headers, but don't decompress known non-CMYK images.
    if photometric.is_some_and(|value| value != tiff::tags::PhotometricInterpretation::CMYK as u16) {
        return None;
    }
    let inks = header.and_then(|mut header| {
        let bits = cmyk_bits(bytes, &mut header)?;
        Some((u64::from(bits.min(16) / 8), header.dimensions().ok()?))
    });
    Some(CmykPage { index: page.page, inks })
}

/// How the 8-bit inks of a CMYK TIFF decoded at 16 bits a sample are read.
struct DeepRead<'a> {
    /// Reads the image a group of rows at a time, when a group and the decoder's own buffers take no
    /// more than the 8-bit inks. `None`: the image is decoded whole, as when it is one strip.
    bands: Option<craft_image_codecs::TiffBands<'a>>,
    /// The most bytes held at once while the inks are read, the 8-bit inks included.
    held: u64,
}

/// Does CMYK TIFF `bytes` store planes besides those of its inks? [`craft_image_codecs::TiffBands`]
/// doesn't read them.
fn has_extra_planes(bytes: &[u8]) -> bool {
    tiff_decoder(bytes).is_some_and(|mut d| {
        planar(&mut d) && d.find_tag_unsigned::<u16>(tiff::tags::Tag::SamplesPerPixel).ok().flatten().is_some_and(|count| count > 4)
    })
}

/// The bytes of the ICC profile and the other metadata that `bands` holds. An image decoded whole
/// holds the same.
fn metadata_bytes(bands: &craft_image_codecs::TiffBands<'_>) -> u64 {
    let meta = &bands.meta;
    let blocks = [&bands.icc, &meta.exif, &meta.photoshop_resources, &meta.photoshop_layers];
    let blocks = blocks.into_iter().flatten().map(Vec::len).sum::<usize>();
    let text = meta.xmp.as_ref().map_or(0, String::len) + meta.text.iter().map(|(key, text)| key.len() + text.len()).sum::<usize>();
    (blocks + text) as u64
}

/// The most bytes of tag values held for a moment beside [`metadata_bytes`] while the metadata of
/// `bands`, or of the same image decoded whole, is read from TIFF `bytes`. For the EXIF block the
/// codec copies the values of the Exif and GPS directories and of the descriptive tags beside them,
/// copies the descriptive tags again, puts copies of each directory in order and gathers its long
/// values in a buffer that can grow to twice their size: five times the finished block at most. It
/// copies the descriptive tags of a file without those directories too, and none for an image after
/// the file's first directory.
fn metadata_copies(bytes: &[u8], bands: &craft_image_codecs::TiffBands<'_>) -> u64 {
    match &bands.meta.exif {
        Some(exif) => (exif.len() as u64).saturating_mul(5),
        None if later_shown_page(bytes).is_some() => 0,
        None => descriptive_bytes(bytes),
    }
}

/// The most bytes the codec copies of the descriptive tags (ImageDescription to Copyright) of the
/// image TIFF `bytes` are shown as. Unlike the text made from them, they count with the zeros at
/// their end and when they aren't UTF-8. The codec leaves out a value that doesn't fit in what the
/// ones before it left of its limit.
fn descriptive_bytes(bytes: &[u8]) -> u64 {
    /// The most bytes of values the codec copies for an EXIF block.
    const MAX_EXIF_VALUES: u64 = 4 << 20;
    let Some(entries) = ShownEntries::new(bytes) else { return 0 };
    let declared = entries.iter().filter_map(|entry| {
        let described = matches!(entry.tag, 270 | 271 | 272 | 305 | 306 | 315 | 33432);
        // Text takes a byte a value, and no other type more than 8.
        let width = if matches!(entry.ty, 1 | 2 | 6 | 7) { 1 } else { 8 };
        described.then_some(entry.count.saturating_mul(width))
    });
    let most = MAX_EXIF_VALUES.min(bytes.len() as u64);
    declared.fold(0, |copied, len| if len <= most - copied { copied + len } else { copied })
}

/// How the inks of page `page` of TIFF `bytes`, `size` (width, height) and 16 bits a sample once
/// decoded, are read. Reads only the file's tags.
fn deep_read(bytes: &[u8], page: usize, size: (u32, u32)) -> DeepRead<'_> {
    let pixels = u64::from(size.0) * u64::from(size.1);
    let (inks, samples) = (pixels.saturating_mul(4), pixels.saturating_mul(8));
    let open = |max_alloc| {
        let limits = craft_image_codecs::Limits { max_pixels: pixels, max_alloc, ..craft_image_codecs::Limits::default() };
        craft_image_codecs::TiffBands::open(bytes, Some(page), &limits).ok()
    };
    // The unlimited read finds the extra samples on 32-bit builds too.
    // `opening` is held while the metadata is read, before the copies made for it are freed.
    let (scratch, extras, metadata, opening) = open(u64::MAX).map_or((0, 0, 0, 0), |bands| {
        let metadata = metadata_bytes(&bands);
        let opening = metadata.saturating_add(metadata_copies(bytes, &bands));
        (bands.decode_scratch_bytes(), bands.extra_samples() as u64, metadata, opening)
    });
    // A group of rows and the decoder's scratch space take no more than the inks. The limit also
    // holds each strip or tile as the file stores it: compressing one can make it larger. A 32-bit
    // build holds the whole image to the limit too.
    let most = if cfg!(target_pointer_width = "32") { samples } else { inks.saturating_sub(scratch) };
    // A file with planes that a group leaves out is read whole, so that one cut short in them is
    // refused.
    let stored = tiff_decoder(bytes).filter(|_| !has_extra_planes(bytes)).and_then(|mut d| tiff_chunk_bytes(&mut d, bytes.len() as u64));
    let bands = stored.filter(|(_, largest)| *largest <= most).and_then(|_| open(most));
    let grouped = bands.and_then(|bands| {
        let beside = scratch.saturating_add(bands.group_bytes().ok()? as u64);
        (beside <= inks).then_some((bands, beside))
    });
    if let Some((bands, beside)) = grouped {
        // The metadata is held from opening the file until the last group is read. There is no memory
        // for the inks or a group yet while the file is opened.
        let reading = inks.saturating_add(beside).saturating_add(metadata);
        return DeepRead { bands: Some(bands), held: reading.max(inks.saturating_mul(2)).max(opening) };
    }
    // Decoding holds scratch space and one copy of the extra samples.
    // Splitting the extra samples holds two copies after the scratch space is freed.
    // The whole-image decoder keeps extras if both copies fit beside the decoded CMYK samples.
    let extra = pixels.saturating_mul(2).saturating_mul(extras);
    let extra = if samples.saturating_add(extra.saturating_mul(2)) <= ink_limits(bytes).max_alloc { extra } else { 0 };
    // The metadata is read once the samples are decoded, and is freed with the extra samples before
    // the inks are made.
    let beside = scratch.saturating_add(extra).max(extra.saturating_mul(2)).max(extra.saturating_add(opening));
    DeepRead { bands: None, held: samples.saturating_add(inks.max(beside)) }
}

/// The 8-bit inks of the 16-bit CMYK image `bands` reads; `None` when it can't be decoded or is cut
/// short, and an error when there isn't enough memory for them.
fn banded_inks(bands: &mut craft_image_codecs::TiffBands<'_>) -> Option<Result<Inks, TooLarge>> {
    if bands.layout() != craft_image_codecs::ChannelLayout::Cmyk || bands.sample_type() != craft_image_codecs::SampleType::U16 {
        return None;
    }
    let (width, height) = bands.dimensions();
    let mut data = match reserved(usize::try_from(pixels(width, height)? * 4).ok()?) {
        Ok(data) => data,
        Err(e) => return Some(Err(e)),
    };
    #[cfg(test)]
    CMYK_TIFF_PIXELS_STARTED.with(|count| count.set(count.get() + 1));
    // The groups are full rows, from the top.
    let read = bands.decode(|_, _, group| {
        data.extend(rounded_pairs(group.data()));
        Ok::<(), craft_image_codecs::CodecError>(())
    });
    match read {
        Ok(()) if bands.warnings.iter().any(|w| matches!(w, craft_image_codecs::DecodeWarning::Truncated { .. })) => None,
        Ok(()) => Inks::new(width, height, data).map(Ok),
        Err(e) if refused_memory(&e) => Some(Err(TooLarge)),
        Err(_) => None,
    }
}

/// The width and height of the image CMYK TIFF `bytes` are shown as, and whether [`InkRows`] has to
/// read its inks: `drawn` bytes for each pixel are more than `allowance`, or [`ImageBlob::try_cmyk`]
/// refuses them for the memory they take. `None` for other images. Reads only the file's tags.
pub fn tiff_inks_past(bytes: &[u8], drawn: u64, allowance: u64) -> Option<((u32, u32), bool)> {
    let (size, sample_bytes) = tiff_ink_layout(bytes)?;
    let pixels = u64::from(size.0) * u64::from(size.1);
    let past = pixels.saturating_mul(drawn) > allowance || whole_inks_past_limit(bytes, pixels, sample_bytes);
    Some((size, past))
}

/// Whether the inks exceed the limit for a whole read.
fn whole_inks_past_limit(bytes: &[u8], pixels: u64, sample_bytes: u64) -> bool {
    samples_past_limit(bytes, pixels, sample_bytes) || (sample_bytes == 2 && deep_inks_past_limit(bytes))
}

/// [`ImageBlob::inks_past_limit`] of the image file `bytes`.
fn deep_inks_past_limit(bytes: &[u8]) -> bool {
    if has_cmyk_alpha(bytes) {
        return false;
    }
    cmyk_page(bytes).and_then(|page| page.deep_size().map(|size| (page.index, size))).is_some_and(|(index, size)| {
        let samples = (u64::from(size.0) * u64::from(size.1)).saturating_mul(8);
        samples > crate::MAX_RASTER_ALLOC && check_deep_inks_room(samples, deep_read(bytes, index, size).held).is_err()
    })
}

/// The width and height of a CMYK TIFF, and the bytes a sample takes decoded.
fn tiff_ink_layout(bytes: &[u8]) -> Option<((u32, u32), u64)> {
    let mut d = tiff_decoder(bytes)?;
    let bits = cmyk_bits(bytes, &mut d)?;
    Some((d.dimensions().ok()?, u64::from(bits.min(16) / 8)))
}

/// Do the decoded samples of a CMYK TIFF of `pixels` pixels take more than [`ink_limits`] allows?
fn samples_past_limit(bytes: &[u8], pixels: u64, sample_bytes: u64) -> bool {
    pixels.saturating_mul(4 * sample_bytes) > ink_limits(bytes).max_alloc
}

/// Reads the inks of an opaque CMYK TIFF from the top, a group of strips or rows of tiles at a time, so
/// that the limit for one image holds for each group and the image can have any number of pixels.
pub struct InkRows<'a> {
    bands: craft_image_codecs::TiffBands<'a>,
    size: (u32, u32),
    held: u64,
    /// The most rows passed to the callback at once.
    rows_at_once: usize,
}

impl<'a> InkRows<'a> {
    /// The most pixels given to the callback of [`Self::read`] at once, unless one row has more.
    const PIXELS: usize = 1 << 20;

    /// Opens CMYK TIFF `bytes` without decoding its pixels. `None` for other images, for one with alpha
    /// or with planes besides those of its inks, when a group, decoder scratch and one buffered row
    /// exceed seven eighths of the allowance, for a file too short for its size
    /// ([`crate::reads_in_parts`]), and in the web app.
    pub fn open(bytes: &'a [u8]) -> Option<Self> {
        let page = cmyk_page(bytes)?;
        let (_, size) = page.inks?;
        let pixels = u64::from(size.0) * u64::from(size.1);
        if pixels == 0 || !crate::reads_in_parts(bytes, pixels) || has_cmyk_alpha(bytes) || has_extra_planes(bytes) {
            return None;
        }
        let allowance = crate::raster_allowance(bytes);
        let reading_budget = allowance - allowance.div_ceil(8);
        let mut limits = craft_image_codecs::Limits { max_width: u32::MAX, max_height: u32::MAX, max_pixels: pixels, max_alloc: allowance / 2 };
        let bands = match craft_image_codecs::TiffBands::open(bytes, Some(page.index), &limits) {
            Err(craft_image_codecs::CodecError::LimitExceeded(_)) => {
                limits.max_alloc = reading_budget;
                craft_image_codecs::TiffBands::open(bytes, Some(page.index), &limits)
            }
            opened => opened,
        }
        .ok()?;
        let sample = bands.sample_type();
        let read = bands.layout() == craft_image_codecs::ChannelLayout::Cmyk
            && matches!(sample, craft_image_codecs::SampleType::U8 | craft_image_codecs::SampleType::U16)
            && bands.dimensions() == size;
        if !read {
            return None;
        }
        let width = size.0 as usize;
        let group = bands.group_bytes().ok()?;
        let ink_row = width.checked_mul(4)?;
        let sample_row = ink_row.checked_mul(sample.bytes())?;
        let buffered_row = if sample == craft_image_codecs::SampleType::U16 { sample_row } else { ink_row };
        let decoding = (group as u64).saturating_add(bands.decode_scratch_bytes());
        let rows_fitting = reading_budget.saturating_sub(decoding) / buffered_row as u64;
        let rows_at_once = (Self::PIXELS / width).max(1).min(group / sample_row).min(usize::try_from(rows_fitting).unwrap_or(usize::MAX));
        if rows_at_once == 0 {
            return None;
        }
        let reading = decoding + rows_at_once as u64 * buffered_row as u64;
        let held = metadata_bytes(&bands).saturating_add(reading.max(metadata_copies(bytes, &bands)));
        Some(Self { bands, size, held, rows_at_once })
    }

    /// The image's width and height.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The most pixels given to the callback of [`Self::read`] at once.
    pub fn pixels_at_once(&self) -> u64 {
        self.rows_at_once as u64 * u64::from(self.size.0)
    }

    /// Peak bytes for metadata, the decoded group, decoder scratch, conversion to 8 bits and
    /// four display bytes per pixel passed to the callback.
    pub fn held(&self) -> u64 {
        self.held
    }

    /// Gives `rows` the inks of the image at 8 bits a sample, some whole rows at a time from the top, with
    /// the number of the first of them, until it breaks. `None` when they can't be decoded or the file is
    /// cut short. A file cut short is only detected when read to its end. An error when there isn't
    /// enough memory.
    pub fn read(mut self, mut rows: impl FnMut(u32, &[[u8; 4]]) -> ControlFlow<()>) -> Option<Result<(), TooLarge>> {
        /// Why the decoder stopped.
        enum Stop {
            Enough,
            Failed(craft_image_codecs::CodecError),
        }
        impl From<craft_image_codecs::CodecError> for Stop {
            fn from(e: craft_image_codecs::CodecError) -> Self {
                Self::Failed(e)
            }
        }
        #[cfg(test)]
        CMYK_TIFF_PIXELS_STARTED.with(|count| count.set(count.get() + 1));
        let deep = self.bands.sample_type() == craft_image_codecs::SampleType::U16;
        let bytes = self.size.0 as usize * self.rows_at_once * if deep { 8 } else { 4 };
        let mut eight = Vec::new();
        if deep && eight.try_reserve_exact(bytes / 2).is_err() {
            return Some(Err(TooLarge));
        }
        let read = self.bands.decode(|_, top, group| {
            for (part, samples) in (0u32..).zip(group.data().chunks(bytes)) {
                let inks = if deep {
                    eight.clear();
                    eight.extend(rounded_pairs(samples));
                    eight.as_slice()
                } else {
                    samples
                };
                if rows(top + part * self.rows_at_once as u32, inks.as_chunks::<4>().0).is_break() {
                    return Err(Stop::Enough);
                }
            }
            Ok(())
        });
        match read {
            Ok(()) if self.bands.warnings.iter().any(|w| matches!(w, craft_image_codecs::DecodeWarning::Truncated { .. })) => None,
            Ok(()) | Err(Stop::Enough) => Some(Ok(())),
            Err(Stop::Failed(e)) if refused_memory(&e) => Some(Err(TooLarge)),
            Err(Stop::Failed(_)) => None,
        }
    }
}

/// Whether the samples exceed the limits for reading and keeping the image whole.
fn samples_need_parts(bytes: &[u8]) -> bool {
    tiff_ink_layout(bytes).is_some_and(|((w, h), sample_bytes)| {
        let pixels = u64::from(w) * u64::from(h);
        samples_past_limit(bytes, pixels, sample_bytes)
            || (sample_bytes == 2 && check_deep_inks_room(pixels.saturating_mul(8), pixels.saturating_mul(16)).is_err())
    })
}

/// Whether CMYK TIFF `bytes`, whose samples take too much memory to be decoded whole, can be stored as
/// it is, as [`kept_cmyk_tiff`] stores smaller ones: its inks are together in the first image and all of
/// them can be read ([`InkRows`]). `None` for an image that is decoded whole. An error when there isn't
/// enough memory. `Some(false)` after a cancel too.
fn kept_in_parts(bytes: &[u8]) -> Result<Option<bool>, TooLarge> {
    if !samples_need_parts(bytes) {
        return Ok(None);
    }
    if !tiff_decoder(bytes).is_some_and(|mut d| !planar(&mut d)) || later_shown_page(bytes).is_some() {
        return Ok(None);
    }
    if crate::cancel::is_cancelled() {
        return Ok(Some(false));
    }
    let known_memory = crate::source::free_memory().is_some();
    if known_memory {
        let Some(metadata) = tiff_band_metadata_bytes(bytes) else { return Ok(None) };
        if metadata != 0 {
            need_memory(metadata).map_err(|_| TooLarge)?;
        }
    }
    let Some(rows) = InkRows::open(bytes) else { return Ok(None) };
    if known_memory {
        need_memory(rows.held()).map_err(|_| TooLarge)?;
    }
    let read = rows.read(|_, _| {
        #[cfg(test)]
        if let Some(token) = CANCEL_AFTER_INK_ROWS.take() {
            token.cancel();
        }
        if crate::cancel::is_cancelled() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    });
    Ok(Some(read.transpose()?.is_some() && !crate::cancel::is_cancelled()))
}

/// The CMYK image `page` of TIFF `bytes` decoded at 8 or 16 bits a sample (32-bit and 64-bit
/// unsigned integers at 16 bits), its inks together or one plane per ink; `None` for other images,
/// CMYK ones with alpha or floating-point samples, truncated ones, and ones past [`ink_limits`]. An
/// error when there isn't enough memory for them. `held` is the peak for 16-bit images.
fn decoded_tiff(bytes: &[u8], page: &CmykPage, held: u64) -> Option<Result<craft_image_codecs::Image, TooLarge>> {
    let limits = ink_limits(bytes);
    if let Some((sample_bytes, size)) = page.inks
        && let Err(e) = room_for_inks(size, sample_bytes, held, &limits)
    {
        return Some(Err(e));
    }
    let opts = craft_image_codecs::DecodeOptions { limits, keep_orientation: true };
    #[cfg(test)]
    CMYK_TIFF_PIXELS_STARTED.with(|count| count.set(count.get() + 1));
    let img = match craft_image_codecs::decode_tiff_page(bytes, page.index, &opts) {
        Ok(img) => img,
        Err(e) if refused_memory(&e) => return Some(Err(TooLarge)),
        Err(_) => return None,
    };
    if img.layout() != craft_image_codecs::ChannelLayout::Cmyk
        || !matches!(img.sample_type(), craft_image_codecs::SampleType::U8 | craft_image_codecs::SampleType::U16)
        || img.warnings.iter().any(|w| matches!(w, craft_image_codecs::DecodeWarning::Truncated { .. }))
    {
        return None;
    }
    let (width, height) = img.dimensions();
    pixels(width, height)?;
    Some(Ok(img))
}

/// The samples of the CMYK TIFF [`decoded_tiff`] reads, with the TIFF's CMYK ICC profile.
fn tiff_source(bytes: &[u8]) -> Option<Result<CmykSource, TooLarge>> {
    let page = cmyk_page(bytes)?;
    // The samples and their copy each use eight bytes per pixel.
    let held = page.deep_size().map_or(0, |(w, h)| (u64::from(w) * u64::from(h)).saturating_mul(16));
    let mut img = match decoded_tiff(bytes, &page, held)? {
        Ok(img) => img,
        Err(e) => return Some(Err(e)),
    };
    let (width, height) = img.dimensions();
    let icc = cmyk_icc(img.icc.take()).filter(|p| p.len() <= MAX_TIFF_ICC as usize);
    let samples = match img.sample_type() {
        craft_image_codecs::SampleType::U8 => Samples::Eight(img.into_data()),
        craft_image_codecs::SampleType::U16 => {
            let pairs = img.data().as_chunks::<2>().0;
            match reserved(pairs.len()) {
                Ok(mut samples) => {
                    samples.extend(pairs.iter().map(|&pair| u16::from_ne_bytes(pair)));
                    Samples::Sixteen(samples)
                }
                Err(e) => return Some(Err(e)),
            }
        }
        _ => return None,
    };
    Some(Ok(CmykSource { width, height, samples, icc }))
}

/// The ink amounts of a four-component JPEG, 8 bits each, with its CMYK ICC profile. An error when
/// there isn't enough memory for them.
fn jpeg_source(bytes: &[u8]) -> Option<Result<CmykSource, TooLarge>> {
    Some(jpeg_inks(bytes)?.map(|Inks { width, height, data }| CmykSource {
        width,
        height,
        samples: Samples::Eight(data),
        icc: cmyk_icc(jpeg_icc(bytes)),
    }))
}

/// A Deflate-compressed CMYK TIFF of `width` × `height` pixels of `samples` (inks together, 8 or 16
/// bits as they are given), declaring the resolution `ppi` when both of its values are finite and
/// above 0, and carrying `icc` as tag 34675 (ICCProfile, of type UNDEFINED); `None` when it can't be
/// written, and an error when there isn't enough memory for its samples.
fn write_cmyk_tiff(width: u32, height: u32, samples: Samples, ppi: Option<(f64, f64)>, icc: Option<&[u8]>) -> Option<Result<Vec<u8>, TooLarge>> {
    write_described_cmyk_tiff(width, height, samples, ppi, icc, None)
}

/// [`write_cmyk_tiff`], with the ImageDescription `description`. The codec writes a BigTIFF when the
/// file could be larger than 32-bit offsets reach.
fn write_described_cmyk_tiff(
    width: u32,
    height: u32,
    samples: Samples,
    ppi: Option<(f64, f64)>,
    icc: Option<&[u8]>,
    description: Option<&str>,
) -> Option<Result<Vec<u8>, TooLarge>> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, TiffCompression, encode};
    let (depth, data) = match samples {
        Samples::Eight(data) => (SampleType::U8, data),
        Samples::Sixteen(samples) => match reserved(samples.len().checked_mul(2)?) {
            Ok(mut data) => {
                data.extend(samples.iter().flat_map(|s| s.to_ne_bytes()));
                (SampleType::U16, data)
            }
            Err(e) => return Some(Err(e)),
        },
    };
    let mut img = Image::from_raw(width, height, ChannelLayout::Cmyk, depth, data).ok()?;
    img.icc = icc.map(<[u8]>::to_vec);
    let dpi = ppi
        .filter(|(x, y)| [x, y].iter().all(|v| v.is_finite() && **v > 0.0))
        .map(|(x, y)| (x as f32, y as f32))
        .filter(|(x, y)| *x > 0.0 && *y > 0.0);
    img.meta.dpi = dpi;
    img.meta.text.extend(description.map(|text| ("Description".into(), text.into())));
    let opts = EncodeOptions {
        tiff_compression: TiffCompression::Deflate,
        embed_icc: icc.is_some(),
        embed_metadata: dpi.is_some() || description.is_some(),
        ..EncodeOptions::default()
    };
    encode(&img, Format::Tiff, &opts).ok().map(Ok)
}

impl ImageBlob {
    /// A CMYK TIFF of ink amounts `inks` (Deflate-compressed); `None` when it can't be written.
    pub fn cmyk_tiff(inks: &Inks) -> Option<Self> {
        Self::cmyk_tiff_at(inks, None)
    }

    /// [`ImageBlob::cmyk_tiff`], declaring the resolution `ppi` (horizontal, vertical pixels per
    /// inch) when it is given and both are finite and above 0.
    pub fn cmyk_tiff_at(inks: &Inks, ppi: Option<(f64, f64)>) -> Option<Self> {
        inks.clone().into_cmyk_tiff(None, ppi)
    }

    /// [`ImageBlob::cmyk_tiff`], carrying `icc` as tag 34675 (ICCProfile) when it is a profile of
    /// CMYK colors; any other profile is left out. The caller checks the rest of the profile.
    pub fn cmyk_tiff_with_icc(inks: &Inks, icc: Option<&[u8]>) -> Option<Self> {
        Self::cmyk_tiff_with_icc_at(inks, icc, None)
    }

    /// [`ImageBlob::cmyk_tiff_with_icc`], declaring the resolution `ppi` as
    /// [`ImageBlob::cmyk_tiff_at`] does.
    pub fn cmyk_tiff_with_icc_at(inks: &Inks, icc: Option<&[u8]>, ppi: Option<(f64, f64)>) -> Option<Self> {
        inks.clone().into_cmyk_tiff(icc, ppi)
    }

    /// Does the image hold CMYK samples (a four-component JPEG, or a CMYK TIFF of 8-bit or 16-bit
    /// samples or of 32-bit or 64-bit unsigned integers)? Reads only its header.
    pub fn is_cmyk(&self) -> bool {
        jpeg_components(&self.bytes) == Some(4) || self.cmyk_tiff_bits().is_some()
    }

    /// Does the image hold CMYK samples of 16 bits or more (a CMYK TIFF), which [`Self::cmyk`]
    /// gives at 8 bits? Reads only its header.
    pub fn is_cmyk16(&self) -> bool {
        self.cmyk_tiff_bits().is_some_and(|bits| bits >= 16)
    }

    /// The bits of each sample of a CMYK TIFF; `None` for other images.
    fn cmyk_tiff_bits(&self) -> Option<u8> {
        cmyk_bits(&self.bytes, &mut tiff_decoder(&self.bytes)?)
    }

    /// The width and height from the header of a JPEG or a TIFF with a known color type
    /// or recognized deep CMYK inks.
    pub fn header_size(&self) -> Option<(u32, u32)> {
        let bytes = self.bytes.as_slice();
        if bytes.starts_with(&[0xFF, 0xD8]) {
            return craft_image_codecs::jpeg_inks::jpeg_dimensions(bytes);
        }
        tiff_with_color(bytes)?.dimensions().ok()
    }

    /// The ink amounts of a CMYK image; `None` for other images, and ones that can't be decoded
    /// or are larger than [`max_cmyk_pixels`] or than the free memory.
    pub fn cmyk(&self) -> Option<Inks> {
        self.try_cmyk().ok().flatten()
    }

    /// [`Self::cmyk`], with an error when allocating the inks fails or a CMYK TIFF can only be
    /// read in parts.
    pub fn try_cmyk(&self) -> Result<Option<Inks>, TooLarge> {
        let bytes = self.bytes.as_slice();
        if bytes.starts_with(&[0xFF, 0xD8]) { jpeg_inks(bytes).transpose() } else { tiff_inks(bytes) }
    }

    /// The most bytes held at once while [`Self::try_cmyk`] reads the inks of this CMYK image, or
    /// [`extra_samples_tiff_inks`] those of a TIFF with alpha. `None` for an image whose size can't be
    /// read, and for a TIFF with alpha that isn't read. Reads only the file's header.
    pub fn inks_memory(&self) -> Option<u64> {
        let bytes = self.bytes.as_slice();
        if has_cmyk_alpha(bytes) {
            let ExtraTiff { mut d, n, samples, bits, .. } = extra_tiff(bytes)?;
            // A file past the reader's own limit is refused before anything is decoded.
            bytes_held(&mut d, n, samples, bits, INKS_AND_ALPHA).filter(|&held| held <= crate::raster_allowance(bytes))?;
            let row = row_buffer(&mut d)?;
            let n = u64::try_from(n).ok()?;
            let decoded = n.checked_mul(samples as u64)?.checked_mul(u64::from(bits.div_ceil(8)))?;
            return most_held(&mut d, decoded, row, n.checked_mul(INKS_AND_ALPHA)?);
        }
        let (width, height) = self.header_size()?;
        let held = match cmyk_page(bytes) {
            Some(page) => page.deep_size().map(|size| deep_read(bytes, page.index, size).held),
            None => legacy_inks_memory(bytes),
        };
        Some(held.unwrap_or_else(|| (u64::from(width) * u64::from(height)).saturating_mul(4)))
    }

    /// Whether [`Self::try_cmyk`] refuses this 16-bit CMYK TIFF however much memory is free, because
    /// its samples take more than [`crate::MAX_RASTER_ALLOC`] and reading its inks, whole or in groups
    /// of rows, more than [`crate::max_raster_alloc`]. Reads only the file's header.
    pub fn inks_past_limit(&self) -> bool {
        deep_inks_past_limit(&self.bytes)
    }

    /// Whether [`extra_samples_tiff_inks`] refuses this CMYK TIFF with alpha however much memory is
    /// free, because reading its inks and its alpha takes more than [`crate::raster_allowance`], or
    /// because it has more pixels than [`max_cmyk_pixels`]. [`Self::try_cmyk`] may still read its inks
    /// alone. Reads only the file's header.
    pub fn alpha_inks_past_limit(&self) -> bool {
        let bytes = self.bytes.as_slice();
        if !has_cmyk_alpha(bytes) {
            return false;
        }
        match extra_tiff(bytes) {
            Some(ExtraTiff { mut d, n, samples, bits, .. }) => {
                bytes_held(&mut d, n, samples, bits, INKS_AND_ALPHA).is_some_and(|held| held > crate::raster_allowance(bytes))
            }
            None => tiff_decoder(bytes).and_then(|mut d| d.dimensions().ok()).is_some_and(|(w, h)| u64::from(w) * u64::from(h) > max_cmyk_pixels()),
        }
    }

    /// Whether a pixel of a CMYK image that isn't fully transparent has black ink, read at up to 16
    /// bits: a sample too small for the 8-bit inks counts, also in a file of 32-bit samples. `None`
    /// for other images and ones whose inks can't be read.
    pub fn has_black(&self) -> Option<bool> {
        let bytes = self.bytes.as_slice();
        if has_cmyk_alpha(bytes) {
            let image = read_extra_samples(bytes, u64::MAX, 0, true)?.ok()?;
            let n = usize::try_from(pixels(image.width, image.height)?).ok()?;
            return Some((0..n).any(|i| {
                let (first, alpha) = image.pixel(i);
                alpha > 0.0 && image.level(first, 3, alpha) > 0.0
            }));
        }
        let source =
            if bytes.starts_with(&[0xFF, 0xD8]) { jpeg_source(bytes) } else { tiff_source(bytes).or_else(|| legacy_tiff_samples(bytes)) }?.ok()?;
        Some(match source.samples {
            Samples::Eight(v) => v.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
            Samples::Sixteen(v) => v.as_chunks::<4>().0.iter().any(|px| px[3] > 0),
        })
    }

    /// The CMYK ICC profile a CMYK image carries: a four-component JPEG's `ICC_PROFILE` APP2
    /// segments put together, or a CMYK TIFF's tag 34675, including TIFFs with alpha. `None` for
    /// other images, and for a profile that isn't one of CMYK colors. Reads only the file's
    /// headers and tags.
    pub fn cmyk_icc_profile(&self) -> Option<Vec<u8>> {
        cmyk_icc(self.icc_of_cmyk_image())
    }

    /// The ICC profile a CMYK image carries, as [`Self::cmyk_icc_profile`] reads it, also one that
    /// isn't of CMYK colors.
    pub fn icc_of_cmyk_image(&self) -> Option<Vec<u8>> {
        let bytes = self.bytes.as_slice();
        if jpeg_components(bytes) == Some(4) {
            return jpeg_icc(bytes);
        }
        let mut d = tiff_decoder(bytes)?;
        if cmyk_bits(bytes, &mut d).is_some() {
            return tiff_icc(&mut d);
        }
        match d.colortype() {
            Ok(tiff::ColorType::CMYKA(8 | 16)) => {}
            Err(_) if d.find_tag_unsigned::<u16>(tiff::tags::Tag::PhotometricInterpretation).ok().flatten() == Some(5) => {
                let extras = extra_samples(&mut d);
                let depths = d.find_tag_unsigned_vec::<u8>(tiff::tags::Tag::BitsPerSample).ok().flatten()?;
                if !matches!(depths.first(), Some(8 | 16)) || named_extra_alpha(&extras).is_none() || !has_legacy_cmyk_samples(&mut d, &extras) {
                    return None;
                }
            }
            _ => return None,
        }
        tiff_icc(&mut d)
    }

    /// The ink amounts around pixel (`x`, `y`) of a CMYK image, in the pixel space of an image
    /// object of `object` (width, height) pixels: the average of the `size` × `size` pixels centered
    /// on it, clipped to the image, as C, M, Y and K bytes. `None` outside the image and for images
    /// [`Self::cmyk`] doesn't read. The inks of the last CMYK image are kept for the next sample
    /// (the Eyedropper samples one image click after click), as [`Self::sample_object`] keeps its
    /// pixels. These are the stored inks, including when alpha is associated.
    pub fn sample_cmyk_object(&self, x: f64, y: f64, object: (u32, u32), size: u32) -> Option<[u8; 4]> {
        self.try_sample_cmyk_object(x, y, object, size).ok().flatten()
    }

    /// [`Self::sample_cmyk_object`], with an error for a CMYK image there isn't enough memory to
    /// read: for callers that would otherwise sample its pixels as RGB.
    pub fn try_sample_cmyk_object(&self, x: f64, y: f64, object: (u32, u32), size: u32) -> Result<Option<[u8; 4]>, TooLarge> {
        self.sample_cmyk_with_alpha(x, y, object, size, false)
    }

    /// Like [`Self::try_sample_cmyk_object`], with associated alpha divided out for Image Trace.
    /// Opaque images share their cached inks with the Eyedropper; alpha-bearing images keep separate buffers.
    pub fn sample_straight_cmyk_object(&self, x: f64, y: f64, object: (u32, u32), size: u32) -> Result<Option<[u8; 4]>, TooLarge> {
        self.sample_cmyk_with_alpha(x, y, object, size, true)
    }

    fn sample_cmyk_with_alpha(&self, x: f64, y: f64, object: (u32, u32), size: u32, straight: bool) -> Result<Option<[u8; 4]>, TooLarge> {
        thread_local! {
            static LAST: std::cell::RefCell<InkSampleCache> = const { std::cell::RefCell::new(InkSampleCache([None, None])) };
        }
        // Outside the object there is nothing to read, so the memory for the inks doesn't matter.
        if !crate::pixels::within_object(x, y, object) || !self.is_cmyk() {
            return Ok(None);
        }
        let Some(inks) = LAST.with_borrow_mut(|cache| cache.get(self, straight))? else { return Ok(None) };
        let k = |n: u32, of: u32| n as f64 / of.max(1) as f64;
        Ok(sample_inks(&inks, x * k(inks.width, object.0), y * k(inks.height, object.1), size))
    }

    /// The ink amounts of a `rows` × `cols` mesh laid over a CMYK image, as
    /// [`Self::grid_samples`] gives its colors. Each crossing takes the alpha-weighted average of
    /// its straight C, M, Y and K values and the plain average of its alpha. Returns one
    /// sample per crossing, or `None` for an empty grid or a non-CMYK image. Malformed or
    /// oversized CMYK images and grids beyond 50 rows or columns return an error:
    /// [`TooLarge::MESSAGE`] when there isn't enough memory for the image's inks.
    pub fn grid_cmyk_samples(&self, rows: u32, cols: u32) -> Result<Option<Vec<MeshInkSample>>, &'static str> {
        if rows > 50 || cols > 50 {
            return Err("a gradient mesh can have at most 50 rows and columns");
        }
        if rows == 0 || cols == 0 {
            return Ok(None);
        }
        let bytes = self.bytes.as_slice();
        let normalized = |inks: [f64; 4], alpha: f64| (inks.map(|ink| (ink / 65_535.0) as f32), (alpha / 65_535.0) as f32);
        if has_cmyk_alpha(bytes) {
            let image = read_extra_samples(bytes, u64::MAX, 0, true).ok_or("could not decode CMYK alpha samples")?.map_err(|_| TooLarge::MESSAGE)?;
            return Ok(crate::pixels::grid_average(
                image.width,
                image.height,
                rows,
                cols,
                |x, y| {
                    let (first, alpha) = image.pixel(x as usize + y as usize * image.width as usize);
                    let inks = std::array::from_fn(|k| (image.level(first, k, alpha) * 65_535.0).round() as u16);
                    (inks, (alpha * 65_535.0).round() as u16)
                },
                normalized,
            ));
        }
        if !self.is_cmyk() {
            return Ok(None);
        }
        let (width, height, samples) = if self.is_cmyk16() {
            let source = tiff_source(bytes).or_else(|| legacy_tiff_samples(bytes));
            let source = source.ok_or("could not decode CMYK samples")?.map_err(|_| TooLarge::MESSAGE)?;
            (source.width, source.height, source.samples)
        } else {
            let inks = self.try_cmyk().map_err(|_| TooLarge::MESSAGE)?.ok_or("could not decode CMYK samples")?;
            (inks.width, inks.height, Samples::Eight(inks.data))
        };
        let index = |x: u32, y: u32| y as usize * width as usize + x as usize;
        Ok(match samples.as_slice() {
            SampleSlice::Sixteen(samples) => {
                let (pixels, _) = samples.as_chunks::<4>();
                crate::pixels::grid_average(width, height, rows, cols, |x, y| (pixels[index(x, y)], u16::MAX), normalized)
            }
            SampleSlice::Eight(samples) => {
                let (pixels, _) = samples.as_chunks::<4>();
                crate::pixels::grid_average(width, height, rows, cols, |x, y| (pixels[index(x, y)].map(|v| u16::from(v) * 257), u16::MAX), normalized)
            }
        })
    }
}

/// The latest stored and straight samples. Only an opaque decode can populate both slots.
struct InkSampleCache([Option<(String, Arc<Inks>)>; 2]);

impl InkSampleCache {
    /// The inks of `blob`, `None` when they can't be read. A read there isn't enough memory for is
    /// an error and isn't kept, so the next sample reads them again.
    fn get(&mut self, blob: &ImageBlob, straight: bool) -> Result<Option<Arc<Inks>>, TooLarge> {
        let key = blob.content_key();
        let slot = usize::from(straight);
        if let Some((_, inks)) = self.0[slot].as_ref().filter(|(k, _)| *k == key) {
            return Ok(Some(Arc::clone(inks)));
        }
        let inks = if straight {
            match extra_samples_tiff_inks(&blob.bytes) {
                Ok(Some((inks, _))) => Arc::new(inks),
                Ok(None) => {
                    let Some(stored) = self.get(blob, false)? else { return Ok(None) };
                    self.0[1] = Some((key, Arc::clone(&stored)));
                    return Ok(Some(stored));
                }
                Err(TooLarge::MESSAGE) => return Err(TooLarge),
                Err(_) => return Ok(None),
            }
        } else {
            let Some(inks) = blob.try_cmyk()? else { return Ok(None) };
            Arc::new(inks)
        };
        self.0[slot] = Some((key, Arc::clone(&inks)));
        Ok(Some(inks))
    }
}

/// [`ImageBlob::sample_cmyk_object`] of `inks` at (`x`, `y`) in their own pixel space.
fn sample_inks(inks: &Inks, x: f64, y: f64, size: u32) -> Option<[u8; 4]> {
    let (w, h) = (i64::from(inks.width), i64::from(inks.height));
    let (cx, cy) = (x.floor() as i64, y.floor() as i64);
    if !(0..w).contains(&cx) || !(0..h).contains(&cy) {
        return None;
    }
    let r = i64::from(size.max(1)) / 2;
    let (mut sum, mut n) = ([0u64; 4], 0u64);
    for py in (cy - r).max(0)..=(cy + r).min(h - 1) {
        for px in (cx - r).max(0)..=(cx + r).min(w - 1) {
            let i = usize::try_from((py * w + px) * 4).ok()?;
            let p = inks.data.get(i..i + 4)?;
            sum.iter_mut().zip(p).for_each(|(s, v)| *s += u64::from(*v));
            n += 1;
        }
    }
    let c = |v: u64| ((v + n / 2) / n) as u8;
    Some(sum.map(c))
}

/// The ink amounts of a four-component JPEG (its samples inverted back; YCCK converted to CMYK
/// first, as JPEG readers do). An error when there isn't enough memory for them.
fn jpeg_inks(bytes: &[u8]) -> Option<Result<Inks, TooLarge>> {
    jpeg_inks_from(bytes, craft_image_codecs::jpeg_inks::decode_jpeg_inks)
}

/// [`jpeg_inks`], with the samples `decode` reads. A decoder can need more memory than the inks take:
/// a progressive JPEG's coefficients are held beside them.
fn jpeg_inks_from(
    bytes: &[u8],
    decode: impl FnOnce(&[u8], &craft_image_codecs::Limits) -> Result<craft_image_codecs::Image, craft_image_codecs::CodecError>,
) -> Option<Result<Inks, TooLarge>> {
    let limits = ink_limits(bytes);
    if jpeg_components(bytes) == Some(4)
        && let Some(size) = craft_image_codecs::jpeg_inks::jpeg_dimensions(bytes)
        && let Err(e) = room_for_inks(size, 1, 0, &limits)
    {
        return Some(Err(e));
    }
    let image = match decode(bytes, &limits) {
        Ok(image) => image,
        Err(e) if refused_memory(&e) => return Some(Err(TooLarge)),
        Err(_) => return None,
    };
    let (w, h) = image.dimensions();
    Inks::new(w, h, image.into_data()).map(Ok)
}

/// The ink amounts of a CMYK TIFF (deeper samples to 8 bits), its inks stored together or one plane
/// per ink. An error when allocating the inks fails or a file past the whole-read limit can be
/// read by [`InkRows`]. `None` for files neither [`decoded_tiff`] nor [`read_samples_at_depth`] takes.
fn tiff_inks(bytes: &[u8]) -> Result<Option<Inks>, TooLarge> {
    if tiff_ink_layout(bytes).is_some_and(|((w, h), sample_bytes)| whole_inks_past_limit(bytes, u64::from(w) * u64::from(h), sample_bytes))
        && InkRows::open(bytes).is_some()
    {
        return Err(TooLarge);
    }
    if let Some(inks) = page_inks(bytes).transpose()? {
        return Ok(Some(inks));
    }
    let Some(source) = legacy_tiff_samples(bytes).transpose()? else { return Ok(None) };
    let data = match source.samples {
        Samples::Eight(v) => v,
        Samples::Sixteen(v) => eight_bit(&v)?,
    };
    Ok(Inks::new(source.width, source.height, data))
}

/// The 8-bit inks of the CMYK TIFF [`cmyk_page`] and [`decoded_tiff`] take, read as [`deep_read`] says
/// when its samples are deeper.
fn page_inks(bytes: &[u8]) -> Option<Result<Inks, TooLarge>> {
    let page = cmyk_page(bytes)?;
    // An image whose samples are past the limits is refused however it is read.
    let within = |&(w, h): &(u32, u32)| pixels(w, h).is_some_and(|n| n * 8 <= ink_limits(bytes).max_alloc);
    let held = if let Some(size) = page.deep_size().filter(within) {
        let DeepRead { bands, held } = deep_read(bytes, page.index, size);
        if let Some(mut bands) = bands {
            // The inks and a group of rows take no more than the samples, but the metadata held beside
            // them can pass the limit.
            let samples = (u64::from(size.0) * u64::from(size.1)).saturating_mul(8);
            return match check_deep_inks_room(samples, held) {
                Ok(()) => banded_inks(&mut bands),
                Err(e) => Some(Err(e)),
            };
        }
        held
    } else {
        0
    };
    let img = match decoded_tiff(bytes, &page, held)? {
        Ok(img) => img,
        Err(e) => return Some(Err(e)),
    };
    let (width, height) = img.dimensions();
    let deep = img.sample_type() == craft_image_codecs::SampleType::U16;
    let samples = img.into_data();
    if !deep {
        return Inks::new(width, height, samples).map(Ok);
    }
    let mut data = match reserved(samples.len() / 2) {
        Ok(data) => data,
        Err(e) => return Some(Err(e)),
    };
    data.extend(rounded_pairs(&samples));
    Inks::new(width, height, data).map(Ok)
}

/// The decoder [`legacy_tiff_samples`] reads CMYK TIFF `bytes` with, the image's width and height, and
/// its number of pixels; `None` for other images. Reads only the file's tags.
fn legacy_tiff(bytes: &[u8]) -> Option<(ShownDecoder<'_>, (u32, u32), usize)> {
    // A CMYK TIFF whose alpha follows another extra sample (e.g. ExtraSamples [0, 1]) is given
    // ColorType::CMYK by the `tiff` crate, so ImageBlob::is_cmyk() is true and its inks are kept.
    let (kind, mut d) = tiff(bytes)?;
    let (w, h) = d.dimensions().ok()?;
    if !matches!(kind, tiff::ColorType::CMYK(8 | 16)) {
        return None;
    }
    let n = usize::try_from(pixels(w, h)?).ok()?;
    Some((d, (w, h), n))
}

fn legacy_tiff_samples(bytes: &[u8]) -> Option<Result<CmykSource, TooLarge>> {
    let (mut d, (width, height), n) = legacy_tiff(bytes)?;
    let samples = read_samples_at_depth(&mut d, n, 4)?;
    Some(samples.map(|samples| CmykSource { width, height, samples, icc: None }))
}

/// The most bytes held at once while [`tiff_inks`] makes 8-bit inks of what [`legacy_tiff_samples`]
/// reads; `None` for the files that one refuses before any decoding. Reads only the file's tags.
fn legacy_inks_memory(bytes: &[u8]) -> Option<u64> {
    let (mut d, _, n) = legacy_tiff(bytes)?;
    let (samples, row) = depth_buffers(&mut d, n, 4)?;
    let inks = u64::try_from(n).ok()?.checked_mul(4)?;
    // 8-bit samples are the inks.
    most_held(&mut d, samples, row, if samples > inks { inks } else { 0 })
}

/// The most bytes held at once while the TIFF `d` reads becomes `made` bytes. Beside its `samples`
/// bytes of samples are held, one after another: the decoder's `row` ([`row_buffer`]), the copy that
/// puts a planar file's samples pixel by pixel, and what is made of them.
fn most_held<R: std::io::Read + std::io::Seek>(d: &mut tiff::decoder::Decoder<R>, samples: u64, row: u64, made: u64) -> Option<u64> {
    let copy = if planar(d) { samples } else { 0 };
    samples.checked_add(row.max(copy).max(made))
}

/// The first line of a TIFF's ImageDescription whose other lines hold the clipping path of the file
/// it was made from, as JSON, and the keyword of the PNG text chunk that holds one.
pub const CLIP_KEYWORD: &str = "VectorCraft clip";

/// Store an unturned CMYK TIFF for Open or Place. Use [`turned_cmyk`] for rotated or flipped images.
/// Keep the original bytes when each pixel's inks are stored together in the first image, the one
/// the image decoder opens. For planar files, and for files shown as an image after a reduced copy
/// or a mask, write the inks together at resolution `ppi` and keep the CMYK ICC profile and the
/// clipping path ([`CLIP_KEYWORD`]) of the image shown. Keep 8-bit and 16-bit ink depth and write
/// deeper inks at 16 bits.
/// The TIFF must have a known color type or recognized deep CMYK inks.
/// Returns `None` if the inks can't be read. Returns an error if there isn't enough memory.
pub fn stored_cmyk_tiff(bytes: &[u8], ppi: Option<(f64, f64)>) -> Result<Option<Vec<u8>>, TooLarge> {
    match kept_cmyk_tiff(bytes, ppi)? {
        Some(Cow::Borrowed(same)) => copied(same).map(Some),
        Some(Cow::Owned(written)) => Ok(Some(written)),
        None => Ok(None),
    }
}

/// [`stored_cmyk_tiff`] without a copy of a file it keeps as it is, which is `bytes` borrowed.
pub fn kept_cmyk_tiff(bytes: &[u8], ppi: Option<(f64, f64)>) -> Result<Option<Cow<'_, [u8]>>, TooLarge> {
    // For a file kept as it is, the inks are decoded only to check that they read.
    if let Some(kept) = kept_in_parts(bytes)? {
        return Ok(kept.then_some(Cow::Borrowed(bytes)));
    }
    let Some(source) = tiff_source(bytes).transpose()? else { return Ok(None) };
    let Some(mut d) = tiff_with_color(bytes) else { return Ok(None) };
    if !planar(&mut d) && later_shown_page(bytes).is_none() {
        return Ok(Some(Cow::Borrowed(bytes)));
    }
    let description = clip_json(&mut d).map(|json| format!("{CLIP_KEYWORD}\n{json}"));
    let written =
        write_described_cmyk_tiff(source.width, source.height, source.samples, ppi, source.icc.as_deref(), description.as_deref()).transpose()?;
    Ok(written.map(Cow::Owned))
}

/// The clipping path a TIFF's ImageDescription holds ([`CLIP_KEYWORD`]), as JSON.
fn clip_json(d: &mut ShownDecoder<'_>) -> Option<String> {
    let text = d.get_tag_ascii_string(tiff::tags::Tag::ImageDescription).ok()?;
    text.strip_prefix(CLIP_KEYWORD)?.strip_prefix('\n').map(Into::into)
}

/// Takes an image stored `w` by `h` to how it is seen when `orientation` turns or flips it.
fn turn(orientation: image::metadata::Orientation, w: f64, h: f64) -> craft_geom::Affine {
    use image::metadata::Orientation as O;
    craft_geom::Affine::new(match orientation {
        O::NoTransforms => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        O::FlipHorizontal => [-1.0, 0.0, 0.0, 1.0, w, 0.0],
        O::Rotate180 => [-1.0, 0.0, 0.0, -1.0, w, h],
        O::FlipVertical => [1.0, 0.0, 0.0, -1.0, 0.0, h],
        O::Rotate90FlipH => [0.0, 1.0, 1.0, 0.0, 0.0, 0.0],
        O::Rotate90 => [0.0, 1.0, -1.0, 0.0, h, 0.0],
        O::Rotate270FlipH => [0.0, -1.0, -1.0, 0.0, h, w],
        O::Rotate270 => [0.0, -1.0, 1.0, 0.0, 0.0, w],
    })
}

/// The ImageDescription of TIFF `bytes`, stored `w` by `h`, once `orientation` has turned it: its
/// clipping path turned with its pixels. `None` for other images and ones without a clipping path
/// that can be read.
fn turned_clip(bytes: &[u8], orientation: image::metadata::Orientation, w: u32, h: u32) -> Option<String> {
    use craft_geom::path::{MAX_READ_ANCHORS, PathData, with_anchor_budget};
    let json = clip_json(&mut tiff_with_color(bytes)?)?;
    let path: PathData = with_anchor_budget(MAX_READ_ANCHORS, || serde_json::from_str(&json).ok())?;
    let path = path.transformed(turn(orientation, f64::from(w), f64::from(h)));
    Some(format!("{CLIP_KEYWORD}\n{}", serde_json::to_string(&path).ok()?))
}

/// The bytes of a turned CMYK TIFF with its width and height ([`turned_cmyk`]).
pub type TurnedTiff = (Vec<u8>, (u32, u32));

/// CMYK JPEG or TIFF `bytes` that `orientation` turns or flips, as Open and Place store them: their
/// inks turned and written again as a CMYK TIFF with the resolution `ppi` of the turned pixels,
/// with the turned width and height. A TIFF keeps its 8 or 16 bits (16 for deeper samples) and its
/// clipping path ([`CLIP_KEYWORD`]), turned with the pixels, a JPEG has 8, and both keep
/// their CMYK ICC profile (a JPEG's put together from all its APP2 segments). `None` for other
/// images, for CMYK TIFFs with an extra sample named as alpha and for CMYK images whose inks
/// [`ImageBlob::cmyk`] doesn't read. An error when there isn't enough memory to read, turn or write
/// the inks.
pub fn turned_cmyk(bytes: &[u8], orientation: image::metadata::Orientation, ppi: Option<(f64, f64)>) -> Result<Option<TurnedTiff>, TooLarge> {
    let source = if bytes.starts_with(&[0xFF, 0xD8]) { jpeg_source(bytes) } else { tiff_source(bytes) };
    let Some(CmykSource { width, height, samples, icc }) = source.transpose()? else { return Ok(None) };
    // Four inks to a pixel, turned as four channels of the same depth are.
    let px = match samples {
        Samples::Eight(v) => image::RgbaImage::from_raw(width, height, v).map(image::DynamicImage::ImageRgba8),
        Samples::Sixteen(v) => image::ImageBuffer::from_raw(width, height, v).map(image::DynamicImage::ImageRgba16),
    };
    let Some(mut px) = px else { return Ok(None) };
    if orientation.to_exif() >= 5 {
        // A quarter turn writes the pixels to a second buffer; the others turn them in place.
        reserved::<u8>(px.as_bytes().len())?;
    }
    px.apply_orientation(orientation);
    let size = (px.width(), px.height());
    let samples = match px {
        image::DynamicImage::ImageRgba16(v) => Samples::Sixteen(v.into_raw()),
        other => Samples::Eight(other.into_rgba8().into_raw()),
    };
    let clip = turned_clip(bytes, orientation, width, height);
    let tiff = write_described_cmyk_tiff(size.0, size.1, samples, ppi, icc.as_deref(), clip.as_deref()).transpose()?;
    Ok(tiff.map(|tiff| (tiff, size)))
}

/// CMYK JPEG or TIFF `bytes` written again as a CMYK TIFF without an ICC profile, each pixel's ink
/// amounts (0..1) as `map` gives them, with the resolution `ppi` and the ImageDescription
/// `description`. A TIFF keeps its 8 or 16 bits (16 for deeper samples), a JPEG has 8. `None` when `map` gives `None`, for
/// other images, for CMYK TIFFs with an extra sample named as alpha and for CMYK images whose inks
/// [`ImageBlob::cmyk`] doesn't read or that there isn't enough memory for.
pub fn untagged_cmyk_tiff(
    bytes: &[u8],
    ppi: Option<(f64, f64)>,
    description: Option<&str>,
    mut map: impl FnMut([f32; 4]) -> Option<[f32; 4]>,
) -> Option<Vec<u8>> {
    let source = if bytes.starts_with(&[0xFF, 0xD8]) {
        jpeg_source(bytes)?
    } else if has_cmyk_alpha(bytes) {
        return None;
    } else {
        tiff_source(bytes).or_else(|| legacy_tiff_samples(bytes))?
    };
    let mut source = source.ok()?;
    // `as` limits an ink amount to the samples' range.
    match &mut source.samples {
        Samples::Eight(v) => {
            for px in v.as_chunks_mut::<4>().0 {
                *px = map(px.map(|v| f32::from(v) / 255.0))?.map(|v| (v * 255.0).round() as u8);
            }
        }
        Samples::Sixteen(v) => {
            for px in v.as_chunks_mut::<4>().0 {
                *px = map(px.map(|v| f32::from(v) / 65_535.0))?.map(|v| (v * 65_535.0).round() as u16);
            }
        }
    }
    write_described_cmyk_tiff(source.width, source.height, source.samples, ppi, None, description)?.ok()
}

/// A TIFF whose pixels have samples after their colour, which the image decoder doesn't read at
/// all, as RGBA pixels: CMYK with an alpha channel, each color converted by `rgb` (ink amounts
/// 0..1 → sRGB 0..1; the inks can't be kept with the transparency, so they show as RGB), and
/// grayscale with extra samples. The alpha is the first extra sample whose ExtraSamples value
/// names it (1 or 2), whatever extra samples come before it; the other extra samples are left out,
/// and without such a value the pixels are opaque. A CMYK file with a fifth sample and no
/// ExtraSamples tag has that sample as unassociated alpha. Associated (premultiplied) alpha is
/// divided back out, and a pixel with no associated alpha has no color. 16-bit samples are
/// converted at 16 bits, and only the result is rounded to 8 bits. The samples may be stored
/// together or one plane per channel. A CMYK file with two or more samples past its inks and its
/// ExtraSamples values (or with no ExtraSamples tag) is read too, opaque when none of those values
/// names an alpha. `None` for other images, CMYK ones without alpha (their inks are read by
/// [`ImageBlob::cmyk`]), ones larger than [`max_cmyk_pixels`], ones whose SamplesPerPixel is more
/// than [`MAX_EXTRA_SAMPLES_PIXEL`], ones whose samples aren't unsigned integers (a SampleFormat
/// other than 1) and ones whose samples, with the copy a planar file needs, the row the decoder
/// reads each strip or tile into and the RGBA pixels, take more than [`crate::raster_allowance`];
/// those are refused from the file's tags, before any decoding. An error when there isn't enough
/// memory for the samples or the pixels.
pub fn extra_samples_tiff_rgba(bytes: &[u8], rgb: impl Fn([f32; 4]) -> [f32; 3]) -> Result<Option<image::RgbaImage>, TooLarge> {
    let pixels = extra_samples_tiff_pixels(bytes, rgb, false).transpose()?;
    Ok(pixels.and_then(|(w, h, rgba, _)| image::RgbaImage::from_raw(w, h, rgba)))
}

/// The image of a TIFF that [`extra_samples_tiff_rgba`] reads, with the ICC profile its samples are
/// in, read within `most` bytes when [`crate::raster_allowance`] is more. A grayscale one is 8-bit
/// gray, with alpha when one of its extra samples is the alpha, and comes with the profile the file
/// embeds. A CMYK one is RGBA in sRGB, without a profile: its inks are converted through the CMYK
/// profile the file embeds, or the active color settings when it has no usable one
/// ([`crate::source_icc::cmyk_source`]).
pub fn extra_samples_tiff_image(bytes: &[u8], most: u64) -> Result<Option<crate::decode::DecodedImage>, TooLarge> {
    let Some(samples) = read_extra_samples(bytes, most, 4, false).transpose()? else { return Ok(None) };
    if samples.color == 1 {
        let gray = samples.gray()?;
        // The samples go before the profile is read.
        drop(samples);
        return Ok(gray.map(|gray| (gray, tiff_icc_profile(bytes))));
    }
    let cms = std::cell::LazyCell::new(|| crate::source_icc::cmyk_source(tiff_icc_profile(bytes).as_deref()));
    let pixels = extra_pixels(&samples, |c| cms.cmyk_to_srgb(c, false), false).transpose()?;
    Ok(pixels.and_then(|(w, h, rgba, _)| image::RgbaImage::from_raw(w, h, rgba)).map(|rgba| (rgba.into(), None)))
}

/// CMYK TIFF extra samples decoded as straight 8-bit inks and a separate alpha plane.
/// Uses the same alpha selection, unpremultiplication and allocation limits as the RGBA reader.
/// Returns `Ok(None)` for images without CMYK alpha and an error when named alpha cannot be read,
/// [`TooLarge::MESSAGE`] when that is for want of memory.
pub fn extra_samples_tiff_inks(bytes: &[u8]) -> Result<Option<(Inks, Vec<u8>)>, &'static str> {
    if !has_cmyk_alpha(bytes) {
        return Ok(None);
    }
    let pixels = extra_samples_tiff_pixels(bytes, |_| [0.0; 3], true).ok_or("could not decode CMYK alpha samples")?;
    let (w, h, inks, alpha) = pixels.map_err(|_| TooLarge::MESSAGE)?;
    Ok(Some((Inks::new(w, h, inks).ok_or("invalid CMYK alpha dimensions")?, alpha)))
}

fn has_cmyk_alpha(bytes: &[u8]) -> bool {
    let Some(mut d) = tiff_decoder(bytes) else { return false };
    let extras = extra_samples(&mut d);
    let cmyk = d.find_tag_unsigned::<u16>(tiff::tags::Tag::PhotometricInterpretation).ok().flatten() == Some(5);
    let alpha = extras.iter().any(|e| matches!(e, 1 | 2)) || (extras.is_empty() && matches!(d.colortype(), Ok(tiff::ColorType::CMYKA(_))));
    // Deep TIFFs recognized as CMYK can have an alpha entry past the available samples.
    cmyk && alpha && !matches!(cmyk_bits(bytes, &mut d), Some(32 | 64))
}

type ExtraPixels = (u32, u32, Vec<u8>, Vec<u8>);

struct TiffExtraSamples {
    width: u32,
    height: u32,
    data: Samples,
    samples: usize,
    white_is_zero: bool,
    color: usize,
    alpha: Option<(usize, bool)>,
}

impl TiffExtraSamples {
    fn level_at(&self, i: usize) -> Option<f32> {
        match &self.data {
            Samples::Eight(v) => v.get(i).map(|&s| f32::from(s) / 255.0),
            Samples::Sixteen(v) => v.get(i).map(|&s| f32::from(s) / 65_535.0),
        }
    }

    fn pixel(&self, i: usize) -> (usize, f32) {
        let first = i * self.samples;
        (first, self.alpha.and_then(|(at, _)| self.level_at(first + at)).unwrap_or(1.0))
    }

    fn level(&self, first: usize, sample: usize, opacity: f32) -> f32 {
        let v = self.level_at(first + sample).unwrap_or(0.0);
        match self.alpha {
            Some((_, true)) if opacity > 0.0 => (v / opacity).min(1.0),
            // With zero associated alpha the color is zero (TIFF 6.0, Associated Alpha Handling).
            Some((_, true)) => 0.0,
            _ => v,
        }
    }

    /// The gray, 0 black to 1 white, of the grayscale pixel whose samples start at `first`.
    fn gray_level(&self, first: usize, opacity: f32) -> f32 {
        let v = self.level(first, 0, opacity);
        if self.white_is_zero { 1.0 - v } else { v }
    }

    /// These grayscale samples as 8-bit gray, with alpha when the pixels have one. `None` when the
    /// size can't be counted.
    fn gray(&self) -> Result<Option<image::DynamicImage>, TooLarge> {
        let (w, h) = (self.width, self.height);
        let channels = if self.alpha.is_some() { 2 } else { 1 };
        let Some((n, len)) = usize::try_from(u64::from(w) * u64::from(h)).ok().and_then(|n| Some((n, n.checked_mul(channels)?))) else {
            return Ok(None);
        };
        let mut out = reserved(len)?;
        for i in 0..n {
            let (first, opacity) = self.pixel(i);
            out.push(eight_bits(self.gray_level(first, opacity)));
            if self.alpha.is_some() {
                out.push(eight_bits(opacity));
            }
        }
        Ok(if self.alpha.is_some() {
            image::GrayAlphaImage::from_raw(w, h, out).map(Into::into)
        } else {
            image::GrayImage::from_raw(w, h, out).map(Into::into)
        })
    }
}

/// Level `v`, 0 to 1, as an 8-bit sample.
fn eight_bits(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A TIFF whose samples after its color [`read_extra_samples`] reads, and how it reads them.
struct ExtraTiff<'a> {
    /// The decoder that gives `samples` samples of `bits` bits for each of the `n` pixels.
    d: ShownDecoder<'a>,
    width: u32,
    height: u32,
    n: usize,
    samples: usize,
    bits: u8,
    white_is_zero: bool,
    /// How many of a pixel's samples are its color.
    color: usize,
    /// The alpha's place among a pixel's extra samples, and whether it is associated.
    alpha: Option<(usize, bool)>,
}

/// How the extra samples of TIFF `bytes` are read; `None` for other images. Reads only its tags.
fn extra_tiff(bytes: &[u8]) -> Option<ExtraTiff<'_>> {
    use tiff::tags::Tag;
    let mut d = tiff_decoder(bytes)?;
    // The decoder gives no color type to a CMYK file that has six or more samples besides the
    // ones its ExtraSamples values count.
    let kind = d.colortype().ok();
    let (w, h) = d.dimensions().ok()?;
    // 0: white is zero, 1: black is zero (the two grayscales), 5: CMYK.
    let photometric = d.find_tag_unsigned::<u16>(Tag::PhotometricInterpretation).ok().flatten();
    let extras = extra_samples(&mut d);
    let named = named_extra_alpha(&extras);
    // (how many of a pixel's samples are its color, the alpha among the extra samples)
    let (colour, alpha) = match kind {
        Some(tiff::ColorType::CMYKA(8 | 16)) => (4, if extras.is_empty() { Some((0, false)) } else { named }),
        Some(tiff::ColorType::CMYK(8 | 16)) if named.is_some() => (4, named),
        // The image decoder reads a gray BigTIFF with its alpha, at its depth and with its profile.
        Some(tiff::ColorType::Multiband { bit_depth: 8 | 16, num_samples: 2.. })
            if matches!(photometric, Some(0 | 1)) && !crate::ppi::is_big_tiff(bytes) =>
        {
            (1, named)
        }
        None if photometric == Some(5) && has_legacy_cmyk_samples(&mut d, &extras) => (4, named),
        _ => return None,
    };
    // Their RGBA pixels, four bytes each, are held to the limit inks are held to.
    let n = usize::try_from(pixels(w, h)?).ok()?;
    // The decoder gives a CMYK pixel its inks and at most one extra sample, and doesn't read
    // white-is-zero gray with extra samples: those are read as black-is-zero gray, every sample.
    let given = kind.map_or(0, |k| usize::from(k.num_samples()));
    let (d, samples, bits) = if photometric == Some(0) || kind.is_none() || alpha.is_some_and(|(i, _)| colour + i >= given) {
        let mut d = tiff::decoder::Decoder::new(as_black_is_zero(bytes)?).ok()?;
        let tiff::ColorType::Multiband { bit_depth: bits @ (8 | 16), num_samples } = d.colortype().ok()? else { return None };
        (d, usize::from(num_samples), bits)
    } else {
        (d, given, kind?.bit_depth())
    };
    Some(ExtraTiff { d, width: w, height: h, n, samples, bits, white_is_zero: photometric == Some(0), color: colour, alpha })
}

/// Whether the readers of this module take TIFF `bytes` within `allowance` bytes. For a CMYK TIFF
/// or BigTIFF or a gray TIFF with 32-bit offsets, extra samples must fit with the RGBA pixels.
/// Inks read on their own are held to the allowance as they are decoded. The image decoder reads
/// gray BigTIFFs with extra samples within the usual allowance. Reads only the file's tags.
pub(crate) fn tiff_samples_fit(bytes: &[u8], allowance: u64) -> bool {
    if let Some(ExtraTiff { mut d, n, samples, bits, color, .. }) = extra_tiff(bytes) {
        // The reader of a CMYK image's inks and its alpha apart checks its fifth byte itself. Gray
        // samples that aren't read here, such as floating-point ones, are the image decoder's.
        return bytes_held(&mut d, n, samples, bits, 4).map_or(color == 1, |held| held <= allowance);
    }
    tiff_decoder(bytes).is_some_and(|mut d| matches!(d.colortype(), Ok(tiff::ColorType::Multiband { .. })) || cmyk_bits(bytes, &mut d).is_some())
}

/// The samples of the TIFF [`extra_tiff`] describes, within `most` bytes and
/// [`crate::raster_allowance`] with `output` bytes a pixel made of them. With `strict_alpha`, `None`
/// when the pixels don't have the alpha the file names.
fn read_extra_samples(bytes: &[u8], most: u64, output: u64, strict_alpha: bool) -> Option<Result<TiffExtraSamples, TooLarge>> {
    let ExtraTiff { d, width, height, n, samples, bits, white_is_zero, color, alpha } = extra_tiff(bytes)?;
    let mut d = with_output_room(d, bytes.len(), n, samples, bits, output, crate::raster_allowance(bytes).min(most))?;
    let data = match decode_samples(&mut d, n, samples)? {
        Ok(data) => data,
        Err(e) => return Some(Err(e)),
    };
    // (the alpha's sample in a pixel, is it associated?), when the pixel has that sample.
    let alpha = alpha.map(|(i, associated)| (color + i, associated));
    if strict_alpha && alpha.is_some_and(|(at, _)| at >= samples) {
        return None;
    }
    let alpha = alpha.filter(|(at, _)| *at < samples);
    Some(Ok(TiffExtraSamples { width, height, data, samples, white_is_zero, color, alpha }))
}

fn extra_samples_tiff_pixels(bytes: &[u8], rgb: impl Fn([f32; 4]) -> [f32; 3], keep_inks: bool) -> Option<Result<ExtraPixels, TooLarge>> {
    match read_extra_samples(bytes, u64::MAX, if keep_inks { INKS_AND_ALPHA } else { 4 }, keep_inks)? {
        Ok(image) => extra_pixels(&image, rgb, keep_inks),
        Err(e) => Some(Err(e)),
    }
}

/// The pixels of `image`: RGBA, its inks converted by `rgb`, or with `keep_inks` its inks and its
/// alpha apart. `None` when the size can't be counted.
fn extra_pixels(image: &TiffExtraSamples, rgb: impl Fn([f32; 4]) -> [f32; 3], keep_inks: bool) -> Option<Result<ExtraPixels, TooLarge>> {
    let n = usize::try_from(u64::from(image.width) * u64::from(image.height)).ok()?;
    let (mut out, mut alphas) = match (reserved(n.checked_mul(4)?), reserved(if keep_inks { n } else { 0 })) {
        (Ok(out), Ok(alphas)) => (out, alphas),
        (Err(e), _) | (_, Err(e)) => return Some(Err(e)),
    };
    for i in 0..n {
        let (first, alpha) = image.pixel(i);
        let opacity = eight_bits(alpha);
        let level = |s| image.level(first, s, alpha);
        if keep_inks {
            out.extend([level(0), level(1), level(2), level(3)].map(eight_bits));
            alphas.push(opacity);
            continue;
        }
        let [r, g, b] = match image.color {
            4 => rgb([level(0), level(1), level(2), level(3)]),
            _ => [image.gray_level(first, alpha); 3],
        };
        out.extend([r, g, b].map(eight_bits));
        out.push(opacity);
    }
    Some(Ok((image.width, image.height, out, alphas)))
}

/// Why a TIFF compressed with CCITT Group 3 wasn't read ([`group3_tiff_rgba`]).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum Group3Error {
    /// Its pixels would take more than [`crate::raster_allowance`] as RGBA, or than the free memory.
    #[error("an image of {w} × {h} pixels is too large to draw")]
    TooLarge { w: u32, h: u32 },
    /// A strip or tile ends before its last row or can't be decoded (it holds a code the decoder
    /// doesn't read, such as T.4's uncompressed mode, or a row of the wrong width), or a tile is
    /// larger than [`crate::raster_allowance`] allows as RGBA, or is wider than
    /// [`craft_stream_codecs::MAX_CCITT_COLUMNS`].
    #[error("could not decode image: {}", damage(*.0))]
    Damaged(craft_stream_codecs::CcittErrorKind),
}

/// What went wrong in a Group 3 strip or tile, as [`Group3Error::Damaged`] says it.
fn damage(kind: craft_stream_codecs::CcittErrorKind) -> &'static str {
    use craft_stream_codecs::CcittErrorKind as K;
    match kind {
        K::UnexpectedEof => "unexpected end of input",
        K::Overflow => "arithmetic overflow in position calculation",
        K::InvalidData => "invalid CCITT code sequence",
    }
}

/// The pixels of a 1-bit TIFF compressed with CCITT Group 3, which the image decoder doesn't read,
/// as RGBA. Compression 2 is modified Huffman coding with each row starting at a byte and no EOL
/// codes. Compression 3 is ITU-T T.4 coding with an EOL code before each row: one-dimensional rows,
/// or with T4Options bit 0, rows that a tag bit marks as one-dimensional or as coded against the
/// row above. Fill bits before an EOL are skipped. Rows in T.4's uncompressed mode (T4Options
/// bit 1) can't be decoded. Each strip or tile is coded on its own. White runs are 0 bits and black
/// runs are 1 bits, as libtiff writes them, and PhotometricInterpretation 0 shows 0 bits as white
/// and 1 shows them as black. FillOrder 2 (each byte's lowest bit first) is read too. Together, the
/// strips and tiles are read from at most as many bytes as the file has. `None` for other images;
/// an error when the pixels would take more than [`crate::raster_allowance`] or than the free
/// memory as RGBA, a tile is larger than that allowance, or a strip or tile can't be decoded or
/// ends before its last row.
pub fn group3_tiff_rgba(bytes: &[u8]) -> Option<Result<image::RgbaImage, Group3Error>> {
    group3_tiff_rgba_within(bytes, u64::MAX)
}

/// The pixels [`group3_tiff_rgba_within`] reads, as 8-bit gray in the memory of the RGBA ones.
pub fn group3_tiff_gray_within(bytes: &[u8], most: u64) -> Option<Result<image::GrayImage, Group3Error>> {
    let fax = match group3_tiff_rgba_within(bytes, most)? {
        Ok(fax) => fax,
        Err(e) => return Some(Err(e)),
    };
    let (w, h) = fax.dimensions();
    let mut pixels = fax.into_raw();
    let len = pixels.len() / 4;
    for i in 0..len {
        pixels[i] = pixels[4 * i];
    }
    pixels.truncate(len);
    pixels.shrink_to_fit();
    image::GrayImage::from_raw(w, h, pixels).map(Ok)
}

/// [`group3_tiff_rgba`], its image and its tiles within `most` bytes as RGBA when
/// [`crate::raster_allowance`] is more.
pub fn group3_tiff_rgba_within(bytes: &[u8], most: u64) -> Option<Result<image::RgbaImage, Group3Error>> {
    use craft_stream_codecs::{CcittErrorKind as DecodeError, CcittParams, decode_ccitt_raw};
    use tiff::tags::Tag;
    let (kind, mut d) = tiff(bytes)?;
    let compression = d.find_tag_unsigned::<u16>(Tag::Compression).ok().flatten()?;
    let (w, h) = d.dimensions().ok()?;
    if kind != tiff::ColorType::Gray(1) || !matches!(compression, 2 | 3) || w == 0 || h == 0 {
        return None;
    }
    // The level of a 0 bit (a white run): white when white is zero (0), black when black is zero (1).
    let zero = match d.find_tag_unsigned::<u16>(Tag::PhotometricInterpretation).ok().flatten() {
        Some(0) => u8::MAX,
        Some(1) => 0,
        _ => return None,
    };
    let most_pixels = crate::raster_allowance(bytes).min(most) / 4;
    if u64::from(w) * u64::from(h) > most_pixels {
        return Some(Err(Group3Error::TooLarge { w, h }));
    }
    let t4_options = d.find_tag_unsigned::<u32>(Tag::Unknown(292)).ok().flatten().unwrap_or(0);
    let lsb_first = d.find_tag_unsigned::<u16>(Tag::FillOrder).ok().flatten() == Some(2);
    // Each row's tag bit says how it is coded (K above 0), or every row is one-dimensional (K 0).
    let k = if compression == 3 && t4_options & 1 != 0 { 2 } else { 0 };
    // The width and height of each strip or tile, and the tags of their offsets and byte counts.
    let tiled = d.get_chunk_type() == tiff::decoder::ChunkType::Tile;
    let (cw, ch, offsets, counts) = if tiled {
        let tw = d.find_tag_unsigned::<u32>(Tag::TileWidth).ok().flatten().filter(|&v| v > 0)?;
        let th = d.find_tag_unsigned::<u32>(Tag::TileLength).ok().flatten().filter(|&v| v > 0)?;
        (tw, th, Tag::TileOffsets, Tag::TileByteCounts)
    } else {
        let rows = d.find_tag_unsigned::<u32>(Tag::RowsPerStrip).ok().flatten().filter(|&v| v > 0).map_or(h, |r| r.min(h));
        (w, rows, Tag::StripOffsets, Tag::StripByteCounts)
    };
    let damaged = |e: DecodeError| Some(Err(Group3Error::Damaged(e)));
    // A tile is held to the allowance the image is held to; a strip is no larger than the image.
    if u64::from(cw) * u64::from(ch) > most_pixels {
        return damaged(DecodeError::Overflow);
    }
    let offsets = d.find_tag_unsigned_vec::<u64>(offsets).ok().flatten().unwrap_or_default();
    let counts = d.find_tag_unsigned_vec::<u64>(counts).ok().flatten().unwrap_or_default();
    let across = w.div_ceil(cw);
    let chunks = u64::from(across) * u64::from(h.div_ceil(ch));
    if chunks > offsets.len().min(counts.len()) as u64 {
        return damaged(DecodeError::UnexpectedEof);
    }
    let chunks = (0..chunks).zip(offsets.iter().zip(&counts));
    let row_start = |i: u64| (i / u64::from(across)) as u32 * ch;
    // A tile is coded whole. The last strip only has the remaining rows.
    let chunk_rows = |y0: u32| if tiled { ch } else { ch.min(h - y0) };
    // Past the usual limit, memory is reserved only for strips or tiles long enough for their rows.
    if u64::from(w) * u64::from(h) > crate::MAX_RASTER_ALLOC / 4 {
        let row_bits = least_group3_row(cw, k != 0);
        let mut budget = bytes.len();
        for (i, (&offset, &count)) in chunks.clone() {
            let Some(data) = group3_chunk(bytes, offset, count, &mut budget) else {
                return damaged(DecodeError::UnexpectedEof);
            };
            if (data.len() as u64).saturating_mul(8) < u64::from(chunk_rows(row_start(i))) * row_bits {
                return damaged(DecodeError::UnexpectedEof);
            }
        }
    }
    let Ok(rgba_len) = usize::try_from(u64::from(w) * u64::from(h) * 4) else {
        return Some(Err(Group3Error::TooLarge { w, h }));
    };
    let Ok(mut rgba) = reserved(rgba_len) else { return Some(Err(Group3Error::TooLarge { w, h })) };
    let n = rgba_len / 4;
    rgba.resize(n, zero);
    let mut budget = bytes.len();
    for (i, (&offset, &count)) in chunks {
        let (x0, y0) = (u32::try_from(i % u64::from(across)).ok()? * cw, row_start(i));
        let Some(data) = group3_chunk(bytes, offset, count, &mut budget) else {
            return damaged(DecodeError::UnexpectedEof);
        };
        let data: std::borrow::Cow<[u8]> = if lsb_first { data.iter().map(|b| b.reverse_bits()).collect() } else { data.into() };
        let rows = chunk_rows(y0);
        let params = CcittParams {
            k,
            columns: i64::from(cw),
            rows: i64::from(rows),
            end_of_line: compression == 3,
            encoded_byte_align: compression == 2,
            end_of_block: compression == 3,
            // 1 bits are black runs, 0 bits white ones.
            black_is_1: true,
        };
        let Ok(out) = decode_ccitt_raw(&data, &params, rows) else {
            // Wider than the decoder reads.
            return damaged(DecodeError::Overflow);
        };
        if let Some(e) = out.error {
            return damaged(e);
        }
        // The data ended, or six EOL codes came, before the strip's or tile's last row.
        if out.rows_decoded < rows {
            return damaged(DecodeError::UnexpectedEof);
        }
        put_rows(&mut rgba, (w, h), (x0, y0), cw, &out.data, zero);
    }
    rgba.resize(rgba_len, 0);
    // Expand from the end so each write leaves the unread gray levels intact.
    for i in (0..n).rev() {
        let v = *rgba.get(i)?;
        let at = i * 4;
        rgba.get_mut(at..at + 4)?.copy_from_slice(&[v, v, v, u8::MAX]);
    }
    image::RgbaImage::from_raw(w, h, rgba).map(Ok)
}

/// The chunk bytes within the file and the remaining read budget.
fn group3_chunk<'a>(bytes: &'a [u8], offset: u64, count: u64, budget: &mut usize) -> Option<&'a [u8]> {
    let start = usize::try_from(offset).ok()?;
    let rest = bytes.get(start..)?;
    let len = usize::try_from(count).unwrap_or(usize::MAX).min(rest.len()).min(*budget);
    *budget -= len;
    rest.get(..len)
}

/// The fewest bits a Group 3 row of `columns` pixels is coded in. A one-dimensional row takes at
/// least a bit for 214 pixels: its longest run code, for 2,560 pixels, has 12 bits. A row coded
/// against the row above can take one bit at any width.
fn least_group3_row(columns: u32, two_dimensional: bool) -> u64 {
    if two_dimensional { 1 } else { u64::from(columns.div_ceil(214)) }
}

/// The decoded rows `packed` of a strip or tile of a Group 3 TIFF ([`group3_tiff_rgba`]), `columns`
/// wide, one bit a pixel (1 a black run's), put into `out`, the image's levels row by row, `size`
/// (width, height), from (`x0`, `y0`): a 0 bit as `zero` (the level of a white run), a 1 bit as the
/// other level. Pixels past the image's right or bottom edge (a tile's padding) are dropped.
fn put_rows(out: &mut [u8], size: (u32, u32), (x0, y0): (u32, u32), columns: u32, packed: &[u8], zero: u8) {
    let (width, height) = (size.0 as usize, size.1 as usize);
    let (x0, y0, columns) = (x0 as usize, y0 as usize, columns as usize);
    let stride = columns.div_ceil(8);
    if stride == 0 {
        return;
    }
    let across = columns.min(width.saturating_sub(x0));
    for (y, row) in packed.chunks(stride).enumerate() {
        let Some(at) = (y0 + y < height).then(|| (y0 + y) * width + x0) else { break };
        let Some(px) = out.get_mut(at..at + across) else { break };
        for (x, p) in px.iter_mut().enumerate() {
            let black = row.get(x / 8).is_some_and(|b| b & (0x80 >> (x % 8)) != 0);
            *p = if black { u8::MAX - zero } else { zero };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`super::extra_samples_tiff_rgba`] with the memory it needs.
    fn extra_samples_tiff_rgba(bytes: &[u8], rgb: impl Fn([f32; 4]) -> [f32; 3]) -> Option<image::RgbaImage> {
        super::extra_samples_tiff_rgba(bytes, rgb).expect("the memory for its samples")
    }

    /// [`super::stored_cmyk_tiff`] with the memory it needs.
    fn stored_cmyk_tiff(bytes: &[u8], ppi: Option<(f64, f64)>) -> Option<Vec<u8>> {
        super::stored_cmyk_tiff(bytes, ppi).expect("the memory for its inks")
    }

    /// [`super::tiff_source`] with the memory it needs.
    fn tiff_source(bytes: &[u8]) -> Option<CmykSource> {
        super::tiff_source(bytes).transpose().expect("the memory for its inks")
    }

    /// A CMYK TIFF of three pixels in one row that stores one plane per ink.
    fn planar_inks() -> Vec<u8> {
        let entries = [
            (256, 4, vec![3]),
            (257, 4, vec![1]),
            (258, 3, vec![8; 4]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![8, 11, 14, 17]),
            (277, 3, vec![4]),
            (278, 4, vec![1]),
            (279, 4, vec![3; 4]),
            (284, 3, vec![2]),
        ];
        tiff_file(false, &entries, &[255, 0, 12, 0, 255, 34, 7, 0, 56, 0, 0, 78])
    }

    /// A CMYK image is an error with one byte less than the memory for its samples or for the bytes
    /// stored for it, so no caller goes on to read it as RGB. With that memory it reads.
    #[test]
    fn a_cmyk_image_without_the_memory_for_its_inks_is_an_error() {
        use image::metadata::Orientation::Rotate90;
        // 12 bytes of ink each; the chunky file is longer than that, and is stored as it is.
        let planar = planar_inks();
        let chunky = stored_cmyk_tiff(&planar, None).expect("written with its inks together");
        let inks = tiff_inks(&chunky).unwrap().map(|inks| inks.data);
        assert_eq!(inks, Some(vec![255, 0, 7, 0, 0, 255, 0, 0, 12, 34, 56, 78]));
        assert!(chunky.len() > 12);
        for (what, file) in [("planar", &planar), ("chunky", &chunky)] {
            assert_eq!(with_image_room(11, || super::stored_cmyk_tiff(file, None)), Err(TooLarge), "{what}: its samples");
            assert_eq!(with_image_room(11, || super::turned_cmyk(file, Rotate90, None)), Err(TooLarge), "{what}: turned");
            assert_eq!(with_image_room(12, || super::turned_cmyk(file, Rotate90, None)).unwrap().unwrap().1, (1, 3), "{what}: turned");
        }
        assert_eq!(with_image_room(12, || super::stored_cmyk_tiff(&planar, None)), Ok(Some(chunky.clone())), "planar");
        assert_eq!(with_image_room(chunky.len() - 1, || super::stored_cmyk_tiff(&chunky, None)), Err(TooLarge), "chunky: its bytes");
        assert_eq!(with_image_room(chunky.len(), || super::stored_cmyk_tiff(&chunky, None)), Ok(Some(chunky.clone())), "chunky");
        // A CMYK JPEG, whose size its frame header gives.
        let mut jpg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpg, 100).encode(&[10; 16 * 8 * 4], 16, 8, jpeg_encoder::ColorType::Cmyk).unwrap();
        assert_eq!(with_image_room(16 * 8 * 4 - 1, || super::turned_cmyk(&jpg, Rotate90, None)), Err(TooLarge), "JPEG");
        assert_eq!(with_image_room(16 * 8 * 4, || super::turned_cmyk(&jpg, Rotate90, None)).unwrap().unwrap().1, (8, 16), "JPEG");
        let blob = ImageBlob::new("image/jpeg", jpg);
        assert_eq!(with_image_room(16 * 8 * 4 - 1, || blob.try_cmyk()), Err(TooLarge), "a stored JPEG");
        assert_eq!(with_image_room(16 * 8 * 4 - 1, || blob.cmyk()), None, "a stored image reads without its inks");
        assert!(blob.cmyk().is_some());
    }

    /// Recoloring a CMYK image without the memory for its inks leaves it alone: read as RGB, it
    /// would come back without them.
    #[test]
    fn a_cmyk_image_without_the_memory_for_its_inks_is_not_recolored_as_rgb() {
        use vectorcraft_color::Color;
        let inks = Inks::new(2, 1, vec![255, 0, 0, 0, 0, 255, 0, 0]).unwrap();
        let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
        let black = |_: Color| Color::cmyk(0.0, 0.0, 0.0, 1.0);
        assert!(with_image_room(7, || blob.map_colors(false, black)).is_none());
        let recolored = blob.map_colors(false, black).and_then(|blob| blob.cmyk());
        assert_eq!(recolored.map(|inks| inks.data), Some(vec![0, 0, 0, 255, 0, 0, 0, 255]));
    }

    /// Only the codec's failed allocations count as an image too large for the memory: a file past
    /// one of its own limits still goes to the other readers.
    #[test]
    fn a_codec_limit_is_not_a_failed_allocation() {
        let limit = |why: &str| refused_memory(&craft_image_codecs::CodecError::LimitExceeded(why.into()));
        assert!(limit("cannot allocate 12 bytes for the image"));
        assert!(!limit("a 300000000 byte strip or tile"));
        assert!(!refused_memory(&craft_image_codecs::CodecError::InvalidImage("cannot allocate".into())));
    }

    /// A CMYK JPEG whose inks fit but whose decoder is refused memory of its own is too large, not a
    /// file without inks. One past the decoder's limits has no inks to give, as a damaged one.
    #[test]
    fn a_cmyk_jpeg_whose_decoder_is_refused_memory_is_an_error() {
        use craft_image_codecs::CodecError::{InvalidImage, LimitExceeded};
        let mut jpg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpg, 100).encode(&[10; 16 * 8 * 4], 16, 8, jpeg_encoder::ColorType::Cmyk).unwrap();
        let read = |e| with_image_room(16 * 8 * 4, || jpeg_inks_from(&jpg, |_, _| Err(e)));
        assert_eq!(read(LimitExceeded("cannot allocate 1024 elements for the image".into())), Some(Err(TooLarge)));
        assert_eq!(read(LimitExceeded("1024 bytes exceed max_alloc 512".into())), None, "a limit");
        assert_eq!(read(InvalidImage("JPEG inks: no size".into())), None, "damaged");
        let inks = with_image_room(16 * 8 * 4, || jpeg_inks(&jpg)).unwrap().unwrap();
        assert_eq!((inks.width, inks.height, inks.data.len()), (16, 8, 16 * 8 * 4));
    }

    /// 16-bit inks take twice the memory, as read and as written.
    #[test]
    fn sixteen_bit_inks_without_their_memory_are_an_error() {
        let samples = Samples::Sixteen(vec![1000, 0, 65_535, 7]);
        assert_eq!(with_image_room(7, || write_cmyk_tiff(1, 1, samples.clone(), None, None)), Some(Err(TooLarge)), "written");
        let tiff = with_image_room(8, || write_cmyk_tiff(1, 1, samples.clone(), None, None)).unwrap().unwrap();
        assert_eq!(with_image_room(7, || super::turned_cmyk(&tiff, image::metadata::Orientation::Rotate90, None)), Err(TooLarge), "read");
        assert!(tiff_source(&tiff).is_some_and(|source| source.samples == samples), "read with its memory");
        let blob = ImageBlob::new("image/tiff", tiff);
        assert_eq!(with_image_room(7, || blob.cmyk()), None, "a stored image reads without its inks");
        assert!(blob.cmyk().is_some());
    }

    /// An uncompressed 16-bit CMYK TIFF 2 pixels wide of `samples`, `rows` rows to a strip; the bytes
    /// of the last strip may be `missing` from the file's end.
    fn deep_strips(samples: &[u16], rows: usize, missing: usize) -> Vec<u8> {
        let strip = 16 * rows;
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let (count, height) = (bytes.len().div_ceil(strip), bytes.len() / 16);
        // The directory comes first, so that a file cut short still has it.
        let at = 8 + 2 + 9 * 12 + 4;
        let (bits, offsets) = (at, at + 8);
        let (counts, data) = (offsets + 4 * count, offsets + 8 * count);
        let starts: Vec<usize> = (0..count).map(|i| data + i * strip).collect();
        let sizes: Vec<usize> = (0..count).map(|i| strip.min(bytes.len() - i * strip)).collect();
        // One value sits in the entry itself.
        let place = |values: &[usize], at: usize| if let [one] = values { *one } else { at };
        let entries = [
            (256, 4, 1, 2),
            (257, 4, 1, height),
            (258, 3, 4, bits),
            (259, 3, 1, 1),
            (262, 3, 1, 5),
            (273, 4, count, place(&starts, offsets)),
            (277, 3, 1, 4),
            (278, 4, 1, rows),
            (279, 4, count, place(&sizes, counts)),
        ];
        let word = |v: usize| u32::try_from(v).unwrap().to_le_bytes();
        let mut file = b"II*\0\x08\0\0\0\x09\0".to_vec();
        for (tag, kind, n, value) in entries {
            file.extend([u16::to_le_bytes(tag), u16::to_le_bytes(kind)].concat());
            file.extend([word(n), word(value)].concat());
        }
        file.extend([0; 4]);
        file.extend([16, 0].repeat(4));
        file.extend(starts.iter().chain(&sizes).flat_map(|&v| word(v)));
        file.extend(bytes);
        file.truncate(file.len() - missing);
        file
    }

    /// The 8-bit inks of a 16-bit TIFF in strips are read a strip at a time: only the inks are asked
    /// for, and reading them holds no more than the inks and the pixels shown from them, 8 bytes a
    /// pixel. A TIFF of one strip is decoded whole, 8 bytes a pixel beside the inks.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn sixteen_bit_inks_are_counted_as_they_are_read() {
        let samples: Vec<u16> = [0, 128, 129, 385, 386, 1000, 32_768, 65_535].into_iter().cycle().take(8 * 4).collect();
        let inks = Inks::new(2, 4, [0, 0, 1, 1, 2, 4, 128, 255].repeat(4)).unwrap();
        for (rows, asked, held) in [(1, 8 * 4, 8 * 8), (4, 8 * (8 + 4), 8 * 12)] {
            let blob = ImageBlob::new("image/tiff", deep_strips(&samples, rows, 0));
            assert!(blob.is_cmyk16());
            BYTES_ASKED.set(0);
            assert_eq!(blob.try_cmyk(), Ok(Some(inks.clone())), "{rows} rows a strip");
            assert_eq!(BYTES_ASKED.get(), asked, "{rows} rows a strip");
            assert_eq!(blob.inks_memory(), Some(held), "{rows} rows a strip");
            assert_eq!(with_image_room(8 * 4 - 1, || blob.try_cmyk()), Err(TooLarge), "{rows} rows a strip");
        }
        assert_eq!(ImageBlob::cmyk_tiff(&inks).unwrap().inks_memory(), Some(8 * 4), "8-bit inks");
    }

    /// The samples of a 2 × 64 image, 1,024 bytes at 16 bits, and its inks.
    #[cfg(target_pointer_width = "64")]
    fn tall_inks() -> (Vec<u16>, Inks) {
        let eight: Vec<u8> = (0..2 * 64 * 4).map(|i| (i * 7 % 256) as u8).collect();
        (eight.iter().map(|v| u16::from(*v) * 257).collect(), Inks::new(2, 64, eight).unwrap())
    }

    /// [`InkRows`] gives the inks [`ImageBlob::cmyk`] does, in order, also when the image is past the
    /// limit; reading ends when the callback breaks, and a file cut short is refused.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn ink_rows_give_the_inks_of_the_whole_image() {
        let (samples, inks) = tall_inks();
        let read = |file: &[u8], calls: usize| {
            crate::with_max_raster_alloc(512, || {
                let rows = InkRows::open(file)?;
                assert_eq!((rows.size(), rows.pixels_at_once()), ((2, 64), 2 * 12));
                assert!(rows.held() < 1 << 20, "peak bytes: {}", rows.held());
                let (mut read, mut left) = (Vec::<u8>::new(), calls);
                let end = rows.read(|top, part| {
                    assert_eq!(top as usize * 8, read.len(), "the next row");
                    read.extend(part.as_flattened());
                    left -= 1;
                    if left == 0 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
                });
                end.map(|end| end.map(|()| read))
            })
        };
        let file = deep_strips(&samples, 2, 0);
        assert_eq!(read(&file, 100), Some(Ok(inks.data.clone())));
        let first = read(&file, 1).unwrap().unwrap();
        assert!(first.len() < inks.data.len() && inks.data.starts_with(&first), "{} bytes", first.len());
        let short = deep_strips(&samples, 2, 1);
        assert_eq!(read(&short, 1), Some(Ok(first)));
        assert_eq!(read(&short, 100), None, "cut short");
        assert_eq!(read(&deep_strips(&samples, 64, 0), 100), None, "a strip past the limit");
        let eight = ImageBlob::cmyk_tiff(&Inks::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).unwrap()).unwrap();
        let mut seen = Vec::new();
        let end = InkRows::open(&eight.bytes).unwrap().read(|top, part| {
            seen.push((top, part.to_vec()));
            ControlFlow::Continue(())
        });
        assert_eq!((end, seen), (Some(Ok(())), vec![(0, vec![[1, 2, 3, 4], [5, 6, 7, 8]])]));
    }

    /// Images without inks to read in parts aren't opened: those with alpha, and other images.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn ink_rows_open_only_opaque_cmyk_tiffs() {
        let rgb = craft_image_codecs::Image::from_u8(2, 1, craft_image_codecs::ChannelLayout::Rgb, vec![9; 6]).unwrap();
        let rgb = craft_image_codecs::encode(&rgb, craft_image_codecs::Format::Tiff, &Default::default()).unwrap();
        assert!(InkRows::open(&rgb).is_none());
        assert!(InkRows::open(b"II*\0").is_none());
        let alpha = cmyk_header(2, 7, 8, &[2, 0, 0]);
        assert!(InkRows::open(&alpha).is_none());
        assert!(tiff_inks_past(&rgb, 8, 0).is_none());
    }

    /// A CMYK TIFF past the limit is stored as it is when its inks can be read a group of strips at a
    /// time; not when a strip is past the limit, when it is cut short, or after a cancel.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn a_cmyk_tiff_past_the_limit_is_stored_when_its_strips_are_within_it() {
        let (samples, _) = tall_inks();
        let kept = |file: &[u8]| crate::with_max_raster_alloc(512, || super::stored_cmyk_tiff(file, None));
        let file = deep_strips(&samples, 2, 0);
        let read_whole = |file| crate::with_max_raster_alloc(512, || ImageBlob::new("image/tiff", file).try_cmyk());
        assert_eq!(read_whole(file.clone()), Err(TooLarge), "read in parts");
        assert_eq!(read_whole(deep_strips(&samples, 64, 0)), Ok(None), "a strip past the limit");
        assert_eq!(kept(&file), Ok(Some(file.clone())));
        assert_eq!(kept(&deep_strips(&samples, 64, 0)), Ok(None), "a strip past the limit");
        assert_eq!(kept(&deep_strips(&samples, 2, 1)), Ok(None), "cut short");
        let token = crate::cancel::CancelToken::new();
        token.cancel();
        CMYK_TIFF_PIXELS_STARTED.with(|count| count.set(0));
        assert_eq!(crate::cancel::scope(&token, None, || kept(&file)), Ok(None), "canceled");
        assert_eq!(crate::source::with_free(Some(0), None, || kept(&file)), Err(TooLarge), "no free memory");
        assert_eq!(CMYK_TIFF_PIXELS_STARTED.with(std::cell::Cell::get), 0, "before decoding pixels");
        let past = |drawn, allowance| crate::with_max_raster_alloc(1 << 20, || tiff_inks_past(&file, drawn, allowance));
        assert_eq!([past(8, 1024), past(8, 1023)], [Some(((2, 64), false)), Some(((2, 64), true))]);
        let whole = crate::with_max_raster_alloc(512, || tiff_inks_past(&file, 8, 1024));
        assert_eq!(whole, Some(((2, 64), true)), "its samples are past the limit");
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn cancelling_after_the_first_group_discards_the_cmyk_tiff() {
        let (samples, _) = tall_inks();
        let file = deep_strips(&samples, 2, 0);
        let token = crate::cancel::CancelToken::new();
        CANCEL_AFTER_INK_ROWS.set(Some(token.clone()));
        let kept = crate::cancel::scope(&token, None, || crate::with_max_raster_alloc(512, || kept_cmyk_tiff(&file, None)));
        assert!(token.is_cancelled(), "the first group reached the callback");
        assert_eq!(kept, Ok(None));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn ink_rows_match_the_whole_image_across_partial_tiles() {
        let (width, height, tile) = (35u64, 65u64, 16u64);
        let (cols, rows) = (width.div_ceil(tile), height.div_ceil(tile));
        let tile_bytes = tile * tile * 4;
        let data: Vec<u8> = (0..cols * rows)
            .flat_map(|i| (0..tile * tile).flat_map(move |p| [(i % cols * tile + p % tile) as u8, (i / cols * tile + p / tile) as u8, i as u8, 100]))
            .collect();
        let entries = [
            (256, 4, vec![width]),
            (257, 4, vec![height]),
            (258, 3, vec![8; 4]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (277, 3, vec![4]),
            (322, 4, vec![tile]),
            (323, 4, vec![tile]),
            (324, 4, (0..cols * rows).map(|i| 8 + i * tile_bytes).collect()),
            (325, 4, vec![tile_bytes; (cols * rows) as usize]),
        ];
        let blob = ImageBlob::new("image/tiff", tiff_file(false, &entries, &data));
        let whole = crate::with_max_raster_alloc(16_000, || blob.try_cmyk()).unwrap().unwrap();
        let mut read = Vec::new();
        crate::with_max_raster_alloc(8_800, || {
            assert_eq!(blob.try_cmyk(), Err(TooLarge));
            let rows = InkRows::open(&blob.bytes).unwrap();
            assert_eq!(rows.size(), (whole.width, whole.height));
            assert_eq!(
                rows.read(|top, part| {
                    assert_eq!(top as u64 * width * 4, read.len() as u64);
                    read.extend_from_slice(part.as_flattened());
                    ControlFlow::Continue(())
                }),
                Some(Ok(()))
            );
        });
        assert_eq!(read, whole.data);
    }

    /// Strips of 32-bit samples are decoded beside the group of rows they fill: the groups are made
    /// small enough that both take no more than the 8-bit inks. Strips of 16-bit samples are decoded
    /// in place.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn strips_decoded_beside_their_rows_are_read_in_smaller_groups() {
        let rows = 4096u32;
        let samples = [257u32, 514, 771, 1028].map(|sample| sample << 16).repeat(rows as usize);
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new(&mut file)
            .unwrap()
            .with_compression(tiff::encoder::Compression::Deflate(tiff::encoder::DeflateLevel::Best));
        let mut image = enc.new_image::<tiff::encoder::colortype::CMYK32>(1, rows).unwrap();
        image.rows_per_strip(2).unwrap();
        image.write_data(&samples).unwrap();
        let file = file.into_inner();
        let page = cmyk_page(&file).unwrap();
        let read = deep_read(&file, page.index, page.deep_size().unwrap());
        let bands = read.bands.expect("read in groups");
        let (scratch, group) = (bands.decode_scratch_bytes(), bands.group_bytes().unwrap() as u64);
        assert!(scratch > 0 && scratch + group <= u64::from(rows) * 4, "{scratch} and {group} bytes");
        assert_eq!(read.held, u64::from(rows) * 8);
        assert_eq!(page_inks(&file), Some(Ok(Inks::new(1, rows, [1, 2, 3, 4].repeat(rows as usize)).unwrap())));
    }

    /// Two Deflate strips of samples that don't compress take more bytes than the 8-bit inks each:
    /// the image is decoded whole, and keeps its inks.
    #[test]
    fn sixteen_bit_strips_larger_than_the_inks_are_read_whole() {
        let samples: [u16; 8] = [0x1234, 0xA7F1, 0x5E09, 0xC3B8, 0x0D62, 0x9F4B, 0x71E6, 0xE85D];
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new(&mut file)
            .unwrap()
            .with_compression(tiff::encoder::Compression::Deflate(tiff::encoder::DeflateLevel::Best));
        let mut image = enc.new_image::<tiff::encoder::colortype::CMYK16>(1, 2).unwrap();
        image.rows_per_strip(1).unwrap();
        image.write_data(&samples).unwrap();
        let blob = ImageBlob::new("image/tiff", file.into_inner());
        assert_eq!(blob.try_cmyk().unwrap().map(|inks| inks.data), eight_bit(&samples).ok());
        assert_eq!(blob.inks_memory(), Some(2 * 12));
    }

    /// The ICC profile and the other metadata of a 16-bit CMYK TIFF are held beside its samples when
    /// it is decoded whole, and beside the inks and a group of rows when it is read in groups. They
    /// count when they take more than the inks made afterwards or the pixels shown from them.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn sixteen_bit_inks_count_the_metadata_held_while_they_are_read() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, TiffCompression, encode};
        // PackBits gives each row a strip.
        let options = EncodeOptions { tiff_compression: TiffCompression::PackBits, ..Default::default() };
        let file = |rows: u32, icc: usize, resources: usize| {
            let samples = [9_421, 50_387, 31_744, 61_153].repeat(100 * rows as usize);
            let mut image = Image::from_u16(100, rows, ChannelLayout::Cmyk, &samples).unwrap();
            image.icc = Some(vec![7; icc]);
            image.meta.photoshop_resources = Some(vec![9; resources]);
            encode(&image, Format::Tiff, &options).unwrap()
        };
        let read = |file: &[u8]| {
            let page = cmyk_page(file).unwrap();
            let DeepRead { bands, held } = deep_read(file, page.index, page.deep_size().unwrap());
            assert_eq!(ImageBlob::new("image/tiff", file.to_vec()).inks_memory(), Some(held));
            (bands.map(|bands| bands.decode_scratch_bytes() + bands.group_bytes().unwrap() as u64), held)
        };
        // One strip: 8 bytes a pixel decoded, and the larger of the inks and the metadata.
        assert_eq!(read(&file(1, 300, 100)), (None, 100 * 12));
        assert_eq!(read(&file(1, 300, 101)), (None, 100 * 8 + 401));
        assert_eq!(read(&file(1, 1 << 20, 0)), (None, 100 * 8 + (1 << 20)));
        // Four strips: the inks, a group of rows and the metadata.
        let (beside, held) = read(&file(4, 1 << 20, 500));
        assert_eq!(held, 400 * 4 + beside.expect("read in groups") + (1 << 20) + 500);
    }

    /// The copies of tag values made while the metadata of a 16-bit CMYK TIFF is read count beside the
    /// decoded samples when it is decoded whole, and by themselves when it is read in groups of rows:
    /// five times the EXIF block, or the descriptive tags of a file without one.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn sixteen_bit_inks_count_the_copies_made_while_the_metadata_is_read() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, Limits, TiffBands, TiffCompression, encode};
        // PackBits gives each row a strip.
        let options = EncodeOptions { tiff_compression: TiffCompression::PackBits, ..Default::default() };
        // An EXIF block whose IFD0 points to an Exif directory with a maker note alone.
        const NOTE: u32 = 1 << 20;
        let mut exif = b"II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend([34665u16.to_le_bytes(), 4u16.to_le_bytes()].concat());
        exif.extend([1u32, 26, 0].map(u32::to_le_bytes).concat());
        exif.extend([1u16, 37500, 7].map(u16::to_le_bytes).concat());
        exif.extend([NOTE, 44, 0].map(u32::to_le_bytes).concat());
        exif.resize(44 + NOTE as usize, 5);
        let file = |rows: u32, exif: Option<&[u8]>, description: Option<String>| {
            let samples = [9_421, 50_387, 31_744, 61_153].repeat(100 * rows as usize);
            let mut image = Image::from_u16(100, rows, ChannelLayout::Cmyk, &samples).unwrap();
            image.meta.exif = exif.map(<[u8]>::to_vec);
            image.meta.text.extend(description.map(|text| ("Description".to_owned(), text)));
            encode(&image, Format::Tiff, &options).unwrap()
        };
        let read = |file: &[u8]| {
            let kept = TiffBands::open(file, None, &Limits::default()).unwrap().meta;
            let page = cmyk_page(file).unwrap();
            let DeepRead { bands, held } = deep_read(file, page.index, page.deep_size().unwrap());
            assert_eq!(ImageBlob::new("image/tiff", file.to_vec()).inks_memory(), Some(held));
            (bands.is_some(), kept.exif.map_or(0, |block| block.len() as u64), held)
        };
        let block = 44 + u64::from(NOTE);
        // One strip: 8 bytes a pixel decoded, the block and the copies.
        assert_eq!(read(&file(1, Some(&exif), None)), (false, block, 100 * 8 + 6 * block));
        // Four strips: the file is opened before there is memory for the inks and a group of rows.
        assert_eq!(read(&file(4, Some(&exif), None)), (true, block, 6 * block));
        // A description, its key and its copy with the zero that ends it.
        let mut described = file(1, None, Some("a".repeat(5000)));
        assert_eq!(read(&described), (false, 0, 100 * 8 + 5000 + 11 + 5001));
        // The copy holds as much when the text is one letter and zeros.
        let at = described.windows(5000).position(|text| text == [b'a'; 5000]).unwrap();
        described[at + 1..at + 5000].fill(0);
        assert_eq!(read(&described), (false, 0, 100 * 8 + 1 + 11 + 5001));
        // The codec makes no copy of a description past its limit of 4 MiB.
        assert_eq!(read(&file(1, None, Some("a".repeat(5 << 20)))), (false, 0, 100 * 8 + (5 << 20) + 11));
    }

    /// The codec copies the descriptive tags of the file's first directory alone, so those of an image
    /// after a reduced copy count once, as the text they give.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn sixteen_bit_inks_count_no_copies_for_an_image_after_a_reduced_copy() {
        use tiff::encoder::colortype::{CMYK8, CMYK16};
        let file = |after_a_copy: bool| {
            pages(|enc| {
                if after_a_copy {
                    add_page::<CMYK8>(enc, &PageTags { subfile: 1, ..PageTags::default() }, &[0, 200, 0, 0]);
                }
                let mut image = enc.new_image::<CMYK16>(1, 1).unwrap();
                image.encoder().write_tag(tiff::tags::Tag::ImageDescription, "a".repeat(500).as_str()).unwrap();
                image.write_data(&[9_421, 50_387, 31_744, 61_153]).unwrap();
            })
        };
        // The samples, the text and its key.
        let text = 8 + 500 + 11;
        assert_eq!(ImageBlob::new("image/tiff", file(true)).inks_memory(), Some(text));
        assert_eq!(ImageBlob::new("image/tiff", file(false)).inks_memory(), Some(text + 501));
    }

    /// Interleaved samples peak during decoding. Separate planes peak when the extra samples are split.
    #[test]
    fn sixteen_bit_inks_count_the_largest_extra_sample_phase() {
        let samples: [u16; 7] = [0, 257, 514, 771, 1028, 1285, 1542];
        let interleaved = extras_tiff::<Cmyk7x16>(&[0, 0, 0], &samples);
        let planar = tiff_file(
            false,
            &[
                (256, 4, vec![1]),
                (257, 4, vec![1]),
                (258, 3, vec![16; 7]),
                (259, 3, vec![1]),
                (262, 3, vec![5]),
                (273, 4, (0..7).map(|i| 8 + 2 * i).collect()),
                (277, 3, vec![7]),
                (278, 4, vec![1]),
                (279, 4, vec![2; 7]),
                (284, 3, vec![2]),
                (338, 3, vec![0; 3]),
            ],
            &samples.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<_>>(),
        );
        for (file, held) in [(interleaved, 8 + 14 + 6), (planar, 8 + 2 * 6)] {
            let page = cmyk_page(&file).unwrap();
            let read = deep_read(&file, page.index, page.deep_size().unwrap());
            assert!(read.bands.is_none());
            assert_eq!(read.held, held);
            assert_eq!(page_inks(&file), Some(Ok(Inks::new(1, 1, vec![0, 1, 2, 3]).unwrap())));
        }
    }

    /// Extra samples that don't fit the limit beside the inks are dropped by the decoder, and not
    /// counted.
    #[test]
    fn sixteen_bit_inks_count_only_the_extra_samples_the_decoder_keeps() {
        let file = extras_tiff::<Cmyk7x16>(&[0, 0, 0], &[0; 7]);
        let page = cmyk_page(&file).unwrap();
        let size = page.deep_size().unwrap();
        let with_extras = 8 + 2 * 6;
        for (limit, extras, peak) in [(with_extras - 1, 0, 8 + 14), (with_extras, 3, 8 + 14 + 6)] {
            crate::with_max_raster_alloc(limit, || {
                let read = deep_read(&file, page.index, size);
                assert!(read.bands.is_none());
                let image = decoded_tiff(&file, &page, read.held).unwrap().unwrap();
                assert_eq!(image.meta.extra_samples.len(), extras);
                assert_eq!(read.held, peak);
            });
        }
    }

    /// A planar 16-bit TIFF cut short in the plane of its extra sample has no inks. Reading it in groups
    /// of rows would leave that plane out and miss the cut, so it is read whole.
    #[test]
    fn a_cut_short_extra_plane_has_no_inks() {
        let entries = |offsets: Vec<u64>| {
            [
                (256, 4, vec![1]),
                (257, 4, vec![7]),
                (258, 3, vec![16; 5]),
                (259, 3, vec![1]),
                (262, 3, vec![5]),
                (273, 4, offsets),
                (277, 3, vec![5]),
                (278, 4, vec![2]),
                (279, 4, [4, 4, 4, 2].repeat(5)),
                (284, 3, vec![2]),
                (338, 3, vec![0]),
            ]
        };
        let samples: Vec<u8> = [257u16, 514, 771, 1028, 1285].into_iter().flat_map(|sample| sample.to_le_bytes().repeat(7)).collect();
        let (data, last_strip) = samples.split_last_chunk::<2>().unwrap();
        let mut offsets: Vec<u64> = (0..5).flat_map(|plane| (0..4).map(move |strip| 8 + 14 * plane + 4 * strip)).collect();
        // The final strip follows the directory so cutting it short leaves the tags intact.
        *offsets.last_mut().unwrap() = tiff_file(false, &entries(offsets.clone()), data).len() as u64;
        let mut file = tiff_file(false, &entries(offsets), data);
        file.extend(last_strip);
        let inks = Inks::new(1, 7, [1, 2, 3, 4].repeat(7)).unwrap();
        assert_eq!(page_inks(&file), Some(Ok(inks.clone())));
        file.pop().unwrap();
        assert_eq!(page_inks(&file), None);

        let page = cmyk_page(&file).unwrap();
        let mut bands = craft_image_codecs::TiffBands::open(&file, Some(page.index), &Default::default()).unwrap();
        assert_eq!(banded_inks(&mut bands), Some(Ok(inks)), "the cut is missed in groups of rows");
        assert!(has_extra_planes(&file));
        assert!(!has_extra_planes(&extras_tiff::<Cmyk7x16>(&[0, 0, 0], &[0; 7])), "its samples are together");
        assert!(!has_extra_planes(&planar_inks()), "a plane for each ink");
    }

    /// A 16-bit TIFF whose last strip is cut short has no inks, however it is read. One whose samples
    /// are past the limit isn't decoded.
    #[test]
    fn a_cut_short_sixteen_bit_tiff_has_no_inks() {
        let samples = [1000; 8 * 4];
        for rows in [1, 4] {
            assert_eq!(ImageBlob::new("image/tiff", deep_strips(&samples, rows, 1)).try_cmyk(), Ok(None), "{rows} rows a strip");
            let whole = deep_strips(&samples, rows, 0);
            let read = |max| crate::with_max_raster_alloc(max, || page_inks(&whole).map(|inks| inks.is_ok()));
            assert_eq!(read(8 * 8), Some(true), "{rows} rows a strip");
            assert_eq!(read(8 * 8 - 1), None, "{rows} rows a strip");
        }
    }

    /// A CMYK TIFF with alpha holds its samples, its inks and its alpha: 12 bytes and 5 a pixel for six
    /// 16-bit samples. One past the reader's limit isn't decoded, so it counts nothing.
    #[test]
    fn inks_with_alpha_are_counted_with_their_samples() {
        let blob = |extra: [u16; 2]| ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x16>(&extra, &[0; 6]));
        assert!(blob([0, 1]).is_cmyk() && blob([0, 0]).is_cmyk());
        let held = |max| crate::with_max_raster_alloc(max, || blob([0, 1]).inks_memory());
        assert_eq!([held(12 + 5), held(12 + 5 - 1)], [Some(12 + 5), None]);
        let read = |max| crate::with_max_raster_alloc(max, || super::extra_samples_tiff_inks(&blob([0, 1]).bytes).is_ok());
        assert_eq!([read(12 + 5), read(12 + 5 - 1)], [true, false]);
        let past = |extra, max| crate::with_max_raster_alloc(max, || blob(extra).alpha_inks_past_limit());
        // Three bytes hold no pixel of four inks, so the image's size alone is past the limit.
        assert_eq!([past([0, 1], 12 + 5), past([0, 1], 12 + 5 - 1), past([0, 1], 3)], [false, true, true]);
        assert!(!past([0, 0], 12 + 5 - 1), "without alpha");
        assert!(blob([0, 0]).inks_memory().is_some());

        // Eight 8-bit samples with two ExtraSamples values: the decoder gives the file no color type.
        let legacy = ImageBlob::new("image/tiff", extras_tiff::<Cmyk8x8>(&[0, 2], &[0, 255, 0, 0, 11, 128, 17, 23]));
        assert_eq!(legacy.header_size(), None);
        let past = |max| crate::with_max_raster_alloc(max, || legacy.alpha_inks_past_limit());
        assert_eq!([past(8 + 5), past(8 + 5 - 1), past(3)], [false, true, true]);

        // One plane for each 16-bit sample: the planes are freed before the inks are made.
        let entries = [
            (256, 4, vec![1]),
            (257, 4, vec![1]),
            (258, 3, vec![16; 5]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![8, 10, 12, 14, 16]),
            (277, 3, vec![5]),
            (278, 4, vec![1]),
            (279, 4, vec![2; 5]),
            (284, 3, vec![2]),
            (338, 3, vec![2]),
        ];
        let planar = ImageBlob::new("image/tiff", tiff_file(false, &entries, &[1, 1, 2, 2, 3, 3, 4, 4, 255, 255]));
        assert_eq!(super::extra_samples_tiff_inks(&planar.bytes), Ok(Some((Inks::new(1, 1, vec![1, 2, 3, 4]).unwrap(), vec![255]))));
        assert_eq!(planar.inks_memory(), Some(10 + 10));
    }

    /// A TIFF of `entries` and `data` whose ICC profile is declared larger than one is read, so that
    /// only [`legacy_tiff_samples`] reads its inks: it reads the pixel tags alone.
    fn oversized_icc_tiff(entries: &[(u16, u16, Vec<u64>)], data: &[u8]) -> Vec<u8> {
        let entries = [entries, &[(34675, 7, vec![0; 5])]].concat();
        let mut tiff = tiff_file(false, &entries, data);
        let count_at = 8 + data.len() + 2 + (entries.len() - 1) * 12 + 4;
        tiff[count_at..count_at + 4].copy_from_slice(&u32::try_from(MAX_TIFF_ICC + 1).unwrap().to_le_bytes());
        assert!(oversized_shown_metadata(&tiff));
        assert!(tiff_source(&tiff).is_none());
        tiff
    }

    /// The TIFFs only the older reader takes count its samples, with what is held beside them: the
    /// copy that puts planes together, or the 8-bit inks of 16-bit samples. Samples past that
    /// reader's limit of 256 MiB are not read, and count as the inks alone.
    #[test]
    fn inks_read_by_the_older_reader_are_counted_with_its_samples() {
        let entries = |width: u64, height: u64, bits: u64, planar: bool| {
            let strip = width * height * bits / 8 * if planar { 1 } else { 4 };
            let strips = if planar { 4 } else { 1 };
            vec![
                (256, 4, vec![width]),
                (257, 4, vec![height]),
                (258, 3, vec![bits; 4]),
                (259, 3, vec![1]),
                (262, 3, vec![5]),
                (273, 4, (0..strips).map(|i| 8 + i * strip).collect()),
                (277, 3, vec![4]),
                (278, 4, vec![height]),
                (279, 4, vec![strip; strips as usize]),
                (284, 3, vec![if planar { 2 } else { 1 }]),
            ]
        };
        // Three pixels of the same inks, 1, 2, 3 and 4 as 8-bit ones.
        let together = [1u8, 2, 3, 4].repeat(3);
        let planes: Vec<u8> = [1u8, 2, 3, 4].into_iter().flat_map(|v| [v; 3]).collect();
        for (bits, planar, held) in [(16, false, 8 + 4), (16, true, 8 + 8), (8, false, 4), (8, true, 4 + 4)] {
            let samples = if planar { &planes } else { &together };
            // A 16-bit sample is 257 times the 8-bit one: the same byte twice.
            let data: Vec<u8> = samples.iter().flat_map(|&v| vec![v; bits as usize / 8]).collect();
            let blob = ImageBlob::new("image/tiff", oversized_icc_tiff(&entries(3, 1, bits, planar), &data));
            assert_eq!(blob.try_cmyk(), Ok(Some(Inks::new(3, 1, together.clone()).unwrap())), "{bits} bits, planar: {planar}");
            assert_eq!(blob.inks_memory(), Some(3 * held), "{bits} bits, planar: {planar}");
        }
        let declared = |height: u64| ImageBlob::new("image/tiff", oversized_icc_tiff(&entries(8192, height, 16, false), &[])).inks_memory();
        assert_eq!(declared(4096), Some(8192 * 4096 * 12));
        assert_eq!(declared(4097), Some(8192 * 4097 * 4));
    }

    /// A TIFF with alpha is an error with one byte less than the memory for its samples or its
    /// RGBA pixels.
    #[test]
    fn a_tiff_with_alpha_without_the_memory_for_its_pixels_is_an_error() {
        let read = |room: usize, file: &[u8]| with_image_room(room, || super::extra_samples_tiff_rgba(file, |_| [0.0; 3]));
        let refused = Err(TooLarge);
        // Three pixels of six samples: the samples take more than the RGBA pixels.
        let cmyk = extras_tiff::<Cmyk6x8>(&[0, 2], &[255, 0, 0, 0, 9, 128].repeat(3));
        assert_eq!(read(17, &cmyk), refused, "its samples");
        assert!(read(18, &cmyk).unwrap().is_some());
        // Two pixels of gray and alpha: the RGBA pixels take more than the samples.
        let gray = extras_tiff::<GrayExtra8>(&[2], &[10, 255, 20, 128]);
        assert_eq!(read(7, &gray), refused, "its pixels");
        assert!(read(8, &gray).unwrap().is_some());
    }

    #[test]
    fn a_cmyk_tiff_with_alpha_reads_as_rgba() {
        use tiff::encoder::{TiffEncoder, colortype::CMYKA8};
        // 2 × 1: full cyan opaque, then 100% K at half alpha (premultiplied: K 128, alpha 128).
        let mut file = Cursor::new(Vec::new());
        let mut enc = TiffEncoder::new(&mut file).unwrap();
        let mut img = enc.new_image::<CMYKA8>(2, 1).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[1u16][..]).unwrap();
        img.write_data(&[255, 0, 0, 0, 255, 0, 0, 0, 128, 128]).unwrap();
        let bytes = file.into_inner();
        let naive = |[c, m, y, k]: [f32; 4]| [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
        let px = extra_samples_tiff_rgba(&bytes, naive).expect("CMYKA reads");
        assert_eq!(px.dimensions(), (2, 1));
        assert_eq!(px.get_pixel(0, 0).0, [0, 255, 255, 255], "cyan, opaque");
        assert_eq!(px.get_pixel(1, 0).0, [0, 0, 0, 128], "the premultiplied K divided back out: black at half alpha");
        // Not CMYKA: not this reader's.
        assert!(extra_samples_tiff_rgba(&ImageBlob::cmyk_tiff(&inks()).unwrap().bytes, naive).is_none());
    }

    /// Two 8-bit samples a pixel: gray and one extra sample, which the file's `ExtraSamples` names.
    struct GrayExtra8;
    impl tiff::encoder::colortype::ColorType for GrayExtra8 {
        type Inner = u8;
        const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::BlackIsZero;
        const BITS_PER_SAMPLE: &'static [u16] = &[8, 8];
        const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint; 2];
        fn horizontal_predict(row: &[u8], result: &mut Vec<u8>) {
            result.extend_from_slice(row);
        }
    }

    /// A grayscale TIFF with an alpha channel, or with a channel that isn't one (#1466): the image
    /// decoder reads neither.
    #[test]
    fn a_grayscale_tiff_with_an_extra_channel_reads_as_rgba() {
        let gray = |extra: u16| {
            let mut file = Cursor::new(Vec::new());
            let mut enc = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
            let mut img = enc.new_image::<GrayExtra8>(3, 1).unwrap();
            img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[extra][..]).unwrap();
            // White opaque, a gray of 64 at 80% alpha (premultiplied: 51), black with no alpha.
            img.write_data(&[255, 255, 51, 204, 0, 0]).unwrap();
            let bytes = file.into_inner();
            assert!(image::load_from_memory(&bytes).is_err(), "the image decoder reads it now: this reader may go");
            extra_samples_tiff_rgba(&bytes, |_| [0.0; 3]).expect("gray with an extra sample reads").into_raw()
        };
        assert_eq!(gray(1), [255, 255, 255, 255, 64, 64, 64, 204, 0, 0, 0, 0], "associated alpha, divided back out");
        assert_eq!(gray(2), [255, 255, 255, 255, 51, 51, 51, 204, 0, 0, 0, 0], "unassociated alpha");
        assert_eq!(gray(0), [255, 255, 255, 255, 51, 51, 51, 255, 0, 0, 0, 255], "a channel that isn't alpha: opaque");
    }

    /// Five 16-bit samples a pixel: the four inks and one extra sample, which the file's
    /// `ExtraSamples` names.
    struct Cmyka16;
    impl tiff::encoder::colortype::ColorType for Cmyka16 {
        type Inner = u16;
        const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::CMYK;
        const BITS_PER_SAMPLE: &'static [u16] = &[16; 5];
        const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint; 5];
        fn horizontal_predict(row: &[u16], result: &mut Vec<u16>) {
            result.extend_from_slice(row);
        }
    }

    /// Two 16-bit samples a pixel: gray and one extra sample.
    struct GrayExtra16;
    impl tiff::encoder::colortype::ColorType for GrayExtra16 {
        type Inner = u16;
        const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::BlackIsZero;
        const BITS_PER_SAMPLE: &'static [u16] = &[16, 16];
        const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint; 2];
        fn horizontal_predict(row: &[u16], result: &mut Vec<u16>) {
            result.extend_from_slice(row);
        }
    }

    /// A one-row TIFF of `C`'s pixels `data`, with the ExtraSamples value `extra`.
    fn extra_tiff<C: tiff::encoder::colortype::ColorType<Inner = u16>>(extra: u16, data: &[u16]) -> Vec<u8> {
        let samples = C::BITS_PER_SAMPLE.len();
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
        let mut img = enc.new_image::<C>(u32::try_from(data.len() / samples).unwrap(), 1).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[extra][..]).unwrap();
        img.write_data(data).unwrap();
        file.into_inner()
    }

    /// 16-bit CMYK with alpha converts its 16-bit inks and alpha, and rounds only the result to 8
    /// bits; the high byte of each sample alone would give other pixels.
    #[test]
    fn a_16_bit_cmyk_tiff_with_alpha_converts_at_16_bits() {
        let naive = |[c, m, y, k]: [f32; 4]| [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
        let read = |extra: u16, data: &[u16]| extra_samples_tiff_rgba(&extra_tiff::<Cmyka16>(extra, data), naive).expect("CMYKA reads").into_raw();
        // Unassociated: 129 of cyan, opaque; no ink at an alpha of 129; no ink at an alpha of 386.
        let straight = [129, 0, 0, 0, 65535, 0, 0, 0, 0, 129, 0, 0, 0, 0, 386];
        assert_eq!(read(2, &straight), [254, 255, 255, 255, 255, 255, 255, 1, 255, 255, 255, 2]);
        // Associated: cyan 128 at an alpha of 256 (half cyan); K 255 at an alpha of 511 (about half K).
        let premultiplied = [128, 0, 0, 0, 256, 0, 0, 0, 255, 511];
        assert_eq!(read(1, &premultiplied), [128, 255, 255, 1, 128, 128, 128, 2], "divided by the 16-bit alpha");
        let (associated, alpha) = extra_samples_tiff_inks(&extra_tiff::<Cmyka16>(1, &premultiplied)).unwrap().unwrap();
        let (straight, straight_alpha) = extra_samples_tiff_inks(&extra_tiff::<Cmyka16>(2, &premultiplied)).unwrap().unwrap();
        assert!(associated.data[0] > straight.data[0] && associated.data[7] > straight.data[7], "inks are divided by alpha before rounding");
        assert_eq!(alpha, straight_alpha, "association changes inks, not opacity");
        assert_eq!(alpha, read(1, &premultiplied).as_chunks::<4>().0.iter().map(|p| p[3]).collect::<Vec<_>>());
    }

    /// 16-bit gray with alpha converts at 16 bits as well.
    #[test]
    fn a_16_bit_grayscale_tiff_with_alpha_converts_at_16_bits() {
        let read = |extra: u16| {
            // A gray of 129, opaque, then 128 at an alpha of 256.
            let bytes = extra_tiff::<GrayExtra16>(extra, &[129, 65535, 128, 256]);
            extra_samples_tiff_rgba(&bytes, |_| [0.0; 3]).expect("gray with alpha reads").into_raw()
        };
        assert_eq!(read(2), [1, 1, 1, 255, 0, 0, 0, 1], "unassociated");
        assert_eq!(read(1), [1, 1, 1, 255, 128, 128, 128, 1], "associated, divided by the 16-bit alpha");
    }

    /// With associated alpha, a pixel whose alpha is zero has no color (TIFF 6.0, Associated
    /// Alpha Handling), whatever its color samples hold.
    #[test]
    fn a_pixel_with_no_associated_alpha_has_no_color() {
        use tiff::encoder::{TiffEncoder, colortype::CMYKA8};
        let naive = |[c, m, y, k]: [f32; 4]| [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
        let mut file = Cursor::new(Vec::new());
        let mut enc = TiffEncoder::new(&mut file).unwrap();
        let mut img = enc.new_image::<CMYKA8>(1, 1).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[1u16][..]).unwrap();
        img.write_data(&[255, 0, 0, 0, 0]).unwrap();
        let cmyk = extra_samples_tiff_rgba(&file.into_inner(), naive).expect("CMYKA reads");
        assert_eq!(cmyk.into_raw(), [255, 255, 255, 0], "no ink");
        let gray = extra_samples_tiff_rgba(&extra_tiff::<GrayExtra16>(1, &[50_000, 0]), |_| [0.0; 3]).expect("gray reads");
        assert_eq!(gray.into_raw(), [0, 0, 0, 0], "a gray of zero");
    }

    /// A pixel type of `$n` samples of `$inner`, `$bits` bits each, in color space `$space`.
    macro_rules! samples {
        ($name:ident, $inner:ty, $space:ident, $bits:literal, $n:literal) => {
            struct $name;
            impl tiff::encoder::colortype::ColorType for $name {
                type Inner = $inner;
                const TIFF_VALUE: tiff::tags::PhotometricInterpretation = tiff::tags::PhotometricInterpretation::$space;
                const BITS_PER_SAMPLE: &'static [u16] = &[$bits; $n];
                const SAMPLE_FORMAT: &'static [tiff::tags::SampleFormat] = &[tiff::tags::SampleFormat::Uint; $n];
                fn horizontal_predict(row: &[$inner], result: &mut Vec<$inner>) {
                    result.extend_from_slice(row);
                }
            }
        };
    }
    samples!(Cmyk6x8, u8, CMYK, 8, 6);
    samples!(Cmyk6x16, u16, CMYK, 16, 6);
    samples!(Cmyk5x32, u32, CMYK, 32, 5);
    samples!(Cmyk6x32, u32, CMYK, 32, 6);
    samples!(Cmyk7x32, u32, CMYK, 32, 7);
    samples!(Cmyk7x8, u8, CMYK, 8, 7);
    samples!(Cmyk7x16, u16, CMYK, 16, 7);
    samples!(Cmyk8x8, u8, CMYK, 8, 8);
    samples!(Gray3x8, u8, BlackIsZero, 8, 3);
    samples!(WhiteGray2x8, u8, WhiteIsZero, 8, 2);

    /// A one-row TIFF of `C`'s pixels `data`, with the ExtraSamples values `extra`.
    fn extras_tiff<C: tiff::encoder::colortype::ColorType>(extra: &[u16], data: &[C::Inner]) -> Vec<u8>
    where
        [C::Inner]: tiff::encoder::TiffValue,
    {
        tagged_extras_tiff::<C>(extra, data, None)
    }

    fn tagged_extras_tiff<C: tiff::encoder::colortype::ColorType>(extra: &[u16], data: &[C::Inner], profile: Option<&[u8]>) -> Vec<u8>
    where
        [C::Inner]: tiff::encoder::TiffValue,
    {
        let samples = C::BITS_PER_SAMPLE.len();
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
        let mut img = enc.new_image::<C>(u32::try_from(data.len() / samples).unwrap(), 1).unwrap();
        if !extra.is_empty() {
            img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, extra).unwrap();
        }
        if let Some(profile) = profile {
            img.encoder().write_tag(tiff::tags::Tag::IccProfile, profile).unwrap();
        }
        img.write_data(data).unwrap();
        file.into_inner()
    }

    /// Two pixels of four inks with an alpha sample and another extra sample, the alpha first when
    /// `alpha_first`: cyan at an alpha of 128 (or premultiplied, at 128 of cyan when `associated`)
    /// with an extra sample of 9, then black, opaque, with an extra sample of 64.
    fn inks_alpha_and_extra(alpha_first: bool, associated: bool) -> Vec<u16> {
        let cyan = if associated { 128 } else { 255 };
        let px = |inks: [u16; 4], alpha: u16, other: u16| {
            let extras = if alpha_first { [alpha, other] } else { [other, alpha] };
            [&inks[..], &extras[..]].concat()
        };
        [px([cyan, 0, 0, 0], 128, 9), px([0, 0, 0, 255], 255, 64)].concat()
    }

    /// A CMYK TIFF whose pixels have alpha and another extra sample reads the sample its
    /// ExtraSamples names as alpha, first or second, at 8 and 16 bits, and leaves the other out.
    /// Open and Place don't keep its inks. A blob that holds the file, as a document saved with it
    /// as a CMYK image does, is a CMYK image with those inks when the alpha is the second extra
    /// sample.
    #[test]
    fn a_cmyk_tiff_with_alpha_and_another_extra_sample_reads_its_alpha() {
        let naive = |[c, m, y, k]: [f32; 4]| [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
        for extra in [[1, 0], [2, 0], [0, 1], [0, 2]] {
            let data = inks_alpha_and_extra(extra[0] != 0, extra.contains(&1));
            let eight: Vec<u8> = data.iter().map(|&v| u8::try_from(v).unwrap()).collect();
            let sixteen: Vec<u16> = data.iter().map(|&v| v * 257).collect();
            for (bits, bytes) in [(8, extras_tiff::<Cmyk6x8>(&extra, &eight)), (16, extras_tiff::<Cmyk6x16>(&extra, &sixteen))] {
                let px = extra_samples_tiff_rgba(&bytes, naive).unwrap_or_else(|| panic!("{extra:?}, {bits} bits: reads"));
                assert_eq!(px.into_raw(), [0, 255, 255, 128, 0, 0, 0, 255], "{extra:?}, {bits} bits: cyan at half alpha, then black");
                assert!(stored_cmyk_tiff(&bytes, None).is_none(), "{extra:?}, {bits} bits: the inks can't be kept with the alpha");
                let b = ImageBlob::new("image/tiff", bytes);
                if extra[0] != 0 {
                    // The decoder gives these the color type of CMYK with alpha.
                    assert!(!b.is_cmyk() && b.cmyk().is_none(), "{extra:?}, {bits} bits: never stored as inks");
                    continue;
                }
                assert!(b.is_cmyk(), "{extra:?}, {bits} bits: a stored one stays a CMYK image");
                assert_eq!(b.is_cmyk16(), bits == 16, "{extra:?}, {bits} bits");
                let cyan = u8::try_from(data[0]).unwrap();
                assert_eq!(b.cmyk().map(|i| i.data), Some(vec![cyan, 0, 0, 0, 0, 0, 0, 255]), "{extra:?}, {bits} bits: a stored one keeps its inks");
            }
        }
        // Two extra samples, neither of them alpha: the inks are kept, as with one.
        let bytes = extras_tiff::<Cmyk6x8>(&[0, 0], &[255, 0, 0, 0, 9, 128, 0, 0, 0, 255, 64, 255]);
        assert!(extra_samples_tiff_rgba(&bytes, naive).is_none(), "not alpha: not this reader's");
        assert!(stored_cmyk_tiff(&bytes, None).is_some());
        let b = ImageBlob::new("image/tiff", bytes);
        assert!(b.is_cmyk() && !b.is_cmyk16());
        assert_eq!(b.cmyk().map(|i| i.data), Some(vec![255, 0, 0, 0, 0, 0, 0, 255]));
    }

    #[test]
    fn recoloring_a_stored_cmyk_tiff_keeps_its_alpha_even_when_alpha_is_not_the_first_extra_sample() {
        let data: Vec<u8> = inks_alpha_and_extra(false, true).into_iter().map(|v| u8::try_from(v).unwrap()).collect();
        let b = ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[0, 1], &data));
        assert!(b.is_cmyk(), "the source can be read as CMYK");
        assert!(b.map_colors(false, |c| c).is_none(), "identity keeps the stored source");
        let recolored = b.map_colors(false, |_| vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0)).unwrap();
        let img = image::load_from_memory(&recolored.bytes).unwrap().into_rgba8();
        let [[r0, g0, b0, a0], [r1, g1, b1, a1]] = img.as_raw().as_chunks::<4>().0 else { panic!("two recolored pixels") };
        assert_eq!([a0, a1], [&128, &255], "the original alpha survives recoloring");
        assert_eq!([r0, g0, b0], [r1, g1, b1], "both pixels have the new color");
    }

    /// A CMYK image with alpha is already CMYK, so a conversion to CMYK leaves it as it is.
    #[test]
    fn converting_an_alpha_cmyk_tiff_to_cmyk_leaves_it_as_it_is() {
        use vectorcraft_color::cms;

        let b = ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[2, 0], &[0, 255, 0, 0, 128, 11]));
        assert!(!b.is_cmyk(), "the color type names the alpha");
        assert!(b.convert_to_cmyk(false, |c| c.in_model(cms::Model::Cmyk)).is_ok_and(|new| new.is_none()));
    }

    fn assert_alpha_cmyk_recolor_uses_enabled_profile<C: tiff::encoder::colortype::ColorType>(
        extra: &[u16],
        samples: &[C::Inner],
        kind: Option<tiff::ColorType>,
    ) where
        [C::Inner]: tiff::encoder::TiffValue,
    {
        use vectorcraft_color::{Color, cms};

        let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let image = ImageBlob::new("image/tiff", tagged_extras_tiff::<C>(extra, samples, Some(&profile)));
        assert_eq!(tiff_decoder(&image.bytes).unwrap().colortype().ok(), kind, "the fixture reaches the intended TIFF layout");
        let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.0);
        let working_pixel = magenta.to_rgba8(128.0 / 255.0);
        let own = cms::active().with_cmyk_icc(&profile).unwrap();
        let embedded_pixel = cms::with_active(Arc::new(own), || magenta.to_rgba8(128.0 / 255.0));
        assert_ne!(working_pixel, embedded_pixel, "the source profile changes the displayed ink");
        let convert = |embedded| {
            let output = image.map_colors(embedded, |c| c.in_model(cms::Model::Rgb)).unwrap();
            image::load_from_memory(&output.bytes).unwrap().into_rgba8().into_raw()
        };
        assert_eq!(convert(false), working_pixel, "disabled embedded profile uses the working colors and keeps alpha");
        assert_eq!(convert(true), embedded_pixel, "enabled embedded profile determines the RGB colors and keeps alpha");
    }

    #[test]
    fn recoloring_alpha_cmyk_tiff_honors_profile_at_eight_bits() {
        assert_alpha_cmyk_recolor_uses_enabled_profile::<Cmyk6x8>(&[2, 0], &[0, 255, 0, 0, 128, 11], Some(tiff::ColorType::CMYKA(8)));
    }

    #[test]
    fn recoloring_alpha_cmyk_tiff_honors_profile_at_sixteen_bits() {
        assert_alpha_cmyk_recolor_uses_enabled_profile::<Cmyk6x16>(&[2, 0], &[0, 65535, 0, 0, 128 * 257, 11 * 257], Some(tiff::ColorType::CMYKA(16)));
    }

    #[test]
    fn recoloring_alpha_cmyk_tiff_honors_profile_without_a_known_color_type() {
        assert_alpha_cmyk_recolor_uses_enabled_profile::<Cmyk8x8>(&[0, 2], &[0, 255, 0, 0, 11, 128, 17, 23], None);
    }

    /// Recoloring reads the inks of an image through the profile it embeds. A new color separates into
    /// that profile with the intent in use, or with relative colorimetric. Into a profile that takes
    /// colors with neither, it separates as it does without an image, and the image keeps its profile.
    #[test]
    fn recoloring_embedded_inks_preserves_the_source_and_uses_an_available_separation() {
        use cms::Intent::{RelativeColorimetric, Saturation};
        use vectorcraft_color::{Color, cms};

        let settings = cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), intent: Saturation, ..Default::default() };
        let working = Arc::new(cms::Cms::new(&settings).unwrap());
        let full = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let green = Color::rgb(0.2, 0.5, 0.3);
        let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.0);
        let samples = Inks::new(1, 1, vec![0, 255, 0, 0]).unwrap();
        let bytes = |color: Color| color.inks().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let working_green = cms::with_active(working.clone(), || bytes(green.separated()));
        let device_green = bytes(green.in_model(cms::Model::Cmyk));
        assert_ne!(working_green, device_green);

        for (tables, intent) in
            [(&[b"B2A0", b"B2A1", b"B2A2"][..], None), (&[b"B2A0", b"B2A2"], Some(RelativeColorimetric)), (&[b"B2A0", b"B2A1"], Some(Saturation))]
        {
            let mut profile = full.to_vec();
            let count = u32::from_be_bytes(profile[128..132].try_into().unwrap()) as usize;
            let (tags, _) = profile[132..132 + 12 * count].as_chunks_mut::<12>();
            for tag in tags {
                if tables.iter().any(|table| tag.starts_with(*table)) {
                    tag[0] = b'x';
                }
            }
            let image = ImageBlob::cmyk_tiff_with_icc(&samples, Some(&profile)).unwrap();
            let expected = intent.map_or(working_green, |intent| {
                let cms = cms::Cms::new(&cms::ColorSettings { intent, ..settings.clone() }).unwrap().with_cmyk_icc(&profile).unwrap();
                cms::with_active(Arc::new(cms), || bytes(green.separated()))
            });
            assert_ne!(expected, device_green, "{intent:?}");
            if intent.is_some() {
                assert_ne!(expected, working_green, "{intent:?}");
            }

            let mut calls = 0;
            let recolored = cms::with_active(working.clone(), || {
                image.map_colors(true, |_| {
                    calls += 1;
                    green.separated()
                })
            })
            .unwrap();
            assert_eq!(calls, 1, "{intent:?}");
            assert_eq!(recolored.cmyk().unwrap().data, expected, "{intent:?}");
            assert_eq!(recolored.cmyk_icc_profile().as_deref(), Some(profile.as_slice()));

            if intent.is_none() {
                let own = Arc::new(working.with_cmyk_icc(&profile).unwrap());
                let inverted_rgb = own.display_rgb(&magenta).map(|v| 1.0 - v);
                cms::with_active(working.clone(), || {
                    let expected = bytes(magenta.changed_to(inverted_rgb));
                    assert_ne!(expected, bytes(magenta.invert_keep_model()));
                    let inverted = image.map_colors(true, |color| color.invert_keep_model()).unwrap();
                    assert_eq!(inverted.cmyk().unwrap().data, expected);

                    let recolored = image.map_colors(true, |color| color.complement_keep_model()).unwrap();
                    assert_eq!(recolored.cmyk().unwrap().data, [255, 0, 255, 0]);
                    assert!(image.map_colors(true, |color| color).is_none());
                    let rgb = image.map_colors(true, |color| color.in_model(cms::Model::Rgb)).unwrap();
                    let shown = cms::with_active(own, || magenta.to_rgba8(1.0));
                    assert_eq!(image::load_from_memory(&rgb.bytes).unwrap().into_rgba8().into_raw(), shown);
                });
            }
        }
    }

    #[test]
    fn recoloring_non_cmyk_tiffs_does_not_start_a_cmyk_pixel_decode() {
        use tiff::encoder::{TiffEncoder, colortype};
        use vectorcraft_color::Color;

        let mut gray = Cursor::new(Vec::new());
        TiffEncoder::new(&mut gray).unwrap().write_image::<colortype::Gray8>(1, 1, &[120]).unwrap();
        let mut rgb = Cursor::new(Vec::new());
        TiffEncoder::new(&mut rgb).unwrap().write_image::<colortype::RGB8>(1, 1, &[80, 120, 160]).unwrap();

        let attempted = [gray.into_inner(), rgb.into_inner()].map(|bytes| {
            CMYK_TIFF_PIXELS_STARTED.with(|count| count.set(0));
            let source = ImageBlob::new("image/tiff", bytes);
            let result = source.map_colors(false, |_| Color::rgb8(0, 0, 0)).unwrap();
            let pixels = image::load_from_memory(&result.bytes).unwrap().into_rgba8().into_raw();
            assert_eq!(pixels, [0, 0, 0, 255], "the regular RGB decoder supplies the recolored pixel");
            CMYK_TIFF_PIXELS_STARTED.with(std::cell::Cell::get)
        });
        assert_eq!(attempted, [0, 0], "neither grayscale nor RGB should start the CMYK pixel decoder");
    }

    /// A CMYK TIFF of six samples a pixel whose ExtraSamples has only one value: the sample after
    /// the inks is alpha only when that value says so, and the sample after it is never alpha. Files
    /// with more samples than the decoder gives a color type read the same way, opaque when no
    /// value names an alpha.
    #[test]
    fn a_cmyk_tiff_with_fewer_extra_sample_values_than_samples_reads_only_a_named_alpha() {
        let naive = |[c, m, y, k]: [f32; 4]| [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
        let data = [255, 0, 0, 0, 128, 9, 0, 0, 0, 255, 255, 64];
        let read = |extra: u16| extra_samples_tiff_rgba(&extras_tiff::<Cmyk6x8>(&[extra], &data), naive).expect("reads").into_raw();
        assert_eq!(read(2), [0, 255, 255, 128, 0, 0, 0, 255], "the sample after the inks is the alpha");
        assert_eq!(read(0), [0, 255, 255, 255, 0, 0, 0, 255], "not alpha: opaque");
        // Eight samples with two values: the decoder gives the file no color type. The second
        // value names the sixth sample as the alpha.
        let wide = [255, 0, 0, 0, 9, 128, 17, 18];
        let px = extra_samples_tiff_rgba(&extras_tiff::<Cmyk8x8>(&[0, 2], &wide), naive).expect("reads");
        assert_eq!(px.into_raw(), [0, 255, 255, 128], "cyan at the alpha the second value names");
        let px = extra_samples_tiff_rgba(&extras_tiff::<Cmyk8x8>(&[0, 0], &wide), naive).expect("no value names an alpha: reads");
        assert_eq!(px.into_raw(), [0, 255, 255, 255], "no value names an alpha: opaque cyan");
        // Six samples and no ExtraSamples tag: the decoder gives the file no color type either.
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
        enc.write_image::<Cmyk6x8>(1, 1, &wide[..6]).unwrap();
        let px = extra_samples_tiff_rgba(&file.into_inner(), naive).expect("no ExtraSamples tag: reads");
        assert_eq!(px.into_raw(), [0, 255, 255, 255], "no ExtraSamples tag: opaque cyan");
        // Seven samples with two values: the decoder reads it as CMYK with alpha.
        let px = extra_samples_tiff_rgba(&extras_tiff::<Cmyk7x8>(&[0, 2], &wide[..7]), naive).expect("reads");
        assert_eq!(px.into_raw(), [0, 255, 255, 128], "seven samples: cyan at the alpha the second value names");
        // Its Orientation tag is read too.
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new(&mut file).unwrap();
        let mut img = enc.new_image::<Cmyk8x8>(1, 1).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[0u16, 2][..]).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::Orientation, 6u16).unwrap();
        img.write_data(&wide).unwrap();
        let turned = file.into_inner();
        assert_eq!(tiff_orientation(&turned), Some(6));
        assert_eq!(exif_orientation(&turned), Some(image::metadata::Orientation::Rotate90));
    }

    /// A white-is-zero grayscale TIFF `width` pixels wide and `rows` tall (2 or more), each pixel
    /// `samples` samples of 8 bits: a level of 0, an unassociated alpha of 128, then zeros. Each
    /// row is a strip, and every strip is the same bytes of the file.
    fn tall_gray_tiff(width: u32, rows: u32, samples: u16) -> Vec<u8> {
        gray_tiff(width, rows, samples, false)
    }

    /// [`tall_gray_tiff`], or with `planar` one plane per sample, each row of each plane a strip
    /// of zeros, every strip the same bytes of the file.
    fn gray_tiff(width: u32, rows: u32, samples: u16, planar: bool) -> Vec<u8> {
        let at = |f: &Vec<u8>| u32::try_from(f.len()).unwrap();
        let mut f = b"II*\0\0\0\0\0".to_vec();
        let row = at(&f);
        if planar {
            f.resize(f.len() + usize::try_from(width).unwrap(), 0);
        } else {
            for _ in 0..width {
                f.extend([0, 128]);
                f.resize(f.len() + usize::from(samples) - 2, 0);
            }
        }
        let (strips, strip) = if planar { (rows * u32::from(samples), width) } else { (rows, width * u32::from(samples)) };
        let offsets = at(&f);
        f.extend((0..strips).flat_map(|_| row.to_le_bytes()));
        let counts = at(&f);
        f.extend((0..strips).flat_map(|_| strip.to_le_bytes()));
        let ifd = at(&f);
        f[4..8].copy_from_slice(&ifd.to_le_bytes());
        // (tag, type (3 SHORT, 4 LONG), count, value or offset)
        let entries = [
            (256u16, 4u16, 1, width),
            (257, 4, 1, rows),
            (258, 3, 1, 8),
            (259, 3, 1, 1),
            (262, 3, 1, 0),
            (273, 4, strips, offsets),
            (277, 3, 1, u32::from(samples)),
            (278, 4, 1, 1),
            (279, 4, strips, counts),
            (284, 3, 1, if planar { 2 } else { 1 }),
            (338, 3, 1, 2),
        ];
        f.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
        for (tag, ty, count, value) in entries {
            f.extend([tag.to_le_bytes(), ty.to_le_bytes()].concat());
            f.extend([count.to_le_bytes(), value.to_le_bytes()].concat());
        }
        f.extend([0; 4]);
        f
    }

    /// A TIFF with extra samples whose samples take more than the decoder's own limit of 256 MiB
    /// reads: here 256 × 16,385 pixels of 64 samples, 16,384 bytes more than the limit.
    #[test]
    fn a_tiff_with_extra_samples_past_the_decoders_limit_reads() {
        let (width, rows, samples) = (256, 16_385, 64);
        assert!(u64::from(width * rows) * u64::from(samples) > 256 << 20);
        let px = extra_samples_tiff_rgba(&tall_gray_tiff(width, rows, samples), |_| [0.0; 3]).expect("reads");
        assert_eq!((px.width(), px.height()), (width, rows));
        // test-lint: allow all-unguarded the image has the width and height asserted above
        assert!(px.pixels().all(|p| p.0 == [255, 255, 255, 128]), "white at an alpha of 128");
    }

    /// A pixel of more than [`MAX_EXTRA_SAMPLES_PIXEL`] samples is not read.
    #[test]
    fn a_tiff_with_too_many_samples_a_pixel_is_not_read() {
        let samples = u16::try_from(MAX_EXTRA_SAMPLES_PIXEL).unwrap();
        assert!(extra_samples_tiff_rgba(&tall_gray_tiff(2, 2, samples), |_| [0.0; 3]).is_some(), "at the limit: reads");
        assert!(extra_samples_tiff_rgba(&tall_gray_tiff(2, 2, samples + 1), |_| [0.0; 3]).is_none(), "past it: not read");
    }

    /// The header of a one-row CMYK TIFF `width` pixels wide, each pixel `samples` samples of
    /// `bits` bits stored together, with the ExtraSamples values `extras` (more than two). Its one
    /// strip claims every sample of the row, uncompressed, and holds four bytes of zeros.
    fn cmyk_header(width: u32, samples: u16, bits: u16, extras: &[u16]) -> Vec<u8> {
        assert!(extras.len() > 2, "the values sit outside the entry");
        let mut f = b"II*\0\0\0\0\0".to_vec();
        f.extend([0; 4]);
        let at = u32::try_from(f.len()).unwrap();
        f.extend(extras.iter().flat_map(|e| e.to_le_bytes()));
        let ifd = u32::try_from(f.len()).unwrap();
        f[4..8].copy_from_slice(&ifd.to_le_bytes());
        let strip = u32::try_from(u64::from(width) * u64::from(samples) * u64::from(bits / 8)).unwrap();
        // (tag, type (3 SHORT, 4 LONG), count, value or offset)
        let entries = [
            (256u16, 4u16, 1, width),
            (257, 4, 1, 1),
            (258, 3, 1, u32::from(bits)),
            (259, 3, 1, 1),
            (262, 3, 1, 5),
            (273, 4, 1, 8),
            (277, 3, 1, u32::from(samples)),
            (278, 4, 1, 1),
            (279, 4, 1, strip),
            (284, 3, 1, 1),
            (338, 3, u32::try_from(extras.len()).unwrap(), at),
        ];
        f.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
        for (tag, ty, count, value) in entries {
            f.extend([tag.to_le_bytes(), ty.to_le_bytes()].concat());
            f.extend([count.to_le_bytes(), value.to_le_bytes()].concat());
        }
        f.extend([0; 4]);
        f
    }

    /// A CMYK TIFF whose first ExtraSamples value is alpha has the color type of CMYK with alpha,
    /// five samples, however many samples its pixels have; one with more than
    /// [`MAX_EXTRA_SAMPLES_PIXEL`] is refused from its tags, before the decoder takes a row of
    /// every sample (here 8,192 × 65,535 × 2 bytes, 1 GiB). Neither is it read as inks.
    #[test]
    fn a_cmyk_tiff_with_more_samples_a_pixel_than_the_limit_is_refused_before_decoding() {
        let (width, samples) = (8192u32, u16::MAX);
        for first in [1u16, 0] {
            let extras: Vec<u16> = std::iter::once(first).chain(std::iter::repeat_n(0, usize::from(samples) - 5)).collect();
            let bytes = cmyk_header(width, samples, 16, &extras);
            let mut d = tiff::decoder::Decoder::new(Cursor::new(&bytes[..])).unwrap();
            let kind = d.colortype().unwrap();
            assert_eq!(kind, if first == 1 { tiff::ColorType::CMYKA(16) } else { tiff::ColorType::CMYK(16) });
            assert_eq!(row_buffer(&mut d), None, "{kind:?}: refused from the tags");
            let given = usize::from(kind.num_samples());
            assert!(with_room(d, bytes.len(), usize::try_from(width).unwrap(), given, 16).is_none(), "{kind:?}: refused before the decode");
            assert!(extra_samples_tiff_rgba(&bytes, |_| [0.0; 3]).is_none(), "{kind:?}");
            assert!(ImageBlob::new("image/tiff", bytes).cmyk().is_none(), "{kind:?}: no inks");
        }
    }

    /// The row the decoder reads each strip of a CMYK TIFF with alpha into, every sample of the
    /// row, counts in the allowance: 2²⁴ pixels of 64 16-bit samples, whose five decoded samples
    /// and RGBA pixels fit but not with that row of 2 GiB.
    #[test]
    fn the_decoders_row_of_every_sample_counts_in_the_allowance() {
        let width = 1u32 << 24;
        let samples = u16::try_from(MAX_EXTRA_SAMPLES_PIXEL).unwrap();
        let extras: Vec<u16> = std::iter::once(2).chain(std::iter::repeat_n(0, usize::from(samples) - 5)).collect();
        let bytes = cmyk_header(width, samples, 16, &extras);
        let n = usize::try_from(width).unwrap();
        let (need, rgba, row) = (u64::from(width) * 5 * 2, u64::from(width) * 4, u64::from(width) * u64::from(samples) * 2);
        assert!(need + rgba <= crate::MAX_RASTER_ALLOC && need + rgba + row > crate::MAX_RASTER_ALLOC);
        let mut d = tiff::decoder::Decoder::new(Cursor::new(&bytes[..])).unwrap();
        assert_eq!(d.colortype().unwrap(), tiff::ColorType::CMYKA(16));
        assert_eq!(row_buffer(&mut d), Some(row));
        assert!(with_room(d, bytes.len(), n, 5, 16).is_none(), "refused before the decode");
        assert!(extra_samples_tiff_rgba(&bytes, |_| [0.0; 3]).is_none());
    }

    /// A TIFF whose samples aren't unsigned integers is refused from its tags.
    #[test]
    fn a_tiff_of_float_samples_is_refused_from_its_tags() {
        use tiff::encoder::colortype::{Gray8, Gray32Float};
        let mut file = Cursor::new(Vec::new());
        tiff::encoder::TiffEncoder::new(&mut file).unwrap().write_image::<Gray32Float>(2, 1, &[0.25, 0.5]).unwrap();
        let float = file.into_inner();
        let mut d = tiff::decoder::Decoder::new(Cursor::new(&float[..])).unwrap();
        assert_eq!(row_buffer(&mut d), None, "floats: refused");
        assert!(read_samples_at_depth(&mut d, 2, 1).is_none());
        let mut file = Cursor::new(Vec::new());
        tiff::encoder::TiffEncoder::new(&mut file).unwrap().write_image::<Gray8>(2, 1, &[64, 128]).unwrap();
        let bytes = file.into_inner();
        let mut d = tiff::decoder::Decoder::new(Cursor::new(&bytes[..])).unwrap();
        assert_eq!(row_buffer(&mut d), Some(0), "unsigned: no extra row");
        assert_eq!(read_samples_at_depth(&mut d, 2, 1), Some(Ok(Samples::Eight(vec![64, 128]))));
    }

    /// The samples of an image and the decoder's row are held to the limit for one image together, not
    /// to the usual limit alone.
    #[test]
    fn samples_at_their_depth_stay_within_the_limit_for_one_image() {
        let held = |bytes: &[u8], n: usize, max: u64| {
            let mut d = tiff::decoder::Decoder::new(Cursor::new(bytes)).unwrap();
            crate::with_max_raster_alloc(max, || depth_buffers(&mut d, n, 4))
        };
        let inks = deep_strips(&[0; 16], 2, 0);
        assert_eq!([held(&inks, 4, 32), held(&inks, 4, 31)], [Some((32, 0)), None], "4 pixels of four 16-bit samples");
        let more = cmyk_header(2, 7, 16, &[0; 3]);
        assert_eq!([held(&more, 2, 44), held(&more, 2, 43)], [Some((16, 28)), None], "2 pixels and a row of seven samples a pixel");
    }

    /// The copy that puts a planar file's samples pixel by pixel is allocated at its length, so
    /// the reader holds no more than the allowance counts. 33 samples: a copy that grew as it
    /// was filled would hold room for 64.
    #[test]
    fn the_planar_copy_is_allocated_at_its_length() {
        let (n, per) = (11u8, 3u8);
        let data: Vec<u8> = (0..n * per).collect();
        let len = data.len();
        let out = chunky(data, usize::from(per), usize::from(n), usize::from(per)).unwrap().unwrap();
        let pixel_by_pixel: Vec<u8> = (0..n).flat_map(|i| (0..per).map(move |p| p * n + i)).collect();
        assert_eq!(out, pixel_by_pixel);
        assert!(out.capacity() >= len && out.capacity() < len.next_power_of_two(), "capacity {} for {len} samples", out.capacity());
    }

    /// A TIFF whose decoded samples fit [`crate::MAX_RASTER_ALLOC`] but not with its RGBA pixels
    /// beside them is refused before its samples are decoded; so is one whose samples fit with
    /// the RGBA pixels but not with the copy a planar file needs. The file holds one row of pixels,
    /// which every strip reuses.
    #[test]
    fn a_tiff_whose_decode_with_its_rgba_takes_more_than_the_allowance_is_refused() {
        let side = 8192u32;
        let n = usize::try_from(u64::from(side) * u64::from(side)).unwrap();
        assert!(u64::try_from(n).unwrap() <= MAX_CMYK_PIXELS);
        let max = usize::try_from(crate::MAX_RASTER_ALLOC).unwrap();
        // One sample fewer than fills the allowance: the samples alone fit.
        let per = max / n - 1;
        assert!(n * per <= max && n * per + 4 * n > max);
        let bytes = tall_gray_tiff(side, side, u16::try_from(per).unwrap());
        let decoder = || tiff::decoder::Decoder::new(Cursor::new(&bytes[..])).unwrap();
        assert!(with_room(decoder(), bytes.len(), n, per, 8).is_none(), "refused before the decode");
        assert!(extra_samples_tiff_rgba(&bytes, |_| [0.0; 3]).is_none());
        // Half the allowance in samples fits with the RGBA pixels, but not twice over.
        let half = max / n / 2;
        assert!(with_room(decoder(), bytes.len(), n, half, 8).is_some(), "stored together: fits");
        let planar = gray_tiff(side, side, u16::try_from(half).unwrap(), true);
        let decoder = tiff::decoder::Decoder::new(Cursor::new(&planar[..])).unwrap();
        assert!(with_room(decoder, planar.len(), n, half, 8).is_none(), "one plane per sample: refused");
    }

    #[test]
    fn cmyk_alpha_plane_counts_in_the_decode_allowance() {
        let width = u32::try_from(crate::MAX_RASTER_ALLOC / 12 + 1).unwrap();
        let bytes = cmyk_header(width, 7, 8, &[0, 2, 0]);
        let decoder = || tiff::decoder::Decoder::new(as_black_is_zero(&bytes).unwrap()).unwrap();
        let n = width as usize;
        let most = crate::MAX_RASTER_ALLOC;
        assert!(with_output_room(decoder(), bytes.len(), n, 7, 8, 4, most).is_some(), "samples and four output channels fit");
        assert!(with_output_room(decoder(), bytes.len(), n, 7, 8, 5, most).is_none(), "the additional alpha plane crosses the allowance");
        assert!(extra_samples_tiff_inks(&bytes).is_err(), "refused from the header without allocating the declared samples");
        assert!(with_output_room(decoder(), bytes.len(), n, 7, 8, 5, 2 * most).is_some(), "a larger allowance holds it");
        let need = u64::from(width) * (7 + 4);
        assert!(tiff_samples_fit(&bytes, need));
        assert!(!tiff_samples_fit(&bytes, need - 1));
    }

    #[test]
    fn cmyk_with_only_alpha_counts_samples_and_output() {
        let width = 2;
        let entries = [
            (256, 4, vec![width]),
            (257, 4, vec![1]),
            (258, 3, vec![8; 5]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![8]),
            (277, 3, vec![5]),
            (278, 4, vec![1]),
            (279, 4, vec![5 * width]),
            (338, 3, vec![2]),
        ];
        let bytes = tiff_file(false, &entries, &[0; 10]);
        let need = (5 + 4) * width;
        assert!(tiff_samples_fit(&bytes, need));
        assert!(!tiff_samples_fit(&bytes, need - 1));
    }

    /// A caller's own limit holds for a TIFF's extra samples: four pixels of gray and one extra
    /// sample take 8 bytes decoded and 16 as RGBA.
    #[test]
    fn extra_samples_are_read_within_the_callers_limit() {
        let bytes = tall_gray_tiff(2, 2, 2);
        let (img, _) = extra_samples_tiff_image(&bytes, 24).unwrap().expect("fits");
        let image::DynamicImage::ImageLumaA8(px) = img else { panic!("read as {:?}", img.color()) };
        assert_eq!(px.into_raw(), [255, 128].repeat(4));
        assert!(extra_samples_tiff_image(&bytes, 23).unwrap().is_none());
    }

    /// Gray with an extra sample, 65,536 × 16,640 pixels that take more than 4 GiB as RGBA, is read
    /// when its samples and RGBA pixels fit, 6 bytes a pixel.
    #[test]
    fn gray_with_an_extra_sample_past_4_gib_is_read_when_it_fits() {
        let bytes = tall_gray_tiff(65_536, 16_640, 2);
        let need = 6 * 65_536 * 16_640;
        crate::with_max_raster_alloc(16 << 30, || {
            assert!(tiff_samples_fit(&bytes, need));
            assert!(!tiff_samples_fit(&bytes, need - 1));
        });
    }

    /// A CMYK TIFF or BigTIFF of `width` × 1 pixels without alpha, all its ink bytes 1.
    fn plain_cmyk(big: bool, width: u16) -> Vec<u8> {
        let bytes = 4 * u64::from(width);
        let entries = [
            (256, 3, vec![u64::from(width)]),
            (257, 3, vec![1]),
            (258, 3, vec![8; 4]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![if big { 16 } else { 8 }]),
            (277, 3, vec![4]),
            (278, 4, vec![1]),
            (279, 4, vec![bytes]),
        ];
        tiff_file(big, &entries, &vec![1; usize::try_from(bytes).unwrap()])
    }

    /// The inks of a CMYK TIFF or BigTIFF are read within the limit one image has now.
    #[test]
    fn a_cmyk_tiff_is_read_as_inks_within_the_current_limit() {
        for big in [false, true] {
            let file = plain_cmyk(big, 1000);
            assert!(tiff_samples_fit(&file, 1 << 20), "BigTIFF: {big}");
            let blob = ImageBlob::new("image/tiff", file);
            let inks = |max: u64| crate::with_max_raster_alloc(max, || blob.cmyk().map(|i| i.data.len()));
            assert_eq!(inks(1 << 20), Some(4000), "BigTIFF: {big}");
            assert_eq!(inks(3999), None, "BigTIFF: {big}");
        }
    }

    /// A CMYK BigTIFF gives its size, its inks and its ICC profile, and is stored as it is.
    #[test]
    fn a_cmyk_bigtiff_keeps_its_inks_and_profile() {
        let mut icc = vec![0; 128];
        icc[16..20].copy_from_slice(b"CMYK");
        let pixels: [u8; 8] = [10, 20, 30, 40, 50, 60, 70, 80];
        let mut file = Cursor::new(Vec::new());
        let mut enc = tiff::encoder::TiffEncoder::new_big(&mut file).unwrap();
        let mut img = enc.new_image::<tiff::encoder::colortype::CMYK8>(2, 1).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::IccProfile, &icc[..]).unwrap();
        img.write_data(&pixels).unwrap();
        let bytes = file.into_inner();
        assert!(bytes.starts_with(b"II+\0") || bytes.starts_with(b"MM\0+"), "a BigTIFF");
        assert_eq!(image_format(&bytes), Some(image::ImageFormat::Tiff));
        assert_eq!(tiff_icc_profile(&bytes), Some(icc.clone()));
        assert_eq!(tiff_icc_profile_stored_len(&bytes), Some(128));
        assert_eq!(stored_cmyk_tiff(&bytes, None), Some(bytes.clone()));
        let blob = ImageBlob::new("image/tiff", bytes);
        assert!(blob.is_cmyk());
        assert_eq!(blob.pixel_size(), Some((2, 1)));
        assert_eq!(blob.icc_of_cmyk_image(), Some(icc));
        assert_eq!(blob.cmyk().map(|inks| inks.data), Some(pixels.to_vec()));
    }

    /// The extra samples of a CMYK BigTIFF are read as a TIFF's are: the second one through a changed
    /// directory entry. A gray BigTIFF is left to the image decoder, which keeps its depth, its
    /// profile and an alpha that no tag names.
    #[test]
    fn a_bigtiff_with_extra_samples_reads() {
        let file = |big: bool, photometric: u64, extras: &[u64], data: &[u8]| {
            let entries = [
                (256, 3, vec![1]),
                (257, 3, vec![1]),
                (258, 3, vec![8; data.len()]),
                (259, 3, vec![1]),
                (262, 3, vec![photometric]),
                (273, 4, vec![if big { 16 } else { 8 }]),
                (277, 3, vec![data.len() as u64]),
                (278, 4, vec![1]),
                (279, 4, vec![data.len() as u64]),
                (338, 3, extras.to_vec()),
            ];
            tiff_file(big, &entries, data)
        };
        for big in [false, true] {
            let read = |bytes: &[u8]| extra_samples_tiff_rgba(bytes, |c| [1.0 - c[0], 1.0, 0.0]).map(image::RgbaImage::into_raw);
            let gray = file(big, 0, &[2], &[0, 128]);
            assert_eq!(read(&gray), (!big).then(|| vec![255, 255, 255, 128]), "gray, BigTIFF: {big}");
            assert_eq!(tiff_channels_left_out(&gray), 0, "gray, BigTIFF: {big}");
            assert!(tiff_samples_fit(&gray, 6), "gray, BigTIFF: {big}");
            assert_eq!(read(&file(big, 5, &[0, 2], &[255, 0, 0, 0, 7, 128])), Some(vec![0, 255, 0, 128]), "CMYK, BigTIFF: {big}");
        }
    }

    /// The profile of a TIFF or BigTIFF of palette colors is read, though the decoder gives them no
    /// color type.
    #[test]
    fn a_palette_tiff_gives_its_profile() {
        for big in [false, true] {
            let entries = [
                (256, 3, vec![1]),
                (257, 3, vec![1]),
                (258, 3, vec![1]),
                (259, 3, vec![1]),
                (262, 3, vec![3]),
                (273, 4, vec![if big { 16 } else { 8 }]),
                (277, 3, vec![1]),
                (278, 4, vec![1]),
                (279, 4, vec![1]),
                (320, 3, vec![0, 65_535, 0, 0, 0, 0]),
                (34675, 7, vec![9; 20]),
            ];
            let file = tiff_file(big, &entries, &[128]);
            assert_eq!(tiff_icc_profile(&file), Some(vec![9; 20]), "BigTIFF: {big}");
            assert_eq!(tiff_icc_profile_stored_len(&file), Some(20), "BigTIFF: {big}");
        }
    }

    /// The samples of a pixel that are neither its color nor its alpha are counted.
    #[test]
    fn a_tiffs_channels_left_out_are_counted() {
        let left = |photometric: u64, samples: usize, extras: &[u64]| {
            let mut entries = vec![
                (256, 3, vec![1]),
                (257, 3, vec![1]),
                (258, 3, vec![8; samples]),
                (259, 3, vec![1]),
                (262, 3, vec![photometric]),
                (273, 4, vec![8]),
                (277, 3, vec![samples as u64]),
                (278, 4, vec![1]),
                (279, 4, vec![samples as u64]),
            ];
            if !extras.is_empty() {
                entries.push((338, 3, extras.to_vec()));
            }
            tiff_channels_left_out(&tiff_file(false, &entries, &vec![0; samples]))
        };
        for (photometric, color) in [(1, 1), (2, 3), (8, 3), (5, 4)] {
            assert_eq!(left(photometric, color, &[]), 0, "photometric {photometric}: color alone");
            assert_eq!(left(photometric, color + 1, &[2]), 0, "photometric {photometric}: alpha");
            assert_eq!(left(photometric, color + 1, &[0]), 1, "photometric {photometric}: a channel that isn't alpha");
            assert_eq!(left(photometric, color + 2, &[0, 1]), 1, "photometric {photometric}: alpha after another channel");
            assert_eq!(left(photometric, color + 2, &[2, 2]), 1, "photometric {photometric}: a second alpha");
        }
        assert_eq!(left(2, 4, &[]), 0, "a fourth RGB sample is alpha without the tag");
        assert_eq!(left(1, 2, &[]), 1, "a second gray sample isn't");
        // The image decoder, which takes it for alpha, reads the pixel when 6 bytes are too many.
        assert_eq!(crate::with_max_raster_alloc(5, || left(1, 2, &[])), 0, "a second gray sample past the allowance");
        assert_eq!(tiff_channels_left_out(b"not an image"), 0);
    }

    /// A CMYK image has as many pixels as the limit one image has now holds at four bytes each. A
    /// short file is decoded within the usual limit.
    #[test]
    fn cmyk_pixels_follow_the_current_limit() {
        let held = |max: u64, w: u32, h: u32| crate::with_max_raster_alloc(max, || pixels(w, h));
        assert_eq!(held(3 << 30, 32_768, 24_576), Some(3 << 28), "at the limit");
        assert_eq!(held(3 << 30, 32_768, 24_577), None);
        assert_eq!(held(16 << 30, 65_536, 65_536), Some(4 << 30), "16 GiB");
        assert_eq!(held(16 << 30, 65_536, 65_537), None);
        crate::with_max_raster_alloc(16 << 30, || {
            assert_eq!(ink_limits(&[0; 100]).max_alloc, crate::MAX_RASTER_ALLOC);
            assert_eq!(ink_limits(&vec![0; 1 << 22]).max_alloc, 16 << 30);
        });
    }

    /// Past the usual limit, the samples and their copy must fit together.
    #[test]
    fn sixteen_bit_inks_past_the_usual_limit_fit_with_their_copy() {
        crate::with_max_raster_alloc(6 << 30, || {
            assert_eq!(check_deep_inks_room(3 << 30, 6 << 30), Ok(()));
            assert_eq!(check_deep_inks_room((3 << 30) + 1, (6 << 30) + 2), Err(TooLarge));
            let size = (32_768, 13_000);
            let limits = craft_image_codecs::Limits { max_alloc: crate::max_raster_alloc(), ..Default::default() };
            let samples = u64::from(size.0) * u64::from(size.1) * 8;
            // Refuse the reservation so the test can see whether it was attempted.
            let asked = |held| {
                BYTES_ASKED.set(0);
                assert_eq!(with_image_room(0, || room_for_inks(size, 2, held, &limits)), Err(TooLarge));
                BYTES_ASKED.get()
            };
            assert_eq!(asked(samples * 2), 0);
            assert_eq!(asked(samples + samples / 2), samples);
        });
        crate::with_max_raster_alloc(crate::MAX_RASTER_ALLOC, || {
            assert_eq!(check_deep_inks_room(crate::MAX_RASTER_ALLOC, crate::MAX_RASTER_ALLOC * 2), Ok(()));
        });
    }

    /// The whole-image check used by page_inks rejects a peak above the limit before decoding.
    #[test]
    fn whole_page_inks_refuse_a_peak_past_the_limit() {
        let samples = 3 << 30;
        let limit = 6 << 30;
        crate::with_max_raster_alloc(limit, || {
            assert_eq!(check_deep_inks_room(samples, samples + samples / 2), Ok(()));
            assert_eq!(check_deep_inks_room(samples, limit), Ok(()));
            assert_eq!(check_deep_inks_room(samples, limit + 1), Err(TooLarge));
        });
    }

    /// Past the usual limit, the metadata counts for a 16-bit CMYK TIFF read in groups of rows too: the
    /// inks, a group and the profile must fit one image's limit before memory for the inks is asked for.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn inks_read_in_groups_past_the_limit_with_their_metadata_are_refused() {
        // Three Deflate strips, the first two just short of half of the rows. Their data isn't decoded: they
        // point at the profile, which is long enough for that many samples.
        let (width, height, rows, profile) = (32_768u64, 8193u64, 4096u64, 1u64 << 20);
        let entries = [
            (256, 4, vec![width]),
            (257, 4, vec![height]),
            (258, 3, vec![16; 4]),
            (259, 3, vec![8]),
            (262, 3, vec![5]),
            (273, 4, vec![8; 3]),
            (277, 3, vec![4]),
            (278, 4, vec![rows]),
            (279, 4, vec![profile; 3]),
            (34675, 7, vec![7; 1 << 20]),
        ];
        let blob = ImageBlob::new("image/tiff", tiff_file(false, &entries, &[0; 8]));
        let samples = width * height * 8;
        let held = width * height * 4 + width * rows * 8 + profile;
        assert!(samples > crate::MAX_RASTER_ALLOC && held > samples);
        let page = cmyk_page(&blob.bytes).unwrap();
        let read = deep_read(&blob.bytes, page.index, page.deep_size().unwrap());
        assert!(read.bands.is_some(), "read in groups");
        assert_eq!(read.held, held);
        // Without memory for the inks, the bytes asked for show whether the read got that far.
        let asked = |max| {
            crate::with_max_raster_alloc(max, || {
                BYTES_ASKED.set(0);
                assert_eq!(with_image_room(0, || blob.try_cmyk()), Err(TooLarge));
                (blob.inks_past_limit(), BYTES_ASKED.get())
            })
        };
        assert_eq!(asked(held - 1), (true, 0));
        assert_eq!(asked(held), (false, samples / 2));
    }

    #[test]
    fn group3_tiff_reads_with_four_bytes_per_pixel() {
        // One T.4 row: four fill bits, EOL (000000000001), white (000111), black (010).
        let strip = [0x00, 0x01, 0x1d, 0x00];
        let entries = [
            (256, 4, vec![2]),
            (257, 4, vec![1]),
            (258, 3, vec![1]),
            (259, 3, vec![3]),
            (262, 3, vec![0]),
            (273, 4, vec![8]),
            (277, 3, vec![1]),
            (278, 4, vec![1]),
            (279, 4, vec![strip.len() as u64]),
            (292, 4, vec![4]),
        ];
        let file = tiff_file(false, &entries, &strip);
        let read = |room| with_image_room(room, || group3_tiff_rgba(&file)).unwrap();
        assert_eq!(read(8).unwrap().into_raw(), [255, 255, 255, 255, 0, 0, 0, 255]);
        assert_eq!(read(7).unwrap_err(), Group3Error::TooLarge { w: 2, h: 1 });
    }

    /// A 30,000 by 30,000 Group 3 TIFF with one strip at `offset` claiming `len` bytes.
    fn large_group3(len: usize, t4_options: u64, offset: u64) -> Vec<u8> {
        let entries = [
            (256, 4, vec![30_000]),
            (257, 4, vec![30_000]),
            (258, 3, vec![1]),
            (259, 3, vec![3]),
            (262, 3, vec![0]),
            (273, 4, vec![offset]),
            (277, 3, vec![1]),
            (278, 4, vec![30_000]),
            (279, 4, vec![len as u64]),
            (292, 4, vec![t4_options]),
        ];
        tiff_file(false, &entries, &vec![0; len])
    }

    /// A Group 3 TIFF of 3.6 billion bytes as RGBA is read when one image may take 4 GiB. Its strip is
    /// checked before memory is reserved: 30,000 one-dimensional rows of 30,000 pixels have at least
    /// 141 bits each, 528,750 bytes, and two-dimensional ones a bit each.
    #[test]
    fn a_large_group3_tiff_reserves_no_memory_for_a_strip_too_short_for_its_rows() {
        let read = |max: u64, len: usize, t4_options: u64, offset: u64| {
            let file = large_group3(len, t4_options, offset);
            crate::with_max_raster_alloc(max, || with_image_room(0, || group3_tiff_rgba(&file))).unwrap().unwrap_err()
        };
        let too_large = |e: Group3Error| matches!(e, Group3Error::TooLarge { w: 30_000, h: 30_000 });
        assert!(too_large(read(2 << 30, 600_000, 0, 8)), "past the limit");
        let short = read(4 << 30, 528_748, 0, 8);
        assert!(matches!(short, Group3Error::Damaged(craft_stream_codecs::CcittErrorKind::UnexpectedEof)), "{short:?}");
        // The count is long enough, but the offset leaves too few bytes.
        let short = read(4 << 30, 528_750, 0, 1024);
        assert_eq!(short, Group3Error::Damaged(craft_stream_codecs::CcittErrorKind::UnexpectedEof));
        // Refused only for want of memory, of which there is none here.
        assert!(too_large(read(4 << 30, 528_750, 0, 8)), "long enough");
        assert!(too_large(read(4 << 30, 200_000, 1, 8)), "two-dimensional rows");
        let file = large_group3(200_000, 0, 8);
        let within = |most: u64| crate::with_max_raster_alloc(4 << 30, || with_image_room(0, || group3_tiff_rgba_within(&file, most)));
        assert!(matches!(within(2 << 30), Some(Err(Group3Error::TooLarge { .. }))), "past the caller's limit");
        assert!(matches!(within(4 << 30), Some(Err(Group3Error::Damaged(_)))), "within it: the strip is too short");
    }

    /// Patched bytes read the same whole, a byte at a time and after a seek into a patch.
    #[test]
    fn patched_bytes_read_with_their_patches() {
        use std::io::{BufRead, Read, Seek, SeekFrom};
        let bytes: Vec<u8> = (10..30).collect();
        let patched = || Patched { bytes: Cursor::new(&bytes[..]), patches: vec![(4, vec![1, 0]), (19, vec![7, 7])] };
        let want = [10, 11, 12, 13, 1, 0, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 7];
        let mut whole = Vec::new();
        patched().read_to_end(&mut whole).unwrap();
        assert_eq!(whole, want);
        let mut one = patched();
        let bytewise: Vec<u8> = (0..want.len())
            .map(|_| {
                let mut b = [0];
                assert_eq!(one.read(&mut b).unwrap(), 1);
                b[0]
            })
            .collect();
        assert_eq!(bytewise, want);
        let (mut lent, mut slices) = (patched(), Vec::new());
        while let Some(slice) = Some(lent.fill_buf().unwrap().to_vec()).filter(|slice| !slice.is_empty()) {
            lent.consume(slice.len());
            slices.push(slice);
        }
        assert_eq!(slices.concat(), want);
        assert_eq!(slices.len(), 4, "the file and the patches in turn");
        let mut from = patched();
        from.seek(SeekFrom::Start(5)).unwrap();
        let mut b = [9; 3];
        from.read_exact(&mut b).unwrap();
        assert_eq!(b, [0, 16, 17], "the second byte of the first patch, then the file");
    }

    #[test]
    fn cmyk_alpha_must_name_a_sample_the_pixel_has() {
        let bytes = extras_tiff::<Cmyk6x8>(&[0, 0, 2], &[0, 0, 0, 255, 9, 255]);
        assert!(extra_samples_tiff_inks(&bytes).is_err(), "a named alpha beyond the pixel cannot become opaque");
    }

    /// A grayscale TIFF whose alpha follows another extra sample reads that alpha.
    #[test]
    fn a_grayscale_tiff_with_alpha_after_another_extra_sample_reads_its_alpha() {
        let read =
            |extra: [u16; 2], data: &[u8]| extra_samples_tiff_rgba(&extras_tiff::<Gray3x8>(&extra, data), |_| [0.0; 3]).expect("reads").into_raw();
        // A gray of 64 at an alpha of 204 (premultiplied: 51), with an extra sample of 9.
        assert_eq!(read([0, 2], &[64, 9, 204]), [64, 64, 64, 204], "unassociated");
        assert_eq!(read([0, 1], &[51, 9, 204]), [64, 64, 64, 204], "associated, divided back out");
        assert_eq!(read([2, 0], &[64, 204, 9]), [64, 64, 64, 204], "the alpha first");
        assert_eq!(read([0, 0], &[64, 9, 204]), [64, 64, 64, 255], "no alpha: opaque");
    }

    /// A grayscale TIFF whose white is zero (PhotometricInterpretation 0), with alpha, reads with
    /// its levels turned around.
    #[test]
    fn a_white_is_zero_grayscale_tiff_with_alpha_reads_as_rgba() {
        // White, opaque; black at an alpha of 128.
        let bytes = extras_tiff::<WhiteGray2x8>(&[2], &[0, 255, 255, 128]);
        let px = extra_samples_tiff_rgba(&bytes, |_| [0.0; 3]).expect("reads");
        assert_eq!(px.into_raw(), [255, 255, 255, 255, 0, 0, 0, 128]);
    }

    /// A header claiming more tiles than can be counted: (2^32 − 1)² pixels in tiles of one pixel,
    /// times 2 planes.
    #[test]
    fn tiffs_with_more_tiles_than_can_be_counted_are_oversized() {
        let header = |planar: u32| {
            let mut f = b"II*\0\x08\0\0\0".to_vec();
            let entries = [(256u16, u32::MAX), (257, u32::MAX), (258, 8), (262, 1), (277, 2), (284, planar), (322, 1), (323, 1), (324, 0), (325, 0)];
            f.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
            for (tag, v) in entries {
                f.extend([tag.to_le_bytes(), 4u16.to_le_bytes()].concat());
                f.extend([1u32.to_le_bytes(), v.to_le_bytes()].concat());
            }
            f.extend([0; 4]);
            f
        };
        assert_eq!(oversized_tiff(&header(2)), Some((u32::MAX, u32::MAX)));
        assert_eq!(oversized_tiff(&header(1)), Some((u32::MAX, u32::MAX)), "one plane: countable, but past MAX_TIFF_CHUNKS");
        assert!(tiff(&header(2)).is_none(), "not decoded");
    }

    /// A header claiming more strips than can be counted: 2^31 + 1 rows, a strip each, times 2
    /// planes. The decoder counts strips when the file has strip offsets, tile sizes or not, and
    /// reads a LONG8 value from where the entry points.
    #[test]
    fn tiffs_with_more_strips_than_can_be_counted_are_oversized() {
        // Each entry holds one value of type 3 (SHORT), 4 (LONG) or 16 (LONG8, after the directory).
        let header = |entries: &[(u16, u16, u32)]| {
            let after = 8 + 2 + 12 * entries.len() + 4;
            let mut f = b"II*\0\x08\0\0\0".to_vec();
            f.extend(u16::try_from(entries.len()).unwrap().to_le_bytes());
            let mut wide = vec![];
            for &(tag, ty, v) in entries {
                f.extend([tag.to_le_bytes(), ty.to_le_bytes()].concat());
                f.extend(1u32.to_le_bytes());
                if ty == 16 {
                    f.extend(u32::try_from(after + wide.len()).unwrap().to_le_bytes());
                    wide.extend(u64::from(v).to_le_bytes());
                } else {
                    f.extend(v.to_le_bytes());
                }
            }
            f.extend([0; 4]);
            f.extend(wide);
            f
        };
        let tall = 1u32 << 31 | 1;
        let strips = [(256, 4, 1), (257, 4, tall), (258, 3, 8), (262, 3, 1), (273, 4, 0), (277, 3, 2), (278, 4, 1), (279, 4, 0), (284, 3, 2)];
        assert_eq!(oversized_tiff(&header(&strips)), Some((1, tall)));
        let tile_sizes = [&strips[..], &[(322, 4, u32::MAX), (323, 4, u32::MAX)]].concat();
        assert_eq!(oversized_tiff(&header(&tile_sizes)), Some((1, tall)), "tile sizes without tile offsets");
        let mut long8 = strips;
        long8[1] = (257, 16, tall);
        assert_eq!(oversized_tiff(&header(&long8)), Some((1, tall)), "ImageLength as a LONG8");
        for h in [header(&tile_sizes), header(&long8)] {
            assert!(tiff(&h).is_none(), "not decoded");
        }
    }

    /// A little-endian TIFF, or BigTIFF when `big`, holding `data` right after its header (from
    /// byte 8, or 16 in a BigTIFF), then one directory of `entries` (tag, field type, values). An
    /// entry's values sit in the entry when they fit, otherwise after the directory.
    fn tiff_file(big: bool, entries: &[(u16, u16, Vec<u64>)], data: &[u8]) -> Vec<u8> {
        let (word, head) = if big { (8, 16) } else { (4, 8) };
        let put = |f: &mut Vec<u8>, v: u64, n: usize| f.extend(&v.to_le_bytes()[..n]);
        let mut f = if big { b"II+\0\x08\0\0\0".to_vec() } else { b"II*\0".to_vec() };
        let ifd = head + data.len();
        put(&mut f, ifd as u64, word);
        f.extend(data);
        put(&mut f, entries.len() as u64, if big { 8 } else { 2 });
        let after = f.len() + entries.len() * (4 + 2 * word) + word;
        let mut tail = vec![];
        for (tag, ty, values) in entries {
            let width = match ty {
                1 | 7 => 1,
                3 => 2,
                4 => 4,
                _ => 8,
            };
            f.extend([tag.to_le_bytes(), ty.to_le_bytes()].concat());
            put(&mut f, values.len() as u64, word);
            let mut v = vec![];
            for &x in values {
                put(&mut v, x, width);
            }
            if v.len() <= word {
                v.resize(word, 0);
                f.extend(v);
            } else {
                put(&mut f, (after + tail.len()) as u64, word);
                tail.extend(v);
            }
        }
        put(&mut f, 0, word);
        f.extend(tail);
        f
    }

    /// The color encoding is that of the image a TIFF is shown as, and the page list gives the same.
    #[test]
    fn the_color_encoding_is_read_from_the_image_after_a_reduced_copy() {
        use tiff::encoder::colortype::{Gray8, RGB8};
        let gray_copy = pages(|enc| {
            add_page::<Gray8>(enc, &PageTags { subfile: 1, ..PageTags::default() }, &[10]);
            add_page::<RGB8>(enc, &PageTags::default(), &[1, 2, 3]);
        });
        assert_eq!(shown_photometric(&gray_copy), Some(2));
        assert!(tiff_is_rgb(&gray_copy));
        let entries = |ty: u16, values: &[u64]| [(256, 4, vec![1]), (257, 4, vec![1]), (262, ty, values.to_vec())];
        for big in [false, true] {
            // In the entry, after the directory, of another integer type, and values that name no encoding.
            for (ty, values, want) in [
                (3, vec![9], Some(9)),
                (4, vec![9, 1, 1], Some(9)),
                (3, vec![9, 1, 1, 1, 1], Some(9)),
                (1, vec![9], Some(9)),
                (4, vec![0x1_0009], None),
                (7, vec![9], None),
                (3, vec![], None),
            ] {
                let file = tiff_file(big, &entries(ty, &values), &[]);
                assert_eq!(shown_photometric(&file), want, "BigTIFF {big}, type {ty}, {values:?}");
                assert_eq!(tiff_is_icc_lab(&file), want == Some(9), "BigTIFF {big}, type {ty}, {values:?}");
                assert_eq!(craft_image_codecs::tiff_info(&file).unwrap().pages[0].photometric, want, "BigTIFF {big}, type {ty}, {values:?}");
            }
        }
        assert_eq!(shown_photometric(b"not an image"), None);
        let big_endian = [&b"MM\0*\0\0\0\x08"[..], &[0, 1], &[1, 6, 0, 3, 0, 0, 0, 1, 0, 9, 0, 0], &[0; 4]].concat();
        assert_eq!(shown_photometric(&big_endian), Some(9), "big-endian");
        // An entry of an unknown type is passed over; one of a type that isn't an integer is the tag's.
        for (ty, want) in [(99, Some(9)), (7, None)] {
            let file = tiff_file(false, &[(262, ty, vec![2]), (262, 3, vec![9])], &[]);
            assert_eq!(shown_photometric(&file), want, "type {ty} first");
            assert_eq!(craft_image_codecs::tiff_info(&file).unwrap().pages[0].photometric, want, "type {ty} first");
        }
        // Values after the directory: cut off inside the first one, and at an offset no file reaches.
        for (big, values) in [(false, 3), (true, 5)] {
            let mut file = tiff_file(big, &entries(3, &vec![9; values]), &[]);
            file.truncate(file.len() - 2 * values + 1);
            assert_eq!(shown_photometric(&file), None, "BigTIFF {big}: cut off");
            let (at, word) = if big { (16 + 8 + 2 * 20 + 12, 8) } else { (8 + 2 + 2 * 12 + 8, 4) };
            file[at..at + word].fill(0xff);
            assert_eq!(shown_photometric(&file), None, "BigTIFF {big}: past the end");
        }
    }

    #[test]
    fn tiff_profile_lengths_reject_unsupported_tags_without_reading_payloads() {
        assert!(tiff_icc_profile_len(b"not an image").is_none());
        for big in [false, true] {
            check_profile_lengths(big);
        }
    }

    /// The lengths the profile readers give for the ICC tags of a TIFF, or a BigTIFF when `big`.
    fn check_profile_lengths(big: bool) {
        let base = vec![
            (256, 4, vec![1]),
            (257, 4, vec![1]),
            (258, 3, vec![8]),
            (262, 3, vec![1]),
            (273, 4, vec![if big { 16 } else { 8 }]),
            (277, 3, vec![1]),
            (278, 4, vec![1]),
            (279, 4, vec![1]),
        ];
        let untagged = tiff_file(big, &base, &[90]);
        assert!(tiff_icc_profile_len(&untagged).is_none());
        assert!(!tiff_has_icc_tag(&untagged));
        for (ty, payload) in [(1, vec![10, 20, 30]), (7, vec![10, 20, 30]), (3, vec![10, 20, 30]), (7, vec![]), (u16::MAX, vec![10])] {
            let mut entries = base.clone();
            entries.push((34675, ty, payload.clone()));
            let bytes = tiff_file(big, &entries, &[90]);
            let supported = matches!(ty, 1 | 7) && !payload.is_empty();
            let len = tiff_icc_profile_len(&bytes);
            assert!(tiff_has_icc_tag(&bytes), "field type {ty}");
            assert_eq!(len.is_some(), supported);
            if supported {
                assert_eq!(len, Some(payload.len() as u64));
                // A profile of four bytes or fewer is held in the entry itself.
                assert_eq!(tiff_icc_profile_stored_len(&bytes), len);
                assert_eq!(tiff_icc_profile(&bytes), Some(payload.iter().map(|&v| v as u8).collect()));
            } else {
                assert!(tiff_icc_profile_stored_len(&bytes).is_none());
            }
        }
        // Point a supported out-of-line tag beyond EOF: its size can still be read safely.
        let mut entries = base;
        entries.push((34675, 7, vec![10; 16]));
        let mut bytes = tiff_file(big, &entries, &[90]);
        assert_eq!(tiff_icc_profile_stored_len(&bytes), Some(16));
        bytes.truncate(bytes.len() - 16);
        assert_eq!(tiff_icc_profile_len(&bytes), Some(16));
        assert!(tiff_icc_profile_stored_len(&bytes).is_none());
        assert!(tiff_icc_profile(&bytes).is_none());
        // One byte short of the declared length is outside the file too.
        let mut short = tiff_file(big, &entries, &[90]);
        short.truncate(short.len() - 1);
        assert!(tiff_icc_profile_stored_len(&short).is_none());
    }

    #[test]
    fn tiff_icc_presence_only_reads_the_first_directory() {
        let mut header = b"MM\0*\0\0\0\x08\0\0\0\0\0\x0e".to_vec();
        // An empty IFD0 points to IFD1, which has no size either, so it is not the image shown. IFD1
        // has an ICC tag with an unknown field type.
        let second = b"\0\x01\x87\x73\xff\xff\0\0\0\x01\0\0\0\0\0\0\0\0";
        header.extend_from_slice(second);
        assert!(!tiff_has_icc_tag(&header));
        header[7] = 14; // Make the ICC declaration part of IFD0.
        assert!(tiff_has_icc_tag(&header));
        assert!(!tiff_has_icc_tag(&header[..header.len() - 5]), "truncated entry");
    }

    /// The tags of a page [`add_page`] writes beside those of its pixels.
    #[derive(Default)]
    struct PageTags<'a> {
        /// NewSubfileType: 0 a page, 1 a reduced copy, 4 a mask.
        subfile: u32,
        extra: &'a [u16],
        orientation: Option<u16>,
        ppi: Option<u32>,
        icc: Option<&'a [u8]>,
    }

    /// Writes a one-row page of `C`'s pixels `data`.
    fn add_page<C: tiff::encoder::colortype::ColorType>(
        enc: &mut tiff::encoder::TiffEncoder<&mut Cursor<Vec<u8>>>,
        tags: &PageTags,
        data: &[C::Inner],
    ) where
        [C::Inner]: tiff::encoder::TiffValue,
    {
        use tiff::encoder::Rational;
        use tiff::tags::{ResolutionUnit, Tag};
        let mut img = enc.new_image::<C>(u32::try_from(data.len() / C::BITS_PER_SAMPLE.len()).unwrap(), 1).unwrap();
        img.encoder().write_tag(Tag::NewSubfileType, tags.subfile).unwrap();
        if !tags.extra.is_empty() {
            img.encoder().write_tag(Tag::ExtraSamples, tags.extra).unwrap();
        }
        if let Some(orientation) = tags.orientation {
            img.encoder().write_tag(Tag::Orientation, orientation).unwrap();
        }
        if let Some(n) = tags.ppi {
            img.resolution(ResolutionUnit::Inch, Rational { n, d: 1 });
        }
        if let Some(icc) = tags.icc {
            img.encoder().write_tag(Tag::IccProfile, icc).unwrap();
        }
        img.write_data(data).unwrap();
    }

    /// A TIFF of the pages `add` writes.
    fn pages(add: impl FnOnce(&mut tiff::encoder::TiffEncoder<&mut Cursor<Vec<u8>>>)) -> Vec<u8> {
        let mut file = Cursor::new(Vec::new());
        add(&mut tiff::encoder::TiffEncoder::new(&mut file).unwrap());
        file.into_inner()
    }

    #[test]
    fn a_tiff_with_only_reduced_copies_reads_the_first_directory() {
        use tiff::encoder::colortype::Gray8;

        let copy = PageTags { subfile: 1, ..PageTags::default() };
        let file = pages(|enc| {
            add_page::<Gray8>(enc, &copy, &[10]);
            add_page::<Gray8>(enc, &copy, &[20, 30]);
        });
        let mut d = tiff::decoder::Decoder::new(shown_image(&file).unwrap()).unwrap();
        assert_eq!(d.dimensions().unwrap(), (1, 1));
    }

    /// A TIFF whose first directory is a reduced copy or a mask with extra samples reads as the full
    /// image after it, with its extra samples; one whose first directory is a page reads as that
    /// page.
    #[test]
    fn extra_samples_are_read_from_the_image_after_a_reduced_copy() {
        let naive = |[c, m, y, k]: [f32; 4]| [(1.0 - c) * (1.0 - k), (1.0 - m) * (1.0 - k), (1.0 - y) * (1.0 - k)];
        let full = [20, 20, 20, 255, 30, 30, 30, 64].to_vec();
        for (subfile, want) in [(1, full.clone()), (4, full), (0, vec![10, 10, 10, 128])] {
            let gray = pages(|enc| {
                add_page::<GrayExtra8>(enc, &PageTags { subfile, extra: &[2], ..PageTags::default() }, &[10, 128]);
                add_page::<GrayExtra8>(enc, &PageTags { extra: &[2], ..PageTags::default() }, &[20, 255, 30, 64]);
            });
            assert_eq!(extra_samples_tiff_rgba(&gray, naive).expect("reads").into_raw(), want, "NewSubfileType {subfile}");
        }
        // The alpha after another extra sample, read as gray with the directory's
        // PhotometricInterpretation replaced.
        let cmyk = pages(|enc| {
            add_page::<Cmyk6x8>(enc, &PageTags { subfile: 1, extra: &[0, 2], ..PageTags::default() }, &[0, 200, 0, 0, 9, 7]);
            add_page::<Cmyk6x8>(enc, &PageTags { extra: &[0, 2], ..PageTags::default() }, &[255, 0, 0, 0, 9, 128, 0, 0, 0, 255, 9, 64]);
        });
        assert_eq!(extra_samples_tiff_rgba(&cmyk, naive).expect("reads").into_raw(), [0, 255, 255, 128, 0, 0, 0, 64]);
        let (inks, alpha) = extra_samples_tiff_inks(&cmyk).unwrap().expect("inks with alpha");
        assert_eq!((inks.width, inks.data, alpha), (2, vec![255, 0, 0, 0, 0, 0, 0, 255], vec![128, 64]));
    }

    /// The inks, profile, orientation and resolution of a TIFF are those of the image its pixels
    /// show, not those of a reduced copy with alpha before it.
    #[test]
    fn a_tiffs_inks_and_tags_are_read_from_the_image_after_a_reduced_copy() {
        use tiff::encoder::colortype::{CMYK8, CMYKA8, RGB8};
        let copy = PageTags { subfile: 1, extra: &[2], orientation: Some(3), ppi: Some(72), icc: Some(&[1; 5]) };
        let full = PageTags { orientation: Some(6), ppi: Some(300), icc: Some(&[2; 9]), ..PageTags::default() };
        let data = [255, 0, 7, 0, 0, 34, 0, 78];
        let cmyk = pages(|enc| {
            add_page::<CMYKA8>(enc, &copy, &[0, 200, 0, 0, 128]);
            add_page::<CMYK8>(enc, &full, &data);
        });
        assert_eq!(crate::header_size(&cmyk), Some((2, 1)));
        assert_eq!(tiff_icc_profile(&cmyk), Some(vec![2; 9]));
        assert_eq!(tiff_icc_profile_stored_len(&cmyk), Some(9));
        assert_eq!(tiff_orientation(&cmyk), Some(6));
        assert_eq!(exif_orientation(&cmyk), Some(image::metadata::Orientation::Rotate90));
        assert_eq!(crate::ppi::resolution(&cmyk), Some((300.0, 300.0)));
        assert!(extra_samples_tiff_rgba(&cmyk, |_| [0.0; 3]).is_none(), "the image has no alpha");
        let stored = stored_cmyk_tiff(&cmyk, Some((300.0, 300.0))).expect("its inks are kept");
        assert_eq!(craft_image_codecs::tiff_info(&stored).unwrap().pages.len(), 1, "stored without the copy");
        assert_eq!(ImageBlob::new("image/tiff", stored).cmyk(), Inks::new(2, 1, data.to_vec()));
        let blob = ImageBlob::new("image/tiff", cmyk);
        assert!(blob.is_cmyk());
        assert_eq!(blob.pixel_size(), Some((2, 1)));
        assert_eq!(blob.cmyk(), Inks::new(2, 1, data.to_vec()));
        // An RGB image without tags of its own takes none of the copy's.
        let rgb = pages(|enc| {
            add_page::<CMYKA8>(enc, &copy, &[0, 200, 0, 0, 128]);
            add_page::<RGB8>(enc, &PageTags::default(), &[1, 2, 3, 4, 5, 6]);
        });
        assert!(extra_samples_tiff_rgba(&rgb, |_| [0.0; 3]).is_none());
        assert!(!tiff_has_icc_tag(&rgb));
        assert_eq!((tiff_icc_profile(&rgb), exif_orientation(&rgb), crate::ppi::resolution(&rgb)), (None, None, None));
        let blob = ImageBlob::new("image/tiff", rgb);
        assert!(!blob.is_cmyk());
        assert_eq!(blob.cmyk(), None);
        assert_eq!(blob.gray_source(), None);
    }

    /// Taking the orientation out of a TIFF changes the tag of the image it shows, and leaves the
    /// reduced copy before that image as it is.
    #[test]
    fn a_tiff_without_its_orientation_keeps_its_other_pages() {
        use tiff::encoder::colortype::RGB8;
        let file = |orientation| {
            pages(|enc| {
                let copy = PageTags { subfile: 1, orientation: Some(3), ..PageTags::default() };
                add_page::<RGB8>(enc, &copy, &[9, 9, 9]);
                add_page::<RGB8>(enc, &PageTags { orientation: Some(orientation), ..PageTags::default() }, &[1, 2, 3, 4, 5, 6]);
            })
        };
        assert_eq!(crate::decode::without_orientation(&file(6)), Some(file(1)));
        assert_eq!(crate::decode::without_orientation(&file(1)), None);
    }

    #[test]
    fn a_big_endian_bigtiff_only_changes_a_single_long8_orientation() {
        let file = |ty: u16, count: u64, value: u64| {
            let mut bytes = b"MM\0+\0\x08\0\0".to_vec();
            bytes.extend_from_slice(&16u64.to_be_bytes());
            bytes.extend_from_slice(&3u64.to_be_bytes());
            // ImageWidth, ImageLength, and Orientation.
            for (tag, ty, count, value) in [(256u16, 16, 1, 2), (257, 16, 1, 1), (274, ty, count, value)] {
                bytes.extend_from_slice(&tag.to_be_bytes());
                bytes.extend_from_slice(&ty.to_be_bytes());
                bytes.extend_from_slice(&count.to_be_bytes());
                bytes.extend_from_slice(&value.to_be_bytes());
            }
            bytes.extend_from_slice(&0u64.to_be_bytes());
            bytes
        };
        assert_eq!(tiff_without_orientation(&file(16, 1, 6)), Some(file(16, 1, 1)));
        assert_eq!(tiff_without_orientation(&file(16, 1, 9)), None);
        assert_eq!(tiff_without_orientation(&file(16, 2, 6)), None);
        assert_eq!(tiff_without_orientation(&file(2, 1, 6)), None);
    }

    /// A clipping path around one pixel is around the same pixel after each orientation turns the
    /// image.
    #[test]
    fn a_clipping_path_turns_with_its_pixels() {
        for exif in 1..=8 {
            let orientation = image::metadata::Orientation::from_exif(exif).unwrap();
            // Only the last pixel of the first row is marked.
            let mut px = image::DynamicImage::new_luma8(3, 2);
            px.as_mut_luma8().unwrap().put_pixel(2, 0, image::Luma([255]));
            px.apply_orientation(orientation);
            let (x, y, _) = px.to_luma8().enumerate_pixels().find(|(_, _, p)| p.0 == [255]).map(|(x, y, p)| (x, y, *p)).unwrap();
            let (x, y) = (f64::from(x), f64::from(y));
            let clip = craft_geom::shapes::rectangle(craft_geom::Rect::new(2.0, 0.0, 3.0, 1.0)).transformed(turn(orientation, 3.0, 2.0));
            assert_eq!(clip.bounds(), Some(craft_geom::Rect::new(x, y, x + 1.0, y + 1.0)), "orientation {exif}");
        }
    }

    /// A TIFF of 32-bit inks after a reduced copy is stored as that image alone, at 16 bits, and a
    /// reduced copy of 32-bit inks doesn't make the RGB image after it a CMYK one.
    #[test]
    fn deep_inks_are_read_from_the_image_after_a_reduced_copy() {
        use tiff::encoder::colortype::{CMYK8, CMYK32, RGB8};
        let copy = PageTags { subfile: 1, ..PageTags::default() };
        // Full cyan and a yellow too faint for 8 bits.
        let px = [65_535u16, 0, 32, 0];
        let deep = pages(|enc| {
            add_page::<CMYK8>(enc, &copy, &[0, 200, 0, 0]);
            add_page::<CMYK32>(enc, &PageTags::default(), &[px, px].concat().iter().map(|&v| u32::from(v) << 16).collect::<Vec<_>>());
        });
        let stored = stored_cmyk_tiff(&deep, None).expect("its inks are kept");
        let blob = ImageBlob::new("image/tiff", deep);
        assert!(blob.is_cmyk() && blob.is_cmyk16());
        assert_eq!(blob.header_size(), Some((2, 1)));
        assert_eq!(blob.cmyk(), Inks::new(2, 1, vec![255, 0, 0, 0, 255, 0, 0, 0]));
        assert_eq!(craft_image_codecs::tiff_info(&stored).unwrap().pages.len(), 1, "stored without the copy");
        let stored = ImageBlob::new("image/tiff", stored);
        assert!(stored.is_cmyk16(), "stored at 16 bits");
        let grid = stored.grid_cmyk_samples(1, 1).unwrap().unwrap();
        assert_eq!(grid[0].0, [1.0, 0.0, 32.0 / 65_535.0, 0.0], "the faint ink");
        let rgb = pages(|enc| {
            add_page::<CMYK32>(enc, &copy, &[u32::MAX, 0, 0, 0]);
            add_page::<RGB8>(enc, &PageTags::default(), &[1, 2, 3, 4, 5, 6]);
        });
        assert!(!ImageBlob::new("image/tiff", rgb).is_cmyk());
    }

    /// A reduced copy whose colors the decoder doesn't know leaves the image after it readable, with
    /// its profile.
    #[test]
    fn an_image_after_a_reduced_copy_of_unknown_colors_is_read() {
        let mut file = pages(|enc| {
            add_page::<GrayExtra8>(enc, &PageTags { subfile: 1, extra: &[2], ..PageTags::default() }, &[10, 128]);
            add_page::<GrayExtra8>(enc, &PageTags { extra: &[2], icc: Some(&[2; 9]), ..PageTags::default() }, &[20, 255, 30, 64]);
        });
        // The copy's PhotometricInterpretation becomes one that no specification names.
        let ifd = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        let photometric = value_at(&file, ifd, 262);
        file[photometric..photometric + 2].copy_from_slice(&999u16.to_le_bytes());
        assert!(tiff::decoder::Decoder::new(Cursor::new(&file[..])).is_err(), "the decoder can't open the copy");
        let px = extra_samples_tiff_rgba(&file, |_| [0.0; 3]).expect("reads");
        assert_eq!(px.into_raw(), [20, 20, 20, 255, 30, 30, 30, 64]);
        assert_eq!(tiff_icc_profile(&file), Some(vec![2; 9]));
    }

    /// A BigTIFF is read with the image after a reduced copy first, and turned as that image's
    /// orientation says.
    #[test]
    fn a_bigtiff_is_read_from_the_image_after_a_reduced_copy() {
        use tiff::encoder::colortype::Gray8;
        use tiff::tags::Tag;

        let mut file = Cursor::new(Vec::new());
        {
            let mut enc = tiff::encoder::TiffEncoder::new_big(&mut file).unwrap();
            let mut copy = enc.new_image::<Gray8>(1, 1).unwrap();
            copy.encoder().write_tag(Tag::NewSubfileType, 1u32).unwrap();
            copy.encoder().write_tag(Tag::Orientation, 3u16).unwrap();
            copy.write_data(&[10]).unwrap();
            let mut full = enc.new_image::<Gray8>(2, 1).unwrap();
            full.encoder().write_tag(Tag::Orientation, 6u16).unwrap();
            full.write_data(&[20, 30]).unwrap();
        }
        let file = file.into_inner();
        let mut d = tiff::decoder::Decoder::new(shown_image(&file).unwrap()).unwrap();
        assert_eq!(d.dimensions().unwrap(), (2, 1));
        assert_eq!(tiff_orientation(&file), Some(6));
        assert_eq!(exif_orientation(&file), Some(image::metadata::Orientation::Rotate90));
    }

    /// The image after a reduced copy is held to the decoder's limits before the decoder opens it.
    #[test]
    fn an_oversized_image_after_a_reduced_copy_is_refused() {
        let mut file = pages(|enc| {
            add_page::<GrayExtra8>(enc, &PageTags { subfile: 1, extra: &[2], ..PageTags::default() }, &[10, 128]);
            add_page::<GrayExtra8>(enc, &PageTags { extra: &[2], ..PageTags::default() }, &[20, 255, 30, 64]);
        });
        assert_eq!(oversized_tiff(&file), None);
        // ImageLength at its most, in strips of one row each.
        let ifd = shown_page(&file).unwrap().ifd;
        let (height, rows) = (value_at(&file, ifd, 257), value_at(&file, ifd, 278));
        file[height..height + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        file[rows..rows + 4].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(oversized_tiff(&file), Some((2, u32::MAX)));
        assert!(tiff_decoder(&file).is_none());
        assert!(shown_image(&file).is_none());
        assert_eq!(ImageBlob::new("image/tiff", file).pixel_size(), None);
    }

    /// A reduced copy past the strip limit is not opened, so it does not stop the full image.
    #[test]
    fn a_reduced_copy_with_too_many_strips_leaves_the_full_image_readable() {
        let mut file = pages(|enc| {
            add_page::<GrayExtra8>(enc, &PageTags { subfile: 1, extra: &[2], ..PageTags::default() }, &[10, 128]);
            add_page::<GrayExtra8>(enc, &PageTags { extra: &[2], ..PageTags::default() }, &[20, 255, 30, 64]);
        });
        // Give the first directory u32::MAX rows, with one row per strip.
        let ifd = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        let (height, rows) = (value_at(&file, ifd, 257), value_at(&file, ifd, 278));
        file[height..height + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        file[rows..rows + 4].copy_from_slice(&1u32.to_le_bytes());
        assert_eq!(oversized_tiff(&file), None);
        assert_eq!(extra_samples_tiff_rgba(&file, |_| [0.0; 3]).expect("reads").into_raw(), [20, 20, 20, 255, 30, 30, 30, 64]);
    }

    /// A JPEG of four components whose progressive frame header declares `w` × `h` pixels, with a
    /// scan header and no scan data.
    fn jpeg_header(w: u16, h: u16) -> Vec<u8> {
        let mut j = vec![0xFF, 0xD8, 0xFF, 0xC2, 0, 20, 8];
        j.extend(h.to_be_bytes());
        j.extend(w.to_be_bytes());
        j.push(4);
        for id in 1..=4 {
            j.extend([id, 0x11, 0]);
        }
        j.extend([0xFF, 0xDA, 0, 14, 4, 1, 0, 2, 0, 3, 0, 4, 0, 0, 63, 0, 0xFF, 0xD9]);
        j
    }

    /// The directory of a 1 × 1 CMYK image with alpha, JPEG-compressed in one strip of `len` bytes
    /// at byte `at`.
    fn jpeg_strip_entries(at: u64, len: u64) -> Vec<(u16, u16, Vec<u64>)> {
        vec![
            (256, 4, vec![1]),
            (257, 4, vec![1]),
            (258, 3, vec![8; 5]),
            (259, 3, vec![7]),
            (262, 3, vec![5]),
            (273, 4, vec![at]),
            (277, 3, vec![5]),
            (278, 4, vec![1]),
            (279, 4, vec![len]),
            (338, 3, vec![2]),
        ]
    }

    /// A strip's JPEG that declares more pixels than the strip holds would have the decoder
    /// allocate them: a 1 × 1 image whose JPEG claims 16384 × 16384 is refused before any decoder
    /// opens it, in a TIFF or a BigTIFF, with fill bytes or other bytes before the frame header,
    /// and with the frame header in the JPEGTables.
    #[test]
    fn a_jpeg_strip_declaring_more_than_its_strip_is_refused() {
        let big = jpeg_header(16384, 16384);
        let file = tiff_file(false, &jpeg_strip_entries(8, big.len() as u64), &big);
        assert_eq!(oversized_tiff(&file), Some((16384, 16384)));
        assert!(tiff(&file).is_none(), "not decoded");
        let bigtiff = tiff_file(true, &jpeg_strip_entries(16, big.len() as u64), &big);
        assert_eq!(oversized_tiff(&bigtiff), Some((16384, 16384)), "BigTIFF");
        // The decoder reads the last ImageWidth and ImageLength: 1 × 1 after 16384 × 16384, in one
        // strip without RowsPerStrip.
        let mut entries = jpeg_strip_entries(8, big.len() as u64);
        entries.retain(|e| e.0 != 278);
        entries.splice(0..0, [(256, 4, vec![16384]), (257, 4, vec![16384])]);
        assert_eq!(oversized_tiff(&tiff_file(false, &entries, &big)), Some((16384, 16384)), "repeated sizes");
        // StripOffsets as a BYTE, which the decoder reads, and as a RATIONAL, which it reads as two
        // offsets.
        for (ty, expected) in [(1, (16384, 16384)), (5, (1, 1))] {
            let mut entries = jpeg_strip_entries(8, big.len() as u64);
            for e in &mut entries {
                if e.0 == 273 {
                    e.1 = ty;
                }
            }
            assert_eq!(oversized_tiff(&tiff_file(false, &entries, &big)), Some(expected), "StripOffsets of type {ty}");
        }
        let one = jpeg_header(1, 1);
        assert_eq!(oversized_tiff(&tiff_file(false, &jpeg_strip_entries(8, one.len() as u64), &one)), None, "a JPEG as large as its strip");
        let wide = jpeg_header(2, 1);
        assert_eq!(oversized_tiff(&tiff_file(false, &jpeg_strip_entries(8, wide.len() as u64), &wide)), Some((2, 1)), "one pixel too wide");
        for (what, prefix) in [("fill bytes", &[0xFF, 0x00, 0xFF][..]), ("other bytes", &[0x12, 0x34][..])] {
            let mut j = big[..2].to_vec();
            j.extend(prefix);
            j.extend(&big[2..]);
            let file = tiff_file(false, &jpeg_strip_entries(8, j.len() as u64), &j);
            assert_eq!(oversized_tiff(&file), Some((16384, 16384)), "{what} before the frame header");
        }
        // The JPEGTables hold the frame header; the strip holds only the scan.
        let tables = [&big[..24], &[0xFF, 0xD9][..]].concat();
        let scan = [&[0xFF, 0xD8][..], &big[24..]].concat();
        let mut entries = jpeg_strip_entries(8 + tables.len() as u64, scan.len() as u64);
        entries.push((347, 7, tables.iter().map(|&b| u64::from(b)).collect()));
        let file = tiff_file(false, &entries, &[tables, scan].concat());
        assert_eq!(oversized_tiff(&file), Some((16384, 16384)), "frame header in the JPEGTables");
        // An encoder's 8 × 8 RGB JPEG, with its own segments before the frame header, in an
        // 8 × 8 image of one strip, and of strips 4 rows tall.
        let mut real = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut real).encode(&[90; 8 * 8 * 3], 8, 8, image::ExtendedColorType::Rgb8).unwrap();
        let rgb = |rows: u64| {
            let entries = [
                (256, 4, vec![8]),
                (257, 4, vec![8]),
                (258, 3, vec![8; 3]),
                (259, 3, vec![7]),
                (262, 3, vec![2]),
                (273, 4, vec![8]),
                (277, 3, vec![3]),
                (278, 4, vec![rows]),
                (279, 4, vec![real.len() as u64]),
            ];
            oversized_tiff(&tiff_file(false, &entries, &real))
        };
        assert_eq!(rgb(8), None, "an encoder's JPEG as large as its strip");
        assert_eq!(rgb(4), Some((8, 8)), "an encoder's JPEG taller than its strip");
    }

    /// A tile's JPEG may be as large as the tile, which overhangs the image, and when it is more
    /// than MAX_JPEG_TILE_PIXELS, no larger than the image.
    #[test]
    fn a_jpeg_tile_declaring_more_than_its_tile_is_refused() {
        let tiled_with = |tile: u64, j: &[u8], rows: Vec<u64>| {
            let mut entries: Vec<_> = jpeg_strip_entries(0, 0).into_iter().filter(|e| !matches!(e.0, 273 | 278 | 279)).collect();
            if !rows.is_empty() {
                entries.push((278, 4, rows));
            }
            entries.extend([(322, 4, vec![tile]), (323, 4, vec![tile]), (324, 4, vec![8]), (325, 4, vec![j.len() as u64])]);
            oversized_tiff(&tiff_file(false, &entries, j))
        };
        let tiled = |tile: u64, j: &[u8]| tiled_with(tile, j, vec![]);
        assert_eq!(tiled_with(16, &jpeg_header(16, 16), vec![1, 1]), None, "RowsPerStrip, unread in a tiled image");
        assert_eq!(tiled(16, &jpeg_header(16, 16)), None, "as large as the tile");
        assert_eq!(tiled(16, &jpeg_header(17, 16)), Some((17, 16)), "wider than the tile");
        assert_eq!(tiled(16, &jpeg_header(16, 17)), Some((16, 17)), "taller than the tile");
        assert_eq!(tiled(4096, &jpeg_header(2048, 2048)), None, "MAX_JPEG_TILE_PIXELS");
        assert_eq!(tiled(4096, &jpeg_header(2048, 2049)), Some((2048, 2049)), "past MAX_JPEG_TILE_PIXELS and the image");
    }

    /// The decoder reads every strip's offset and byte count before anything else: an image with
    /// more than MAX_TIFF_CHUNKS strips, counted from its size or from its tables, is refused when the
    /// file doesn't hold those tables.
    #[test]
    fn tiffs_with_more_strips_than_their_tables_may_hold_are_refused() {
        let file = |height: u64, count: u32| {
            let entries = [
                (256, 4, vec![1]),
                (257, 4, vec![height]),
                (258, 3, vec![8]),
                (262, 3, vec![1]),
                (273, 4, vec![8]),
                (278, 4, vec![1]),
                (279, 4, vec![1]),
            ];
            let mut f = tiff_file(false, &entries, &[0]);
            // StripOffsets' count, its values left out of the file.
            let at = 8 + 1 + 2 + 4 * 12 + 4;
            f[at..at + 4].copy_from_slice(&count.to_le_bytes());
            f
        };
        let most = MAX_TIFF_CHUNKS;
        assert_eq!(oversized_tiff(&file(most, 1)), None, "MAX_TIFF_CHUNKS rows of a strip each");
        assert_eq!(oversized_tiff(&file(most + 1, 1)), Some((1, u32::try_from(most + 1).unwrap())), "one strip more");
        assert_eq!(oversized_tiff(&file(1, u32::try_from(most).unwrap())), None, "MAX_TIFF_CHUNKS offsets");
        assert_eq!(oversized_tiff(&file(1, u32::try_from(most + 1).unwrap())), Some((1, 1)), "one offset more");
        assert!(tiff(&file(1, 1 << 25)).is_none(), "not decoded");
        // Tile sizes without tile tables: the decoder reads the strips and never counts the
        // 4,194,304 tiles of a pixel the sizes give.
        let strips_with_tile_sizes = |offsets: Option<u16>| {
            let mut entries = vec![
                (256, 4, vec![2048]),
                (257, 4, vec![2048]),
                (258, 3, vec![8]),
                (262, 3, vec![1]),
                (273, 4, vec![8]),
                (279, 4, vec![2048 * 2048]),
                (322, 4, vec![1]),
                (323, 4, vec![1]),
            ];
            entries.extend(offsets.map(|tag| (tag, 4, vec![8])));
            entries.sort_by_key(|e| e.0);
            oversized_tiff(&tiff_file(false, &entries, &[0]))
        };
        assert_eq!(strips_with_tile_sizes(None), None, "a strip image with tile sizes of one pixel");
        assert_eq!(strips_with_tile_sizes(Some(324)), None, "strip and tile tables: the decoder refuses it unread");
    }

    /// An image with more than MAX_TIFF_CHUNKS strips opens when the file holds the whole tables and
    /// there is memory for them. Its JPEG headers may take as many steps for each MAX_TIFF_CHUNKS.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn a_tiff_with_more_strips_than_one_chunk_opens_with_memory_for_their_tables() {
        use crate::source::{SPARE_MEMORY, with_free};
        let strips = MAX_TIFF_CHUNKS + 1;
        let table = |value| vec![value; usize::try_from(strips).unwrap()];
        let entries = [
            (256, 4, vec![1]),
            (257, 4, vec![strips]),
            (258, 3, vec![8]),
            (262, 3, vec![1]),
            (273, 4, table(8)),
            (278, 4, vec![1]),
            (279, 4, table(1)),
        ];
        let file = tiff_file(false, &entries, &[7]);
        let refused = Some((1, u32::try_from(strips).unwrap()));
        let needed = SPARE_MEMORY + strips * CHUNK_TABLE_BYTES;
        with_free(Some(needed), None, || {
            assert_eq!(oversized_tiff(&file), None);
            assert_eq!(tiff(&file).map(|(color, _)| color), Some(tiff::ColorType::Gray(8)), "decoded");
            assert_eq!(oversized_tiff(&file[..file.len() - 1]), refused, "a byte count is missing");
        });
        assert_eq!(with_free(Some(needed - 1), None, || oversized_tiff(&file)), refused, "too little memory");
        let read = with_free(Some(u64::MAX), None, || [0, 1].map(|more| chunk_tables_fit(MAX_DECODER_CHUNKS + more)));
        assert_eq!(read, [true, false], "the most the decoder reads");
        assert_eq!([1, MAX_TIFF_CHUNKS, strips].map(header_steps), [1, 1, 2].map(|chunks| chunks * MAX_JPEG_HEADER_STEPS));
    }

    /// Strips whose JPEG headers take more than MAX_JPEG_HEADER_STEPS steps to read refuse the
    /// file: here every strip points at the same 1 MB without a marker.
    #[test]
    fn jpeg_strips_that_take_too_long_to_read_are_refused() {
        let file = |strips: u64| {
            let mut entries = jpeg_strip_entries(0, 0);
            entries.retain(|e| !matches!(e.0, 257 | 273 | 279));
            entries.extend([(257, 4, vec![strips]), (273, 4, vec![8; strips as usize]), (279, 4, vec![1 << 20; strips as usize])]);
            tiff_file(false, &entries, &std::iter::repeat_n(0, 1 << 20).collect::<Vec<u8>>())
        };
        assert_eq!(oversized_tiff(&file(8)), None, "about 8 million steps");
        assert_eq!(oversized_tiff(&file(17)), Some((1, 17)), "about 17 million steps");
    }

    /// [`oversized_tiff_metadata`] of the image TIFF `file` is shown as.
    fn oversized_shown_metadata(file: &[u8]) -> bool {
        oversized_tiff_metadata(file, shown_page(file).unwrap().ifd)
    }

    /// The offset of the value of `tag` in the little-endian directory at `ifd` of TIFF `file`.
    fn value_at(file: &[u8], ifd: usize, tag: u16) -> usize {
        let entries = usize::from(u16::from_le_bytes([file[ifd], file[ifd + 1]]));
        (0..entries).map(|i| ifd + 2 + 12 * i).find(|&e| file[e..e + 2] == tag.to_le_bytes()).unwrap() + 8
    }

    /// Only the metadata of the image shown counts towards the limit: a reduced copy whose profile
    /// fits by itself leaves the inks of the image after it, and one past the limit does too.
    #[test]
    fn the_metadata_of_a_reduced_copy_does_not_count_for_the_image_after_it() {
        use tiff::encoder::colortype::CMYK8;
        let data = [255, 0, 7, 0, 0, 34, 0, 78];
        let file = pages(|enc| {
            add_page::<CMYK8>(enc, &PageTags { subfile: 1, icc: Some(&[1; 5]), ..PageTags::default() }, &[0, 200, 0, 0]);
            add_page::<CMYK8>(enc, &PageTags { icc: Some(&[2; 9]), ..PageTags::default() }, &data);
        });
        let copy = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        let full = shown_page(&file).unwrap().ifd;
        assert_ne!(copy, full);
        let declaring = |ifd: usize, bytes: u64| {
            let mut file = file.clone();
            let count = value_at(&file, ifd, 34675) - 4;
            file[count..count + 4].copy_from_slice(&u32::try_from(bytes).unwrap().to_le_bytes());
            file
        };
        // With the nine bytes of the full image's profile, the first is past the limit too.
        for bytes in [MAX_TIFF_ICC, MAX_TIFF_ICC + 1] {
            let file = declaring(copy, bytes);
            assert!(!oversized_shown_metadata(&file), "the copy declares {bytes} bytes");
            assert_eq!(ImageBlob::new("image/tiff", file.clone()).cmyk(), Inks::new(2, 1, data.to_vec()), "the copy declares {bytes} bytes");
            assert!(stored_cmyk_tiff(&file, None).is_some(), "the copy declares {bytes} bytes");
        }
        let file = declaring(full, MAX_TIFF_ICC + 1);
        assert!(oversized_shown_metadata(&file));
        assert!(tiff_source(&file).is_none());
    }

    /// A tiny CMYK raster with an oversized metadata payload (ICC, XMP, Photoshop resources or
    /// layers) is rejected before `craft_image_codecs` opens it and allocates the metadata.
    #[test]
    fn a_small_cmyk_tiff_with_oversized_metadata_is_refused_before_decoding() {
        let base_entries = [
            (256u16, 4u16, vec![1u64]),
            (257, 4, vec![1]),
            (258, 3, vec![8, 8, 8, 8]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![8]),
            (277, 3, vec![4]),
            (278, 4, vec![1]),
            (279, 4, vec![4]),
        ];
        let baseline = tiff_file(false, &base_entries, &[10, 20, 30, 40]);
        assert!(!oversized_shown_metadata(&baseline));
        assert!(stored_cmyk_tiff(&baseline, None).is_some());

        let over = usize::try_from(MAX_TIFF_ICC + 1).unwrap();
        let mut data = vec![0u8; 4 + over];
        data[..4].copy_from_slice(&[10, 20, 30, 40]);

        for tag in [34675u16, 700, 34377, 37724] {
            let mut entries = base_entries.to_vec();
            entries.push((tag, 7, vec![0, 0, 0, 0, 0]));
            entries.sort_by_key(|e| e.0);
            let mut file = tiff_file(false, &entries, &data);
            // Patch the metadata entry's count to `over` and its value offset to byte 12 (right
            // after the 4 pixel bytes in `data`).
            let ifd = 8 + data.len();
            let idx = entries.iter().position(|e| e.0 == tag).unwrap();
            let entry_at = ifd + 2 + idx * 12;
            file[entry_at + 4..entry_at + 8].copy_from_slice(&u32::try_from(over).unwrap().to_le_bytes());
            file[entry_at + 8..entry_at + 12].copy_from_slice(&12u32.to_le_bytes());

            assert!(oversized_shown_metadata(&file), "tag {tag}");
            assert!(tiff_source(&file).is_none(), "tag {tag}");
            assert!(stored_cmyk_tiff(&file, None).is_none(), "tag {tag}");
        }

        // A directory declaring more entries than the scan bound (e.g. an oversized ICC tag past
        // index 4095) must also be rejected rather than returning `false` after a partial scan.
        let mut many_entries = base_entries.to_vec();
        let mut next_tag = 40000u16;
        while many_entries.len() < 4097 {
            if !many_entries.iter().any(|e| e.0 == next_tag) {
                many_entries.push((next_tag, 4, vec![0]));
            }
            next_tag += 1;
        }
        many_entries.push((34675, 7, vec![0, 0, 0, 0, 0]));
        many_entries.sort_by_key(|e| e.0);
        let mut many_file = tiff_file(false, &many_entries, &data);
        let many_ifd = 8 + data.len();
        let icc_idx = many_entries.iter().position(|e| e.0 == 34675).unwrap();
        let icc_entry = many_ifd + 2 + icc_idx * 12;
        many_file[icc_entry + 4..icc_entry + 8].copy_from_slice(&u32::try_from(over).unwrap().to_le_bytes());
        many_file[icc_entry + 8..icc_entry + 12].copy_from_slice(&12u32.to_le_bytes());
        assert!(oversized_shown_metadata(&many_file));
        assert!(tiff_source(&many_file).is_none());
        assert!(stored_cmyk_tiff(&many_file, None).is_none());
    }

    #[test]
    fn the_larger_tiff_metadata_budget_applies_only_to_the_psd_description() {
        use tiff::encoder::{TiffEncoder, colortype::CMYK8};
        use tiff::tags::Tag;

        let over = MAX_TIFF_ICC as usize + 1;
        let file = |prefix: &str, len: usize, icc: bool| {
            let mut out = Cursor::new(Vec::new());
            let mut encoder = TiffEncoder::new(&mut out).unwrap();
            let mut img = encoder.new_image::<CMYK8>(1, 1).unwrap();
            let description = format!("{prefix}{}", "0".repeat(len - prefix.len()));
            img.encoder().write_tag(Tag::ImageDescription, description.as_str()).unwrap();
            if icc {
                img.encoder().write_tag(Tag::IccProfile, vec![0u8; over].as_slice()).unwrap();
            }
            img.write_data(&[0; 4]).unwrap();
            out.into_inner()
        };
        let psd_marker = "VectorCraft PSD spot channels\n";
        assert!(!oversized_shown_metadata(&file(psd_marker, over, false)));
        assert!(oversized_shown_metadata(&file("A normal TIFF\n", over, false)));
        assert!(oversized_shown_metadata(&file(psd_marker, crate::separated::MAX_DESCRIPTION, false)));
        assert!(oversized_shown_metadata(&file(psd_marker, over, true)));
    }

    #[test]
    fn a_separated_psd_tiff_at_the_profile_limit_keeps_both_spot_plates() {
        use crate::separated::{InkPlate, Separated};

        let separated = Separated::new(
            2,
            1,
            vec![
                InkPlate { name: "Orange".into(), cmyk: [0.0, 0.5, 1.0, 0.0], data: vec![255, 127] },
                InkPlate { name: "Blue".into(), cmyk: [1.0, 0.5, 0.0, 0.0], data: vec![31, 191] },
            ],
        )
        .unwrap();
        // A synthetic CMYK ICC header padded to the TIFF storage limit.
        let len = u32::try_from(MAX_TIFF_ICC).unwrap();
        let mut profile = vec![0u8; len as usize];
        profile[..4].copy_from_slice(&len.to_be_bytes());
        profile[12..16].copy_from_slice(b"prtr");
        profile[16..20].copy_from_slice(b"CMYK");
        profile[36..40].copy_from_slice(b"acsp");
        let written = ImageBlob::psd_separated_tiff(&separated, None, None, Some(&profile)).unwrap();
        let reopened = ImageBlob::new("image/tiff", stored_cmyk_tiff(&written.bytes, None).expect("Open and Place accept the TIFF"));
        assert_eq!(*reopened.separated().unwrap(), separated);
        assert!(reopened.cmyk_icc_profile().as_deref() == Some(profile.as_slice()), "the profile is retained");
    }

    fn inks() -> Inks {
        Inks::new(3, 2, vec![0, 40, 100, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 0, 0, 255, 12, 34, 56, 78]).unwrap()
    }

    #[test]
    fn an_untagged_cmyk_tiff_keeps_the_depth_resolution_and_description_of_mapped_inks() {
        let swap = |[c, m, y, k]: [f32; 4]| Some([m, c, y, k]);
        let icc = |tiff: &[u8]| ImageBlob::new("image/tiff", tiff.to_vec()).cmyk_icc_profile();
        // A CMYK profile header is enough for a file to be tagged with it.
        let mut profile = vec![0u8; 132];
        profile[..4].copy_from_slice(&132u32.to_be_bytes());
        profile[16..20].copy_from_slice(b"CMYK");
        let ppi = Some((300.0, 150.0));
        let write = |samples| write_cmyk_tiff(2, 1, samples, ppi, Some(&profile)).unwrap().unwrap();
        let eight = write(Samples::Eight(vec![10, 20, 30, 40, 0, 255, 1, 2]));
        let sixteen = write(Samples::Sixteen(vec![1000, 2001, 3, 4, 0, 65_535, 1, 2]));
        let swapped = [Samples::Eight(vec![20, 10, 30, 40, 255, 0, 1, 2]), Samples::Sixteen(vec![2001, 1000, 3, 4, 65_535, 0, 1, 2])];
        for (tiff, want) in [&eight, &sixteen].into_iter().zip(swapped) {
            assert_eq!(icc(tiff).as_deref(), Some(&profile[..]));
            let made = untagged_cmyk_tiff(tiff, ppi, Some("a note"), swap).unwrap();
            assert_eq!(icc(&made), None);
            assert_eq!(tiff_source(&made).unwrap().samples, want);
            let (x, y) = crate::ppi::resolution(&made).unwrap();
            assert!((x - 300.0).abs() < 0.1 && (y - 150.0).abs() < 0.1, "{x} × {y}");
            let mut d = tiff_decoder(&made).unwrap();
            assert_eq!(d.get_tag_ascii_string(tiff::tags::Tag::ImageDescription).unwrap(), "a note");
            assert!(untagged_cmyk_tiff(tiff, ppi, None, |_| None).is_none(), "the map stops it");
            assert!(with_image_room(7, || untagged_cmyk_tiff(tiff, ppi, None, swap)).is_none(), "without the memory for its inks");
        }
        assert!(untagged_cmyk_tiff(b"not an image", None, None, swap).is_none());
        // An alpha after another extra sample would be lost with the four inks alone.
        let pixel = [10, 20, 30, 40, 5, 128];
        let alpha = tagged_extras_tiff::<Cmyk6x8>(&[0, 1], &pixel, Some(&profile));
        assert!(ImageBlob::new("image/tiff", alpha.clone()).is_cmyk());
        assert!(untagged_cmyk_tiff(&alpha, None, None, swap).is_none());
    }

    #[test]
    fn cmyk_samples_are_those_of_the_image_after_a_reduced_copy() {
        use tiff::encoder::{TiffEncoder, colortype::CMYK8};
        use tiff::tags::Tag;
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut encoder = TiffEncoder::new(&mut bytes).unwrap();
            let mut preview = encoder.new_image::<CMYK8>(1, 1).unwrap();
            preview.encoder().write_tag(Tag::NewSubfileType, 1u32).unwrap();
            preview.write_data(&[12, 34, 56, 78]).unwrap();
            encoder.new_image::<CMYK8>(2, 1).unwrap().write_data(&[0, 255, 0, 0, 0, 0, 255, 0]).unwrap();
        }
        let source = tiff_source(bytes.get_ref()).unwrap();
        assert_eq!((source.width, source.height), (2, 1));
        let Samples::Eight(samples) = source.samples else { panic!("expected stored eight-bit samples") };
        assert_eq!(samples, [0, 255, 0, 0, 0, 0, 255, 0]);
    }

    /// Distinguishes the shared `craft-image-codecs` CMYK TIFF read/write path from the old
    /// `tiff`-crate implementation: `write_cmyk_tiff` writes Deflate with horizontal differencing
    /// (`Predictor = 2`), and `tiff_source` keeps the four CMYK inks of a multiband CMYK TIFF with
    /// four non-alpha extra samples (`ExtraSamples = [0, 0, 0, 0]`).
    #[test]
    fn cmyk_tiff_read_and_write_use_shared_codec_behavior() {
        let written = ImageBlob::cmyk_tiff(&inks()).unwrap();
        let mut decoder = tiff::decoder::Decoder::new(Cursor::new(written.bytes.as_slice())).unwrap();
        assert_eq!(decoder.find_tag_unsigned::<u16>(tiff::tags::Tag::Predictor).ok().flatten(), Some(2));

        let multiband = extras_tiff::<Cmyk8x8>(&[0, 0, 0, 0], &[255, 0, 0, 0, 9, 10, 11, 12]);
        let source = tiff_source(&multiband).expect("shared decoder keeps CMYK inks with four non-alpha extra samples");
        assert_eq!((source.width, source.height), (1, 1));
        let Samples::Eight(samples) = source.samples else { panic!("expected stored eight-bit samples") };
        assert_eq!(samples, [255, 0, 0, 0]);
    }

    /// An opaque 8-bit CMYK TIFF of more than 2²⁶ pixels (8,193 × 8,192) is stored as it is and
    /// read back with its inks.
    #[test]
    fn a_cmyk_tiff_of_more_than_64_megapixels_keeps_its_inks() {
        let (width, rows) = (8193u32, 8192u32);
        assert!(u64::from(width) * u64::from(rows) > 1 << 26);
        let mut data = vec![0u8; usize::try_from(u64::from(width) * u64::from(rows) * 4).unwrap()];
        data[..4].copy_from_slice(&[10, 20, 30, 40]);
        let last = data.len() - 4;
        data[last..].copy_from_slice(&[50, 60, 70, 80]);
        let inks = Inks::new(width, rows, data).expect("within the limit");
        let blob = ImageBlob::cmyk_tiff(&inks).unwrap();
        assert!(blob.is_cmyk());
        assert_eq!(stored_cmyk_tiff(&blob.bytes, None).as_deref(), Some(blob.bytes.as_slice()), "stored as it is");
        assert!(blob.cmyk() == Some(inks), "read with its inks");
    }

    #[test]
    fn a_cmyk_tiff_keeps_its_ink_amounts_and_shows_as_rgb() {
        let b = ImageBlob::cmyk_tiff(&inks()).unwrap();
        assert_eq!(b.mime, "image/tiff");
        assert!(b.is_cmyk());
        assert_eq!(b.cmyk(), Some(inks()), "lossless");
        // Every image reader sees an RGB image: cyan is (0, 255, 255).
        let rgb = image::load_from_memory(&b.bytes).unwrap().to_rgb8();
        assert_eq!(rgb.get_pixel(1, 0).0, [0, 255, 255]);
    }

    /// A CMYK TIFF written with a CMYK profile carries it byte for byte as tag 34675; a profile of
    /// other colors, and none, leave the TIFF untagged. The inks are the same either way.
    #[test]
    fn a_cmyk_tiff_carries_the_cmyk_profile_it_is_given() {
        let profile = |space: &[u8; 4]| {
            let mut icc = vec![0u8; 128];
            icc[0..4].copy_from_slice(&128u32.to_be_bytes());
            icc[16..20].copy_from_slice(space);
            icc[36..40].copy_from_slice(b"acsp");
            icc
        };
        let cmyk = profile(b"CMYK");
        let b = ImageBlob::cmyk_tiff_with_icc(&inks(), Some(&cmyk)).unwrap();
        assert_eq!(b.cmyk_icc_profile(), Some(cmyk), "the profile, byte for byte");
        assert_eq!(b.cmyk(), Some(inks()));
        // Read back up to 16 MiB; a longer one isn't read.
        for (len, read) in [(16 << 20, true), ((16 << 20) + 1, false)] {
            let mut big = profile(b"CMYK");
            big.resize(len, 0);
            let b = ImageBlob::cmyk_tiff_with_icc(&inks(), Some(&big)).unwrap();
            assert_eq!(b.cmyk_icc_profile().is_some_and(|p| p == big), read, "{len} bytes");
        }
        for icc in [Some(profile(b"RGB ")), None] {
            let b = ImageBlob::cmyk_tiff_with_icc(&inks(), icc.as_deref()).unwrap();
            assert_eq!(tiff_icc_profile(&b.bytes), None, "{icc:?}");
            assert_eq!(b.cmyk(), Some(inks()));
        }
    }

    #[test]
    fn a_header_gives_the_size_without_the_samples() {
        assert_eq!(ImageBlob::cmyk_tiff(&inks()).unwrap().header_size(), Some((3, 2)));
        // A CMYK TIFF of 6000 × 6000 pixels whose samples aren't there.
        let mut t = b"II*\0\x08\0\0\0\x07\0".to_vec();
        // Bits per sample: four values, after the entries (8 + 2 + 7 × 12 + 4 = 98).
        let entries = [
            (256u16, 4u16, 1u32, 6000u32),
            (257, 4, 1, 6000),
            (258, 3, 4, 98),
            (262, 3, 1, 5),
            (273, 4, 1, 106),
            (277, 3, 1, 4),
            (279, 4, 1, 144_000_000),
        ];
        for (tag, kind, count, value) in entries {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&kind.to_le_bytes());
            t.extend_from_slice(&count.to_le_bytes());
            t.extend_from_slice(&value.to_le_bytes());
        }
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(&[8, 0, 8, 0, 8, 0, 8, 0]);
        let big = ImageBlob::new("image/tiff", t);
        assert!(big.is_cmyk());
        assert_eq!(big.header_size(), Some((6000, 6000)));
        assert_eq!(big.cmyk(), None);
        let mut png = Vec::new();
        image::RgbaImage::new(2, 2).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(ImageBlob::png(png).header_size(), None, "not a JPEG or TIFF");
    }

    #[test]
    fn opaque_samplers_share_inks_without_reusing_other_images_or_failed_decodes() {
        let opaque = ImageBlob::cmyk_tiff(&inks()).unwrap();
        for straight_first in [false, true] {
            let mut cache = InkSampleCache([None, None]);
            let first = cache.get(&opaque, straight_first).unwrap().unwrap();
            let second = cache.get(&opaque, !straight_first).unwrap().unwrap();
            assert!(Arc::ptr_eq(&first, &second), "opaque samplers retain one allocation in either order");
            let alpha = ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[0, 1], &[0, 0, 0, 128, 9, 128]));
            let stored = cache.get(&alpha, false).unwrap().unwrap();
            let straight = cache.get(&alpha, true).unwrap().unwrap();
            assert!(!Arc::ptr_eq(&stored, &straight));
            assert_eq!(stored.data, [0, 0, 0, 128]);
            assert_eq!(straight.data, [0, 0, 0, 255]);
            let broken = ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[0, 0, 2], &[0, 0, 0, 128, 9, 128]));
            assert_eq!(cache.get(&broken, true), Ok(None), "failed alpha cannot reuse another image's inks");
            assert!(Arc::ptr_eq(&straight, &cache.get(&alpha, true).unwrap().unwrap()), "failure preserves the valid cache");
            let replaced = cache.get(&opaque, true).unwrap().unwrap();
            assert_eq!(replaced.data, first.data);
            assert!(Arc::ptr_eq(&replaced, &cache.get(&opaque, false).unwrap().unwrap()));
        }
    }

    /// Sampling a CMYK image without the memory for its inks is an error in every reader of one
    /// pixel or a mesh's grid, whether it is opaque, has alpha or holds 16-bit samples. The failure
    /// isn't kept: with the memory, the same image is sampled.
    #[test]
    fn a_cmyk_image_without_the_memory_for_its_inks_is_not_sampled() {
        let sixteen = write_cmyk_tiff(1, 1, Samples::Sixteen(vec![65_535, 0, 0, 0]), None, None).unwrap().unwrap();
        let cases = [
            ("opaque", ImageBlob::cmyk_tiff(&Inks::new(1, 1, vec![255, 0, 0, 0]).unwrap()).unwrap()),
            ("with alpha", ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[0, 2], &[255, 0, 0, 0, 9, 255]))),
            ("16-bit", ImageBlob::new("image/tiff", sixteen)),
        ];
        for (what, blob) in cases {
            let stored = || blob.try_sample_cmyk_object(0.0, 0.0, (1, 1), 1);
            let straight = || blob.sample_straight_cmyk_object(0.0, 0.0, (1, 1), 1);
            assert_eq!(with_image_room(3, stored), Err(TooLarge), "{what}");
            assert_eq!(with_image_room(3, straight), Err(TooLarge), "{what}, straight");
            for (x, y) in [(-0.5, 0.0), (0.0, -0.5), (1.0, 0.0), (0.0, 1.0)] {
                assert_eq!(with_image_room(3, || blob.try_sample_cmyk_object(x, y, (1, 1), 1)), Ok(None), "{what}, outside at {x}, {y}");
                assert_eq!(with_image_room(3, || blob.sample_straight_cmyk_object(x, y, (1, 1), 1)), Ok(None), "{what}, straight, at {x}, {y}");
            }
            assert_eq!(with_image_room(3, || blob.grid_cmyk_samples(1, 1)), Err(TooLarge::MESSAGE), "{what}, a mesh");
            assert_eq!(stored(), Ok(Some([255, 0, 0, 0])), "{what}");
            assert_eq!(straight(), Ok(Some([255, 0, 0, 0])), "{what}, straight");
            assert_eq!(blob.grid_cmyk_samples(1, 1), Ok(Some(vec![([1.0, 0.0, 0.0, 0.0], 1.0); 4])), "{what}, a mesh");
        }
    }

    #[test]
    fn stored_and_straight_cmyk_samples_keep_separate_caches() {
        for extra in [1, 2] {
            let bytes = extras_tiff::<Cmyk6x8>(&[0, extra], &[0, 0, 0, 128, 9, 128]);
            let blob = ImageBlob::new("image/tiff", bytes);
            for _ in 0..2 {
                assert_eq!(blob.sample_cmyk_object(0.0, 0.0, (1, 1), 1), Some([0, 0, 0, 128]));
                assert_eq!(blob.sample_straight_cmyk_object(0.0, 0.0, (1, 1), 1), Ok(Some([0, 0, 0, if extra == 1 { 255 } else { 128 }])));
                assert_eq!(blob.sample_cmyk_object(1.0, 0.0, (1, 1), 1), None);
                assert_eq!(blob.sample_straight_cmyk_object(f64::NAN, 0.0, (1, 1), 1), Ok(None));
            }
        }
        let opaque = ImageBlob::cmyk_tiff(&inks()).unwrap();
        assert_eq!(opaque.sample_straight_cmyk_object(0.0, 0.0, (3, 2), 1), Ok(opaque.sample_cmyk_object(0.0, 0.0, (3, 2), 1)));
        let bytes = extras_tiff::<Cmyk6x8>(&[0, 0, 2], &[0, 0, 0, 128, 9, 128]);
        let missing_alpha = ImageBlob::new("image/tiff", bytes);
        assert!(extra_samples_tiff_inks(&missing_alpha.bytes).is_err());
        assert_eq!(missing_alpha.sample_straight_cmyk_object(0.0, 0.0, (1, 1), 1), Ok(None));
        let broken = ImageBlob::new("image/tiff", b"broken".to_vec());
        assert_eq!(broken.sample_straight_cmyk_object(0.0, 0.0, (1, 1), 1), Ok(None));
        assert_eq!(broken.sample_cmyk_object(0.0, 0.0, (1, 1), 1), None);
    }

    #[test]
    fn a_cmyk_image_samples_its_ink_amounts() {
        let b = ImageBlob::cmyk_tiff(&inks()).unwrap();
        assert_eq!(b.sample_cmyk_object(0.5, 0.5, (3, 2), 1), Some([0, 40, 100, 0]));
        // An object of 6 × 4 pixels showing these 3 × 2: (5, 3) is the last pixel.
        assert_eq!(b.sample_cmyk_object(5.0, 3.0, (6, 4), 1), Some([12, 34, 56, 78]));
        // 3 × 3 around (1, 0), clipped to the image: all six pixels averaged.
        assert_eq!(b.sample_cmyk_object(1.5, 0.5, (3, 2), 3), Some([45, 55, 69, 56]));
        assert_eq!(b.sample_cmyk_object(3.5, 0.5, (3, 2), 1), None, "outside");
        let mut png = Vec::new();
        image::RgbaImage::new(2, 2).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(ImageBlob::png(png).sample_cmyk_object(0.5, 0.5, (2, 2), 1), None, "an RGB image has no inks");
    }

    #[test]
    fn a_cmyk_image_gives_a_mesh_grid_its_ink_amounts() {
        // 4 × 2: 80% cyan on the left half, 40% black on the right.
        let data = (0..8).flat_map(|i| if i % 4 < 2 { [204, 0, 0, 0] } else { [0, 0, 0, 102] }).collect();
        let b = ImageBlob::cmyk_tiff(&Inks::new(4, 2, data).unwrap()).unwrap();
        let g = b.grid_cmyk_samples(1, 2).unwrap().unwrap();
        // The edges take their half's inks, the middle the average of both halves.
        assert_eq!(g[..3], [([0.8, 0.0, 0.0, 0.0], 1.0), ([0.4, 0.0, 0.0, 0.2], 1.0), ([0.0, 0.0, 0.0, 0.4], 1.0)]);
        assert_eq!(g[3..], g[..3], "the bottom row matches the top");
        assert_eq!(b.grid_cmyk_samples(0, 2), Ok(None));
        assert!(b.grid_cmyk_samples(50, 51).is_err());
        assert!(b.grid_cmyk_samples(u32::MAX, 1).is_err());
        let mut png = Vec::new();
        image::RgbaImage::new(2, 2).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(ImageBlob::png(png).grid_cmyk_samples(1, 1), Ok(None), "an RGB image has no inks");
    }

    /// A CMYK image with alpha averages its inks weighted by the alpha, as the RGB grid does, and
    /// takes the plain average over transparent pixels.
    #[test]
    fn a_cmyk_image_with_alpha_weights_its_mesh_grid_inks() {
        // One row: two pixels of cyan at alpha 0, then two of black, opaque.
        let px = |inks: [u8; 4], alpha: u8| [&inks[..], &[9, alpha][..]].concat();
        let data = [px([255, 0, 0, 0], 0), px([255, 0, 0, 0], 0), px([0, 0, 0, 255], 255), px([0, 0, 0, 255], 255)].concat();
        let b = ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[0, 2], &data));
        assert!(b.is_cmyk());
        let g = b.grid_cmyk_samples(1, 2).unwrap().unwrap();
        assert_eq!(g[1], ([0.0, 0.0, 0.0, 1.0], 0.5), "the transparent cyan adds nothing");
        assert_eq!(g[0], ([1.0, 0.0, 0.0, 0.0], 0.0), "transparent only: their plain average");
    }

    #[test]
    fn mesh_grid_uses_straight_inks_for_associated_alpha() {
        let associated = ImageBlob::new("image/tiff", extras_tiff::<Cmyk6x8>(&[0, 1], &[64, 0, 0, 0, 9, 128].repeat(4)));
        let grid = associated.grid_cmyk_samples(1, 1).unwrap().unwrap();
        assert!((grid[0].0[0] - 0.5).abs() < 1.0 / 65_535.0);
        assert_eq!(grid[0].1, 128.0 / 255.0);
    }

    #[test]
    fn an_eight_or_sixteen_bit_tiff_without_a_known_color_type_is_not_stored_as_cmyk() {
        let files = [extras_tiff::<Cmyk7x8>(&[0], &[255, 0, 0, 0, 9, 9, 9]), extras_tiff::<Cmyk7x16>(&[0], &[65_535, 0, 0, 0, 9, 9, 9])];
        for file in files {
            let b = ImageBlob::new("image/tiff", file);
            assert!(tiff_source(&b.bytes).is_some());
            assert!(!b.is_cmyk());
            assert!(stored_cmyk_tiff(&b.bytes, None).is_none());
        }
    }

    /// Open and Place keep these TIFFs byte for byte. Their unsigned inks read at 16 bits,
    /// including when all available extra samples are opaque.
    #[test]
    fn a_cmyk_tiff_of_deep_integers_is_a_cmyk_image() {
        use tiff::encoder::colortype::{CMYK32, CMYK64};
        use vectorcraft_color::cms;

        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        // Full cyan and a yellow too faint for 8 bits.
        let px = [65_535u16, 0, 32, 0];
        let files = [
            ("32 bits", tagged_extras_tiff::<CMYK32>(&[], &px.map(|v| u32::from(v) << 16), Some(&icc))),
            ("64 bits", tagged_extras_tiff::<CMYK64>(&[], &px.map(|v| u64::from(v) << 48), Some(&icc))),
            ("extra samples", tagged_extras_tiff::<Cmyk6x32>(&[0, 0], &[u32::MAX, 0, 32 << 16, 0, 9, 9], Some(&icc))),
            ("one of two extra samples counted", tagged_extras_tiff::<Cmyk6x32>(&[0], &[u32::MAX, 0, 32 << 16, 0, 9, 9], Some(&icc))),
            ("one of three extra samples counted", tagged_extras_tiff::<Cmyk7x32>(&[0], &[u32::MAX, 0, 32 << 16, 0, 9, 9, 9], Some(&icc))),
            ("alpha past the available samples", tagged_extras_tiff::<Cmyk6x32>(&[0, 0, 2], &[u32::MAX, 0, 32 << 16, 0, 9, 9], Some(&icc))),
        ];
        for (what, file) in files {
            let b = ImageBlob::new("image/tiff", file);
            assert!(b.is_cmyk() && b.is_cmyk16(), "{what}");
            assert_eq!((b.header_size(), b.pixel_size()), (Some((1, 1)), Some((1, 1))), "{what}");
            assert_eq!(crate::header_size(&b.bytes), Some((1, 1)), "{what}: the size for Open and Place");
            assert_eq!(stored_cmyk_tiff(&b.bytes, None).as_deref(), Some(b.bytes.as_slice()), "{what}: stored as it is");
            assert!(b.cmyk_icc_profile().as_deref() == Some(&*icc), "{what}: the profile");
            assert_eq!(tiff_icc_profile(&b.bytes).as_deref(), Some(&*icc), "{what}: the TIFF profile");
            assert_eq!(tiff_icc_profile_stored_len(&b.bytes), Some(icc.len() as u64), "{what}: the TIFF profile length");
            assert_eq!(b.cmyk().map(|i| i.data), Some(vec![255, 0, 0, 0]), "{what}");
            let grid = b.grid_cmyk_samples(1, 1).unwrap().unwrap();
            assert_eq!(grid[0].0, [1.0, 0.0, 32.0 / 65_535.0, 0.0], "{what}: the faint ink");
            CMYK_TIFF_PIXELS_STARTED.with(|count| count.set(0));
            assert_eq!(with_image_room(7, || b.try_cmyk()), Err(TooLarge), "{what}: eight bytes of samples");
            assert_eq!(CMYK_TIFF_PIXELS_STARTED.with(std::cell::Cell::get), 0, "{what}: refused before decoding pixels");
        }
    }

    /// Reject deep CMYK TIFFs with floating-point inks, alpha, a fifth sample without ExtraSamples,
    /// an uncounted plane, a photometric tag the codec can't rewrite, too many samples per pixel,
    /// or oversized metadata.
    #[test]
    fn a_deep_cmyk_tiff_without_readable_inks_is_not_a_cmyk_image() {
        use tiff::encoder::colortype::CMYK32Float;
        use vectorcraft_color::cms;

        let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let entries = [
            (256, 4, vec![1]),
            (257, 4, vec![1]),
            (258, 3, vec![32; 4]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![8]),
            (277, 3, vec![4]),
            (278, 4, vec![1]),
            (279, 4, vec![16]),
            (34675, 7, vec![0; 5]),
        ];
        let mut metadata = tiff_file(false, &entries, &[255; 16]);
        assert!(ImageBlob::new("image/tiff", metadata.clone()).is_cmyk(), "no SampleFormat: unsigned integers");
        let count_at = 8 + 16 + 2 + (entries.len() - 1) * 12 + 4;
        metadata[count_at..count_at + 4].copy_from_slice(&((MAX_TIFF_ICC + 1) as u32).to_le_bytes());
        let mut byte_photometric = entries.to_vec();
        byte_photometric.retain(|(tag, _, _)| *tag != 34675);
        for (tag, ty, values) in &mut byte_photometric {
            match tag {
                258 => *values = vec![32; 5],
                262 => *ty = 1,
                277 => *values = vec![5],
                279 => *values = vec![20],
                _ => {}
            }
        }
        byte_photometric.push((338, 3, vec![0]));
        // Six planes, of which ExtraSamples counts one past the inks.
        let planes = [
            (256, 4, vec![1]),
            (257, 4, vec![1]),
            (258, 3, vec![32; 6]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, (0..6).map(|i| 8 + 4 * i).collect()),
            (277, 3, vec![6]),
            (278, 4, vec![1]),
            (279, 4, vec![4; 6]),
            (284, 3, vec![2]),
            (338, 3, vec![0]),
        ];
        let samples = u16::try_from(MAX_EXTRA_SAMPLES_PIXEL).unwrap() + 1;
        let extras = vec![0; usize::from(samples - 4)];
        let files = [
            ("float", tagged_extras_tiff::<CMYK32Float>(&[], &[1.0, 0.0, 0.0, 0.0], Some(&icc))),
            ("alpha", tagged_extras_tiff::<Cmyk6x32>(&[0, 2], &[u32::MAX, 0, 0, 0, 9, u32::MAX], Some(&icc))),
            ("alpha with an unknown color type", tagged_extras_tiff::<Cmyk7x32>(&[2], &[u32::MAX, 0, 0, 0, u32::MAX, 9, 9], Some(&icc))),
            ("fifth sample", tagged_extras_tiff::<Cmyk5x32>(&[], &[u32::MAX, 0, 0, 0, u32::MAX], Some(&icc))),
            ("planes", tiff_file(false, &planes, &[255; 24])),
            ("byte photometric tag", tiff_file(false, &byte_photometric, &[255; 20])),
            ("too many 32-bit samples", cmyk_header(1, samples, 32, &extras)),
            ("too many 64-bit samples", cmyk_header(1, samples, 64, &extras)),
            ("metadata", metadata),
        ];
        for (what, file) in files {
            let b = ImageBlob::new("image/tiff", file);
            assert_eq!(b.cmyk(), None, "{what}");
            assert!(!b.is_cmyk() && !b.is_cmyk16(), "{what}");
            assert!(b.cmyk_icc_profile().is_none(), "{what}: the profile");
        }
    }

    #[test]
    fn mesh_grid_keeps_faint_16_bit_ink() {
        let cyan = [32u16, 32, 64, 64];
        let samples: Vec<_> = cyan.into_iter().flat_map(|c| [c, 0, 0, 0]).collect();
        let tiff = write_cmyk_tiff(4, 1, Samples::Sixteen(samples.clone()), None, None).unwrap().unwrap();
        let blob = ImageBlob::new("image/tiff", tiff);
        let grid = blob.grid_cmyk_samples(1, 2).unwrap().unwrap();
        assert_eq!(grid[1], ([48.0 / 65_535.0, 0.0, 0.0, 0.0], 1.0));
        assert!(grid[0].0[0] < grid[1].0[0] && grid[1].0[0] < grid[2].0[0]);

        let data: Vec<_> = samples.into_iter().flat_map(u16::to_le_bytes).collect();
        let entries = [
            (256, 4, vec![4]),
            (257, 4, vec![1]),
            (258, 3, vec![16; 4]),
            (259, 3, vec![1]),
            (262, 3, vec![5]),
            (273, 4, vec![8]),
            (277, 3, vec![4]),
            (278, 4, vec![1]),
            (279, 4, vec![32]),
        ];
        let fallback = ImageBlob::new("image/tiff", oversized_icc_tiff(&entries, &data));
        assert_eq!(fallback.grid_cmyk_samples(1, 2).unwrap().unwrap(), grid);

        let samples_with_alpha: Vec<_> = cyan.into_iter().flat_map(|c| [c, 0, 0, 0, 65_535]).collect();
        let alpha = ImageBlob::new("image/tiff", extra_tiff::<Cmyka16>(2, &samples_with_alpha));
        let grid_with_alpha = alpha.grid_cmyk_samples(1, 2).unwrap().unwrap();
        assert_eq!(grid_with_alpha, grid, "declaring opaque alpha does not quantize the inks");
    }

    #[test]
    fn a_cmyk_jpeg_reads_back_as_ink_amounts() {
        // A flat CMYK JPEG: Adobe's inverted samples with its marker.
        let flat = [10u8, 40, 100, 20];
        let px: Vec<u8> = (0..16 * 16).flat_map(|_| flat).collect();
        let mut jpg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpg, 100).encode(&px, 16, 16, jpeg_encoder::ColorType::Cmyk).unwrap();
        let b = ImageBlob::new("image/jpeg", jpg);
        assert_eq!(jpeg_components(&b.bytes), Some(4));
        assert!(b.is_cmyk());
        let back = b.cmyk().unwrap();
        assert_eq!((back.width, back.height), (16, 16));
        assert_eq!(back.data.len(), 16 * 16 * 4);
        for p in back.data.as_chunks::<4>().0 {
            assert!(p.iter().zip(flat).all(|(a, b)| a.abs_diff(b) <= 2), "{p:?}");
        }
    }

    /// A CMYK JPEG given a profile carries it in place of its own, its samples as they were; a
    /// profile longer than 255 segments hold, an empty one and bytes that aren't a JPEG give none.
    #[test]
    fn a_cmyk_jpeg_carries_the_profile_it_is_given() {
        let profile = |len: usize, mark: u8| {
            let mut icc = vec![mark; len];
            icc[16..20].copy_from_slice(b"CMYK");
            icc
        };
        let px: Vec<u8> = (0..16 * 16).flat_map(|_| [10u8, 40, 100, 20]).collect();
        let mut jpg = Vec::new();
        let mut e = jpeg_encoder::Encoder::new(&mut jpg, 100);
        e.add_icc_profile(&profile(300_000, 1)).unwrap();
        e.encode(&px, 16, 16, jpeg_encoder::ColorType::Cmyk).unwrap();
        let inks = ImageBlob::new("image/jpeg", jpg.clone()).cmyk().unwrap();
        // One segment holds 65,519 bytes of a profile.
        for len in [128, 65_519, 65_520, 300_000, 1 << 20] {
            let icc = profile(len, 2);
            let b = ImageBlob::new("image/jpeg", jpeg_with_icc(&jpg, &icc).unwrap());
            assert!(b.cmyk_icc_profile() == Some(icc), "{len} bytes");
            assert!(b.cmyk() == Some(inks.clone()), "{len} bytes: the samples as they were");
        }
        // A profile segment after the quantization table is taken out too.
        let dqt = jpg.windows(2).position(|w| w == [0xFF, 0xDB]).unwrap();
        let after = dqt + 2 + usize::from(u16::from_be_bytes([jpg[dqt + 2], jpg[dqt + 3]]));
        let mut late = jpg.clone();
        let stale = profile(128, 3);
        let segment = [&[0xFF, 0xE2, 0, 144][..], ICC_SEGMENT, &[1, 1], &stale].concat();
        late.splice(after..after, segment);
        let icc = profile(128, 2);
        let b = jpeg_with_icc(&late, &icc).unwrap();
        assert_eq!(b.windows(ICC_SEGMENT.len()).filter(|w| *w == ICC_SEGMENT).count(), 1, "one profile segment");
        assert!(ImageBlob::new("image/jpeg", b).cmyk_icc_profile() == Some(icc));
        // Fill bytes before the quantization table's marker are passed over.
        let mut filled = jpg.clone();
        filled.splice(dqt..dqt, [0xFF; 3]);
        assert!(ImageBlob::new("image/jpeg", filled.clone()).cmyk() == Some(inks.clone()), "the decoder reads it");
        let icc = profile(128, 2);
        let b = ImageBlob::new("image/jpeg", jpeg_with_icc(&filled, &icc).unwrap());
        assert!(b.cmyk_icc_profile() == Some(icc), "fill bytes");
        assert!(b.cmyk() == Some(inks.clone()), "fill bytes: the samples as they were");
        assert!(jpeg_with_icc(&jpg, &profile(255 * 65_519, 2)).is_some(), "255 segments");
        assert!(jpeg_with_icc(&jpg, &profile(255 * 65_519 + 1, 2)).is_none(), "256 segments");
        assert!(jpeg_with_icc(&jpg, &[]).is_none(), "empty");
        assert!(jpeg_with_icc(&ImageBlob::cmyk_tiff(&inks).unwrap().bytes, &profile(128, 2)).is_none(), "a TIFF");
    }

    #[test]
    fn other_images_are_not_cmyk() {
        let mut png = Vec::new();
        image::RgbaImage::new(2, 2).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut jpg = Vec::new();
        image::RgbImage::new(8, 8).write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
        for b in [ImageBlob::png(png), ImageBlob::new("image/jpeg", jpg), ImageBlob::new("image/tiff", b"II*\0junk".to_vec())] {
            assert!(!b.is_cmyk() && b.cmyk().is_none(), "{}", b.mime);
        }
        assert_eq!(Inks::new(2, 2, vec![0; 15]), None, "too few samples");
        assert_eq!(Inks::new(0, 2, vec![]), None, "empty");
        let wide = u32::try_from(MAX_CMYK_PIXELS >> 13).unwrap();
        assert_eq!(pixels(wide, 1 << 13), Some(MAX_CMYK_PIXELS), "at the limit");
        assert_eq!(pixels(wide + 1, 1 << 13), None, "too large");
    }

    /// The CMYK JPEG reader before craft-image-codecs read the inks (zune-jpeg, every sample
    /// inverted, libjpeg's truncating YCCK conversion), the reference [`jpeg_inks`] matches.
    fn zune_inks(bytes: &[u8]) -> Option<Inks> {
        use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), DecoderOptions::default());
        d.decode_headers().ok()?;
        let space = d.input_colorspace()?;
        if d.info()?.components != 4 || !matches!(space, ColorSpace::CMYK | ColorSpace::YCCK) {
            return None;
        }
        let (w, h) = d.dimensions()?;
        let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
        pixels(w, h)?;
        d.set_options(DecoderOptions::default().jpeg_set_out_colorspace(space));
        let mut data = d.decode().ok()?;
        for p in data.as_chunks_mut::<4>().0 {
            if space == ColorSpace::YCCK {
                let [y, cb, cr] = [p[0], p[1], p[2]].map(f32::from);
                p[0] = (434.456 - y - 1.402 * cr).clamp(0.0, 255.0) as u8;
                p[1] = (119.541 - y + 0.344 * cb + 0.714 * cr).clamp(0.0, 255.0) as u8;
                p[2] = (481.816 - y - 1.772 * cb).clamp(0.0, 255.0) as u8;
            }
            for v in p.iter_mut() {
                *v = 255 - *v;
            }
        }
        Inks::new(w, h, data)
    }

    /// CMYK and YCCK JPEGs of many sizes, samplings and qualities, baseline and progressive, with
    /// and without Adobe's marker and an ICC profile, read the inks, size, component count and
    /// profile the zune-jpeg reader read; so do gray and RGB JPEGs (no inks) and cut-off files.
    /// The frames it panicked on (progressive 4:2:0 CMYK, whose C, M and Y `jpeg-encoder` writes at
    /// 1×1 and K at 2×2) read as no inks.
    #[test]
    fn cmyk_jpegs_read_as_the_zune_reader_read_them() {
        use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
        let reference_size = |bytes: &[u8]| {
            use zune_jpeg::zune_core::{bytestream::ZCursor, options::DecoderOptions};
            let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), DecoderOptions::default());
            d.decode_headers().ok()?;
            let (w, h) = d.dimensions()?;
            Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?, usize::from(d.info()?.components), d.icc_profile().filter(|i| !i.is_empty())))
        };
        let (mut files, mut read, mut panicked) = (0, 0, 0);
        for (i, (w, h)) in [(1u16, 1u16), (7, 3), (16, 16), (33, 31), (100, 77)].into_iter().enumerate() {
            let n = usize::from(w) * usize::from(h);
            let px: Vec<u8> = (0..n * 4).map(|k| ((k * 2_654_435_761 + i * 97) >> 7) as u8).collect();
            for ty in [ColorType::Cmyk, ColorType::CmykAsYcck, ColorType::Rgba, ColorType::Luma] {
                for (q, sampling, progressive, icc) in [
                    (100, SamplingFactor::R_4_4_4, false, false),
                    (70, SamplingFactor::R_4_2_0, true, true),
                    (40, SamplingFactor::R_4_2_2, false, false),
                ] {
                    let mut out = Vec::new();
                    let mut e = Encoder::new(&mut out, q);
                    e.set_sampling_factor(sampling);
                    e.set_progressive(progressive);
                    if icc {
                        let mut icc = vec![4; 70_000];
                        icc[16..20].copy_from_slice(b"CMYK");
                        e.add_icc_profile(&icc).unwrap();
                    }
                    let samples = if ty == ColorType::Luma { &px[..n] } else { &px[..] };
                    e.encode(samples, w, h, ty).unwrap();
                    let cut = out[..out.len() * 2 / 3].to_vec();
                    for file in [out, cut] {
                        let b = ImageBlob::new("image/jpeg", file.clone());
                        // The zune-jpeg reader panicked on some subsampled CMYK frames; those
                        // read as no inks now.
                        let inks = std::panic::catch_unwind(|| zune_inks(&file)).unwrap_or_else(|_| {
                            panicked += 1;
                            None
                        });
                        read += usize::from(inks.is_some());
                        assert_eq!(b.cmyk(), inks, "{w}x{h} {ty:?} q{q}");
                        let r = reference_size(&file);
                        assert_eq!(b.header_size(), r.as_ref().map(|r| (r.0, r.1)));
                        assert_eq!(jpeg_components(&file), r.as_ref().map(|r| r.2));
                        assert_eq!(jpeg_icc(&file), r.and_then(|r| r.3));
                        files += 1;
                    }
                }
            }
        }
        assert_eq!(files, 5 * 4 * 3 * 2);
        assert!(read > 20 && panicked > 0, "{read} read as inks, {panicked} panicked");
    }
}
