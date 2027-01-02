//! Image files that say which space their RGB numbers are in without an ICC profile.

use std::ops::Range;

use craft_image_codecs::{EXIF_COLOR_SPACE_SRGB, Format, exif_color_space};

use crate::decode::{jpeg_exif_blocks, png_blocks, webp_exif_blocks};

/// The space that an image file names for its RGB numbers ([`named_rgb_space`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedSpace {
    /// sRGB.
    Srgb,
    /// Another one, which the readers of the image don't convert from.
    Other,
}

/// The data of the `cICP` chunk of an sRGB PNG: the primaries of BT.709, the transfer function of sRGB,
/// RGB samples and their full range.
const SRGB_CODE_POINTS: [u8; 4] = [1, 13, 0, 1];

/// The number in the `gAMA` chunk of an sRGB PNG (<https://www.w3.org/TR/png-3/#sRGB-gAMA-cHRM>).
const SRGB_GAMMA: u32 = 45_455;

/// The numbers in the `cHRM` chunk of an sRGB PNG, from the same table: x and y of the white point, of
/// red, of green and of blue.
const SRGB_CHROMATICITIES: [u32; 8] = [31_270, 32_900, 64_000, 33_000, 30_000, 60_000, 15_000, 6_000];

/// The most that a number of these two chunks may differ from the one for sRGB. The chunks hold 100,000
/// times the value, so this is 0.001.
const TOLERANCE: u32 = 100;

/// The space that the PNG, JPEG, WebP, TIFF or BigTIFF file `bytes` names for its RGB numbers without an
/// ICC profile. `None` for a file that names none, and for one of another format. Reads the file's chunks,
/// segments or tags, and no pixels.
///
/// A PNG names it in a chunk before its pixels: `cICP`, or else `sRGB`, or else `gAMA` and `cHRM`
/// (<https://www.w3.org/TR/png-3/#4Concepts.ColourSpaces>). These two name sRGB when they hold its gamma
/// and its chromaticities, and nothing with other numbers or beside an `iCCP` chunk. A `cICP` chunk counts
/// as missing when it is invalid, and when its code for the primaries or the transfer function is
/// unspecified or reserved in ITU-T H.273. So does a chunk with a wrong checksum. The `eXIf` chunk is not
/// read.
///
/// The function looks for an ICC profile only in a PNG with `gAMA` and `cHRM` chunks. A caller that has to
/// know whether the file embeds one checks that itself.
///
/// The other files name sRGB with a ColorSpace tag of 1 in their EXIF data, which is the first EXIF block
/// of a JPEG or a WebP, and the Exif directory of the image a TIFF is shown as. Another value, such as
/// 0xFFFF for a space that is not calibrated, and damaged data name nothing.
pub fn named_rgb_space(bytes: &[u8]) -> Option<NamedSpace> {
    let in_block = |block: Range<usize>| exif_color_space(bytes.get(block)?);
    let color_space = match craft_image_codecs::detect(bytes)? {
        Format::Png => return png_rgb_space(bytes),
        Format::Jpeg => jpeg_exif_blocks(bytes).next().and_then(in_block),
        Format::WebP => webp_exif_blocks(bytes).next().and_then(in_block),
        Format::Tiff => crate::cmyk::tiff_exif_color_space(bytes),
        _ => None,
    };
    (color_space == Some(EXIF_COLOR_SPACE_SRGB)).then_some(NamedSpace::Srgb)
}

/// Whether `png` has an `iCCP` chunk with a valid checksum before its pixels.
pub fn png_embeds_profile(png: &[u8]) -> bool {
    png_blocks(png, b"iCCP", b"IDAT").next().is_some()
}

/// [`named_rgb_space`] for the PNG `png`.
fn png_rgb_space(png: &[u8]) -> Option<NamedSpace> {
    let chunk = |name: &[u8; 4]| png.get(png_blocks(png, name, b"IDAT").next()?);
    match chunk(b"cICP") {
        Some(code_points) if code_points == SRGB_CODE_POINTS => return Some(NamedSpace::Srgb),
        // The codes that H.273 assigns to primaries and to transfer functions. 2 leaves them unspecified,
        // and the others are reserved.
        Some([1 | 4..=12 | 22, 1 | 4..=18, 0, 0 | 1]) => return Some(NamedSpace::Other),
        _ => {}
    }
    if chunk(b"sRGB").is_some_and(|data| data.len() == 1) {
        return Some(NamedSpace::Srgb);
    }
    let near = |value, srgb| u32::from_be_bytes(value).abs_diff(srgb) <= TOLERANCE;
    let gamma = chunk(b"gAMA")?.try_into().ok()?;
    let chromaticities = chunk(b"cHRM").filter(|data| data.len() == 32)?.as_chunks::<4>().0;
    (near(gamma, SRGB_GAMMA)
        && chromaticities.iter().copied().zip(SRGB_CHROMATICITIES).all(|(value, srgb)| near(value, srgb))
        && !png_embeds_profile(png))
    .then_some(NamedSpace::Srgb)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRGB: Option<NamedSpace> = Some(NamedSpace::Srgb);

    /// The ColorSpace tag of an Exif directory.
    const COLOR_SPACE: u64 = 40_961;

    /// The field types of TIFF entries.
    const BYTE: u64 = 1;
    const SHORT: u64 = 3;
    const LONG: u64 = 4;
    const IFD: u64 = 13;
    const LONG8: u64 = 16;
    const IFD8: u64 = 18;

    /// The head of a PNG of one RGB pixel, and `chunks`, each with its type and data.
    fn png(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        png_with_bad_crc(chunks, None)
    }

    /// [`png`] with a wrong checksum after each chunk of the type `bad_chunk`.
    fn png_with_bad_crc(chunks: &[(&[u8; 4], Vec<u8>)], bad_chunk: Option<&[u8; 4]>) -> Vec<u8> {
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        let header = (b"IHDR", vec![0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
        for (kind, data) in std::iter::once(&header).chain(chunks) {
            file.extend((data.len() as u32).to_be_bytes());
            file.extend(*kind);
            file.extend(data);
            let crc = crate::ppi::crc32(&[*kind, data]) ^ u32::from(Some(*kind) == bad_chunk);
            file.extend(crc.to_be_bytes());
        }
        file
    }

    /// A TIFF, or a BigTIFF when `big`, with the low byte of its numbers first when `little`. It has an
    /// image without pixels for each of `images`: its NewSubfileType, and the one entry of its Exif
    /// directory, which is a tag, a field type, a count and a value. The entry that points to that
    /// directory has the field type `pointer_type`.
    fn tiff(images: &[(u64, [u64; 4])], little: bool, big: bool, pointer_type: u64) -> Vec<u8> {
        let number = |value: u64, len: usize| if little { value.to_le_bytes()[..len].to_vec() } else { value.to_be_bytes()[8 - len..].to_vec() };
        let (count_len, word) = if big { (8, 8) } else { (2, 4) };
        // The value is at the start of its word.
        let entry = |[tag, ty, count, value]: [u64; 4]| {
            let size = match ty {
                BYTE => 1,
                SHORT => 2,
                LONG8 | IFD8 => 8,
                _ => 4,
            };
            [number(tag, 2), number(ty, 2), number(count, word), number(value, size), vec![0; word - size]].concat()
        };
        let long = |tag, value| entry([tag, LONG, 1, value]);
        let directory = |entries: &[Vec<u8>], next| [number(entries.len() as u64, count_len), entries.concat(), number(next, word)].concat();
        let size = |entries: usize| (count_len + entries * (4 + 2 * word) + word) as u64;
        let mut file = if little { b"II".to_vec() } else { b"MM".to_vec() };
        file.extend(if big { [number(43, 2), number(8, 2), number(0, 2), number(16, 8)].concat() } else { [number(42, 2), number(8, 4)].concat() });
        for (i, &(kind, color_space)) in images.iter().enumerate() {
            let exif = file.len() as u64 + size(4);
            let next = if i + 1 < images.len() { exif + size(1) } else { 0 };
            file.extend(directory(&[long(254, kind), long(256, 1), long(257, 1), entry([34_665, pointer_type, 1, exif])], next));
            file.extend(directory(&[entry(color_space)], 0));
        }
        file
    }

    /// The segments of a JPEG before its scan, with `blocks` as EXIF data.
    fn jpeg(blocks: &[&[u8]]) -> Vec<u8> {
        let mut file = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0".to_vec();
        for &block in blocks {
            let data = [&b"Exif\0\0"[..], block].concat();
            file.extend([0xff, 0xe1]);
            file.extend((data.len() as u16 + 2).to_be_bytes());
            file.extend(data);
        }
        file.extend([0xff, 0xda]);
        file
    }

    /// The chunks of a WebP, with `blocks` as EXIF data after an image without pixels.
    fn webp(blocks: &[&[u8]]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        for (kind, data) in std::iter::once((b"VP8L", &b"\x2f"[..])).chain(blocks.iter().map(|block| (b"EXIF", *block))) {
            body.extend(kind);
            body.extend((data.len() as u32).to_le_bytes());
            body.extend(data);
            body.resize(body.len().next_multiple_of(2), 0);
        }
        [&b"RIFF"[..], &(body.len() as u32).to_le_bytes(), &body].concat()
    }

    /// A `cICP` chunk names a space before an `sRGB` chunk does. Gamma and chromaticities name sRGB
    /// together, with its numbers, in a PNG without a profile.
    #[test]
    fn a_png_names_its_space_in_one_chunk_or_with_the_gamma_and_chromaticities_of_srgb() {
        let other = Some(NamedSpace::Other);
        let numbers = |values: &[u32]| values.iter().flat_map(|v| v.to_be_bytes()).collect::<Vec<u8>>();
        let gamma = |value| (b"gAMA", numbers(&[value]));
        let chromaticities = |green_x, blue_y| (b"cHRM", numbers(&[31_270, 32_900, 64_000, 33_000, green_x, 60_000, 15_000, blue_y]));
        let code_points = |primaries, full_range| (b"cICP", vec![primaries, 13, 0, full_range]);
        let (g, c) = (gamma(45_455), chromaticities(30_000, 6_000));
        let rounded = (b"cHRM", numbers(&[31_269, 32_899, 63_999, 33_001, 30_000, 60_000, 15_000, 5_999]));
        let (srgb, profile, pixels) = ((b"sRGB", vec![0]), (b"iCCP", b"name\0\0damaged".to_vec()), (b"IDAT", vec![]));
        for (what, chunks, named) in [
            ("nothing", vec![], None),
            ("sRGB", vec![srgb.clone()], SRGB),
            ("sRGB without an intent", vec![(b"sRGB", vec![])], None),
            ("sRGB with two bytes", vec![(b"sRGB", vec![0, 0])], None),
            ("sRGB beside another gamma", vec![gamma(100_000), srgb.clone()], SRGB),
            ("sRGB beside a profile", vec![profile.clone(), srgb.clone()], SRGB),
            ("sRGB after the pixels", vec![pixels.clone(), srgb.clone()], None),
            ("the code points of sRGB", vec![code_points(1, 1)], SRGB),
            ("the code points of Display P3", vec![code_points(12, 1)], other),
            ("samples without the full range", vec![code_points(1, 0)], other),
            ("code points before sRGB", vec![code_points(12, 1), srgb.clone()], other),
            ("unspecified primaries", vec![code_points(2, 1)], None),
            ("unspecified primaries beside sRGB", vec![code_points(2, 1), srgb.clone()], SRGB),
            ("unspecified transfer beside sRGB", vec![(b"cICP", vec![1, 2, 0, 1]), srgb.clone()], SRGB),
            ("three code points beside sRGB", vec![(b"cICP", vec![9, 16, 0]), srgb.clone()], SRGB),
            ("nonzero matrix coefficients beside sRGB", vec![(b"cICP", vec![9, 16, 9, 1]), srgb.clone()], SRGB),
            ("invalid range beside sRGB", vec![code_points(9, 2), srgb.clone()], SRGB),
            ("code points after sRGB", vec![srgb, code_points(12, 1)], other),
            ("the numbers of sRGB", vec![g.clone(), c.clone()], SRGB),
            ("in the other order", vec![c.clone(), g.clone()], SRGB),
            ("rounded another way", vec![gamma(45_454), rounded], SRGB),
            ("gamma at the limit", vec![gamma(45_555), c.clone()], SRGB),
            ("gamma past the limit", vec![gamma(45_556), c.clone()], None),
            ("chromaticity at the limit", vec![g.clone(), chromaticities(30_100, 6_000)], SRGB),
            ("chromaticity past the limit", vec![g.clone(), chromaticities(30_101, 6_000)], None),
            ("no chromaticities", vec![g.clone()], None),
            ("no gamma", vec![c.clone()], None),
            ("beside a profile", vec![profile, g.clone(), c.clone()], None),
            ("chromaticities after the pixels", vec![g.clone(), pixels, c.clone()], None),
            ("a linear gamma", vec![gamma(100_000), c.clone()], None),
            ("another gamma before the sRGB gamma", vec![gamma(100_000), g.clone(), c.clone()], None),
            ("a gamma of 1.8", vec![gamma(55_556), c.clone()], None),
            ("another green", vec![g.clone(), chromaticities(29_000, 6_000)], None),
            ("another blue", vec![g.clone(), chromaticities(30_000, 7_000)], None),
            ("a number too few", vec![g.clone(), (b"cHRM", c.1[4..].to_vec())], None),
            ("a byte too many", vec![(b"gAMA", [&g.1[..], &[0]].concat()), c.clone()], None),
            ("EXIF data", vec![(b"eXIf", tiff(&[(0, [COLOR_SPACE, SHORT, 1, 1])], true, false, LONG))], None),
        ] {
            assert_eq!(named_rgb_space(&png(&chunks)), named, "{what}");
        }
        // A file that ends before the last checksum does.
        let whole = png(&[g, c]);
        for len in [whole.len() - 1, whole.len() - 5, whole.len() - 30, 40, 8] {
            assert_eq!(named_rgb_space(&whole[..len]), None, "cut to {len} bytes");
        }
    }

    /// A `cICP` chunk with a code that H.273 reserves counts as missing, so the `sRGB` chunk beside it names
    /// the space. One with an assigned code names another space.
    #[test]
    fn a_cicp_chunk_with_a_reserved_code_counts_as_missing() {
        let (other, srgb) = (Some(NamedSpace::Other), SRGB);
        for (primaries, transfer, named) in [
            (0, 13, srgb),
            (3, 13, srgb),
            (4, 13, other),
            (12, 13, other),
            (13, 13, srgb),
            (21, 13, srgb),
            (22, 13, other),
            (23, 13, srgb),
            (1, 0, srgb),
            (1, 3, srgb),
            (1, 4, other),
            (1, 18, other),
            (1, 19, srgb),
            (1, 255, srgb),
        ] {
            let file = png(&[(b"cICP", vec![primaries, transfer, 0, 1]), (b"sRGB", vec![0])]);
            assert_eq!(named_rgb_space(&file), named, "primaries {primaries}, transfer function {transfer}");
        }
    }

    /// A chunk with a wrong checksum neither names a space nor keeps another chunk from naming one.
    #[test]
    fn png_color_chunks_with_a_wrong_checksum_count_as_missing() {
        let srgb = (b"sRGB", vec![0]);
        let p3 = (b"cICP", vec![12, 13, 0, 1]);
        let gamma = (b"gAMA", SRGB_GAMMA.to_be_bytes().to_vec());
        let chromaticities = (b"cHRM", SRGB_CHROMATICITIES.into_iter().flat_map(u32::to_be_bytes).collect::<Vec<_>>());
        let profile = (b"iCCP", b"name\0\0damaged".to_vec());
        for (bad_chunk, chunks, named) in [
            (b"sRGB", vec![srgb.clone()], None),
            (b"cICP", vec![p3, srgb], SRGB),
            (b"gAMA", vec![gamma.clone(), chromaticities.clone()], None),
            (b"cHRM", vec![gamma.clone(), chromaticities.clone()], None),
            (b"iCCP", vec![profile, gamma, chromaticities], SRGB),
        ] {
            assert_eq!(named_rgb_space(&png_with_bad_crc(&chunks, Some(bad_chunk))), named, "{}", bad_chunk.escape_ascii());
        }
    }

    /// A file of each format with an Exif directory that has `entry`, and the last `cut` bytes of the
    /// EXIF data left out ([`tiff`]).
    fn exif_files(entry: [u64; 4], pointer_type: u64, little: bool, cut: usize) -> [(&'static str, Vec<u8>); 4] {
        let [block, big] = [false, true].map(|big| {
            let mut file = tiff(&[(0, entry)], little, big, pointer_type);
            file.truncate(file.len() - cut);
            file
        });
        [("JPEG", jpeg(&[&block])), ("WebP", webp(&[&block])), ("TIFF", block), ("BigTIFF", big)]
    }

    /// EXIF data names sRGB with the ColorSpace 1 in every format that has it. Another value, another tag
    /// and damaged data name nothing.
    #[test]
    fn exif_data_names_srgb_with_its_color_space() {
        for little in [true, false] {
            for (what, entry, pointer_type, cut, named) in [
                ("sRGB", [COLOR_SPACE, SHORT, 1, 1], LONG, 0, SRGB),
                ("sRGB as a LONG", [COLOR_SPACE, LONG, 1, 1], LONG, 0, SRGB),
                ("not calibrated", [COLOR_SPACE, SHORT, 1, 0xffff], LONG, 0, None),
                ("a value without a meaning", [COLOR_SPACE, SHORT, 1, 2], LONG, 0, None),
                ("another tag", [COLOR_SPACE + 1, SHORT, 1, 1], LONG, 0, None),
                ("two values", [COLOR_SPACE, SHORT, 2, 1], LONG, 0, None),
                ("no value", [COLOR_SPACE, SHORT, 0, 1], LONG, 0, None),
                ("a byte", [COLOR_SPACE, BYTE, 1, 1], LONG, 0, None),
                ("the offset of a directory", [COLOR_SPACE, IFD, 1, 1], LONG, 0, None),
                ("without the end of the Exif directory", [COLOR_SPACE, SHORT, 1, 1], LONG, 12, None),
                ("an Exif pointer of type IFD", [COLOR_SPACE, SHORT, 1, 1], IFD, 0, SRGB),
                ("an Exif pointer of type SHORT", [COLOR_SPACE, SHORT, 1, 1], SHORT, 0, None),
            ] {
                for (format, file) in exif_files(entry, pointer_type, little, cut) {
                    assert_eq!(named_rgb_space(&file), named, "{format}, little-endian: {little}, {what}");
                }
            }
        }
    }

    /// A JPEG or WebP with an incomplete EXIF segment or chunk names no space.
    #[test]
    fn exif_data_in_an_incomplete_segment_or_chunk_names_no_space() {
        let block = tiff(&[(0, [COLOR_SPACE, SHORT, 1, 1])], true, false, LONG);
        let mut jpeg = jpeg(&[&block]);
        assert_eq!(named_rgb_space(&jpeg), SRGB);
        assert_eq!(named_rgb_space(&jpeg[..jpeg.len() - 3]), None, "truncated APP1");
        jpeg[22..24].copy_from_slice(&1u16.to_be_bytes());
        assert_eq!(named_rgb_space(&jpeg), None, "APP1 length of one");

        let mut webp = webp(&[&block]);
        assert_eq!(named_rgb_space(&webp), SRGB);
        let shortened = (webp.len() - 9) as u32;
        webp[4..8].copy_from_slice(&shortened.to_le_bytes());
        assert_eq!(named_rgb_space(&webp), None, "RIFF ends inside EXIF");
    }

    /// A BigTIFF can point to its Exif directory with eight bytes.
    #[test]
    fn bigtiff_reads_eight_byte_exif_pointers() {
        for little in [true, false] {
            for pointer_type in [LONG8, IFD8] {
                let file = tiff(&[(0, [COLOR_SPACE, SHORT, 1, 1])], little, true, pointer_type);
                assert_eq!(named_rgb_space(&file), SRGB, "type: {pointer_type}, little-endian: {little}");
            }
        }
    }

    /// Only a BigTIFF has values of the type LONG8.
    #[test]
    fn classic_tiff_rejects_a_long8_exif_pointer() {
        for little in [true, false] {
            let mut file = tiff(&[(0, [COLOR_SPACE, SHORT, 1, 1])], little, false, LONG);
            // The fourth entry points to the Exif directory. It gets the type LONG8 and points to an
            // eight-byte offset before that directory.
            let offset = file[54..58].try_into().unwrap();
            let offset = if little { u32::from_le_bytes(offset) } else { u32::from_be_bytes(offset) };
            let exif = u64::from(offset) + 8;
            let field_type = if little { (LONG8 as u16).to_le_bytes() } else { (LONG8 as u16).to_be_bytes() };
            file[48..50].copy_from_slice(&field_type);
            let value = if little { exif.to_le_bytes() } else { exif.to_be_bytes() };
            let at = offset as usize;
            drop(file.splice(at..at, value));
            assert_eq!(named_rgb_space(&file), None, "little-endian: {little}");
        }
    }

    /// The first EXIF block of a JPEG or a WebP counts, and the Exif directory of the image that a TIFF is
    /// shown as, which is not a reduced copy of it.
    #[test]
    fn the_exif_data_of_the_image_that_shows_counts() {
        let entry = |value| [COLOR_SPACE, SHORT, 1, value];
        for (first, second) in [(1, 0xffff), (0xffff, 1)] {
            let named = |value: u64| (value == 1).then_some(NamedSpace::Srgb);
            let (a, b) = (tiff(&[(0, entry(first))], true, false, LONG), tiff(&[(0, entry(second))], true, false, LONG));
            assert_eq!(named_rgb_space(&jpeg(&[&a, &b])), named(first), "JPEG: {first}, {second}");
            assert_eq!(named_rgb_space(&webp(&[&a, &b])), named(first), "WebP: {first}, {second}");
            for big in [false, true] {
                let file = tiff(&[(1, entry(first)), (0, entry(second))], true, big, LONG);
                assert_eq!(named_rgb_space(&file), named(second), "TIFF after a reduced copy: {first}, {second}, big: {big}");
            }
        }
    }
}
