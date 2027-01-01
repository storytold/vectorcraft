//! Reading Photoshop documents (#918): the merged image of every colour mode, depth and
//! compression, PSB files, transparency, the resolution, the clipping path, and damaged files
//! refused without a panic.

use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};

use super::psdread::{clipping_path, decode, is_psd, resolution};
use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_psdread.rs");
include!("../../../../engine/src/tests/support/cmd/fileio/tests_psdread_public.rs");

fn pixels(f: &[u8]) -> Vec<[u8; 4]> {
    decode(f, 1 << 30, naive).unwrap().pixels().map(|p| p.0).collect()
}

/// Reads one image through the real file-open or linked-place command and checks the decoded alpha.
fn assert_tiff_layer_alpha(bytes: &[u8], linked_path: Option<&str>, expected: &[u8]) {
    let mut session = Session::new();
    let id = if let Some(path) = linked_path {
        session.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        let result = session.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        let id = NodeId(result["ids"][0].as_u64().unwrap());
        let NodeKind::Image(image) = &session.doc().unwrap().doc.node(id).unwrap().kind else { panic!("a linked image") };
        assert!(image.link.is_some());
        id
    } else {
        session.execute("document.open", &json!({"name": "layered.tif", "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        session.doc().unwrap().doc.layers[0].children().unwrap()[0].id
    };
    let doc = &session.doc().unwrap().doc;
    let NodeKind::Image(image) = &doc.node(id).unwrap().kind else { panic!("an image") };
    let blob = doc.images.get(&image.key).unwrap();
    let decoded = craft_image_codecs::decode(&blob.bytes).unwrap().to_rgba8();
    assert_eq!(decoded.as_chunks::<4>().0.iter().map(|pixel| pixel[3]).collect::<Vec<_>>(), expected);
}

#[test]
fn layered_tiff_layer_alpha_is_restored_only_for_matching_white_composite() {
    let layer = [
        17, 29, 41, 0, // fully transparent
        240, 32, 16, 128, // partially transparent
        12, 200, 70, 255, // opaque
    ];
    let composite = [255, 255, 255, 255, 255, 255, 255, 255, 247, 143, 135, 255, 12, 200, 70, 255];
    let matching = layered_tiff(&layer, &composite);
    assert_tiff_layer_alpha(&matching, None, &[0, 0, 128, 255]);

    let dir = vectorcraft_testkit::TempDir::new("layered-tiff-alpha");
    let path = write_file(&dir, "matching.tif", &matching);
    assert_tiff_layer_alpha(&matching, Some(&path), &[0, 0, 128, 255]);

    let mut different_composite = composite;
    different_composite[4] ^= 1;
    let mismatch = layered_tiff(&layer, &different_composite);
    assert_tiff_layer_alpha(&mismatch, None, &[255, 255, 255, 255]);
    let path = write_file(&dir, "mismatch.tif", &mismatch);
    assert_tiff_layer_alpha(&mismatch, Some(&path), &[255, 255, 255, 255]);
}

#[test]
fn layered_tiff_named_clip_preserves_composite_in_both_resource_byte_orders() {
    let layer = [240, 32, 16, 128];
    let composite = [255, 255, 255, 255, 247, 143, 135, 255];
    let dir = vectorcraft_testkit::TempDir::new("layered-tiff-clip");
    for little in [false, true] {
        // Odd data and even name lengths exercise both padding fields before the named clip.
        let preceding = tiff_resource(little, 2000, b"Path", &[1, 2, 3]);
        let clipped = [preceding.clone(), tiff_resource(little, 2999, b"", b"\x04Path\0\0\0\0\0\0")].concat();
        for (resources, expected) in [(Vec::new(), &[0, 128][..]), (preceding, &[0, 128][..]), (clipped, &[255, 255][..])] {
            let bytes = layered_tiff_with_resources(&layer, &composite, Some(&resources));
            assert_tiff_layer_alpha(&bytes, None, expected);
            let path = write_file(&dir, "clip.tif", &bytes);
            assert_tiff_layer_alpha(&bytes, Some(&path), expected);
        }
    }
}

#[test]
fn layered_tiff_unreadable_resources_preserve_composite() {
    for little in [false, true] {
        let resource = tiff_resource(little, 2000, b"Path", &[1, 2, 3]);
        for end in 1..resource.len() {
            let bytes = layered_tiff_with_resources(&[240, 32, 16, 128], &[255, 255, 255, 255, 247, 143, 135, 255], Some(&resource[..end]));
            assert_tiff_layer_alpha(&bytes, None, &[255, 255]);
        }
        let mut unknown = resource;
        unknown[..4].copy_from_slice(b"????");
        let bytes = layered_tiff_with_resources(&[240, 32, 16, 128], &[255, 255, 255, 255, 247, 143, 135, 255], Some(&unknown));
        assert_tiff_layer_alpha(&bytes, None, &[255, 255]);
    }
}

/// Reading a TIFF with Photoshop layer data decodes it once, and the decode counter counts it.
#[test]
fn layered_tiff_read_counts_one_decode() {
    let tiff = layered_tiff(&[12, 200, 70, 255], &[12, 200, 70, 255, 255, 255, 255, 255]);
    let before = vectorcraft_doc::decode::decodes();
    raster_image(&tiff).unwrap();
    assert_eq!(vectorcraft_doc::decode::decodes() - before, 1);
}

#[test]
fn every_colour_mode_and_depth_reads() {
    // Grayscale, 16 bits.
    let g = psd(1, 1, (2, 1), 16, 1, &[], &[], &[], &raw(&[&[0, 0, 0xff, 0xff]]));
    assert!(is_psd(&g));
    assert_eq!(pixels(&g), [[0, 0, 0, 255], [255, 255, 255, 255]]);
    // Bitmap: a set bit is black.
    let b = psd(1, 1, (9, 1), 1, 0, &[], &[], &[], &raw(&[&[0b1000_0000, 0b1000_0000]]));
    let px = pixels(&b);
    assert_eq!((px[0], px[1], px[8]), ([0, 0, 0, 255], [255, 255, 255, 255], [0, 0, 0, 255]));
    // Indexed: 256 reds, greens, blues.
    let mut palette = vec![0; 768];
    (palette[1], palette[257], palette[513]) = (10, 20, 30);
    let i = psd(1, 1, (1, 1), 8, 2, &palette, &[], &[], &raw(&[&[1]]));
    assert_eq!(pixels(&i), [[10, 20, 30, 255]]);
    // RGB, 32 bits: linear values, shown through sRGB's curve.
    let half = 0.5f32.to_be_bytes();
    let r = psd(1, 3, (1, 1), 32, 3, &[], &[], &[], &raw(&[&half, &half, &1.0f32.to_be_bytes()]));
    assert_eq!(pixels(&r), [[188, 188, 255, 255]]);
    // CMYK, inks stored as 255 − amount: 100 % K is black, no ink white.
    let c = psd(1, 4, (2, 1), 8, 4, &[], &[], &[], &raw(&[&[255, 255], &[255, 255], &[255, 255], &[0, 255]]));
    assert_eq!(pixels(&c), [[0, 0, 0, 255], [255, 255, 255, 255]]);
    // Lab: L 100, a 0, b 0 is white.
    let l = psd(1, 3, (1, 1), 8, 9, &[], &[], &[], &raw(&[&[255], &[128], &[128]]));
    // test-lint: allow all-unguarded a pixel is a `[u8; 4]`, never empty
    assert!(pixels(&l)[0].iter().all(|&v| v >= 253), "{:?}", pixels(&l));
    // Duotone keeps its grayscale data in the merged image.
    assert_eq!(pixels(&psd(1, 1, (1, 1), 8, 8, &[0; 40], &[], &[], &raw(&[&[64]]))), [[64, 64, 64, 255]]);
}

const BLACK: Display = (0, [0; 4], 0, 2);
const SELECTION: Display = (0, [FULL, 0, 0, 0], 50, 1);

const NO_INK: [u8; 4] = [255; 4];

#[test]
fn multichannel_inks_print_over_white_at_each_depth_and_compression() {
    // No ink, cyan, both, magenta: transparent inks multiply.
    let expected = [NO_INK, [0, 255, 255, 255], [0, 0, 255, 255], [255, 0, 255, 255]];
    let planes: [&[u8]; 2] = [&[255, 0, 0, 255], &[255, 255, 0, 0]];
    let info = display_info(&[CYAN, MAGENTA]);
    assert_eq!(pixels(&multichannel(&info, &planes)), expected);
    // The older resource, and the versioned one with its records padded like it.
    assert_eq!(pixels(&multichannel(&resource(1007, b"", &display_records(&[CYAN, MAGENTA], 1)), &planes)), expected);
    let padded = [&1u32.to_be_bytes()[..], &display_records(&[CYAN, MAGENTA], 1)].concat();
    assert_eq!(pixels(&multichannel(&resource(1077, b"", &padded), &planes)), expected);
    // 16 bits, PSB, zipped.
    let wide: Vec<u8> = planes.concat().iter().flat_map(|&b| [b, b]).collect();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut z, &wide).unwrap();
    let zip = [vec![0, 2], z.finish().unwrap()].concat();
    assert_eq!(pixels(&psd(2, 2, (4, 1), 16, 7, &[], &info, &[], &zip)), expected);
    // PackBits, with a saved selection after the inks.
    let mut rle = vec![0, 1];
    for _ in 0..3 {
        rle.extend(5u16.to_be_bytes());
    }
    for p in [planes[0], planes[1], &[0; 4]] {
        rle.push(3);
        rle.extend(p);
    }
    let info = display_info(&[CYAN, MAGENTA, SELECTION]);
    assert_eq!(pixels(&psd(1, 3, (4, 1), 8, 7, &[], &info, &[], &rle)), expected);
}

#[test]
fn multichannel_ink_solidity_covers_what_prints_below() {
    let yellow = |solidity| (0, [FULL, FULL, 0, 0], solidity, 2);
    // Yellow over solid black, then half of it over white.
    let planes: [&[u8]; 2] = [&[0, 255], &[0, 127]];
    for (solidity, over_black) in [(0, 0), (50, 128), (100, 255), (u16::MAX, 255)] {
        let px = pixels(&multichannel(&display_info(&[BLACK, yellow(solidity)]), &planes));
        assert_eq!(px, [[over_black, over_black, 0, 255], [255, 255, 127, 255]], "solidity {solidity}");
    }
    // An ink hides only what prints before it.
    let px = pixels(&multichannel(&display_info(&[yellow(100), BLACK]), &[&[0], &[0]]));
    assert_eq!(px, [[0, 0, 0, 255]]);
}

#[test]
fn multichannel_saved_selections_stay_out_and_undescribed_channels_are_black_inks() {
    let planes: [&[u8]; 3] = [&[0], &[255], &[0]];
    assert_eq!(pixels(&multichannel(&display_info(&[SELECTION, CYAN, CYAN]), &planes)), [[0, 255, 255, 255]]);
    let gray = |v: u8| [[v, v, v, 255]];
    // Saved selections only: the first channel, in gray.
    assert_eq!(pixels(&multichannel(&display_info(&[SELECTION; 2]), &[&[64], &[9]])), gray(64));
    // Without display information, black inks multiply: 128 / 255 squared.
    assert_eq!(pixels(&multichannel(&[], &[&[128], &[128]])), gray(64));
    // Display information that is cut short leaves the channels after it black inks.
    assert_eq!(pixels(&multichannel(&display_info(&[CYAN]), &[&[255], &[64]])), gray(64));
    // The same with padded records.
    let padded = [&1u32.to_be_bytes()[..], &display_records(&[CYAN, MAGENTA], 1)].concat();
    let info = resource(1077, b"", &padded);
    assert_eq!(pixels(&multichannel(&info, &[&[255], &[0], &[255]])), [[255, 0, 255, 255]]);
}

#[test]
fn multichannel_display_records_read_at_their_own_size() {
    let inks = [(CYAN, [0, 255, 255, 255]), (MAGENTA, [255, 0, 255, 255]), (BLACK, [0, 0, 0, 255])];
    // 28 and 182 bytes hold whole 14-byte records; 182 bytes are also 14 records of 13.
    for (records, pad, tail, channels) in [(2, 0, 2, 3), (2, 1, 0, 3), (14, 0, 0, 14), (14, 0, 0, 13), (13, 1, 0, 14), (13, 1, 0, 13)] {
        let described: Vec<Display> = inks.iter().cycle().take(records).map(|(d, _)| *d).collect();
        let body = [display_records(&described, pad), vec![0; tail]].concat();
        assert!(matches!(body.len(), 28 | 182));
        let info = resource(1077, b"", &[&1u32.to_be_bytes()[..], &body].concat());
        // Pixel x is solid ink x alone; the channels after the records are black inks.
        let planes: Vec<Vec<u8>> = (0..channels).map(|c| (0..channels).map(|x| if x == c { 0 } else { 255 }).collect()).collect();
        let planes: Vec<&[u8]> = planes.iter().map(Vec::as_slice).collect();
        let expected: Vec<[u8; 4]> = (0..channels).map(|c| if c < records { inks[c % 3].1 } else { [0, 0, 0, 255] }).collect();
        assert_eq!(pixels(&multichannel(&info, &planes)), expected, "{records} records padded by {pad}, {channels} channels");
    }
    // The padding byte holds any value.
    let mut padded = [&1u32.to_be_bytes()[..], &display_records(&[CYAN, MAGENTA], 1)].concat();
    padded[4 + 13] = 0x2a;
    padded[4 + 27] = 0x2a;
    let info = resource(1077, b"", &padded);
    assert_eq!(pixels(&multichannel(&info, &[&[0, 255], &[255, 0]])), [inks[0].1, inks[1].1]);
}

#[test]
fn multichannel_ink_colors_read_in_every_documented_space() {
    let ink = |space, components| pixels(&multichannel(&display_info(&[(space, components, 0, 2)]), &[&[0]]))[0];
    assert_eq!(ink(1, [0, FULL, FULL, 0]), [255, 0, 0, 255]);
    // 100 % cyan, stored as 0.
    assert_eq!(ink(2, [0, FULL, FULL, FULL]), [0, 255, 255, 255]);
    // A gray level: 0 is black.
    assert_eq!(ink(8, [10_000, 0, 0, 0]), NO_INK);
    assert_eq!(ink(8, [0; 4]), [0, 0, 0, 255]);
    let [r, g, b, a] = ink(7, [5_000, 6_000, 0, 0]);
    assert!(r > 150 && g < 90 && b > 80 && a == 255, "a Lab color with a positive a is reddish: {:?}", [r, g, b, a]);
    // A color book's ink takes its alternate color, found by the channel's identifier.
    let book = (3, [185, 0, 0, 0], 0, 2);
    let ids = [7u32.to_be_bytes(), 9u32.to_be_bytes()].concat();
    let with_length = [&8u32.to_be_bytes()[..], &ids].concat();
    let mut alternates = vec![0, 1, 0, 2];
    for (id, color) in [(7u32, [FULL, 0, 0, 0]), (9, [0, 0, FULL, 0])] {
        alternates.extend(id.to_be_bytes());
        alternates.extend([0, 0]);
        alternates.extend(color.iter().flat_map(|c| c.to_be_bytes()));
    }
    for ids in [ids, with_length] {
        let resources = [display_info(&[CYAN, book]), resource(1053, b"", &ids), resource(1067, b"", &alternates)].concat();
        assert_eq!(pixels(&multichannel(&resources, &[&[255], &[0]])), [[0, 0, 255, 255]], "{ids:?}");
    }
    assert_eq!(pixels(&multichannel(&display_info(&[CYAN, book]), &[&[255], &[0]])), [[0, 0, 0, 255]]);
}

#[test]
fn damaged_multichannel_files_are_refused_without_a_panic() {
    let ids = resource(1053, b"", &[0, 0, 0, 7, 0, 0, 0, 9]);
    let alternates = resource(1067, b"", &[0, 1, 0, 1, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let resources = [display_info(&[CYAN, (3, [1; 4], 100, 2)]), ids, alternates].concat();
    let good = multichannel(&resources, &[&[1, 2], &[3, 4]]);
    assert!(decode(&good, 1 << 30, naive).is_ok());
    for n in 0..good.len() {
        assert!(decode(&good[..n], 1 << 30, naive).is_err(), "cut at {n}");
    }
    for i in 0..good.len() {
        for v in [0, 1, 2, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            let _ = decode(&f, 1 << 30, naive);
        }
    }
    // The channels up to the last ink and the RGBA image count against the memory allowed.
    let f = multichannel(&display_info(&[CYAN, SELECTION]), &[&[0; 8], &[0; 8]]);
    assert!(decode(&f, 8 + 32, naive).is_ok());
    assert!(decode(&f, 8 + 31, naive).unwrap_err().contains("too large"));
    let huge = psd(2, 56, (300_000, 300_000), 16, 7, &[], &[], &[], &[0, 0]);
    assert!(decode(&huge, 1 << 30, naive).unwrap_err().contains("too large"));
    for depth in [1, 32] {
        assert!(decode(&psd(1, 1, (1, 1), depth, 7, &[], &[], &[], &[0; 6]), 1 << 30, naive).unwrap_err().contains("bit"));
    }
}

#[test]
fn cmyk_psd_place_keeps_the_native_ink_samples() {
    let f = psd(1, 4, (2, 1), 8, 4, &[], &[], &[], &raw(&[&[191, 255], &[127, 0], &[63, 127], &[223, 0]]));
    let p = json!({"name": "inks.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 20})).unwrap();
    let info = s.execute("file.place.info", &p).unwrap();
    assert_eq!(info["colorMode"], "CMYK");
    let placed = s.execute("file.place", &p).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("placed PSD is an image") };
    let blob = d.images.get(&im.key).unwrap();
    assert!(blob.is_cmyk());
    assert_eq!(blob.cmyk().unwrap().data, [64, 128, 192, 32, 0, 255, 128, 255]);
}

#[test]
fn transparency_comes_back_straight_and_extra_channels_without_it_stay_out() {
    // Half-transparent red, stored on white: (255, 127, 127) with alpha 128.
    let planes: [&[u8]; 4] = [&[255], &[127], &[127], &[128]];
    let with = psd(1, 4, (1, 1), 8, 3, &[], &[], &layer_count(-1, false), &raw(&planes));
    let [r, g, b, a] = pixels(&with)[0];
    assert!(r == 255 && g <= 1 && b <= 1 && a == 128, "{:?}", [r, g, b, a]);
    // A flat document's extra channel is a saved selection, not transparency.
    let flat = psd(1, 4, (1, 1), 8, 3, &[], &[], &[], &raw(&planes));
    assert_eq!(pixels(&flat), [[255, 127, 127, 255]]);
    // A 16-bit document says so in its Lr16 block (its layer info is empty).
    let mut layers = 0u32.to_be_bytes().to_vec();
    layers.extend(0u32.to_be_bytes());
    layers.extend(b"8BIMLr16");
    layers.extend(4u32.to_be_bytes());
    layers.extend((-1i16).to_be_bytes());
    layers.extend([0, 0]);
    let wide: [&[u8]; 4] = [&[0xff, 0xff], &[0x7f, 0x7f], &[0x7f, 0x7f], &[0x80, 0x80]];
    let deep = psd(1, 4, (1, 1), 16, 3, &[], &[], &layers, &raw(&wide));
    let [r, g, _, a] = pixels(&deep)[0];
    assert!(r == 255 && g <= 1 && a == 128, "{:?}", pixels(&deep));
}

/// The merged image of a 32-bit file with transparency is stored on white in linear light: half
/// transparent, a linear 0.5 is stored as 0.75, and comes back as 188, sRGB's number for 0.5.
#[test]
fn thirty_two_bit_transparency_comes_back_straight() {
    let [three_quarters, half] = [0.75f32, 0.5].map(f32::to_be_bytes);
    let gray = psd(1, 2, (1, 1), 32, 1, &[], &[], &layer_count(-1, false), &raw(&[&three_quarters, &half]));
    assert_eq!(pixels(&gray), [[188, 188, 188, 128]]);
    let planes: [&[u8]; 4] = [&three_quarters, &three_quarters, &half, &half];
    let rgb = psd(1, 4, (1, 1), 32, 3, &[], &[], &layer_count(-1, false), &raw(&planes));
    assert_eq!(pixels(&rgb), [[188, 188, 0, 128]]);
}

#[test]
fn a_tag_marks_the_transparency_of_files_with_a_positive_layer_count() {
    let planes = red_and_selections(57);
    let bim: &[u8; 4] = b"8BIM";
    let one: &[u8] = &[0, 1];
    // The mark after a 5-byte block padded to `pad` bytes more, not to 4 bytes.
    let after_pad = |pad: usize| {
        let mut s = tagged_layers(1, &[], false);
        s.extend(b"8BIMPatt\0\0\0\x05\x07\x07\x07\x07\x07");
        s.resize(s.len() + pad, 0);
        s.extend(b"8BIMMt32\0\0\0\0");
        s
    };
    let files = [
        ("after a block padded to 2 bytes", 1, 57, after_pad(1)),
        ("after a block without padding", 1, 57, after_pad(0)),
        ("Mt32", 1, 57, tagged_layers(1, &[(bim, b"Mt32", &[])], false)),
        ("Mtrn, 4 channels", 1, 4, tagged_layers(1, &[(bim, b"Mtrn", &[])], false)),
        ("no layer info", 1, 57, tagged_layers(0, &[(bim, b"Mt16", &[])], false)),
        ("after layers in a block", 1, 57, tagged_layers(0, &[(bim, b"Lr16", one), (bim, b"Mt16", &[])], false)),
        // The layers, and their negative count, in a block after a layer info that has none.
        ("Layr", 1, 57, tagged_layers(0, &[(bim, b"Layr", &[0xff, 0xff])], false)),
        ("PSB", 2, 57, tagged_layers(1, &[(b"8B64", b"Mt32", &[])], true)),
        ("PSB, MTrn", 2, 57, tagged_layers(1, &[(bim, b"MTrn", &[])], true)),
        // Linked files, whose length takes 8 bytes in a PSB too, stored before the mark.
        ("PSB, after linked files", 2, 57, tagged_layers(1, &[(bim, b"lnkE", &[7; 5]), (bim, b"Mt32", &[])], true)),
        ("PSB, after a pattern", 2, 57, tagged_layers(1, &[(bim, b"Patt", &[7; 5]), (bim, b"Mt32", &[])], true)),
    ];
    for (name, version, channels, layers) in files {
        let f = psd(version, channels, (1, 1), 8, 3, &[], &[], &layers, &raw(&planes[..usize::from(channels)]));
        let [r, g, b, a] = pixels(&f)[0];
        assert!(r == 255 && g <= 1 && b <= 1 && a == 128, "{name}: {:?}", [r, g, b, a]);
    }
}

#[test]
fn a_transparency_tag_without_an_extra_channel_reads_as_opaque() {
    let layers = tagged_layers(0, &[(b"8BIM", b"Mtrn", &[])], false);
    let raw = raw(&[&[200], &[100], &[50]]);
    // PackBits stores three row lengths, then three one-byte literals.
    let packed = [0, 1, 0, 2, 0, 2, 0, 2, 0, 200, 0, 100, 0, 50];
    for (compression, data) in [("raw", raw.as_slice()), ("PackBits", packed.as_slice())] {
        let f = psd(1, 3, (1, 1), 8, 3, &[], &[], &layers, data);
        assert_eq!(pixels(&f), [[200, 100, 50, 255]], "{compression}");
    }
}

/// The alpha channel names of an RGB file with 57 channels, as Unicode names (resource 1045) or
/// Pascal strings (1006): `first`, then a name for each of `rest` saved selections.
fn channel_names(unicode: bool, first: &str, rest: usize) -> Vec<u8> {
    let mut data = vec![];
    for name in std::iter::once(first).chain(std::iter::repeat_n("Alpha", rest)) {
        if unicode {
            data.extend((name.len() as u32).to_be_bytes());
            data.extend(name.encode_utf16().flat_map(u16::to_be_bytes));
        } else {
            data.push(name.len() as u8);
            data.extend(name.bytes());
        }
    }
    resource(if unicode { 1045 } else { 1006 }, b"", &data)
}

#[test]
fn channel_names_mark_the_transparency_of_files_with_their_layers_in_a_block() {
    // The planes of `red_and_selections`, in 16 bits.
    let wide: Vec<[u8; 2]> = red_and_selections(57).iter().map(|p| [p[0], p[0]]).collect();
    let image = raw(&wide.iter().map(|p| &p[..]).collect::<Vec<_>>());
    let in_block = tagged_layers(0, &[(b"8BIM", b"Lr16", &[0, 1])], true);
    let with_section = tagged_layers(1, &[(b"8BIM", b"Lr16", &[0, 1])], true);
    let file = |names: &[u8], layers: &[u8]| psd(2, 57, (1, 1), 16, 3, &[], names, layers, &image);
    for (unicode, layers) in [(true, &in_block), (false, &in_block), (true, &with_section)] {
        // 57 channels less the 3 color ones: the transparency and 53 saved selections.
        let [r, g, b, a] = pixels(&file(&channel_names(unicode, "Transparency", 53), layers))[0];
        assert!(r == 255 && g <= 1 && b <= 1 && a == 128, "Unicode {unicode}: {:?}", [r, g, b, a]);
    }
    let named = channel_names(true, "Transparency", 53);
    // Only the first `Lr16` block's count matters: not those of the layer info and other blocks.
    let unused = tagged_layers(-1, &[(b"8BIM", b"Lr16", &[0, 1]), (b"8BIM", b"Lr32", &[0xff, 0xff]), (b"8BIM", b"Lr16", &[0xff, 0xff])], true);
    // An empty `Lr16` block and one with a count of 0 replace the layer info's count too.
    let empty = tagged_layers(-1, &[(b"8BIM", b"Lr16", &[])], true);
    let zero = tagged_layers(-1, &[(b"8BIM", b"Lr16", &[0, 0])], true);
    let pascal = channel_names(false, "Transparency", 53);
    // The Pascal names take 13 + 53 * 6 bytes, followed by one pad byte.
    let [r, g, b, a] = pixels(&file(&pascal[..pascal.len() - 1], &in_block))[0];
    assert!(r == 255 && g <= 1 && b <= 1 && a == 128, "Pascal names without the final pad: {:?}", [r, g, b, a]);
    // Unicode names take precedence even when they are too long to read.
    let both = [channel_names(true, "Alpha 1", 53), pascal.clone()].concat();
    let too_long = [resource(1045, b"", &[0; (1 << 16) + 2]), pascal].concat();
    for (what, f) in [
        ("other Unicode names", file(&both, &in_block)),
        ("Unicode names too long to be read", file(&too_long, &in_block)),
        ("no names", file(&[], &in_block)),
        ("no names, and unused negative counts", file(&[], &unused)),
        ("a negative count and an empty block", file(&[], &empty)),
        ("a negative count and a block with a count of 0", file(&[], &zero)),
        ("another first name", file(&channel_names(true, "Alpha 1", 53), &in_block)),
        ("a channel without a name", file(&channel_names(true, "Transparency", 52), &in_block)),
        ("layers outside a block", file(&named, &layer_count(1, true))),
        ("no layers", file(&named, &[])),
    ] {
        let e = decode(&f, 1 << 30, naive).unwrap_err();
        assert!(e.contains("header is damaged"), "{what}: {e}");
    }
}

#[test]
fn a_32_bit_file_marks_its_transparency_in_its_layer_block() {
    // Half-transparent white, then saved selections.
    let [one, half] = [1.0f32, 0.5].map(f32::to_be_bytes);
    let mut planes: Vec<&[u8]> = vec![&one, &one, &one, &half];
    planes.resize(57, &one);
    let file = |names: &[u8], count: &[u8]| {
        let layers = tagged_layers(1, &[(b"8BIM", b"Lr32", count)], false);
        psd(1, 57, (1, 1), 32, 3, &[], names, &layers, &raw(&planes))
    };
    let named = channel_names(true, "Transparency", 53);
    assert_eq!(pixels(&file(&[], &[0xff, 0xff])), [[255, 255, 255, 128]], "a negative count");
    assert_eq!(pixels(&file(&named, &[0, 1])), [[255, 255, 255, 128]], "channel names");
    // An empty block and one with a count of 0 hold no layers.
    for count in [vec![], vec![0, 0]] {
        let e = decode(&file(&named, &count), 1 << 30, naive).unwrap_err();
        assert!(e.contains("header is damaged"), "{count:?}: {e}");
    }
    // Without a block of its depth, a file keeps its layers in one of another key.
    let layers = tagged_layers(0, &[(b"8BIM", b"Layr", &[0xff, 0xff])], false);
    let other = psd(1, 57, (1, 1), 32, 3, &[], &[], &layers, &raw(&planes));
    assert_eq!(pixels(&other), [[255, 255, 255, 128]], "Layr");
}

/// The one-pixel, 8-bit planes of an RGB file with `channels` channels (4 or more): half-transparent
/// red stored on white, its transparency, then saved selections.
fn red_and_selections(channels: usize) -> Vec<&'static [u8]> {
    let mut planes: Vec<&[u8]> = vec![&[255], &[127], &[127], &[128]];
    planes.resize(channels, &[9]);
    planes
}

#[test]
fn a_document_with_56_channels_keeps_its_transparency_in_a_57th() {
    let planes = red_and_selections(57);
    // PackBits: every row's byte count, then each row as one literal byte.
    let packed = |count_bytes: usize| {
        let mut d: Vec<u8> = vec![0, 1];
        planes.iter().for_each(|_| d.extend(&2u32.to_be_bytes()[4 - count_bytes..]));
        planes.iter().for_each(|p| d.extend([0, p[0]]));
        d
    };
    let files = [
        ("raw", psd(1, 57, (1, 1), 8, 3, &[], &[], &layer_count(-1, false), &raw(&planes))),
        ("PackBits", psd(1, 57, (1, 1), 8, 3, &[], &[], &layer_count(-1, false), &packed(2))),
        ("PSB", psd(2, 57, (1, 1), 8, 3, &[], &[], &layer_count(-1, true), &packed(4))),
    ];
    for (name, f) in files {
        let [r, g, b, a] = pixels(&f)[0];
        assert!(r == 255 && g <= 1 && b <= 1 && a == 128, "{name}: {:?}", [r, g, b, a]);
        let params = json!({"name": "full.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
        let alpha = |doc: &Document, id: NodeId| {
            let NodeKind::Image(im) = &doc.node(id).unwrap().kind else { panic!("the merged image") };
            craft_image_codecs::decode(&doc.images.get(&im.key).unwrap().bytes).unwrap().to_rgba8().as_chunks::<4>().0[0][3]
        };
        let mut s = Session::new();
        s.execute("document.open", &params).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!(alpha(doc, doc.layers[0].children().unwrap()[0].id), 128, "{name}: opened");
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        let r = s.execute("file.place", &params).unwrap();
        assert_eq!(alpha(&s.doc().unwrap().doc, NodeId(r["ids"][0].as_u64().unwrap())), 128, "{name}: placed");
    }
}

#[test]
fn a_57th_channel_that_is_not_transparency_and_a_58th_are_refused() {
    let planes = red_and_selections(57);
    let transparent = layer_count(-1, false);
    let tagged = tagged_layers(1, &[(b"8BIM", b"Mt32", &[])], false);
    // A tag that says it holds 4 bytes, at the end of the section.
    let cut = [&tagged_layers(1, &[], false)[..], b"8BIMMt32\0\0\0\x04"].concat();
    let files = [
        ("a tag cut short", psd(1, 57, (1, 1), 8, 3, &[], &[], &cut, &raw(&planes))),
        ("no layers", psd(1, 57, (1, 1), 8, 3, &[], &[], &[], &raw(&planes))),
        ("a positive layer count", psd(1, 57, (1, 1), 8, 3, &[], &[], &layer_count(1, false), &raw(&planes))),
        // An 8-bit file whose layer info has layers doesn't keep them in a block.
        ("an unused block", psd(1, 57, (1, 1), 8, 3, &[], &[], &tagged_layers(1, &[(b"8BIM", b"Layr", &[0xff, 0xff])], false), &raw(&planes))),
        ("another tag", psd(1, 57, (1, 1), 8, 3, &[], &[], &tagged_layers(1, &[(b"8BIM", b"Patt", &[])], false), &raw(&planes))),
        ("a damaged tag", psd(1, 57, (1, 1), 8, 3, &[], &[], &tagged_layers(1, &[(b"JUNK", b"Mt32", &[])], false), &raw(&planes))),
        // Multichannel mode has no transparency.
        ("Multichannel", psd(1, 57, (1, 1), 8, 7, &[], &[], &transparent, &raw(&planes))),
        ("Multichannel with a tag", psd(1, 57, (1, 1), 8, 7, &[], &[], &tagged, &raw(&planes))),
        ("58 channels", psd(1, 58, (1, 1), 8, 3, &[], &[], &transparent, &raw(&red_and_selections(58)))),
        ("58 channels with a tag", psd(1, 58, (1, 1), 8, 3, &[], &[], &tagged, &raw(&red_and_selections(58)))),
    ];
    for (name, f) in files {
        let e = decode(&f, 1 << 30, naive).unwrap_err();
        assert!(e.contains("header is damaged"), "{name}: {e}");
    }
    // 56 channels need no transparency.
    let full = psd(1, 56, (1, 1), 8, 3, &[], &[], &[], &raw(&planes[..56]));
    assert_eq!(pixels(&full), [[255, 127, 127, 255]]);
}

#[test]
fn packbits_zip_and_psb_files_read() {
    // PackBits in a PSB: 4-byte row counts, transparency from a negative layer count.
    let mut rle = vec![0, 1];
    for _ in 0..4 {
        rle.extend(2u32.to_be_bytes());
    }
    for v in [200u8, 100, 50, 255] {
        rle.extend([0xfe, v]); // a run of three
    }
    let big = psd(2, 4, (3, 1), 8, 3, &[], &[], &layer_count(-1, true), &rle);
    assert_eq!(pixels(&big), [[200, 100, 50, 255]; 3]);
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "big.psb", "dataBase64": vectorcraft_format::base64_encode(&big)})).unwrap();
    assert_eq!(r["format"], "psb");
    // Zipped with prediction, 16 bits: each sample is the difference from the one before.
    let deltas: Vec<u8> = [0x1000u16, 0x1000, 0x1000].iter().flat_map(|d| d.to_be_bytes()).collect();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut z, &deltas).unwrap();
    let mut zip = vec![0, 3];
    zip.extend(z.finish().unwrap());
    let px = pixels(&psd(1, 1, (3, 1), 16, 1, &[], &[], &[], &zip));
    assert_eq!(px.iter().map(|p| p[0]).collect::<Vec<_>>(), [16, 32, 48]);
    // Zipped with prediction, 32 bits: the row's first bytes, then its second bytes and so on,
    // each byte stored as the difference from the byte before it.
    let samples = [0.0f32, 1.0, 0.0].map(f32::to_be_bytes);
    let planes: Vec<u8> = (0..4).flat_map(|k| samples.iter().map(move |s| s[k])).collect();
    let deltas: Vec<u8> = planes.iter().scan(0u8, |prev, &b| Some(b.wrapping_sub(std::mem::replace(prev, b)))).collect();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut z, &deltas).unwrap();
    let mut zip = vec![0, 3];
    zip.extend(z.finish().unwrap());
    let px = pixels(&psd(1, 1, (3, 1), 32, 1, &[], &[], &[], &zip));
    assert_eq!(px.iter().map(|p| p[0]).collect::<Vec<_>>(), [0, 255, 0]);
    // The same layout as another implementation writes it: psd-tools 1.26.1 (MIT,
    // <https://github.com/psd-tools/psd-tools>), `compression.compress(data,
    // Compression.ZIP_WITH_PREDICTION, 3, 2, 32)` of the samples 0, 1, 0.25 and 0.5, 0.125, 1,
    // reads as the same samples stored raw.
    let theirs = [
        0x78, 0x9c, 0x63, 0xb0, 0xff, 0x7f, 0xa8, 0x81, 0xa1, 0x81, 0x01, 0x04, 0xec, 0xff, 0x33, 0x1e, 0x64, 0x68, 0x80, 0xb0, 0x01, 0x59, 0xd1,
        0x06, 0x01,
    ];
    let mut zip = vec![0, 3];
    zip.extend(theirs);
    let samples: Vec<u8> = [0.0f32, 1.0, 0.25, 0.5, 0.125, 1.0].iter().flat_map(|v| v.to_be_bytes()).collect();
    let stored = pixels(&psd(1, 1, (3, 2), 32, 1, &[], &[], &[], &raw(&[&samples])));
    assert_eq!(pixels(&psd(1, 1, (3, 2), 32, 1, &[], &[], &[], &zip)), stored);
    assert_eq!(stored.iter().map(|p| p[0]).collect::<Vec<_>>()[..2], [0, 255]);
}

#[test]
fn the_resolution_resource_sizes_the_placed_image() {
    // ResolutionInfo (1005): 300 ppi across, 118.11 per cm (300 ppi) down.
    let mut res = b"8BIM".to_vec();
    res.extend(0x03edu16.to_be_bytes());
    res.extend([0, 0]); // an empty name, padded
    res.extend(16u32.to_be_bytes());
    res.extend((300u32 << 16).to_be_bytes());
    res.extend([0, 1, 0, 1]);
    res.extend(((118.11f64 * 65536.0) as u32).to_be_bytes());
    res.extend([0, 2, 0, 1]);
    let f = psd(1, 3, (300, 150), 8, 3, &[], &res, &[], &raw(&[&[9; 45_000], &[9; 45_000], &[9; 45_000]]));
    let (x, y) = resolution(&f).unwrap();
    assert!((x - 300.0).abs() < 1e-9 && (y - 300.0).abs() < 0.01, "{x} {y}");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let r = s.execute("file.place", &json!({"name": "photo.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
    assert!(
        (r["width"].as_f64().unwrap() - 72.0).abs() < 0.01 && (r["height"].as_f64().unwrap() - 36.0).abs() < 0.01,
        "an inch by half an inch: {r}"
    );
}

/// Photoshop files named `.pdd` open and place as PSD, in any case; the dialogs and a drop on the
/// window take them by their extension, and the desktop packaging doesn't associate them.
#[test]
fn pdd_files_open_and_place() {
    let mut s = art();
    let f = exported(&mut s, json!({"format": "psd"}));
    for name in ["art.pdd", "ART.PDD"] {
        assert_eq!(readable_format_for_name(name).map(|f| f.id), Some("psd"), "{name}");
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        assert_eq!((&r["format"], &r["warnings"]), (&json!("psd"), &json!([])), "{name}: {r}");
        assert!((s.doc().unwrap().doc.artboards[0].rect.width() - 60.0).abs() < 1e-6, "{name}");
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("psd"), Some(1)), "{name}: {r}");
    }
    assert!(OPEN_EXTS.contains(&"pdd") && PLACE_EXTS.contains(&"pdd") && UNASSOCIATED_EXTS.contains(&"pdd"));
    let photoshop = ("PSD", &["psd", "pdd"][..]);
    assert!(open_filters().any(|f| f == photoshop) && place_filters().any(|f| f == photoshop));
    assert!(!export_extensions().contains(&"pdd"), "exports still name their files .psd");
    assert!(format_for_name("x.pdd").is_none() && writable_format(None, Some("x.pdd")).is_err(), "an export to .pdd is refused as before");
    assert_eq!(writable_format(Some("psd"), Some("x.pdd")).map(|f| f.id), Ok("psd"), "an explicit format writes PSD to any name but .dws and .dwt");
    assert!(writable_format(Some("psd"), Some("x.dwt")).is_err_and(|e| e.contains(".dwt")), "a .dwt name is refused even with a format");
}

/// Replace keeps a clipped PSD file's scale, as it keeps an image's.
#[test]
fn replacing_a_clipped_psd_keeps_its_scale() {
    let data = vectorcraft_format::base64_encode(&red_psd(&triangle_resources()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [200, 200]})).unwrap();
    s.execute("object.scale", &json!({"sx": 200, "sy": 200})).unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "replace": true})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(200.0), Some(100.0)), "{r}");
    let (anchors, _, _) = clip_group(&s.doc().unwrap().doc, NodeId(r["ids"][0].as_u64().unwrap()));
    assert_eq!(anchors, [[200.0, 150.0], [300.0, 250.0], [100.0, 250.0]]);
    // A plain image replacing the clip group keeps its scale too.
    let plain = vectorcraft_format::base64_encode(&red_psd(&[]));
    let r = s.execute("file.place", &json!({"name": "plain.psd", "dataBase64": plain, "replace": true})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(200.0), Some(100.0)), "{r}");
}

/// A plain image replacing a clipped PSD file takes the clipped image's scale and rotation.
#[test]
fn a_plain_image_replacing_a_clipped_psd_keeps_its_rotation() {
    let data = vectorcraft_format::base64_encode(&red_psd(&triangle_resources()));
    let plain = vectorcraft_format::base64_encode(&red_psd(&[]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [200, 200]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("object.scale", &json!({"sx": 200, "sy": 150})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let xf = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).map(|n| &n.kind) {
        Some(NodeKind::Image(im)) => im.xf.as_coeffs(),
        other => panic!("not an image: {other:?}"),
    };
    let (_, _, image) = clip_group(&s.doc().unwrap().doc, group);
    let before = xf(&s, image);
    let r = s.execute("file.place", &json!({"name": "plain.psd", "dataBase64": plain, "replace": true})).unwrap();
    let after = xf(&s, NodeId(r["ids"][0].as_u64().unwrap()));
    // test-lint: allow all-unguarded `as_coeffs` gives an array of six numbers
    assert!(after.iter().zip(before).all(|(a, b)| (a - b).abs() < 1e-9), "{after:?} != {before:?}");
}

/// Opening a clipped PSD returns the inner image object's id as `imageId`, not the clip group's.
#[test]
fn opening_a_clipped_psd_returns_its_image_id() {
    let data = vectorcraft_format::base64_encode(&red_psd(&triangle_resources()));
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"name": "cut.psd", "dataBase64": data})).unwrap();
    assert_eq!(opened["format"], "psd", "{opened}");
    let d = &s.doc().unwrap().doc;
    let group = d.layers[0].children().unwrap()[0].id;
    let (_, _, image) = clip_group(d, group);
    assert_eq!(opened["imageId"], json!(image.0), "{opened}");
    assert!(s.doc().unwrap().selection.objects.is_empty(), "selection stays empty");
    let info = s.execute("image.info", &json!({"id": opened["imageId"]})).unwrap();
    assert_eq!(info["id"], json!(image.0));
}

/// A clipped PSD file replacing a placed document that was scaled and turned takes the placed
/// box's center, scale and turn relative to its 100% size (#11329).
#[test]
fn a_clipped_psd_replacing_a_turned_placed_document_keeps_its_transform() {
    let dir = crate::tests_links::Folder::new("psd-replace-placed");
    let page = dir.file("page.vectorcraft");
    crate::tests_links::write(&page, &vectorcraft_format::save_file(&Document::new(200.0, 100.0)));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("file.place", &json!({"path": page, "at": [200, 200]})).unwrap();
    let old = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("object.scale", &json!({"sx": 50, "sy": 150})).unwrap();
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let Some(NodeKind::PlacedDocument(p)) = s.doc().unwrap().doc.node(old).map(|n| n.kind.clone()) else { panic!("not a placed document") };
    let data = vectorcraft_format::base64_encode(&red_psd(&triangle_resources()));
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "replace": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (_, _, image) = clip_group(d, NodeId(r["ids"][0].as_u64().unwrap()));
    let Some(NodeKind::Image(im)) = d.node(image).map(|n| &n.kind) else { panic!("not an image") };
    let (got, want) = (im.xf.as_coeffs(), p.xf.as_coeffs());
    let off = (0..4).map(|i| (got[i] - want[i]).abs()).fold(0.0, f64::max);
    assert!(off < 1e-9, "{got:?} vs {want:?}");
    let centre = im.xf * craft_geom::Point::new(50.0, 25.0) - p.xf * p.natural().center();
    assert!(centre.hypot() < 1e-9, "{centre:?}");
}

/// links.relink and links.update put a linked PSD file's image in the clip group of the clipping
/// path its new file names, take that clip group's clipping path away when the new file names
/// none, and give it back when a later file names one again.
#[test]
fn relink_and_update_follow_the_clipping_path_of_a_linked_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-relink-clip");
    let cut = write_file(&dir, "cut.psd", &red_psd(&triangle_resources()));
    let square = write_file(&dir, "square.psd", &red_psd(&square_resources()));
    let plain = write_file(&dir, "plain.psd", &red_psd(&[]));
    let triangle = vec![[50.0, 0.0], [100.0, 50.0], [0.0, 50.0]];
    let squared = vec![[25.0, 12.5], [75.0, 12.5], [75.0, 37.5], [25.0, 37.5]];
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"path": cut, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), r["image"].as_u64().unwrap());
    assert_eq!(clip_group(&s.doc().unwrap().doc, group), (triangle.clone(), true, NodeId(image)));
    s.execute("links.relink", &json!({"ids": [image], "path": square})).unwrap();
    assert_eq!(clip_group(&s.doc().unwrap().doc, group), (squared.clone(), true, NodeId(image)), "the new file's clipping path");
    s.execute("links.relink", &json!({"ids": [image], "path": plain})).unwrap();
    let d = &s.doc().unwrap().doc;
    match d.node(group).map(|n| &n.kind) {
        Some(NodeKind::Group { children, clip: false }) => assert_eq!(children.iter().map(|c| c.id.0).collect::<Vec<_>>(), [image]),
        other => panic!("a plain group of the image: {other:?}"),
    }
    s.execute("links.relink", &json!({"ids": [image], "path": cut})).unwrap();
    assert_eq!(clip_group(&s.doc().unwrap().doc, group), (triangle.clone(), true, NodeId(image)), "clipped again");
    // The file is saved again with another clipping path.
    std::fs::write(&cut, red_psd(&square_resources())).unwrap();
    s.execute("links.update", &json!({"ids": [image]})).unwrap();
    assert_eq!(clip_group(&s.doc().unwrap().doc, group), (squared, true, NodeId(image)), "links.update reads the clipping path again");
}

/// Place with Replace of an image changed by Perspective Distort or Free Distort by a clipped PSD
/// file with many more pixels keeps its corners when the image is tiny: the new image's transform
/// is the old one scaled down to the new pixel size, which is invertible however small it is.
#[test]
fn replacing_a_tiny_distorted_image_by_a_large_clipped_psd_keeps_its_corners() {
    let dir = vectorcraft_testkit::TempDir::new("psd-replace-tiny-distorted");
    let plane = vec![255u8; 2000 * 2000];
    let zero = vec![0u8; 2000 * 2000];
    let big = psd(1, 3, (2000, 2000), 8, 3, &[], &triangle_resources(), &[], &raw(&[&plane, &zero, &zero]));
    let cut = write_file(&dir, "big.psd", &big);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let png = crate::tests_links::png(4, 4, [0, 0, 255]);
    let r = s
        .execute("file.place", &json!({"name": "a.png", "dataBase64": vectorcraft_format::base64_encode(&png), "rect": [100, 100, 0.001, 0.001]}))
        .unwrap();
    let old = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [old.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[100, 100], [100.001, 100.0001], [100.0009, 100.001], [99.9998, 100.0008]]})).unwrap();
    assert!(s.doc().unwrap().doc.node(old).unwrap().is_distorted_image(), "the old image is distorted");
    let corners = s.doc().unwrap().doc.node(old).unwrap().image_corners().unwrap();
    let r = s.execute("file.place", &json!({"path": cut, "replace": true})).unwrap();
    let image = s.doc().unwrap().doc.node(NodeId(r["image"].as_u64().unwrap())).unwrap().clone();
    assert!(image.is_distorted_image());
    assert_eq!(image.image_corners().unwrap(), corners);
}

/// Place with Replace of a clipped PSD file's image changed by Perspective Distort or Free Distort
/// by a DCS file keeps the image's corners: the DCS file's image fills them.
#[test]
fn replacing_a_distorted_clipped_psd_by_a_dcs_file_keeps_its_corners() {
    let dir = vectorcraft_testkit::TempDir::new("psd-replace-distorted-dcs");
    let cut = write_file(&dir, "cut.psd", &red_psd(&triangle_resources()));
    let dcs = write_file(&dir, "pic.eps", &crate::tests::dcs::two_plates());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"path": cut, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
    let corners = s.doc().unwrap().doc.node(image).unwrap().image_corners().unwrap();
    let r = s.execute("file.place", &json!({"path": dcs, "replace": true})).unwrap();
    let new = s.doc().unwrap().doc.node(NodeId(r["image"].as_u64().unwrap())).unwrap().clone();
    assert!(new.is_distorted_image(), "the DCS file's image takes the corners");
    assert_eq!(new.image_corners().unwrap(), corners);
}

/// Update Links follows the clipping path of a linked PSD file for an image changed by Perspective
/// Distort or Free Distort: the file's new clipping path is drawn through the image's corners, and
/// a file without one leaves a plain group.
#[test]
fn update_links_follows_the_clipping_path_of_a_distorted_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-update-distorted");
    let cut = write_file(&dir, "cut.psd", &red_psd(&triangle_resources()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"path": cut, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
    let node = |s: &Session| s.doc().unwrap().doc.node(image).unwrap().clone();
    let corners = node(&s).image_corners().unwrap();
    let map = node(&s).image_map().unwrap();
    let squared: Vec<[f64; 2]> = [[25.0, 12.5], [75.0, 12.5], [75.0, 37.5], [25.0, 37.5]]
        .iter()
        .map(|[x, y]| map.apply(craft_geom::Point::new(*x, *y)).unwrap())
        .map(|p| [p.x, p.y])
        .collect();
    std::fs::write(&cut, red_psd(&square_resources())).unwrap();
    s.execute("links.update", &json!({"ids": [image.0]})).unwrap();
    let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
    let near = anchors.len() == squared.len() && anchors.iter().zip(&squared).all(|(p, q)| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
    assert!(near && even_odd && held == image, "the file's new clipping path: {anchors:?} vs {squared:?}");
    assert_eq!(node(&s).image_corners().unwrap(), corners);
    std::fs::write(&cut, red_psd(&[])).unwrap();
    s.execute("links.update", &json!({"ids": [image.0]})).unwrap();
    match s.doc().unwrap().doc.node(group).map(|n| &n.kind) {
        Some(NodeKind::Group { children, clip: false }) => assert_eq!(children.iter().map(|c| c.id).collect::<Vec<_>>(), [image]),
        other => panic!("a plain group of the image: {other:?}"),
    }
    assert_eq!(node(&s).image_corners().unwrap(), corners);
}

/// A document saved without its linked files keeps a linked PSD file's image as a preview, smaller
/// than the file. Reopened after the file's clipping path changed, Update Links still knows the
/// clip group of the old clipping path as the file's and gives it the new one, for an image changed
/// by Perspective Distort or Free Distort and for one that is not.
#[test]
fn update_links_after_reopening_from_the_preview_replaces_the_files_clipping_path() {
    let big = |resources: &[u8]| psd(1, 3, (400, 200), 8, 3, &[], resources, &[], &raw(&[&[255; 80000], &[0; 80000], &[0; 80000]]));
    for distorted in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new(if distorted { "psd-preview-distorted" } else { "psd-preview" });
        let cut = write_file(&dir, "cut.psd", &big(&triangle_resources()));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let r = s.execute("file.place", &json!({"path": cut, "at": [200, 100]})).unwrap();
        let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
        if distorted {
            s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
            s.execute("object.distort", &json!({"corners": [[0, 0], [400, 30], [360, 200], [20, 180]]})).unwrap();
        }
        let node = |s: &Session| s.doc().unwrap().doc.node(image).unwrap().clone();
        let corners = node(&s).image_corners().unwrap();
        let doc_path = dir.join("poster.vectorcraft").to_string_lossy().into_owned();
        s.execute("document.save", &json!({"path": doc_path})).unwrap();
        std::fs::write(&cut, big(&square_resources())).unwrap();
        s.execute("document.open", &json!({"path": doc_path})).unwrap();
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &d.node(image).unwrap().kind else { panic!("an image") };
        assert!(d.images[&im.key].is_proxy(), "the saved preview shows");
        let r = s.execute("links.update", &json!({"ids": [image.0]})).unwrap();
        assert_eq!(r["updated"], json!([image.0]), "{r}");
        let map = node(&s).image_map().unwrap();
        let squared: Vec<[f64; 2]> = [[100.0, 50.0], [300.0, 50.0], [300.0, 150.0], [100.0, 150.0]]
            .iter()
            .map(|[x, y]| map.apply(craft_geom::Point::new(*x, *y)).unwrap())
            .map(|p| [p.x, p.y])
            .collect();
        let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
        let near =
            anchors.len() == squared.len() && anchors.iter().zip(&squared).all(|(p, q)| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
        assert!(near && even_odd && held == image, "distorted: {distorted}: {anchors:?} vs {squared:?}");
        assert_eq!(node(&s).image_corners().unwrap(), corners);
    }
}

/// Unembed of a distorted image from a PSD file, with a path and with a folder, keeps the clip
/// group of the clipping path that file names, drawn through its corners, and so does relinking it
/// to the file written. Update Links reads the clipping path the file on disk keeps then, and all
/// four corners stay where they were.
#[test]
fn unembed_keeps_the_clipping_path_of_a_distorted_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-unembed-distorted-clip");
    // An RGB file is kept as a PNG, a CMYK one as a TIFF.
    let cmyk = |resources: &[u8]| psd(1, 4, (100, 50), 8, 4, &[], resources, &[], &raw(&[&[0; 5000], &[255; 5000], &[255; 5000], &[0; 5000]]));
    let files = [("rgb", red_psd(&triangle_resources())), ("cmyk", cmyk(&triangle_resources()))];
    // The file Unembed writes, as stored, for the same kind of file clipped to the square.
    let squared_file = |kind: &str| {
        let file = if kind == "rgb" { red_psd(&square_resources()) } else { cmyk(&square_resources()) };
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
        let r = s.execute("file.place", &json!({"name": "square.psd", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
        let r = s.execute("links.unembed", &json!({"id": r["image"]})).unwrap();
        vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
    };
    for ((kind, file), folder) in files.iter().flat_map(|f| [(f, false), (f, true)]) {
        let data = vectorcraft_format::base64_encode(file);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
        let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [50, 25]})).unwrap();
        let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
        let before = clip_group(&s.doc().unwrap().doc, group);
        let corners = s.doc().unwrap().doc.node(image).unwrap().image_corners().unwrap();
        // Without an extension the image is written in the format it is stored in.
        let path = if folder {
            let out = dir.join(format!("folder-{kind}"));
            std::fs::create_dir_all(&out).unwrap();
            let r = s.execute("links.unembed", &json!({"ids": [image.0], "folder": out})).unwrap();
            r["unembedded"][0]["path"].as_str().unwrap().to_string()
        } else {
            let r = s.execute("links.unembed", &json!({"id": image.0, "path": dir.join(format!("written-{kind}"))})).unwrap();
            r["path"].as_str().unwrap().to_string()
        };
        let ext = if *kind == "rgb" { ["png"].as_slice() } else { ["tif", "tiff"].as_slice() };
        assert!(ext.contains(&super::extension(&path).as_str()), "{kind}: {path}");
        for step in ["unembed", "relink", "update"] {
            let mut want = before.0.clone();
            if step == "relink" {
                s.execute("links.relink", &json!({"ids": [image.0], "path": path})).unwrap();
            }
            if step == "update" {
                // The file on disk now keeps the square: Update Links reads it from there.
                std::fs::write(&path, squared_file(kind)).unwrap();
                let r = s.execute("links.update", &json!({"ids": [image.0]})).unwrap();
                assert_eq!(r["updated"], json!([image.0]), "{kind}: {r}");
                let map = s.doc().unwrap().doc.node(image).unwrap().image_map().unwrap();
                want = [[25.0, 12.5], [75.0, 12.5], [75.0, 37.5], [25.0, 37.5]]
                    .iter()
                    .map(|[x, y]| map.apply(craft_geom::Point::new(*x, *y)).unwrap())
                    .map(|p| [p.x, p.y])
                    .collect();
            }
            let d = &s.doc().unwrap().doc;
            let NodeKind::Image(im) = &d.node(image).unwrap().kind else { panic!("an image") };
            assert!(im.link.is_some(), "linked to the file written");
            assert_eq!(d.node(image).unwrap().image_corners().unwrap(), corners, "{kind}, {step}, folder: {folder}");
            // The clipping path is drawn through the corners, within rounding.
            let (anchors, even_odd, held) = clip_group(d, group);
            let near =
                anchors.len() == want.len() && anchors.iter().zip(&want).all(|(p, q)| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
            assert!(near && (even_odd, held) == (before.1, before.2), "{kind}, {step}, folder: {folder}: {anchors:?} vs {want:?}");
        }
    }
    // A path that converts the image writes a file without the clipping path: the clip group
    // becomes a plain group of the image, as Relink to any file without one leaves it.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let data = vectorcraft_format::base64_encode(&red_psd(&triangle_resources()));
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
    s.execute("links.unembed", &json!({"id": image.0, "path": dir.join("converted.jpg")})).unwrap();
    match s.doc().unwrap().doc.node(group).map(|n| &n.kind) {
        Some(NodeKind::Group { children, clip: false }) => assert_eq!(children.iter().map(|c| c.id).collect::<Vec<_>>(), [image]),
        other => panic!("a plain group of the image: {other:?}"),
    }
    assert!(s.doc().unwrap().doc.node(image).unwrap().is_distorted_image());
}

/// Unembed keeps the clip group of the clipping path an embedded PSD file's image came with, with a
/// path and with a folder, and so do relinking to the written file, placing it and opening it.
#[test]
fn unembed_keeps_the_clipping_path_of_an_embedded_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-unembed-clip");
    // An RGB file is kept as a PNG, a CMYK one as a TIFF.
    let cmyk = psd(1, 4, (100, 50), 8, 4, &[], &triangle_resources(), &[], &raw(&[&[0; 5000], &[255; 5000], &[255; 5000], &[0; 5000]]));
    let files = [("rgb", red_psd(&triangle_resources())), ("cmyk", cmyk)];
    for ((kind, file), folder) in files.iter().flat_map(|f| [(f, false), (f, true)]) {
        let data = vectorcraft_format::base64_encode(file);
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
        let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [50, 25]})).unwrap();
        let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
        let before = clip_group(&s.doc().unwrap().doc, group);
        // Without an extension the image is written in the format it is stored in.
        let path = if folder {
            let out = dir.join(format!("folder-{kind}"));
            std::fs::create_dir_all(&out).unwrap();
            let r = s.execute("links.unembed", &json!({"ids": [image.0], "folder": out})).unwrap();
            r["unembedded"][0]["path"].as_str().unwrap().to_string()
        } else {
            let r = s.execute("links.unembed", &json!({"id": image.0, "path": dir.join(format!("written-{kind}"))})).unwrap();
            r["path"].as_str().unwrap().to_string()
        };
        let ext = if *kind == "rgb" { ["png"].as_slice() } else { ["tif", "tiff"].as_slice() };
        assert!(ext.contains(&super::extension(&path).as_str()), "{kind}: {path}");
        for step in ["unembed", "relink"] {
            if step == "relink" {
                s.execute("links.relink", &json!({"ids": [image.0], "path": path})).unwrap();
            }
            let d = &s.doc().unwrap().doc;
            let NodeKind::Image(im) = &d.node(image).unwrap().kind else { panic!("an image") };
            assert!(im.link.is_some(), "linked to the file written");
            assert_eq!(clip_group(d, group), before, "{kind}, {step}, folder: {folder}");
        }
        // Placing the written file gives the same clip group as placing the PSD file did.
        let r = s.execute("file.place", &json!({"path": path, "at": [50, 25]})).unwrap();
        let placed = NodeId(r["ids"][0].as_u64().unwrap());
        let (anchors, even_odd, _) = clip_group(&s.doc().unwrap().doc, placed);
        assert_eq!((anchors, even_odd), (before.0.clone(), true), "{kind}, place");
        // Opening it gives a document of the image in that clip group.
        s.execute("document.open", &json!({"path": path})).unwrap();
        let d = &s.doc().unwrap().doc;
        let top = d.layers[0].children().and_then(|c| c.first()).map(|c| c.id).expect("an object");
        let (anchors, even_odd, _) = clip_group(d, top);
        assert_eq!((anchors, even_odd), (before.0.clone(), true), "{kind}, open");
    }
}

/// Unembed leaves a clipping mask released or edited in the document as it is, with a path and with
/// a folder, for a plain image and for a distorted one: no clip group of the file's clipping path is
/// put back or nested inside the edited mask. Every case runs, and the test names each one that
/// fails.
#[test]
fn unembed_keeps_a_released_or_edited_clipping_mask() {
    let dir = vectorcraft_testkit::TempDir::new("psd-unembed-mask");
    let data = vectorcraft_format::base64_encode(&red_psd(&triangle_resources()));
    let cases = ["release", "move"]
        .into_iter()
        .flat_map(|edit| [false, true].into_iter().flat_map(move |distort| [(edit, distort, false), (edit, distort, true)]));
    let failed: Vec<_> = cases
        .filter(|&(edit, distort, folder)| {
            std::panic::catch_unwind(|| unembed_mask_case(&dir.join(format!("{edit}-{distort}-{folder}")), &data, edit, distort, folder)).is_err()
        })
        .collect();
    assert!(failed.is_empty(), "failed: {failed:?}");
}

/// One case of [`unembed_keeps_a_released_or_edited_clipping_mask`]: the clipping mask of a placed
/// PSD file's image released or moved (`edit`), the image or the clip group then distorted with
/// `distort`, and the image unembedded into `out`.
fn unembed_mask_case(out: &std::path::Path, data: &str, edit: &str, distort: bool, folder: bool) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
    if edit == "release" {
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        s.execute("object.clippingMask.release", &json!({})).unwrap();
    } else {
        let mask = s.doc().unwrap().doc.node(group).and_then(|n| n.clipping_path()).expect("a clip group").id;
        s.execute("select.set", &json!({"ids": [mask.0]})).unwrap();
        s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    }
    if distort {
        let target = if edit == "release" { image } else { group };
        s.execute("select.set", &json!({"ids": [target.0]})).unwrap();
        s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
        assert!(s.doc().unwrap().doc.node(image).unwrap().is_distorted_image(), "{edit}, folder: {folder}: distorted");
    }
    let parent = |s: &Session| s.doc().unwrap().doc.parent_of(image);
    let before = (parent(&s), parent(&s).and_then(|p| s.doc().unwrap().doc.node(p).cloned()));
    std::fs::create_dir_all(out).unwrap();
    if folder {
        s.execute("links.unembed", &json!({"ids": [image.0], "folder": out})).unwrap();
    } else {
        s.execute("links.unembed", &json!({"id": image.0, "path": out.join("cut")})).unwrap();
    }
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(image).unwrap().kind else { panic!("an image") };
    assert!(im.link.is_some(), "{edit}, folder: {folder}: linked to the file written");
    assert_eq!(parent(&s), before.0, "{edit}, folder: {folder}: the image stays where it was");
    let after = before.0.and_then(|p| d.node(p));
    match (edit, after.map(|n| &n.kind), before.1.as_ref().map(|n| &n.kind)) {
        // Released: the image is in no clip group, as before.
        ("release", Some(NodeKind::Group { clip, .. }), _) => assert!(!clip, "folder: {folder}: the released mask came back"),
        ("release", _, _) => {}
        // Moved: the same clip group of the moved path holds just the image.
        (_, Some(NodeKind::Group { children: a, clip: true }), Some(NodeKind::Group { clip: true, .. })) => {
            assert_eq!(a.len(), 2, "{edit}, folder: {folder}: a clip group was nested inside the edited mask");
            assert!(a.iter().any(|c| c.id == image), "{edit}, folder: {folder}: the clip group holds the image");
            let path = |clip: Option<&vectorcraft_doc::Node>| match clip.and_then(|n| n.clipping_path()).map(|c| (c.id, &c.kind)) {
                Some((id, NodeKind::Path { path, .. })) => (id, path.anchors().map(|(_, _, a)| [a.p.x, a.p.y]).collect::<Vec<_>>()),
                other => panic!("{edit}, folder: {folder}: the clipping mask: {other:?}"),
            };
            assert_eq!(path(after), path(before.1.as_ref()), "{edit}, folder: {folder}: the clipping mask");
        }
        other => panic!("{edit}, folder: {folder}: {other:?}"),
    }
}

/// A plain image relinked to a PSD file that names a clipping path goes into a clip group of that
/// path, under the even-odd rule; a clipping mask made in the document stays around it.
#[test]
fn a_plain_image_relinked_to_a_clipped_psd_is_clipped_by_its_path() {
    let dir = vectorcraft_testkit::TempDir::new("psd-relink-plain");
    let plain = write_file(&dir, "plain.psd", &red_psd(&[]));
    let cut = write_file(&dir, "cut.psd", &red_psd(&triangle_resources()));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"path": plain, "at": [50, 25]})).unwrap();
    let image = NodeId(r["ids"][0].as_u64().unwrap());
    s.execute("links.relink", &json!({"ids": [image.0], "path": cut})).unwrap();
    let d = &s.doc().unwrap().doc;
    let group = d.parent_of(image).expect("a clip group");
    assert_eq!(clip_group(d, group), (vec![[50.0, 0.0], [100.0, 50.0], [0.0, 50.0]], true, image));
    // The clipping path's fill rule changed in the document makes it the document's own mask: a
    // relink keeps it and puts the file's clip group inside it.
    let clip = d.node(group).and_then(|n| n.clipping_path()).expect("a clipping path").id;
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    if let Some(vectorcraft_doc::Node { kind: NodeKind::Path { rule, .. }, .. }) = doc.node_mut(clip) {
        *rule = craft_geom::FillRule::NonZero;
    }
    s.execute("links.relink", &json!({"ids": [image.0], "path": cut})).unwrap();
    let d = &s.doc().unwrap().doc;
    let inner = d.parent_of(image).unwrap();
    assert_eq!(d.parent_of(inner), Some(group), "the document's mask holds the file's clip group");
    assert!(clip_group(d, inner).1, "the file's clip group is even-odd");
}

/// A [`red_psd`] that names a clipping path around its left half, and a DXF drawing that shows it as
/// `cut.psd`, a unit a pixel.
fn drawing_of_a_cut_psd() -> (Vec<u8>, String) {
    let left_half = saved_path(false, &[(true, &[[0.0, 0.0], [0.5, 0.0], [0.5, 1.0], [0.0, 1.0]])]);
    let cut = red_psd(&[resource(2000, b"Half", &left_half), clipping_name(b"Half")].concat());
    let pairs = [
        (0, "SECTION"),
        (2, "ENTITIES"),
        (0, "IMAGE"),
        (8, "0"),
        (10, "0"),
        (20, "0"),
        (11, "1"),
        (21, "0"),
        (12, "0"),
        (22, "1"),
        (13, "100"),
        (23, "50"),
        (340, "1F"),
        (0, "ENDSEC"),
        (0, "SECTION"),
        (2, "OBJECTS"),
        (0, "IMAGEDEF"),
        (5, "1F"),
        (1, "cut.psd"),
        (10, "100"),
        (20, "50"),
        (0, "ENDSEC"),
        (0, "EOF"),
    ];
    (cut, pairs.iter().map(|(code, value)| format!("{code:>3}\n{value}\n")).collect())
}

/// An export clips a PSD file by its clipping path when the file turned up in the drawing's folder after the
/// drawing was opened, also once the document is saved in another folder and opened again there.
#[test]
fn an_export_clips_a_psd_that_turned_up_later_beside_its_drawing() {
    let (cut, drawing) = drawing_of_a_cut_psd();
    for (saved, reopened) in [(false, false), (true, false), (true, true)] {
        let dir = vectorcraft_testkit::TempDir::new("psd-drawing-later");
        let path = write_file(&dir, "plan.dxf", drawing.as_bytes());
        let mut s = Session::new();
        let mut r = s.execute("document.open", &json!({"path": path, "dxf": {"unit": "pt", "scale": 1}})).unwrap();
        if saved {
            std::fs::create_dir(dir.join("jobs")).unwrap();
            let elsewhere = json!({"path": dir.join("jobs").join("plan.vectorcraft").to_string_lossy()});
            s.execute("document.save", &elsewhere).unwrap();
            if reopened {
                s = Session::new();
                r = s.execute("document.open", &elsewhere).unwrap();
            }
        }
        assert_eq!(r["missingLinks"][0]["name"], "cut.psd", "{r}");
        write_file(&dir, "cut.psd", &cut);
        assert_export_clips_drawing_psd(&mut s, &format!("saved elsewhere: {saved}, opened again: {reopened}"));
    }
}

#[test]
fn a_document_from_history_clips_a_psd_that_turned_up_beside_its_drawing() {
    let (cut, drawing) = drawing_of_a_cut_psd();
    let dir = vectorcraft_testkit::TempDir::new("psd-drawing-history");
    let path = write_file(&dir, "plan.dxf", drawing.as_bytes());
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"path": path, "dxf": {"unit": "pt", "scale": 1}})).unwrap();
    assert_eq!(opened["missingLinks"][0]["name"], "cut.psd", "{opened}");
    write_file(&dir, "cut.psd", &cut);

    s.execute("edit.newDocumentFromState", &json!({"created": null})).unwrap();

    assert_export_clips_drawing_psd(&mut s, "history copy");
}

fn assert_export_clips_drawing_psd(s: &mut Session, context: &str) {
    let page = image::load_from_memory(&exported(s, json!({"format": "png"}))).unwrap().to_rgba8();
    let d = &s.doc().unwrap().doc;
    let mut shown = None;
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            shown = n.geometric_bounds();
        }
    });
    let (board, shown) = (d.artboards[0].rect, shown.unwrap());
    assert_eq!((shown.width().round(), shown.height().round()), (100.0, 50.0));
    let scale = f64::from(page.width()) / board.width();
    let at = |x: f64| {
        let y = shown.center().y - board.y0;
        page.get_pixel(((shown.x0 + x - board.x0) * scale) as u32, (y * scale) as u32).0
    };
    assert_eq!((at(25.0), at(75.0)[3]), ([255, 0, 0, 255], 0), "{context}");
}

/// A drawing placed into a rectangle after the artboard changed fills it by the clipping path of the PSD
/// file it links to, also when that file is gone by then.
#[test]
fn a_drawing_laid_out_again_is_measured_with_the_clipping_path_of_a_psd_that_is_gone() {
    let (cut, drawing) = drawing_of_a_cut_psd();
    let place = |gone: bool| {
        let dir = vectorcraft_testkit::TempDir::new("psd-drawing-again");
        let file = write_file(&dir, "cut.psd", &cut);
        let path = write_file(&dir, "plan.dxf", drawing.as_bytes());
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        let params = json!({"path": path, "rect": [0, 0, 200, 200], "dxf": {"fit": true}});
        let read = s.prepare_place(&params).unwrap().read().unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "width": 1200, "height": 800})).unwrap();
        if gone {
            std::fs::remove_file(file).unwrap();
        }
        let r = s.place_read(read).unwrap();
        s.doc().unwrap().doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap().geometric_bounds().unwrap()
    };
    let (there, gone) = (place(false), place(true));
    let off = [gone.x0 - there.x0, gone.y0 - there.y0, gone.x1 - there.x1, gone.y1 - there.y1].into_iter().fold(0.0f64, |m, d| m.max(d.abs()));
    assert!(off < 1e-6, "{gone:?}, not {there:?}");
}

#[test]
fn a_fill_that_starts_with_all_pixels_puts_the_image_around_the_path() {
    let hole = saved_path(true, &[(true, &[[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]])]);
    let f = red_psd(&[resource(2000, b"Hole", &hole), clipping_name(b"Hole")].concat());
    let path = clipping_path(&f).unwrap();
    let starts: Vec<_> = path.subpaths.iter().map(|s| (s.anchors[0].p.x, s.anchors[0].p.y, s.closed)).collect();
    assert_eq!(starts, [(0.0, 0.0, true), (25.0, 12.5, true)], "the image's edges, then the hole");
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "hole.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": false})).unwrap();
    let png = image::load_from_memory(&exported(&mut s, json!({"format": "png"}))).unwrap().to_rgba8();
    assert_eq!((png.get_pixel(2, 2).0, png.get_pixel(50, 25).0[3]), ([255, 0, 0, 255], 0));
}

#[test]
fn files_naming_no_clipping_path_or_a_missing_one_place_a_plain_image() {
    let other = saved_path(false, &[(true, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]])]);
    let empty = saved_path(false, &[]);
    for (resources, what) in [
        (resource(2000, b"Other", &other), "saved paths, none named"),
        ([resource(2000, b"Other", &other), clipping_name(b"Gone")].concat(), "a name no path has"),
        ([resource(2000, b"Empty", &empty), clipping_name(b"Empty")].concat(), "a path with no knots"),
        ([resource(3000, b"Other", &other), clipping_name(b"Other")].concat(), "a resource outside the saved paths"),
        ([resource(2000, b"Other", &other), [&b"MeSa"[..], &clipping_name(b"Other")[4..]].concat()].concat(), "a block not signed 8BIM"),
        (vec![], "no resources"),
    ] {
        let f = red_psd(&resources);
        assert!(clipping_path(&f).is_none(), "{what}");
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let r = s.execute("file.place", &json!({"name": "a.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        assert!(matches!(s.doc().unwrap().doc.node(id).map(|n| &n.kind), Some(NodeKind::Image(_))), "{what}");
        assert!(r.get("image").is_none(), "{what}: {r}");
    }
}

#[test]
fn damaged_clipping_paths_are_read_without_a_panic() {
    let good = red_psd(&triangle_resources());
    assert!(clipping_path(&good).is_some());
    // The header, the empty colour mode data, then the resources' length and the resources.
    let start = 26 + 4;
    let end = start + 4 + triangle_resources().len();
    for n in 0..end + 2 {
        let _ = clipping_path(&good[..n]);
    }
    for i in start..end {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            let _ = clipping_path(&f);
        }
    }
    // Knots before any length record, and more knots than a length record counts, are left out.
    let mut extra = saved_path(false, &[(true, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]])]);
    extra[26 * 2 + 3] = 2;
    let mut stray = 2u16.to_be_bytes().to_vec();
    stray.resize(26, 0);
    extra.splice(26..26, stray);
    let path = clipping_path(&red_psd(&[resource(2000, b"P", &extra), clipping_name(b"P")].concat())).unwrap();
    assert_eq!(path.subpaths.iter().map(|s| s.anchors.len()).collect::<Vec<_>>(), [2]);
}

#[test]
fn damaged_and_unsupported_files_are_refused_without_a_panic() {
    let good = psd(2, 4, (3, 2), 8, 3, &[], &[], &layer_count(-1, true), &raw(&[&[1; 6], &[2; 6], &[3; 6], &[4; 6]]));
    assert!(decode(&good, 1 << 30, naive).is_ok());
    for n in 0..good.len() {
        assert!(decode(&good[..n], 1 << 30, naive).is_err(), "cut at {n}");
        let _ = resolution(&good[..n]);
    }
    // Every byte changed in turn: an error or an image, never a panic.
    for i in 0..good.len() {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            let _ = decode(&f, 1 << 30, naive);
            let _ = resolution(&f);
        }
    }
    // An image too large for the memory allowed is refused before anything is allocated.
    let huge = psd(2, 3, (300_000, 300_000), 16, 3, &[], &[], &[], &[0, 0]);
    assert!(decode(&huge, 1 << 30, naive).unwrap_err().contains("too large"));
    // A mode there is no such number for, and a depth a mode doesn't have.
    assert!(decode(&psd(1, 3, (1, 1), 8, 5, &[], &[], &[], &raw(&[&[0], &[0], &[0]])), 1 << 30, naive).unwrap_err().contains("unknown colour mode"));
    assert!(decode(&psd(1, 4, (1, 1), 32, 4, &[], &[], &[], &[0, 0]), 1 << 30, naive).is_err());
    // A placed file with a damaged image reports it.
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let cut = &good[..good.len() - 3];
    assert!(s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": vectorcraft_format::base64_encode(cut)})).is_err());
}
