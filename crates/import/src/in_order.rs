//! The image formats whose files are read in order: BMP, Targa, PCX and Pixar pictures. Their images
//! are stored as PNG, so a file of one of them is never held in memory as a whole. An image past the memory
//! one image may take is read a band of rows at a time ([`by_rows`]).

use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;

use craft_image_codecs::{ChannelLayout, CodecError, Format, Limits, SampleType};
use image::codecs::{bmp::BmpDecoder, tga::TgaDecoder};
use image::{ColorType, DynamicImage, ImageDecoder, ImageError};
use vectorcraft_doc::png_rows::Rows;
use vectorcraft_doc::source::{Source, SourceError, SourceReader, free_memory, need_memory};
use vectorcraft_doc::{allowance_for_len, header_size, length_reads_in_parts, too_large_to_draw};

use super::load::{RasterImage, as_png, err, raster_image, raster_image_shared, samples_png};
use super::{EngineError, Result, bmpread, by_rows, pcxread, ppi, pxrread, tgaread};

/// The formats read here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Bmp,
    Targa,
    Pcx,
    Pixar,
}

impl Kind {
    /// The format of the file that starts with `head`; `None` for another one's.
    pub(crate) fn of(head: &[u8]) -> Option<Self> {
        if pxrread::is_pxr(head) {
            return Some(Self::Pixar);
        }
        match craft_image_codecs::detect(head) {
            Some(Format::Bmp) => Some(Self::Bmp),
            Some(Format::Tga) => Some(Self::Targa),
            None if tgaread::is_targa(head) => Some(Self::Targa),
            None | Some(Format::Pcx) if pcxread::is_pcx(head) => Some(Self::Pcx),
            _ => None,
        }
    }
}

/// The image of the BMP, Targa, PCX or Pixar file `file`, as [`raster_image`] gives it.
/// A file of another format is read whole and gives what [`raster_image`] does. The caller calls
/// [`Source::finish`] afterwards, also when this fails.
pub fn image(file: Source<'_>) -> Result<RasterImage> {
    if let Some(kind) = Kind::of(file.head()) {
        return read(kind, file, u64::MAX);
    }
    match file.whole()? {
        Source::Shared(bytes) => raster_image_shared(bytes),
        memory => raster_image(memory.head()),
    }
}

/// The image of `file`, which is of the format `kind`, read within `most` bytes when the allowance
/// for a file of its length is more.
pub(crate) fn read(kind: Kind, file: Source<'_>, most: u64) -> Result<RasterImage> {
    let ppi = ppi::resolution(file.head());
    let allowance = allowance_for_len(usize::try_from(file.len()).unwrap_or(usize::MAX)).min(most);
    // An image read for its pixels, within `most`, has to be whole.
    if most == u64::MAX
        && let Some(img) = past_allowance(kind, file, ppi, allowance)?
    {
        return Ok(img);
    }
    match kind {
        Kind::Bmp => samples_png(pixels(Format::Bmp, file, allowance, BmpDecoder::new)?, None, ppi),
        Kind::Targa => {
            let mut img = pixels(Format::Tga, file, allowance, TgaDecoder::new)?.into_rgba8();
            tgaread::fix_alpha(file, &mut img)?;
            as_png(img, None, ppi)
        }
        Kind::Pcx => as_png(pcxread::decode(file, allowance)?, None, ppi),
        Kind::Pixar => as_png(pxrread::decode(file, allowance)?, None, ppi),
    }
}

/// The dimensions and decoded size of an image.
struct Extent {
    /// The width and height in pixels.
    size: (u32, u32),
    /// The color type the decoder gives for a pixel.
    color: ColorType,
    /// The bytes the whole image takes to decode, including its RGBA pixels if they take more.
    bytes: u64,
}

/// The extent of `file`, which is of the format `kind`. `None` for a file whose header the decoder
/// refuses.
fn extent(kind: Kind, file: Source<'_>) -> Result<Option<Extent>> {
    let of = |(w, h): (u32, u32), color: ColorType| {
        let pixels = u64::from(w) * u64::from(h);
        Extent { size: (w, h), color, bytes: pixels.saturating_mul(u64::from(color.bytes_per_pixel()).max(4)) }
    };
    Ok(match kind {
        Kind::Bmp => bmpread::one_row(file).and_then(|(height, row)| {
            let decoder = BmpDecoder::new(row).ok()?;
            Some(of((decoder.dimensions().0, height), decoder.color_type()))
        }),
        Kind::Targa => TgaDecoder::new(bytes_of(file)).ok().map(|decoder| of(decoder.dimensions(), decoder.color_type())),
        Kind::Pcx => {
            let (size, unpacked) = pcxread::size(file)?;
            let mut extent = of(size, ColorType::Rgba8);
            extent.bytes = extent.bytes.max(unpacked);
            Some(extent)
        }
        Kind::Pixar => Some(of(pxrread::checked_size(file)?, ColorType::Rgba8)),
    })
}

/// The image of `file`, which is of the format `kind`, read a band of rows at a time when the whole image
/// takes more than `allowance` bytes to decode, or is a BMP stored from the bottom with more rows than
/// the decoder takes. The limit then holds for each band, and the free memory has to hold a band and
/// the PNG.
///
/// `None` for an image within the allowance or with a row past it, for a file too short for the size it
/// declares or whose header the decoder refuses, and when the free memory isn't known.
fn past_allowance(kind: Kind, file: Source<'_>, ppi: Option<(f64, f64)>, allowance: u64) -> Result<Option<RasterImage>> {
    let Some(Extent { size: (width, height), color, bytes }) = extent(kind, file)? else { return Ok(None) };
    let within = bytes <= allowance && !(kind == Kind::Bmp && height > BMP_ROWS && !bmpread::is_top_down(file.head()));
    let pixels = u64::from(width) * u64::from(height);
    if pixels == 0 || within || u64::from(width) * 4 > allowance || free_memory().is_none() {
        return Ok(None);
    }
    let unbacked = if kind == Kind::Bmp && bmpread::is_run_length_encoded(file.head()) { UNBACKED / u64::from(color.bytes_per_pixel()) } else { 0 };
    if !length_reads_in_parts(file.len(), pixels.saturating_sub(unbacked)) {
        return Ok(None);
    }
    let band = by_rows::band_rows(width, allowance);
    let steps = (band, by_rows::band_room(width, band));
    // Finding the bands can read the whole file.
    need_memory(steps.1)?;
    vectorcraft_doc::decode::note_decode();
    let bands: Vec<_> = by_rows::bands(height, band).collect();
    let layout = if kind == Kind::Bmp && color == ColorType::Rgb8 { ChannelLayout::Rgb } else { ChannelLayout::Rgba };
    let rows = Rows { width, height, layout, sample: SampleType::U8 };
    let number = |ys: &Range<u32>| (ys.start / band) as usize;
    let img = match kind {
        Kind::Bmp => {
            let parts = bmpread::Bands::new(file, (width, height), &bands)?;
            by_rows::image(rows, None, ppi, steps, |ys| {
                let part = parts.file(number(&ys), ys.end - ys.start)?;
                let decoder = BmpDecoder::new(BufReader::with_capacity(BUFFER, part)).map_err(|e| refused(Format::Bmp, e))?;
                Ok(DynamicImage::from_decoder(decoder).map_err(|e| refused(Format::Bmp, e))?.into_bytes())
            })
        }
        Kind::Targa => {
            let parts = tgaread::Bands::new(file, (width, height), &bands)?;
            by_rows::image(rows, None, ppi, steps, |ys| {
                let part = parts.file(number(&ys), ys.end - ys.start)?;
                let decoder = TgaDecoder::new(part.as_slice()).map_err(|e| refused(Format::Tga, e))?;
                let mut img = DynamicImage::from_decoder(decoder).map_err(|e| refused(Format::Tga, e))?.into_rgba8();
                parts.fix_alpha(&part, &mut img)?;
                Ok(img.into_raw())
            })
        }
        Kind::Pcx => {
            let mut lines = pcxread::Bands::new(file)?;
            by_rows::image(rows, None, ppi, steps, |ys| {
                let mut out = by_rows::filled(width, ys.end - ys.start, [0; 4])?;
                lines.read(&mut out)?;
                Ok(out)
            })
        }
        Kind::Pixar => {
            let mut tiles = pxrread::Bands::new(file)?;
            by_rows::image(rows, None, ppi, steps, |ys| tiles.read(ys))
        }
    };
    img.map(Some)
}

/// The bytes of a file in order, for a decoder that also goes to the places its header names.
type Bytes<'a> = BufReader<Seekable<'a>>;

fn bytes_of(file: Source<'_>) -> Bytes<'_> {
    BufReader::with_capacity(BUFFER, Seekable::new(file))
}

/// The pixels of `file`, a file of `format`, which `open` gives a decoder for, refused when they take
/// more than `allowance` bytes, as they are stored or as RGBA, before any is decoded.
fn pixels<'a, D: ImageDecoder>(
    format: Format,
    file: Source<'a>,
    allowance: u64,
    open: impl FnOnce(Bytes<'a>) -> std::result::Result<D, ImageError>,
) -> Result<DynamicImage> {
    let within = |w: u32, h: u32, per_pixel: u64| {
        let fits = (u64::from(w) * u64::from(h)).saturating_mul(per_pixel.max(4)) <= allowance;
        if fits { Ok(()) } else { Err(err(too_large_to_draw(w, h, per_pixel, allowance))) }
    };
    vectorcraft_doc::decode::note_decode();
    let decoder = match open(bytes_of(file)) {
        Ok(decoder) => decoder,
        Err(e) => {
            let e = refused(format, e);
            if matches!(e, EngineError::Cancelled) {
                return Err(e);
            }
            // The size that a header the decoder refuses gives can be the reason.
            let size = tgaread::size(file.head()).or_else(|| header_size(file.head()));
            let (w, h) = size.ok_or_else(|| err("the image's size can't be read"))?;
            within(w, h, 4)?;
            return Err(e);
        }
    };
    let (w, h) = decoder.dimensions();
    let per_pixel = u64::from(decoder.color_type().bytes_per_pixel());
    if w == 0 || h == 0 {
        return Err(err("the image's size can't be read"));
    }
    within(w, h, per_pixel)?;
    let size = u64::from(w) * u64::from(h) * per_pixel;
    let unbacked = if format == Format::Bmp && bmpread::is_run_length_encoded(file.head()) { UNBACKED } else { 0 };
    Limits::check_plausible(size.saturating_sub(unbacked), usize::try_from(file.len()).unwrap_or(usize::MAX), MOST_PIXELS_PER_BYTE).map_err(err)?;
    DynamicImage::from_decoder(decoder).map_err(|e| refused(format, e))
}

/// The most rows of a BMP file stored from the bottom that the decoder takes.
const BMP_ROWS: u32 = 0xffff;

/// The bytes a decoder's reader holds.
const BUFFER: usize = 64 << 10;

/// The most bytes of pixels a byte of a file is taken to stand for. A file that says it has more is
/// refused before memory is reserved for them.
const MOST_PIXELS_PER_BYTE: u64 = 1 << 14;

/// The bytes of pixels that a run-length encoded BMP may have without data: its codes for the end of
/// a line and of the bitmap leave the rest of either unwritten.
const UNBACKED: u64 = 1 << 28;

/// The error to give for `e`, which decoding a file of `format` ended with: that of the source when
/// the file couldn't be read.
fn refused(format: Format, e: ImageError) -> EngineError {
    match e {
        ImageError::IoError(e) if e.get_ref().is_some_and(|e| e.is::<SourceError>()) => SourceError::from(e).into(),
        ImageError::Limits(e) => err(CodecError::LimitExceeded(e.to_string())),
        ImageError::Unsupported(e) => err(CodecError::Unsupported { format, reason: e.to_string() }),
        e => err(CodecError::Malformed { format, message: e.to_string() }),
    }
}

/// The bytes of a [`Source`] from any place on.
struct Seekable<'a> {
    source: Source<'a>,
    reader: SourceReader<'a>,
    at: u64,
}

impl<'a> Seekable<'a> {
    fn new(source: Source<'a>) -> Self {
        Self { source, reader: source.reader(0), at: 0 }
    }
}

impl Read for Seekable<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.reader.read(out)?;
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Seekable<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.source.len().checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        self.reader = self.source.reader(self.at);
        Ok(self.at)
    }
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    use vectorcraft_doc::source::{HEAD, OpenFile};

    use super::*;

    /// 200 × 200 pixels that no run-length encoding makes small.
    fn picture() -> image::RgbImage {
        image::RgbImage::from_fn(200, 200, |x, y| image::Rgb([(x * 7 + y) as u8, (y * 5) as u8 ^ x as u8, (x * y) as u8]))
    }

    fn encoded(format: image::ImageFormat) -> Vec<u8> {
        let mut out = io::Cursor::new(vec![]);
        picture().write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// A Targa file of 16-bit pixels with one attribute bit, which is clear in every third one.
    fn targa_with_attribute_bits() -> Vec<u8> {
        let mut out = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200, 0, 200, 0, 16, 0x21];
        out.extend((0..40_000u32).flat_map(|i| ((i as u16 & 0x7fff) | if i % 3 == 0 { 0 } else { 0x8000 }).to_le_bytes()));
        out
    }

    /// A PCX file of 8-bit pixels, each stored in two bytes, with a palette at its end.
    fn pcx_with_palette() -> Vec<u8> {
        let mut out = vec![0x0a, 5, 1, 8, 0, 0, 0, 0, 199, 0, 199, 0, 72, 0, 72, 0];
        out.resize(128, 0);
        out[65..68].copy_from_slice(&[1, 200, 0]);
        out.extend((0..40_000u32).flat_map(|i| [0xc1, (i % 253) as u8]));
        out.push(0x0c);
        out.extend((0..=255u8).flat_map(|i| [i, 255 - i, 9]));
        out
    }

    /// A Pixar picture of 10,000 RGB tiles, stored in the opposite order to that of the picture. The
    /// table of tiles takes more than the first bytes of the file.
    fn pixar_with_tiles() -> Vec<u8> {
        let mut out = vec![0x80, 0xe8, 0, 0];
        out.resize(416, 0);
        out.extend([200u16, 200, 2, 2, 0b1110, 2, 0, 1].iter().flat_map(|v| v.to_le_bytes()));
        out.resize(512, 0);
        let (tiles, len): (u32, u32) = (10_000, 2 * 2 * 3);
        for tile in (0..tiles).rev() {
            out.extend((512 + tiles * 8 + tile * len).to_le_bytes());
            out.extend(len.to_le_bytes());
        }
        out.extend((0..tiles * len).map(|i: u32| (i % 241) as u8));
        out
    }

    /// A file on disk with `bytes`.
    fn on_disk(bytes: &[u8]) -> (tempfile::TempDir, OpenFile) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("art.bin");
        std::fs::write(&path, bytes).unwrap();
        (dir, OpenFile::open(&path).unwrap())
    }

    fn files() -> [(Kind, Vec<u8>); 5] {
        [
            (Kind::Bmp, encoded(image::ImageFormat::Bmp)),
            (Kind::Targa, encoded(image::ImageFormat::Tga)),
            (Kind::Targa, targa_with_attribute_bits()),
            (Kind::Pcx, pcx_with_palette()),
            (Kind::Pixar, pixar_with_tiles()),
        ]
    }

    #[test]
    fn a_file_on_disk_gives_the_image_that_its_bytes_do_and_is_not_held() {
        for (kind, bytes) in files() {
            assert!(bytes.len() > HEAD, "{kind:?}: more than the first bytes has to be read");
            let (_dir, file) = on_disk(&bytes);
            assert_eq!(Kind::of(file.head()), Some(kind));
            let read = image(Source::File(&file)).unwrap();
            assert!(!file.is_held_whole(), "{kind:?}");
            let memory = raster_image(&bytes).unwrap();
            assert_eq!((read.width, read.height, read.ppi), (200, 200, memory.ppi), "{kind:?}");
            assert!(read.blob.bytes == memory.blob.bytes, "{kind:?}: the pixels differ");
        }
    }

    /// The expected colors come from how each test file was made, not from the readers.
    #[test]
    fn the_last_pixels_of_a_file_on_disk_have_their_colors() {
        let colors = |bytes: &[u8]| {
            let (_dir, file) = on_disk(bytes);
            image::load_from_memory(&image(Source::File(&file)).unwrap().blob.bytes).unwrap().to_rgba8()
        };
        let [r, g, b] = picture().get_pixel(199, 199).0;
        assert_eq!(colors(&encoded(image::ImageFormat::Bmp)).get_pixel(199, 199).0, [r, g, b, 255]);
        assert_eq!(colors(&encoded(image::ImageFormat::Tga)).get_pixel(199, 199).0, [r, g, b, 255]);
        let targa = colors(&targa_with_attribute_bits());
        assert_eq!([197, 198, 199].map(|x| targa.get_pixel(x, 199).0[3]), [255, 255, 0], "pixel 39,999 has a clear bit");
        let index = (39_999 % 253) as u8;
        assert_eq!(colors(&pcx_with_palette()).get_pixel(199, 199).0, [index, 255 - index, 9, 255]);
        // The last tile of the picture is the first one of the file.
        assert_eq!(colors(&pixar_with_tiles()).get_pixel(199, 199).0, [9, 10, 11, 255]);
    }

    #[test]
    fn a_canceled_read_is_a_cancel_and_not_a_damaged_file() {
        for (kind, bytes) in files() {
            let (_dir, file) = on_disk(&bytes);
            let token = CancelToken::new();
            token.cancel();
            let read = scope(&token, None, || image(Source::File(&file)));
            assert!(matches!(read, Err(EngineError::Cancelled)), "{kind:?}: {:?}", read.err());
        }
    }

    #[test]
    fn a_file_cut_short_after_it_was_opened_is_a_changed_file() {
        for (kind, bytes) in files() {
            let (dir, file) = on_disk(&bytes);
            std::fs::File::options().write(true).open(dir.path().join("art.bin")).unwrap().set_len(HEAD as u64).unwrap();
            let read = image(Source::File(&file)).err().map(|e| e.to_string());
            assert_eq!(read, Some(SourceError::Changed.to_string()), "{kind:?}");
        }
    }

    /// The extension area and the footer are at the end of a Targa file.
    #[test]
    fn a_targa_file_on_disk_is_shown_with_the_attributes_type_at_its_end() {
        let mut bytes = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 200, 0, 200, 0, 32, 0x28];
        // Blue, green and red multiplied by an alpha of 51.
        bytes.extend([51, 0, 51, 51].repeat(40_000));
        let at = bytes.len() as u32;
        let mut area = vec![0; 495];
        area[..2].copy_from_slice(&495u16.to_le_bytes());
        area[494] = 4;
        bytes.extend(area);
        bytes.extend(at.to_le_bytes());
        bytes.extend([0; 4]);
        bytes.extend(b"TRUEVISION-XFILE.\0");
        let (_dir, file) = on_disk(&bytes);
        let read = image(Source::File(&file)).unwrap();
        assert!(!file.is_held_whole());
        let pixels = image::load_from_memory(&read.blob.bytes).unwrap().to_rgba8();
        assert_eq!(pixels.get_pixel(199, 199).0, [255, 0, 255, 51]);
    }

    #[test]
    fn a_file_of_another_format_is_read_whole() {
        let bytes = encoded(image::ImageFormat::Png);
        let (_dir, file) = on_disk(&bytes);
        let read = image(Source::File(&file)).unwrap();
        assert!(file.is_held_whole());
        assert_eq!((read.blob.mime.as_str(), read.blob.bytes.as_slice()), ("image/png", bytes.as_slice()));
    }

    /// A short file that declares many pixels is refused before memory is reserved for them.
    #[test]
    fn a_header_alone_does_not_reserve_the_pixels_it_declares() {
        let mut bmp = encoded(image::ImageFormat::Bmp);
        bmp.truncate(54);
        bmp[18..26].copy_from_slice(&[[0x20, 0x4e, 0, 0]; 2].concat());
        let refused = image(Source::Borrowed(&bmp)).err().map(|e| e.to_string());
        assert_eq!(refused.as_deref(), Some("limit exceeded: a 54 byte file cannot hold 1200000000 bytes of image data"));
        bmp[18..26].copy_from_slice(&[[0x40, 0x9c, 0, 0]; 2].concat());
        let refused = image(Source::Borrowed(&bmp)).err().map(|e| e.to_string());
        assert!(refused.is_some_and(|e| e.starts_with("an image of 40000 × 40000 pixels is too large to draw")));

        // Pixels of a zero size have no rows to read.
        bmp[18..22].copy_from_slice(&[0; 4]);
        assert!(image(Source::Borrowed(&bmp)).is_err());

        // A PCX file whose palette starts where the last pixel would, and one too short for its pixels.
        let mut pcx = pcx_with_palette();
        pcx.drain(128..130);
        let refused = |pcx: &[u8]| image(Source::Borrowed(pcx)).err().map(|e| e.to_string());
        assert_eq!(refused(&pcx).as_deref(), Some(pcxread::TRUNCATED));
        assert_eq!(refused(&pcx[..128 + 40_000 / 32 - 1]).as_deref(), Some(pcxread::TRUNCATED));
    }
}
