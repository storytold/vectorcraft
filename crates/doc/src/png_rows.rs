//! A large image written as a PNG a band of rows at a time ([`png_by_rows`]): beside the samples only
//! the PNG itself and a few megabytes of rows are held, not a second copy of the compressed image.

use std::io::{Error, Write};

use craft_image_codecs::{ChannelLayout, CodecError, EncodeOptions, Format, Image, PngCompression, PngRows, SampleType};

use crate::cmyk::{copied, reserved, zeroed};

/// The minimum size of the samples, in bytes, for which importers use [`png_by_rows`]. It uses up to
/// about 16 MiB beside the samples and the PNG, or more if a row is longer than 4 MiB.
pub const LARGE_IMAGE_BYTES: usize = 32 << 20;

/// About how many bytes of rows are compressed together. The writer splits them over the processor's
/// cores in parts of 512 KiB.
const BAND_BYTES: usize = 4 << 20;

/// The samples of an image to store: whole rows from the top, with nothing between them.
#[derive(Clone, Copy)]
pub struct Samples<'a> {
    pub width: u32,
    pub height: u32,
    pub layout: ChannelLayout,
    pub sample: SampleType,
    /// The samples in the machine's byte order. Bytes past the last row are left out.
    pub data: &'a [u8],
}

/// The most bytes of the PNG in each of its [`PngParts`].
const PART_BYTES: usize = 4 << 20;

/// Bytes to allow for the first output part and the rows held between pushes to the encoder.
pub fn band_writer_buffer_bytes() -> u64 {
    // The codec compresses bands of about 512 KiB.
    PART_BYTES as u64 + (512 << 10)
}

/// The bytes of a PNG's signature and header chunk.
pub const HEADER: usize = 33;

/// Why there is no PNG when the system has no memory for its rows, a part or the file.
const NO_MEMORY: &str = "not enough memory for the PNG";

/// A PNG written by [`png_by_rows`], in parts that stay where they are as it grows. One buffer would
/// be moved to a larger one again and again, both held at once, while the samples are held too. Drop
/// the samples, then make the file with [`Self::into_file`].
pub struct PngParts(Vec<Vec<u8>>);

impl PngParts {
    /// The bytes of the PNG in all its parts. [`Self::into_file`] takes as many again.
    pub fn bytes(&self) -> u64 {
        self.0.iter().map(|part| part.len() as u64).sum()
    }

    /// The PNG file, declaring `ppi`, its horizontal and vertical resolution in pixels per inch. Each
    /// part is dropped once it is copied. An error when there isn't the memory for the file.
    pub fn into_file(self, ppi: Option<(f64, f64)>) -> Result<Vec<u8>, CodecError> {
        self.into_file_with(&[], ppi)
    }

    /// [`Self::into_file`] with `chunks`, whole PNG chunks, between the header and the resolution.
    pub fn into_file_with(self, chunks: &[u8], ppi: Option<(f64, f64)>) -> Result<Vec<u8>, CodecError> {
        let resolution = ppi.map(|(x, y)| crate::ppi::phys_chunk(x, y)).unwrap_or_default();
        let len = self.0.iter().map(Vec::len).sum::<usize>() + chunks.len() + resolution.len();
        let mut file = reserved(len).map_err(|_| CodecError::LimitExceeded(NO_MEMORY.into()))?;
        let mut parts = self.0.into_iter();
        // The first part holds the header, which the added chunks follow.
        let first = parts.next().unwrap_or_default();
        let (header, rest) = first.split_at(HEADER.min(first.len()));
        for bytes in [header, chunks, &resolution, rest] {
            file.extend_from_slice(bytes);
        }
        drop(first);
        for part in parts {
            file.extend_from_slice(&part);
        }
        Ok(file)
    }
}

impl Write for PngParts {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.last().is_none_or(|part| part.len() >= PART_BYTES) {
            self.0.try_reserve(1).map_err(|_| Error::other(NO_MEMORY))?;
            self.0.push(reserved(PART_BYTES).map_err(|_| Error::other(NO_MEMORY))?);
        }
        let Some(part) = self.0.last_mut() else { return Ok(0) };
        let taken = bytes.len().min(PART_BYTES - part.len());
        part.extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// `samples` (8 or 16 bits of gray or RGB, with or without alpha) as a PNG with fast compression that
/// carries `icc`, the ICC profile its colors are in. An error when the image is empty, has fewer
/// samples than its size takes, or there isn't the memory for the PNG.
pub fn png_by_rows(samples: Samples, icc: Option<Vec<u8>>) -> Result<PngParts, CodecError> {
    png_in_bands(samples, icc, BAND_BYTES)
}

/// [`png_by_rows`] with bands of about `band_bytes`, at least a row each.
fn png_in_bands(samples: Samples, icc: Option<Vec<u8>>, band_bytes: usize) -> Result<PngParts, CodecError> {
    let Samples { width, height, layout, sample, data } = samples;
    let invalid = |what: &str| CodecError::InvalidImage(what.to_owned());
    let stride = (width as usize).checked_mul(layout.channels() * sample.bytes()).ok_or_else(|| invalid("the image is too wide"))?;
    if stride == 0 || height == 0 {
        return Err(invalid("the image is empty"));
    }
    check_samples(layout, sample)?;
    let rows = stride.checked_mul(height as usize).and_then(|len| data.get(..len)).ok_or_else(|| invalid("the image has too few samples"))?;
    let mut bands = rows.chunks((band_bytes / stride).max(1) * stride).map(|band| {
        let copy = copied(band).map_err(|_| CodecError::LimitExceeded(NO_MEMORY.into()))?;
        Image::from_raw(width, (band.len() / stride) as u32, layout, sample, copy)
    });
    let mut first = bands.next().ok_or_else(|| invalid("the image is empty"))??;
    first.icc = icc.filter(|icc| !icc.is_empty());
    let options = EncodeOptions { png_compression: PngCompression::Fast, ..EncodeOptions::default() };
    let mut out = PngParts(Vec::new());
    // The first band gives the header its layout, depth and profile.
    let mut png = PngRows::new(&mut out, &first, height, &options)?;
    png.push(&first)?;
    drop(first);
    for band in bands {
        png.push(&band?)?;
    }
    png.finish()?;
    Ok(out)
}

/// Checks that PNG can store the declared layout and samples.
fn check_samples(layout: ChannelLayout, sample: SampleType) -> Result<(), CodecError> {
    let gray_or_rgb = matches!(layout, ChannelLayout::Gray | ChannelLayout::GrayA | ChannelLayout::Rgb | ChannelLayout::Rgba);
    if !gray_or_rgb || !matches!(sample, SampleType::U8 | SampleType::U16) {
        return Err(CodecError::Unsupported { format: Format::Png, reason: "a PNG holds 8- or 16-bit gray or RGB samples".into() });
    }
    Ok(())
}

/// The size and the samples of an image whose rows [`png_from_bands`] is given.
#[derive(Clone, Copy)]
pub struct Rows {
    /// Each row has this many pixels.
    pub width: u32,
    /// The image has this many rows.
    pub height: u32,
    /// Each pixel uses this channel layout.
    pub layout: ChannelLayout,
    /// Each channel uses this sample type.
    pub sample: SampleType,
}

/// The PNG, with fast compression, of the image whose bands of whole rows `read` hands over from the
/// top. It carries `icc`, the ICC profile its colors are in. Beside the PNG, the writer holds a band
/// and rows it has yet to compress. Returns an error if the declaration is unsupported, the bands
/// don't make up the image, `read` fails, or there isn't enough memory.
pub fn png_from_bands<E: From<CodecError>>(
    rows: Rows,
    icc: Option<Vec<u8>>,
    read: impl FnOnce(&mut dyn FnMut(&Image) -> Result<(), E>) -> Result<(), E>,
) -> Result<PngParts, E> {
    let Rows { width, height, layout, sample } = rows;
    check_samples(layout, sample)?;
    let invalid = || CodecError::InvalidImage("the image is too wide".into());
    let stride = (width as usize).checked_mul(layout.channels() * sample.bytes()).ok_or_else(invalid)?;
    // An empty row gives the header its width, layout, depth and profile.
    let row = zeroed(stride).map_err(|_| CodecError::LimitExceeded(NO_MEMORY.into()))?;
    let mut first = Image::from_raw(width, 1, layout, sample, row)?;
    first.icc = icc.filter(|icc| !icc.is_empty());
    let options = EncodeOptions { png_compression: PngCompression::Fast, ..EncodeOptions::default() };
    let mut out = PngParts(Vec::new());
    let mut png = PngRows::new(&mut out, &first, height, &options)?;
    drop(first);
    read(&mut |band| {
        if band.layout() != layout || band.sample_type() != sample {
            return Err(CodecError::InvalidImage("the band has a different channel layout or sample type".into()).into());
        }
        Ok(png.push(band)?)
    })?;
    png.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageDecoder as _};

    /// The pixels and the profile a PNG reader finds in the file of `png`.
    fn read(png: PngParts) -> (DynamicImage, Option<Vec<u8>>) {
        let file = png.into_file(None).unwrap();
        let mut png = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&file[..])).unwrap();
        let icc = png.icc_profile().unwrap();
        (DynamicImage::from_decoder(png).unwrap(), icc)
    }

    /// Parts join in order, whatever the lengths of the writes, and the resolution follows the header as
    /// [`crate::ppi::with_png_resolution`] puts it there.
    #[test]
    fn a_png_in_several_parts_is_joined_with_its_resolution() {
        let samples = Samples { width: 4, height: 2, layout: ChannelLayout::Rgb, sample: SampleType::U8, data: &[9; 24] };
        let small = png_by_rows(samples, None).unwrap().into_file(None).unwrap();
        let ppi = (300.0, 150.0);
        let tagged = png_by_rows(samples, None).unwrap().into_file(Some(ppi)).unwrap();
        assert_eq!(tagged, crate::ppi::with_png_resolution(&small, ppi));

        // Bytes after the end of the PNG fill two more parts.
        let long: Vec<u8> = small.iter().copied().chain((0..2 * PART_BYTES).map(|i| (i % 251) as u8)).collect();
        let parts = || {
            let mut parts = PngParts(vec![]);
            for piece in long.chunks(PART_BYTES / 3 * 4) {
                parts.write_all(piece).unwrap();
            }
            parts
        };
        assert_eq!(parts().0.len(), 3);
        assert!(parts().into_file(None).unwrap() == long);
        assert!(parts().into_file(Some(ppi)).unwrap() == crate::ppi::with_png_resolution(&long, ppi));

        // Chunks that the caller adds come between the header and the resolution.
        let chunk = b"\0\0\0\x01sRGB\0\xAE\xCE\x1C\xE9";
        let (header, rest) = long.split_at(HEADER);
        for ppi in [None, Some(ppi)] {
            let resolution = ppi.map(|(x, y)| crate::ppi::phys_chunk(x, y)).unwrap_or_default();
            assert!(parts().into_file_with(chunk, ppi).unwrap() == [header, chunk, &resolution, rest].concat(), "{ppi:?}");
        }
    }

    /// An image reads back with the samples it had, at 8 and 16 bits, whether each band is one row,
    /// some rows with fewer in the last band, or the whole image.
    #[test]
    fn an_image_written_in_bands_keeps_its_samples_and_profile() {
        let color = image::RgbImage::from_fn(7, 5, |x, y| image::Rgb([(x * 31) as u8, (y * 47) as u8, (x * y * 9) as u8]));
        let deep = image::ImageBuffer::<image::LumaA<u16>, _>::from_fn(7, 5, |x, y| image::LumaA([(x * 9_001) as u16, 65_535 - (y * 257) as u16]));
        let images = [
            (DynamicImage::ImageRgb8(color), ChannelLayout::Rgb, SampleType::U8, 21),
            (DynamicImage::ImageLumaA16(deep), ChannelLayout::GrayA, SampleType::U16, 28),
        ];
        for (img, layout, sample, stride) in images {
            let samples = Samples { width: 7, height: 5, layout, sample, data: img.as_bytes() };
            for band_bytes in [1, stride * 2, stride * 9] {
                let png = png_in_bands(samples, Some(b"a profile".to_vec()), band_bytes).unwrap();
                let (got, icc) = read(png);
                assert_eq!(got, img, "{layout:?}, bands of {band_bytes} bytes");
                assert_eq!(icc.as_deref(), Some(b"a profile".as_slice()));
            }
            assert_eq!(read(png_by_rows(samples, Some(vec![])).unwrap()), (img.clone(), None), "an empty profile is left out");
        }
    }

    /// Bands of any number of rows make the same picture as the samples in one buffer. An image whose
    /// bands stop early, and one whose reading fails, give an error.
    #[test]
    fn bands_handed_over_one_by_one_make_the_image() {
        let img = image::RgbImage::from_fn(7, 5, |x, y| image::Rgb([(x * 31) as u8, (y * 47) as u8, (x * y * 9) as u8]));
        let rows = Rows { width: 7, height: 5, layout: ChannelLayout::Rgb, sample: SampleType::U8 };
        let written = |bands: &[std::ops::Range<usize>]| {
            png_from_bands::<CodecError>(rows, Some(b"a profile".to_vec()), |push| {
                bands.iter().try_for_each(|band| {
                    let data = img.as_raw()[band.start * 21..band.end * 21].to_vec();
                    push(&Image::from_raw(7, band.len() as u32, ChannelLayout::Rgb, SampleType::U8, data)?)
                })
            })
        };
        let png = written(&[0..1, 1..4, 4..5]).unwrap();
        assert_eq!(png.bytes(), png.0.concat().len() as u64);
        assert_eq!(read(png), (DynamicImage::ImageRgb8(img.clone()), Some(b"a profile".to_vec())));
        assert!(written(&[0..1, 1..4]).is_err(), "a row is missing");
        let failed = png_from_bands(rows, None, |_| Err(CodecError::InvalidImage("damaged".into()))).err();
        assert!(matches!(failed, Some(CodecError::InvalidImage(why)) if why == "damaged"));
    }

    #[test]
    fn bands_must_match_the_declared_layout_and_sample_type() {
        let rows = Rows { width: 4, height: 2, layout: ChannelLayout::Rgb, sample: SampleType::U8 };
        let wrong_layout = Image::from_u8(4, 2, ChannelLayout::Gray, vec![0; 8]).unwrap();
        let wrong_sample = Image::from_u16(4, 2, ChannelLayout::Rgb, &[0; 24]).unwrap();
        for band in [wrong_layout, wrong_sample] {
            assert!(matches!(png_from_bands::<CodecError>(rows, None, |push| push(&band)), Err(CodecError::InvalidImage(_))));
        }
    }

    #[test]
    fn both_row_writers_refuse_unsupported_samples() {
        for (layout, sample) in [(ChannelLayout::Cmyk, SampleType::U8), (ChannelLayout::Rgb, SampleType::F32)] {
            let rows = Rows { width: 1, height: 1, layout, sample };
            let samples = Samples { width: 1, height: 1, layout, sample, data: &[0; 12] };
            let bands = png_from_bands::<CodecError>(rows, None, |_| panic!("the declaration was accepted"));
            for result in [png_by_rows(samples, None), bands] {
                assert!(matches!(result, Err(CodecError::Unsupported { format: Format::Png, .. })));
            }
        }
    }

    /// Without the memory for a band of rows, a part or the file, there is an error.
    #[test]
    fn a_png_without_the_memory_for_it_is_an_error() {
        use crate::cmyk::with_image_room;
        let samples = Samples { width: 4, height: 2, layout: ChannelLayout::Rgb, sample: SampleType::U8, data: &[9; 24] };
        let refused = |result: Result<(), CodecError>| result.unwrap_err().to_string().contains(NO_MEMORY);
        assert!(refused(with_image_room(23, || png_by_rows(samples, None)).map(drop)), "the rows");
        assert!(refused(with_image_room(PART_BYTES - 1, || png_by_rows(samples, None)).map(drop)), "a part");
        let png = with_image_room(PART_BYTES, || png_by_rows(samples, None)).unwrap();
        assert!(refused(with_image_room(HEADER, || png.into_file(None)).map(drop)), "the file");
    }

    /// Bytes past the last row are left out. An image without pixels, with a row missing its last
    /// byte, or with samples a PNG can't hold gives an error.
    #[test]
    fn samples_that_do_not_fill_the_image_are_an_error() {
        let data = [9; 25];
        let samples = Samples { width: 4, height: 2, layout: ChannelLayout::Rgb, sample: SampleType::U8, data: &data };
        assert_eq!(read(png_by_rows(samples, None).unwrap()).0.as_bytes(), &data[..24]);
        assert!(png_by_rows(Samples { data: &data[..23], ..samples }, None).is_err());
        assert!(png_by_rows(Samples { width: 0, ..samples }, None).is_err());
        assert!(png_by_rows(Samples { height: 0, ..samples }, None).is_err());
        let float = Samples { width: 1, height: 1, sample: SampleType::F32, ..samples };
        assert!(png_by_rows(float, None).is_err());
        let inks = Samples { width: 1, height: 1, layout: ChannelLayout::Cmyk, ..samples };
        assert!(png_by_rows(inks, None).is_err());
    }
}
