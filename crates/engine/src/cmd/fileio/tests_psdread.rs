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
    assert!(pixels(&l)[0].iter().all(|&v| v >= 253), "{:?}", pixels(&l));
    // Duotone keeps its grayscale data in the merged image.
    assert_eq!(pixels(&psd(1, 1, (1, 1), 8, 8, &[0; 40], &[], &[], &raw(&[&[64]]))), [[64, 64, 64, 255]]);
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

/// Synthetic RGB PSD with two spot inks and a saved selection between them.
fn spot_psd(blue: [u8; 2]) -> Vec<u8> {
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    psd(1, 6, (2, 1), 8, 3, &[], &resources, &[], &raw(&[&[255; 2], &[255; 2], &[255; 2], &[0, 64], &[255, 0], &blue]))
}

fn spot_resources(names: &[u8]) -> Vec<u8> {
    let mut display = 1u32.to_be_bytes().to_vec();
    for (rgb, kind) in [([65535u16, 65535, 65535], 2), ([65535, 0, 0], 1), ([0, 0, 65535], 2)] {
        display.extend([0, 0]);
        display.extend(rgb.into_iter().flat_map(u16::to_be_bytes));
        display.extend([0, 0, 0, 100, kind]);
    }
    [resource(1077, b"", &display), resource(1006, b"", names)].concat()
}

#[test]
fn psd_spot_plate_samples_survive_open_place_relink_and_update() {
    use vectorcraft_pdf::{PrintOptions, PrintSettings, plan, print_inks};
    let dir = vectorcraft_testkit::TempDir::new("psd-spot-links");
    let input = write_file(&dir, "spot.psd", &spot_psd([127, 255]));
    let replacement = write_file(&dir, "replacement.psd", &spot_psd([64, 0]));
    let mut s = Session::new();
    let check = |s: &Session, blue: [u8; 2]| {
        let d = &s.doc().unwrap().doc;
        let settings: PrintSettings = serde_json::from_value(json!({"output":{"mode":"separations"}})).unwrap();
        let names = print_inks(d, &settings).0.into_iter().map(|i| i.name).collect::<Vec<_>>();
        let output = plan(d, &PrintOptions { settings, ..Default::default() }).unwrap();
        assert_eq!(output.plates.len(), 6, "one print plate per process or spot ink");
        for (plate, name) in output.plates.iter().zip(names) {
            let expected = match name.as_str() {
                "TestUnderbase" => [255, 191],
                "TestBlue" => blue,
                "Cyan" | "Magenta" | "Yellow" | "Black" => [0, 0],
                _ => panic!("unexpected print ink {name}"),
            };
            let mut samples = Vec::new();
            plate.visit_images(|_, im| samples.push(plate.image_blob(im).unwrap().coverage().unwrap().2));
            assert_eq!(samples, [expected], "{name}");
        }
    };
    s.execute("document.open", &json!({"path":input})).unwrap();
    check(&s, [128, 0]);
    let check_pdf = |s: &mut Session, overprint: &str| {
        let pdf = exported(s, json!({"format":"pdf","preserveEditing":false,"advanced":{"overprint":overprint}}));
        let roundtrip = vectorcraft_pdf::import(&pdf).unwrap();
        let mut images = Vec::new();
        let mut base = None;
        roundtrip.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                let blob = roundtrip.image_blob(im).unwrap();
                let Some(paint) = n.extras().colorize.as_deref() else {
                    assert!(base.replace(blob.cmyk().unwrap().data).is_none(), "one opaque process image");
                    return;
                };
                let vectorcraft_color::Paint::Solid { swatch: Some(ink), .. } = paint else {
                    panic!("an image colored by a named spot ink");
                };
                assert!(n.colorize_overprints(), "{ink} overprints");
                images.push((ink.clone(), blob.coverage().unwrap().2));
            }
        });
        images.sort();
        assert_eq!(images, [("TestBlue".to_string(), vec![128, 0]), ("TestUnderbase".to_string(), vec![255, 191])]);
        assert_eq!(base.unwrap(), [0; 8]);
    };
    check_pdf(&mut s, "preserve");
    check_pdf(&mut s, "discard");
    s.execute("file.new", &json!({"width":2, "height":1})).unwrap();
    let placed = s.execute("file.place", &json!({"path":input, "link":true})).unwrap();
    assert_eq!(placed["linked"], true);
    let id = placed["ids"][0].as_u64().unwrap();
    check(&s, [128, 0]);
    check_pdf(&mut s, "preserve");
    s.execute("links.relink", &json!({"ids":[id], "path":replacement})).unwrap();
    check(&s, [191, 255]);
    std::fs::write(&replacement, spot_psd([0, 255])).unwrap();
    s.execute("links.update", &json!({"ids":[id]})).unwrap();
    check(&s, [255, 0]);
}

#[test]
fn psd_spot_names_remain_distinct_from_process_and_default_swatches() {
    for (names, expected) in [
        (b"\x05White\x09Selection\x03Red".as_slice(), ["White", "Red"]),
        (b"\x04Cyan\x09Selection\x09Cyan Spot".as_slice(), ["Cyan Spot 2", "Cyan Spot"]),
        (b"\x0e[Registration]\x09Selection\x01X".as_slice(), ["[Registration] Spot", "X"]),
        (b"\x06[None]\x09Selection\x01X".as_slice(), ["[None] Spot", "X"]),
        (b"\0\x09Selection\x0cSpot Color 1".as_slice(), ["Spot Color 1 2", "Spot Color 1"]),
    ] {
        let f = psd(1, 6, (1, 1), 8, 3, &[], &spot_resources(names), &[], &raw(&[&[255], &[255], &[255], &[0], &[255], &[64]]));
        let mut s = Session::new();
        s.execute("document.open", &json!({"name":"spots.psd", "dataBase64":vectorcraft_format::base64_encode(&f)})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.swatch("[None]").unwrap().paint.is_none());
        for name in expected {
            assert!(doc.swatch(name).is_some_and(|swatch| swatch.spot), "{name}");
        }
    }
}

#[test]
fn short_psd_packbits_spot_row_leaves_out_spots_with_a_warning() {
    // Valid two-sample rows up to the final spot; its literal packet claims two samples.
    let data = [0, 1, 0, 2, 0, 2, 0, 2, 0, 2, 0, 2, 0, 2, 255, 255, 255, 255, 255, 255, 255, 0, 255, 255, 1, 127];
    let bytes = psd(1, 6, (2, 1), 8, 3, &[], &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), &[], &data);
    let dir = vectorcraft_testkit::TempDir::new("psd-short-spot-row");
    let input = write_file(&dir, "short-row.psd", &bytes);
    let mut s = Session::new();
    for (command, params) in [("document.open", json!({"path":input})), ("file.place", json!({"path":input, "link":true}))] {
        let result = s.execute(command, &params).unwrap();
        assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("PSD spot channels were left out")), "{result}");
        assert!(!s.doc().unwrap().doc.swatches_iter().any(|swatch| swatch.name == "TestBlue" && swatch.spot));
    }
}

#[test]
fn placing_a_flat_spot_psd_with_layers_enabled_has_no_merge_warning() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":30, "height":30})).unwrap();
    let p = json!({"name":"spots.psd", "dataBase64":vectorcraft_format::base64_encode(&spot_psd([127, 255])), "layers":true});
    let r = s.execute("file.place", &p).unwrap();
    assert_eq!(r["warnings"], json!([]));
    assert!(s.doc().unwrap().doc.swatch("TestBlue").is_some_and(|s| s.spot));
}

#[test]
fn cmyk_psd_with_spots_keeps_its_profile_and_honors_output_conversion() {
    let mut profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap().to_vec();
    // Its LUT tags are also valid in ICC 4.2, which the PDF 1.7 writer can embed.
    profile[9] = 0x20;
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let make = |ink: u8| psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[255 - ink], &[127], &[255], &[255], &[0], &[255], &[64]]));
    let dir = vectorcraft_testkit::TempDir::new("psd-profile-with-spots");
    let first = write_file(&dir, "first.psd", &make(64));
    let second = write_file(&dir, "second.psd", &make(96));
    let mut s = Session::new();
    let check = |s: &mut Session, ink| {
        let mut profiles = Vec::new();
        let doc = &s.doc().unwrap().doc;
        doc.visit_images(|_, im| profiles.push(doc.image_blob(im).unwrap().cmyk_icc_profile().unwrap()));
        assert!(profiles == [profile.clone()], "the blob keeps the PSD's source profile");
        for output in [json!({"profiles":"taggedSource"}), json!({"conversion":"destination","destination":vectorcraft_color::cms::SRGB})] {
            let pdf = exported(s, json!({"format":"pdf","preserveEditing":false,"output":output}));
            let doc = vectorcraft_pdf::import(&pdf).unwrap();
            assert!(doc.swatch("TestBlue").is_some_and(|s| s.spot));
            let mut base = None;
            doc.visit_images(|n, im| {
                if n.extras().colorize.is_none() {
                    assert!(base.replace(doc.image_blob(im).unwrap()).is_none());
                }
            });
            let base = base.unwrap();
            if output["profiles"] == "taggedSource" {
                assert!(base.cmyk_icc_profile().as_deref() == Some(profile.as_slice()), "the base image is tagged with the PSD's profile");
                assert_eq!(base.cmyk().unwrap().data, [ink, 128, 0, 0]);
            } else {
                assert!(!base.is_cmyk());
            }
        }
    };
    s.execute("document.open", &json!({"path":first})).unwrap();
    check(&mut s, 64);
    s.execute("file.new", &json!({"width":10, "height":10, "colorMode":"cmyk"})).unwrap();
    let r = s.execute("file.place", &json!({"path":first,"link":true})).unwrap();
    check(&mut s, 64);
    s.execute("links.relink", &json!({"ids":r["ids"],"path":second})).unwrap();
    check(&mut s, 96);
}

#[test]
fn a_spot_psd_warns_and_uses_document_cmyk_when_its_profile_is_unusable() {
    // A version 2 output profile with a single copyright tag and consistent lengths.
    let mut profile = vec![0; 156];
    profile[0..4].copy_from_slice(&156u32.to_be_bytes());
    profile[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    profile[12..24].copy_from_slice(b"prtrCMYKLab ");
    profile[36..40].copy_from_slice(b"acsp");
    profile[128..144].copy_from_slice(b"\0\0\0\x01cprt\0\0\0\x90\0\0\0\x0c");
    profile[144..156].copy_from_slice(b"text\0\0\0\0VC\0\0");
    use vectorcraft_color::cms;
    assert!(cms::working().with_cmyk_icc(&profile).is_err());
    let make = |profile: &[u8]| {
        let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), profile.to_vec()].concat();
        psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[191], &[127], &[255], &[255], &[0], &[255], &[64]]))
    };
    let img = raster_image(&make(&resource(1039, b"", &profile))).unwrap();
    let untagged = raster_image(&make(&[])).unwrap();
    assert!(img.blob.cmyk_icc_profile().is_none());
    assert_eq!(img.blob.separated(), untagged.blob.separated());
    assert_eq!(img.blob.cmyk().unwrap().data, untagged.blob.cmyk().unwrap().data);
    assert!(img.note.unwrap().contains("document's CMYK space"));

    let mut s = Session::new();
    let data = vectorcraft_format::base64_encode(&make(&resource(1039, b"", &profile)));
    for (command, extra) in [("document.open", json!({})), ("file.place", json!({"layers": true}))] {
        let report = s.execute(command, &merge(json!({"name": "spots.psd", "dataBase64": data}), extra)).unwrap();
        assert!(report["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("profile could not be used")));
        assert!(s.doc().unwrap().doc.swatch("TestBlue").is_some_and(|w| w.spot));
    }
}

#[test]
fn a_spot_psd_over_a_backdrop_knocks_out_process_inks() {
    let dir = vectorcraft_testkit::TempDir::new("psd-white-knockout");
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let white = psd(1, 6, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255][..]; 6]));
    let input = write_file(&dir, "white.psd", &white);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":48, "height":48, "colorMode":"cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color":{"mode":"cmyk","c":0,"m":1,"y":0,"k":0}})).unwrap();
    s.execute("paint.setStroke", &json!({"none":true})).unwrap();
    s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":48,"height":48})).unwrap();
    s.execute("file.place", &json!({"path":input,"link":true,"rect":[8,8,32,32]})).unwrap();
    for mode in ["preserve", "discard"] {
        let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false,"advanced":{"overprint":mode}}));
        let back = vectorcraft_pdf::import(&pdf).unwrap();
        let drawing = vectorcraft_testkit::raster::render_artboard(&back);
        let inside = drawing.over_white(20, 20);
        let outside = drawing.over_white(4, 4);
        assert_eq!(inside, [255; 3], "white image knocks out the backdrop ({mode})");
        assert_ne!(inside, outside, "the backdrop remains outside the image ({mode})");
    }
}

#[test]
fn a_linked_spot_psd_is_reported_and_embedded_as_a_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-not-dcs");
    let path = write_file(&dir, "spots.psd", &spot_psd([127, 255]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":24,"height":24})).unwrap();
    let placed = s.execute("file.place", &json!({"path":path,"link":true})).unwrap();
    let ids = &placed["ids"];
    s.execute("transparency.set", &json!({"ids":ids,"opacity":50})).unwrap();
    let report = s.execute("document.info", &json!({"category":"linkedImages"})).unwrap();
    let row = &s.execute("links.list", &json!({"dcsTransparency":true})).unwrap()["links"][0];
    assert_eq!(report["imageObjects"][0]["format"], row["format"]);
    assert_eq!(row["format"], "PSD");
    assert!(row.get("dcsTransparency").is_none());
    let embedded = s.execute("links.embed", &json!({"ids":ids})).unwrap();
    assert_eq!(embedded["embedded"], *ids);
    assert!(embedded.get("warnings").is_none(), "{embedded}");
    let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false}));
    assert!(vectorcraft_pdf::import(&pdf).unwrap().swatch("TestBlue").is_some_and(|s| s.spot));
}

#[test]
fn reembedding_a_preview_reports_spots_left_out_of_the_changed_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-embed-damaged");
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let f = psd(1, 6, (400, 1), 8, 3, &[], &resources, &[], &raw(&[&[255; 400][..]; 6]));
    let path = write_file(&dir, "spots.psd", &f);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let saved = dir.join("linked.vectorcraft");
    s.execute("document.save", &json!({"path": saved})).unwrap();
    let mut damaged = f;
    damaged.pop();
    std::fs::write(&path, damaged).unwrap();

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    let reopened = s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(reopened["modifiedLinks"][0]["ids"], placed["ids"]);
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"][0]["preview"], true);
    let result = s.execute("links.embed", &json!({"ids": placed["ids"]})).unwrap();
    assert_eq!(result["embedded"], placed["ids"]);
    assert!(result["warnings"][0].as_str().is_some_and(|w| w.contains("spots.psd") && w.contains("PSD spot channels were left out")), "{result}");
}

#[test]
fn automatic_psd_link_updates_and_embed_report_conflicting_swatches() {
    let dir = vectorcraft_testkit::TempDir::new("psd-auto-update-conflict");
    let original = psd(1, 3, (400, 1), 8, 3, &[], &[], &[], &raw(&[&[255; 400][..]; 3]));
    let path = write_file(&dir, "spots.psd", &original);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    s.execute("swatch.new", &json!({"name": "TestBlue", "color": {"mode": "cmyk", "c": 0, "m": 0, "y": 1, "k": 0}})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let saved = dir.join("linked.vectorcraft");
    s.execute("document.save", &json!({"path": saved})).unwrap();
    std::fs::write(&path, spot_psd([127, 255])).unwrap();

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let result = s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(result["updatedLinks"][0]["ids"], placed["ids"]);
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("TestBlue")), "{result}");
    assert!(!s.doc().unwrap().doc.swatch("TestBlue").unwrap().spot);

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"][0]["preview"], true);
    let result = s.execute("links.embed", &json!({"ids": placed["ids"]})).unwrap();
    assert_eq!(result["embedded"], placed["ids"]);
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("TestBlue")), "{result}");
    assert!(!s.doc().unwrap().doc.swatch("TestBlue").unwrap().spot);
}

#[test]
fn a_raster_opacity_mask_on_a_spot_psd_preserves_its_named_inks() {
    let dir = vectorcraft_testkit::TempDir::new("psd-raster-mask");
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let art = psd(1, 7, (2, 1), 8, 4, &[], &resources, &[], &raw(&[&[255; 2], &[255; 2], &[255; 2], &[255; 2], &[0; 2], &[255; 2], &[64; 2]]));
    let art = write_file(&dir, "art.psd", &art);
    let mask = psd(1, 3, (2, 1), 8, 3, &[], &[], &[], &raw(&[&[255, 0][..]; 3]));
    let mask = write_file(&dir, "mask.psd", &mask);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":48,"height":48,"colorMode":"cmyk"})).unwrap();
    let mut ids = Vec::new();
    for path in [art, mask] {
        let placed = s.execute("file.place", &json!({"path":path,"link":true,"rect":[8,8,32,32]})).unwrap();
        ids.push(placed["ids"][0].clone());
    }
    s.execute("transparency.makeOpacityMask", &json!({"ids":ids,"clip":true})).unwrap();
    for distort in [false, true] {
        if distort {
            s.execute("object.distort", &json!({"ids":[ids[0]],"corners":[[8,8],[38,10],[40,36],[12,40]]})).unwrap();
        }
        let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false}));
        let back = vectorcraft_pdf::import(&pdf).unwrap();
        for name in ["TestUnderbase", "TestBlue"] {
            assert!(back.swatch(name).is_some_and(|s| s.spot), "{name} survives with distort={distort}");
        }
    }
}

#[test]
fn opening_a_spot_psd_uses_working_cmyk_and_placing_uses_document_cmyk() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::opening_a_spot_psd_uses_working_cmyk_and_placing_uses_document_cmyk") {
        return;
    }
    use vectorcraft_color::cms;
    let profile = cms::icc_bytes(cms::GENERIC_CMYK).unwrap();
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let bytes = psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[255], &[255], &[255], &[0]]));
    let dir = vectorcraft_testkit::TempDir::new("psd-open-color");
    let path = write_file(&dir, "profiled.psd", &bytes);
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk":cms::GENERIC_CMYK})).unwrap();
    s.execute("document.open", &json!({"path":path})).unwrap();
    let spot_color = |s: &Session| s.doc().unwrap().doc.swatch("TestBlue").unwrap().paint.color().unwrap();
    let working = spot_color(&s);

    s.execute("file.new", &json!({"width":24,"height":24,"colorMode":"cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk":cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path":path,"link":true})).unwrap();
    assert_ne!(spot_color(&s), working, "placing uses the assigned document profile");
    s.execute("document.open", &json!({"path":path})).unwrap();
    assert_eq!(spot_color(&s), working, "opening uses the new document's working space");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.color_profiles.cmyk.is_none());
    doc.visit_images(|_, im| assert_eq!(doc.image_blob(im).unwrap().cmyk_icc_profile().as_deref(), Some(&*profile)));
}

#[test]
fn an_async_spot_psd_place_uses_the_destination_cmyk_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::an_async_spot_psd_place_uses_the_destination_cmyk_profile") {
        return;
    }
    use vectorcraft_color::cms;
    let f = spot_psd([127, 255]);
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    for layers in [false, true] {
        let new = json!({"width": 24, "height": 24, "colorMode": "cmyk"});
        s.execute("file.new", &new).unwrap();
        let params = json!({"name": "spots.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": layers});
        s.execute("file.place", &params).unwrap();
        let ink = |s: &Session| s.doc().unwrap().doc.swatch("TestBlue").unwrap().paint.color().unwrap();
        let generic = ink(&s);
        let target = s.execute("file.new", &new).unwrap()["index"].clone();
        let job = s.prepare_place(&params).unwrap();
        s.execute("file.new", &new).unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        s.execute("file.place", &params).unwrap();
        assert_ne!(ink(&s), generic, "the other document uses a different profile");
        let read = job.read().unwrap();
        s.execute("document.activate", &json!({"index": target})).unwrap();
        s.place_read(read).unwrap();
        assert_eq!(ink(&s), generic, "layers: {layers}");

        s.execute("file.new", &new).unwrap();
        let read = s.prepare_place(&params).unwrap().read().unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let error = s.place_read(read).unwrap_err().to_string();
        assert!(error.contains("color settings changed"), "{error}");
        assert!(s.doc().unwrap().doc.swatch("TestBlue").is_none());
        s.execute("file.place", &params).unwrap();
        assert_ne!(ink(&s), generic, "layers: {layers}; retried under the new profile");
    }
}

#[test]
fn an_async_cmyk_psd_with_alpha_retries_if_the_profile_changed() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::an_async_cmyk_psd_with_alpha_retries_if_the_profile_changed") {
        return;
    }
    use vectorcraft_color::cms;
    let file = psd(1, 5, (1, 1), 8, 4, &[], &[], &layer_count(-1, false), &raw(&[&[0], &[255], &[255], &[255], &[128]]));
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    s.execute("file.new", &json!({"width": 24, "height": 24, "colorMode": "cmyk"})).unwrap();
    let params = json!({"name": "alpha.psd", "dataBase64": vectorcraft_format::base64_encode(&file)});
    let read = s.prepare_place(&params).unwrap().read().unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let error = s.place_read(read).unwrap_err().to_string();
    assert!(error.contains("color settings changed"), "{error}");
    assert!(s.doc().unwrap().selection.objects.is_empty());
    s.execute("file.place", &params).unwrap();
}

#[test]
fn an_async_rgb_psd_without_spots_places_after_a_cmyk_profile_change() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::an_async_rgb_psd_without_spots_places_after_a_cmyk_profile_change") {
        return;
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
    let f = psd(1, 3, (1, 1), 8, 3, &[], &[], &[], &raw(&[&[128], &[64], &[32]]));
    let read = s.prepare_place(&json!({"name": "rgb.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap().read().unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk":vectorcraft_color::cms::DEVICE_CMYK})).unwrap();
    let placed = s.place_read(read).unwrap();
    assert_eq!(placed["ids"].as_array().unwrap().len(), 1);
}

#[test]
fn reopening_a_preview_linked_to_a_spot_psd_uses_the_links_document_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::reopening_a_preview_linked_to_a_spot_psd_uses_the_links_document_profile") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("psd-reopen-color");
    let pixels = [vec![35; 400], vec![132; 400], vec![203; 400], vec![127; 400], vec![255; 400], vec![64; 400]];
    let bytes = psd(
        1,
        6,
        (400, 1),
        8,
        3,
        &[],
        &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"),
        &[],
        &raw(&pixels.each_ref().map(Vec::as_slice)),
    );
    let psd = write_file(&dir, "spots.psd", &bytes);
    let saved = dir.join("spots.vectorcraft");
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 40, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": true})).unwrap();
    let plates = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut data = None;
        d.visit_images(|_, im| {
            let blob = d.image_blob(im).unwrap();
            assert!(blob.proxy.is_some(), "saving the link can keep just a preview");
            data = blob.separated();
        });
        data.unwrap()
    };
    let before = plates(&s);
    s.execute("document.save", &json!({"path": saved})).unwrap();
    s.execute("file.new", &json!({"width": 24, "height": 24, "colorMode": "cmyk"})).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(plates(&s), before, "the linked PSD is decoded again in the reopened document's CMYK space");
}

#[test]
fn placing_art_linked_to_a_spot_psd_uses_the_receiving_documents_cmyk_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::placing_art_linked_to_a_spot_psd_uses_the_receiving_documents_cmyk_profile") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("placed-art-with-spot-psd");
    let psd = write_file(&dir, "spots.psd", &spot_psd([255, 127]));
    // A generated PostScript AI fixture names the local PSD without embedding its pixels.
    let ai = b"%!PS-Adobe-3.0 EPSF-3.0\n%%Creator: VectorCraft test\n%AI5_FileFormat 4.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
        %%BeginProlog\n/Lb {10 {pop} repeat} def /Ln {pop} def /LB {} def /A {pop} def /k {setcmykcolor} def\n\
        /XG {pop pop} def /XF {13 {pop} repeat} def\n/m {moveto} def /L {lineto} def /f {closepath fill} def\n%%EndProlog\n\
        %AI5_BeginLayer\n1 1 1 1 0 0 0 79 128 255 Lb\n(Front) Ln\n0 A\n0 0 0 1 k\n10 10 m 15 15 L 15 10 L f\n\
        %AI5_File:\n%AI5_BeginRaster\n(spots.psd) 0 XG\n[2 0 0 3 20 80] 0 0 2 1 2 1 8 3 0 0 0 0 XF\n%AI5_EndRaster\n\
        LB\n%AI5_EndLayer--\nshowpage\n%%EOF\n";
    let ai = write_file(&dir, "front.ai", ai);
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    let new = json!({"width": 100, "height": 100, "colorMode": "cmyk"});
    let print_planes = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut plates = vec![];
        d.visit_images(|_, im| plates.push(d.image_blob(im).unwrap().separated().unwrap()));
        plates
    };
    s.execute("file.new", &new).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": false})).unwrap();
    let working = print_planes(&s);
    s.execute("file.new", &new).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": false})).unwrap();
    let assigned = print_planes(&s);
    assert_ne!(assigned, working);
    s.execute("file.new", &new).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path": ai, "link": false})).unwrap();
    assert_eq!(print_planes(&s), assigned);

    // Both editable art and linked documents must retry under the current profile.
    for link in [false, true] {
        s.execute("file.new", &new).unwrap();
        let params = json!({"path": ai, "link": link});
        let read = s.prepare_place(&params).unwrap().read().unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let error = s.place_read(read).unwrap_err().to_string();
        assert!(error.contains("color settings changed"), "{error}");
        assert!(s.doc().unwrap().selection.objects.is_empty());
        s.execute("file.place", &params).unwrap();
        if link {
            let d = &s.doc().unwrap().doc;
            let mut nested = vec![];
            d.visit_placed(|_, placed| {
                let blob = &d.images[&placed.key];
                let source = vectorcraft_doc::placed_document::read(placed, &blob.bytes).unwrap();
                nested.extend(source.doc.images.values().filter_map(|b| b.separated()));
            });
            assert_eq!(nested, assigned);
        } else {
            assert_eq!(print_planes(&s), assigned);
        }
    }
}

#[test]
fn applying_profile_defaults_reads_linked_spot_art_in_the_receiving_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::applying_profile_defaults_reads_linked_spot_art_in_the_receiving_profile") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("profile-linked-spot-psd");
    let samples = [vec![255; 400], vec![255; 400], vec![255; 400], vec![0; 400], vec![255; 400], vec![127; 400]];
    let file = psd(
        1,
        6,
        (400, 1),
        8,
        3,
        &[],
        &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"),
        &[],
        &raw(&samples.each_ref().map(Vec::as_slice)),
    );
    let psd = write_file(&dir, "spots.psd", &file);
    let mut s = Session::new();
    s.attach_new_doc_profiles(dir.join("profiles"));
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let image = s.execute("file.place", &json!({"path": psd, "link": true})).unwrap()["ids"][0].clone();
    s.execute("object.pattern.make", &json!({"ids": [image], "name": "Spot Tile", "edit": false})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [shape], "swatch": "Spot Tile"})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let new = json!({"width": 100, "height": 100, "colorMode": "cmyk"});
    let plates = |s: &Session| {
        let mut images = s.doc().unwrap().doc.images.values().filter_map(|image| image.separated());
        let first = images.next().unwrap();
        assert!(images.next().is_none());
        first
    };
    s.execute("file.new", &new).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": false})).unwrap();
    let direct = plates(&s);
    s.execute("file.new", &new).unwrap();
    s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap();
    assert_eq!(plates(&s), direct);
}

#[test]
fn a_spot_psd_leaves_out_a_clipping_path_it_cannot_store() {
    let corner = [0.123456789, 0.87654321];
    for (subpaths, kept) in [(1, true), (8, false)] {
        let points = vec![corner; 60_000];
        let outline = saved_path(false, &vec![(true, points.as_slice()); subpaths]);
        let resources =
            [resource(2000, b"Outline", &outline), clipping_name(b"Outline"), spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue")].concat();
        let f = psd(1, 6, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[0], &[255], &[64]]));
        let img = raster_image(&f).unwrap();
        assert!(img.blob.is_psd_separated());
        let parsed = clipping_path(&f).unwrap();
        assert_eq!(serde_json::to_vec(&parsed).unwrap().len() <= 16 << 20, kept);
        let stored = img.blob.separated_clip();
        assert_eq!(stored.is_some(), kept);
        assert_eq!(img.clip.is_some(), kept);
        assert_eq!(img.clip.map(|(path, _)| path), stored);
        assert_eq!(img.note.as_deref().is_some_and(|note| note.contains("clipping path")), !kept);
    }
}

#[test]
fn a_psd_tiff_keeps_plates_when_its_clipping_path_needs_more_than_sixteen_mib_of_metadata() {
    let points = vec![[0.123456789, 0.87654321]; 50_000];
    let outline = saved_path(false, &[(true, points.as_slice()); 4]);
    let resources =
        [resource(2000, b"Outline", &outline), clipping_name(b"Outline"), spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue")].concat();
    let f = psd(1, 6, (24, 24), 8, 3, &[], &resources, &[], &raw(&[&[255; 576], &[255; 576], &[255; 576], &[0; 576], &[255; 576], &[64; 576]]));
    let parsed = clipping_path(&f).unwrap();
    assert!((8 << 20..=16 << 20).contains(&serde_json::to_vec(&parsed).unwrap().len()));

    let dir = vectorcraft_testkit::TempDir::new("psd-unembed-large-clip");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    let placed = s.execute("file.place", &json!({"name": "spots.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
    let path = dir.join("spots.tif");
    s.execute("links.unembed", &json!({"id": placed["image"], "path": path})).unwrap();

    let check = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut shown = 0;
        d.visit_images(|_, im| {
            let blob = d.image_blob(im).unwrap();
            assert_eq!(blob.separated_clip().as_ref(), Some(&parsed));
            assert_eq!(blob.separated().unwrap().spots().count(), 2);
            shown += 1;
        });
        assert_eq!(shown, 1);
    };
    check(&s);
    s.execute("document.open", &json!({"path": path})).unwrap();
    check(&s);
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    s.execute("file.place", &json!({"path": path})).unwrap();
    check(&s);
}

#[test]
fn only_a_psd_derived_tiff_imports_its_plate_names_as_swatches() {
    let psd = raster_image(&spot_psd([127, 255])).unwrap().blob;
    let plates = psd.separated().unwrap();
    let plain = ImageBlob::separated_tiff(&plates, None, &[]).unwrap();
    for (blob, from_psd) in [(plain, false), (psd, true)] {
        let file = json!({"name": "plates.tif", "dataBase64": vectorcraft_format::base64_encode(&blob.bytes)});
        let mut s = Session::new();
        s.execute("document.open", &file).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.swatch("TestBlue").map(|w| w.spot), from_psd.then_some(true));
        assert_eq!(d.images.values().next().unwrap().separated().unwrap().coverage("TestBlue", &|_| true), [128, 0]);

        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        s.execute("swatch.new", &json!({"name": "TestBlue", "color": "#ff00ff"})).unwrap();
        let placed = s.execute("file.place", &file).unwrap();
        let warnings = placed["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().any(|w| w.as_str().unwrap().contains("TestBlue")), from_psd);
        let d = &s.doc().unwrap().doc;
        assert!(!d.swatch("TestBlue").unwrap().spot);
        assert_eq!(d.swatch("TestUnderbase").map(|w| w.spot), from_psd.then_some(true));
    }
}

#[test]
fn a_tiff_with_a_cmyk_profile_at_the_limit_opens_and_places_with_both_spots() {
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let size = vectorcraft_doc::cmyk::MAX_ICC;
    let mut profile = vec![0u8; size];
    profile[..4].copy_from_slice(&(size as u32).to_be_bytes());
    profile[12..16].copy_from_slice(b"prtr");
    profile[16..20].copy_from_slice(b"CMYK");
    profile[36..40].copy_from_slice(b"acsp");
    let plates = Separated::new(
        2,
        1,
        vec![
            InkPlate { name: "PressBlue".into(), cmyk: [1.0, 0.5, 0.0, 0.0], data: vec![37, 128] },
            InkPlate { name: "PressOrange".into(), cmyk: [0.0, 0.5, 1.0, 0.0], data: vec![191, 250] },
        ],
    )
    .unwrap();
    let blob = ImageBlob::psd_separated_tiff(&plates, None, None, Some(&profile)).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("psd-tiff-icc-limit");
    let path = write_file(&dir, "plates.tif", &blob.bytes);
    for command in ["document.open", "file.place"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        s.execute(command, &json!({"path": path})).unwrap();
        let d = &s.doc().unwrap().doc;
        let mut found = None;
        d.visit_images(|_, im| found = d.image_blob(im).and_then(ImageBlob::separated));
        assert_eq!(found.as_deref(), Some(&plates), "{command} keeps the names and ink samples");
    }
}

#[test]
fn renaming_a_psd_image_plate_keeps_the_source_profile_and_equivalent() {
    let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap();
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let art = psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[255], &[0], &[255], &[64]]));
    let original = raster_image(&art).unwrap().blob;
    let original_plates = original.separated().unwrap();
    let equivalent = original_plates.psd_equivalent("TestBlue").unwrap();
    let names = std::collections::BTreeMap::from([("TestBlue".into(), "TestBlue 2".into())]);
    let renamed = crate::cmd::links::rename_image_plates(&original, &names).unwrap().unwrap();
    assert!(renamed.is_psd_separated());
    assert_eq!(renamed.cmyk_icc_profile().as_deref(), Some(profile.as_ref()));
    let renamed_plates = renamed.separated().unwrap();
    assert_eq!(renamed_plates.psd_equivalent("TestBlue 2"), Some(equivalent));
    assert_eq!(renamed_plates.coverage("TestBlue 2", &|_| true), original_plates.coverage("TestBlue", &|_| true));
}

#[test]
fn embedding_a_reopened_psd_link_keeps_its_plate_rename() {
    let dir = vectorcraft_testkit::TempDir::new("embed-renamed-psd");
    let file = |blue: [u8; 2]| {
        let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
        let white = [255; 400];
        let blue = blue.repeat(200);
        psd(1, 6, (400, 1), 8, 3, &[], &resources, &[], &raw(&[&white, &white, &white, &white, &white, &blue]))
    };
    let path = write_file(&dir, "plates.psd", &file([127, 255]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let names = std::collections::BTreeMap::from([("TestBlue".into(), "TestBlue 2".into())]);
    s.edit("Rename linked ink", |doc, _| {
        let (key, mut link) = match &doc.node(id).unwrap().kind {
            NodeKind::Image(im) => (im.key.clone(), im.link.clone().unwrap()),
            _ => panic!("a linked image"),
        };
        let renamed = crate::cmd::links::rename_image_plates(&doc.images[&key], &names).unwrap().unwrap();
        link.plate_names = names;
        let key = renamed.content_key();
        doc.images.insert(key.clone(), renamed);
        let NodeKind::Image(im) = &mut doc.node_mut(id).unwrap().kind else { panic!("a linked image") };
        im.key = key;
        im.link = Some(link);
        Ok(())
    })
    .unwrap();

    let saved = dir.join("placed.vectorcraft").to_string_lossy().into_owned();
    s.execute("prefs.set", &json!({"key":"updateLinks", "value":"askWhenModified"})).unwrap();
    s.execute("document.save", &json!({"path": saved, "includeLinked":false, "pdfCompatible":false})).unwrap();
    std::fs::write(&path, file([64, 0])).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"][0]["preview"], true);
    let embedded = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(embedded["embedded"], json!([id.0]), "{embedded}");
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("an embedded image") };
    assert!(im.link.is_none());
    let held = d.image_blob(im).unwrap().separated().unwrap();
    assert_eq!(held.coverage("TestBlue 2", &|_| true), [191, 255].repeat(200));
    assert_eq!(held.coverage("TestBlue", &|_| true), [0; 400]);
}

#[test]
fn process_equivalents_are_mixed_in_the_spot_psds_embedded_profile() {
    use vectorcraft_color::{
        Color,
        cms::{self, Cms, ColorSettings, IccProfile, Intent},
    };
    let document = Cms::new(&ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    // An actual transformable profile generated by VectorCraft from its own CMYK model.
    let mut profile = cms::icc_bytes(cms::GENERIC_CMYK).unwrap().to_vec();
    // The generated LUT tags are valid in ICC 4.2, which the PDF 1.7 writer can embed.
    profile[9] = 0x20;
    let embedded = IccProfile::from_bytes(None, &profile).unwrap();
    assert!(embedded.usable());
    let resources = [spot_resources(b"\x0cProcess Ink!\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let bytes = psd(1, 7, (2, 1), 8, 4, &[], &resources, &[], &raw(&[&[255; 2], &[255; 2], &[255; 2], &[255; 2], &[0, 255], &[255; 2], &[255, 0]]));
    let swatch = Color::cmyk(0.8, 0.6, 0.0, 0.1);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":12,"height":12,"colorMode":"cmyk"})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());
    s.execute("file.place", &json!({"name":"spots.psd","dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
    s.execute("swatch.edit", &json!({"name":"Process Ink!","spot":false,"color":{"mode":"cmyk","c":0.8,"m":0.6,"y":0,"k":0.1}})).unwrap();
    s.execute("swatch.delete", &json!({"name":"TestBlue"})).unwrap();
    let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false,"compatibility":"1.7","output":{"profiles":"taggedSource"}}));
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    let byte = |v: f32| (v * 255.0).round() as u8;
    let expected: Vec<_> = [document.display_rgb(&swatch), [0.0, 0.0, 1.0]]
        .into_iter()
        .flat_map(|rgb| embedded.from_srgb_with_bpc(rgb, Intent::RelativeColorimetric, document.settings().bpc).unwrap().into_iter().map(byte))
        .collect();
    let mut images = 0;
    back.visit_images(|_, im| {
        let blob = back.image_blob(im).unwrap();
        assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(&*profile));
        let inks = blob.cmyk().unwrap();
        assert_eq!(inks.data.len(), expected.len());
        assert!(inks.data.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 1), "mixed samples {:?}, expected {:?}", inks.data, expected);
        images += 1;
    });
    assert_eq!(images, 1);
    let settings: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"output":{"mode":"separations"}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let names = vectorcraft_pdf::print_inks(doc, &settings).0;
    let print = vectorcraft_pdf::plan(doc, &vectorcraft_pdf::PrintOptions { settings, ..Default::default() }).unwrap();
    assert_eq!(names.len(), cms::PROCESS_PLATES.len());
    assert_eq!(print.plates.len(), names.len());
    for (index, (name, plate)) in names.iter().zip(&print.plates).enumerate() {
        assert_eq!(name.name, cms::PROCESS_PLATES[index]);
        let mut images = 0;
        plate.visit_images(|_, im| {
            let samples = plate.image_blob(im).unwrap().coverage().unwrap().2;
            assert!(samples[0].abs_diff(expected[index]) <= 1 && samples[1].abs_diff(expected[4 + index]) <= 1, "{}", name.name);
            images += 1;
        });
        assert_eq!(images, 1, "{}", name.name);
    }
}

#[test]
fn a_psd_spot_using_a_process_swatch_converts_to_the_output_profile_once() {
    // One spot on paper white, and a control with the equivalent inks in its process channels.
    let inks = [51, 179, 204, 26];
    let [c, m, y, k] = inks.map(|v| 255 - v);
    let control = psd(1, 4, (1, 1), 8, 4, &[], &[], &[], &raw(&[&[c], &[m], &[y], &[k]]));
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let spots = psd(1, 6, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[255], &[255], &[0]]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":10,"height":10,"colorMode":"cmyk"})).unwrap();
    let [c, m, y, k] = inks.map(|v| f32::from(v) / 255.0);
    s.execute("swatch.new", &json!({"name":"TestBlue","color":{"mode":"cmyk","c":c,"m":m,"y":y,"k":k}})).unwrap();
    s.execute("file.place", &json!({"name":"control.psd","dataBase64":vectorcraft_format::base64_encode(&control),"at":[0,0]})).unwrap();
    s.execute("file.place", &json!({"name":"spots.psd","dataBase64":vectorcraft_format::base64_encode(&spots),"at":[2,0]})).unwrap();
    let pdf = exported(
        &mut s,
        json!({"format":"pdf","preserveEditing":false,"output":{"conversion":"destination","destination":vectorcraft_color::cms::FOGRA52_CMYK}}),
    );
    let doc = vectorcraft_pdf::import(&pdf).unwrap();
    let mut process = Vec::new();
    doc.visit_images(|n, im| {
        if n.extras().colorize.is_none() {
            process.push(doc.image_blob(im).unwrap().cmyk().unwrap().data);
        }
    });
    assert_eq!(process.len(), 2);
    assert_eq!(process[0], process[1], "the same source CMYK gives the same destination inks");
    assert_ne!(process[0], inks);
}

#[test]
fn psd_spot_channels_warn_when_only_the_composite_can_be_opened() {
    let mut bytes = spot_psd([127, 255]);
    // The two complete spot records remain, but the record length no longer matches the file.
    let name = bytes.windows(b"TestBlue".len()).position(|s| s == b"TestBlue").unwrap();
    bytes[name - 1] = 255;
    let mut s = Session::new();
    for command in ["document.open", "file.place"] {
        let result = s.execute(command, &json!({"name":"damaged.psd", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
        let warnings = result["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("PSD spot channels were left out")), "{result}");
    }
}

#[test]
fn incomplete_psd_display_records_warn_but_saved_selections_do_not() {
    let mut s = Session::new();
    for (kind, len, damaged) in [(2, 12, true), (1, 13, false)] {
        let mut display = 1u32.to_be_bytes().to_vec();
        let mut record = [0; 13];
        record[12] = kind;
        display.extend_from_slice(&record[..len]);
        let resources = resource(1077, b"", &display);
        let f = psd(1, 4, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255][..]; 4]));
        let params = json!({"name": "display.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
        for command in ["document.open", "file.place"] {
            let result = s.execute(command, &params).unwrap();
            let warnings = result["warnings"].as_array().unwrap();
            assert_eq!(warnings.iter().any(|w| w.as_str().unwrap().contains("display information is incomplete")), damaged, "{result}");
            assert_eq!(warnings.is_empty(), !damaged, "{result}");
        }
    }
}

#[test]
fn unknown_psd_channel_display_version_reports_uncertainty_about_extra_channels() {
    let mut display = 2u32.to_be_bytes().to_vec();
    let mut selection = [0; 13];
    selection[12] = 1;
    display.extend(selection);
    let resources = resource(1077, b"", &display);
    let f = psd(1, 4, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255][..]; 4]));
    let params = json!({"name":"selection.psd", "dataBase64":vectorcraft_format::base64_encode(&f)});
    let mut s = Session::new();
    for command in ["document.open", "file.place"] {
        let r = s.execute(command, &params).unwrap();
        assert_eq!(
            r["warnings"],
            json!(["The PSD's extra channels could not be identified because its channel display information uses an unsupported version"]),
            "{command}"
        );
    }
}

#[test]
fn cmyk_psd_native_budget_keeps_the_rgba_fallback_available() {
    let bytes = psd(1, 4, (2, 1), 16, 4, &[], &[], &[], &raw(&[&[0xff; 4], &[0xff; 4], &[0xff; 4], &[0; 4]]));
    assert!(super::psdread::decode_cmyk(&bytes, 24).unwrap().is_none());
    assert_eq!(decode(&bytes, 24, naive).unwrap().into_raw(), [0, 0, 0, 255, 0, 0, 0, 255]);
    assert!(decode(&bytes, 1, naive).is_err());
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
    for (distorted, spots) in [(false, false), (true, false), (false, true), (true, true)] {
        let big = |clip: &[u8]| {
            let mut resources = clip.to_vec();
            let red = vec![255; 80_000];
            let zero = vec![0; 80_000];
            let mut planes = vec![red.as_slice(), zero.as_slice(), zero.as_slice()];
            if spots {
                resources.extend(spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"));
                planes.extend([zero.as_slice(), red.as_slice(), zero.as_slice()]);
            }
            psd(1, planes.len() as u16, (400, 200), 8, 3, &[], &resources, &[], &raw(&planes))
        };
        let dir = vectorcraft_testkit::TempDir::new("psd-preview-clip");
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
        let NodeKind::Image(im) = &node(&s).kind else { panic!("an image") };
        assert_eq!(s.doc().unwrap().doc.images[&im.key].is_psd_separated(), spots);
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
        assert!(near && even_odd && held == image, "distorted: {distorted}, spots: {spots}: {anchors:?} vs {squared:?}");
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
    // Multichannel, and depths a mode doesn't have.
    assert!(decode(&psd(1, 2, (1, 1), 8, 7, &[], &[], &[], &raw(&[&[0], &[0]])), 1 << 30, naive).unwrap_err().contains("Multichannel"));
    assert!(decode(&psd(1, 4, (1, 1), 32, 4, &[], &[], &[], &[0, 0]), 1 << 30, naive).is_err());
    // A placed file with a damaged image reports it.
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let cut = &good[..good.len() - 3];
    assert!(s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": vectorcraft_format::base64_encode(cut)})).is_err());
}
