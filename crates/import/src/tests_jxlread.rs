//! JPEG XL images: alpha, the color conversion, the output profile and the boxes read.

use super::boxparts::MAX_ENTRIES;
use super::jxlread::{
    CONTAINER_TOO_LARGE, End, Feed, Part, PixelParts, TRUNCATED, ToSrgb, decode, oriented_resolution, output_profile, to_rgba, wide_header,
};
use super::load::RasterImage;
use vectorcraft_doc::source::Source;
use zune_core::bit_depth::BitDepth;
use zune_core::colorspace::ColorSpace;
use zune_core::options::EncoderOptions;

include!("../../engine/src/tests/support/cmd/fileio/tests_jxlread.rs");

/// All the parts of `file` within `max` bytes, one for each box, and whether a limit ended them.
fn parts(file: &[u8], max: u64) -> (Vec<Part>, bool) {
    let mut parts = PixelParts::new(Source::Borrowed(file), max);
    let found = std::iter::from_fn(|| parts.take_next(1, usize::MAX).unwrap()).collect();
    (found, parts.end() == Some(End::Limit))
}

#[test]
fn the_boxes_read_of_a_container_stay_within_the_input_allowance() {
    let f = container(&[0; 128]);
    let len = f.len() as u64;
    let ranges = |f: &[u8], max| {
        let (parts, limited) = parts(f, max);
        let ranges: Vec<_> = parts.into_iter().map(|part| (part.bytes.start, part.bytes.end)).collect();
        if limited { Err(ranges) } else { Ok(ranges) }
    };
    // The signature is the first 12 bytes, and the file type ends at 32.
    assert_eq!(ranges(&f, len - 21).unwrap_err(), [(0, 12)]);
    assert_eq!(ranges(&f, len - 20).unwrap(), [(0, 12), (32, len)]);
    // Boxes outside the codestream are skipped.
    let text = [&1008u32.to_be_bytes()[..], b"xml ", &[b' '; 1000]].concat();
    let level = b"\0\0\0\x09jxll\x0a";
    let between = [&f[..32], level, &text, &f[32..], &text].concat();
    let skipped = (level.len() + text.len()) as u64;
    assert_eq!(ranges(&between, len - 20).unwrap(), [(0, 12), (32 + skipped, len + skipped)]);
    // A box cut short goes on to the end of the file.
    assert_eq!(ranges(&f[..f.len() - 20], len).unwrap(), [(0, 12), (32, len - 20)]);
    assert_eq!(ranges(&f[32 + 8..], 1).unwrap(), [(0, 128)], "a bare codestream");
}

/// A box with a 64-bit size gets a 32-bit one for the decoder, or 0 when it is cut short and too large.
#[test]
fn a_box_with_a_64_bit_size_gets_a_header_of_eight_bytes() {
    let signature = &container(&[])[..12];
    let of = |size: u64| [signature, b"\0\0\0\x01jxlc", &size.to_be_bytes(), &[7; 20]].concat();
    for (size, short) in [(36, 28u32), (40, 32), (5 << 32, 0)] {
        let file = of(size);
        let header = [&short.to_be_bytes()[..], b"jxlc"].concat();
        let (parts, _) = parts(&file, file.len() as u64);
        let [first, second] = parts.as_slice() else { panic!("{parts:?}") };
        assert_eq!((first.header.as_slice(), first.bytes.clone()), (&[][..], 0..12), "{size}");
        assert_eq!((&second.header, second.bytes.clone()), (&header, 28..48), "{size}");
    }
    // A whole box that needs 64 bits keeps them.
    assert_eq!(wide_header(*b"jxlc", (1 << 32) + 7, false), b"\xff\xff\xff\xffjxlc");
    assert_eq!(wide_header(*b"jxlc", (1 << 32) + 8, false), b"\0\0\0\x01jxlc\0\0\0\x01\0\0\0\x08");
}

/// The header given for a box with a 64-bit size isn't split where a read ends, and isn't counted.
#[test]
fn the_header_of_a_wide_box_reaches_the_decoder_whole() {
    let file = [&container(&[])[..12], b"\0\0\0\x01jxlp", &28u64.to_be_bytes(), &[7; 12]].concat();
    let mut given = vec![];
    // The read ends 4 bytes after the first part.
    Feed::new(Source::Borrowed(&file), file.len() as u64)
        .feed(16, |bytes| {
            given.push(bytes.to_vec());
            Ok(bytes.len())
        })
        .unwrap();
    assert_eq!(given, [file[..12].to_vec(), [&wide_header(*b"jxlp", 28, false)[..], &file[28..32]].concat()]);
}

/// Boxes without image data are passed up to a limit, wherever they are. Boxes with some don't count.
#[test]
fn a_container_is_read_up_to_a_number_of_boxes_without_image_data() {
    let signature = &container(&[])[..12];
    let full = b"\0\0\0\x0djxlp\0\0\0\0x";
    let wide = b"\0\0\0\x01jxlp\0\0\0\0\0\0\0\x15\0\0\0\0x";
    let image_only = [signature, &full.repeat(MAX_ENTRIES + 1), &wide.repeat(MAX_ENTRIES + 1)].concat();
    let (found, limited) = parts(&image_only, u64::MAX);
    assert_eq!((found.len(), limited), (1 + 2 * (MAX_ENTRIES + 1), false));

    // A box of another type is left out, and an empty one of the codestream is given to the decoder.
    let kinds: [(&[u8], usize); _] = [(b"\0\0\0\x08free", 0), (b"\0\0\0\x08jxlc", MAX_ENTRIES), (b"\0\0\0\x0cjxlp\0\0\0\0", MAX_ENTRIES)];
    for (empty, given) in kinds {
        let most = [signature, &empty.repeat(MAX_ENTRIES), full].concat();
        let (found, limited) = parts(&most, u64::MAX);
        assert_eq!((found.len(), limited), (2 + given, false), "{empty:?}");
        let more = [signature, &empty.repeat(MAX_ENTRIES + 1), full].concat();
        let (found, limited) = parts(&more, u64::MAX);
        assert_eq!((found.len(), limited), (1 + given, true), "{empty:?}");
    }
}

/// Boxes beside each other are read together up to the bytes asked for, so many small ones take few reads.
#[test]
fn codestream_boxes_beside_each_other_are_one_part() {
    let full = b"\0\0\0\x0djxlp\0\0\0\0x";
    let wide = b"\0\0\0\x01jxlp\0\0\0\0\0\0\0\x15\0\0\0\0x";
    let file = [&container(&[])[..12], &full.repeat(5), b"\0\0\0\x08free", full, wide, full].concat();
    let mut parts = PixelParts::new(Source::Borrowed(&file), file.len() as u64);
    let found: Vec<_> = std::iter::from_fn(|| parts.take_next(27, usize::MAX).unwrap()).map(|part| (part.bytes.start, part.bytes.end)).collect();
    // Three boxes of 13 bytes reach 27, and two are left before the box of another type at 77.
    assert_eq!(found, [(0, 12), (12, 51), (51, 77), (85, 98), (114, 119), (119, 132)]);
    assert_eq!(parts.end(), Some(End::File));
}

/// Small boxes on disk are read many at a time, their headers and their bytes together.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn wide_codestream_boxes_on_disk_share_reads_with_their_payloads() {
    use vectorcraft_doc::source::{HEAD, OpenFile};

    let count = 8192u32;
    let signature = &container(&[])[..12];
    let mut expected = signature.to_vec();
    let mut file = signature.to_vec();
    // The padding places every codestream box past the bytes held by OpenFile.
    file.extend((HEAD as u32).to_be_bytes());
    file.extend(b"free");
    file.resize(signature.len() + HEAD, 0);
    for i in 0..count {
        let index = i | if i + 1 == count { 1 << 31 } else { 0 };
        let payload = [i as u8];
        file.extend(b"\0\0\0\x08free");
        append_wide_partial_codestream(&mut file, index, &payload);
        append_partial_codestream(&mut expected, index, &payload);
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("parts.jxl");
    std::fs::write(&path, &file).unwrap();
    let open = OpenFile::open(&path).unwrap();
    let mut feed = Feed::new(Source::File(&open), open.len());
    let mut given = Vec::new();
    while given.len() < expected.len() {
        let before = given.len();
        feed.feed(usize::MAX, |bytes| {
            given.extend_from_slice(bytes);
            Ok(bytes.len())
        })
        .unwrap();
        assert!(given.len() > before);
    }
    assert_eq!(given, expected);
    let reads = feed.reads();
    assert!(reads > 0 && reads < count as usize / 32, "{reads} reads for {count} codestream boxes");
}

/// The decoder is asked whether it needs more before many boxes of another type are passed.
#[test]
fn a_read_stops_in_a_long_run_of_other_boxes() {
    let full = b"\0\0\0\x0djxlp\0\0\0\0x";
    let file = [&container(&[])[..12], full, &b"\0\0\0\x08free".repeat(MAX_ENTRIES), full].concat();
    let mut feed = Feed::new(Source::Borrowed(&file), file.len() as u64);
    let mut read = || {
        let mut given = Vec::<u8>::new();
        feed.feed(usize::MAX, |bytes| {
            given.extend(bytes);
            Ok(bytes.len())
        })
        .unwrap();
        given
    };
    assert_eq!(read(), file[..25]);
    assert_eq!(read(), full);
}

/// The boxes after the first frame don't keep it from opening, and those before it do.
#[test]
fn only_boxes_before_the_end_of_the_first_frame_can_be_too_many() {
    let bare = rgba8();
    let want = decode(&bare, 1 << 20).unwrap();
    let boxed = container(&bare);
    let free = b"\0\0\0\x08free".repeat(MAX_ENTRIES + 1);
    // Another codestream box after the limit is not reached.
    let after = [&boxed[..], &free, &boxed[32..]].concat();
    assert_eq!(decode(&after, 1 << 20).unwrap(), want);

    let before = [&boxed[..32], &free, &boxed[32..]].concat();
    assert_eq!(decode(&before, 1 << 20).unwrap_err(), CONTAINER_TOO_LARGE);
}

#[test]
fn the_box_limit_applies_after_the_decoder_initializes() {
    let (bare, _) = noise_codestream();
    let (first, last) = split_before_first_frame_ends(&bare);
    let want = decode(&bare, 1 << 24).unwrap();
    let mut prefix = container(&[]);
    prefix.truncate(12);
    append_partial_codestream(&mut prefix, 0, first);
    let mut suffix = Vec::new();
    append_partial_codestream(&mut suffix, 0x8000_0001, last);

    let free = b"\0\0\0\x08free".repeat(MAX_ENTRIES + 1);
    let at_limit = [&prefix[..], &free[..free.len() - 8], &suffix].concat();
    assert_eq!(decode(&at_limit, 1 << 24).unwrap(), want);

    let over_limit = [&prefix[..], &free, &suffix].concat();
    assert_eq!(decode(&over_limit, 1 << 24).unwrap_err(), CONTAINER_TOO_LARGE);
}

#[test]
fn more_than_the_box_limit_of_wide_codestream_parts_decode_as_the_bare_codestream() {
    let (bare, _) = noise_codestream();
    assert!(bare.len() > MAX_ENTRIES, "{} codestream bytes", bare.len());
    let mut file = container(&[]);
    file.truncate(32);
    for (i, byte) in bare.iter().enumerate() {
        let index = i as u32 | if i + 1 == bare.len() { 1 << 31 } else { 0 };
        append_wide_partial_codestream(&mut file, index, std::slice::from_ref(byte));
    }
    assert_eq!(decode(&file, 1 << 24).unwrap(), decode(&bare, 1 << 24).unwrap());
}

#[test]
fn damaged_box_headers_before_the_first_frame_ends_are_truncated() {
    let (bare, _) = noise_codestream();
    let (first, _) = split_before_first_frame_ends(&bare);
    let mut prefix = container(&[]);
    prefix.truncate(32);
    append_partial_codestream(&mut prefix, 0, first);

    let headers: [&[u8]; _] = [b"\0\0\0\x08jxl", b"\0\0\0\x01jxlp\0\0\0\0\0\0\0", b"\0\0\0\x07jxlp", b"\0\0\0\x01jxlp\0\0\0\0\0\0\0\x0f"];
    for header in headers {
        let file = [&prefix[..], header].concat();
        assert_eq!(decode(&file, 1 << 24).unwrap_err(), TRUNCATED, "{header:?}");
    }
}

/// The search for the resolution ends after as many boxes, with a note.
#[test]
fn the_exif_box_is_looked_for_in_a_limited_number_of_boxes() {
    let mut exif = b"\0\0\0\x4eExif\0\0\0\0II*\0\x08\0\0\0\x03\0".to_vec();
    for (tag, kind, value) in [(282u16, 5u16, 50u32), (283, 5, 58), (296, 3, 2)] {
        exif.extend(tag.to_le_bytes());
        exif.extend(kind.to_le_bytes());
        exif.extend(1u32.to_le_bytes());
        exif.extend(value.to_le_bytes());
    }
    exif.extend([0; 4]);
    exif.extend([144u32, 1, 72, 1].into_iter().flat_map(u32::to_le_bytes));
    assert_eq!(exif.len(), 0x4e);
    // The codestream box is the first of the boxes.
    let image = container(&rgba8());
    let note = Some(super::load::JXL_RESOLUTION_NOTE);
    for (others, want) in [(MAX_ENTRIES - 2, (Some((144.0, 72.0)), None)), (MAX_ENTRIES - 1, (None, note))] {
        let file = [&image[..12], &image[32..], &b"\0\0\0\x08free".repeat(others), &exif].concat();
        let opened = super::load::raster_image(&file).unwrap();
        assert_eq!((opened.ppi, opened.note.as_deref()), want, "{others}");
        assert_eq!(super::ppi::resolution(&file), want.0, "{others}");
    }
}

#[test]
fn two_partial_codestream_boxes_decode_as_the_bare_codestream() {
    let bare = rgba8();
    let (first, last) = bare.split_at(bare.len() / 2);
    let mut file = container(&[]);
    file.truncate(32);
    for (index, part) in [(0u32, first), (0x8000_0001, last)] {
        if index != 0 {
            file.extend(b"\0\0\0\x0bxml abc");
        }
        append_partial_codestream(&mut file, index, part);
    }
    assert_eq!(decode(&file, 1 << 20).unwrap(), decode(&bare, 1 << 20).unwrap());
}

fn append_partial_codestream(file: &mut Vec<u8>, index: u32, part: &[u8]) {
    file.extend((12 + part.len() as u32).to_be_bytes());
    file.extend(b"jxlp");
    file.extend(index.to_be_bytes());
    file.extend(part);
}

fn append_wide_partial_codestream(file: &mut Vec<u8>, index: u32, part: &[u8]) {
    file.extend(b"\0\0\0\x01jxlp");
    file.extend((20 + part.len() as u64).to_be_bytes());
    file.extend(index.to_be_bytes());
    file.extend(part);
}

/// The decoder is given the file piece by piece, and data after the first frame isn't read.
#[test]
fn an_image_reads_the_same_with_other_data_round_its_codestream() {
    let bare = jxl(3, 2, ColorSpace::RGBA, BitDepth::Eight, RGBA.as_flattened());
    let want = decode(&bare, 1 << 20).unwrap();
    assert_eq!(want.0.pixels().map(|p| p.0).collect::<Vec<_>>(), RGBA);
    let boxed = container(&bare);
    let text = [&20_008u32.to_be_bytes()[..], b"xml ", &[b' '; 20_000]].concat();
    for file in [[&bare[..], &[0; 20_000]].concat(), [&boxed[..32], &text, &boxed[32..], &text].concat()] {
        assert_eq!(decode(&file, 1 << 20).unwrap(), want);
    }
}

fn noise_codestream() -> (Vec<u8>, Vec<u8>) {
    let mut state = 1u32;
    let noise: Vec<u8> = (0..200 * 200 * 4)
        .map(|i| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            if i % 4 == 3 { 255 } else { state as u8 }
        })
        .collect();
    (jxl(200, 200, ColorSpace::RGBA, BitDepth::Eight, &noise), noise)
}

fn split_before_first_frame_ends(bare: &[u8]) -> (&[u8], &[u8]) {
    let (first, last) = bare.split_at(4096);
    let mut uninit = jxl_oxide::JxlImage::builder().build_uninit();
    assert_eq!(uninit.feed_bytes(first).unwrap(), first.len());
    let jxl_oxide::InitializeResult::Initialized(image) = uninit.try_init().unwrap() else {
        panic!("the first part must initialize the decoder");
    };
    assert_eq!(image.num_loaded_keyframes(), 0);
    (first, last)
}

#[test]
fn a_partial_codestream_header_can_cross_the_first_read_boundary() {
    let (bare, noise) = noise_codestream();
    let want = decode(&bare, 1 << 24).unwrap();
    assert_eq!(want.0.as_raw(), &noise);

    // The decoder isn't given the 20 bytes of the file type, so its first 4096 bytes end at 4116. The
    // second box starts 3 bytes before that with a 32-bit size, and 12 bytes before it with a 64-bit one.
    for (wide, at) in [(false, 4113), (true, 4104)] {
        let mut file = container(&[]);
        file.truncate(32);
        let (first, last) = bare.split_at(at - file.len() - 12);
        append_partial_codestream(&mut file, 0, first);
        assert_eq!(file.len(), at);
        if wide {
            append_wide_partial_codestream(&mut file, 0x8000_0001, last);
        } else {
            append_partial_codestream(&mut file, 0x8000_0001, last);
        }
        assert_eq!(decode(&file, 1 << 24).unwrap(), want, "a 64-bit size: {wide}");
    }
}

#[test]
fn a_cut_off_wide_box_decodes_only_with_a_complete_image() {
    let bare = rgba8();
    let mut file = container(&[]);
    file.truncate(32);
    file.extend(b"\0\0\0\x01jxlc");
    file.extend((1u64 << 40).to_be_bytes());
    file.extend(&bare);

    let (pixels, _, _) = decode(&file, 1 << 20).unwrap();
    assert_eq!(pixels.pixels().map(|p| p.0).collect::<Vec<_>>(), RGBA);

    file.truncate(file.len() - bare.len() / 2);
    assert_eq!(decode(&file, 1 << 20).unwrap_err(), TRUNCATED);
}

/// Of an EXIF block on disk only the resolution's tags and values are read, wherever they are in it.
#[test]
fn the_resolution_of_a_large_exif_block_is_read_by_itself() {
    use std::cell::Cell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{CancelToken, scope};
    use vectorcraft_doc::source::OpenFile;

    // One value of the resolution follows 8 MiB that the tags don't use.
    let far = 8u32 << 20;
    let mut tiff = [b"II*\0".as_slice(), &8u32.to_le_bytes(), &2u16.to_le_bytes()].concat();
    for (tag, kind, value) in [(282u16, 5u16, far), (296, 3, 2)] {
        tiff.extend([&tag.to_le_bytes()[..], &kind.to_le_bytes(), &1u32.to_le_bytes(), &value.to_le_bytes()].concat());
    }
    tiff.resize(far as usize, 0);
    tiff.extend([300u32.to_le_bytes(), 1u32.to_le_bytes()].concat());
    let file = |tiff: &[u8]| {
        let size = u32::try_from(tiff.len() + 12).unwrap().to_be_bytes();
        [&super::jxlread::CONTAINER[..], &size, b"Exif", &[0; 4], tiff].concat()
    };
    let (whole, cut) = (file(&tiff), file(&tiff[..tiff.len() - 1]));
    assert_eq!(super::ppi::jxl(Source::Borrowed(&whole)).unwrap().ppi, Some((300.0, 300.0)));
    // A value that ends past the block is none, also when the file goes on.
    assert_eq!(super::ppi::jxl(Source::Borrowed(&[&cut[..], &[0; 64]].concat())).unwrap().ppi, None);

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("exif.jxl");
    std::fs::write(&path, &whole).unwrap();
    let open = OpenFile::open(&path).unwrap();
    let read = Rc::new(Cell::new(0));
    let seen = Rc::clone(&read);
    let found = scope(&CancelToken::new(), Some(Rc::new(move |done, _, _| seen.set(done))), || super::ppi::jxl(Source::File(&open)));
    assert_eq!(found.unwrap().ppi, Some((300.0, 300.0)));
    // Progress is told once for each MiB that is read.
    assert_eq!(read.get(), 0, "bytes read");
}

#[test]
fn jxl_axis_exchanging_orientations_swap_resolution() {
    let ppi = Some((144.0, 72.0));
    for orientation in 1..=8 {
        let expected = if orientation >= 5 { Some((72.0, 144.0)) } else { ppi };
        assert_eq!(oriented_resolution(ppi, orientation), expected, "orientation {orientation}");
    }
    assert_eq!(oriented_resolution(None, 6), None);
}

/// Premultiplied colors are divided by their alpha before they are converted to sRGB: a linear
/// 0.25 at alpha 0.5 is a straight linear 0.5, which sRGB stores as 0.735 (188 of 255).
#[test]
fn associated_alpha_is_divided_out_before_the_color_conversion() {
    use jxl_oxide::{ColorEncodingWithProfile, EnumColourEncoding, NullCms, RenderingIntent};
    let srgb = EnumColourEncoding::srgb(RenderingIntent::Relative);
    let linear = EnumColourEncoding { tf: jxl_oxide::color::TransferFunction::Linear, ..srgb.clone() };
    let header = jxl_oxide::JxlImage::builder().read(&rgba8()[..]).unwrap();
    let m = &header.image_header().metadata;
    let to_srgb = ToSrgb::Transform(
        jxl_color::ColorTransform::new(
            &ColorEncodingWithProfile::new(linear),
            &ColorEncodingWithProfile::new(srgb),
            &m.opsin_inverse_matrix,
            &m.tone_mapping,
            &NullCms,
        )
        .unwrap(),
    );
    let mut colors = [vec![0.0; 2], vec![0.0; 2], vec![0.0; 2]];
    let mut out = [0u8; 8];
    for convert in [&to_srgb, &ToSrgb::Curve] {
        to_rgba(&[0.25, 0.25, 0.25, 0.5, 0.0, 0.0, 0.0, 0.0], 4, true, Some(convert), &mut colors, &mut out).unwrap();
        assert_eq!(out, [188, 188, 188, 128, 0, 0, 0, 0]);
        // Straight alpha is left as it is.
        to_rgba(&[0.25, 0.25, 0.25, 0.5, 1.0, 1.0, 1.0, 1.0], 4, false, Some(convert), &mut colors, &mut out).unwrap();
        assert_eq!(out, [137, 137, 137, 128, 255, 255, 255, 255]);
    }
    // Gray with another white point converts through three channels and comes back as gray.
    let gray_e = EnumColourEncoding {
        white_point: jxl_oxide::color::WhitePoint::E,
        tf: jxl_oxide::color::TransferFunction::Linear,
        ..EnumColourEncoding::gray_srgb(RenderingIntent::Relative)
    };
    let gray_srgb = ColorEncodingWithProfile::new(EnumColourEncoding::gray_srgb(RenderingIntent::Relative));
    let to_gray =
        jxl_color::ColorTransform::new(&ColorEncodingWithProfile::new(gray_e), &gray_srgb, &m.opsin_inverse_matrix, &m.tone_mapping, &NullCms)
            .unwrap();
    to_rgba(&[0.25, 0.5, 1.0, 1.0], 2, true, Some(&ToSrgb::Transform(to_gray)), &mut colors, &mut out).unwrap();
    assert_eq!(out, [188, 188, 188, 128, 255, 255, 255, 255]);
}

/// The profile of `encoding` with the tag `curve` renamed. jxl-color can't turn it into a JPEG XL color
/// space, so the decoder leaves the colors in it.
fn unnamed(encoding: &jxl_oxide::EnumColourEncoding, curve: &[u8; 4]) -> Vec<u8> {
    let mut icc = jxl_color::icc::colour_encoding_to_icc(encoding);
    let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for at in (0..count).map(|i| 132 + 12 * i) {
        if icc[at..at + 4] == curve[..] {
            icc[at..at + 4].copy_from_slice(b"xTRC");
        }
    }
    icc
}

/// The decoder's memory limit counts an embedded profile. One of 9 MiB opens in a large allowance,
/// and is refused in an allowance that its stored and decoded copies don't fit in.
#[test]
fn a_large_icc_profile_takes_its_memory_from_the_allowance() {
    use craft_jxl::{EncodeOptions, ImageRef, Layout, Metadata, Samples};
    let mut icc = unnamed(&jxl_oxide::EnumColourEncoding::srgb(jxl_oxide::RenderingIntent::Relative), b"rTRC");
    icc.resize(9 << 20, 0);
    let size = (icc.len() as u32).to_be_bytes();
    icc[..4].copy_from_slice(&size);
    let image = ImageRef { width: 3, height: 1, layout: Layout::Rgb, samples: Samples::U8(&[180, 40, 20, 10, 140, 60, 20, 80, 180]) };
    let options = EncodeOptions { lossless: true, ..EncodeOptions::default() };
    let file = craft_jxl::encode(&image, options, &Metadata { icc: Some(icc.clone()), ..Metadata::default() }).unwrap();
    let (pixels, profile, _) = decode(&file, 512 << 20).unwrap();
    assert_eq!(pixels.into_raw(), [180, 40, 20, 255, 10, 140, 60, 255, 20, 80, 180, 255]);
    let allocation_error = jxl_grid::AllocTracker::with_limit(0).alloc::<u8>(icc.len()).unwrap_err();
    assert!(profile == Some(icc), "the profile comes back whole");
    let refused = decode(&file, 16 << 20).unwrap_err();
    assert!(refused.ends_with(&allocation_error.to_string()), "{refused}");
}

/// Colors left in their embedded RGB profile keep it: the PNG they are stored in carries the
/// profile. Colors converted to sRGB, and a gray image's colors, which come back as RGB, are stored
/// without one.
#[test]
fn colors_left_in_their_icc_profile_keep_it() {
    use image::ImageDecoder as _;
    use jxl_oxide::{EnumColourEncoding, RenderingIntent};
    let srgb = EnumColourEncoding::srgb(RenderingIntent::Relative);
    let rgb = unnamed(&srgb, b"rTRC");
    assert_ne!(rgb, jxl_color::icc::colour_encoding_to_icc(&srgb), "a tag renamed");
    assert_eq!(output_profile(false, false, Some(&rgb)).unwrap(), Some(rgb.clone()));
    assert_eq!(output_profile(true, false, Some(&rgb)).unwrap(), None, "XYB-encoded colors become sRGB");
    assert_eq!(output_profile(false, false, Some(&jxl_color::icc::colour_encoding_to_icc(&srgb))).unwrap(), None, "converted to sRGB");
    let gray = unnamed(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative), b"kTRC");
    assert!(!jxl_oxide::ColorEncodingWithProfile::with_icc(&gray).unwrap().icc_profile().is_empty());
    assert_eq!(output_profile(false, true, Some(&gray)).unwrap_err(), "the JPEG XL file can't be read: unsupported grayscale ICC profile");
    assert_eq!(
        output_profile(false, true, Some(&jxl_color::icc::colour_encoding_to_icc(&EnumColourEncoding::gray_srgb(RenderingIntent::Relative))))
            .unwrap(),
        None
    );
    assert_eq!(output_profile(false, false, None).unwrap(), None);
    // A color image left in a profile that is not an RGB one can't be stored as RGB.
    let mut lab = rgb.clone();
    lab[16..20].copy_from_slice(b"Lab ");
    assert_eq!(output_profile(false, false, Some(&lab)).unwrap_err(), "the JPEG XL file can't be read: unsupported ICC profile color space");
    assert_eq!(output_profile(true, false, Some(&lab)).unwrap(), None, "XYB-encoded colors become sRGB");
    // The PNG carries the profile, the pixels and the resolution.
    let img = image::RgbaImage::from_raw(2, 1, vec![200, 100, 50, 255, 9, 9, 9, 0]).unwrap();
    for icc in [Some(rgb), None] {
        let RasterImage { blob, width, height, .. } = super::load::as_png(img.clone(), icc.clone(), Some((144.0, 144.0))).unwrap();
        assert_eq!((width, height), (2, 1));
        let mut png = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&blob.bytes[..])).unwrap();
        assert_eq!(png.icc_profile().unwrap(), icc);
        assert_eq!(image::DynamicImage::from_decoder(png).unwrap().to_rgba8(), img);
        assert_eq!(super::ppi::resolution(&blob.bytes).map(|(x, y)| (x.round(), y.round())), Some((144.0, 144.0)));
    }
}
