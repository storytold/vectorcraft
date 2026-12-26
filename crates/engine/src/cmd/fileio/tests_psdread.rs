//! Reading Photoshop documents (#918): the merged image of every colour mode, depth and
//! compression, PSB files, transparency, the resolution, the clipping path, and damaged files
//! refused without a panic.

use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, NodeId, NodeKind};

use super::psdread::{clipping_path, decode, is_psd, resolution};
use super::*;

/// A Photoshop document built from its parts: `version` 1 (PSD) or 2 (PSB), the header's fields,
/// then the colour mode data, resources, layer and mask section and image data as given.
#[allow(clippy::too_many_arguments)]
fn psd(
    version: u16,
    channels: u16,
    (w, h): (u32, u32),
    depth: u16,
    mode: u16,
    palette: &[u8],
    resources: &[u8],
    layers: &[u8],
    image: &[u8],
) -> Vec<u8> {
    let mut f = b"8BPS".to_vec();
    f.extend(version.to_be_bytes());
    f.extend([0; 6]);
    f.extend(channels.to_be_bytes());
    f.extend(h.to_be_bytes());
    f.extend(w.to_be_bytes());
    f.extend(depth.to_be_bytes());
    f.extend(mode.to_be_bytes());
    for part in [palette, resources] {
        f.extend((part.len() as u32).to_be_bytes());
        f.extend(part);
    }
    if version == 2 {
        f.extend((layers.len() as u64).to_be_bytes());
    } else {
        f.extend((layers.len() as u32).to_be_bytes());
    }
    f.extend(layers);
    f.extend(image);
    f
}

/// Raw image data: the compression method (0), then the planes.
fn raw(planes: &[&[u8]]) -> Vec<u8> {
    let mut d = vec![0, 0];
    planes.iter().for_each(|p| d.extend(*p));
    d
}

/// A layer and mask section whose layer info holds just the layer `count` (negative: the merged
/// image's first extra channel is its transparency).
fn layer_count(count: i16, psb: bool) -> Vec<u8> {
    let mut s = if psb { 2u64.to_be_bytes().to_vec() } else { 2u32.to_be_bytes().to_vec() };
    s.extend(count.to_be_bytes());
    s
}

/// Straight sRGB through a naive CMYK conversion (tests don't depend on colour settings).
fn naive(c: [f32; 4]) -> [f32; 3] {
    [0, 1, 2].map(|i| (1.0 - c[i]) * (1.0 - c[3]))
}

fn pixels(f: &[u8]) -> Vec<[u8; 4]> {
    decode(f, 1 << 30, naive).unwrap().pixels().map(|p| p.0).collect()
}

/// A synthetic layered TIFF whose merged RGB image is the supplied composite and whose
/// Photoshop layer data is built independently from the layer pixels.
fn layered_tiff(layer: &[u8], composite: &[u8]) -> Vec<u8> {
    layered_tiff_with_resources(layer, composite, None)
}

fn layered_tiff_with_resources(layer: &[u8], composite: &[u8], resources: Option<&[u8]>) -> Vec<u8> {
    use craft_psd::{LayerSpec, PixelData, PsdBuilder};

    assert!(layer.len().is_multiple_of(4));
    let layer_width = (layer.len() / 4) as u32;
    let width = layer_width + 1;
    assert_eq!(composite.len(), width as usize * 4);
    let mut psd = PsdBuilder::new(width, 1);
    psd.push_layer(LayerSpec::new("Synthetic layer", 1, 0, layer_width, 1, PixelData::Rgba8(layer.to_vec())));
    psd.composite(PixelData::Rgba8(composite.to_vec()));
    let mut psd = psd.build().unwrap();
    let source = craft_psd::tiff::ImageSourceData::take_from_psd(&mut psd);
    let (source, warnings) = source.into_bytes(craft_psd::tiff::ByteOrder::Little).unwrap();
    assert!(warnings.is_empty());

    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut cursor).unwrap();
        let mut image = encoder.new_image::<tiff::encoder::colortype::RGB8>(width, 1).unwrap();
        image.encoder().write_tag(tiff::tags::Tag::Unknown(37724), source.as_slice()).unwrap();
        if let Some(resources) = resources {
            image.encoder().write_tag(tiff::tags::Tag::Unknown(34377), resources).unwrap();
        }
        let rgb: Vec<_> = composite.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
        image.write_data(&rgb).unwrap();
    }
    cursor.into_inner()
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

// These resource blocks are synthetic, with byte order encoded independently of the TIFF writer.
fn tiff_resource(little: bool, id: u16, name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut bytes = if little { b"MIB8".to_vec() } else { b"8BIM".to_vec() };
    bytes.extend(if little { id.to_le_bytes() } else { id.to_be_bytes() });
    bytes.push(name.len() as u8);
    bytes.extend(name);
    bytes.resize(bytes.len() + (name.len() + 1) % 2, 0);
    let size = data.len() as u32;
    bytes.extend(if little { size.to_le_bytes() } else { size.to_be_bytes() });
    bytes.extend(data);
    bytes.resize(bytes.len() + data.len() % 2, 0);
    bytes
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

/// A channel's display information: a color space and its four components, a solidity in percent
/// and the channel's kind (2: a spot ink, 0 and 1: a saved selection).
type Display = (u16, [u16; 4], u16, u8);

const FULL: u16 = u16::MAX;
const CYAN: Display = (0, [0, FULL, FULL, 0], 0, 2);
const MAGENTA: Display = (0, [FULL, 0, FULL, 0], 0, 2);
const BLACK: Display = (0, [0; 4], 0, 2);
const SELECTION: Display = (0, [FULL, 0, 0, 0], 50, 1);

/// Channel display information, each record followed by `pad` zero bytes.
fn display_records(channels: &[Display], pad: usize) -> Vec<u8> {
    let mut d = vec![];
    for &(space, components, solidity, kind) in channels {
        d.extend(space.to_be_bytes());
        d.extend(components.iter().flat_map(|c| c.to_be_bytes()));
        d.extend(solidity.to_be_bytes());
        d.push(kind);
        d.resize(d.len() + pad, 0);
    }
    d
}

/// Resource 1077: a version, then a record a channel.
fn display_info(channels: &[Display]) -> Vec<u8> {
    resource(1077, b"", &[&1u32.to_be_bytes()[..], &display_records(channels, 0)].concat())
}

/// A one-row, 8-bit Multichannel document of raw `planes` (0 is solid ink).
fn multichannel(resources: &[u8], planes: &[&[u8]]) -> Vec<u8> {
    psd(1, planes.len() as u16, (planes[0].len() as u32, 1), 8, 7, &[], resources, &[], &raw(planes))
}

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
fn multichannel_files_open_and_place_as_their_merged_image() {
    let res = [&144u32.to_be_bytes()[2..], &[0, 0, 0, 1, 0, 1], &144u32.to_be_bytes()[2..], &[0, 0, 0, 1, 0, 1]].concat();
    let resources = [display_info(&[CYAN, MAGENTA]), resource(1005, b"", &res)].concat();
    // A negative layer count means transparency in the modes that have it.
    let f = psd(1, 2, (2, 1), 8, 7, &[], &resources, &layer_count(-1, false), &raw(&[&[0, 255], &[255, 0]]));
    let params = json!({"name": "inks.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
    let check = |doc: &Document, id: NodeId| {
        let NodeKind::Image(im) = &doc.node(id).unwrap().kind else { panic!("the merged image") };
        let decoded = craft_image_codecs::decode(&doc.images.get(&im.key).unwrap().bytes).unwrap().to_rgba8();
        assert_eq!(decoded.as_chunks::<4>().0, [[0, 255, 255, 255], [255, 0, 255, 255]]);
    };
    let mut s = Session::new();
    assert_eq!(s.execute("document.psdInfo", &params).unwrap()["layers"], 0);
    // Opening and placing say that the plates are gone.
    let note = json!([super::psdread::MULTICHANNEL_NOTE]);
    for layers in [false, true] {
        let r = s.execute("document.open", &merge(params.clone(), json!({"layers": layers}))).unwrap();
        assert_eq!(r["warnings"], note, "layers {layers}: {r}");
        let doc = &s.doc().unwrap().doc;
        check(doc, doc.layers[0].children().unwrap()[0].id);
    }
    s.execute("file.new", &json!({"width": 40, "height": 20})).unwrap();
    for layers in [false, true] {
        let r = s.execute("file.place", &merge(params.clone(), json!({"layers": layers}))).unwrap();
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(1.0), Some(0.5)), "2 × 1 pixels at 144 ppi: {r}");
        assert_eq!(r["warnings"], note, "layers {layers}: {r}");
        check(&s.doc().unwrap().doc, NodeId(r["ids"][0].as_u64().unwrap()));
    }
    // Writing over the file it was opened from needs `acknowledgeLoss`.
    let path = std::env::temp_dir().join(format!("vc-multichannel-{}.psd", std::process::id()));
    let f = multichannel(&display_info(&[CYAN, MAGENTA]), &[&[0, 255], &[255, 0]]);
    std::fs::write(&path, &f).unwrap();
    let over = json!({"path": path.to_string_lossy(), "format": "psd"});
    s.execute("document.open", &over).unwrap();
    let e = s.execute("document.export", &over).unwrap_err().to_string();
    assert!(e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), f);
    s.execute("document.export", &merge(over, json!({"acknowledgeLoss": true}))).unwrap();
    std::fs::remove_file(path).unwrap();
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

#[test]
fn cmyk_psd_links_keep_inks_profile_resolution_and_clipping() {
    let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap();
    let mut res = Vec::new();
    res.extend((144u32 << 16).to_be_bytes());
    res.extend([0, 1, 0, 1]);
    res.extend((144u32 << 16).to_be_bytes());
    res.extend([0, 1, 0, 1]);
    let make = |clip: &[u8], ink: u8| {
        let resources = [resource(1039, b"", &profile), resource(1005, b"", &res), clip.to_vec()].concat();
        psd(1, 4, (2, 1), 8, 4, &[], &resources, &[], &raw(&[&[255 - ink; 2], &[127; 2], &[63; 2], &[223; 2]]))
    };
    let dir = vectorcraft_testkit::TempDir::new("psd-cmyk-links");
    let cut = write_file(&dir, "cut.psd", &make(&triangle_resources(), 64));
    let square = write_file(&dir, "square.psd", &make(&square_resources(), 96));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 10, "colorMode": "cmyk"})).unwrap();
    assert_eq!(s.execute("file.place.info", &json!({"path": cut})).unwrap()["colorMode"], "CMYK");
    let r = s.execute("file.place", &json!({"path": cut, "at": [0.5, 0.25]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    let id = r["image"].as_u64().unwrap();
    assert_eq!(r["width"], 1.0);
    assert_eq!(r["height"], 0.5);
    let check = |s: &mut Session, ink, linked| {
        let info = s.execute("links.info", &json!({"id": id})).unwrap();
        assert_eq!(info["colorMode"], "CMYK");
        assert_eq!(info["linked"], linked);
        assert_eq!(info["ppi"], json!([144.0, 144.0]));
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &d.node(NodeId(id)).unwrap().kind else { panic!("placed image") };
        let blob = d.images.get(&im.key).unwrap();
        assert_eq!(blob.cmyk().unwrap().data, [ink, 128, 192, 32, ink, 128, 192, 32]);
        assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(profile.as_ref()));
        assert_eq!(
            super::load::image_clip(blob),
            Some(clipping_path(&make(&if ink == 64 { triangle_resources() } else { square_resources() }, ink)).unwrap())
        );
    };
    check(&mut s, 64, true);
    let triangle = clip_group(&s.doc().unwrap().doc, group);
    s.execute("links.relink", &json!({"ids": [id], "path": square})).unwrap();
    check(&mut s, 96, true);
    assert_ne!(clip_group(&s.doc().unwrap().doc, group).0, triangle.0);
    std::fs::write(&square, make(&triangle_resources(), 64)).unwrap();
    s.execute("links.update", &json!({"ids": [id]})).unwrap();
    check(&mut s, 64, true);
    assert_eq!(clip_group(&s.doc().unwrap().doc, group), triangle);
    s.execute("links.embed", &json!({"ids": [id]})).unwrap();
    check(&mut s, 64, false);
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

/// A layer and mask section with a layer info of just the layer `count` (none for 0), an empty
/// global layer mask info and tagged `blocks`: each one's signature, key and data. In a PSB,
/// `Patt` and `MTrn` use 4-byte lengths. The other test blocks use 8-byte lengths.
fn tagged_layers(count: i16, blocks: &[(&[u8; 4], &[u8; 4], &[u8])], psb: bool) -> Vec<u8> {
    let length = |n: usize, long: bool| if long { (n as u64).to_be_bytes().to_vec() } else { (n as u32).to_be_bytes().to_vec() };
    let mut s = if count == 0 { length(0, psb) } else { layer_count(count, psb) };
    s.extend([0; 4]);
    for (signature, key, data) in blocks {
        s.extend(*signature);
        s.extend(*key);
        s.extend(length(data.len(), psb && !matches!(*key, b"Patt" | b"MTrn")));
        s.extend(*data);
        s.resize(s.len() + data.len().next_multiple_of(4) - data.len(), 0);
    }
    s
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

#[test]
fn a_cmyk_file_with_tagged_transparency_is_not_read_as_opaque_inks() {
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let file = |layers: &[u8]| psd(1, 5, (1, 1), 8, 4, &[], &[], layers, &raw(&planes));
    let read = |f: &[u8]| super::psdread::decode_cmyk(f, 1 << 30).unwrap();
    assert!(read(&file(&tagged_layers(1, &[(b"8BIM", b"Mt32", &[])], false))).is_none());
    // The fifth channel of a file without the tag is a saved selection.
    assert!(read(&file(&tagged_layers(1, &[], false))).is_some());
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

/// A 60 × 40 pt document: a red square on a transparent page, and a half-transparent blue one.
fn art() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 40})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s
}

fn exported(s: &mut Session, p: Value) -> Vec<u8> {
    let r = s.execute("document.export", &p).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

#[test]
fn psd_exports_open_and_place_again() {
    let mut s = art();
    let png = craft_image_codecs::decode(&exported(&mut s, json!({"format": "png"})))
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    for (options, what) in [(json!({}), "layered RGB"), (json!({"layers": false}), "flat RGB"), (json!({"colorModel": "gray"}), "grey")] {
        let f = exported(&mut s, merge(json!({"format": "psd"}), options));
        let back = decode(&f, 1 << 30, naive).unwrap();
        assert_eq!(back.dimensions(), png.dimensions(), "{what}");
        let (red, clear, blue) = (back.get_pixel(10, 20).0, back.get_pixel(35, 20).0, back.get_pixel(50, 20).0);
        if what == "layered RGB" {
            assert_eq!((red, clear[3]), ([255, 0, 0, 255], 0), "{what}");
            assert!(blue[2] >= 250 && blue[0] <= 3 && (blue[3] as i32 - png.get_pixel(50, 20).0[3] as i32).abs() <= 1, "{what}: {blue:?}");
        } else if what == "flat RGB" {
            assert_eq!((red, clear), ([255, 0, 0, 255], [255, 255, 255, 255]), "{what}: flat files are on white");
        } else {
            assert!(red[0] == red[1] && red[3] == 255, "{what}: {red:?}");
        }
        // Open and Place take it by its content, whatever its name.
        let r = s.execute("document.open", &json!({"name": "back.bin", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        assert_eq!(r["format"], "psd", "{what}");
        let d = &s.doc().unwrap().doc;
        assert!((d.artboards[0].rect.width() - 60.0).abs() < 1e-6, "{what}");
    }
    let r = s.execute("document.formats", &json!({})).unwrap();
    assert!(r["readable"].as_array().unwrap().iter().any(|v| v == "psd"));
    assert!(PLACE_EXTS.contains(&"psd") && PLACE_EXTS.contains(&"psb") && OPEN_EXTS.contains(&"psb"));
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

/// An image resource block: `8BIM`, `id`, `name` as a Pascal string padded to an even size, then
/// `data` padded to an even size.
fn resource(id: u16, name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut r = b"8BIM".to_vec();
    r.extend(id.to_be_bytes());
    r.push(name.len() as u8);
    r.extend(name);
    if name.len().is_multiple_of(2) {
        r.push(0);
    }
    r.extend((data.len() as u32).to_be_bytes());
    r.extend(data);
    if !data.len().is_multiple_of(2) {
        r.push(0);
    }
    r
}

/// A path point record's 8 bytes: `[x, y]` as fractions of the image's width and height, stored
/// vertical first as signed 8.24 fixed-point numbers.
fn point([x, y]: [f64; 2]) -> Vec<u8> {
    [y, x].iter().flat_map(|v| ((v * f64::from(1 << 24)).round() as i32).to_be_bytes()).collect()
}

/// A saved path's records: the fill rule record, an initial fill record saying whether the fill
/// starts with all pixels, then each subpath (closed or not) of corner knots without handles.
fn saved_path(all_pixels: bool, subpaths: &[(bool, &[[f64; 2]])]) -> Vec<u8> {
    let record = |selector: u16, body: Vec<u8>| {
        let mut r = selector.to_be_bytes().to_vec();
        r.extend(body);
        r.resize(26, 0);
        r
    };
    let mut d = record(6, vec![]);
    d.extend(record(8, vec![0, u8::from(all_pixels)]));
    for (closed, knots) in subpaths {
        d.extend(record(if *closed { 0 } else { 3 }, (knots.len() as u16).to_be_bytes().to_vec()));
        for k in *knots {
            d.extend(record(if *closed { 2 } else { 5 }, [point(*k), point(*k), point(*k)].concat()));
        }
    }
    d
}

/// The clipping path resource (2999) naming the saved path `name`, with a flatness of 0 and the
/// fill rule left as it is.
fn clipping_name(name: &[u8]) -> Vec<u8> {
    let mut d = vec![name.len() as u8];
    d.extend(name);
    d.extend([0; 6]);
    resource(2999, b"", &d)
}

/// A 100 × 50 pixel red RGB document with `resources`, flat or with a layer count of 0.
fn red_psd(resources: &[u8]) -> Vec<u8> {
    psd(1, 3, (100, 50), 8, 3, &[], resources, &[], &raw(&[&[255; 5000], &[0; 5000], &[0; 5000]]))
}

/// The triangle saved as "Outline", another path saved as "Other", and the clipping path naming
/// "Outline".
fn triangle_resources() -> Vec<u8> {
    let other = saved_path(false, &[(true, &[[0.0, 0.0], [0.1, 0.0], [0.1, 0.1]])]);
    let outline = saved_path(false, &[(true, &[[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]])]);
    [resource(2000, b"Other", &other), resource(2001, b"Outline", &outline), clipping_name(b"Outline")].concat()
}

/// A 100 × 50 pixel PSD document that names a triangle as its clipping path.
pub(crate) fn clipped_psd() -> Vec<u8> {
    red_psd(&triangle_resources())
}

/// `parent` puts the clip group a PSD file comes in as, whole, on top of the layer or group it
/// names, whatever the current layer; one that takes no art, and `parent` with `replace` or
/// `template`, are refused with nothing changed.
#[test]
fn place_with_parent_puts_a_clipped_psd_whole_in_the_layer_or_group() {
    let data = vectorcraft_format::base64_encode(&clipped_psd());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let made = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let rect = made(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap());
    let group = made(s.execute("object.newGroup", &json!({"parent": layer.0})).unwrap());
    let other = made(s.execute("layer.new", &json!({})).unwrap());
    for parent in [group, layer] {
        let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "parent": parent.0})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let d = &s.doc().unwrap().doc;
        assert_eq!(r["image"], clip_group(d, id).2.0, "{r}");
        assert_eq!(d.node(parent).unwrap().children().unwrap().last().unwrap().id, id);
        assert_eq!(d.node(other).unwrap().children().unwrap().len(), 0);
    }
    let layers = |s: &Session| format!("{:?}", s.doc().unwrap().doc.layers);
    s.execute("layer.setProps", &json!({"id": other.0, "locked": true})).unwrap();
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    let before = layers(&s);
    for (more, says) in [
        (json!({"parent": rect.0}), "is not a layer or group"),
        (json!({"parent": 999_999}), "no layer or group 999999"),
        (json!({"parent": "x"}), "`parent` must be a whole number"),
        (json!({"parent": other.0}), "the layer or group is hidden or locked"),
        (json!({"parent": layer.0, "replace": true}), "drop parent"),
        (json!({"parent": layer.0, "template": true}), "drop parent"),
    ] {
        let e = s.execute("file.place", &merge(json!({"name": "cut.psd", "dataBase64": data}), more.clone())).unwrap_err().to_string();
        assert!(e.contains(says), "{more}: {e}");
        assert_eq!(layers(&s), before, "{more}");
    }
}

/// `file.place` with `parent` refuses an image that would go first in an ordinary group named as a
/// tracing, which would make the group one. A clip group goes in, and then so does the image.
#[test]
fn place_with_parent_never_makes_a_group_a_tracing() {
    let plain = vectorcraft_format::base64_encode(&red_psd(&[]));
    let clipped = vectorcraft_format::base64_encode(&clipped_psd());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let group = NodeId(s.execute("object.newGroup", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setProps", &json!({"ids": [group.0], "name": crate::cmd::TRACE_NAME})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (format!("{:?}", st.doc.layers), st.history.undo.len())
    };
    let before = state(&s);
    let e = s.execute("file.place", &json!({"name": "plain.psd", "dataBase64": plain, "parent": group.0})).unwrap_err().to_string();
    assert!(e.contains("Only Image Trace can make a tracing"), "{e}");
    assert_eq!(state(&s), before);
    for (name, data) in [("cut.psd", &clipped), ("plain.psd", &plain)] {
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": data, "parent": group.0})).unwrap();
        let g = s.doc().unwrap().doc.node(group).unwrap();
        assert_eq!(g.children().unwrap().last().unwrap().id.0, r["ids"][0], "{name}");
        assert!(!crate::cmd::is_trace_group(g), "{name}");
    }
}

/// The clip group a PSD file comes in as: its clipping path's anchors (pt), whether that path
/// uses the even-odd rule, and the image it clips.
fn clip_group(d: &Document, id: NodeId) -> (Vec<[f64; 2]>, bool, NodeId) {
    let Some(NodeKind::Group { children, clip: true }) = d.node(id).map(|n| &n.kind) else { panic!("not a clip group: {:?}", d.node(id)) };
    let [path, image] = &children[..] else { panic!("{} children", children.len()) };
    let NodeKind::Path { path: p, rule, clipping: true, .. } = &path.kind else { panic!("not a clipping path") };
    assert!(matches!(image.kind, NodeKind::Image(_)));
    let anchors = p.anchors().map(|(_, _, a)| [a.p.x, a.p.y]).collect();
    (anchors, *rule == craft_geom::FillRule::EvenOdd, image.id)
}

#[test]
fn the_clipping_path_clips_the_merged_image_on_place_and_open() {
    let f = red_psd(&triangle_resources());
    let triangle = vec![[50.0, 0.0], [100.0, 50.0], [0.0, 50.0]];
    let data = vectorcraft_format::base64_encode(&f);
    // Place: one clip group of the named path, not the other, at 100 % (72 ppi: a pixel a point).
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [50, 25]})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let (anchors, even_odd, image) = clip_group(&s.doc().unwrap().doc, id);
    assert_eq!((anchors, even_odd), (triangle.clone(), true));
    assert_eq!(r["image"], image.0, "{r}");
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(100.0), Some(50.0)));
    // Open with layers off, and a flat file opened with layers on, as its merged image.
    for params in [json!({"layers": false}), json!({})] {
        s.execute("document.open", &merge(json!({"name": "cut.psd", "dataBase64": data}), params.clone())).unwrap();
        let d = &s.doc().unwrap().doc;
        let top = d.layers[0].children().unwrap();
        assert_eq!(top.len(), 1, "{params}");
        assert_eq!(top[0].name.as_deref(), Some("cut.psd"), "{params}");
        let group = top[0].id;
        let (anchors, even_odd, _) = clip_group(d, group);
        assert_eq!((anchors, even_odd), (triangle.clone(), true), "{params}");
        // The corner outside the triangle draws nothing; its middle draws red.
        let png = image::load_from_memory(&exported(&mut s, json!({"format": "png"}))).unwrap().to_rgba8();
        assert_eq!((png.get_pixel(2, 2).0[3], png.get_pixel(50, 40).0), (0, [255, 0, 0, 255]), "{params}");
        // The clipping path is an ordinary path: releasing the clipping mask leaves the image whole.
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        s.execute("object.clippingMask.release", &json!({})).unwrap();
        let png = image::load_from_memory(&exported(&mut s, json!({"format": "png"}))).unwrap().to_rgba8();
        assert_eq!(png.get_pixel(2, 2).0, [255, 0, 0, 255], "{params}");
    }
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

/// A square saved as "Square" and the clipping path naming it.
fn square_resources() -> Vec<u8> {
    let square = saved_path(false, &[(true, &[[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]])]);
    [resource(2000, b"Square", &square), clipping_name(b"Square")].concat()
}

/// `bytes` written as `name` in `dir`, by its path.
fn write_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().into_owned()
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

/// links.relink follows the clipping path of a linked PSD file for an image changed by Perspective
/// Distort or Free Distort too: the new file's clipping path is mapped through the image's corners,
/// a clip group of the old file's clipping path loses it when the new file names none, and a later
/// file's clipping path clips it again.
#[test]
fn relink_follows_the_clipping_path_of_a_distorted_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-relink-distorted");
    let cut = write_file(&dir, "cut.psd", &red_psd(&triangle_resources()));
    let square = write_file(&dir, "square.psd", &red_psd(&square_resources()));
    let plain = write_file(&dir, "plain.psd", &red_psd(&[]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"path": cut, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
    let node = |s: &Session| s.doc().unwrap().doc.node(image).unwrap().clone();
    assert!(node(&s).is_distorted_image());
    let corners = node(&s).image_corners().unwrap();
    // A path's anchors (in the image's pixels) where the image's corners put them.
    let mapped = |s: &Session, pixels: &[[f64; 2]]| -> Vec<[f64; 2]> {
        let map = node(s).image_map().unwrap();
        pixels.iter().map(|[x, y]| map.apply(craft_geom::Point::new(*x, *y)).unwrap()).map(|p| [p.x, p.y]).collect()
    };
    let near =
        |a: &[[f64; 2]], b: &[[f64; 2]]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
    let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
    let triangle = mapped(&s, &[[50.0, 0.0], [100.0, 50.0], [0.0, 50.0]]);
    assert!(near(&anchors, &triangle) && even_odd && held == image, "{anchors:?} vs {triangle:?}");
    s.execute("links.relink", &json!({"ids": [image.0], "path": square})).unwrap();
    let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
    let squared = mapped(&s, &[[25.0, 12.5], [75.0, 12.5], [75.0, 37.5], [25.0, 37.5]]);
    assert!(near(&anchors, &squared) && even_odd && held == image, "the new file's clipping path: {anchors:?} vs {squared:?}");
    assert_eq!(node(&s).image_corners().unwrap(), corners);
    s.execute("links.relink", &json!({"ids": [image.0], "path": plain})).unwrap();
    match s.doc().unwrap().doc.node(group).map(|n| &n.kind) {
        Some(NodeKind::Group { children, clip: false }) => assert_eq!(children.iter().map(|c| c.id).collect::<Vec<_>>(), [image]),
        other => panic!("a plain group of the image: {other:?}"),
    }
    s.execute("links.relink", &json!({"ids": [image.0], "path": cut})).unwrap();
    let (anchors, _, held) = clip_group(&s.doc().unwrap().doc, group);
    assert!(near(&anchors, &triangle) && held == image, "clipped again: {anchors:?} vs {triangle:?}");
    assert!(node(&s).is_distorted_image());
    assert_eq!(node(&s).image_corners().unwrap(), corners);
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
        let Some(NodeKind::Group { children, .. }) = s.doc().unwrap().doc.node(group).map(|n| &n.kind) else { panic!("a clip group") };
        let mask = children[0].id;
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
        (_, Some(NodeKind::Group { children: a, clip: true }), Some(NodeKind::Group { children: b, clip: true })) => {
            assert_eq!(a.len(), 2, "{edit}, folder: {folder}: a clip group was nested inside the edited mask");
            let path = |c: &std::sync::Arc<vectorcraft_doc::Node>| match &c.kind {
                NodeKind::Path { path, .. } => path.anchors().map(|(_, _, a)| [a.p.x, a.p.y]).collect::<Vec<_>>(),
                _ => vec![],
            };
            assert_eq!((path(&a[0]), a[1].id), (path(&b[0]), image), "{edit}, folder: {folder}: the clipping mask");
        }
        other => panic!("{edit}, folder: {folder}: {other:?}"),
    }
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
    let clip = match d.node(group).map(|n| &n.kind) {
        Some(NodeKind::Group { children, .. }) => children[0].id,
        other => panic!("{other:?}"),
    };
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

/// An RGB profile of sRGB's curves with its red and green primaries swapped: the numbers (200, 40,
/// 90) are the sRGB color (40, 200, 90).
pub(super) fn swapped_rgb_profile() -> Vec<u8> {
    let mut icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let mut swapped = 0;
    for tag in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        let to: &[u8; 4] = match &tag[..4] {
            b"rXYZ" => b"gXYZ",
            b"gXYZ" => b"rXYZ",
            _ => continue,
        };
        tag[..4].copy_from_slice(to);
        swapped += 1;
    }
    assert_eq!(swapped, 2);
    icc
}

/// An 8-bit ICC lookup table from `inputs` to `outputs` channels with two grid points each, `clut`
/// the output of every corner, the last input channel varying fastest.
fn lookup_table(inputs: u8, outputs: u8, clut: Vec<u8>) -> Vec<u8> {
    let mut lut = [b"mft1\0\0\0\0".as_slice(), &[inputs, outputs, 2, 0]].concat();
    for v in [1u32, 0, 0, 0, 1, 0, 0, 0, 1] {
        lut.extend((v << 16).to_be_bytes());
    }
    let ramp: Vec<u8> = (0..=255).collect();
    lut.extend(ramp.repeat(usize::from(inputs)));
    assert_eq!(clut.len(), (1 << inputs) * usize::from(outputs));
    lut.extend(clut);
    lut.extend(ramp.repeat(usize::from(outputs)));
    lut.resize(lut.len().next_multiple_of(4), 0);
    lut
}

/// A profile whose header names `spaces` (class, color space, connection space) and whose
/// `tables`, each under its two tags, stand before a D50 white point.
fn table_profile(spaces: &[u8; 12], tables: &[([&[u8; 4]; 2], Vec<u8>)]) -> Vec<u8> {
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D].map(u32::to_be_bytes).concat();
    let mut icc = vec![0; 128];
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..24].copy_from_slice(spaces);
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..80].copy_from_slice(&d50);
    let tags = tables.len() * 2 + 1;
    icc.extend((tags as u32).to_be_bytes());
    let mut at = 132 + tags * 12;
    let mut data = vec![];
    let mut tag = |sig: &[u8; 4], at: usize, len: usize| {
        icc.extend(sig);
        icc.extend((at as u32).to_be_bytes());
        icc.extend((len as u32).to_be_bytes());
    };
    for (sigs, table) in tables {
        for sig in sigs {
            tag(sig, at, table.len());
        }
        at += table.len();
        data.extend_from_slice(table);
    }
    tag(b"wtpt", at, 20);
    icc.extend([data, b"XYZ \0\0\0\0".to_vec(), d50].concat());
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc
}

/// A CMYK profile of 8-bit lookup tables whose lightness is 100 × (1 − K), neutral, whatever the
/// other inks are; from Lab, it prints 1 − L / 100 of black ink alone.
pub(super) fn black_ink_only_profile() -> Vec<u8> {
    // L, a and b of no black ink, then of all of it.
    let to_lab = lookup_table(4, 3, [255, 128, 128, 0, 128, 128].repeat(8));
    // C, M, Y and K of L 0 (each a and b), then of L 100.
    let to_inks = lookup_table(3, 4, [[0, 0, 0, 255].repeat(4), vec![0; 16]].concat());
    table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], to_lab), ([b"B2A0", b"B2A1"], to_inks)])
}

/// A scanner's RGB profile whose lightness is 100 × red, neutral, whatever green and blue are. It
/// has no table from Lab, so nothing converts into it.
pub(in crate::cmd) fn one_way_rgb_profile() -> Vec<u8> {
    let to_lab = lookup_table(3, 3, [[0, 128, 128].repeat(4), [255, 128, 128].repeat(4)].concat());
    table_profile(b"scnrRGB Lab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// A scanner's RGB profile whose eight corners show as sRGB numbers from 0.3 to 1.0, so each of its
/// numbers shows a color of its own. It has no table from Lab, so nothing converts into it.
pub(in crate::cmd) fn one_way_color_profile() -> Vec<u8> {
    let corner = |i: u8| {
        let rgb = [4, 2, 1].map(|bit| if i & bit == 0 { 0.3 } else { 1.0 });
        let lab = vectorcraft_color::cms::lab::srgb_to_lab(rgb);
        [lab.l * 2.55, lab.a + 128.0, lab.b + 128.0].map(|v| v.round() as u8)
    };
    let to_lab = lookup_table(3, 3, (0..8).flat_map(corner).collect());
    table_profile(b"scnrRGB Lab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// The image resource that embeds `icc`.
pub(super) fn icc_resource(icc: &[u8]) -> Vec<u8> {
    resource(1039, b"", icc)
}

/// The ICC profile and the pixels of the PNG `blob` holds.
pub(super) fn tagged_png(blob: &ImageBlob) -> (Option<Vec<u8>>, image::RgbaImage) {
    use image::ImageDecoder as _;
    assert_eq!(blob.mime, "image/png");
    let mut d = image::codecs::png::PngDecoder::new(std::io::Cursor::new(blob.bytes.as_slice())).unwrap();
    let icc = d.icc_profile().unwrap();
    (icc, image::DynamicImage::from_decoder(d).unwrap().to_rgba8())
}

/// Whether each channel of `a` is within `by` of the same channel of `b`.
pub(super) fn near(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
    a[0].abs_diff(b[0]) <= by && a[1].abs_diff(b[1]) <= by && a[2].abs_diff(b[2]) <= by && a[3].abs_diff(b[3]) <= by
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

/// A profile that is cut short, of another class or color space, without its signature or too large
/// is left out, as are a grayscale file's RGB profile and the profile of a 32-bit file: the image
/// comes in as it does without a profile.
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
    for (what, make) in [
        ("grayscale", &(|r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]))) as &dyn Fn(&[u8]) -> Vec<u8>),
        ("32 bits", &|r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &half, &half]))),
    ] {
        let [tagged, plain] = [icc_resource(&icc), vec![]].map(|r| raster_image(&make(&r)).unwrap().blob);
        assert!(tagged.bytes == plain.bytes, "{what}: the image without a profile");
    }
}

/// An opened PSD tagged with a profile exports its colors converted from it, and its native file
/// keeps the profile and the numbers.
#[test]
fn a_tagged_psd_exports_its_own_colors_and_saves_its_profile() {
    let icc = swapped_rgb_profile();
    let f = psd(1, 3, (4, 4), 8, 3, &[], &icc_resource(&icc), &[], &raw(&[&[200; 16], &[40; 16], &[90; 16]]));
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "tagged.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
    let shown = |s: &mut Session| image::load_from_memory(&exported(s, json!({"format": "png"}))).unwrap().to_rgba8().get_pixel(2, 2).0;
    let before = shown(&mut s);
    assert!(near(before, [40, 200, 90, 255], 1), "{before:?}");
    let dir = vectorcraft_testkit::TempDir::new("psd-tagged");
    let path = dir.join("tagged.vectorcraft").to_string_lossy().into_owned();
    s.execute("document.save", &json!({"path": path})).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let blobs: Vec<_> = s.doc().unwrap().doc.images.values().map(tagged_png).collect();
    assert_eq!(blobs.len(), 1);
    assert!(blobs[0].0.as_ref() == Some(&icc), "the profile is saved");
    assert_eq!(blobs[0].1.get_pixel(2, 2).0, [200, 40, 90, 255]);
    let after = shown(&mut s);
    assert!(near(after, [40, 200, 90, 255], 1), "{after:?}");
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
