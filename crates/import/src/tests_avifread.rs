//! AVIF pixels, colors and resolution from original synthetic fixtures (quadrants of four colors and
//! four mid tones, written with libavif's `avifenc`).

use super::avifread::quarter_turned;
use super::*;

include!("../../engine/src/tests/support/cmd/fileio/tests_avifread.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_avifread_import.rs");

/// The four tones of `tones*.avif`, in the order of [`centers`].
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
const TONE_VALUES: [[u8; 3]; 4] = [[200, 100, 50], [60, 160, 90], [90, 80, 200], [128, 128, 128]];

#[test]
fn the_container_turn_is_read_from_irot() {
    assert!(quarter_turned(ROTATED));
    assert!(quarter_turned(ROTATED_300X150));
    for bytes in [QUADRANTS, MIRRORED, GRID, PPI300] {
        assert!(!quarter_turned(bytes));
    }
    assert!(!quarter_turned(b"\0\0\0\x18ftypavif\0\0\0\0mif1avif"));
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn alpha_depth_subsampling_and_grids() {
    let alpha = decoded(ALPHA);
    assert_eq!(alpha.get_pixel(8, 8).0, [255, 0, 0, 255]);
    assert_eq!(alpha.get_pixel(24, 8).0[3], 0, "the right half is transparent");
    assert_eq!(alpha.get_pixel(8, 24).0, [0, 0, 255, 255]);
    assert_quadrants(&decoded(TEN_BIT), 32, 2, "10 bits");
    assert_quadrants(&decoded(LOSSY_420), 32, 12, "4:2:0");
    assert_quadrants(&decoded(GRID), 128, 1, "a 2 × 2 grid");
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn rotation_mirror_and_resolution() {
    // 32 × 16 red and blue halves, turned a quarter anti-clockwise: red at the bottom.
    let turned = decoded(ROTATED);
    assert_eq!(turned.dimensions(), (16, 32));
    assert_eq!(turned.get_pixel(8, 4).0, [0, 0, 255, 255]);
    assert_eq!(turned.get_pixel(8, 28).0, [255, 0, 0, 255]);
    // Mirrored left to right: blue on the left.
    let mirrored = decoded(MIRRORED);
    assert_eq!(mirrored.dimensions(), (32, 16));
    assert_eq!(mirrored.get_pixel(4, 8).0, [0, 0, 255, 255]);
    assert_eq!(mirrored.get_pixel(28, 8).0, [255, 0, 0, 255]);
    // EXIF resolution, 72 ppi without it, and its axes swapped by the quarter turn.
    assert_eq!(load::raster_image(QUADRANTS).unwrap().ppi, None);
    let ppi300 = load::raster_image(PPI300).unwrap();
    assert_eq!(ppi300.ppi, Some((300.0, 300.0)));
    assert_eq!(super::ppi::resolution(&ppi300.blob.bytes), Some((300.0, 300.0)), "the stored PNG keeps it");
    assert_eq!(load::raster_image(ROTATED_300X150).unwrap().ppi, Some((150.0, 300.0)));
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn nclx_primaries_become_srgb() {
    use vectorcraft_color::cms::{self, Intent};
    let srgb = decoded(TONES);
    for ((x, y), want) in centers(32).into_iter().zip(TONE_VALUES) {
        let got = srgb.get_pixel(x, y).0;
        assert!(close(got, [want[0], want[1], want[2], 255], 1), "sRGB tones at ({x}, {y}): {got:?}");
    }
    // Display P3 converts as the color engine's own Display P3 profile does.
    let p3 = cms::icc::builtin_rgb(cms::DISPLAY_P3).unwrap();
    let converted = decoded(TONES_P3_NCLX);
    for ((x, y), tone) in centers(32).into_iter().zip(TONE_VALUES) {
        let want = p3.to_srgb_into(&tone.map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let want = want.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let got = converted.get_pixel(x, y).0;
        assert!(close(got, [want[0], want[1], want[2], 255], 2), "P3 tones at ({x}, {y}): {got:?} != {want:?}");
    }
    // BT.2020 is wider still: the tones move further than P3's, and gray stays gray.
    let wide = decoded(TONES_BT2020_NCLX);
    let [x, y] = [8, 8];
    let (p3_red, wide_red) = (converted.get_pixel(x, y).0[0], wide.get_pixel(x, y).0[0]);
    assert!(wide_red > p3_red && p3_red > TONE_VALUES[0][0], "{wide_red} > {p3_red} > {}", TONE_VALUES[0][0]);
    assert!(close(wide.get_pixel(24, 24).0, [128, 128, 128, 255], 1));
}

/// What [`grids`] writes: 32 × 32 images made of the 32 × 32 picture of `tones.avif`, which their
/// grids list again and again, so all but the first listing fall outside the image.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
struct Grids {
    /// Rows of 16 tiles in the color grid; 0 for a single picture.
    color: u8,
    /// Rows of 16 tiles in the alpha grid; 0 for no alpha image.
    alpha: u8,
    /// The width and height the tile declares.
    tile: u32,
    /// Give the tile an alpha image of its own, a grid that lists the tile once though it is made
    /// of two.
    tile_alpha: bool,
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn grids(g: &Grids) -> Vec<u8> {
    let properties = [
        ispe(32, 32),
        bx(b"av1C", &[&[0x81, 0x20, 0, 0]]),
        bx(b"auxC", &[&FULL, b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"]),
        ispe(g.tile, g.tile),
    ];
    // Version, flags, rows and columns less one, then the image's 16-bit size.
    let grid = |rows: u8, columns: u8| [0, 0, rows.saturating_sub(1), columns - 1, 0, 32, 0, 32];
    let (color, alpha, broken) = (grid(g.color, 16), grid(g.alpha, 16), grid(1, 2));
    let mut items: Vec<Item> = vec![(2, b"av01", picture(), &[4, 2])];
    let lists = [g.color, g.alpha].map(|rows| vec![2u16; usize::from(rows) * 16]);
    let mut references: Vec<(&[u8; 4], u16, &[u16])> = vec![];
    if g.color > 0 {
        items.push((1, b"grid", &color, &[1]));
        references.push((b"dimg", 1, &lists[0]));
    } else {
        items.push((1, b"av01", picture(), &[1, 2]));
    }
    if g.alpha > 0 {
        items.push((3, b"grid", &alpha, &[1, 3]));
        references.extend([(b"dimg", 3, &lists[1][..]), (b"auxl", 3, &[1][..])]);
    }
    if g.tile_alpha {
        items.push((4, b"grid", &broken, &[1, 3]));
        references.extend([(b"dimg", 4, &[2][..]), (b"auxl", 4, &[2][..])]);
    }
    container(&items, &properties, &references)
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn the_tiles_of_every_grid_count_against_the_allowance() {
    // 256 tiles of 32 × 32 in the larger grid, at 33 bytes a pixel without an `nclx` box, or 44
    // with an alpha image.
    for (color, alpha, bytes) in [(16, 0, 33), (0, 16, 44), (16, 16, 44), (1, 16, 44)] {
        let allowance = 256 * 32 * 32 * bytes;
        let file = grids(&Grids { color, alpha, tile: 32, tile_alpha: false });
        let (image, _) = super::avifread::decode(&file, allowance).unwrap_or_else(|e| panic!("{color} and {alpha} rows: {e}"));
        assert_eq!(image.dimensions(), (32, 32));
        let [r, g, b, _] = image.get_pixel(8, 8).0;
        assert!(close([r, g, b, 255], [200, 100, 50, 255], 1), "{color} and {alpha} rows: {r} {g} {b}");
        let refused = super::avifread::decode(&file, allowance - 4).unwrap_err();
        assert!(refused.contains("too large to draw"), "{color} and {alpha} rows: {refused}");
    }
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn a_grid_whose_tile_declares_another_size_than_it_has_is_refused() {
    for (color, alpha) in [(2, 0), (0, 2)] {
        let refused = super::avifread::decode(&grids(&Grids { color, alpha, tile: 1, tile_alpha: false }), MAX_RASTER_ALLOC).unwrap_err();
        assert!(refused.contains("the AVIF file can't be read"), "{color} and {alpha} rows: {refused}");
    }
}

/// The allowance is for the copies of the image held at once. It isn't the AV1 decoder's budget,
/// which has to hold a dozen pictures: the smaller of these allowances holds none.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn the_allowance_counts_the_copies_of_an_image() {
    let tones = |nclx| tones(&Parts { nclx, ..Parts::default() });
    let files = [
        ("8-bit sRGB", tones(Some((1, 13))), 12),
        ("10-bit sRGB", TEN_BIT.to_vec(), 12),
        ("PQ", tones(Some((9, 16))), 33),
        ("HLG", tones(Some((9, 18))), 33),
        ("no nclx box", tones(None), 33),
    ];
    for (what, file, bytes) in files {
        let allowance = 32 * 32 * bytes;
        assert!(super::avifread::decode(&file, allowance).is_ok(), "{what}");
        // The size is counted before the image is decoded: the later message gives the pixels.
        assert_eq!(super::avifread::decode(&file, allowance - 1).unwrap_err(), "an image is too large to draw", "{what}");
    }
}

/// The tables of items and properties count once for each tile a grid lists and for each auxiliary
/// image.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn items_that_take_too_long_to_look_up_are_refused() {
    let reads = |file: &[u8]| super::avifbox::Container::read(file).unwrap().parts().is_some();
    // One tile listed 65,535 times, with 255 properties in each of its entries.
    let listed = vec![2u16; usize::from(u16::MAX)];
    let grid = |entries: usize| {
        let tile: Item = (2, b"av01", &[], &[1; 255]);
        let mut items = vec![tile; entries];
        items.push((1, b"grid", &[], &[1]));
        container(&items, &[ispe(32, 32)], &[(b"dimg", 1, &listed)])
    };
    assert!(reads(&grid(1)));
    assert!(!reads(&grid(400)));
    assert!(super::avifread::decode(&grid(400), MAX_RASTER_ALLOC).unwrap_err().contains("the AVIF file can't be read"));
    // A color and an alpha grid of 4,096 tiles each, every one an item of its own.
    let (color, alpha): (Vec<u16>, Vec<u16>) = ((3..4099).collect(), (4099..8195).collect());
    let mut items: Vec<Item> = vec![(1, b"grid", &[], &[1]), (2, b"grid", &[], &[1, 2])];
    items.extend(color.iter().chain(&alpha).map(|id| -> Item { (*id, b"av01", &[], &[1, 3, 4]) }));
    let properties = [
        ispe(32, 32),
        bx(b"auxC", &[&FULL, b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"]),
        bx(b"av1C", &[&[0x81, 0x20, 0, 0]]),
        bx(b"pixi", &[&FULL, &[1, 8]]),
    ];
    assert!(reads(&container(&items, &properties, &[(b"dimg", 1, &color), (b"dimg", 2, &alpha), (b"auxl", 2, &[1])])));
    // Auxiliary images that are not alpha images.
    let auxiliary = |count: u16| {
        let mut items: Vec<Item> = vec![(1, b"av01", &[], &[1])];
        let mut references: Vec<(&[u8; 4], u16, &[u16])> = vec![];
        for id in 2..=count {
            items.push((id, b"av01", &[], &[1]));
            references.push((b"auxl", id, &[1]));
        }
        container(&items, &[ispe(32, 32)], &references)
    };
    assert!(reads(&auxiliary(100)));
    assert!(!reads(&auxiliary(20_000)));
}

/// The alpha image is found by its `auxC` name, up to a zero byte or the end of the box.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn the_alpha_image_is_named_by_auxc() {
    use super::avifbox::Container;
    const ALPHA_NAME: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";
    let file = |name: &[u8], references: &[(&[u8; 4], u16, &[u16])]| {
        let properties = [ispe(32, 32), bx(b"av1C", &[&[0x81, 0x20, 0, 0]]), bx(b"auxC", &[&FULL, name])];
        container(&[(1, b"av01", picture(), &[1, 2]), (2, b"av01", picture(), &[1, 2, 3])], &properties, references)
    };
    let images = |file: &[u8]| Container::read(file).unwrap().parts().map(|p| p.images);
    for (end, want) in [(&b""[..], vec![1, 2]), (b"\0", vec![1, 2]), (b"\0subtype", vec![1, 2]), (b"s\0", vec![1])] {
        assert_eq!(images(&file(&[ALPHA_NAME, end].concat(), &[(b"auxl", 2, &[1])])), Some(want), "{end:?}");
    }
    assert_eq!(images(&file(b"urn:mpeg:mpegB:cicp:systems:auxiliary:depth\0", &[(b"auxl", 2, &[1])])), Some(vec![1]));
}

/// An RGB ICC profile (version 2.1, XYZ connection space) with one lookup table of two grid points,
/// `tag`: `A2B0` for the perceptual intent, `A2B2` for saturation.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn one_table_profile(tag: &[u8; 4]) -> Vec<u8> {
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D].map(u32::to_be_bytes).concat();
    let mut lut = b"mft2\0\0\0\0\x03\x03\x02\0".to_vec();
    // The identity matrix, as s15Fixed16 numbers, then two entries for each input and output curve.
    lut.extend([1u32, 0, 0, 0, 1, 0, 0, 0, 1].iter().flat_map(|v| (v << 16).to_be_bytes()));
    lut.extend([0, 2, 0, 2]);
    lut.extend([0, 0, 0xFF, 0xFF].repeat(3));
    for corner in 0..8u16 {
        lut.extend([corner >> 2 & 1, corner >> 1 & 1, corner & 1].iter().flat_map(|on| (on * 0x7000).to_be_bytes()));
    }
    lut.extend([0, 0, 0xFF, 0xFF].repeat(3));
    // The header, a tag table of two entries, and their data.
    let table_at = 128 + 4 + 2 * 12;
    let white_at = table_at + lut.len();
    let size = white_at + 8 + d50.len();
    let mut icc = vec![0; 128];
    icc[..4].copy_from_slice(&(size as u32).to_be_bytes());
    icc[8..10].copy_from_slice(&[2, 0x10]);
    icc[12..24].copy_from_slice(b"mntrRGB XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..80].copy_from_slice(&d50);
    icc.extend(2u32.to_be_bytes());
    for (tag, at, len) in [(tag, table_at, lut.len()), (b"wtpt", white_at, 8 + d50.len())] {
        icc.extend(tag);
        icc.extend((at as u32).to_be_bytes());
        icc.extend((len as u32).to_be_bytes());
    }
    icc.extend(lut);
    icc.extend(b"XYZ \0\0\0\0");
    icc.extend(d50);
    icc
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn a_profile_without_a_colorimetric_table_uses_its_perceptual_one() {
    use vectorcraft_color::cms::{IccProfile, Intent, ProfileKind};
    let with = |nclx, icc| decoded(&tones(&Parts { nclx: Some(nclx), icc, ..Parts::default() }));
    let wide = with((9, 13), None);
    assert_ne!(wide, with((1, 13), None), "the nclx box is applied");
    // `A2B0` is the default for a missing table, and the profile wins over the `nclx` box.
    let icc = one_table_profile(b"A2B0");
    let profile = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(profile.kind == ProfileKind::Rgb);
    assert!(profile.to_srgb_into(&[0.5; 3], Intent::RelativeColorimetric).is_none());
    let shown = with((9, 13), Some(&icc[..]));
    assert_eq!(shown, with((1, 13), Some(&icc[..])), "whatever the nclx box says");
    for ((x, y), tone) in centers(32).into_iter().zip(TONE_VALUES) {
        let want = profile.to_srgb_into(&tone.map(|v| f32::from(v) / 255.0), Intent::Perceptual).unwrap();
        let want = want.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        let got = shown.get_pixel(x, y).0;
        assert!(close(got, [want[0], want[1], want[2], 255], 3), "({x}, {y}): {got:?} != {want:?}");
    }
    // A table for the saturation intent alone converts nothing, so the `nclx` box counts.
    let icc = one_table_profile(b"A2B2");
    let profile = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(profile.to_srgb_into(&[0.5; 3], Intent::Saturation).is_some());
    assert_eq!(with((9, 13), Some(&icc[..])), wide);
}

/// A file with a grid of one tile, the picture of `tones.avif`, and an item that is no part of the
/// image. `property` goes to the grid (item 1), its tile (2) or the other item (3).
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn one_tile(property: Vec<u8>, item: u16) -> Vec<u8> {
    let properties = [ispe(32, 32), bx(b"av1C", &[&[0x81, 0x20, 0, 0]]), property];
    let own = |id: u16, props: &'static [u8]| if id == item { props } else { &props[..props.len() - 1] };
    let items: [Item; 3] = [
        (1, b"grid", &[0, 0, 0, 0, 0, 32, 0, 32], own(1, &[1, 3])),
        (2, b"av01", picture(), own(2, &[1, 2, 3])),
        (3, b"av01", picture(), own(3, &[1, 2, 3])),
    ];
    container(&items, &properties, &[(b"dimg", 1, &[2])])
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn a_grid_without_color_information_takes_its_tiles_profile() {
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::DISPLAY_P3).unwrap();
    let plain = decoded(&tones(&Parts::default()));
    let profiled = decoded(&tones(&Parts { icc: Some(&icc), ..Parts::default() }));
    assert_ne!(profiled, plain, "the profile is applied");
    for (item, want) in [(1, &profiled), (2, &profiled), (3, &plain)] {
        assert_eq!(&decoded(&one_tile(bx(b"colr", &[b"prof", &icc]), item)), want, "item {item}");
    }
    // A single picture doesn't take the profile of a tile of its alpha image.
    let alpha_grid = |tile: &[u8]| {
        let auxiliary = bx(b"auxC", &[&FULL, b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha\0"]);
        let properties = [ispe(32, 32), bx(b"av1C", &[&[0x81, 0x20, 0, 0]]), auxiliary, bx(b"colr", &[b"prof", &icc])];
        let items: [Item; 3] = [(1, b"av01", picture(), &[1, 2]), (2, b"av01", picture(), tile), (3, b"grid", &[0, 0, 0, 0, 0, 32, 0, 32], &[1, 3])];
        decoded(&container(&items, &properties, &[(b"dimg", 3, &[2]), (b"auxl", 3, &[1])]))
    };
    assert_eq!(alpha_grid(&[1, 2, 4]), alpha_grid(&[1, 2]));
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn layered_images_are_refused() {
    for kind in [b"lsel", b"a1op", b"a1lx"] {
        for (item, refused) in [(1, true), (2, true), (3, false)] {
            let result = super::avifread::decode(&one_tile(bx(kind, &[&[0; 7]]), item), MAX_RASTER_ALLOC);
            let e = result.err().unwrap_or_default();
            assert_eq!(e.contains("holds a kind of image that can't be read"), refused, "{kind:?} of item {item}: {e}");
            assert_eq!(e.is_empty(), !refused, "{kind:?} of item {item}: {e}");
        }
    }
}

/// The grid is what is shown: a tile's own alpha image isn't read, here one that can't be.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn an_alpha_image_of_a_grids_tile_is_not_decoded() {
    let file = grids(&Grids { color: 2, alpha: 0, tile: 32, tile_alpha: true });
    let (image, _) = super::avifread::decode(&file, MAX_RASTER_ALLOC).unwrap();
    assert_eq!(image.get_pixel(24, 24).0[3], 255);
}

/// The gray tone (128 in the file) of [`tones`] with `nclx` color primaries and transfer.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn gray(primaries: u16, transfer: u16) -> u8 {
    let [r, g, b, _] = decoded(&tones(&Parts { nclx: Some((primaries, transfer)), ..Parts::default() })).get_pixel(24, 24).0;
    assert!(r.abs_diff(g) <= 1 && g.abs_diff(b) <= 1, "gray stays gray: {r} {g} {b}");
    g
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn nclx_transfer_curves_are_undone() {
    for primaries in [1, 9] {
        // 128 through the BT.709 curve is 0.2615 of linear light, 140 on the sRGB curve.
        for transfer in [1, 6, 14, 15] {
            let got = gray(primaries, transfer);
            assert!(got.abs_diff(140) <= 1, "primaries {primaries}, transfer {transfer}: {got}");
        }
        assert!(gray(primaries, 13).abs_diff(128) <= 1, "primaries {primaries}, the sRGB curve");
        assert!(gray(primaries, 8).abs_diff(188) <= 1, "primaries {primaries}, linear samples");
    }
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn an_icc_profile_wins_over_nclx_but_not_over_hdr() {
    use vectorcraft_color::cms;
    let icc = cms::icc_bytes(cms::DISPLAY_P3).unwrap();
    let with = |nclx, icc| decoded(&tones(&Parts { nclx, icc, ..Parts::default() }));
    let profiled = with(None, Some(&icc[..]));
    assert_ne!(profiled, with(None, None), "the profile is applied");
    // The profile describes the samples, whatever primaries and curve the `nclx` box names.
    for nclx in [(9, 13), (9, 1), (1, 8)] {
        assert_eq!(with(Some(nclx), Some(&icc[..])), profiled, "nclx {nclx:?}");
    }
    // PQ and HLG samples come as linear light: the profile must not convert them again.
    for transfer in [16, 18] {
        let hdr = with(Some((9, transfer)), None);
        assert_ne!(hdr, with(Some((9, 13)), None), "transfer {transfer}");
        assert_eq!(with(Some((9, transfer)), Some(&icc[..])), hdr, "transfer {transfer}");
    }
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn damaged_and_oversized_files_are_refused() {
    let message = |bytes: &[u8]| load::raster_image(bytes).err().map(|e| e.to_string()).unwrap_or_default();
    // libavif gives an image sequence a primary still item, its first frame, which is read; a
    // sequence without one is refused by the decoder.
    let first = decoded(SEQUENCE);
    assert_eq!(first.dimensions(), (16, 16));
    assert_eq!(first.get_pixel(8, 8).0, [255, 0, 0, 255]);
    let mut without_still = SEQUENCE.to_vec();
    let meta = without_still.windows(4).position(|w| w == b"meta").unwrap();
    without_still[meta..meta + 4].copy_from_slice(b"free");
    assert!(message(&without_still).contains("holds a kind of image that can't be read"), "{}", message(&without_still));
    for cut in [40, QUADRANTS.len() / 2, QUADRANTS.len() - 8] {
        assert!(message(&QUADRANTS[..cut]).contains("the AVIF file can't be read"), "cut at {cut}: {}", message(&QUADRANTS[..cut]));
    }
    // The pixel allowance is checked from the declared size before any picture is decoded.
    let too_large = super::avifread::decode(GRID, 128 * 128 * 4 - 1).unwrap_err();
    assert!(too_large.contains("too large to draw"), "{too_large}");
    assert!(super::avifread::decode(GRID, MAX_RASTER_ALLOC).is_ok());
}

#[cfg(not(all(feature = "avif", not(target_arch = "wasm32"))))]
#[test]
fn a_build_without_the_decoder_refuses_avif() {
    let e = load::raster_image(QUADRANTS).err().map(|e| e.to_string()).unwrap_or_default();
    assert!(e.contains("AVIF images can't be opened in this build"), "{e}");
}
