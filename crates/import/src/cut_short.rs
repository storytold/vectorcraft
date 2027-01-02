//! PNG, JPEG, GIF and WebP files that end before their picture does. An image of these formats keeps its
//! file's own bytes, read only as far as the size, so opening it does not find what is missing.

use craft_image_codecs::jpeg_sef;
use vectorcraft_doc::ppi::png_chunks;

/// The [`super::load::RasterImage::note`] of a PNG file without its last chunk (`IEND`).
pub(super) const PNG: &str = "this PNG file ends early: part of its picture may be missing";
/// The [`super::load::RasterImage::note`] of a JPEG file without its end marker.
pub(super) const JPEG: &str = "this JPEG file ends early: part of its picture may be missing";
/// The [`super::load::RasterImage::note`] of a GIF file that ends in its first frame, or before it.
pub(super) const GIF: &str = "this GIF file ends early: part of its picture may be missing";
/// The [`super::load::RasterImage::note`] of a WebP file that ends in its picture or its first frame, or
/// before it.
pub(super) const WEBP: &str = "this WebP file ends early: part of its picture may be missing";

/// The note of the PNG, JPEG, GIF or WebP file `bytes` that ends before its picture does. `None` for a whole
/// file and for a file of another format.
pub(super) fn note(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (!png_chunks(bytes).any(|(ty, _)| ty == b"IEND")).then_some(PNG)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        // The trailer some phones write in place of the end marker leaves the picture whole.
        (!jpeg_sef::reaches_eoi(&jpeg_sef::repair(bytes))).then_some(JPEG)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        gif_ends_early(bytes).unwrap_or(true).then_some(GIF)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        webp_ends_early(bytes).unwrap_or(true).then_some(WEBP)
    } else {
        None
    }
}

/// Does the WebP file `b` end before the data of its picture, or of its first frame, does? `None` when it
/// ends before that part starts. The chunks are those of
/// <https://developers.google.com/speed/webp/docs/riff_container>. After a first chunk `VP8X` the decoder
/// reads the chunks that start in the next `size - 12` bytes, where `size` is the one in the file's
/// header. A picture that starts there is drawn whole when its data is there, and a later one is not drawn.
fn webp_ends_early(b: &[u8]) -> Option<bool> {
    let size = usize::try_from(u32::from_le_bytes(*b.get(4..)?.first_chunk()?)).ok()?;
    let mut limit = usize::MAX;
    // After `RIFF`, the size of the file and `WEBP`.
    let mut at = 12usize;
    loop {
        if at >= limit {
            return None;
        }
        let (name, rest) = b.get(at..)?.split_first_chunk::<4>()?;
        let len = usize::try_from(u32::from_le_bytes(*rest.first_chunk()?)).ok()?;
        let end = at.checked_add(8)?.checked_add(len)?;
        if matches!(name, b"VP8 " | b"VP8L" | b"ANMF") {
            return Some(end > b.len());
        }
        // A chunk of an odd length has a byte more, so that the next one starts at an even place.
        let next = end.checked_add(len % 2)?;
        if at == 12 && name == b"VP8X" {
            limit = next.saturating_add(size.saturating_sub(12));
        }
        at = next;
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
        for (format, said) in [(Format::Png, PNG), (Format::Jpeg, JPEG), (Format::Gif, GIF), (Format::WebP, WEBP)] {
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
        for format in [Format::Png, Format::Jpeg, Format::Gif, Format::WebP] {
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

    /// A WebP file is whole once the data of its picture, or of its first frame, is there.
    #[test]
    fn a_webp_file_counts_up_to_its_picture_or_first_frame() {
        let chunk = |name: &[u8; 4], data: &[u8]| {
            let size = u32::try_from(data.len()).unwrap().to_le_bytes();
            [&name[..], &size, data, &[0][..data.len() % 2]].concat()
        };
        for (before, picture) in [("ICCP", b"VP8 "), ("ALPH", b"VP8 "), ("ICCP", b"VP8L"), ("ANIM", b"ANMF")] {
            let head = [b"RIFF\0\0\0\0WEBP".to_vec(), chunk(b"VP8X", &[0; 10]), chunk(before.as_bytes().try_into().unwrap(), &[7; 5])].concat();
            // The data of the picture has an odd length, and the byte after it is not a part of the picture.
            let mut file = [head.clone(), chunk(picture, &[9; 21]), chunk(picture, &[9; 21]), chunk(b"EXIF", &[1; 9])].concat();
            let size = u32::try_from(file.len() - 8).unwrap().to_le_bytes();
            file[4..8].copy_from_slice(&size);
            let end = head.len() + 8 + 21;
            for n in [end, end + 1, end + 12, file.len() - 3, file.len()] {
                assert_eq!(note(&file[..n]), None, "{before} {n} bytes");
            }
            // In the picture's data, its size, its name, the chunk before it and the first chunk.
            for n in [end - 1, head.len() + 8, head.len() + 6, head.len() + 2, head.len(), head.len() - 1, 20, 12] {
                assert_eq!(note(&file[..n]), Some(WEBP), "{before} {n} bytes");
            }
            // The size in the header ends in the picture, and then before it. The `VP8X` chunk ends at 30, so
            // the decoder reads the chunks that start before `size + 18`.
            for (size, whole) in [(end - 1 - 8, None), (head.len() - 17, None), (head.len() - 18, Some(WEBP)), (0, Some(WEBP))] {
                file[4..8].copy_from_slice(&u32::try_from(size).unwrap().to_le_bytes());
                assert_eq!(note(&file), whole, "{before} size {size}");
                assert_eq!(note(&file[..end - 1]), Some(WEBP), "{before} size {size}");
            }
        }
        // A file of the picture alone is drawn whatever size its header gives.
        for picture in [b"VP8 ", b"VP8L"] {
            let file = [b"RIFF\0\0\0\0WEBP".to_vec(), chunk(picture, &[9; 21])].concat();
            let end = 12 + 8 + 21;
            assert_eq!((note(&file), note(&file[..end]), note(&file[..end - 1])), (None, None, Some(WEBP)));
        }
        // The ICCP chunk declares more bytes than the file holds.
        let huge = [&b"RIFF"[..], &52u32.to_le_bytes(), b"WEBPICCP", &[0xff; 4], &[0; 40]].concat();
        assert_eq!(note(&huge), Some(WEBP));
    }
}
