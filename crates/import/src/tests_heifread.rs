//! HEIC and HEIF pixels, colors and parameter sets from original synthetic fixtures (quadrants of four
//! colors, lossy HEVC, so colors are compared within a tolerance).

use super::*;

include!("../../engine/src/tests/support/cmd/fileio/tests_heifread_import.rs");

/// The image `bytes` is stored as, with the profile it carries.
#[cfg(feature = "heif")]
fn stored(bytes: &[u8]) -> craft_image_codecs::Image {
    craft_image_codecs::decode(&load::raster_image(bytes).unwrap().blob.bytes).unwrap()
}

/// The colors the image `bytes` is stored as shows, in sRGB.
#[cfg(feature = "heif")]
fn shown(bytes: &[u8]) -> image::RgbaImage {
    let img = stored(bytes);
    image::RgbaImage::from_raw(img.width(), img.height(), vectorcraft_doc::source_icc::shown_rgba8(&img)).unwrap()
}

#[cfg(feature = "heif")]
#[test]
fn alpha_10_bit_and_grid_images_keep_their_pixels() {
    let alpha = decoded(ALPHA);
    assert_eq!(alpha.dimensions(), (32, 32));
    for ((x, y), want) in centers(32).into_iter().zip(COLORS) {
        let got = alpha.get_pixel(x, y).0;
        // The left half is opaque; the right half is transparent.
        if x < 16 {
            assert!(close(got, want, 8), "({x}, {y}): {got:?} != {want:?}");
        } else {
            assert!(got[3] <= 8, "({x}, {y}): {got:?}");
        }
    }
    assert_quadrants(&decoded(TEN_BIT), 32, "10-bit");
    // Four 64 × 64 tiles, one for each quadrant.
    assert_quadrants(&decoded(GRID), 128, "2 × 2 grid");
}

#[cfg(feature = "heif")]
#[test]
fn a_grid_of_cropped_tiles_is_refused() {
    // 32 × 32 quadrants as a 2 × 2 grid of 16 × 16 tiles, each coded 64 × 64 and cropped back
    // with its own clap, which heic-rs 0.1.4 leaves out when it composes the grid.
    let error = load::raster_image(GRID16).err().unwrap().to_string();
    assert!(error.contains("kind of image that can't be read"), "{error}");
}

#[cfg(feature = "heif")]
#[test]
fn a_grid_without_its_own_color_box_uses_its_tiles() {
    // The grid item's associations (ipma) list ispe (1), pixi (5) and colr (3); the tiles carry
    // the same colr. Pointing the grid's third association at its ispe leaves the grid without one.
    let mut tiles_only = GRID.to_vec();
    assert_eq!(&GRID[565..571], &[0, 1, 3, 1, 0x85, 3], "item 1 with three associations, the last colr");
    tiles_only[570] = 1;
    assert_quadrants(&decoded(&tiles_only), 128, "colr on the tiles only");
}

#[cfg(feature = "heif")]
#[test]
fn the_containers_mirror_and_crop_are_applied() {
    // The rotated image's irot (property 6) turned to no rotation, and to an imir of the same
    // size: mirrored left to right (ISO/IEC 23008-12 6.5.12, axis 0).
    assert_eq!(&ROTATED[384..393], b"\0\0\0\x09irot\x03");
    let mut stored = ROTATED.to_vec();
    stored[392] = 0;
    let mut mirrored = ROTATED.to_vec();
    mirrored[388..393].copy_from_slice(b"imir\0");
    let (stored, mirrored) = (decoded(&stored), decoded(&mirrored));
    assert_eq!((stored.dimensions(), mirrored.dimensions()), ((32, 16), (32, 16)));
    let red = [255, 0, 0, 255];
    assert!(close(stored.get_pixel(8, 8).0, red, 8) && !close(stored.get_pixel(24, 8).0, red, 8), "{:?}", stored.get_pixel(8, 8));
    for (x, y) in [(4, 4), (8, 8), (20, 12), (27, 3)] {
        assert!(close(mirrored.get_pixel(x, y).0, stored.get_pixel(31 - x, y).0, 8), "({x}, {y})");
    }
    // The quadrants' clap (property 4) takes the top-left 32 × 32 of the 64 × 64 coded picture.
    // Rewritten to its top-left 16 × 16: a center offset of -24 (ISO/IEC 14496-12 12.1.4) leaves
    // the red quadrant alone. Its edge next to green is left out, as lossy chroma blends there.
    assert_eq!(&QUADRANTS[329..337], b"\0\0\0\x28clap");
    let mut cropped = QUADRANTS.to_vec();
    let clap: Vec<u8> = [16u32, 1, 16, 1, (-48i32).cast_unsigned(), 2, (-48i32).cast_unsigned(), 2].iter().flat_map(|v| v.to_be_bytes()).collect();
    cropped[337..369].copy_from_slice(&clap);
    let cropped = decoded(&cropped);
    assert_eq!(cropped.dimensions(), (16, 16));
    for (x, y) in [(0, 0), (8, 8), (12, 0), (0, 12), (12, 12)] {
        assert!(close(cropped.get_pixel(x, y).0, red, 8), "({x}, {y}): {:?}", cropped.get_pixel(x, y));
    }
}

#[cfg(feature = "heif")]
#[test]
fn display_p3_images_are_shown_in_srgb() {
    use vectorcraft_color::cms::{DISPLAY_P3, Intent, icc::builtin_rgb};
    let p3 = builtin_rgb(DISPLAY_P3).unwrap();
    let plain = decoded(TONES);
    assert_eq!(stored(TONES_P3_NCLX).icc, None, "converted pixels carry no profile");
    // The ICC-only file's samples are full-range BT.601, which only its HEVC stream says.
    for (what, bytes) in [("nclx", TONES_P3_NCLX), ("ICC", TONES_P3_ICC), ("ICC only", TONES_P3_ICC_ONLY)] {
        let converted = shown(bytes);
        for (x, y) in centers(32) {
            let [r, g, b, a] = plain.get_pixel(x, y).0;
            let rgb = p3.to_srgb_into(&[r, g, b].map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
            let [r, g, b] = rgb.map(|v| (v * 255.0).round() as u8);
            let got = converted.get_pixel(x, y).0;
            assert!(close(got, [r, g, b, a], 2), "{what} at ({x}, {y}): {got:?} != {:?}", [r, g, b, a]);
        }
    }
    // The orange quadrant changes, so the conversion ran.
    assert!(!close(decoded(TONES_P3_NCLX).get_pixel(8, 8).0, plain.get_pixel(8, 8).0, 4));
}

/// The profile in `file`'s ICC color box.
#[cfg(feature = "heif")]
fn embedded_icc(file: &[u8]) -> &[u8] {
    let at = file.windows(8).position(|w| w == b"colrprof").unwrap();
    let size = u32::from_be_bytes(file[at - 4..at].try_into().unwrap()) as usize;
    &file[at + 8..at - 4 + size]
}

/// Where the first box `name` of `file` starts.
#[cfg(feature = "heif")]
fn box_start(file: &[u8], name: &[u8; 4]) -> usize {
    file.windows(4).position(|w| w == name).unwrap() - 4
}

/// The 4-byte number at `at` in `file`.
#[cfg(feature = "heif")]
fn number_at(file: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(file[at..at + 4].try_into().unwrap())
}

/// `file` with `new` in place of its `old` bytes at `at`. The boxes `around` them grow by as much, and
/// the offsets of the items whose data is not in an `idat` box move with them.
#[cfg(feature = "heif")]
fn spliced(file: &[u8], at: usize, old: u32, new: &[u8], around: [&[u8; 4]; 3]) -> Vec<u8> {
    let mut out = file.to_vec();
    out.splice(at..at + old as usize, new.iter().copied());
    let grow = |out: &mut [u8], at: usize| {
        let grown = number_at(out, at) + u32::try_from(new.len()).unwrap() - old;
        out[at..at + 4].copy_from_slice(&grown.to_be_bytes());
    };
    for name in around {
        let at = box_start(&out, name);
        grow(&mut out, at);
    }
    let iloc = box_start(&out, b"iloc") + 8;
    let version = out[iloc];
    assert!(version <= 1, "iloc version {version}");
    assert_eq!(&out[iloc + 1..iloc + 6], &[0, 0, 0, 0x44, 0x40], "iloc with 4-byte fields");
    let short = |out: &[u8], at: usize| u16::from_be_bytes([out[at], out[at + 1]]);
    let items = short(&out, iloc + 6);
    let mut at = iloc + 8;
    for _ in 0..items {
        // The item's number, and in version 1 how its data is found: 0 is an offset in the file.
        at += 2;
        let in_file = version == 0 || short(&out, at) == 0;
        at += if version == 0 { 2 } else { 4 };
        if in_file {
            grow(&mut out, at);
        }
        at += 4;
        at += 2 + 8 * usize::from(short(&out, at));
    }
    out
}

/// `file` with the color box `colr` in place of its first one.
#[cfg(feature = "heif")]
fn with_color_box(file: &[u8], colr: &[u8]) -> Vec<u8> {
    let at = box_start(file, b"colr");
    spliced(file, at, number_at(file, at), colr, [b"ipco", b"iprp", b"meta"])
}

/// A color box that holds ICC profile `icc`.
#[cfg(feature = "heif")]
fn icc_box(icc: &[u8]) -> Vec<u8> {
    let size = 12 + u32::try_from(icc.len()).unwrap();
    [&size.to_be_bytes()[..], b"colrprof", icc].concat()
}

/// The color box of [`TONES_P3_NCLX`]: an `nclx` one that names Display P3 with the sRGB curve.
#[cfg(feature = "heif")]
fn p3_box() -> &'static [u8] {
    let at = box_start(TONES_P3_NCLX, b"colr");
    let nclx = &TONES_P3_NCLX[at..at + 19];
    assert_eq!(&nclx[..16], b"\0\0\0\x13colrnclx\0\x0c\0\x0d");
    nclx
}

/// An RGB profile that converts nothing: its one table is for the saturation intent.
#[cfg(feature = "heif")]
fn saturation_only() -> Vec<u8> {
    use super::tests_psdread::{one_way_rgb_profile, perceptual_only};
    let mut icc = perceptual_only(one_way_rgb_profile());
    assert_eq!(&icc[132..136], b"A2B0");
    icc[132..136].copy_from_slice(b"A2B2");
    icc
}

/// `file` with ICC profile `icc` in place of what its first color box says.
#[cfg(feature = "heif")]
fn with_icc(file: &[u8], icc: &[u8]) -> Vec<u8> {
    with_color_box(file, &icc_box(icc))
}

/// `file`, whose one item has five properties, with the color box `colr` as its sixth.
#[cfg(feature = "heif")]
fn with_another_color_box(file: &[u8], colr: &[u8]) -> Vec<u8> {
    let ipma = box_start(file, b"ipma");
    assert_eq!(&file[ipma + 12..ipma + 24], &[0, 0, 0, 1, 0, 1, 5, 0x81, 2, 3, 5, 0x84], "item 1 with five associations");
    // The properties (ipco) end where the associations (ipma) start.
    let with_box = spliced(file, ipma, 0, colr, [b"ipco", b"iprp", b"meta"]);
    let ipma = ipma + colr.len();
    let mut out = spliced(&with_box, ipma + 24, 0, &[6], [b"ipma", b"iprp", b"meta"]);
    out[ipma + 18] = 6;
    out
}

/// An embedded RGB profile is stored with the file's own numbers, which are the ones the file with
/// no such profile gives.
#[cfg(feature = "heif")]
#[test]
fn an_embedded_rgb_profile_is_stored_with_the_files_numbers() {
    use vectorcraft_color::cms::{WIDE_GAMUT_RGB, icc_bytes};
    for (what, file) in [("ICC", TONES_P3_ICC), ("ICC only", TONES_P3_ICC_ONLY)] {
        assert_eq!(stored(file).icc.as_deref(), Some(embedded_icc(file)), "{what}");
    }
    let wide = icc_bytes(WIDE_GAMUT_RGB).unwrap();
    for (what, file) in [("quadrants", QUADRANTS), ("tones", TONES), ("alpha", ALPHA)] {
        let tagged = with_icc(file, &wide);
        assert_eq!(stored(&tagged).icc.as_deref(), Some(&wide[..]), "{what}");
        let (numbers, plain) = (decoded(&tagged), decoded(file));
        for (x, y) in centers(32) {
            let (got, want) = (numbers.get_pixel(x, y).0, plain.get_pixel(x, y).0);
            assert!(close(got, want, 4), "{what} at ({x}, {y}): {got:?} != {want:?}");
        }
    }
    // The orange quadrant shows as another color than its numbers name in sRGB.
    let tones = with_icc(TONES, &wide);
    let (got, numbers) = (shown(&tones).get_pixel(8, 8).0, decoded(&tones).get_pixel(8, 8).0);
    assert!(!close(got, numbers, 4), "{got:?} and {numbers:?}");
    // The alpha image is beside the profile: the left half opaque, the right half transparent.
    let alpha = decoded(&with_icc(ALPHA, &wide));
    assert!(alpha.get_pixel(8, 8).0[3] >= 247 && alpha.get_pixel(24, 8).0[3] <= 8, "{:?} {:?}", alpha.get_pixel(8, 8), alpha.get_pixel(24, 8));
}

/// A profile with a perceptual table alone is stored with the file's numbers, which show through that
/// table.
#[cfg(feature = "heif")]
#[test]
fn a_profile_with_a_perceptual_table_alone_is_stored_and_shown() {
    use super::tests_psdread::{one_way_rgb_profile, perceptual_only};
    use vectorcraft_color::cms::{IccProfile, Intent};
    let icc = perceptual_only(one_way_rgb_profile());
    let profile = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(!icc.windows(4).any(|tag| tag == b"A2B1"));
    let file = with_icc(TONES, &icc);
    assert_eq!(stored(&file).icc.as_deref(), Some(&icc[..]));
    let (numbers, shown) = (decoded(&file), shown(&file));
    for (x, y) in centers(32) {
        let [r, g, b, a] = numbers.get_pixel(x, y).0;
        let rgb = profile.to_srgb(&[r, g, b].map(|v| f32::from(v) / 255.0), Intent::Perceptual).unwrap();
        let [r, g, b] = rgb.map(|v| (v * 255.0).round() as u8);
        let got = shown.get_pixel(x, y).0;
        assert!(close(got, [r, g, b, a], 1), "({x}, {y}): {got:?} != {:?}", [r, g, b, a]);
    }
    assert!(!close(shown.get_pixel(8, 8).0, numbers.get_pixel(8, 8).0, 8), "the orange quadrant shows as a gray");
}

/// A profile that no image can be tagged with, as it is longer than its header says, converts the
/// file's numbers to sRGB and is left out.
#[cfg(feature = "heif")]
#[test]
fn a_profile_that_cannot_be_stored_converts_the_files_numbers() {
    use super::tests_psdread::{one_way_rgb_profile, perceptual_only};
    let icc = perceptual_only(one_way_rgb_profile());
    let (tagged, longer) = (with_icc(TONES, &icc), with_icc(TONES, &[&icc[..], &[0; 4]].concat()));
    assert_eq!(stored(&longer).icc, None);
    let (converted, want, numbers) = (decoded(&longer), shown(&tagged), decoded(&tagged));
    for (x, y) in centers(32) {
        let (got, want) = (converted.get_pixel(x, y).0, want.get_pixel(x, y).0);
        assert!(close(got, want, 1), "({x}, {y}): {got:?} != {want:?}");
    }
    assert!(!close(converted.get_pixel(8, 8).0, numbers.get_pixel(8, 8).0, 8), "the orange quadrant is stored as a gray");
}

/// Where the ICC profile of a file converts nothing, the color description beside it counts, here one
/// that names Display P3 with the sRGB curve: that of an `nclx` box, or without one that of the HEVC
/// stream.
#[cfg(feature = "heif")]
#[test]
fn a_profile_that_converts_nothing_leaves_the_color_description() {
    let (saturation, nclx) = (saturation_only(), p3_box());
    let gray = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GRAY).unwrap();
    let want = decoded(TONES_P3_NCLX);
    // The stream of the other file names sRGB's primaries.
    for plain in [TONES, &with_icc(TONES, &saturation)] {
        assert!(!close(want.get_pixel(8, 8).0, decoded(plain).get_pixel(8, 8).0, 4), "the description is applied");
    }
    for (what, icc) in [("a saturation table", &saturation[..]), ("gray", &gray), ("damaged", &[7; 200])] {
        for (place, file) in [("stream", with_icc(TONES_P3_NCLX, icc)), ("box", with_another_color_box(&with_icc(TONES, icc), nclx))] {
            assert_eq!(stored(&file).icc, None, "{what}, {place}");
            let got = decoded(&file);
            for (x, y) in centers(32) {
                let (got, want) = (got.get_pixel(x, y).0, want.get_pixel(x, y).0);
                assert!(close(got, want, 2), "{what}, {place} at ({x}, {y}): {got:?} != {want:?}");
            }
        }
    }
}

/// Where the ICC profile of a grid converts nothing, the `nclx` box of its tiles counts.
#[cfg(feature = "heif")]
#[test]
fn a_grid_with_an_unusable_icc_uses_its_tiles_color_description() {
    // The grid and its tiles share one color box, property 3 of five.
    let shared = with_color_box(GRID, p3_box());
    let want = decoded(&shared);
    assert!(want != decoded(GRID), "its numbers are not the same colors in Display P3");

    // The grid gets a box of its own instead, property 6.
    let icc = icc_box(&saturation_only());
    let ipma = box_start(&shared, b"ipma");
    let mut own = spliced(&shared, ipma, 0, &icc, [b"ipco", b"iprp", b"meta"]);
    let grid = ipma + icc.len() + 16;
    assert_eq!(&own[grid..grid + 6], &[0, 1, 3, 1, 0x85, 3], "item 1 with three associations, the last colr");
    own[grid + 5] = 6;
    assert!(decoded(&own) == want, "the colors its tiles describe");
}

/// A profile of another color space, or one past the color engine's 10 MiB, is left out, and the
/// numbers are read as sRGB.
#[cfg(feature = "heif")]
#[test]
fn a_profile_that_is_not_rgb_or_is_too_large_is_not_stored() {
    let mut large = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    large.resize((10 << 20) + 4, 0);
    large[..4].copy_from_slice(&((10u32 << 20) + 4).to_be_bytes());
    let file = with_icc(QUADRANTS, &large);
    assert_eq!(stored(&file).icc, None);
    assert_quadrants(&decoded(&file), 32, "a profile past the limit");
    let gray = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GRAY).unwrap();
    let file = with_icc(QUADRANTS, &gray);
    assert_eq!(stored(&file).icc, None);
    assert_quadrants(&decoded(&file), 32, "a gray profile");
    assert_eq!(stored(QUADRANTS).icc, None, "no ICC profile");
}

#[cfg(feature = "heif")]
#[test]
fn display_p3_named_by_the_stream_alone_is_converted_to_srgb() {
    // The nclx file's item associates hvcC, colr (property 2), ispe, pixi and clap. Pointing the
    // colr association at the ispe leaves the item without a color box, and its HEVC stream's
    // video signal type, which names Display P3 with the sRGB curve, describes the samples.
    let ipma = TONES_P3_NCLX.windows(4).position(|w| w == b"ipma").unwrap();
    let at = ipma + 4 + 4 + 4 + 2 + 1 + 1;
    assert_eq!(&TONES_P3_NCLX[at - 4..at + 4], &[0, 1, 5, 0x81, 2, 3, 5, 0x84], "item 1 with five associations, the second colr");
    let mut stream_only = TONES_P3_NCLX.to_vec();
    stream_only[at] = 3;
    let want = decoded(TONES_P3_NCLX);
    let got = decoded(&stream_only);
    for (x, y) in centers(32) {
        assert!(close(got.get_pixel(x, y).0, want.get_pixel(x, y).0, 2), "at ({x}, {y}): {:?} != {:?}", got.get_pixel(x, y), want.get_pixel(x, y));
    }
}

#[cfg(feature = "heif")]
#[test]
fn two_quarter_turns_keep_the_resolution_axes() {
    // The rotated image's ipma lists its irot once; a second association with the same irot turns
    // it a half turn, so the EXIF resolution keeps its axes.
    let ipma = ROTATED_300X150.windows(4).position(|w| w == b"ipma").unwrap();
    let count = ipma + 4 + 4 + 4 + 2;
    let irot = ROTATED_300X150.windows(4).position(|w| w == b"irot").unwrap();
    let ipco = ROTATED_300X150.windows(4).position(|w| w == b"ipco").unwrap();
    // The irot's property index: its place among the boxes of ipco, counted from 1.
    let mut index = 1u8;
    let mut at = ipco + 4;
    while at < irot - 4 {
        index += 1;
        at += u32::from_be_bytes(ROTATED_300X150[at..at + 4].try_into().unwrap()) as usize;
    }
    assert_eq!(at, irot - 4, "irot is a box of ipco");
    let n = usize::from(ROTATED_300X150[count]);
    assert!(ROTATED_300X150[count + 1..count + 1 + n].contains(&(0x80 | index)), "the item's irot association, essential");
    let mut twice = ROTATED_300X150.to_vec();
    twice[count] += 1;
    twice.insert(count + 1 + n, 0x80 | index);
    // The ipma, iprp and meta boxes each grow by one byte, and the iloc offsets move with them.
    let grow = |bytes: &mut Vec<u8>, name: &[u8; 4]| {
        let at = bytes.windows(4).position(|w| w == name).unwrap() - 4;
        let size = u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()) + 1;
        bytes[at..at + 4].copy_from_slice(&size.to_be_bytes());
    };
    for name in [b"ipma", b"iprp", b"meta"] {
        grow(&mut twice, name);
    }
    let iloc = twice.windows(4).position(|w| w == b"iloc").unwrap();
    assert_eq!(&twice[iloc + 4..iloc + 8], &[0, 0, 0, 0], "iloc version 0");
    let sizes = twice[iloc + 8];
    assert_eq!((sizes >> 4, sizes & 0xf), (4, 4), "4-byte offsets and lengths");
    assert_eq!(twice[iloc + 9] >> 4, 4, "4-byte base offsets");
    let items = u16::from_be_bytes([twice[iloc + 10], twice[iloc + 11]]);
    // Each item: its id, data reference index and base offset, which moves, then its extents.
    let mut at = iloc + 12;
    for _ in 0..items {
        at += 2 + 2;
        let offset = u32::from_be_bytes(twice[at..at + 4].try_into().unwrap()) + 1;
        twice[at..at + 4].copy_from_slice(&offset.to_be_bytes());
        at += 4;
        let extents = u16::from_be_bytes([twice[at], twice[at + 1]]);
        at += 2 + 8 * usize::from(extents);
    }
    let img = load::raster_image(&twice).unwrap();
    assert_eq!((img.width, img.height, img.ppi), (32, 16, Some((300.0, 150.0))), "a half turn keeps the stored axes");
}

#[cfg(feature = "heif")]
#[test]
fn damaged_unsupported_and_oversized_files_are_refused() {
    let error = |bytes: &[u8]| load::raster_image(bytes).err().unwrap().to_string();
    for cut in [16, 40, QUADRANTS.len() / 2, QUADRANTS.len() - 5] {
        assert!(load::raster_image(&QUADRANTS[..cut]).is_err(), "{cut}");
    }
    // An ftyp and nothing else, as an image sequence starts (its `moov` would follow).
    assert!(error(b"\0\0\0\x18ftypmsf1\0\0\0\0msf1hevc").contains("kind of image that can't be read"));
    assert!(error(b"\0\0\0\x18ftypheic\0\0\0\0mif1heic\0\0\0\x08free").contains("HEIC or HEIF file"));
    // The primary item's type (infe) turned from HEVC to AV1, with its hvcC kept, and with its
    // hvcC turned into an av1C.
    let mut av1 = QUADRANTS.to_vec();
    assert_eq!((&QUADRANTS[137..141], &QUADRANTS[176..180]), (&b"hvc1"[..], &b"hvcC"[..]));
    av1[137..141].copy_from_slice(b"av01");
    assert!(error(&av1).contains("kind of image that can't be read"), "{}", error(&av1));
    av1[176..180].copy_from_slice(b"av1C");
    assert!(error(&av1).contains("kind of image that can't be read"), "{}", error(&av1));
    // The image spatial extents (`ispe`) claim 60,000 × 60,000 pixels.
    let mut huge = QUADRANTS.to_vec();
    let at = huge.windows(4).position(|w| w == b"ispe").unwrap() + 8;
    huge[at..at + 4].copy_from_slice(&60_000u32.to_be_bytes());
    huge[at + 4..at + 8].copy_from_slice(&60_000u32.to_be_bytes());
    assert!(error(&huge).contains("60000 × 60000 pixels is too large to draw"), "{}", error(&huge));
    // A single 64 × 64 coded picture (cropped to 32 × 32) takes its RGBA output and copy,
    // 64 × 64 × 8, and its planes, 64 × 64 × 9: no composed frame is counted.
    assert!(super::heifread::decode(QUADRANTS, 64 * 64 * 17).is_ok());
    assert!(super::heifread::decode(QUADRANTS, 64 * 64 * 17 - 1).unwrap_err().contains("too large to draw"));
    // The same picture with an ispe of 32 × 32 (its crop's size): its stream still decodes
    // 64 × 64, and that size is counted.
    let mut small = QUADRANTS.to_vec();
    let at = small.windows(4).position(|w| w == b"ispe").unwrap() + 8;
    assert_eq!(&small[at..at + 8], b"\0\0\0\x40\0\0\0\x40");
    small[at..at + 4].copy_from_slice(&32u32.to_be_bytes());
    small[at + 4..at + 8].copy_from_slice(&32u32.to_be_bytes());
    let refused = super::heifread::decode(&small, 64 * 64 * 17 - 1).map(|(img, _)| img.dimensions());
    assert!(refused.as_ref().is_err_and(|e| e.contains("too large to draw")), "{refused:?}");
    // A 128 × 128 grid of four 64 × 64 tiles adds its composed frame, 128 × 128 × 6.
    let grid = 128 * 128 * (8 + 6) + 4 * 64 * 64 * 9;
    assert!(super::heifread::decode(GRID, grid).is_ok());
    assert!(super::heifread::decode(GRID, grid - 1).unwrap_err().contains("too large to draw"));
    // The grid's ispe (property 1) claims 16 × 16 pixels; its grid data still composes 128 × 128,
    // and that size is counted.
    let mut understated = GRID.to_vec();
    assert_eq!(&GRID[358..370], b"ispe\0\0\0\0\0\0\0\x80", "property 1 is the grid's 128 × 128 ispe");
    understated[366..370].copy_from_slice(&16u32.to_be_bytes());
    understated[370..374].copy_from_slice(&16u32.to_be_bytes());
    assert!(super::heifread::decode(&understated, grid - 1).unwrap_err().contains("too large to draw"));
}

/// Appends `value` as `n` bits, most significant first.
#[cfg(feature = "heif")]
fn put(bits: &mut Vec<bool>, value: u64, n: u32) {
    bits.extend((0..n).rev().map(|i| i < 64 && value >> i & 1 == 1));
}

/// Appends `value` as an unsigned Exp-Golomb code.
#[cfg(feature = "heif")]
fn put_ue(bits: &mut Vec<bool>, value: u64) {
    let len = 64 - (value + 1).leading_zeros();
    put(bits, 0, len - 1);
    put(bits, value + 1, len);
}

/// The fields of SPS 0 of `width` × `height` 4:2:0 samples with `sub_layers` sub-layers, each
/// with its profile and level, up to its height.
#[cfg(feature = "heif")]
fn sps_head(width: u64, height: u64, sub_layers: u64) -> Vec<bool> {
    sps_head_with_id(width, height, sub_layers, 0)
}

/// [`sps_head`] for SPS `id`.
#[cfg(feature = "heif")]
fn sps_head_with_id(width: u64, height: u64, sub_layers: u64, id: u64) -> Vec<bool> {
    let mut bits = Vec::new();
    put(&mut bits, 0, 4);
    put(&mut bits, sub_layers, 3);
    put(&mut bits, 1, 1);
    put(&mut bits, 0, 96);
    for _ in 0..sub_layers {
        put(&mut bits, 0b11, 2);
    }
    if sub_layers > 0 {
        put(&mut bits, 0, 2 * (8 - sub_layers as u32));
    }
    for _ in 0..sub_layers {
        put(&mut bits, 0, 88 + 8);
    }
    put_ue(&mut bits, id);
    put_ue(&mut bits, 1);
    put_ue(&mut bits, width);
    put_ue(&mut bits, height);
    bits
}

/// An SPS NAL unit of `bits` (see [`nal`]).
#[cfg(feature = "heif")]
fn sps_nal(bits: Vec<bool>) -> Vec<u8> {
    nal(33, bits)
}

/// A NAL unit of type `kind` holding `bits`, with its stop bit, and emulation prevention bytes
/// inserted as a stream carries them.
#[cfg(feature = "heif")]
fn nal(kind: u8, mut bits: Vec<bool>) -> Vec<u8> {
    put(&mut bits, 1, 1);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let rbsp: Vec<u8> = bits.chunks(8).map(|b| b.iter().fold(0u8, |v, &bit| v << 1 | u8::from(bit))).collect();
    let mut nal = vec![kind << 1, 1];
    let mut zeros = 0;
    for b in rbsp {
        if zeros >= 2 && b <= 3 {
            nal.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        nal.push(b);
    }
    nal
}

#[cfg(feature = "heif")]
fn sps(width: u64, height: u64, sub_layers: u64) -> Vec<u8> {
    sps_nal(sps_head(width, height, sub_layers))
}

/// A 64 × 64 SPS that uses every optional part before the VUI's video signal type: a conformance
/// window, sub-layer ordering for two sub-layers, explicit scaling lists, PCM, a reference picture
/// set predicted from another and a long-term picture, then an Extended_SAR aspect ratio and
/// overscan information. `signal` is the full-range flag and the color description, if any.
#[cfg(feature = "heif")]
fn sps_with_vui(signal: Option<(u64, Option<[u64; 3]>)>) -> Vec<u8> {
    sps_with_vui_and_id(signal, 0)
}

/// [`sps_with_vui`] for SPS `id`.
#[cfg(feature = "heif")]
fn sps_with_vui_and_id(signal: Option<(u64, Option<[u64; 3]>)>, id: u64) -> Vec<u8> {
    let mut bits = sps_head_with_id(64, 64, 1, id);
    put(&mut bits, 1, 1);
    for offset in [0, 2, 0, 2] {
        put_ue(&mut bits, offset);
    }
    put_ue(&mut bits, 0);
    put_ue(&mut bits, 0);
    // 8 bits of picture order count.
    put_ue(&mut bits, 4);
    put(&mut bits, 1, 1);
    for _ in 0..2 * 3 {
        put_ue(&mut bits, 1);
    }
    for value in [0, 3, 0, 3, 1, 1] {
        put_ue(&mut bits, value);
    }
    // Scaling lists: matrix 1 of each size given explicitly, the others copied.
    put(&mut bits, 0b11, 2);
    for size in 0..4 {
        for matrix in 0..if size == 3 { 2 } else { 6 } {
            if matrix == 1 {
                put(&mut bits, 1, 1);
                if size > 1 {
                    put_ue(&mut bits, 5);
                }
                for _ in 0..if size == 0 { 16 } else { 64 } {
                    put_ue(&mut bits, 3);
                }
            } else {
                put(&mut bits, 0, 1);
                put_ue(&mut bits, 0);
            }
        }
    }
    // AMP off, SAO on, PCM with its depths, block sizes and loop filter flag.
    put(&mut bits, 0b01, 2);
    put(&mut bits, 1, 1);
    put(&mut bits, 0x77, 8);
    put_ue(&mut bits, 0);
    put_ue(&mut bits, 1);
    put(&mut bits, 0, 1);
    // Two short-term sets: one negative and one positive picture, then a set predicted from it
    // with three entries (unused with use_delta_flag, used, unused).
    put_ue(&mut bits, 2);
    put_ue(&mut bits, 1);
    put_ue(&mut bits, 1);
    for _ in 0..2 {
        put_ue(&mut bits, 0);
        put(&mut bits, 1, 1);
    }
    put(&mut bits, 1, 1);
    put(&mut bits, 0, 1);
    put_ue(&mut bits, 0);
    put(&mut bits, 0b01100, 5);
    // One long-term picture: 8 bits of picture order count and its used flag.
    put(&mut bits, 1, 1);
    put_ue(&mut bits, 1);
    put(&mut bits, 0xab, 8);
    put(&mut bits, 1, 1);
    put(&mut bits, 0b11, 2);
    // VUI: Extended_SAR 1:1 and overscan information.
    put(&mut bits, 1, 1);
    put(&mut bits, 1, 1);
    put(&mut bits, 255, 8);
    put(&mut bits, 0x0001_0001, 32);
    put(&mut bits, 1, 1);
    put(&mut bits, 0, 1);
    match signal {
        Some((full, description)) => {
            put(&mut bits, 1, 1);
            put(&mut bits, 5, 3);
            put(&mut bits, full, 1);
            put(&mut bits, u64::from(description.is_some()), 1);
            for code in description.into_iter().flatten() {
                put(&mut bits, code, 8);
            }
        }
        None => put(&mut bits, 0, 1),
    }
    // No chroma location, field or display window information, timing or restrictions.
    put(&mut bits, 0, 8);
    sps_nal(bits)
}

#[cfg(feature = "heif")]
#[test]
fn picture_sizes_come_from_the_sequence_parameter_sets() {
    use super::heifread::{picture_bytes, sps_size};
    for sub_layers in [0, 1, 6] {
        for (w, h) in [(32, 32), (4032, 3024), (65535, 65535)] {
            let nal = sps(w, h, sub_layers);
            assert!(nal.windows(3).any(|w| w == [0, 0, 3]), "the profile's zeros need emulation prevention");
            assert_eq!(sps_size(&nal), Some((w, h, 1)), "{w} × {h}, {sub_layers} sub-layers");
        }
    }
    let mut vps = sps(32, 32, 0);
    vps[0] = 32 << 1;
    assert_eq!(sps_size(&vps), None);
    assert_eq!(sps_size(&sps(32, 32, 0)[..8]), None);
    // 4:2:0 is 3 bytes a sample position in each of three sets of planes, in 64-sample blocks.
    assert_eq!(picture_bytes(QUADRANTS), Some(64 * 64 * 9));
    assert_eq!(picture_bytes(GRID), Some(4 * 64 * 64 * 9));
    assert!(picture_bytes(ALPHA).unwrap() > 64 * 64 * 9, "the alpha image is counted");
}

#[cfg(feature = "heif")]
#[test]
fn the_color_description_comes_from_the_streams_video_signal_type() {
    use super::heifread::{sps_signal, sps_size};
    use heic_rs::{MatrixCoefficients, Range};
    let signal = |nal: &[u8]| sps_signal(nal).map(|n| (n.primaries, n.transfer, n.matrix, n.matrix_code, n.range));
    let described = sps_with_vui(Some((1, Some([12, 13, 6]))));
    assert_eq!(sps_size(&described), Some((64, 64, 1)));
    assert_eq!(signal(&described), Some((12, 13, MatrixCoefficients::Bt601, 6, Range::Full)));
    assert_eq!(signal(&sps_with_vui(Some((0, None)))), Some((2, 2, MatrixCoefficients::Unspecified, 2, Range::Limited)));
    assert_eq!(signal(&sps_with_vui(None)), None);
    assert_eq!(signal(&sps(64, 64, 0)), None, "cut short before its VUI");
    // The ICC-only fixture's stream: heif-enc writes full-range BT.601.
    let ctx = heic_rs::context::Context::open(TONES_P3_ICC_ONLY).unwrap();
    let props = ctx.props(ctx.meta.primary).unwrap();
    assert!(props.nclx.is_none() && props.icc.is_some());
    let sets = props.hvcc.unwrap().parameter_sets();
    let nal = sets.into_iter().find(|nal| nal[0] >> 1 & 0x3f == 33).unwrap();
    assert_eq!(sps_signal(nal).map(|n| (n.matrix, n.range)), Some((MatrixCoefficients::Bt601, Range::Full)));
}

#[cfg(feature = "heif")]
#[test]
fn the_slices_picture_parameter_set_picks_the_sps() {
    use super::heifread::{active_sps, sps_signal};
    use heic_rs::Range;
    let full = sps_with_vui_and_id(Some((1, Some([1, 13, 6]))), 0);
    let limited = sps_with_vui_and_id(Some((0, Some([1, 13, 1]))), 1);
    let pps = |id: u64, sps: u64| {
        let mut bits = Vec::new();
        put_ue(&mut bits, id);
        put_ue(&mut bits, sps);
        nal(34, bits)
    };
    // first_slice_segment_in_pic_flag, no_output_of_prior_pics_flag for an IDR picture (type 19),
    // slice_pic_parameter_set_id.
    let slice = |kind: u8, pps: u64| {
        let mut bits = vec![true];
        if kind == 19 {
            bits.push(false);
        }
        put_ue(&mut bits, pps);
        nal(kind, bits)
    };
    let (pps0, pps3) = (pps(0, 0), pps(3, 1));
    let sets = [full.as_slice(), limited.as_slice(), pps0.as_slice(), pps3.as_slice()];
    let (idr3, trail0, idr5) = (slice(19, 3), slice(1, 0), slice(19, 5));
    assert_eq!(active_sps(&sets, &[&idr3]), Some(limited.as_slice()));
    assert_eq!(active_sps(&sets, &[&trail0]), Some(full.as_slice()));
    assert_eq!(active_sps(&sets, &[&idr5]), None, "no PPS 5");
    assert_eq!(active_sps(&sets, &[&pps0]), None, "no slice");
    assert_eq!(active_sps(&sets, &[&idr3]).and_then(sps_signal).map(|n| (n.matrix_code, n.range)), Some((1, Range::Limited)));
}
