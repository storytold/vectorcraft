//! PSD and PSB files' merged image, by color mode, depth and compression, its transparency and profile,
//! and damaged files refused without a panic.

use super::load::raster_image;
use super::psdread::decode;
use super::*;
use vectorcraft_doc::ImageBlob;

include!("../../engine/src/tests/support/cmd/fileio/tests_psdread_readers.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_psdread_public.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_psdread_import.rs");

#[test]
fn layered_tiff_resource_scan_respects_allocation_allowance() {
    let bytes = layered_tiff(&[240, 32, 16, 128], &[255, 255, 255, 255, 247, 143, 135, 255]);
    let ((flat, _), tags) = vectorcraft_doc::decode::decode_tiff_with_photoshop_layers(&bytes, 1 << 30).unwrap();
    let flat = flat.to_rgb8();
    let tags = tags.unwrap();
    let resources = tiff_resource(true, 2000, b"Path", &[1, 2, 3]);
    let recover = |layers: &[u8], resources: Option<&[u8]>, allowance| psdread::tiff_layer_transparency(&flat, layers, resources, allowance);
    let recovered = recover(&tags.layers, Some(&resources), 1 << 30).unwrap();
    assert_eq!(recovered.get_pixel(1, 0).0, [240, 32, 16, 128]);
    assert!(recover(&tags.layers, Some(&resources), 0).is_none());
    // Leave enough room for the canvas and tags, but none for decoded layer planes.
    let used = flat.len() as u64 / 3 * 7 + resources.len() as u64 + tags.layers.len() as u64 * 32;
    assert!(recover(&tags.layers, Some(&resources), used).is_none());
    assert!(recover(b"cut short", Some(&resources), 1 << 30).is_none());
}

#[test]
fn cmyk_psd_native_budget_keeps_the_rgba_fallback_available() {
    let bytes = psd(1, 4, (2, 1), 16, 4, &[], &[], &[], &raw(&[&[0xff; 4], &[0xff; 4], &[0xff; 4], &[0; 4]]));
    assert!(super::psdread::decode_cmyk(&bytes, 24).unwrap().is_none());
    assert_eq!(decode(&bytes, 24, naive).unwrap().into_raw(), [0, 0, 0, 255, 0, 0, 0, 255]);
    assert!(decode(&bytes, 1, naive).is_err());
}

/// PSD files and their layers are refused as too large when there isn't enough memory for their
/// samples, however they are compressed, or for the RGBA pixels made of them. A CMYK one isn't
/// read as RGB, without its inks.
#[test]
fn a_psd_without_the_memory_for_its_samples_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    // Two pixels of four inks: a sample is a row of its own.
    let samples = [191u8, 255, 127, 0, 63, 127, 223, 0];
    let zipped = {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, &samples).unwrap();
        z.finish().unwrap()
    };
    // PackBits: every row's byte count, 2, then its rows of one literal byte.
    let packed = [[0u8, 2].repeat(8), samples.iter().flat_map(|&v| [0, v]).collect()].concat();
    for (method, data) in [(0u16, samples.to_vec()), (1, packed), (2, zipped)] {
        let data = [method.to_be_bytes().to_vec(), data].concat();
        let file = psd(1, 4, (1, 2), 8, 4, &[], &[], &[], &data);
        let e = with_image_room(7, || raster_image(&file)).err().expect("refused");
        assert_eq!(e.to_string(), "the image is too large to read", "compression {method}");
        let read = with_image_room(8, || raster_image(&file)).unwrap();
        assert_eq!(read.blob.cmyk().unwrap().data, [64, 128, 192, 32, 0, 255, 128, 255], "compression {method}");
        let layer = |room| with_image_room(room, || super::psdread::layer_channel(&data, 8, 1, false, 8));
        assert_eq!(layer(7), Err("the image is too large to read".to_string()), "layer, compression {method}");
        assert_eq!(layer(8), Ok(samples.to_vec()), "layer, compression {method}");
        // The layer reader tries a plane again after a lack of memory, not after damaged data.
        assert!(super::psdread::no_memory(&layer(7).unwrap_err()), "compression {method}");
        let cut = super::psdread::layer_channel(&data[..6], 8, 1, false, 8);
        assert!(cut.is_err_and(|e| !super::psdread::no_memory(&e)), "compression {method}");
    }
    // Two gray pixels take 2 bytes, their RGBA pixels 8.
    let gray = psd(1, 1, (2, 1), 8, 1, &[], &[], &[], &raw(&[&[10, 200]]));
    let e = with_image_room(7, || raster_image(&gray)).err().expect("refused");
    assert_eq!(e.to_string(), "the PSD image is too large to read (2 × 1 pixels)");
    assert!(with_image_room(8, || raster_image(&gray)).is_ok());
}

#[test]
fn cmyk_psd_depth_and_compression_preserve_exact_samples() {
    for version in [1, 2] {
        for depth in [8, 16] {
            let values = if depth == 8 { [191u16, 127, 63, 223] } else { [0xcdef, 0x89ab, 0x4567, 0x0123] };
            let planes: Vec<Vec<u8>> = values.iter().map(|v| if depth == 8 { vec![*v as u8] } else { v.to_be_bytes().to_vec() }).collect();
            let uncompressed = planes.concat();
            for method in 0..=3u16 {
                let mut data = method.to_be_bytes().to_vec();
                match method {
                    0 => data.extend(&uncompressed),
                    1 => {
                        for p in &planes {
                            let count = (p.len() + 1) as u32;
                            if version == 2 { data.extend(count.to_be_bytes()) } else { data.extend((count as u16).to_be_bytes()) }
                        }
                        for p in &planes {
                            data.push((p.len() - 1) as u8);
                            data.extend(p);
                        }
                    }
                    _ => {
                        // One sample per row has the same bytes with or without prediction.
                        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                        std::io::Write::write_all(&mut z, &uncompressed).unwrap();
                        data.extend(z.finish().unwrap());
                    }
                }
                let bytes = psd(version, 4, (1, 1), depth, 4, &[], &[], &[], &data);
                let img = raster_image(&bytes).unwrap();
                assert!(img.blob.is_cmyk(), "version {version}, depth {depth}, compression {method}");
                assert_eq!(img.blob.is_cmyk16(), depth == 16);
                let decoded = craft_image_codecs::decode(&img.blob.bytes).unwrap();
                let expected: Vec<u8> =
                    values.iter().flat_map(|v| if depth == 8 { vec![255 - *v as u8] } else { (65535 - v).to_ne_bytes().to_vec() }).collect();
                assert_eq!(decoded.data(), expected);
                assert!(super::psdread::decode_cmyk(&bytes, 1).unwrap().is_none());
                assert!(super::psdread::decode_cmyk(&bytes[..bytes.len() - data.len() + 2], 1 << 30).is_err());
            }
        }
    }
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let saved = psd(1, 5, (1, 1), 8, 4, &[], &[], &[], &raw(&planes));
    assert!(raster_image(&saved).unwrap().blob.is_cmyk(), "a saved selection is not transparency");
    let alpha = psd(1, 5, (1, 1), 8, 4, &[], &[], &layer_count(-1, false), &raw(&planes));
    let img = raster_image(&alpha).unwrap();
    assert!(!img.blob.is_cmyk());
    assert_eq!(craft_image_codecs::decode(&img.blob.bytes).unwrap().to_rgba8()[3], 128);
}

/// The PNG a PSD file's merged image is kept as holds the clipping path the file names, and only a
/// text chunk within the size limit that reads as a path gives one back.
#[test]
fn the_kept_png_holds_the_clipping_path_within_bounds() {
    let img = raster_image(&red_psd(&triangle_resources())).unwrap();
    let (path, rule) = img.clip.clone().expect("the file's clipping path");
    assert_eq!(rule, craft_geom::FillRule::EvenOdd);
    assert_eq!(super::load::png_clip(&img.blob.bytes), Some(path));
    let plain = raster_image(&red_psd(&[])).unwrap();
    assert!(plain.clip.is_none() && super::load::png_clip(&plain.blob.bytes).is_none());
    let with = |text: String| vectorcraft_render::encode::png::with_text(plain.blob.bytes.to_vec(), &[("VectorCraft clip", text.into())]);
    assert_eq!(super::load::png_clip(&with("not a path".into())), None);
    assert_eq!(super::load::png_clip(&with(" ".repeat((16 << 20) + 1))), None, "a chunk past the limit is not read");
}

/// The merged image of an RGB file, PSD and PSB, 8 and 16 bits, with and without transparency, and
/// of an Indexed one keeps the file's color numbers and carries the profile the file embeds.
#[test]
fn rgb_merged_images_carry_the_embedded_profile() {
    let icc = swapped_rgb_profile();
    let r = icc_resource(&icc);
    let flat: [&[u8]; 3] = [&[200], &[40], &[90]];
    let wide: [&[u8]; 3] = [&[200, 200], &[40, 40], &[90, 90]];
    let clear: [&[u8]; 4] = [&[200], &[40], &[90], &[255]];
    let mut palette = vec![0; 768];
    (palette[1], palette[257], palette[513]) = (200, 40, 90);
    let files = [
        ("PSD", psd(1, 3, (1, 1), 8, 3, &[], &r, &[], &raw(&flat))),
        ("PSB", psd(2, 3, (1, 1), 8, 3, &[], &r, &[], &raw(&flat))),
        ("16 bits", psd(1, 3, (1, 1), 16, 3, &[], &r, &[], &raw(&wide))),
        ("transparency", psd(1, 4, (1, 1), 8, 3, &[], &r, &layer_count(-1, false), &raw(&clear))),
        ("Indexed", psd(1, 1, (1, 1), 8, 2, &palette, &r, &[], &raw(&[&[1]]))),
    ];
    for (what, f) in files {
        let (stored, px) = tagged_png(&raster_image(&f).unwrap().blob);
        assert!(stored.as_ref() == Some(&icc), "{what}: carries the profile");
        assert_eq!(px.get_pixel(0, 0).0, [200, 40, 90, 255], "{what}: keeps the numbers");
    }
}

/// The merged image of a Grayscale file, PSD and PSB, 8 and 16 bits, with and without transparency,
/// and of a Duotone one keeps the file's gray numbers and carries the gray profile the file embeds.
#[test]
fn gray_merged_images_carry_the_embedded_profile() {
    let icc = gray_profile(&[461]);
    let r = icc_resource(&icc);
    let flat: [&[u8]; 1] = [&[90, 200]];
    // Half transparent, 90 is stored on white as 90 × 128 / 255 + 127 = 172.
    let clear: [&[u8]; 2] = [&[172, 200], &[128, 255]];
    let files = [
        ("PSD", psd(1, 1, (2, 1), 8, 1, &[], &r, &[], &raw(&flat)), 255),
        ("PSB", psd(2, 1, (2, 1), 8, 1, &[], &r, &[], &raw(&flat)), 255),
        ("16 bits", psd(1, 1, (2, 1), 16, 1, &[], &r, &[], &raw(&[&[90, 90, 200, 200]])), 255),
        ("transparency", psd(1, 2, (2, 1), 8, 1, &[], &r, &layer_count(-1, false), &raw(&clear)), 128),
        ("Duotone", psd(1, 1, (2, 1), 8, 8, &[7; 40], &r, &[], &raw(&flat)), 255),
    ];
    for (what, f, alpha) in files {
        let blob = raster_image(&f).unwrap().blob;
        let (stored, px) = tagged_png(&blob);
        assert!(stored.as_ref() == Some(&icc), "{what}: carries the profile");
        let [left, right] = [0, 1].map(|x| px.get_pixel(x, 0).0);
        assert!(near(left, [90, 90, 90, alpha], 1), "{what}: keeps the numbers: {left:?}");
        assert_eq!(right, [200, 200, 200, 255], "{what}: keeps the numbers");
        // An opaque image has no alpha channel, so any color can colorize it.
        assert_eq!(blob.gray_source().map(|gray| gray.alpha), Some(alpha < 255), "{what}");
    }
}

/// The linear colors of a 32-bit RGB file get sRGB's curve, and the image carries a profile of that
/// curve and the primaries of the one the file embeds, here ProPhoto RGB, whose own gamma is 1.8,
/// and Display P3. Those of a Grayscale file and of a file whose profile has sRGB's primaries come
/// in as they do without one.
#[test]
fn thirty_two_bit_colors_keep_the_primaries_of_the_profile() {
    use vectorcraft_color::cms::{self, IccProfile, Intent};
    let resource_of = |name: &str| icc_resource(&cms::icc_bytes(name).unwrap());
    let [half, quarter] = [0.5f32, 0.25].map(f32::to_be_bytes);
    let rgb = |r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &quarter, &quarter]));
    let read = |f: &[u8]| {
        let (stored, px) = tagged_png(&raster_image(f).unwrap().blob);
        (stored.map(|icc| IccProfile::from_bytes(None, &icc).unwrap()), px.get_pixel(0, 0).0)
    };
    let shown = |p: &IccProfile, [r, g, b, a]: [u8; 4]| {
        let [r, g, b] = p.to_srgb(&[r, g, b].map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let [r, g, b] = [r, g, b].map(|v| (v * 255.0).round() as u8);
        [r, g, b, a]
    };
    // sRGB's curve gives 188 for a half and 137 for a quarter.
    let plain = [188, 137, 137, 255];
    let (none, px) = read(&rgb(&[]));
    assert!(none.is_none() && px == plain, "{px:?}");
    let (none, px) = read(&rgb(&resource_of(cms::SRGB)));
    assert!(none.is_none() && px == plain, "sRGB's primaries: {px:?}");
    let (p3, px) = read(&rgb(&resource_of(cms::DISPLAY_P3)));
    assert_eq!(px, plain, "Display P3: the numbers");
    // In sRGB's primaries, the linear color is (0.556, 0.240, 0.245).
    let got = shown(&p3.expect("a profile"), px);
    assert!(near(got, [197, 134, 136, 255], 1), "{got:?}");
    let (wide, px) = read(&rgb(&resource_of(cms::PROPHOTO_RGB)));
    assert_eq!(px, plain, "ProPhoto RGB: the numbers");
    let gray = shown(&wide.expect("a profile"), [188, 188, 188, 255]);
    assert!(near(gray, [188, 188, 188, 255], 1), "sRGB's curve, not a gamma of 1.8: {gray:?}");

    // The profile keeps the swapped colorants and uses a perceptual lookup table in place of the tone curves.
    let mut icc = swapped_rgb_profile();
    let lut = lookup_table(3, 3, vec![0; 24]);
    let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let mut tags = Vec::new();
    for tag in icc[132..132 + count * 12].as_chunks::<12>().0 {
        if !matches!(&tag[..4], b"rTRC" | b"gTRC" | b"bTRC") {
            tags.extend_from_slice(tag);
        }
    }
    tags.extend_from_slice(b"A2B0");
    tags.extend((icc.len() as u32).to_be_bytes());
    tags.extend((lut.len() as u32).to_be_bytes());
    icc[128..132].copy_from_slice(&((tags.len() / 12) as u32).to_be_bytes());
    icc[132..132 + tags.len()].copy_from_slice(&tags);
    icc.extend(lut);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    let original = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(original.to_srgb(&[1.0; 3], Intent::RelativeColorimetric).is_none(), "the perceptual table cannot serve the relative intent");
    let (rebuilt, px) = read(&rgb(&icc_resource(&icc)));
    assert_eq!(px, plain, "the encoded samples");
    let got = shown(&rebuilt.expect("a profile rebuilt from the colorants"), px);
    assert!(near(got, [137, 188, 137, 255], 1), "the swapped primaries: {got:?}");

    let gray = |r: &[u8]| raster_image(&psd(1, 1, (1, 1), 32, 1, &[], r, &[], &raw(&[&half]))).unwrap().blob;
    assert!(gray(&icc_resource(&gray_profile(&[461]))).bytes == gray(&[]).bytes, "linear grays");
}

/// A gray profile that is cut short, or one of another color space, is left out of a Grayscale file,
/// whose grays come in as sRGB ones.
#[test]
fn unusable_profiles_leave_gray_images_untagged() {
    let icc = gray_profile(&[461]);
    let make = |r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]));
    let plain = raster_image(&make(&[])).unwrap().blob;
    assert!(raster_image(&make(&icc_resource(&icc))).unwrap().blob.bytes != plain.bytes, "the profile is used");
    for (what, bad) in [("cut short", icc[..icc.len() - 1].to_vec()), ("RGB", swapped_rgb_profile()), ("CMYK", black_ink_only_profile())] {
        let blob = raster_image(&make(&icc_resource(&bad))).unwrap().blob;
        assert!(blob.bytes == plain.bytes, "{what}: the image without a profile");
    }
}

/// A profile that is cut short, of another class or color space, without its signature or too large
/// is left out, as are a grayscale file's RGB profile and, in a 32-bit file, one that has its colors
/// in a table alone: the image comes in as it does without a profile.
#[test]
fn unusable_profiles_leave_the_merged_image_untagged() {
    let icc = swapped_rgb_profile();
    let with = |at: usize, v: &[u8]| {
        let mut p = icc.clone();
        p[at..at + v.len()].copy_from_slice(v);
        p
    };
    let sized = |len: usize| {
        let mut p = icc.clone();
        p.resize(len, 0);
        p[..4].copy_from_slice(&(len as u32).to_be_bytes());
        p
    };
    let flat: [&[u8]; 3] = [&[200], &[40], &[90]];
    let rgb = |r: &[u8]| psd(1, 3, (1, 1), 8, 3, &[], r, &[], &raw(&flat));
    let bad = [
        ("cut short", icc[..icc.len() - 1].to_vec()),
        ("header only", icc[..100].to_vec()),
        ("empty", vec![]),
        ("device link", with(12, b"link")),
        ("abstract", with(12, b"abst")),
        ("CMYK", with(16, b"CMYK")),
        ("GRAY", with(16, b"GRAY")),
        ("no signature", with(36, b"none")),
        ("no tags", with(128, &[0; 4])),
        ("10 MiB", sized(10 << 20)),
        ("over 16 MiB", sized((16 << 20) + 1)),
    ];
    let plain = raster_image(&rgb(&[])).unwrap().blob;
    for (what, p) in bad {
        let blob = raster_image(&rgb(&icc_resource(&p))).unwrap_or_else(|e| panic!("{what}: {e}")).blob;
        assert!(blob.bytes == plain.bytes, "{what}: the image without a profile");
    }
    let half = 0.5f32.to_be_bytes();
    for (what, icc, make) in [
        ("grayscale", icc, &(|r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]))) as &dyn Fn(&[u8]) -> Vec<u8>),
        ("32 bits", one_way_rgb_profile(), &|r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &half, &half]))),
    ] {
        let [tagged, plain] = [icc_resource(&icc), vec![]].map(|r| raster_image(&make(&r)).unwrap().blob);
        assert!(tagged.bytes == plain.bytes, "{what}: the image without a profile");
    }
}

#[test]
fn a_cmyk_file_with_tagged_transparency_is_not_read_as_opaque_inks() {
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let file = |layers: &[u8]| psd(1, 5, (1, 1), 8, 4, &[], &[], layers, &raw(&planes));
    let read = |f: &[u8]| super::psdread::decode_cmyk(f, 1 << 30).unwrap();
    assert!(read(&file(&tagged_layers(1, &[(b"8BIM", b"Mt32", &[])], false))).is_none());
    // The fifth channel of a file without the tag is a saved selection.
    assert!(read(&file(&tagged_layers(1, &[], false))).is_some());
}

/// The merged image of a CMYK file with transparency converts its inks through the CMYK profile the
/// file embeds, and through the active color settings with a damaged one or none.
#[test]
fn cmyk_with_transparency_converts_through_the_embedded_profile() {
    let icc = black_ink_only_profile();
    // All cyan, then black ink at 128 of 255 (L 49.8, sRGB gray 118), then nothing.
    let planes: [&[u8]; 5] = [&[0, 255, 255], &[255; 3], &[255; 3], &[255, 127, 255], &[255, 255, 0]];
    let make = |r: &[u8]| psd(1, 5, (3, 1), 8, 4, &[], r, &layer_count(-1, false), &raw(&planes));
    let read = |r: &[u8]| tagged_png(&raster_image(&make(r)).unwrap().blob);
    let (stored, px) = read(&icc_resource(&icc));
    assert_eq!(stored, None, "the pixels are sRGB");
    let [cyan, gray, clear] = [0, 1, 2].map(|x| px.get_pixel(x, 0).0);
    assert!(near(cyan, [255; 4], 1), "the profile's cyan prints nothing: {cyan:?}");
    assert!(near(gray, [118, 118, 118, 255], 2), "{gray:?}");
    assert_eq!(clear[3], 0);
    let (_, active) = read(&[]);
    assert!(active.get_pixel(0, 0).0[0] < 128, "cyan in the active settings: {:?}", active.get_pixel(0, 0));
    let mut broken = icc.clone();
    broken[36] = b'x';
    for (what, bad) in [("no signature", broken), ("cut short", icc[..icc.len() - 1].to_vec()), ("RGB", swapped_rgb_profile())] {
        assert!(read(&icc_resource(&bad)).1 == active, "{what}: the active settings");
    }
}
