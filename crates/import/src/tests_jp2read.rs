//! JPEG 2000 pixels, palettes, channels and resolution from original synthetic fixtures.

use super::*;

include!("../../engine/src/tests/support/cmd/fileio/tests_jp2read.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_jp2read_public.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_jp2read_import.rs");

#[test]
fn malformed_resolution_and_image_data_are_bounded() {
    let good = res(b"resc", 30000, 15000);
    let mut zero = res(b"resd", 15000, 15000);
    zero[10..12].copy_from_slice(&0u16.to_be_bytes());
    let got = ppi::resolution(&with_resolution(&[good.clone(), zero])).unwrap();
    assert!((got.0 - 150.0).abs() < 0.01 && (got.1 - 300.0).abs() < 0.01);
    let short = boxed(b"resd", &[0; 9]);
    assert!(ppi::resolution(&with_resolution(&[good.clone(), short])).unwrap().0 > 149.0);
    assert_eq!(ppi::resolution(&with_resolution(&[boxed(b"resc", &[0; 9])])), Some((72.0, 72.0)));
    let mut over = good.clone();
    over[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(ppi::resolution(&with_resolution(&[over])), Some((72.0, 72.0)));
    let mut outer_over = JP2.to_vec();
    let jp2h = outer_over.windows(4).position(|w| w == b"jp2h").unwrap() - 4;
    outer_over[jp2h..jp2h + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(ppi::resolution(&outer_over), Some((72.0, 72.0)));
    let mut extended = Vec::from(1u32.to_be_bytes());
    extended.extend(b"resd");
    extended.extend(26u64.to_be_bytes());
    extended.extend(&res(b"resd", 15000, 30000)[8..]);
    assert!(ppi::resolution(&with_resolution(&[extended])).unwrap().0 > 299.0);
    let mut to_end = res(b"resd", 15000, 30000);
    to_end[..4].copy_from_slice(&0u32.to_be_bytes());
    assert!(ppi::resolution(&with_resolution(&[to_end])).unwrap().0 > 299.0);
    for bytes in [&JP2[..12], &RAW[..4], &JP2[..JP2.len() - 5]] {
        assert!(load::raster_image(bytes).is_err());
    }
    assert!(super::jp2read::decode(JP2, 8).is_err());
    // RGBA (16 bytes) and the float component planes (48 bytes) each fit;
    // their concurrent allocation with samples and scratch does not.
    assert!(super::jp2read::decode(JP2, 80).unwrap_err().contains("too large to draw"));
    let mut huge = RAW.to_vec();
    huge[8..12].copy_from_slice(&100_000u32.to_be_bytes());
    huge[12..16].copy_from_slice(&100_000u32.to_be_bytes());
    assert!(load::raster_image(&huge).is_err());
    let mut jpx = JP2.to_vec();
    jpx.extend(boxed(b"jp2c", RAW));
    assert!(load::raster_image(&jpx).err().unwrap().to_string().contains("unsupported color space or JPX content"));
    let mut layered = JP2.to_vec();
    layered.extend(boxed(b"jpch", &[]));
    assert!(load::raster_image(&layered).err().unwrap().to_string().contains("unsupported color space or JPX content"));
    let mut wrapped = JP2.to_vec();
    wrapped.extend(boxed(b"asoc", &boxed(b"jp2c", RAW)));
    assert!(load::raster_image(&wrapped).err().unwrap().to_string().contains("unsupported color space or JPX content"));
}

#[test]
fn compatible_jpx_brand_alone_keeps_checker_pixels() {
    let mut branded = JP2.to_vec();
    branded[12..16].copy_from_slice(&24u32.to_be_bytes());
    branded.splice(32..32, b"jpx ".iter().copied());
    assert_eq!(pixels(&branded), COLORS);
}

#[test]
fn codestream_component_count_bounds_decode_planes() {
    // Enough for the decoder's records of 3 components (83,448 bytes), not of 20 (over 500,000).
    const ALLOWANCE: u64 = 200_000;
    assert_eq!(super::jp2read::decode(RAW, ALLOWANCE).unwrap().0.pixels().map(|p| p.0).collect::<Vec<_>>(), COLORS);
    let mut many = RAW.to_vec();
    let component = many[42..45].to_vec();
    many.splice(42..42, component.repeat(17));
    many[4..6].copy_from_slice(&98u16.to_be_bytes()); // 38 + 3 * 20
    many[40..42].copy_from_slice(&20u16.to_be_bytes());
    assert!(super::jp2read::decode(&many, ALLOWANCE).unwrap_err().contains("too large to draw"));
    many[0..4].copy_from_slice(&[0, 0, 0, 0]);
    assert!(super::jp2read::decode(&many, ALLOWANCE).unwrap_err().contains("can't be read"));
}

fn with_header_boxes(extra: &[Vec<u8>]) -> Vec<u8> {
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    let mut children = header.to_vec();
    children.extend(extra.concat());
    super::jp2read::boxes(JP2)
        .map(|(ty, data)| if ty == b"jp2h" { boxed(b"jp2h", &children) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>()
        .concat()
}

#[test]
fn channel_definitions_must_cover_every_channel() {
    // (channel, type, association): color channels 1 to 3, an opacity channel (type 1).
    let cdef = |defs: &[[u16; 3]]| {
        let mut data = (defs.len() as u16).to_be_bytes().to_vec();
        data.extend(defs.iter().flatten().flat_map(|v| v.to_be_bytes()));
        boxed(b"cdef", &data)
    };
    assert_eq!(pixels(&with_header_boxes(&[cdef(&[[0, 0, 1], [1, 0, 2], [2, 0, 3]])])), COLORS);
    // Channel 0 as green and channel 1 as red swap the two.
    let swapped = [[0, 255, 0, 255], [255, 0, 0, 255], [0, 0, 255, 255], [255; 4]];
    assert_eq!(pixels(&with_header_boxes(&[cdef(&[[0, 0, 2], [1, 0, 1], [2, 0, 3]])])), swapped);
    for defs in [
        vec![[0, 0, 1]],
        vec![[0, 0, 1], [1, 0, 2], [2, 1, 0]],
        vec![[0, 0, 1], [1, 0, 2], [2, 0, 3], [3, 1, 0]],
        // Opacity first, a premultiplied opacity, a repeated color, an unassociated color.
        vec![[0, 1, 0], [1, 0, 1], [2, 0, 2]],
        vec![[0, 0, 1], [1, 0, 2], [2, 2, 0]],
        vec![[0, 0, 1], [1, 0, 1], [2, 0, 3]],
        vec![[0, 0, 1], [1, 0, 2], [2, 0, 0]],
    ] {
        assert!(load::raster_image(&with_header_boxes(&[cdef(&defs)])).err().unwrap().to_string().contains("can't be read"), "{defs:?}");
    }
    // A second definition box, and a second header, are refused.
    let full = cdef(&[[0, 0, 1], [1, 0, 2], [2, 0, 3]]);
    assert!(load::raster_image(&with_header_boxes(&[full.clone(), cdef(&[[0, 0, 1]])])).err().unwrap().to_string().contains("can't be read"));
    let mut two_headers = JP2.to_vec();
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    two_headers.extend(boxed(b"jp2h", header));
    assert!(load::raster_image(&two_headers).err().unwrap().to_string().contains("can't be read"));
}

#[test]
fn palette_needs_one_mapping_per_column() {
    // 256 entries of three 8-bit columns, entry i being (i, i, i).
    let mut palette = vec![1, 0, 3, 7, 7, 7];
    palette.extend((0..=255u8).flat_map(|i| [i; 3]));
    let pclr = boxed(b"pclr", &palette);
    let mut deep = vec![1, 0, 3, 7, 7, 31];
    deep.extend((0..=255u8).flat_map(|i| [i, i, 0, 0, 0, i]));
    let deep = boxed(b"pclr", &deep);
    let cmap = |entries: &[[u8; 4]]| boxed(b"cmap", &entries.concat());
    // Each component through its own column gives the same pixels.
    let mapped = with_header_boxes(&[pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 0, 0]])]);
    assert_eq!(pixels(&mapped), COLORS);
    // 1,024 rows of 22 8-byte values and a 24-byte list each (204,800 bytes) pass a 200,000-byte allowance. The 256
    // rows of three values above (12,288 bytes) and the decoder's own records (83,448 bytes) fit in it.
    const ALLOWANCE: u64 = 200_000;
    let mut long = vec![4, 0, 22];
    long.extend([7; 22]);
    long.extend([0; 22 * 1024]);
    let columns: Vec<_> = (0..22).map(|column| [0, 0, 1, column]).collect();
    let long = with_header_boxes(&[boxed(b"pclr", &long), cmap(&columns)]);
    assert!(super::jp2read::decode(&long, ALLOWANCE).unwrap_err().contains("too large to draw"));
    assert_eq!(super::jp2read::decode(&mapped, ALLOWANCE).unwrap().0.pixels().map(|p| p.0).collect::<Vec<_>>(), COLORS);
    for extra in [
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 2], [0, 0, 1, 0]])],
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 9, 1, 2]])],
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 3]])],
        vec![pclr.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1]])],
        // A 32-bit column.
        vec![deep.clone(), cmap(&[[0, 0, 1, 0], [0, 1, 1, 1], [0, 2, 1, 2]])],
    ] {
        assert!(load::raster_image(&with_header_boxes(&extra)).err().unwrap().to_string().contains("can't be read"));
    }
}

#[test]
fn tile_grid_is_bounded_before_decoding() {
    let tiled = |size: u32, tile: u32| {
        let mut file = RAW.to_vec();
        file[8..12].copy_from_slice(&size.to_be_bytes());
        file[12..16].copy_from_slice(&size.to_be_bytes());
        file[24..28].copy_from_slice(&tile.to_be_bytes());
        file[28..32].copy_from_slice(&tile.to_be_bytes());
        file
    };
    // 1,000 × 1,000 one-pixel tiles are more than a codestream can number.
    assert!(super::jp2read::decode(&tiled(1000, 1), MAX_RASTER_ALLOC).unwrap_err().contains("can't be read"));
    assert!(super::jp2read::decode(&tiled(2, 0), MAX_RASTER_ALLOC).unwrap_err().contains("can't be read"));
    // 255 × 255 one-pixel tiles of three components need more than this allowance before decoding.
    assert!(super::jp2read::decode(&tiled(255, 1), 1 << 20).unwrap_err().contains("too large to draw"));
}

#[test]
fn cielab_images_are_refused() {
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    // Enumerated color space 14, CIELab, with its default range and offset.
    let children = super::jp2read::boxes(header)
        .map(|(ty, data)| if ty == b"colr" { boxed(b"colr", &[1, 0, 0, 0, 0, 0, 14]) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>();
    let file = super::jp2read::boxes(JP2)
        .map(|(ty, data)| if ty == b"jp2h" { boxed(b"jp2h", &children.concat()) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>()
        .concat();
    assert!(load::raster_image(&file).err().unwrap().to_string().contains("unsupported color space"));
}

/// The image `bytes` is stored as, with the profile it carries.
fn stored(bytes: &[u8]) -> craft_image_codecs::Image {
    craft_image_codecs::decode(&load::raster_image(bytes).unwrap().blob.bytes).unwrap()
}

/// The colors `img` shows, in sRGB.
fn shown(img: &craft_image_codecs::Image) -> Vec<[u8; 4]> {
    vectorcraft_doc::source_icc::shown_rgba8(img).as_chunks::<4>().0.to_vec()
}

/// The file's numbers are stored unchanged with its profile, and show as the profile's colors.
#[test]
fn an_embedded_rgb_profile_is_stored_with_the_files_numbers() {
    let icc = exchanged_srgb();
    let img = stored(&with_profile(&icc));
    assert_eq!(img.icc.as_deref(), Some(&icc[..]));
    assert_eq!(img.to_rgba8(), COLORS.concat());
    assert_eq!(shown(&img), COLORS.map(|[r, g, b, a]| [g, r, b, a]));
    // Primaries outside sRGB keep their numbers, and white is white.
    let wide = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap();
    let img = stored(&with_profile(&wide));
    assert_eq!(img.icc.as_deref(), Some(&wide[..]));
    assert_eq!(img.to_rgba8(), COLORS.concat());
    assert_eq!(shown(&img).last(), Some(&[255; 4]));
    // A profile with a perceptual table alone, which shows the red of a color as its lightness.
    let perceptual = super::tests_psdread::perceptual_only(super::tests_psdread::one_way_rgb_profile());
    let img = stored(&with_profile(&perceptual));
    assert_eq!(img.icc.as_deref(), Some(&perceptual[..]));
    assert_eq!(img.to_rgba8(), COLORS.concat());
    assert_eq!(shown(&img), COLORS.map(|[r, _, _, a]| [r, r, r, a]));
    // Without a profile there is none to store.
    let plain = stored(JP2);
    assert_eq!((plain.icc.as_deref(), plain.to_rgba8()), (None, COLORS.concat()));
}

/// A profile that no image can be tagged with, as it is longer than its header says, converts the
/// file's numbers to sRGB, with its perceptual table when it has no colorimetric one. A file whose
/// profile has a saturation table alone is refused.
#[test]
fn a_profile_that_cannot_be_stored_converts_the_files_numbers() {
    let perceptual = super::tests_psdread::perceptual_only(super::tests_psdread::one_way_rgb_profile());
    let img = stored(&with_profile(&[&perceptual[..], &[0; 4]].concat()));
    assert_eq!(img.icc, None);
    assert_eq!(img.to_rgba8(), COLORS.map(|[r, _, _, a]| [r, r, r, a]).concat());
    let mut saturation = perceptual;
    assert_eq!(&saturation[132..136], b"A2B0");
    saturation[132..136].copy_from_slice(b"A2B2");
    assert!(load::raster_image(&with_profile(&saturation)).err().unwrap().to_string().contains("unsupported color space"));
}

/// A texture has no profile, so it holds the colors its image shows.
#[test]
fn a_texture_holds_the_colors_the_image_shows() {
    let tagged = load::texture_image(&with_profile(&exchanged_srgb())).unwrap();
    assert_ne!(tagged, load::texture_image(JP2).unwrap());
    // The checker with red and green exchanged by its channel definitions.
    let cdef = boxed(b"cdef", &[0, 3, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 1, 0, 2, 0, 0, 0, 3]);
    assert_eq!(tagged, load::texture_image(&with_header_boxes(&[cdef])).unwrap());
}

#[test]
fn embedded_srgb_profile_keeps_checker_pixels() {
    let file = with_profile(&vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap());
    assert_eq!(pixels(&file), COLORS);
    // A profile past 4 MiB is refused before the decoder reads the file.
    let mut big = vec![2, 0, 0];
    big.resize(3 + 4 * 1024 * 1024 + 1, 0);
    assert!(super::jp2read::decode(&with_header_boxes(&[boxed(b"colr", &big)]), MAX_RASTER_ALLOC).unwrap_err().contains("unsupported color space"));
}
