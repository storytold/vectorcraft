//! PNG, JPEG and GIF files that end before their picture does. An image of these formats keeps its
//! file's own bytes, read only as far as the size, so opening it does not find what is missing.

use craft_image_codecs::jpeg_sef;
use vectorcraft_doc::ppi::png_chunks;

/// The [`super::load::RasterImage::note`] of a PNG file without its last chunk (`IEND`).
pub(super) const PNG: &str = "this PNG file ends early: part of its picture may be missing";
/// The [`super::load::RasterImage::note`] of a JPEG file without its end marker.
pub(super) const JPEG: &str = "this JPEG file ends early: part of its picture may be missing";
/// The [`super::load::RasterImage::note`] of a GIF file that ends in its first frame, or before it.
pub(super) const GIF: &str = "this GIF file ends early: part of its picture may be missing";

/// The note of the PNG, JPEG or GIF file `bytes` that ends before its picture does. `None` for a whole
/// file and for a file of another format.
pub(super) fn note(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (!png_chunks(bytes).any(|(ty, _)| ty == b"IEND")).then_some(PNG)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        // The trailer some phones write in place of the end marker leaves the picture whole.
        (!jpeg_sef::reaches_eoi(&jpeg_sef::repair(bytes))).then_some(JPEG)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        gif_ends_early(bytes).unwrap_or(true).then_some(GIF)
    } else {
        None
    }
}

/// Does the GIF file `b` end before the data of its first frame, the one that is shown, does? `None`
/// when it ends inside another part before that.
fn gif_ends_early(b: &[u8]) -> Option<bool> {
    /// The bytes of the color table that the packed field `flags` describes.
    fn table(flags: u8) -> usize {
        if flags & 0x80 == 0 { 0 } else { 3 << ((flags & 7) + 1) }
    }
    /// The place after the data sub-blocks that start at `at`, which an empty one ends.
    fn after_blocks(b: &[u8], mut at: usize) -> Option<usize> {
        loop {
            let len = usize::from(*b.get(at)?);
            at += 1 + len;
            if len == 0 {
                return Some(at);
            }
        }
    }
    let mut at = 13 + table(*b.get(10)?);
    loop {
        match *b.get(at)? {
            // An extension: its label, then its data.
            0x21 => at = after_blocks(b, at + 2)?,
            // A frame: its box and flags, its color table, the first code size, then its data.
            0x2C => {
                let data = at + 10 + table(*b.get(at + 9)?) + 1;
                return Some(after_blocks(b, data).is_none());
            }
            // The end of a file without a frame, or a byte that starts no block, which decoders report.
            _ => return Some(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::load::raster_image;
    use super::*;
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};

    /// A 40 × 30 picture without flat areas, in `format`.
    fn picture(format: Format) -> Vec<u8> {
        let pixels = (0..40 * 30u32).flat_map(|i| [(i * 37 % 251) as u8, (i * 91 % 241) as u8, (i % 239) as u8]).collect();
        let image = Image::from_raw(40, 30, ChannelLayout::Rgb, SampleType::U8, pixels).unwrap();
        encode(&image, format, &EncodeOptions::default()).unwrap()
    }

    #[test]
    fn a_picture_file_that_ends_early_is_noted() {
        for (format, said) in [(Format::Png, PNG), (Format::Jpeg, JPEG), (Format::Gif, GIF)] {
            let whole = picture(format);
            assert_eq!(raster_image(&whole).unwrap().note, None, "{format:?}");
            let cut = raster_image(&whole[..whole.len() / 2]).unwrap();
            assert_eq!(cut.note.as_deref(), Some(said), "{format:?}");
            assert!(super::super::load::is_loss(said), "{format:?}");
        }
    }

    /// Bytes after the end of the picture, and a file whose last frame alone is cut, are no loss of
    /// the picture shown.
    #[test]
    fn what_follows_the_picture_does_not_count() {
        for format in [Format::Png, Format::Jpeg, Format::Gif] {
            let mut more = picture(format);
            more.extend([0; 40]);
            assert_eq!(note(&more), None, "{format:?}");
        }
        // A file of two frames, one pixel each: header, screen, then each frame's box, code size and data.
        let frame = [0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 1, 0];
        let head = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff";
        let loops = b"\x21\xff\x0bNETSCAPE2.0\x03\x01\0\0\0";
        let file = [&head[..], loops, &frame, &frame, &[0x3B]].concat();
        let first_end = head.len() + loops.len() + frame.len();
        assert_eq!([file.len(), file.len() - 4, first_end].map(|n| note(&file[..n])), [None; 3]);
        // In the first frame's data, its box, the extension before it, the color table and the screen.
        for n in [first_end - 1, first_end - 9, head.len() + 6, head.len(), head.len() - 1, 8] {
            assert_eq!(note(&file[..n]), Some(GIF), "{n} bytes");
        }
    }
}
