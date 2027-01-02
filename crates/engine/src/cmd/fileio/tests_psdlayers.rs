//! Opening PSD and PSB files with their layers as layers (`document.open`'s `layers` and
//! `hiddenLayers`): names, visibility, opacity, blend modes, groups, layer masks, clipped layers
//! and blend modes VectorCraft lacks merged, 16-bit and PSB files, VectorCraft's own PSD export
//! read back, and damaged files read without a panic. Placing them with their layers as objects
//! (`file.place`'s `layers` and `hiddenLayers`), and `document.psdInfo`.

use super::*;
use craft_psd::path::{PsdKnot, PsdSubpath, VectorMaskBlock};
use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Node, NodeKind};

include!("../../tests/support/cmd/fileio/tests_psdlayers.rs");
include!("../../tests/support/cmd/fileio/tests_psdlayers_import.rs");

fn open(f: &[u8], p: Value) -> (Session, Value) {
    let mut s = Session::new();
    let r = s.execute("document.open", &merge(json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(f)}), p)).unwrap();
    (s, r)
}

/// A file of one red pixel in a layer, whose merged image ends before the data of the spot channel that it
/// declares. The merged image takes the last 5 bytes.
fn file_with_damaged_spots() -> Vec<u8> {
    let mut f = file(1, 1, &[layer("Red layer", [0, 0, 1, 1], [255, 0, 0, 255])], 8, false, false);
    // The layer's own alpha is fine. The merged RGB planes are opaque and the declared spot is missing.
    f[12..14].copy_from_slice(&4u16.to_be_bytes());
    f[42..44].copy_from_slice(&1i16.to_be_bytes());
    f.pop();
    let mut display = 1u32.to_be_bytes().to_vec();
    display.extend([0, 0, 0, 0, 0, 0, 255, 255, 0, 0, 0, 100, 2]);
    let mut resources = Vec::new();
    for (id, data) in [(1077u16, display.as_slice()), (1006, b"\x04Blue".as_slice())] {
        resources.extend(b"8BIM");
        resources.extend(id.to_be_bytes());
        resources.extend([0; 2]);
        resources.extend((data.len() as u32).to_be_bytes());
        resources.extend(data);
        resources.resize(resources.len().next_multiple_of(2), 0);
    }
    f.splice(30..34, (resources.len() as u32).to_be_bytes().into_iter().chain(resources));
    f
}

/// [`file_with_damaged_spots`] with a whole spot channel and a merged image of two gray pixels, whose red row
/// gives only the first one's sample.
fn file_with_a_short_merged_row() -> Vec<u8> {
    let mut f = file_with_damaged_spots();
    f[18..22].copy_from_slice(&2u32.to_be_bytes());
    f.truncate(f.len() - 5);
    // Red's first packet asks for a second sample that isn't there. The spot row is intact.
    f.extend([0, 1, 0, 2, 0, 2, 0, 2, 0, 2, 1, 128, 255, 128, 255, 128, 255, 255]);
    f
}

#[test]
fn damaged_spot_data_opens_the_merged_psd_even_when_layers_are_requested() {
    let mut f = file_with_damaged_spots();
    assert!(super::psdlayers::import_active(&f, false, None).unwrap().is_some());
    for (command, layers) in [("document.open", false), ("document.open", true), ("file.place", true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        let p = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": layers});
        let report = s.execute(command, &p).unwrap();
        assert!(report["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("spot channels were left out")));
        assert_eq!(report["warnings"].as_array().unwrap().iter().any(|w| w == super::PSD_MERGED_AFTER_SPOT_DAMAGE), layers);
        let top = &s.doc().unwrap().doc.layers[0];
        let (_, pixels) = pixels_of(&s, &top.children().unwrap()[0]);
        assert_eq!(pixels.get_pixel(0, 0).0, [128, 128, 128, 255], "{command}, layers: {layers}");
    }

    let mut transparent = f.clone();
    let count = 42 + u32::from_be_bytes(f[30..34].try_into().unwrap()) as usize;
    transparent[count..count + 2].copy_from_slice(&(-1i16).to_be_bytes());
    transparent.push(255);
    check_readable_layers_without_spots(&transparent, "require an opaque");

    let mut unsupported = f.clone();
    // The full spot plane is present, with a display color space this reader doesn't use.
    unsupported.push(255);
    unsupported[50..52].copy_from_slice(&10u16.to_be_bytes());
    check_readable_layers_without_spots(&unsupported, "unsupported display color space");

    check_readable_layers_without_spots(&file_with_a_short_merged_row(), "merged image can't be read");

    // When the merged RGB is also cut short, the intact layer is still readable.
    f.pop();
    check_readable_layers_without_spots(&f, "merged image can't be read");
}

/// When neither the layers nor a color row of the merged image can be read whole, the file opens and places as
/// its merged image, with the missing samples blank and a warning about each part.
#[test]
fn a_psd_with_damaged_layers_and_a_short_merged_row_comes_in_as_its_merged_image() {
    let mut f = file_with_a_short_merged_row();
    // The record gives the layer's transparency, channel -1, one byte less than it takes.
    let transparency = f.windows(6).position(|w| w == [255, 255, 0, 0, 0, 3]).unwrap();
    f[transparency + 5] = 2;
    assert_eq!(super::psd_info(&f).unwrap().layers, 1);
    assert!(super::psdlayers::import_active(&f, false, None).is_err());
    for command in ["document.open", "file.place"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        let p = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": true});
        let report = s.execute(command, &p).unwrap();
        let warnings: Vec<_> = report["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        for start in [super::psdread::PSD_SPOTS_LEFT_OUT, super::PSD_LAYERS_UNREAD, super::psdread::MERGED_ROWS_SHORT] {
            assert!(warnings.iter().any(|w| w.starts_with(start)), "{command}: `{start}` in {warnings:?}");
        }
        let d = &s.doc().unwrap().doc;
        let mut rgba = vec![];
        d.visit_images(|_, im| rgba.extend(d.image_blob(im).unwrap().rgba().unwrap().2));
        assert_eq!(rgba, [128, 128, 128, 255, 255, 128, 128, 255], "{command}");
    }
}

fn check_readable_layers_without_spots(f: &[u8], note: &str) {
    for command in ["document.open", "file.place"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        let p = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(f), "layers": true});
        let report = s.execute(command, &p).unwrap();
        let warnings = report["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("spot channels were left out")));
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains(note)));
        let d = &s.doc().unwrap().doc;
        let mut rgba = vec![];
        d.visit_images(|_, im| rgba.extend(d.image_blob(im).unwrap().rgba().unwrap().2));
        assert_eq!(rgba, [255, 0, 0, 255], "{command}");
    }
}

/// The layer's one image, named as the layer: its place (points) and its pixels.
fn image_of(s: &Session, l: &Node) -> ((f64, f64), image::RgbaImage) {
    let Some([c]) = l.children().map(Vec::as_slice) else { panic!("{} holds {:?}", name(l), l.children().map(Vec::len)) };
    assert_eq!(name(c), name(l));
    pixels_of(s, c)
}

/// An image's place (points) and its pixels.
fn pixels_of(s: &Session, c: &Node) -> ((f64, f64), image::RgbaImage) {
    let NodeKind::Image(img) = &c.kind else { panic!("{} isn't an image", name(c)) };
    let blob = &s.doc().unwrap().doc.images[&img.key];
    let px = craft_image_codecs::decode(&blob.bytes)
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
    assert_eq!((px.width(), px.height()), (img.width, img.height));
    let o = img.xf * kurbo::Point::ZERO;
    ((o.x, o.y), px)
}

#[test]
fn layers_open_as_layers_with_their_names_visibility_opacity_and_blend_modes() {
    let (s, r) = open(&file(8, 8, &stack(), 8, false, false), json!({}));
    assert_eq!((&r["format"], &r["warnings"]), (&json!("psd"), &json!([HIDDEN_1])), "{r}");
    assert!(super::load::is_loss_of("psd", HIDDEN_1));
    let d = &s.doc().unwrap().doc;
    assert!((d.artboards[0].rect.width() - 8.0).abs() < 1e-9 && (d.artboards[0].rect.height() - 8.0).abs() < 1e-9);
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Bottom", "Folder", "Screens", "Faded"], "bottom first");
    // The bottom layer's image covers the canvas in its color.
    let ((x, y), px) = image_of(&s, &d.layers[0]);
    assert_eq!(((x, y), px.dimensions(), px.get_pixel(3, 3).0), ((0.0, 0.0), (8, 8), [255, 0, 0, 255]));
    // A pass-through group: a layer of sublayers that blend with what is below; its hidden layer
    // is left out.
    let folder = &d.layers[1];
    assert!(matches!(folder.kind, NodeKind::Layer { .. }) && !folder.isolate && folder.blend == BlendMode::Normal);
    let inner: Vec<&str> = folder.children().unwrap().iter().map(|c| name(c)).collect();
    assert_eq!(inner, ["Inner A"]);
    let a = &folder.children().unwrap()[0];
    assert!(a.blend == BlendMode::Multiply && (a.opacity - 128.0 / 255.0).abs() < 1e-6 && a.visible);
    // Another group mode: isolated, in its mode; a layer keeps its transparency and place.
    let screens = &d.layers[2];
    assert!(screens.isolate && screens.blend == BlendMode::Screen);
    let ((x, y), px) = image_of(&s, &screens.children().unwrap()[0]);
    assert_eq!(((x, y), px.dimensions(), px.get_pixel(0, 0).0), ((2.0, 2.0), (4, 4), [10, 20, 30, 128]));
    // Fill opacity multiplies the opacity.
    assert!((d.layers[3].opacity - 102.0 / 255.0).abs() < 1e-6, "{}", d.layers[3].opacity);
    // Hidden layers come in hidden when asked for.
    let (s, r) = open(&file(8, 8, &stack(), 8, false, false), json!({"hiddenLayers": true}));
    assert_eq!(r["warnings"], json!([]), "{r}");
    let folder = &s.doc().unwrap().doc.layers[1];
    let inner: Vec<(&str, bool)> = folder.children().unwrap().iter().map(|c| (name(c), c.visible)).collect();
    assert_eq!(inner, [("Inner A", true), ("Inner B", false)]);
    // `layers: false` opens the merged image, as before.
    let (s, r) = open(&file(8, 8, &stack(), 8, false, false), json!({"layers": false}));
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.layers.len(), d.layers[0].children().map(Vec::len)), (1, Some(1)), "{r}");
    assert_eq!(pixels_of(&s, &d.layers[0].children().unwrap()[0]).1.get_pixel(0, 0).0, [128, 128, 128, 255]);
    let bad = Session::new().execute("document.open", &json!({"name": "a.psd", "dataBase64": "AAAA", "hiddenLayers": "yes"}));
    assert!(bad.unwrap_err().to_string().contains("hiddenLayers must be true or false"));
}

#[test]
fn sixteen_bit_packbits_and_psb_layers_read() {
    for (depth, rle, psb) in [(16, false, false), (8, true, false), (8, true, true), (16, true, true)] {
        let (s, r) = open(&file(8, 8, &stack(), depth, rle, psb), json!({}));
        let d = &s.doc().unwrap().doc;
        let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
        assert_eq!(names, ["Bottom", "Folder", "Screens", "Faded"], "{depth} {rle} {psb}: {r}");
        let px = image_of(&s, &d.layers[2].children().unwrap()[0]).1;
        assert_eq!(px.get_pixel(1, 1).0, [10, 20, 30, 128], "{depth} {rle} {psb}");
    }
}

/// Zipped channels, with and without prediction, at 8, 16 and 32 bits (32-bit colors are linear,
/// so the test uses 0 and 1, which sRGB's curve keeps).
#[test]
fn zipped_and_32_bit_layers_read() {
    for depth in [8, 16, 32] {
        for zip in [None, Some(false), Some(true)] {
            if depth != 32 && zip.is_none() {
                continue;
            }
            let layers = [L { zip, ..layer("Back", [0, 0, 4, 4], [0, 0, 255, 255]) }, L { zip, ..layer("Front", [1, 1, 3, 4], [255, 0, 255, 128]) }];
            let (s, r) = open(&file(4, 4, &layers, depth, false, false), json!({}));
            let d = &s.doc().unwrap().doc;
            let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
            assert_eq!(names, ["Back", "Front"], "{depth} {zip:?}: {r}");
            let ((x, y), px) = image_of(&s, &d.layers[1]);
            assert_eq!(((x, y), px.dimensions(), px.get_pixel(2, 1).0), ((1.0, 1.0), (3, 2), [255, 0, 255, 128]), "{depth} {zip:?}");
        }
    }
}

/// A layer without a Unicode name takes the name its Pascal string holds, read as Mac Roman.
#[test]
fn names_without_a_unicode_name_read_as_mac_roman() {
    let l = L { legacy: Some(b"Caf\x8E\xCA\xD2Old\xD3\xDB"), ..layer("", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let (s, r) = open(&file(1, 1, &[l], 8, false, false), json!({}));
    assert_eq!(name(&s.doc().unwrap().doc.layers[0]), "Café\u{a0}“Old”€", "{r}");
}

/// In a PSB the length of a layer's `cinf` block takes 8 bytes. The blocks after it are read: here
/// the Unicode name, in place of the Pascal one.
#[test]
fn a_psb_layers_blocks_after_a_long_one_are_read() {
    let luni = [&5u32.to_be_bytes()[..], b"\0N\0a\0m\0e\0d"].concat();
    let blocks = vec![(*b"cinf", vec![7; 8]), (*b"luni", luni)];
    let l = L { legacy: Some(b"Old"), blocks, ..layer("", [0, 0, 1, 1], [0, 0, 0, 255]) };
    for psb in [false, true] {
        let (s, r) = open(&file(1, 1, std::slice::from_ref(&l), 8, false, psb), json!({}));
        assert_eq!(name(&s.doc().unwrap().doc.layers[0]), "Named", "PSB {psb}: {r}");
    }
}

/// The layers come from the block of the document's depth, else from the layer info at the start of
/// the section, else from another layer block: the first of them that holds layers. Its count says
/// whether the merged image has transparency, and so does a negative count in one before it that
/// holds nothing else.
#[test]
fn layers_in_a_block_replace_a_layer_info_without_layers() {
    let back = layer("Back", [0, 0, 4, 4], [0, 0, 255, 255]);
    let front = layer("Front", [1, 1, 3, 4], [255, 0, 255, 255]);
    let first = layer("First", [0, 0, 4, 4], [255, 0, 0, 255]);
    let both = |depth: u16| layer_info(&[back.clone(), front.clone()], depth, false, false);
    let one = |depth: u16| layer_info(std::slice::from_ref(&first), depth, false, false);
    // The same layer with a positive count, which doesn't mark the merged image as transparent.
    let unmarked = |depth: u16| [&[0, 1][..], &one(depth)[2..]].concat();
    let negative = || vec![0xff, 0xff];
    let zero = || vec![0, 0];
    let (block_layers, first_layers): (&[&str], &[&str]) = (&["Back", "Front"], &["First"]);
    let blocks = |key: &[u8; 4], data: &[u8]| block(key, data, false);
    let empty_first = [blocks(b"Lr16", &[]), blocks(b"Layr", &both(16))].concat();
    for (what, depth, info, blocks, expected) in [
        ("a count of 0 before Layr", 8, zero(), blocks(b"Layr", &both(8)), block_layers),
        ("a count of 0 before Lr16", 16, zero(), blocks(b"Lr16", &both(16)), block_layers),
        ("a count of 0 before Lr32", 32, zero(), blocks(b"Lr32", &both(32)), block_layers),
        ("a count of 0 before Layr, 16 bits", 16, zero(), blocks(b"Layr", &both(16)), block_layers),
        ("a count of 0 before Lr32, 16 bits", 16, zero(), blocks(b"Lr32", &both(16)), block_layers),
        ("a count of 0 before an empty Lr16 and Layr", 16, zero(), empty_first, block_layers),
        ("other layers before Lr16", 16, one(16), blocks(b"Lr16", &both(16)), block_layers),
        ("layers before Layr", 8, one(8), blocks(b"Layr", &both(8)), first_layers),
        ("layers before an Lr16 with a count of 0", 16, one(16), blocks(b"Lr16", &[0, 0]), first_layers),
        ("layers before an empty Lr16", 16, one(16), blocks(b"Lr16", &[]), first_layers),
        ("layers before an Lr16 of just a count", 16, one(16), blocks(b"Lr16", &[0, 1]), first_layers),
        ("unmarked layers before an Lr16 of just a negative count", 16, unmarked(16), blocks(b"Lr16", &negative()), first_layers),
        ("unmarked layers before an Lr32 of just a negative count", 32, unmarked(32), blocks(b"Lr32", &negative()), first_layers),
        ("just a negative count before unmarked layers in Layr", 8, negative(), blocks(b"Layr", &unmarked(8)), first_layers),
    ] {
        // The header, no color mode data and no resources take 34 bytes. Then comes the section:
        // its length, the layer info, an empty global layer mask info and the blocks.
        let mut f = file(4, 4, std::slice::from_ref(&first), depth, false, false);
        let old = u32::from_be_bytes(*f[34..].first_chunk().unwrap()) as usize;
        let section = [&(info.len() as u32).to_be_bytes()[..], &info, &[0; 4], &blocks].concat();
        f.splice(34..38 + old, [&(section.len() as u32).to_be_bytes()[..], &section].concat());
        // The merged image is transparent, which a negative count marks.
        let alpha = f.len() - 16 * usize::from(depth / 8);
        f[alpha..].fill(0);
        let (s, r) = open(&f, json!({"layers": false}));
        let merged = pixels_of(&s, &s.doc().unwrap().doc.layers[0].children().unwrap()[0]).1;
        assert_eq!(merged.get_pixel(0, 0).0[3], 0, "{what}: {r}");
        let (mut s, r) = open(&f, json!({}));
        let names: Vec<&str> = s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect();
        assert_eq!(names, expected, "{what}: {r}");
        let info = s.execute("document.psdInfo", &json!({"dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        assert_eq!(info["layers"], json!(expected.len()), "{what}: {info}");
    }
}

#[test]
fn layer_masks_become_opacity_masks() {
    let mut masked = layer("Masked", [0, 0, 8, 8], [255, 255, 255, 255]);
    masked.mask = Some(([2, 2, 4, 4], 0, 0, vec![255, 128, 0, 255]));
    let mut shown = layer("Shown outside", [0, 0, 8, 8], [0, 0, 0, 255]);
    shown.mask = Some(([0, 0, 1, 2], 255, 0, vec![0, 0]));
    let mut off = layer("Off", [0, 0, 8, 8], [0, 0, 0, 255]);
    off.mask = Some(([0, 0, 1, 1], 0, 2, vec![0]));
    // Flag bit 2: the mask's values and its default color are read inverted.
    let mut inverted = layer("Inverted", [0, 0, 8, 8], [0, 0, 0, 255]);
    inverted.mask = Some(([0, 0, 1, 2], 0, 4, vec![255, 64]));
    let (s, _) = open(&file(8, 8, &[masked, shown, off, inverted], 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let mask = |i: usize| d.layers[i].extras().mask.as_deref().expect("a mask");
    let m = mask(0);
    assert!(m.clip && !m.disabled, "outside a mask with default 0 is hidden");
    let ((x, y), px) = pixels_of(&s, &m.art);
    assert_eq!(((x, y), px.dimensions()), ((2.0, 2.0), (2, 2)));
    assert_eq!([px.get_pixel(0, 0).0, px.get_pixel(1, 0).0, px.get_pixel(0, 1).0], [[255, 255, 255, 255], [128, 128, 128, 255], [0, 0, 0, 255]]);
    assert!(!mask(1).clip, "outside a mask with default 255 shows");
    assert!(mask(2).disabled, "a disabled mask is kept, switched off");
    let m = mask(3);
    assert!(!m.clip, "an inverted default of 0 shows outside the mask");
    let px = pixels_of(&s, &m.art).1;
    assert_eq!([px.get_pixel(0, 0).0, px.get_pixel(1, 0).0], [[0, 0, 0, 255], [191, 191, 191, 255]]);
}

#[test]
fn clipped_layers_merge_into_the_layer_below() {
    let base = L { opacity: 200, ..layer("Base", [4, 4, 8, 8], [255, 255, 0, 255]) };
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 8, 6], [0, 0, 255, 255]) };
    let hidden = L { clipped: true, hidden: true, ..layer("Gone", [0, 0, 8, 8], [0, 255, 0, 255]) };
    let (s, r) =
        open(&file(8, 8, &[layer("Under", [0, 0, 2, 2], [1, 2, 3, 255]), base, clipped, hidden], 8, false, false), json!({"hiddenLayers": true}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Under", "Base + Clipped"], "{r}");
    assert_eq!(r["warnings"], json!([HIDDEN_1]), "a hidden clipped layer is left out: {r}");
    // The base keeps its place, transparency and opacity; the clipped layer shows only on it.
    let merged = &d.layers[1];
    assert!((merged.opacity - 200.0 / 255.0).abs() < 1e-6);
    let ((x, y), px) = image_of(&s, merged);
    assert_eq!(((x, y), px.dimensions()), ((4.0, 4.0), (4, 4)));
    assert_eq!((px.get_pixel(0, 0).0, px.get_pixel(3, 3).0), ([0, 0, 255, 255], [255, 255, 0, 255]));
    // A base's layer mask stays the merged layer's opacity mask, over the unmasked pixels.
    let mut masked = layer("Masked", [0, 0, 4, 4], [255, 255, 0, 255]);
    masked.mask = Some(([0, 0, 1, 1], 0, 0, vec![255]));
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) };
    let (s, r) = open(&file(4, 4, &[masked, clipped], 8, false, false), json!({}));
    let merged = &s.doc().unwrap().doc.layers[0];
    assert_eq!(name(merged), "Masked + Clipped", "{r}");
    assert!(merged.extras().mask.as_deref().is_some_and(|m| m.clip && !m.disabled), "{r}");
    let px = image_of(&s, merged).1;
    assert_eq!((px.dimensions(), px.get_pixel(3, 3).0), ((4, 4), [0, 0, 255, 255]));
    // A hidden base would need the merge: even with hidden layers asked for, it is left out with
    // the layers clipped to it.
    let hidden_base = L { hidden: true, ..layer("Hidden base", [0, 0, 4, 4], [255, 255, 0, 255]) };
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) };
    let layers = [layer("Under", [0, 0, 2, 2], [1, 2, 3, 255]), hidden_base, clipped, layer("Over", [0, 0, 1, 1], [9, 9, 9, 255])];
    for hidden in [false, true] {
        let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({"hiddenLayers": hidden}));
        let names: Vec<&str> = s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect();
        assert_eq!(names, ["Under", "Over"], "{hidden}: {r}");
        assert_eq!(r["warnings"], json!(["2 layers were left out (hidden layers and the layers clipped to them)"]), "{hidden}: {r}");
    }
}

/// A masked base merged with its clipped layers, then with a layer in a mode VectorCraft lacks,
/// still hides what its mask hides.
#[test]
fn a_merged_base_keeps_its_mask_in_a_later_merge() {
    let mut masked = layer("Masked", [0, 0, 4, 4], [255, 0, 0, 255]);
    masked.mask = Some(([0, 0, 1, 1], 0, 0, vec![255]));
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) };
    let dodge = L { blend: b"lddg", ..layer("Dodge", [3, 3, 4, 4], [0, 0, 0, 255]) };
    let layers = [layer("Bottom", [0, 0, 4, 4], [0, 255, 0, 255]), masked, clipped, dodge];
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(name(&d.layers[0]), "Bottom + Masked + Clipped + Dodge", "{r}");
    let px = image_of(&s, &d.layers[0]).1;
    // Inside the mask the clipped layer shows; outside it, the layer below.
    assert_eq!((px.get_pixel(0, 0).0, px.get_pixel(2, 2).0), ([0, 0, 255, 255], [0, 255, 0, 255]));
}

#[test]
fn layers_in_modes_vectorcraft_lacks_merge_with_the_layers_below() {
    let dodge = L { blend: b"lddg", ..layer("Dodge", [0, 0, 2, 2], [100, 100, 100, 255]) };
    let hidden = L { hidden: true, ..layer("Hidden", [0, 0, 8, 8], [0, 0, 0, 255]) };
    let layers = [layer("Bottom", [0, 0, 8, 8], [100, 50, 0, 255]), hidden, dodge, layer("Top", [6, 6, 8, 8], [0, 0, 0, 255])];
    let (s, r) = open(&file(8, 8, &layers, 8, false, false), json!({"hiddenLayers": true}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Bottom + Dodge", "Top"], "hidden layers a merge takes in are left out: {r}");
    let (_, px) = image_of(&s, &d.layers[0]);
    // Linear Dodge adds: 100 + 100, 50 + 100, 0 + 100.
    assert_eq!((px.get_pixel(0, 0).0, px.get_pixel(5, 5).0), ([200, 150, 100, 255], [100, 50, 0, 255]));
    assert!(r["warnings"].to_string().contains("Linear Dodge"), "{r}");
    // Darker Color keeps the color whose channels add up to less: (0, 0, 200) over (100, 50, 0)
    // has the larger total but the lower luminance, so the base stays.
    let darker = L { blend: b"dkCl", ..layer("Darker", [0, 0, 2, 2], [0, 0, 200, 255]) };
    let (s, _) = open(&file(8, 8, &[layer("Bottom", [0, 0, 8, 8], [100, 50, 0, 255]), darker], 8, false, false), json!({}));
    let (_, px) = image_of(&s, &s.doc().unwrap().doc.layers[0]);
    assert_eq!(px.get_pixel(0, 0).0, [100, 50, 0, 255]);
    // A hidden layer in such a mode would need the merge: left out, hidden layers asked for or not.
    let hidden_dodge = L { hidden: true, blend: b"lddg", ..layer("Hidden dodge", [0, 0, 2, 2], [100, 100, 100, 255]) };
    let (s, r) = open(&file(8, 8, &[layer("Bottom", [0, 0, 8, 8], [100, 50, 0, 255]), hidden_dodge], 8, false, false), json!({"hiddenLayers": true}));
    let names: Vec<&str> = s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect();
    assert_eq!((names, &r["warnings"]), (vec!["Bottom"], &json!([HIDDEN_1])), "{r}");
}

/// A Dissolve layer at half opacity merges as pixels of its own color or of the color below,
/// about half of each, and none in between.
#[test]
fn dissolve_layers_merge_as_opaque_or_transparent_pixels() {
    let dissolve = L { blend: b"diss", opacity: 128, ..layer("Dissolve", [0, 0, 16, 16], [255, 0, 0, 255]) };
    let layers = [layer("Bottom", [0, 0, 16, 16], [255, 255, 255, 255]), dissolve];
    let (s, r) = open(&file(16, 16, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Bottom + Dissolve"], "{r}");
    let (_, px) = image_of(&s, &d.layers[0]);
    let red = px.pixels().filter(|p| p.0 == [255, 0, 0, 255]).count();
    let white = px.pixels().filter(|p| p.0 == [255, 255, 255, 255]).count();
    assert_eq!(red + white, 256, "every pixel is the layer's color or the color below");
    assert!((96..=160).contains(&red), "{red} of 256 pixels are the layer's");
    // A second Dissolve layer at half opacity over the first has its own pattern: about a quarter
    // of the pixels still show the first.
    let blue = L { blend: b"diss", opacity: 128, ..layer("Blue", [0, 0, 16, 16], [0, 0, 255, 255]) };
    let layers = [layers[0].clone(), layers[1].clone(), blue];
    let (s, r) = open(&file(16, 16, &layers, 8, false, false), json!({}));
    let (_, px) = image_of(&s, &s.doc().unwrap().doc.layers[0]);
    let red = px.pixels().filter(|p| p.0 == [255, 0, 0, 255]).count();
    assert!((32..=96).contains(&red), "{red} of 256 pixels show the lower layer: {r}");
}

/// A green layer under a group of `group_blend` holding a red layer and `cut` above it.
fn knockout_stack(group_blend: &'static [u8; 4], cut: L) -> Vec<L> {
    vec![
        layer("Outside", [0, 0, 4, 4], [0, 255, 0, 255]),
        group_end(),
        layer("Lower", [0, 0, 4, 4], [255, 0, 0, 255]),
        cut,
        group("Group", group_blend),
    ]
}

/// The names of the document's layers, and of the layers in its second one.
fn knockout_names(s: &Session) -> (Vec<String>, Vec<String>) {
    let d = &s.doc().unwrap().doc;
    let names = |ls: &[std::sync::Arc<Node>]| ls.iter().map(|l| name(l).to_string()).collect::<Vec<_>>();
    (names(&d.layers), d.layers.get(1).and_then(|g| g.children()).map_or(vec![], |c| names(c)))
}

/// A layer with a shallow knockout in a group merges with the layers below it in the group: its
/// shape clears them to transparency, it draws there at its fill opacity, and its opacity fades
/// that. What is outside the group stays a layer of its own and shows through.
#[test]
fn knockout_layers_merge_with_the_layers_below_them_in_their_group() {
    let cut = |fill: u8, opacity: u8| knockout(L { opacity, ..layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]) }, 1, fill);
    for (fill, opacity, at_cut) in [(0, 255, [0, 0, 0, 0]), (128, 255, [0, 0, 255, 128]), (0, 128, [255, 0, 0, 127]), (255, 255, [0, 0, 255, 255])] {
        for group_blend in [b"norm", b"pass"] {
            let (s, r) = open(&file(4, 4, &knockout_stack(group_blend, cut(fill, opacity)), 8, false, false), json!({}));
            assert_eq!(r["warnings"], json!([]), "{r}");
            let (top, inner) = knockout_names(&s);
            assert_eq!((top, inner), (vec!["Outside".to_string(), "Group".into()], vec!["Lower + Cut".to_string()]), "{fill} {opacity}");
            let d = &s.doc().unwrap().doc;
            assert_eq!(d.layers[1].isolate, group_blend == b"norm");
            let ((x, y), px) = image_of(&s, &d.layers[1].children().unwrap()[0]);
            assert_eq!(((x, y), px.dimensions()), ((0.0, 0.0), (4, 4)));
            assert_eq!((px.get_pixel(1, 1).0, px.get_pixel(3, 3).0), (at_cut, [255, 0, 0, 255]), "{fill} {opacity}");
        }
    }
    // A layer mask shapes the cut: where it hides the layer, nothing below is cleared.
    let mut masked = cut(0, 255);
    masked.mask = Some(([0, 0, 1, 1], 255, 0, vec![0]));
    let (s, r) = open(&file(4, 4, &knockout_stack(b"norm", masked), 8, false, false), json!({}));
    let px = image_of(&s, &s.doc().unwrap().doc.layers[1].children().unwrap()[0]).1;
    assert_eq!((px.get_pixel(0, 0).0, px.get_pixel(1, 1).0), ([255, 0, 0, 255], [0, 0, 0, 0]), "{r}");
    // Without a knockout (0), the layers stay apart.
    let (s, r) =
        open(&file(4, 4, &knockout_stack(b"norm", knockout(layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]), 0, 0)), 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower".to_string(), "Cut".into()], &json!([])), "{r}");
}

/// The knockouts this import doesn't apply come in as layers, counted in a warning: at the top level,
/// on a clipped layer, and with a Knockout value other than 1. Hidden ones that would need the merge
/// are left out; one that draws nothing, or nothing below it, merges nothing.
#[test]
fn knockouts_that_arent_applied_are_said() {
    const UNAPPLIED: &str = "the knockout of 1 layer wasn't applied";
    let cut = |l: L, knko: u8| knockout(l, knko, 0);
    let blue = || layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]);
    // At the top level.
    let layers = [layer("Lower", [0, 0, 4, 4], [255, 0, 0, 255]), cut(blue(), 1)];
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).0, &r["warnings"]), (vec!["Lower".to_string(), "Cut".into()], &json!([UNAPPLIED])), "{r}");
    // Another Knockout value, and a clipped layer, in a group.
    let (s, r) = open(&file(4, 4, &knockout_stack(b"norm", cut(blue(), 2)), 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower".to_string(), "Cut".into()], &json!([UNAPPLIED])), "{r}");
    let (s, r) = open(&file(4, 4, &knockout_stack(b"norm", cut(L { clipped: true, ..blue() }, 1)), 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower + Cut".to_string()], &json!([UNAPPLIED])), "{r}");
    // In a pass-through group, a layer below it, or the knockout itself, in another mode blends with
    // what is outside the group: the layers stay apart, and the lower one still multiplies the green
    // outside. In an isolated group they merge.
    let mut multiply = knockout_stack(b"pass", cut(blue(), 1));
    multiply[2].blend = b"mul ";
    let (s, r) = open(&file(4, 4, &multiply, 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower".to_string(), "Cut".into()], &json!([UNAPPLIED])), "{r}");
    assert_eq!(s.doc().unwrap().doc.layers[1].children().unwrap()[0].blend, BlendMode::Multiply);
    let (s, r) = open(&file(4, 4, &knockout_stack(b"pass", cut(L { blend: b"mul ", ..blue() }, 1)), 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower".to_string(), "Cut".into()], &json!([UNAPPLIED])), "{r}");
    multiply[4] = group("Group", b"norm");
    let (s, r) = open(&file(4, 4, &multiply, 8, false, false), json!({}));
    assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower + Cut".to_string()], &json!([])), "{r}");
    // A hidden knockout would need the merge: left out, hidden layers asked for or not.
    for hidden in [false, true] {
        let (s, r) =
            open(&file(4, 4, &knockout_stack(b"norm", cut(L { hidden: true, ..blue() }, 1)), 8, false, false), json!({"hiddenLayers": hidden}));
        assert_eq!((knockout_names(&s).1, &r["warnings"]), (vec!["Lower".to_string()], &json!([HIDDEN_1])), "{hidden}: {r}");
    }
    // One that stores no pixels or only transparent ones cuts nothing, and merges nothing.
    for (l, inner) in [(L { bare: true, ..blue() }, vec!["Lower"]), (layer("Cut", [0, 0, 2, 2], [0, 0, 255, 0]), vec!["Lower", "Cut"])] {
        let (s, r) = open(&file(4, 4, &knockout_stack(b"norm", cut(l, 1)), 8, false, false), json!({}));
        assert_eq!((knockout_names(&s).1, &r["warnings"]), (inner.iter().map(|n| n.to_string()).collect(), &json!([])), "{r}");
    }
    // Nothing below it in its group: it comes in as a layer.
    let layers = [group_end(), cut(blue(), 1), group("Group", b"norm"), layer("Over", [0, 0, 1, 1], [9, 9, 9, 255])];
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Cut"], "{r}");
    assert_eq!(r["warnings"], json!([]), "{r}");
}

/// A knockout that changes nothing below it leaves the layers apart, hidden ones included: one at 0
/// opacity, one at 0 fill over layers that are transparent or beside their painted pixels, and one
/// whose layer mask hides all of it. At 0 fill over painted layers, and
/// at a fill over transparent ones, it still merges. A knockout at 0 fill over a transparent layer
/// stays apart without a warning when their merge would need more memory than allowed.
#[test]
fn knockouts_that_change_nothing_keep_the_layers_apart() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        group_end(),
        layer("Lower", [0, 0, 2, 2], [255, 0, 0, 0]),
        knockout(layer("Cut", [2, 2, 4, 4], [0, 0, 255, 255]), 1, 0),
        group("Group", b"norm"),
    ];
    // The two 2 × 2 layers drawn together fit 256 bytes, but not the 4 × 4 canvas covering both.
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 256, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Lower", "Cut"]);
    assert!(warnings.is_empty(), "{warnings:?}");
    let lower = |alpha: u8| layer("Lower", [0, 0, 4, 4], [255, 0, 0, alpha]);
    let hidden = L { hidden: true, ..layer("Hidden", [0, 0, 4, 4], [0, 255, 0, 255]) };
    let cut = |fill: u8, opacity: u8| knockout(L { opacity, ..layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]) }, 1, fill);
    let inner = |s: &Session| s.doc().unwrap().doc.layers[0].children().map_or(vec![], |c| c.iter().map(|l| name(l).to_string()).collect::<Vec<_>>());
    for (alpha, fill, opacity, apart) in [(255, 0, 0, true), (0, 0, 255, true), (255, 0, 255, false), (0, 128, 255, false)] {
        let layers = [group_end(), lower(alpha), hidden.clone(), cut(fill, opacity), group("Group", b"norm")];
        let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({"hiddenLayers": true}));
        let (names, warnings) = if apart { (vec!["Lower", "Hidden", "Cut"], json!([])) } else { (vec!["Lower + Cut"], json!([HIDDEN_1])) };
        assert_eq!((inner(&s), &r["warnings"]), (names.iter().map(|n| n.to_string()).collect(), &warnings), "{alpha} {fill} {opacity}: {r}");
    }
    // A hidden knockout that needs no merge comes in with hidden layers: at 0 opacity, with nothing
    // below it in its group, at 0 fill beside the painted pixels below it, and with a layer mask that
    // hides all of it.
    let hidden_cut = |opacity: u8| L { hidden: true, ..cut(0, opacity) };
    let beside = L { hidden: true, ..knockout(layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]), 1, 0) };
    let masked = L { hidden: true, mask: Some(([0, 0, 2, 2], 0, 0, vec![0; 4])), ..cut(255, 255) };
    for (layers, names) in [
        (vec![group_end(), lower(255), hidden_cut(0), group("Group", b"norm")], vec!["Lower", "Cut"]),
        (vec![group_end(), hidden_cut(255), group("Group", b"norm")], vec!["Cut"]),
        (vec![group_end(), layer("Lower", [2, 2, 4, 4], [255, 0, 0, 255]), beside, group("Group", b"norm")], vec!["Lower", "Cut"]),
        (vec![group_end(), lower(255), masked.clone(), group("Group", b"norm")], vec!["Lower", "Cut"]),
    ] {
        let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({"hiddenLayers": true}));
        assert_eq!((inner(&s), &r["warnings"]), (names.iter().map(|n| n.to_string()).collect(), &json!([])), "{r}");
    }
    // With the mask switched off it would need the merge, and is left out.
    let unmasked = L { mask: Some(([0, 0, 2, 2], 0, 2, vec![0; 4])), ..masked };
    let (s, r) = open(&file(4, 4, &[group_end(), lower(255), unmasked, group("Group", b"norm")], 8, false, false), json!({"hiddenLayers": true}));
    assert_eq!((inner(&s), &r["warnings"]), (vec!["Lower".to_string()], &json!([HIDDEN_1])), "{r}");
    // A hidden knockout group that would need the merge is counted once, as a hidden layer left out:
    // its type layer and its own hidden layer aren't counted.
    let mut words = layer("Words", [0, 0, 2, 2], [0, 0, 0, 255]);
    words.blocks.push((*b"TySh", vec![0; 4]));
    let layers = [
        group_end(),
        lower(255),
        group_end(),
        words.clone(),
        L { hidden: true, ..layer("Inner", [0, 0, 2, 2], [0, 0, 255, 255]) },
        L { hidden: true, ..knockout(group("Cut", b"norm"), 1, 255) },
        group("Group", b"norm"),
    ];
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({"hiddenLayers": true}));
    assert_eq!((inner(&s), &r["warnings"]), (vec!["Lower".to_string()], &json!([HIDDEN_1])), "{r}");
    // One whose layer mask hides all of it needs no merge, but a knockout above it merges the layers
    // and leaves it out: it is counted once, without its type layer.
    let layers = [
        group_end(),
        lower(255),
        group_end(),
        words,
        L { hidden: true, mask: Some(([0, 0, 2, 2], 0, 0, vec![0; 4])), ..knockout(group("Masked", b"norm"), 1, 255) },
        cut(0, 255),
        group("Group", b"norm"),
    ];
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({"hiddenLayers": true}));
    assert_eq!((inner(&s), &r["warnings"]), (vec!["Lower + Cut".to_string()], &json!([HIDDEN_1])), "{r}");
}

/// With hidden layers asked for, the hidden layers of a group drawn for a knockout or a clip that
/// isn't made come in, and aren't counted as left out: a knockout group over a layer that stores no
/// pixels, and a clipped group whose merge needs more memory than allowed.
#[test]
fn hidden_layers_of_a_group_drawn_for_a_merge_not_made_come_in() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let children = |l: &Node| l.children().map_or(vec![], |c| c.iter().map(|l| (name(l).to_string(), l.visible)).collect::<Vec<_>>());
    let shown_and_hidden =
        || [group_end(), layer("Shown", [0, 0, 2, 2], [0, 0, 255, 255]), L { hidden: true, ..layer("Hidden", [2, 2, 4, 4], [0, 255, 0, 255]) }];
    let both = vec![("Shown".to_string(), true), ("Hidden".to_string(), false)];
    // A knockout group over a layer that stores no pixels.
    let mut layers = vec![group_end(), L { bare: true, ..layer("Lower", [0, 0, 2, 2], [0; 4]) }];
    layers.extend(shown_and_hidden());
    layers.extend([knockout(group("Cut", b"norm"), 1, 255), group("Group", b"norm")]);
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({"hiddenLayers": true}));
    let d = &s.doc().unwrap().doc;
    let cut = &d.layers[0].children().unwrap()[0];
    assert_eq!((name(cut), children(cut), &r["warnings"]), ("Cut", both.clone(), &json!([])), "{r}");
    // A clipped group whose merge with its base doesn't fit 320 bytes.
    let mut layers = vec![layer("Base", [0, 0, 2, 2], [255, 0, 0, 255])];
    layers.extend(shown_and_hidden());
    layers[2].rect = [0, 0, 4, 4];
    layers.push(L { clipped: true, ..group("Clipped", b"norm") });
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), true, 320, cms).unwrap().unwrap();
    let clipped = &doc.layers[1];
    assert_eq!((name(clipped), children(clipped)), ("Clipped", both), "{warnings:?}");
    assert_eq!(warnings, ["1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"]);
}

/// A Dissolve knockout at part opacity clears each pixel below it fully or not at all, at the share
/// its opacity gives, as a Dissolve layer merges.
#[test]
fn a_dissolve_knockout_at_part_opacity_clears_whole_pixels() {
    let cut = knockout(L { blend: b"diss", opacity: 128, ..layer("Cut", [0, 0, 16, 16], [0, 0, 255, 255]) }, 1, 0);
    let layers = [group_end(), layer("Lower", [0, 0, 16, 16], [255, 0, 0, 255]), cut, group("Group", b"norm")];
    let (s, r) = open(&file(16, 16, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let (_, px) = image_of(&s, &d.layers[0].children().unwrap()[0]);
    assert_eq!(px.pixels().len(), 256, "{r}");
    assert!(px.pixels().all(|p| p.0 == [255, 0, 0, 255] || p.0[3] == 0), "{r}");
    let red = px.pixels().filter(|p| p.0 == [255, 0, 0, 255]).count();
    assert!((32..=224).contains(&red), "{red} of 256 pixels keep the lower layer: {r}");
}

#[test]
fn what_doesnt_come_in_is_said() {
    let mut text = layer("Words", [0, 0, 2, 2], [0, 0, 0, 255]);
    text.blocks.push((*b"TySh", vec![0; 4]));
    let mut adjust = layer("Levels", [0, 0, 0, 0], [0; 4]);
    adjust.blocks.push((*b"levl", vec![0; 4]));
    let mut fx = layer("Shadowed", [0, 0, 2, 2], [0, 0, 0, 255]);
    fx.blocks.push((*b"lfx2", effects(true, true)));
    fx.blocks.push((*b"knko", vec![1, 0, 0, 0]));
    // Effects with the master switch off, or none switched on, aren't counted.
    let mut fx_off = layer("Switched off", [0, 0, 1, 1], [0, 0, 0, 255]);
    fx_off.blocks.push((*b"lfx2", effects(false, true)));
    let mut fx_none = layer("None on", [0, 0, 1, 1], [0, 0, 0, 255]);
    fx_none.blocks.push((*b"lfx2", effects(true, false)));
    // An adjustment layer clipped to the layer below draws nothing, and is still counted.
    let mut clipped_adjust = L { clipped: true, ..layer("Curves", [0, 0, 0, 0], [0; 4]) };
    clipped_adjust.blocks.push((*b"curv", vec![0; 4]));
    let mut solid = layer("Fill", [0, 0, 0, 0], [0; 4]);
    let mut soco = vec![0; 8];
    for (key, v) in [(b"Rd  doub", 255.0f64), (b"Grn doub", 0.0), (b"Bl  doub", 51.0)] {
        soco.extend(key);
        soco.extend(v.to_be_bytes());
    }
    solid.blocks.push((*b"SoCo", soco.clone()));
    // A shape layer: a solid color fill with a vector mask and the shape's pixels stored.
    let mut shape = layer("Shape", [1, 1, 3, 2], [255, 0, 51, 255]);
    shape.blocks.push((*b"SoCo", soco.clone()));
    shape.blocks.push((*b"vmsk", vec![0; 8]));
    // One that stores no pixels and whose vector mask can't be read: not drawn, rather than its
    // color over the canvas, and the layer clipped to it isn't either.
    let mut outline = layer("Outline", [0, 0, 0, 0], [0; 4]);
    outline.blocks.push((*b"SoCo", soco));
    outline.blocks.push((*b"vsms", vec![0; 8]));
    let on_outline = L { clipped: true, ..layer("On outline", [0, 0, 2, 2], [1, 1, 1, 255]) };
    let layers = [solid, text, clipped_adjust, adjust, fx, fx_off, fx_none, shape, outline, on_outline];
    let (s, r) = open(&file(4, 4, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Fill", "Words", "Shadowed", "Switched off", "None on", "Shape"], "an adjustment layer draws nothing");
    assert_eq!(image_of(&s, &d.layers[0]).1.get_pixel(3, 3).0, [255, 0, 51, 255], "a solid color fill covers the canvas");
    let ((x, y), px) = image_of(&s, &d.layers[5]);
    assert_eq!(((x, y), px.dimensions()), ((1.0, 1.0), (1, 2)), "a shape layer comes in as the pixels it stores");
    let w = r["warnings"].to_string();
    for said in [
        "1 type layer came in as pixels",
        "2 adjustment layers were not applied",
        "1 fill layer was not drawn",
        "the layer effects of 1 layer weren't drawn",
        "the vector masks of 1 layer weren't applied",
        "the knockout of 1 layer wasn't applied",
        "1 layer clipped to a fill layer that wasn't drawn was left out",
    ] {
        assert!(w.contains(said), "{said}: {w}");
    }
}

/// An effects descriptor (`lfx2`) with its master switch and one effect's `enab` set: each key after
/// its length (0 for a 4-character key), then `bool` and a byte.
fn effects(master: bool, enabled: bool) -> Vec<u8> {
    let mut d = vec![0; 8];
    d.extend(14u32.to_be_bytes());
    d.extend(b"masterFXSwitchbool");
    d.push(u8::from(master));
    d.extend(0u32.to_be_bytes());
    d.extend(b"enabbool");
    d.push(u8::from(enabled));
    d
}

/// A layer's fill opacity fades only its own pixels when layers are clipped to it: they still show
/// in its shape, and the merged layer keeps the layer's opacity.
#[test]
fn a_clipping_base_fill_opacity_fades_only_its_own_pixels() {
    for (fill, size, corner) in [(0u8, (4, 2), None), (128, (4, 4), Some([255, 0, 0, 128]))] {
        let mut base = L { opacity: 200, ..layer("Base", [0, 0, 4, 4], [255, 0, 0, 255]) };
        base.blocks.push((*b"iOpa", vec![fill]));
        let photo = L { clipped: true, ..layer("Photo", [0, 0, 2, 4], [0, 0, 255, 255]) };
        let (s, r) = open(&file(4, 4, &[base, photo], 8, false, false), json!({}));
        let merged = &s.doc().unwrap().doc.layers[0];
        assert_eq!(name(merged), "Base + Photo", "{r}");
        assert!((merged.opacity - 200.0 / 255.0).abs() < 1e-6, "{fill}: {}", merged.opacity);
        let ((x, y), px) = image_of(&s, merged);
        assert_eq!(((x, y), px.dimensions(), px.get_pixel(0, 0).0), ((0.0, 0.0), size, [0, 0, 255, 255]), "{fill}");
        if let Some(c) = corner {
            // test-lint: allow all-unguarded a pixel is a `[u8; 4]`, never empty
            assert!(px.get_pixel(3, 3).0.iter().zip(c).all(|(&a, b)| a.abs_diff(b) <= 1), "{fill}: {:?}", px.get_pixel(3, 3));
        }
    }
}

/// Layers clipped to an adjustment layer show over the whole canvas of the file, through the
/// adjustment layer's mask.
#[test]
fn layers_clipped_to_an_adjustment_layer_show_over_the_canvas() {
    let mut curves = layer("Curves", [0, 0, 0, 0], [0; 4]);
    curves.blocks.push((*b"curv", vec![0; 4]));
    curves.mask = Some(([0, 0, 1, 1], 255, 0, vec![0]));
    let photo = L { clipped: true, ..layer("Photo", [-1, -1, 2, 5], [0, 0, 255, 255]) };
    let (s, r) = open(&file(4, 4, &[layer("Under", [0, 0, 4, 4], [255, 0, 0, 255]), curves, photo], 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Under", "Curves + Photo"], "{r}");
    // Cut to the canvas: 4 × 2 at its corner.
    let ((x, y), px) = image_of(&s, &d.layers[1]);
    assert_eq!(((x, y), px.dimensions(), px.get_pixel(1, 1).0), ((0.0, 0.0), (4, 2), [0, 0, 255, 255]));
    assert!(d.layers[1].extras().mask.is_some(), "the adjustment layer's mask stays");
    assert!(r["warnings"].to_string().contains("1 adjustment layer was not applied"), "{r}");
}

/// The colors of a 1-pixel-high layer's image, left to right.
fn row_of(s: &Session, l: &Node) -> Vec<[u8; 4]> {
    let px = image_of(s, l).1;
    (0..px.width()).map(|x| px.get_pixel(x, 0).0).collect()
}

/// Invert, Threshold and Posterize adjustment layers merge with the visible layers below them, which
/// they change; the layers above stay apart. Invert turns each value `v` into `255 − v`; Threshold
/// at 128 makes a pixel white when its luminance is above 128 and black at or below it; Posterize at
/// 4 levels maps each channel to the nearest of 0, 85, 170 and 255.
#[test]
fn invert_threshold_and_posterize_merge_with_the_layers_below() {
    let top = layer("Top", [0, 0, 1, 1], [1, 2, 3, 255]);
    for (depth, psb) in [(8, false), (16, false), (8, true), (16, true)] {
        let layers = [
            layer("Dark", [0, 0, 1, 1], [10, 20, 30, 255]),
            layer("Light", [0, 1, 1, 2], [200, 150, 100, 128]),
            adjustment("Invert", b"nvrt", &[]),
            top.clone(),
        ];
        let (s, r) = open(&file(2, 1, &layers, depth, false, psb), json!({}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Dark + Light + Invert", "Top"], "{depth} {psb}: {r}");
        assert_eq!(r["warnings"], json!([]), "{depth} {psb}");
        assert_eq!(row_of(&s, &d.layers[0]), [[245, 235, 225, 255], [55, 105, 155, 128]], "{depth} {psb}: transparency stays");
        assert_eq!(row_of(&s, &d.layers[1]), [[1, 2, 3, 255]], "{depth} {psb}: the layer above isn't changed");
    }
    let grays = [
        layer("128", [0, 0, 1, 1], [128, 128, 128, 255]),
        layer("129", [0, 1, 1, 2], [129, 129, 129, 255]),
        layer("Light", [0, 2, 1, 3], [200, 150, 100, 255]),
        layer("Dark", [0, 3, 1, 4], [10, 20, 30, 255]),
    ];
    let layers = [&grays[..], &[adjustment("Threshold", b"thrs", &[0, 128, 0, 0])][..]].concat();
    let (s, r) = open(&file(4, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["128 + 129 + Light + Dark + Threshold"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[0, 0, 0, 255], [255, 255, 255, 255], [255, 255, 255, 255], [0, 0, 0, 255]]);
    let layers =
        [layer("A", [0, 0, 1, 1], [42, 43, 128, 255]), layer("B", [0, 1, 1, 2], [212, 213, 0, 255]), adjustment("Posterize", b"post", &[0, 4, 0, 0])];
    let (s, r) = open(&file(2, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["A + B + Posterize"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[0, 85, 170, 255], [170, 255, 0, 255]]);
}

/// An adjustment layer's opacity, layer mask and blend mode decide how much of the adjusted color
/// replaces the color below.
#[test]
fn an_adjustment_layer_takes_its_opacity_mask_and_blend_mode() {
    let black = || layer("Black", [0, 0, 1, 2], [0, 0, 0, 255]);
    let half = L { opacity: 128, ..adjustment("Invert", b"nvrt", &[]) };
    let (s, r) = open(&file(2, 1, &[black(), half], 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[128, 128, 128, 255]; 2], "{r}");
    // Black in the mask leaves the first pixel as it was; outside, the mask's default (white) applies it.
    let masked = L { mask: Some(([0, 0, 1, 1], 255, 0, vec![0])), ..adjustment("Invert", b"nvrt", &[]) };
    let (s, r) = open(&file(2, 1, &[black(), masked], 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(row_of(&s, &d.layers[0]), [[0, 0, 0, 255], [255, 255, 255, 255]], "{r}");
    assert!(d.layers[0].extras().mask.is_none(), "the mask is spent on the merge");
    // A disabled mask applies it everywhere.
    let off = L { mask: Some(([0, 0, 1, 1], 255, 2, vec![0])), ..adjustment("Invert", b"nvrt", &[]) };
    let (s, _) = open(&file(2, 1, &[black(), off], 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[255, 255, 255, 255]; 2]);
    // Multiply: the inverted color (55, 155, 205) multiplies the color below.
    let multiply = L { blend: b"mul ", ..adjustment("Invert", b"nvrt", &[]) };
    let (s, _) = open(&file(1, 1, &[layer("Under", [0, 0, 1, 1], [200, 100, 50, 255]), multiply], 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[43, 61, 40, 255]]);
    // In a mode VectorCraft lacks, the warnings name the mode, as for other layers merged for it.
    let dodge = L { blend: b"lddg", ..adjustment("Invert", b"nvrt", &[]) };
    let (s, r) = open(&file(1, 1, &[layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), dodge], 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[255, 255, 255, 255]], "{r}");
    let merged = "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them";
    assert_eq!(r["warnings"], json!([merged]));
    assert!(super::load::is_loss_of("psd", merged));
}

/// Clipped to a layer, an adjustment layer changes only that layer and the layers clipped to it.
#[test]
fn a_clipped_adjustment_layer_changes_only_its_base() {
    let layers = [
        layer("Other", [0, 1, 1, 2], [10, 10, 10, 255]),
        layer("Base", [0, 0, 1, 1], [200, 0, 0, 255]),
        L { clipped: true, ..adjustment("Invert", b"nvrt", &[]) },
    ];
    let (s, r) = open(&file(2, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Other", "Base + Invert"], "{r}");
    assert_eq!(r["warnings"], json!([]));
    assert_eq!((row_of(&s, &d.layers[0]), row_of(&s, &d.layers[1])), (vec![[10, 10, 10, 255]], vec![[55, 255, 255, 255]]));
    // Over a layer clipped to the same base, and only inside the base's shape.
    let layers = [
        layer("Base", [0, 0, 1, 1], [200, 0, 0, 255]),
        L { clipped: true, ..layer("Photo", [0, 0, 1, 2], [0, 0, 255, 255]) },
        L { clipped: true, ..adjustment("Invert", b"nvrt", &[]) },
    ];
    let (s, r) = open(&file(2, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Photo + Invert"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[255, 255, 0, 255]]);
    // Clipped to another adjustment layer, it isn't applied: the layers keep their colors.
    let layers = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        adjustment("Curves", b"curv", &[0; 4]),
        L { clipped: true, ..layer("Photo", [0, 0, 1, 1], [0, 0, 255, 255]) },
        L { clipped: true, ..adjustment("Invert", b"nvrt", &[]) },
    ];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Curves + Photo"], "{r}");
    assert_eq!((row_of(&s, &d.layers[0]), row_of(&s, &d.layers[1])), (vec![[10, 20, 30, 255]], vec![[0, 0, 255, 255]]));
    assert_eq!(r["warnings"], json!(["2 adjustment layers were not applied"]));
    // Its layer mask isn't read then: one too large to read doesn't stop the file opening.
    let mut masked = layers;
    masked[3].mask = Some(([0, 0, 1, 40_000], 0, 0, vec![200]));
    let (s, r) = open(&file(1, 1, &masked, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Curves + Photo"], "{r}");
    assert_eq!(r["warnings"], json!(["2 adjustment layers were not applied"]));
    // An Invert layer that a layer drawing nothing is clipped to isn't applied either.
    let layers = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        adjustment("Invert", b"nvrt", &[]),
        L { clipped: true, ..layer("Empty", [0, 0, 0, 0], [0; 4]) },
    ];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[10, 20, 30, 255]]);
    assert_eq!(r["warnings"], json!(["1 adjustment layer was not applied"]));
}

/// A hidden adjustment layer changes nothing and is left out, with or without the hidden layers; one
/// with nothing below it, or in an isolated group with nothing below it there, changes nothing.
#[test]
fn hidden_and_lone_adjustment_layers_change_nothing() {
    for hidden in [false, true] {
        let layers = [layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), L { hidden: true, ..adjustment("Invert", b"nvrt", &[]) }];
        let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({"hiddenLayers": hidden}));
        let d = &s.doc().unwrap().doc;
        assert_eq!((d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), &r["warnings"]), (vec!["Under"], &json!([HIDDEN_1])), "{hidden}");
        assert_eq!(row_of(&s, &d.layers[0]), [[10, 20, 30, 255]]);
    }
    let (s, r) = open(&file(1, 1, &[adjustment("Invert", b"nvrt", &[]), layer("Top", [0, 0, 1, 1], [10, 20, 30, 255])], 8, false, false), json!({}));
    assert_eq!((s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), &r["warnings"]), (vec!["Top"], &json!([])));
    let layers = [layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), group_end(), adjustment("Invert", b"nvrt", &[]), group("Isolated", b"norm")];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), &r["warnings"]), (vec!["Under", "Isolated"], &json!([])));
    assert_eq!(row_of(&s, &d.layers[0]), [[10, 20, 30, 255]]);
}

/// In a pass-through group with nothing below it in the group, an adjustment layer changes what is
/// below the group when the group is merged; when the group comes in as layers, it isn't applied.
#[test]
fn an_adjustment_layer_in_a_pass_through_group_changes_what_is_below_the_group() {
    let layers = |dodge: bool| {
        let mut l = vec![layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), group_end(), adjustment("Invert", b"nvrt", &[]), group("Folder", b"pass")];
        if dodge {
            l.push(L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) });
        }
        l
    };
    let (s, r) = open(&file(1, 1, &layers(true), 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[245, 235, 225, 255]]);
    let (s, r) = open(&file(1, 1, &layers(false), 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Folder"], "{r}");
    assert_eq!(r["warnings"], json!(["1 adjustment layer was not applied"]));
    // Two at the bottom of the group both change what is below it, in order: inverted, then
    // posterized to 4 levels (without the Invert the color would posterize to black).
    let stacked = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(1, 1, &stacked, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!((row_of(&s, &d.layers[0]), r["warnings"].to_string().contains("adjustment")), (vec![[255, 255, 255, 255]], false), "{r}");
    // One above a layer of the group, with one kept below that layer, is kept too: the group draws
    // them in order over what is below it.
    let between = [
        layer("Under", [0, 0, 1, 2], [10, 20, 30, 255]),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        layer("Top", [0, 1, 1, 2], [100, 100, 100, 255]),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(2, 1, &between, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[255, 255, 255, 255], [85, 85, 85, 255]], "{r}");
    // Another adjustment layer below it in the group draws nothing, so it still changes what is
    // below the group.
    let over_curves = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        adjustment("Curves", b"curv", &[0; 4]),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(1, 1, &over_curves, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[245, 235, 225, 255]], "{r}");
    // One kept in a pass-through group inside the group keeps the ones above it too: inverted, then
    // posterized to 4 levels.
    let nested = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        group("Inner", b"pass"),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(1, 1, &nested, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!((row_of(&s, &d.layers[0]), r["warnings"].to_string().contains("adjustment")), (vec![[255, 255, 255, 255]], false), "{r}");
    // Without the merge, the group comes in as layers and both are counted as not applied.
    let (s, r) = open(&file(1, 1, &nested[..7], 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Folder"], "{r}");
    assert_eq!(r["warnings"], json!(["2 adjustment layers were not applied"]));
    // Merged in the group with a layer in a mode VectorCraft lacks, it has nothing to change.
    let inside = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
        group("Folder", b"pass"),
    ];
    let (s, r) = open(&file(1, 1, &inside, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    let merged = "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them";
    assert_eq!((names, &r["warnings"]), (vec!["Under", "Folder"], &json!(["1 adjustment layer was not applied", merged])), "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[10, 20, 30, 255]]);
}

/// An adjustment layer that changes nothing, in a hidden pass-through group or at 0 opacity or 0
/// fill, keeps no adjustment layer above it in the group from merging with the layers below it:
/// the gray 100 posterizes to 85.
#[test]
fn adjustment_layers_that_change_nothing_hold_none_back() {
    let invert = |opacity: u8, fill: u8| {
        let mut l = L { opacity, ..adjustment("Invert", b"nvrt", &[]) };
        l.blocks.push((*b"iOpa", vec![fill]));
        l
    };
    let cases = [("hidden group", true, invert(255, 255)), ("0 opacity", false, invert(0, 255)), ("0 fill", false, invert(255, 0))];
    for (what, hidden, invert) in cases {
        let layers = [
            group_end(),
            group_end(),
            invert,
            L { hidden, ..group("Inner", b"pass") },
            layer("Photo", [0, 0, 1, 1], [100, 100, 100, 255]),
            adjustment("Posterize", b"post", &[0, 4, 0, 0]),
            group("Folder", b"pass"),
        ];
        let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({"hiddenLayers": hidden}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Folder"], "{what}: {r}");
        assert_eq!(row_of(&s, sublayer(&d.layers[0], "Photo + Posterize")), [[85, 85, 85, 255]], "{what}: {r}");
    }
}

/// A layer that stores no pixels draws nothing: an adjustment layer above it in a pass-through group,
/// directly or in a pass-through group inside it, still changes what is below the group.
#[test]
fn an_adjustment_layer_over_layers_that_draw_nothing_changes_what_is_below_the_group() {
    let empty = || layer("Empty", [0, 0, 0, 0], [0; 4]);
    let direct = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        empty(),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(1, 1, &direct, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[245, 235, 225, 255]], "{r}");
    assert!(!r["warnings"].to_string().contains("adjustment"), "{r}");
    // Inverted in the inner group, then posterized to 4 levels.
    let nested = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        group_end(),
        empty(),
        adjustment("Invert", b"nvrt", &[]),
        group("Inner", b"pass"),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(1, 1, &nested, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{r}");
    assert_eq!(row_of(&s, &d.layers[0]), [[255, 255, 255, 255]], "{r}");
    assert!(!r["warnings"].to_string().contains("adjustment"), "{r}");
    // Nor does a group of such layers, in any mode, or a layer at 0 opacity: below them, directly
    // or in the inner group, Invert and Posterize still change what is below the outer group.
    let mut no_fill = layer("Clear", [0, 0, 1, 1], [0, 0, 0, 255]);
    no_fill.blocks.push((*b"iOpa", vec![0]));
    let photo = || layer("Photo", [0, 0, 1, 1], [0, 0, 255, 255]);
    let below: [(&str, Vec<L>); 5] = [
        ("empty group", vec![group_end(), empty(), group("Empty", b"norm")]),
        ("empty pass-through group", vec![group_end(), empty(), group("Empty", b"pass")]),
        ("0 opacity", vec![L { opacity: 0, ..layer("Clear", [0, 0, 1, 1], [0, 0, 0, 255]) }]),
        ("0 fill in a group", vec![group_end(), no_fill, group("Empty", b"norm")]),
        ("group clipped to an empty layer", vec![empty(), group_end(), photo(), L { clipped: true, ..group("Clipped", b"norm") }]),
    ];
    for (what, nothing) in below {
        let direct = [
            &[layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), group_end()][..],
            &nothing,
            &[adjustment("Invert", b"nvrt", &[]), group("Folder", b"pass"), L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) }],
        ]
        .concat();
        let (s, r) = open(&file(1, 1, &direct, 8, false, false), json!({}));
        assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[245, 235, 225, 255]], "{what}: {r}");
        let nested = [
            &[layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), group_end(), group_end()][..],
            &nothing,
            &[
                adjustment("Invert", b"nvrt", &[]),
                group("Inner", b"pass"),
                adjustment("Posterize", b"post", &[0, 4, 0, 0]),
                group("Folder", b"pass"),
                L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
            ],
        ]
        .concat();
        let (s, r) = open(&file(1, 1, &nested, 8, false, false), json!({}));
        assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[255, 255, 255, 255]], "{what}: {r}");
    }
}

/// Layers clipped to a layer at 0 fill, or to an adjustment layer, draw: an adjustment layer above
/// them in a pass-through group merges with them and is applied.
#[test]
fn an_adjustment_layer_over_clipped_layers_merges_with_them() {
    let mut clear = layer("Base", [0, 0, 1, 1], [0, 0, 0, 255]);
    clear.blocks.push((*b"iOpa", vec![0]));
    let photo = || L { clipped: true, ..layer("Photo", [0, 0, 1, 1], [0, 0, 255, 255]) };
    let layers = [
        group_end(),
        group_end(),
        clear,
        photo(),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
        group("Outer", b"pass"),
    ];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let merged = "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them";
    assert_eq!(r["warnings"], json!([merged]), "{r}");
    assert_eq!(row_of(&s, sublayer(&d.layers[0], "Dodge")), [[255, 255, 0, 255]], "{r}");
    // The same with a group at 0 fill as the base.
    let mut clear_group = group("Base", b"norm");
    clear_group.blocks.push((*b"iOpa", vec![0]));
    let layers = [
        group_end(),
        group_end(),
        group_end(),
        layer("Black", [0, 0, 1, 1], [0, 0, 0, 255]),
        clear_group,
        photo(),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
        group("Outer", b"pass"),
    ];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(r["warnings"], json!([merged]), "{r}");
    assert_eq!(row_of(&s, sublayer(&d.layers[0], "Dodge")), [[255, 255, 0, 255]], "{r}");
    // Clipped to an Invert layer, which isn't applied then, the photo shows over the canvas, and
    // Posterize merges with it: the gray 100 posterizes to 85.
    let layers = [
        group_end(),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        L { clipped: true, ..layer("Photo", [0, 0, 1, 1], [100, 100, 100, 255]) },
        group("Folder", b"pass"),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Outer", b"pass"),
    ];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(row_of(&s, sublayer(&d.layers[0], "Posterize")), [[85, 85, 85, 255]], "{r}");
}

/// Invert, Threshold and Posterize data that can't be read is not applied, with a warning: a level
/// out of range, data too short, or a second adjustment block on the layer.
#[test]
fn adjustment_data_that_cant_be_read_isnt_applied() {
    let mut twice = adjustment("Twice", b"nvrt", &[]);
    twice.blocks.push((*b"post", vec![0, 4, 0, 0]));
    let mut apart = adjustment("Apart", b"nvrt", &[]);
    apart.blocks.extend([(*b"SoCo", vec![]), (*b"post", vec![0, 4, 0, 0])]);
    let cases = [
        adjustment("Level 0", b"thrs", &[0, 0, 0, 0]),
        adjustment("Level 256", b"thrs", &[1, 0, 0, 0]),
        adjustment("No level", b"thrs", &[]),
        adjustment("No padding", b"thrs", &[0, 128]),
        adjustment("No padding", b"post", &[0, 4]),
        adjustment("1 level", b"post", &[0, 1, 0, 0]),
        adjustment("256 levels", b"post", &[1, 0, 0, 0]),
        twice,
        apart,
    ];
    for bad in cases {
        let what = bad.name;
        let (s, r) = open(&file(1, 1, &[layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), bad], 8, false, false), json!({}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"], "{what}: {r}");
        assert_eq!(row_of(&s, &d.layers[0]), [[10, 20, 30, 255]], "{what}");
        assert_eq!(r["warnings"], json!(["1 adjustment layer was not applied"]), "{what}");
    }
    // The highest level and count are read.
    let under = |c: u8| layer("Under", [0, 0, 1, 1], [c, c, c, 255]);
    let (s, r) = open(&file(1, 1, &[under(254), adjustment("Max", b"thrs", &[0, 255, 0, 0])], 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[0, 0, 0, 255]], "{r}");
    let (s, r) = open(&file(1, 1, &[under(7), adjustment("Max", b"post", &[0, 255, 0, 0])], 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[7, 7, 7, 255]], "{r}");
}

/// A layer merged in a pass-through group for its mode or its knockout takes the adjustment layers
/// kept below it with it: an adjustment layer above that group in an outer pass-through group then
/// merges with it, and the gray 100 posterizes to 85.
#[test]
fn an_adjustment_layer_above_a_group_whose_kept_ones_merged_is_applied() {
    let tops = [
        ("Linear Dodge", vec![L { blend: b"lddg", ..layer("Top", [0, 0, 1, 1], [100, 100, 100, 255]) }]),
        ("knockout", vec![layer("Photo", [0, 0, 1, 1], [50, 50, 50, 255]), knockout(layer("Top", [0, 0, 1, 1], [100, 100, 100, 255]), 1, 255)]),
    ];
    for (what, top) in tops {
        let layers = [
            &[group_end(), group_end(), adjustment("Invert", b"nvrt", &[])][..],
            &top,
            &[group("Inner", b"pass"), adjustment("Posterize", b"post", &[0, 4, 0, 0]), group("Folder", b"pass")],
        ]
        .concat();
        let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(row_of(&s, sublayer(&d.layers[0], "Posterize")), [[85, 85, 85, 255]], "{what}: {r}");
        assert!(r["warnings"].to_string().contains("1 adjustment layer was not applied"), "{what}: {r}");
    }
}

/// An adjustment layer in a pass-through group, over a layer drawn below that group in an outer
/// pass-through group, isn't kept to change what is below the outer group: a layer merged above
/// them for its mode merges it applied, and the import doesn't count it as not applied. The gray
/// 100 inverts to 155.
#[test]
fn an_adjustment_layer_in_a_group_over_a_drawn_layer_merges_applied() {
    let layers = [
        group_end(),
        layer("Photo", [0, 0, 1, 1], [100, 100, 100, 255]),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        group("Inner", b"pass"),
        L { blend: b"lddg", ..layer("Top", [0, 0, 1, 1], [0, 0, 0, 255]) },
        group("Folder", b"pass"),
    ];
    let (s, r) = open(&file(1, 1, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(row_of(&s, sublayer(&d.layers[0], "Top")), [[155, 155, 155, 255]], "{r}");
    assert!(!r["warnings"].to_string().contains("adjustment"), "{r}");
}

/// A layer whose pixels are all transparent draws nothing: an adjustment layer above it in a
/// pass-through group, directly or in a pass-through group inside it, still changes what is below
/// the group.
#[test]
fn an_adjustment_layer_over_transparent_pixels_changes_what_is_below_the_group() {
    let clear = || layer("Clear", [0, 0, 1, 1], [50, 50, 50, 0]);
    let dodge = || L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let direct = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        clear(),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        dodge(),
    ];
    let (s, r) = open(&file(1, 1, &direct, 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[245, 235, 225, 255]], "{r}");
    let nested = [
        layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]),
        group_end(),
        group_end(),
        clear(),
        adjustment("Invert", b"nvrt", &[]),
        group("Inner", b"pass"),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        dodge(),
    ];
    let (s, r) = open(&file(1, 1, &nested, 8, false, false), json!({}));
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [[255, 255, 255, 255]], "{r}");
}

/// A layer or group whose layer mask hides all of it draws nothing: an adjustment layer above it in
/// a pass-through group still changes what is below the group, and a shallow knockout hidden that
/// way merges nothing, so the adjustment layers below it stay kept. A layer's mask hides all of it
/// when it hides each of its pixels that isn't fully transparent, and a group's when it hides each
/// such pixel of the group's visible layers, whatever the mask's value elsewhere; a layer hidden that way
/// hides the layers clipped to it too. The layers in a pass-through group hidden that way don't
/// count as drawing below an adjustment layer above the group.
#[test]
fn an_adjustment_layer_over_layers_their_masks_hide_changes_what_is_below_the_group() {
    let black = |l: L| L { mask: Some(([0, 0, 1, 2], 0, 0, vec![0, 0])), ..l };
    let under = || layer("Under", [0, 0, 1, 2], [10, 20, 30, 255]);
    let dodge = || L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 2], [0, 0, 0, 255]) };
    let photo = || layer("Photo", [0, 0, 1, 2], [100, 100, 100, 255]);
    let inverted = [[245, 235, 225, 255], [245, 235, 225, 255]];
    let masked_layer = [under(), group_end(), black(photo()), adjustment("Invert", b"nvrt", &[]), group("Folder", b"pass"), dodge()];
    // A mask over all of the layer's pixels hides it whatever its value outside them.
    let white_outside = L { mask: Some(([0, 0, 1, 2], 255, 0, vec![0, 0])), ..photo() };
    let covered_layer = [under(), group_end(), white_outside, adjustment("Invert", b"nvrt", &[]), group("Folder", b"pass"), dodge()];
    let masked_group = [
        under(),
        group_end(),
        group_end(),
        photo(),
        black(group("Inner", b"norm")),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        dodge(),
    ];
    let knockout_cut = knockout(black(layer("Cut", [0, 0, 1, 1], [0, 0, 255, 255])), 1, 255);
    let masked_knockout = [
        under(),
        group_end(),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        layer("Photo", [0, 0, 1, 1], [100, 100, 100, 255]),
        knockout_cut,
        group("Inner", b"pass"),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        dodge(),
    ];
    // A knockout whose mask hides each pixel it doesn't leave transparent.
    let half = L { alpha: Some(vec![255, 0]), mask: Some(([0, 0, 1, 2], 0, 0, vec![0, 255])), ..layer("Cut", [0, 0, 1, 2], [0, 0, 255, 255]) };
    let mut transparent_knockout = masked_knockout.clone();
    transparent_knockout[5] = knockout(half, 1, 255);
    // A pass-through group its mask hides, below Invert in a pass-through group, with a layer drawn
    // above that group, under Posterize.
    let masked_pass = [
        under(),
        group_end(),
        group_end(),
        group_end(),
        photo(),
        black(group("Hidden", b"pass")),
        adjustment("Invert", b"nvrt", &[]),
        group("Inner", b"pass"),
        layer("Blue", [0, 0, 1, 1], [0, 0, 100, 255]),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        dodge(),
    ];
    // Invert in a pass-through group its mask hides keeps nothing above that group: Posterize
    // merges with the layer below it, as with no such group.
    let masked_invert = [
        under(),
        group_end(),
        group_end(),
        adjustment("Invert", b"nvrt", &[]),
        black(group("Hidden", b"pass")),
        layer("Blue", [0, 0, 1, 1], [0, 0, 100, 255]),
        adjustment("Posterize", b"post", &[0, 4, 0, 0]),
        group("Folder", b"pass"),
        dodge(),
    ];
    // A mask over only the pixels that aren't fully transparent, white outside it.
    let corner = |l: L| L { mask: Some(([0, 0, 1, 1], 255, 0, vec![0])), ..l };
    let half_photo = || L { alpha: Some(vec![255, 0]), ..photo() };
    let corner_layer = [under(), group_end(), corner(half_photo()), adjustment("Invert", b"nvrt", &[]), group("Folder", b"pass"), dodge()];
    let corner_group = [
        under(),
        group_end(),
        group_end(),
        half_photo(),
        corner(group("Inner", b"norm")),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        dodge(),
    ];
    // The same mask over a group with a pixel drawn outside it: the group draws there.
    let drawn_group = [
        under(),
        group_end(),
        group_end(),
        photo(),
        corner(group("Inner", b"norm")),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        dodge(),
    ];
    // The same mask over a group whose only pixel outside it is of a hidden layer and one clipped to
    // that: neither draws.
    let hidden_in_group = [
        under(),
        group_end(),
        group_end(),
        half_photo(),
        L { hidden: true, ..photo() },
        L { clipped: true, ..layer("Red", [0, 0, 1, 2], [200, 0, 0, 255]) },
        corner(group("Inner", b"norm")),
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        dodge(),
    ];
    // A layer its mask hides, with a layer clipped to it.
    let clipped_base = [
        under(),
        group_end(),
        black(photo()),
        L { clipped: true, ..layer("Red", [0, 0, 1, 2], [200, 0, 0, 255]) },
        adjustment("Invert", b"nvrt", &[]),
        group("Folder", b"pass"),
        dodge(),
    ];
    let cases = [
        ("layer", &masked_layer[..], inverted),
        ("covered layer", &covered_layer[..], inverted),
        ("group", &masked_group[..], inverted),
        ("knockout", &masked_knockout[..], [[85, 85, 85, 255], [255, 255, 255, 255]]),
        ("transparent knockout", &transparent_knockout[..], [[85, 85, 85, 255], [255, 255, 255, 255]]),
        ("pass-through group", &masked_pass[..], [[0, 0, 85, 255], [255, 255, 255, 255]]),
        ("adjustment in a pass-through group", &masked_invert[..], [[0, 0, 85, 255], [10, 20, 30, 255]]),
        ("layer covered where it draws", &corner_layer[..], inverted),
        ("group covered where it draws", &corner_group[..], inverted),
        ("group drawn outside its mask", &drawn_group[..], [[10, 20, 30, 255], [155, 155, 155, 255]]),
        ("hidden layer outside a group's mask", &hidden_in_group[..], inverted),
        ("clipped base", &clipped_base[..], inverted),
    ];
    let rows = |layers: &[L]| {
        let (s, _) = open(&file(2, 1, layers, 8, false, false), json!({}));
        row_of(&s, &s.doc().unwrap().doc.layers[0])
    };
    let got: Vec<_> = cases.iter().map(|(what, layers, _)| (*what, rows(layers))).collect();
    let want: Vec<_> = cases.iter().map(|(what, _, want)| (*what, want.to_vec())).collect();
    assert_eq!(got, want);
}

/// Finding out whether the masks of nested groups hide their layers decodes each layer's
/// transparency once, not once for each group around it, and still finds the one pixel that shows.
#[test]
fn nested_masked_groups_decode_each_transparency_once() {
    const LEVELS: usize = 5;
    let photo = || layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255]);
    let holed = || L { alpha: Some(vec![255, 0, 255]), ..photo() };
    let inside = [holed(), holed(), holed(), photo()];
    let asked = inside.len();
    psdlayers::LOOK_DECODES.set(0);
    let (s, r) = open(&file(3, 1, &in_masked_groups(LEVELS, inside), 8, false, false), json!({}));
    let decodes = psdlayers::LOOK_DECODES.get();
    // The layers in the groups, and at most the two outside them.
    assert!((asked..=asked + 2).contains(&decodes), "{decodes} decodes: {r}");
    let under = [10, 20, 30, 255];
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [under, [155, 155, 155, 255], under], "{r}");
}

/// Each blend mode VectorCraft lacks merges with the layer below by its formula, from the public
/// descriptions: <https://helpx.adobe.com/photoshop/desktop/repair-retouch/adjust-light-tone/blending-mode-descriptions.html>
/// (Vivid Light, Pin Light, Hard Mix, Darker and Lighter Color) and
/// <https://en.wikipedia.org/wiki/Blend_modes> (Linear Burn, Linear Dodge, Linear Light, Subtract,
/// Divide). Color Dodge, Color Burn and Difference keep their mode.
#[test]
fn every_mode_vectorcraft_lacks_merges_by_its_formula() {
    let b = [200u8, 100, 30];
    let s = [60u8, 180, 128];
    let burn = |b: f64, c: f64| if c <= 0.0 { if b >= 1.0 { 1.0 } else { 0.0 } } else { 1.0 - ((1.0 - b) / c).min(1.0) };
    let dodge = |b: f64, c: f64| if c >= 1.0 { if b <= 0.0 { 0.0 } else { 1.0 } } else { (b / (1.0 - c)).min(1.0) };
    let each = |f: &dyn Fn(f64, f64) -> f64| -> [u8; 3] {
        [0, 1, 2].map(|i| (f(f64::from(b[i]) / 255.0, f64::from(s[i]) / 255.0).clamp(0.0, 1.0) * 255.0).round() as u8)
    };
    let total = |c: [u8; 3]| c.iter().map(|&v| u32::from(v)).sum::<u32>();
    let cases: [(&[u8; 4], [u8; 3]); 10] = [
        (b"lbrn", each(&|b, s| b + s - 1.0)),
        (b"lddg", each(&|b, s| b + s)),
        (b"vLit", each(&|b, s| if s <= 0.5 { burn(b, 2.0 * s) } else { dodge(b, 2.0 * s - 1.0) })),
        (b"lLit", each(&|b, s| b + 2.0 * s - 1.0)),
        (b"pLit", each(&|b, s| if s <= 0.5 { b.min(2.0 * s) } else { b.max(2.0 * s - 1.0) })),
        (b"hMix", each(&|b, s| if (b + s) * 255.0 >= 254.999 { 1.0 } else { 0.0 })),
        (b"fsub", each(&|b, s| b - s)),
        (b"fdiv", each(&|b, s| if s <= 0.0 { 1.0 } else { b / s })),
        (b"dkCl", if total(s) < total(b) { s } else { b }),
        (b"lgCl", if total(s) > total(b) { s } else { b }),
    ];
    for (key, want) in cases {
        let top = L { blend: key, ..layer("Top", [0, 0, 1, 1], [s[0], s[1], s[2], 255]) };
        let (st, r) = open(&file(1, 1, &[layer("Bottom", [0, 0, 1, 1], [b[0], b[1], b[2], 255]), top], 8, false, false), json!({}));
        let d = &st.doc().unwrap().doc;
        assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom + Top"], "{key:?}: {r}");
        let got = image_of(&st, &d.layers[0]).1.get_pixel(0, 0).0;
        assert!(
            got[..3].iter().zip(want).all(|(&g, w)| g.abs_diff(w) <= 1) && got[3] == 255,
            "{}: {got:?}, want {want:?}",
            String::from_utf8_lossy(key)
        );
    }
    for (key, mode) in [(b"div ", BlendMode::ColorDodge), (b"idiv", BlendMode::ColorBurn), (b"diff", BlendMode::Difference)] {
        let top = L { blend: key, ..layer("Top", [0, 0, 1, 1], [s[0], s[1], s[2], 255]) };
        let (st, r) = open(&file(1, 1, &[layer("Bottom", [0, 0, 1, 1], [b[0], b[1], b[2], 255]), top], 8, false, false), json!({}));
        let d = &st.doc().unwrap().doc;
        let got: Vec<(&str, BlendMode)> = d.layers.iter().map(|l| (name(l), l.blend)).collect();
        assert_eq!(got, [("Bottom", BlendMode::Normal), ("Top", mode)], "{r}");
    }
}

/// Solid color fill layers that store no pixels come in as their color in every color model a
/// descriptor uses; one whose color can't be read, and a gradient fill that stores no pixels, are
/// counted; a gradient fill that stores pixels comes in as them.
#[test]
fn solid_color_fills_read_every_color_model() {
    let fill = |name: &'static str, values: &[(&[u8], f64)]| {
        let mut l = layer(name, [0, 0, 0, 0], [0; 4]);
        l.blocks.push((*b"SoCo", descriptor(values)));
        l
    };
    let mut gradient = layer("Gradient", [0, 0, 0, 0], [0; 4]);
    gradient.blocks.push((*b"GdFl", vec![0; 8]));
    let mut gradient_shape = layer("Gradient shape", [1, 1, 2, 2], [7, 8, 9, 255]);
    gradient_shape.blocks.push((*b"GdFl", vec![0; 8]));
    // Bounds, but no channels: it stores no pixels either.
    let mut pattern = L { bare: true, ..layer("Pattern", [0, 0, 4, 4], [0; 4]) };
    pattern.blocks.push((*b"PtFl", vec![0; 8]));
    let layers = [
        fill("Float", &[(b"redFloat", 0.0), (b"greenFloat", 0.0), (b"blueFloat", 1.0)]),
        fill("Cmyk", &[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 100.0), (b"Blck", 0.0)]),
        fill("Gray", &[(b"Gry ", 25.0)]),
        fill("Lab", &[(b"Lmnc", 100.0), (b"A   ", 0.0), (b"B   ", 0.0)]),
        fill("Hsb", &[(b"H   ", 120.0), (b"Strt", 100.0), (b"Brgh", 100.0)]),
        fill("Unread", &[(b"Bk  ", 1.0)]),
        gradient,
        gradient_shape,
        pattern,
    ];
    // A naive CMYK conversion, so that the colors don't depend on the color settings.
    let naive = |c: [f32; 4]| [0, 1, 2].map(|i| (1.0 - c[i]) * (1.0 - c[3]));
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 1 << 20, naive).unwrap().unwrap();
    let names: Vec<&str> = doc.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Float", "Cmyk", "Gray", "Lab", "Hsb", "Gradient shape"]);
    let mut s = Session::new();
    s.add_document(doc, None);
    let d = &s.doc().unwrap().doc;
    let colors: Vec<[u8; 4]> = d.layers[..5].iter().map(|l| image_of(&s, l).1.get_pixel(2, 2).0).collect();
    assert_eq!(colors[..3], [[0, 0, 255, 255], [255, 0, 0, 255], [191, 191, 191, 255]]);
    assert!(colors[3].iter().all(|&v| v >= 253), "Lab 100, 0, 0 is white: {:?}", colors[3]);
    assert_eq!(colors[4], [0, 255, 0, 255]);
    assert_eq!(image_of(&s, &d.layers[5]).1.get_pixel(0, 0).0, [7, 8, 9, 255]);
    assert_eq!(warnings, ["3 fill layers were not drawn (a gradient or pattern fill, a color that can't be read, or a shape that stores no pixels)"]);
}

/// In a CMYK file, an opaque layer keeps its inks and the file's profile, as does a solid color
/// fill in a CMYK color; a layer with transparency and a fill in an RGB color come in as RGB.
/// Opened and placed alike.
#[test]
fn cmyk_layers_and_fills_keep_their_inks() {
    let (profile, resources) = cmyk_profile_resource();
    let mut fill = layer("Fill", [0, 0, 0, 0], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)])));
    let mut rgb_fill = layer("Rgb fill", [0, 0, 0, 0], [0; 4]);
    rgb_fill.blocks.push((*b"SoCo", descriptor(&[(b"redFloat", 0.0), (b"greenFloat", 0.0), (b"blueFloat", 1.0)])));
    let layers = [
        fill,
        rgb_fill,
        L { inks: Some([191, 127, 63, 223]), ..layer("Opaque", [1, 2, 2, 4], [0, 0, 0, 255]) },
        L { inks: Some([191, 127, 63, 223]), ..layer("Faded", [0, 0, 2, 2], [0, 0, 0, 128]) },
    ];
    let f = cmyk_file(4, 4, &layers, 8, &resources);
    let (s, r) = open(&f, json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Fill", "Rgb fill", "Opaque", "Faded"], "{r}");
    let image = |l: &Node| l.children().unwrap()[0].clone();
    let fill = cmyk_blob(d, &image(&d.layers[0]));
    assert!(fill.is_cmyk() && !fill.is_cmyk16());
    let inks = fill.cmyk().unwrap();
    assert_eq!((inks.width, inks.height), (4, 4), "the fill covers the canvas");
    assert_eq!(inks.data[..4], [0, 255, 153, 51]);
    assert!(!cmyk_blob(d, &image(&d.layers[1])).is_cmyk(), "an RGB color stays RGB");
    let opaque = image(&d.layers[2]);
    let blob = cmyk_blob(d, &opaque);
    assert_eq!(blob.cmyk().unwrap().data, [64, 128, 192, 32, 64, 128, 192, 32], "two pixels of the stored inks");
    assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(&profile[..]));
    let NodeKind::Image(im) = &opaque.kind else { panic!("the layer holds an image") };
    assert_eq!(im.xf * kurbo::Point::ZERO, kurbo::Point::new(2.0, 1.0), "at its place on the canvas");
    let faded = image(&d.layers[3]);
    assert!(!cmyk_blob(d, &faded).is_cmyk(), "transparency isn't kept with inks");
    assert_eq!(pixels_of(&s, &faded).1.get_pixel(0, 0).0[3], 128);
    // Placed with its layers, the same images.
    let (s, r) = place(&f, json!({"layers": true}));
    let g = placed(&s, &r.unwrap());
    let d = &s.doc().unwrap().doc;
    let kids = g.children().unwrap();
    assert_eq!(cmyk_blob(d, &kids[2]).cmyk().unwrap().data, [64, 128, 192, 32, 64, 128, 192, 32]);
    assert!(cmyk_blob(d, &kids[0]).is_cmyk() && !cmyk_blob(d, &kids[3]).is_cmyk());
}

/// Placed with its layers, a file's opaque CMYK layers follow Color Settings' CMYK policy as an embedded
/// image does: Preserve Numbers takes the file's profile off, and Convert to Working Space also
/// gives the inks that print the same colors.
#[test]
fn placed_cmyk_layers_follow_the_cmyk_policy() {
    use vectorcraft_color::{Color, cms};
    let (profile, resources) = profile_resource(cms::FOGRA52_CMYK);
    let ink = |name, x| L { inks: Some([191, 127, 63, 223]), ..layer(name, [0, x, 2, x + 2], [0, 0, 0, 255]) };
    let f = cmyk_file(4, 4, &[ink("Left", 0), ink("Right", 2)], 8, &resources);
    let stored = [64u8, 128, 192, 32];
    let own = std::sync::Arc::new(cms::IccProfile::from_bytes(None, &profile).unwrap());
    let Some(Color::Cmyk { c, m, y, k }) = cms::for_document(None, None).tagged_cmyk(&own, stored.map(|v| f32::from(v) / 255.0)) else {
        panic!("the profile converts")
    };
    let converted = [c, m, y, k].map(|v| (v * 255.0).round() as u8);
    assert_ne!(converted, stored, "the profiles differ");
    for (policy, inks) in [(cms::Policy::PreserveNumbers, stored), (cms::Policy::Convert, converted)] {
        let settings = cms::ColorSettings { cmyk_policy: policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        let (s, r) = cms::with_active(active, || place(&f, json!({"layers": true})));
        let r = r.unwrap();
        assert_eq!(r["warnings"], json!([]), "{policy:?}");
        let d = &s.doc().unwrap().doc;
        let g = placed(&s, &r);
        let layers = g.children().unwrap();
        assert_eq!(layers.len(), 2);
        for l in layers {
            let blob = cmyk_blob(d, l);
            assert!(blob.cmyk_icc_profile().is_none(), "{policy:?}: in the document's profile");
            let got = blob.cmyk().unwrap().data;
            assert_eq!(got.len(), 16);
            assert!(got.iter().zip(inks.iter().cycle()).all(|(a, b)| a.abs_diff(*b) <= 1), "{policy:?}: {got:?}, not {inks:?}");
        }
        assert_eq!(d.images.len(), 1, "{policy:?}: the file's own pixels are left out");
    }
}

/// Under Preserve Embedded Profiles the opaque layers of a CMYK file, opened or placed, show their
/// inks through the profile the file embeds; under Preserve Numbers they don't. A profile
/// that can't convert is left unused, with one note for all the layers.
#[test]
fn cmyk_layers_show_through_the_files_profile_when_it_is_preserved() {
    use vectorcraft_color::cms;
    let ink = |name, x| L { inks: Some([191, 127, 63, 223]), ..layer(name, [0, x, 2, x + 2], [0, 0, 0, 255]) };
    let made = |resources: &[u8]| cmyk_file(4, 4, &[ink("Left", 0), ink("Right", 2)], 8, resources);
    // A CMYK profile header with nothing a transform can be read from.
    let mut broken = vec![0u8; 400];
    for (at, bytes) in [(0, &400u32.to_be_bytes()), (12, b"prtr"), (16, b"CMYK"), (20, b"Lab "), (36, b"acsp")] {
        broken[at..at + 4].copy_from_slice(bytes);
    }
    let usable = made(&profile_resource(cms::FOGRA52_CMYK).1);
    let unusable = made(&image_resource(&broken));
    for (f, policy, own, notes) in [
        (&usable, cms::Policy::PreserveEmbedded, true, 0),
        (&usable, cms::Policy::PreserveNumbers, false, 0),
        (&unusable, cms::Policy::PreserveEmbedded, false, 1),
    ] {
        let settings = cms::ColorSettings { cmyk_policy: policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        for placing in [false, true] {
            let what = format!("{policy:?}, usable {}, placing {placing}", std::ptr::eq(f, &usable));
            let (s, r) = cms::with_active(std::sync::Arc::clone(&active), || {
                if placing {
                    let (s, r) = place(f, json!({"layers": true}));
                    (s, r.unwrap())
                } else {
                    open(f, json!({"layers": true}))
                }
            });
            let mut shown = vec![];
            s.doc().unwrap().doc.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    shown.push(n.extras().embedded_profile);
                }
            });
            assert_eq!(shown, [own; 2], "{what}");
            // The reader's note about a profile it can't read stands in for the one about its inks.
            let says = |w: &str| w.starts_with(super::psdread::CMYK_PROFILE_NOTE_PREFIX) || w.contains("so its inks show through");
            let unused = r["warnings"].as_array().unwrap().iter().filter(|w| says(w.as_str().unwrap())).count();
            assert_eq!(unused, notes, "{what}: {r}");
        }
    }
}

/// CMYK layers that Convert to Working Space can't convert, such as for lack of memory, keep their
/// profile and show their inks through it, opened and placed, with one warning.
#[test]
fn cmyk_layers_that_cant_be_converted_show_through_the_files_profile() {
    use vectorcraft_color::cms;
    use vectorcraft_doc::cmyk::with_image_room;
    let (profile, resources) = profile_resource(cms::FOGRA52_CMYK);
    let ink = |name, x| L { inks: Some([191, 127, 63, 223]), ..layer(name, [0, x, 2, x + 2], [0, 0, 0, 255]) };
    let f = cmyk_file(4, 4, &[ink("Left", 0), ink("Right", 2)], 8, &resources);
    let under = |cmyk_policy| {
        let settings = cms::ColorSettings { cmyk_policy, ..Default::default() };
        std::sync::Arc::new(cms::Cms::new(&settings).unwrap())
    };
    let (keeps, converts) = (under(cms::Policy::PreserveEmbedded), under(cms::Policy::Convert));
    for placing in [false, true] {
        let mut s = Session::new();
        let r = if placing {
            s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
            let p = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": true});
            let read = cms::with_active(std::sync::Arc::clone(&keeps), || s.prepare_place(&p).unwrap().read().unwrap());
            cms::with_active(std::sync::Arc::clone(&converts), || {
                let now = ImagePolicies::of(&s.doc().unwrap().doc);
                let read = with_image_room(1, || read.with_policies(now)).unwrap();
                s.place_read(read).unwrap()
            })
        } else {
            let mut read = cms::with_active(std::sync::Arc::clone(&keeps), || {
                let mut read = read_for_open("layers.psd", &f, None, &json!({}), false, false).unwrap();
                read.finish_read().unwrap();
                read
            });
            cms::with_active(std::sync::Arc::clone(&converts), || {
                with_image_room(1, || read.finish_read()).unwrap();
                open_read(&mut s, read).unwrap()
            })
        };
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "placing {placing}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains("did not change the image"), "placing {placing}: {warnings:?}");
        let d = &s.doc().unwrap().doc;
        let mut shown = vec![];
        d.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                shown.push((n.extras().embedded_profile, d.images[&im.key].cmyk_icc_profile().as_deref() == Some(&profile[..])));
            }
        });
        assert_eq!(shown, [(true, true); 2], "placing {placing}");
    }
}

/// Under Convert to Working Space, CMYK layers whose profile has nothing to convert with keep their
/// inks, opened and placed, and one warning says so for all of them.
#[test]
fn cmyk_layers_whose_profile_converts_nothing_are_warned_of_once() {
    use vectorcraft_color::cms;
    // The header of a CMYK profile, with no tags.
    let mut empty = vec![0u8; 400];
    for (at, bytes) in [(0, &400u32.to_be_bytes()), (8, &[4, 0, 0, 0]), (12, b"prtr"), (16, b"CMYK"), (20, b"Lab "), (36, b"acsp")] {
        empty[at..at + 4].copy_from_slice(bytes);
    }
    assert!(!cms::IccProfile::from_bytes(None, &empty).unwrap().usable());
    let ink = |name, x| L { inks: Some([191, 127, 63, 223]), ..layer(name, [0, x, 2, x + 2], [0, 0, 0, 255]) };
    let f = cmyk_file(4, 4, &[ink("Left", 0), ink("Right", 2)], 8, &image_resource(&empty));
    let settings = cms::ColorSettings { cmyk_policy: cms::Policy::Convert, ..Default::default() };
    let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
    let opened = cms::with_active(std::sync::Arc::clone(&active), || open(&f, json!({"layers": true})).1);
    let placed = cms::with_active(active, || place(&f, json!({"layers": true})).1.unwrap());
    for (how, r) in [("opened", opened), ("placed", placed)] {
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{how}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains("did not change the image"), "{how}: {warnings:?}");
    }
}

/// Opened with its layers, a file's opaque CMYK layers follow Color Settings' CMYK policy too, with
/// one warning that says what became of their profile, and the document opens with unsaved changes.
#[test]
fn opened_cmyk_layers_follow_the_cmyk_policy() {
    use vectorcraft_color::cms;
    let (_, resources) = profile_resource(cms::FOGRA52_CMYK);
    let ink = |name, x| L { inks: Some([191, 127, 63, 223]), ..layer(name, [0, x, 2, x + 2], [0, 0, 0, 255]) };
    let f = cmyk_file(4, 4, &[ink("Left", 0), ink("Right", 2)], 8, &resources);
    for (policy, says) in [(cms::Policy::PreserveNumbers, "was not used"), (cms::Policy::Convert, "were converted")] {
        let settings = cms::ColorSettings { cmyk_policy: policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        let (s, r) = cms::with_active(active, || open(&f, json!({})));
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{policy:?}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains(says), "{policy:?}: {warnings:?}");
        let ds = s.doc().unwrap();
        assert!(ds.is_dirty(), "{policy:?}");
        assert_eq!(ds.doc.layers.len(), 2, "{policy:?}");
        for l in &ds.doc.layers {
            let blob = cmyk_blob(&ds.doc, &l.children().unwrap()[0]);
            assert!(blob.cmyk_icc_profile().is_none(), "{policy:?}: in the document's profile");
            let kept = blob.cmyk().unwrap().data == [64, 128, 192, 32].repeat(4);
            assert_eq!(kept, policy == cms::Policy::PreserveNumbers, "{policy:?}: the inks");
        }
        assert_eq!(ds.doc.images.len(), 1, "{policy:?}: the file's own pixels are left out");
    }
}

/// Opened with its layers, an RGB file's images follow Color Settings' RGB policy as its CMYK layers
/// follow the CMYK policy: Off keeps their color numbers without the profile, and Convert to Working
/// Space converts them from it. The swapped profile makes the red number the green light.
#[test]
fn opened_rgb_layers_follow_the_rgb_policy() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile, tagged_png};
    use vectorcraft_color::cms;
    let layers = [layer("Left", [0, 0, 2, 2], [200, 40, 90, 255]), layer("Right", [0, 2, 2, 4], [10, 200, 30, 255])];
    let f = file_in(4, 4, &layers, 8, (false, false), 3, &icc_resource(&swapped_rgb_profile()));
    let cases = [
        (cms::Policy::Off, "was not used", [[200, 40, 90, 255], [10, 200, 30, 255]]),
        (cms::Policy::Convert, "were converted", [[40, 200, 90, 255], [200, 10, 30, 255]]),
    ];
    for (policy, says, colors) in cases {
        let settings = cms::ColorSettings { rgb_policy: policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        let (s, r) = cms::with_active(active, || open(&f, json!({})));
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{policy:?}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains(says), "{policy:?}: {warnings:?}");
        let ds = s.doc().unwrap();
        assert!(ds.is_dirty(), "{policy:?}");
        assert_eq!(ds.doc.layers.len(), 2, "{policy:?}");
        for (l, color) in ds.doc.layers.iter().zip(colors) {
            let (stored, px) = tagged_png(cmyk_blob(&ds.doc, &l.children().unwrap()[0]));
            assert_eq!(stored, None, "{policy:?}, {}: in the working space", name(l));
            let got = px.get_pixel(0, 0).0;
            assert!(near(got, color, 1), "{policy:?}, {}: {got:?}, not {color:?}", name(l));
        }
        assert_eq!(ds.doc.images.len(), 2, "{policy:?}: the file's own pixels are left out");
    }
}

/// The images of an RGB file's layers and merges, PSD and PSB, 8 and 16 bits, keep the file's color
/// numbers and carry the profile it embeds; the image of a layer mask carries none. A CMYK or Lab
/// fill's color is converted into the profile, and an RGB fill's numbers stay. Opened and placed
/// alike.
#[test]
fn rgb_layers_carry_the_embedded_profile() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile, tagged_png};
    use vectorcraft_color::cms::{Lab, lab::lab_to_srgb};
    let icc = swapped_rgb_profile();
    let fill = |name: &'static str, values: &[(&[u8], f64)]| {
        let mut l = layer(name, [0, 0, 0, 0], [0; 4]);
        l.blocks.push((*b"SoCo", descriptor(values)));
        l
    };
    let mut plain = layer("Plain", [0, 0, 2, 2], [200, 40, 90, 128]);
    plain.mask = Some(([0, 0, 1, 1], 0, 0, vec![200]));
    let layers = [
        plain,
        layer("Base", [0, 0, 2, 2], [10, 200, 30, 255]),
        L { clipped: true, ..layer("Clipped", [0, 0, 2, 2], [200, 40, 90, 255]) },
        fill("Rgb", &[(b"redFloat", 0.0), (b"greenFloat", 1.0), (b"blueFloat", 0.0)]),
        fill("Cmyk", &[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)]),
        fill("Lab", &[(b"Lmnc", 60.0), (b"A   ", 50.0), (b"B   ", 30.0)]),
    ];
    let bytes = |c: [f32; 3]| c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    // An sRGB color in the profile's numbers: red and green trade places.
    let in_file = |[r, g, b]: [u8; 3]| [g, r, b, 255];
    let [cmyk, lab] =
        [vectorcraft_color::cms::active().cmyk_to_srgb([0.0, 1.0, 0.6, 0.2], false), lab_to_srgb(Lab { l: 60.0, a: 50.0, b: 30.0 })].map(bytes);
    assert!(cmyk[0].abs_diff(cmyk[1]) > 40 && lab[0].abs_diff(lab[1]) > 40, "{cmyk:?} {lab:?}");
    let want = [
        ("Plain", [200, 40, 90, 128]),
        ("Base + Clipped", [200, 40, 90, 255]),
        ("Rgb", [0, 255, 0, 255]),
        ("Cmyk", in_file(cmyk)),
        ("Lab", in_file(lab)),
    ];
    for (depth, psb) in [(8, false), (16, false), (8, true)] {
        let what = format!("{depth} bits, PSB {psb}");
        let f = file_in(4, 4, &layers, depth, (false, psb), 3, &icc_resource(&icc));
        let check = |d: &vectorcraft_doc::Document, images: &[std::sync::Arc<Node>]| {
            assert_eq!(images.len(), want.len(), "{what}");
            for (n, (title, color)) in images.iter().zip(want) {
                assert_eq!(name(n), title, "{what}");
                let (stored, px) = tagged_png(cmyk_blob(d, n));
                assert!(stored.as_ref() == Some(&icc), "{what}, {title}: carries the profile");
                let got = px.get_pixel(0, 0).0;
                assert!(near(got, color, 1), "{what}, {title}: {got:?}, not {color:?}");
            }
        };
        let (s, _) = open(&f, json!({}));
        let d = &s.doc().unwrap().doc;
        check(d, &d.layers.iter().map(|l| l.children().unwrap()[0].clone()).collect::<Vec<_>>());
        let mask = d.layers[0].extras().mask.as_deref().expect("a mask");
        let (stored, px) = tagged_png(cmyk_blob(d, &mask.art));
        assert_eq!((stored, px.get_pixel(0, 0).0), (None, [200, 200, 200, 255]), "{what}: the mask");
        let (s, r) = place(&f, json!({"layers": true}));
        check(&s.doc().unwrap().doc, placed(&s, &r.unwrap()).children().unwrap());
    }
}

/// An RGB profile assigned as a file without one opens goes to the images of its layers, whose color
/// numbers stay. The image of a layer mask holds amounts of coverage and carries none, as it does
/// in a file with a profile.
#[test]
fn an_assigned_profile_leaves_the_layer_masks_alone() {
    use super::tests_psdread::tagged_png;
    // The open puts the assigned profile in use for the whole process.
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::an_assigned_profile_leaves_the_layer_masks_alone") {
        return;
    }
    let mut masked = layer("Masked", [0, 0, 2, 2], [200, 40, 90, 255]);
    masked.mask = Some(([0, 0, 1, 1], 0, 0, vec![128]));
    let wide = vectorcraft_color::cms::WIDE_GAMUT_RGB;
    let icc = vectorcraft_color::cms::icc_bytes(wide).unwrap();
    let (s, r) = open(&file(4, 4, &[masked], 8, false, false), json!({"profileChoice": "assign", "assignProfile": wide}));
    assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "rgb", "choice": "assign"}), "{r}");
    let d = &s.doc().unwrap().doc;
    let (stored, px) = tagged_png(cmyk_blob(d, &d.layers[0].children().unwrap()[0]));
    assert!(stored.as_deref() == Some(&icc[..]), "the layer carries the assigned profile");
    assert_eq!(px.get_pixel(0, 0).0, [200, 40, 90, 255], "the layer's numbers");
    let mask = d.layers[0].extras().mask.as_deref().expect("a mask");
    let (stored, px) = tagged_png(cmyk_blob(d, &mask.art));
    assert!(stored.is_none(), "the mask carries no profile");
    assert_eq!(px.get_pixel(0, 0).0, [128, 128, 128, 255], "the mask's coverage");
}

/// A layer whose image has the very pixels of its mask shares one stored image with it. The assigned
/// profile goes to the layer's alone, and the mask keeps the stored one.
#[test]
fn an_assigned_profile_leaves_a_mask_with_the_pixels_of_its_layer_alone() {
    use super::tests_psdread::tagged_png;
    // The open puts the assigned profile in use for the whole process.
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::an_assigned_profile_leaves_a_mask_with_the_pixels_of_its_layer_alone") {
        return;
    }
    let mut masked = layer("Masked", [0, 0, 1, 1], [128, 128, 128, 255]);
    masked.mask = Some(([0, 0, 1, 1], 0, 0, vec![128]));
    let wide = vectorcraft_color::cms::WIDE_GAMUT_RGB;
    let icc = vectorcraft_color::cms::icc_bytes(wide).unwrap();
    let f = file(4, 4, &[masked], 8, false, false);
    let (s, _) = open(&f, json!({"profileChoice": "leave"}));
    assert_eq!(s.doc().unwrap().doc.images.len(), 1, "the layer and its mask share an image");
    let (s, _) = open(&f, json!({"profileChoice": "assign", "assignProfile": wide}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.images.len(), 2, "one image for the layer and one for the mask");
    let mask = d.layers[0].extras().mask.as_deref().expect("a mask");
    let own = d.layers[0].children().unwrap()[0].clone();
    for (what, node, want) in [("layer", &*own, Some(&icc[..])), ("mask", &*mask.art, None)] {
        let (stored, px) = tagged_png(cmyk_blob(d, node));
        assert!(stored.as_deref() == want, "{what}: the profile");
        assert_eq!(px.get_pixel(0, 0).0, [128, 128, 128, 255], "{what}: the numbers");
    }
}

/// A Grayscale fill keeps its tone in a file tagged with a profile of another curve: 50% black is
/// half of sRGB's range, linear 0.214, which ProPhoto RGB's gamma of 1.8 stores as 108.
#[test]
fn a_gray_fill_is_converted_into_the_embedded_profile() {
    use super::tests_psdread::{icc_resource, near, tagged_png};
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::PROPHOTO_RGB).unwrap();
    let mut fill = layer("Gray", [0, 0, 0, 0], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Gry ", 50.0)])));
    let (s, _) = open(&file_in(1, 1, &[fill], 8, (false, false), 3, &icc_resource(&icc)), json!({}));
    let d = &s.doc().unwrap().doc;
    let (stored, px) = tagged_png(cmyk_blob(d, &d.layers[0].children().unwrap()[0]));
    assert!(stored.as_deref() == Some(&icc[..]), "carries the profile");
    let got = px.get_pixel(0, 0).0;
    assert!(near(got, [108, 108, 108, 255], 1), "{got:?}");
}

/// The images of the layers and merges of a Grayscale and a Duotone file, PSD and PSB, 8 and 16
/// bits, keep the file's gray numbers and carry the gray profile it embeds, and the image of a layer
/// mask carries none. A Grayscale fill is in the file's numbers, a gray one in another model is
/// converted into the profile (sRGB gray 128 is 109 at a gamma of 1.8), and a color, which the
/// profile has no place for, stays sRGB without a profile.
#[test]
fn gray_layers_carry_the_embedded_profile() {
    use super::tests_psdread::{gray_profile, icc_resource, near, tagged_png};
    let icc = gray_profile(&[461]);
    let fill = |title, values: &[(&[u8], f64)]| L { blocks: vec![(*b"SoCo", descriptor(values))], ..layer(title, [0, 0, 0, 0], [0; 4]) };
    let mut plain = layer("Plain", [0, 0, 2, 2], [90, 0, 0, 128]);
    plain.mask = Some(([0, 0, 1, 1], 0, 0, vec![200]));
    let layers = [
        plain,
        layer("Base", [0, 0, 2, 2], [10, 0, 0, 255]),
        L { clipped: true, ..layer("Clipped", [0, 0, 2, 2], [90, 0, 0, 255]) },
        fill("Gray", &[(b"Gry ", 40.0)]),
        fill("Neutral", &[(b"Rd  ", 128.0), (b"Grn ", 128.0), (b"Bl  ", 128.0)]),
        // 8 bits round the channels to 127 and 128.
        fill("Nearly neutral", &[(b"Rd  ", 127.6), (b"Grn ", 127.4), (b"Bl  ", 127.6)]),
        fill("One step apart", &[(b"Rd  ", 128.0), (b"Grn ", 127.0), (b"Bl  ", 128.0)]),
        fill("Color", &[(b"Rd  ", 200.0), (b"Grn ", 40.0), (b"Bl  ", 90.0)]),
    ];
    let want = [
        ("Plain", true, [90, 90, 90, 128]),
        ("Base + Clipped", true, [90, 90, 90, 255]),
        ("Gray", true, [153, 153, 153, 255]),
        ("Neutral", true, [109, 109, 109, 255]),
        ("Nearly neutral", true, [109, 109, 109, 255]),
        ("One step apart", false, [128, 127, 128, 255]),
        ("Color", false, [200, 40, 90, 255]),
    ];
    for (mode, depth, psb) in [(1, 8, false), (1, 16, false), (1, 8, true), (8, 8, false)] {
        let what = format!("mode {mode}, {depth} bits, PSB {psb}");
        let f = file_in(4, 4, &layers, depth, (false, psb), mode, &icc_resource(&icc));
        let check = |d: &vectorcraft_doc::Document, images: &[std::sync::Arc<Node>]| {
            assert_eq!(images.len(), want.len(), "{what}");
            for (n, (title, tagged, color)) in images.iter().zip(want) {
                assert_eq!(name(n), title, "{what}");
                let (stored, px) = tagged_png(cmyk_blob(d, n));
                assert!(stored.as_ref() == tagged.then_some(&icc), "{what}, {title}: the profile");
                let got = px.get_pixel(0, 0).0;
                assert!(near(got, color, 1), "{what}, {title}: {got:?}, not {color:?}");
            }
        };
        let (s, _) = open(&f, json!({}));
        let d = &s.doc().unwrap().doc;
        check(d, &d.layers.iter().map(|l| l.children().unwrap()[0].clone()).collect::<Vec<_>>());
        let mask = d.layers[0].extras().mask.as_deref().expect("a mask");
        let (stored, px) = tagged_png(cmyk_blob(d, &mask.art));
        assert_eq!((stored, px.get_pixel(0, 0).0), (None, [200, 200, 200, 255]), "{what}: the mask");
        let (s, r) = place(&f, json!({"layers": true}));
        check(&s.doc().unwrap().doc, placed(&s, &r.unwrap()).children().unwrap());
    }
}

/// In a gray file with a profile, a merge with a fill in a color is made in sRGB, the grays it is
/// merged with converted from the profile (128 is sRGB gray 146 at a gamma of 1.8), and carries no
/// profile. The converted grays stay neutral even when the profile gives them unequal sRGB
/// channels. A merge with a gray fill, or with a colored one that its opacity hides, keeps the
/// file's numbers and the profile.
#[test]
fn merges_with_a_colored_fill_in_a_gray_file_are_srgb() {
    use super::tests_psdread::{gray_profile, icc_resource, near, tagged_png, tinted_gray_profile};
    use vectorcraft_color::cms::{IccProfile, Intent};
    use vectorcraft_doc::source_icc::{Scratch, rgba_in_srgb};

    let icc = gray_profile(&[461]);
    let tinted = tinted_gray_profile();
    let profile = IccProfile::from_bytes(None, &tinted).unwrap();
    let [r, g, _] = profile.to_srgb(&[128.0 / 255.0], Intent::RelativeColorimetric).unwrap();
    assert!((r - g).abs() > 0.05);
    let mut shown = [[128, 128, 128, 255]];
    rgba_in_srgb(&mut shown, &profile, true, &mut Scratch::default()).unwrap();
    // Clipped to the pixels below it, a fill whose layer mask shows it on the left pixel only.
    let fill = |values: &[(&[u8], f64)], opacity: u8| L {
        blocks: vec![(*b"SoCo", descriptor(values))],
        mask: Some(([0, 0, 1, 1], 0, 0, vec![255])),
        clipped: true,
        opacity,
        ..layer("Fill", [0, 0, 0, 0], [0; 4])
    };
    let red: &[(&[u8], f64)] = &[(b"Rd  ", 200.0), (b"Grn ", 40.0), (b"Bl  ", 90.0)];
    let cases = [
        ("a color", &icc, fill(red, 255), false, [[200, 40, 90, 255], [146, 146, 146, 255]]),
        ("a gray", &icc, fill(&[(b"Gry ", 40.0)], 255), true, [[153, 153, 153, 255], [128, 128, 128, 255]]),
        ("a hidden color", &icc, fill(red, 0), true, [[128, 128, 128, 255]; 2]),
        ("a color with a tinted profile", &tinted, fill(red, 255), false, [[200, 40, 90, 255], shown[0]]),
    ];
    for (what, icc, fill, tagged, want) in cases {
        let layers = [layer("Pixels", [0, 0, 1, 2], [128, 0, 0, 255]), fill];
        let (s, r) = open(&file_in(2, 1, &layers, 8, (false, false), 1, &icc_resource(icc)), json!({}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.layers.len(), 1, "{what}: {r}");
        let (stored, px) = tagged_png(cmyk_blob(d, &d.layers[0].children().unwrap()[0]));
        assert!(stored.as_ref() == tagged.then_some(icc), "{what}: the profile");
        let got = [0, 1].map(|x| px.get_pixel(x, 0).0);
        assert!(near(got[0], want[0], 1) && near(got[1], want[1], 1), "{what}: {got:?}, not {want:?}");
    }
}

/// The layers of a 32-bit RGB file, whose linear colors get sRGB's curve, carry a profile of that
/// curve and the primaries of the one the file embeds. Here those have red and green swapped, so
/// each number shows as the color with the two swapped. A linear 128 / 255 is stored as 188. An RGB
/// fill's color carries the profile too, and a Lab one's is converted into it.
#[test]
fn thirty_two_bit_layers_keep_the_primaries_of_the_profile() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile, tagged_png};
    use vectorcraft_color::cms::{IccProfile, Intent};
    let fill = |title, values: &[(&[u8], f64)]| L { blocks: vec![(*b"SoCo", descriptor(values))], ..layer(title, [0, 0, 0, 0], [0; 4]) };
    let layers = [
        layer("Pixels", [0, 0, 1, 1], [255, 0, 0, 128]),
        layer("Middle", [0, 0, 1, 1], [128, 0, 255, 255]),
        fill("Rgb", &[(b"Rd  ", 200.0), (b"Grn ", 40.0), (b"Bl  ", 90.0)]),
        // L 87.8, a −79.3, b 81.0 is sRGB's green.
        fill("Lab", &[(b"Lmnc", 87.8), (b"A   ", -79.3), (b"B   ", 81.0)]),
    ];
    let f = file_in(1, 1, &layers, 32, (false, false), 3, &icc_resource(&swapped_rgb_profile()));
    let (s, r) = open(&f, json!({}));
    let d = &s.doc().unwrap().doc;
    let want = [
        ("Pixels", [255, 0, 0, 128], [0, 255, 0], 1),
        ("Middle", [188, 0, 255, 255], [0, 188, 255], 1),
        ("Rgb", [200, 40, 90, 255], [40, 200, 90], 1),
        ("Lab", [255, 0, 0, 255], [0, 255, 0], 8),
    ];
    assert_eq!(d.layers.len(), want.len(), "{r}");
    for (l, (title, numbers, [r, g, b], by)) in d.layers.iter().zip(want) {
        let (stored, px) = tagged_png(cmyk_blob(d, &l.children().unwrap()[0]));
        let got = px.get_pixel(0, 0).0;
        assert!(near(got, numbers, by), "{title}: {got:?}, not {numbers:?}");
        let profile = IccProfile::from_bytes(None, &stored.expect("a profile")).unwrap();
        let shown = profile.to_srgb(&[got[0], got[1], got[2]].map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let [sr, sg, sb] = shown.map(|v| (v * 255.0).round() as u8);
        assert!(near([sr, sg, sb, 255], [r, g, b, 255], by), "{title} shows as {shown:?}, not {:?}", [r, g, b]);
    }
}

/// With a profile nothing converts into, a fill in a color other than RGB keeps its sRGB numbers
/// and carries no profile, while an RGB fill and a layer's pixels carry it.
#[test]
fn a_fill_that_cannot_convert_into_the_profile_stays_srgb() {
    use super::tests_psdread::{icc_resource, one_way_rgb_profile, tagged_png};
    let icc = one_way_rgb_profile();
    let fill = |title, block| L { blocks: vec![(*b"SoCo", block)], ..layer(title, [0, 0, 0, 0], [0; 4]) };
    let layers = [
        layer("Pixels", [0, 0, 1, 1], [200, 40, 90, 255]),
        fill("Rgb", descriptor(&[(b"Rd  ", 200.0), (b"Grn ", 40.0), (b"Bl  ", 90.0)])),
        fill("Gray", descriptor(&[(b"Gry ", 50.0)])),
    ];
    let (s, _) = open(&file_in(1, 1, &layers, 8, (false, false), 3, &icc_resource(&icc)), json!({}));
    let d = &s.doc().unwrap().doc;
    let want = [("Pixels", true, [200, 40, 90, 255]), ("Rgb", true, [200, 40, 90, 255]), ("Gray", false, [128, 128, 128, 255])];
    assert_eq!(d.layers.len(), want.len());
    for (l, (title, tagged, color)) in d.layers.iter().zip(want) {
        let (stored, px) = tagged_png(cmyk_blob(d, &l.children().unwrap()[0]));
        assert!(stored.as_deref() == tagged.then_some(&icc[..]), "{title}: the profile");
        assert_eq!(px.get_pixel(0, 0).0, color, "{title}");
    }
}

/// A merge with a fill that can't be converted into the file's profile is made in sRGB and carries
/// no profile, whichever layer the fill is and whether it is clipped, blended, adjusted, a knockout
/// or in a faded group. A merge without such a fill, or with one that is hidden (at 0 opacity, in a
/// group at 0 opacity or whose mask hides the fill, though the mask shows other pixels, or clipped to
/// a layer it doesn't overlap or whose mask hides it), keeps the file's numbers and its profile. The
/// profile shows (128, 40, 90) as lightness 50.2, sRGB gray 119.
#[test]
fn merges_with_a_fill_that_cannot_convert_into_the_profile_are_srgb() {
    use super::tests_psdread::{icc_resource, near, one_way_rgb_profile, tagged_png};
    let icc = one_way_rgb_profile();
    let pixels = || layer("Pixels", [0, 0, 1, 2], [128, 40, 90, 255]);
    // A fill whose layer mask shows it on the left pixel only.
    let fill = |values: &[(&[u8], f64)]| L {
        blocks: vec![(*b"SoCo", descriptor(values))],
        mask: Some(([0, 0, 1, 1], 0, 0, vec![255])),
        ..layer("Fill", [0, 0, 0, 0], [0; 4])
    };
    let gray = || fill(&[(b"Gry ", 50.0)]);
    let red = || fill(&[(b"Rd  ", 200.0), (b"Grn ", 40.0), (b"Bl  ", 90.0)]);
    let invert = || adjustment("Invert", b"nvrt", &[]);
    let (kept, shown, inverted) = ([128, 40, 90, 255], [119, 119, 119, 255], [127, 215, 165, 255]);
    let in_group = |head: L| vec![pixels(), group_end(), gray(), head, invert()];
    // A layer of the right pixel alone, and the fill clipped to it without a mask of its own.
    let offset = || layer("Offset", [0, 1, 1, 2], [10, 0, 0, 255]);
    let whole = || L { clipped: true, mask: None, ..gray() };
    let offset_top = || layer("Top", [0, 1, 1, 2], [128, 40, 90, 255]);
    let masked = |l: L, mask: [u8; 2]| L { mask: Some(([0, 0, 1, 2], 0, 0, mask.to_vec())), ..l };
    // The fill beside that layer in a group that isn't Pass Through, with these mask values.
    let isolated = |mask: Vec<u8>| {
        vec![pixels(), group_end(), gray(), offset(), L { mask: Some(([0, 0, 1, 2], 0, 0, mask)), ..group("Group", b"norm") }, invert()]
    };
    // The right pixel alone, where the fill doesn't show.
    let right = L { alpha: Some(vec![0, 255]), ..pixels() };
    let dodge = L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 2], [10, 0, 0, 255]) };
    let cases = [
        ("clipped", vec![pixels(), L { clipped: true, ..gray() }], false, [[128, 128, 128, 255], shown]),
        ("Linear Dodge", vec![pixels(), L { blend: b"lddg", ..gray() }], false, [[247, 247, 247, 255], shown]),
        ("below", vec![gray(), L { blend: b"lddg", ..pixels() }], false, [[247, 247, 247, 255], shown]),
        ("adjusted", vec![pixels(), gray(), invert()], false, [[127, 127, 127, 255], [136, 136, 136, 255]]),
        ("a knockout", vec![group_end(), pixels(), knockout(gray(), 1, 255), group("Group", b"norm")], false, [[128, 128, 128, 255], shown]),
        (
            "in a faded group",
            vec![pixels(), group_end(), gray(), L { opacity: 128, ..group("Group", b"pass") }, invert()],
            false,
            [[131, 131, 131, 255], [136, 136, 136, 255]],
        ),
        ("an RGB fill", vec![pixels(), L { clipped: true, ..red() }], true, [[200, 40, 90, 255], kept]),
        ("hidden by its opacity", vec![pixels(), L { clipped: true, opacity: 0, ..gray() }], true, [kept, kept]),
        ("beside the merge", vec![pixels(), L { clipped: true, ..red() }, gray()], true, [[200, 40, 90, 255], kept]),
        ("clipped beside its base", vec![right, L { clipped: true, ..gray() }, dodge], true, [[10, 0, 0, 255], [138, 40, 90, 255]]),
        ("in a group at 0 opacity", in_group(L { opacity: 0, ..group("Group", b"pass") }), true, [inverted, inverted]),
        (
            "in a group its mask hides",
            in_group(L { mask: Some(([0, 0, 1, 2], 0, 0, vec![0, 0])), ..group("Group", b"pass") }),
            true,
            [inverted, inverted],
        ),
        (
            "in a group its mask shows",
            in_group(L { mask: Some(([0, 0, 1, 2], 0, 0, vec![255, 0])), ..group("Group", b"pass") }),
            false,
            [[127, 127, 127, 255], [136, 136, 136, 255]],
        ),
        (
            "in a group whose mask hides the fill alone",
            in_group(L { mask: Some(([0, 0, 1, 2], 0, 0, vec![0, 255])), ..group("Group", b"pass") }),
            true,
            [inverted, inverted],
        ),
        ("in an isolated group whose mask hides the fill alone", isolated(vec![0, 255]), true, [inverted, [245, 255, 255, 255]]),
        ("in an isolated group whose mask shows the fill", isolated(vec![255, 0]), false, [[127, 127, 127, 255], [136, 136, 136, 255]]),
        ("clipped to a layer at an offset", vec![pixels(), offset(), whole(), invert()], false, [[136, 136, 136, 255], [127, 127, 127, 255]]),
        (
            "clipped where only its group's mask hides it",
            vec![pixels(), group_end(), offset(), whole(), L { mask: Some(([0, 0, 1, 2], 0, 0, vec![255, 0])), ..group("Group", b"pass") }, invert()],
            true,
            [inverted, inverted],
        ),
        // The mask of the base, or of a kept group, stays apart, so the image holds the fill's own
        // numbers where the mask hides them.
        (
            "clipped where its base's mask hides it",
            vec![masked(pixels(), [0, 255]), L { clipped: true, ..gray() }],
            true,
            [[128, 128, 128, 255], kept],
        ),
        (
            "clipped where its base's mask shows it",
            vec![masked(pixels(), [1, 0]), L { clipped: true, ..gray() }],
            false,
            [[128, 128, 128, 255], shown],
        ),
        (
            "clipped to an adjustment layer whose mask hides it",
            vec![masked(invert(), [0, 255]), L { clipped: true, ..pixels() }, L { clipped: true, ..gray() }],
            true,
            [[128, 128, 128, 255], kept],
        ),
        (
            "the base at 0 fill, under a layer its mask hides and one it shows",
            vec![
                knockout(masked(gray(), [0, 255]), 0, 0),
                L { clipped: true, ..layer("Left", [0, 0, 1, 1], [10, 0, 0, 255]) },
                L { clipped: true, ..offset_top() },
            ],
            true,
            [[10, 0, 0, 255], kept],
        ),
        (
            "in a clipped group where the base's mask hides it",
            vec![masked(pixels(), [0, 255]), group_end(), gray(), offset(), L { clipped: true, ..group("Group", b"norm") }],
            true,
            [[128, 128, 128, 255], [10, 0, 0, 255]],
        ),
        (
            "in a clipping base whose mask hides it",
            vec![group_end(), gray(), offset(), masked(group("Group", b"norm"), [0, 255]), L { clipped: true, ..offset_top() }],
            true,
            [[128, 128, 128, 255], kept],
        ),
        (
            "in a clipping base whose mask shows it",
            vec![group_end(), gray(), offset(), masked(group("Group", b"norm"), [255, 0]), L { clipped: true, ..offset_top() }],
            false,
            [[128, 128, 128, 255], shown],
        ),
        (
            "merged in a kept group whose mask hides it",
            vec![group_end(), pixels(), L { clipped: true, ..gray() }, masked(group("Group", b"norm"), [0, 255])],
            true,
            [[128, 128, 128, 255], kept],
        ),
        (
            "merged in a kept group whose mask shows it",
            vec![group_end(), pixels(), L { clipped: true, ..gray() }, masked(group("Group", b"norm"), [255, 0])],
            false,
            [[128, 128, 128, 255], shown],
        ),
    ];
    for (what, layers, tagged, want) in cases {
        let (s, r) = open(&file_in(2, 1, &layers, 8, (false, false), 3, &icc_resource(&icc)), json!({}));
        let d = &s.doc().unwrap().doc;
        // A group that is kept holds the merge.
        let merged = if name(&d.layers[0]) == "Group" { &d.layers[0].children().unwrap()[0] } else { &d.layers[0] };
        assert!(name(merged).contains(" + "), "{what}: a merged layer: {r}");
        let (stored, px) = tagged_png(cmyk_blob(d, &merged.children().unwrap()[0]));
        assert!(stored.as_deref() == tagged.then_some(&icc[..]), "{what}: the profile");
        assert_eq!(px.dimensions(), (2, 1), "{what}");
        let got = [px.get_pixel(0, 0).0, px.get_pixel(1, 0).0];
        assert!(near(got[0], want[0], 2) && near(got[1], want[1], 2), "{what}: {got:?}, not {want:?}");
    }
}

/// A CMYK layer with transparency converts its inks through the CMYK profile the file embeds, and
/// through the active color settings with a damaged one.
#[test]
fn cmyk_layers_with_transparency_convert_through_the_embedded_profile() {
    use super::tests_psdread::{black_ink_only_profile, icc_resource, near, tagged_png};
    let icc = black_ink_only_profile();
    let mut broken = icc.clone();
    broken[36] = b'x';
    let layers = [
        L { inks: Some([0, 255, 255, 255]), ..layer("Cyan", [0, 0, 1, 1], [0, 0, 0, 128]) },
        L { inks: Some([255, 255, 255, 127]), ..layer("Gray", [0, 0, 1, 1], [0, 0, 0, 128]) },
    ];
    let colors = |icc: &[u8]| {
        let (s, _) = open(&cmyk_file(1, 1, &layers, 8, &icc_resource(icc)), json!({}));
        let d = &s.doc().unwrap().doc;
        [0, 1].map(|i| {
            let (stored, px) = tagged_png(cmyk_blob(d, &d.layers[i].children().unwrap()[0]));
            assert_eq!(stored, None, "the pixels are sRGB");
            px.get_pixel(0, 0).0
        })
    };
    // The profile's cyan prints nothing; black ink at 128 of 255 is L 49.8, sRGB gray 118.
    let [cyan, gray] = colors(&icc);
    assert!(near(cyan, [255, 255, 255, 128], 1) && near(gray, [118, 118, 118, 128], 2), "{cyan:?} {gray:?}");
    let [cyan, _] = colors(&broken);
    assert!(cyan[0] < 128, "cyan in the active settings: {cyan:?}");
}

/// The warnings of PSD file `f` opened and placed, with its layers and as its merged image, under
/// color management policy `policy`.
fn route_warnings(f: &[u8], policy: vectorcraft_color::cms::Policy) -> [(&'static str, Value); 4] {
    use vectorcraft_color::cms::{Cms, ColorSettings, with_active};
    let settings = ColorSettings { rgb_policy: policy, cmyk_policy: policy, ..Default::default() };
    let active = std::sync::Arc::new(Cms::new(&settings).unwrap());
    with_active(active, || {
        let opened = |layers: bool| open(f, json!({"layers": layers})).1["warnings"].clone();
        let placed = |layers: bool| place(f, json!({"layers": layers})).1.unwrap()["warnings"].clone();
        [
            ("opened with layers", opened(true)),
            ("opened merged", opened(false)),
            ("placed with layers", placed(true)),
            ("placed merged", placed(false)),
        ]
    })
}

/// One red layer in a file of mode `mode` and `depth` bits per channel whose resource 1039 is `icc`.
fn profiled_file(mode: u16, depth: u16, icc: &[u8]) -> Vec<u8> {
    let inks = (mode == 4).then_some([0, 255, 255, 255]);
    let layers = [L { inks, ..layer("Layer", [0, 0, 1, 1], [200, 40, 90, 255]) }];
    file_in(1, 1, &layers, depth, (false, false), mode, &super::tests_psdread::icc_resource(icc))
}

/// A profile that can't be used for the file's colors gives one warning, which says why: opened and
/// placed, with the layers and as the merged image, whether the color management policies keep
/// embedded profiles or convert to the working space. The merged images of these files have
/// transparency, so those of the CMYK files come in as RGB.
#[test]
fn an_embedded_profile_that_cannot_be_used_gives_one_warning() {
    use super::tests_psdread::{black_ink_only_profile, gray_profile, one_way_rgb_profile, swapped_rgb_profile};
    use vectorcraft_color::cms::Policy;
    let [rgb, gray, inks] = [swapped_rgb_profile(), gray_profile(&[461]), black_ink_only_profile()];
    let cut = |icc: &[u8]| icc[..icc.len() - 1].to_vec();
    let sized = |icc: &[u8], len: usize| {
        let mut icc = icc.to_vec();
        icc.resize(len, 0);
        icc[..4].copy_from_slice(&(len as u32).to_be_bytes());
        icc
    };
    let not = |colors: &str| format!("it is damaged or isn't a profile of {colors} colors");
    let (limit, large) = ("invalid ICC profile: it takes 10 MB or more", "it is larger than 16 MiB");
    let cases = [
        ("RGB, cut short", (3, 8), cut(&rgb), "RGB", not("RGB")),
        ("RGB, a CMYK profile", (3, 8), inks.clone(), "RGB", not("RGB")),
        ("RGB, 10 MiB", (3, 8), sized(&rgb, 10 << 20), "RGB", limit.into()),
        ("RGB, over 16 MiB", (3, 16), sized(&rgb, (16 << 20) + 1), "RGB", large.into()),
        ("RGB of 32 bits, cut short", (3, 32), cut(&rgb), "RGB", not("RGB")),
        ("RGB of 32 bits, tables alone", (3, 32), one_way_rgb_profile(), "RGB", "it has no usable primaries for 32-bit colors".into()),
        ("Grayscale, an RGB profile", (1, 8), rgb.clone(), "gray", not("gray")),
        ("Duotone, cut short", (8, 16), cut(&gray), "gray", not("gray")),
        ("CMYK, cut short", (4, 8), cut(&inks), "CMYK", not("CMYK")),
        ("CMYK, an RGB profile", (4, 8), rgb.clone(), "CMYK", not("CMYK")),
    ];
    for (what, (mode, depth), icc, colors, why) in cases {
        let want = format!("the profile the file embeds can't be used for its {colors} colors ({why}), so they show as those of a file without one");
        let f = profiled_file(mode, depth, &icc);
        for policy in [Policy::PreserveEmbedded, Policy::Convert] {
            for (route, warnings) in route_warnings(&f, policy) {
                assert_eq!(warnings, json!([want]), "{what}, {route}, {policy:?}");
            }
        }
    }
}

/// A well-formed CMYK profile the color engine can't read stays with the layers that keep their
/// inks and gives one reader warning on every route, including when Convert to Working Space takes
/// in a file with both opaque and transparent ink layers.
#[test]
fn an_unreadable_cmyk_profile_gives_one_warning_for_each_import_route() {
    use vectorcraft_color::cms::{Cms, ColorSettings, Policy, with_active};

    let profile = super::tests_psdread::large_ink_profile();
    let f = profiled_file(4, 8, &profile);
    let why = "invalid ICC profile: it takes 10 MB or more";
    let embedded_note = format!("the profile the file embeds can't be used for its CMYK colors ({why}), so they show as those of a file without one");
    for policy in [Policy::PreserveEmbedded, Policy::Convert] {
        for (route, warnings) in route_warnings(&f, policy) {
            assert_eq!(warnings, json!([embedded_note]), "{route}, {policy:?}");
        }
    }

    let resources = super::tests_psdread::icc_resource(&profile);
    let ink = |alpha| L { inks: Some([0, 255, 255, 255]), ..layer("Cyan", [0, 0, 1, 1], [0, 0, 0, alpha]) };
    let mixed = cmyk_file(1, 1, &[ink(255), ink(128)], 8, &resources);
    let settings = ColorSettings { rgb_policy: Policy::Convert, cmyk_policy: Policy::Convert, ..Default::default() };
    let active = std::sync::Arc::new(Cms::new(&settings).unwrap());
    with_active(active, || {
        let (_, opened) = open(&mixed, json!({"layers": true}));
        let (_, placed) = place(&mixed, json!({"layers": true}));
        assert_eq!(opened["warnings"], json!([embedded_note]), "mixed layers opened with Convert");
        assert_eq!(placed.unwrap()["warnings"], json!([embedded_note]), "mixed layers placed with Convert");
    });
}

/// No warning for a file without a profile, with one that is used, with sRGB, and with one that its
/// colors have no use for: 32-bit grays are linear, and Lab colors need none.
#[test]
fn a_file_whose_profile_is_used_or_not_needed_gives_no_warning() {
    use super::tests_psdread::{gray_profile, swapped_rgb_profile};
    use vectorcraft_color::cms::{self, Policy};
    let built_in = |name: &str| cms::icc_bytes(name).unwrap().to_vec();
    let cases = [
        ("no profile", (3, 8), vec![]),
        ("sRGB", (3, 8), built_in(cms::SRGB)),
        ("sRGB at 32 bits", (3, 32), built_in(cms::SRGB)),
        ("other primaries", (3, 8), swapped_rgb_profile()),
        ("other primaries at 32 bits", (3, 32), swapped_rgb_profile()),
        ("gray", (1, 8), gray_profile(&[461])),
        ("gray at 32 bits", (1, 32), gray_profile(&[461])),
        ("CMYK", (4, 8), built_in(cms::GENERIC_CMYK)),
        ("Lab", (9, 8), swapped_rgb_profile()),
    ];
    for (what, (mode, depth), icc) in cases {
        for (route, warnings) in route_warnings(&profiled_file(mode, depth, &icc), Policy::PreserveEmbedded) {
            assert_eq!(warnings, json!([]), "{what}, {route}");
        }
    }
}

/// A file opened or placed as its merged image because its layers can't be read, or because none has
/// art, gives the warning for its profile once, after the one for the layers.
#[test]
fn the_merged_image_in_place_of_the_layers_gives_the_profile_warning_once() {
    let resources = super::tests_psdread::icc_resource(b"not a profile");
    let profile = "the profile the file embeds can't be used for its RGB colors";
    let mut cut = file_in(4, 4, &[layer("x", [0, 0, 4, 4], [9, 9, 9, 255])], 8, (false, false), 3, &resources);
    // The length of the layer's first channel, 16 pixels after 2 bytes, reaches past the file's end.
    let at = cut.windows(4).position(|w| w == [0, 0, 0, 18]).unwrap();
    cut[at..at + 4].copy_from_slice(&1000u32.to_be_bytes());
    let hidden = L { hidden: true, ..layer("Gone", [0, 0, 2, 2], [9, 9, 9, 255]) };
    let gone = file_in(2, 2, &[hidden], 8, (false, false), 3, &resources);
    let cases = [
        ("opened, layers cut short", open(&cut, json!({})).1, "the layers can't be read"),
        ("placed, layers cut short", place(&cut, json!({"layers": true})).1.unwrap(), "the layers can't be read"),
        ("placed, no layer with art", place(&gone, json!({"layers": true})).1.unwrap(), HIDDEN_1),
    ];
    for (what, r, first) in cases {
        let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(warnings.len(), 2, "{what}: {warnings:?}");
        assert!(warnings[0].starts_with(first) && warnings[1].starts_with(profile), "{what}: {warnings:?}");
        assert!(super::load::is_loss_of("psd", warnings[0]), "{what}: {warnings:?}");
    }
}

/// A CMYK profile that nothing converts into gives one warning when a layer comes in as RGB. When the
/// layers keep their inks, a solid color fill's included, the one warning is that the inks show through
/// the working CMYK profile, though a hidden layer that is left out was drawn as RGB first.
#[test]
fn a_one_way_cmyk_profile_warns_when_a_layer_becomes_rgb() {
    let resources = super::tests_psdread::icc_resource(&super::tests_psdread::one_way_ink_profile());
    let ink = |alpha| L { inks: Some([0, 255, 255, 255]), ..layer("Cyan", [0, 0, 1, 1], [0, 0, 0, alpha]) };
    let color = descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)]);
    let fill = L { blocks: vec![(*b"SoCo", color)], ..layer("Fill", [0, 0, 0, 0], [0; 4]) };
    const SHOWN: &str = "the CMYK profile the image embeds can't be used (unsupported: Untitled Cmyk profile: no usable transform to/from sRGB), so its inks show through the working CMYK profile";
    let (_, r) = open(&cmyk_file(1, 1, &[fill, ink(255)], 8, &resources), json!({}));
    assert_eq!(r["warnings"], json!([SHOWN]), "kept inks");
    let hidden = L { hidden: true, ..knockout(ink(255), 1, 255) };
    let layers = [group_end(), ink(255), hidden, group("Group", b"norm")];
    let (_, r) = open(&cmyk_file(1, 1, &layers, 8, &resources), json!({"hiddenLayers": true}));
    assert_eq!(r["warnings"], json!([HIDDEN_1, SHOWN]), "a hidden knockout left out");
    let (_, r) = open(&cmyk_file(1, 1, &[ink(128), ink(128)], 8, &resources), json!({}));
    assert_eq!(r["warnings"], json!([super::psdread::UNUSABLE_INK_PROFILE]), "transparent layers");
    // Clipped layers warn only when the merge includes ink colors.
    let red = || {
        let color = descriptor(&[(b"redFloat", 1.0), (b"greenFloat", 0.0), (b"blueFloat", 0.0)]);
        L { blocks: vec![(*b"SoCo", color)], ..layer("Red", [0, 0, 0, 0], [0; 4]) }
    };
    let mut clear_ink = ink(255);
    clear_ink.blocks.push((*b"iOpa", vec![0]));
    for (what, below, above, want) in [
        ("RGB fills", red(), red(), json!([])),
        ("ink base", ink(255), red(), json!([super::psdread::UNUSABLE_INK_PROFILE])),
        ("ink base at zero fill", clear_ink, red(), json!([])),
        ("clipped ink at zero opacity", red(), L { opacity: 0, ..ink(255) }, json!([])),
    ] {
        let (s, r) = open(&cmyk_file(1, 1, &[below, L { clipped: true, ..above }], 8, &resources), json!({}));
        assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "{what}: merged");
        assert_eq!(r["warnings"], want, "{what}");
    }
    // An ink layer that knocks out an RGB fill brings its inks into their merge.
    let layers = [group_end(), red(), knockout(ink(255), 1, 128), group("Group", b"norm")];
    let (s, r) = open(&cmyk_file(1, 1, &layers, 8, &resources), json!({}));
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1, "the knockout merged");
    assert_eq!(r["warnings"], json!([super::psdread::UNUSABLE_INK_PROFILE]), "an ink knockout");
    // What is clipped to a gradient fill without pixels shows on the canvas only: inks beside it don't count.
    let mut gradient = layer("Gradient", [0, 0, 0, 0], [0; 4]);
    gradient.blocks.push((*b"GdFl", vec![0; 8]));
    for (left, want) in [(0, 1), (1, 0)] {
        let inks = L { rect: [0, left, 1, left + 1], ..ink(255) };
        let clipped = |l: L| L { clipped: true, ..l };
        // The RGB fill and the inks clipped one by one, and in a group.
        let apart = vec![gradient.clone(), clipped(red()), clipped(inks.clone())];
        let grouped = vec![gradient.clone(), group_end(), red(), inks, clipped(group("Group", b"norm"))];
        for (what, layers) in [("apart", apart), ("grouped", grouped)] {
            let (s, r) = open(&cmyk_file(1, 1, &layers, 8, &resources), json!({}));
            assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "{what}, inks at {left}: merged");
            let warnings = r["warnings"].as_array().unwrap();
            let said = warnings.iter().filter(|w| w.as_str() == Some(super::psdread::UNUSABLE_INK_PROFILE)).count();
            assert_eq!(said, want, "{what}, inks at {left}: {warnings:?}");
        }
    }
}

/// The inks of a merge with an RGB fill don't warn where a knockout above them cleared them, or where
/// the layer mask of their Pass Through group hides them. What clears or hides the fill's pixel leaves
/// the inks, which warn.
#[test]
fn inks_cleared_or_hidden_in_a_merge_give_no_warning_of_a_one_way_profile() {
    let resources = super::tests_psdread::icc_resource(&super::tests_psdread::one_way_ink_profile());
    let ink = |left| L { inks: Some([0, 255, 255, 255]), ..layer("Cyan", [0, left, 1, left + 1], [0, 0, 0, 255]) };
    let color = descriptor(&[(b"redFloat", 1.0), (b"greenFloat", 0.0), (b"blueFloat", 0.0)]);
    let red = L { blocks: vec![(*b"SoCo", color)], ..layer("Red", [0, 0, 0, 0], [0; 4]) };
    let cut = |left| vec![group_end(), red.clone(), ink(1), knockout(ink(left), 1, 0), group("Group", b"norm")];
    let masked = |mask: [u8; 2]| {
        let pass = L { mask: Some(([0, 0, 1, 2], 0, 0, mask.to_vec())), ..group("Pass", b"pass") };
        let clipped = L { clipped: true, ..group("Clipped", b"norm") };
        vec![red.clone(), group_end(), red.clone(), group_end(), ink(1), pass, clipped]
    };
    for (what, layers, want) in
        [("cleared inks", cut(1), 0), ("inks beside the cut", cut(0), 1), ("hidden inks", masked([255, 0]), 0), ("shown inks", masked([0, 255]), 1)]
    {
        let (s, r) = open(&cmyk_file(2, 1, &layers, 8, &resources), json!({}));
        let top = &s.doc().unwrap().doc.layers;
        let merged = if name(&top[0]) == "Group" { top[0].children().unwrap() } else { top };
        assert_eq!(merged.len(), 1, "{what}: merged");
        let warnings = r["warnings"].as_array().unwrap();
        let said = warnings.iter().filter(|w| w.as_str() == Some(super::psdread::UNUSABLE_INK_PROFILE)).count();
        assert_eq!(said, want, "{what}: {warnings:?}");
    }
}

/// A CMYK layer with transparency decodes its transparency once, for the test of whether it is
/// opaque and for its RGBA pixels alike.
#[test]
fn a_transparent_cmyk_layer_decodes_its_transparency_once() {
    let faded = L { inks: Some([191, 127, 63, 223]), ..layer("Faded", [0, 0, 2, 2], [0, 0, 0, 128]) };
    psdlayers::ALPHA_DECODES.set(0);
    let (s, r) = open(&cmyk_file(2, 2, &[faded], 8, &[]), json!({}));
    assert_eq!(psdlayers::ALPHA_DECODES.get(), 1, "{r}");
    let d = &s.doc().unwrap().doc;
    let image = d.layers[0].children().unwrap()[0].clone();
    assert_eq!(pixels_of(&s, &image).1.get_pixel(1, 1).0[3], 128);
}

/// The answer about the profile a layered CMYK file doesn't have stays when the working CMYK space
/// changes before the file opens. Left without a profile, the layers whose inks became RGB are decoded
/// again through the new space. Given one, they show through that one, as its other layers do.
#[test]
fn an_answered_cmyk_file_decodes_its_transparent_layers_through_the_space_it_opens_in() {
    use crate::cmd::colormgmt::ProfileChoice;
    use vectorcraft_color::cms;
    let ink = |name, alpha| L { inks: Some([255, 127, 255, 55]), ..layer(name, [0, 0, 2, 2], [0, 0, 0, alpha]) };
    let f = cmyk_file(2, 2, &[ink("Opaque", 255), ink("Faded", 128)], 8, &[]);
    let under = |cmyk: &str| {
        let settings = cms::ColorSettings { cmyk: cmyk.into(), ask_missing_open: true, ..Default::default() };
        std::sync::Arc::new(cms::Cms::new(&settings).unwrap())
    };
    let faded = |d: &vectorcraft_doc::Document| {
        let layer = d.layers.iter().find(|l| name(l) == "Faded").unwrap();
        let blob = cmyk_blob(d, &layer.children().unwrap()[0]);
        assert!(!blob.is_cmyk(), "transparency isn't kept with inks");
        blob.bytes.clone()
    };
    let opened = |cmyk: &str| {
        let (s, r) = cms::with_active(under(cmyk), || open(&f, json!({})));
        let st = s.doc().unwrap();
        (faded(&st.doc), r["warnings"].clone(), st.is_dirty())
    };
    let (generic, device, coated) = (opened(cms::GENERIC_CMYK), opened(cms::DEVICE_CMYK), opened(cms::FOGRA51_CMYK));
    assert!(generic.0 != device.0 && generic.0 != coated.0 && device.0 != coated.0, "each space gives the inks other colors");
    for (choice, first, last) in [(ProfileChoice::Leave, &generic, &coated), (ProfileChoice::Assign(cms::DEVICE_CMYK.into()), &device, &device)] {
        let mut read = cms::with_active(under(cms::GENERIC_CMYK), || {
            let mut read = read_for_open_asking("layers.psd", &f, None, &json!({}), false, false, true).unwrap();
            assert!(read.ask().is_some(), "{choice:?}: the file has no profile");
            read.answer(choice.clone()).unwrap();
            read.finish_read().unwrap();
            read
        });
        assert!(faded(read.document()) == first.0, "{choice:?}: as answered");
        cms::with_active(under(cms::FOGRA51_CMYK), || {
            read.finish_read().unwrap();
            assert!(!read.read_left(), "{choice:?}: done");
            assert!(faded(read.document()) == last.0, "{choice:?}: after the working space changed");
            // The other answer would put its profile in use for the whole process.
            if choice == ProfileChoice::Leave {
                let mut s = Session::new();
                let r = open_read(&mut s, read).unwrap();
                assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "cmyk", "choice": "leave"}));
                assert_eq!((&r["warnings"], s.doc().unwrap().is_dirty()), (&last.1, last.2), "as opened under the new space");
            }
        });
    }
}

/// A profile that an answer assigns and that is removed before the file opens leaves the layers whose
/// inks became RGB in the colors they were last decoded in, with one warning, and the file opens.
#[test]
fn an_answered_cmyk_file_opens_after_its_assigned_profile_is_removed() {
    use crate::cmd::colormgmt::ProfileChoice;
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::an_answered_cmyk_file_opens_after_its_assigned_profile_is_removed") {
        return;
    }
    const ASSIGNED: &str = "Test CMYK Assigned Then Removed";
    let ink = |name, alpha| L { inks: Some([255, 127, 255, 55]), ..layer(name, [0, 0, 2, 2], [0, 0, 0, alpha]) };
    // The opaque layer keeps its inks, which the profile question is about.
    let f = cmyk_file(2, 2, &[ink("Opaque", 255), ink("Faded", 128)], 8, &[]);
    let pixels = |d: &vectorcraft_doc::Document| {
        let layer = d.layers.iter().find(|l| name(l) == "Faded").unwrap();
        let blob = cmyk_blob(d, &layer.children().unwrap()[0]);
        assert!(!blob.is_cmyk(), "transparency isn't kept with inks");
        blob.bytes.clone()
    };
    let set = |cmyk: &str| cms::set_active(&cms::ColorSettings { cmyk: cmyk.into(), ask_missing_open: true, ..Default::default() }).unwrap();
    // Removed once the layer was decoded through it, or before that.
    for decoded in [true, false] {
        cms::register_icc(&cms::icc_bytes(cms::FOGRA51_CMYK).unwrap(), Some(ASSIGNED.into())).unwrap();
        set(cms::GENERIC_CMYK);
        let mut read = read_for_open_asking("layers.psd", &f, None, &json!({}), false, false, true).unwrap();
        let generic = pixels(read.document());
        assert!(read.ask().is_some(), "the file has no profile");
        read.answer(ProfileChoice::Assign(ASSIGNED.into())).unwrap();
        if decoded {
            read.finish_read().unwrap();
        }
        let last = pixels(read.document());
        assert_eq!(last != generic, decoded, "through the assigned profile once decoded again");
        assert!(cms::unregister_icc(ASSIGNED));
        set(cms::DEVICE_CMYK);
        read.finish_read().unwrap();
        assert!(!read.read_left(), "decoded: {decoded}: it isn't tried again");
        assert!(pixels(read.document()) == last, "decoded: {decoded}: the colors it was last decoded in");
        let r = open_read(&mut Session::new(), read).unwrap();
        assert_eq!(r["warnings"].as_array().unwrap().iter().filter(|w| *w == load::OLD_INK_COLORS).count(), 1, "decoded: {decoded}: {r}");
    }
}

/// The assigned profile can also be removed after the file was decoded again through it and before its
/// answer is applied again: the file goes back to the colors it had, with one warning, and opens.
#[test]
fn an_answered_cmyk_file_opens_when_its_profile_is_removed_as_it_is_decoded_again() {
    use crate::cmd::colormgmt::ProfileChoice;
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::an_answered_cmyk_file_opens_when_its_profile_is_removed_as_it_is_decoded_again") {
        return;
    }
    const ASSIGNED: &str = "Test CMYK Removed While Decoding";
    let ink = |name, alpha| L { inks: Some([255, 127, 255, 55]), ..layer(name, [0, 0, 2, 2], [0, 0, 0, alpha]) };
    let f = cmyk_file(2, 2, &[ink("Opaque", 255), ink("Faded", 128)], 8, &[]);
    let pixels = |d: &vectorcraft_doc::Document| {
        let layer = d.layers.iter().find(|l| name(l) == "Faded").unwrap();
        cmyk_blob(d, &layer.children().unwrap()[0]).bytes.clone()
    };
    cms::register_icc(&cms::icc_bytes(cms::FOGRA51_CMYK).unwrap(), Some(ASSIGNED.into())).unwrap();
    cms::set_active(&cms::ColorSettings { cmyk: cms::GENERIC_CMYK.into(), ask_missing_open: true, ..Default::default() }).unwrap();
    let mut read = read_for_open_asking("layers.psd", &f, None, &json!({}), false, false, true).unwrap();
    let first = pixels(read.document());
    assert!(read.ask().is_some(), "the file has no profile");
    read.answer(ProfileChoice::Assign(ASSIGNED.into())).unwrap();
    load::DECODES.set(0);
    load::AFTER_DECODE_AGAIN.set(Some(|| assert!(cms::unregister_icc(ASSIGNED))));
    read.finish_read().unwrap();
    assert!(load::AFTER_DECODE_AGAIN.take().is_none(), "the profile was removed");
    assert_eq!(load::DECODES.get(), 1, "decoded again once");
    assert!(!read.read_left(), "it isn't tried again");
    assert!(pixels(read.document()) == first, "the colors it had");
    let r = open_read(&mut Session::new(), read).unwrap();
    assert_eq!(r["warnings"].as_array().unwrap().iter().filter(|w| *w == load::OLD_INK_COLORS).count(), 1, "{r}");
    assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "cmyk", "choice": "assign"}), "{r}");
}

/// A file opened with its layers keeps them, in the colors they have and with one warning, when only
/// its merged image can be read as it is decoded again.
#[test]
fn a_layered_file_keeps_its_layers_when_only_its_merged_image_reads_again() {
    use vectorcraft_color::cms;
    let ink = |name, alpha| L { inks: Some([255, 127, 255, 55]), ..layer(name, [0, 0, 2, 2], [0, 0, 0, alpha]) };
    let f = cmyk_file(2, 2, &[ink("Opaque", 255), ink("Faded", 128)], 8, &[]);
    // A name longer than its record: the layers can't be read, and the merged image can.
    let mut damaged = f.clone();
    let at = damaged.windows(6).position(|w| w == b"\x05Faded").unwrap();
    damaged[at] = 0xff;
    let (s, r) = open(&damaged, json!({}));
    assert!(r["warnings"][0].as_str().unwrap().starts_with("the layers can't be read"), "{r}");
    assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "{r}");

    let under = |cmyk: &str| std::sync::Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
    let pixels = |d: &vectorcraft_doc::Document| {
        let layer = d.layers.iter().find(|l| name(l) == "Faded").expect("the layer is kept");
        cmyk_blob(d, &layer.children().unwrap()[0]).bytes.clone()
    };
    let mut read = cms::with_active(under(cms::GENERIC_CMYK), || read_for_open("layers.psd", &f, None, &json!({}), false, false)).unwrap();
    let first = pixels(read.document());
    read.keep_bytes(Some(damaged));
    cms::with_active(under(cms::DEVICE_CMYK), || {
        assert!(read.read_left(), "to decode again");
        read.finish_read().unwrap();
        assert!(!read.read_left(), "it isn't tried again");
        assert_eq!(read.document().layers.len(), 2);
        assert!(pixels(read.document()) == first, "the colors of the first read");
        let r = open_read(&mut Session::new(), read).unwrap();
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| *w == load::OLD_INK_COLORS).count(), 1, "{r}");
        assert!(!warnings.iter().any(|w| w.as_str().unwrap().starts_with("the layers can't be read")), "{r}");
    });
}

/// A file on disk whose inks became RGB is read from there again for other color settings. One that
/// was changed in the meantime keeps the colors it was read in, with a note.
#[test]
fn a_file_on_disk_is_read_again_from_there_for_other_colors() {
    use vectorcraft_color::cms;
    let faded = L { inks: Some([255, 127, 255, 55]), ..layer("Faded", [0, 0, 2, 2], [0, 0, 0, 128]) };
    let f = cmyk_file(2, 2, &[faded, layer("Empty", [0; 4], [0; 4])], 8, &[]);
    let under = |cmyk: &str| std::sync::Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
    let pixels =
        |d: &vectorcraft_doc::Document| cmyk_blob(d, &d.layers.iter().find(|l| name(l) == "Faded").unwrap().children().unwrap()[0]).bytes.clone();
    let expected =
        cms::with_active(under(cms::DEVICE_CMYK), || pixels(read_for_open("layers.psd", &f, None, &json!({}), false, false).unwrap().document()));
    for changed in [false, true] {
        let (_dir, path) = on_disk(&f);
        let file = OpenFile::open(&path).unwrap();
        let from = ReadFrom { path: None, stamp: None };
        let read = || read_open_file_for_open("layers.psd", &file, from, &json!({}), false, false, false);
        let mut read = cms::with_active(under(cms::GENERIC_CMYK), read).unwrap();
        assert!(!file.is_held_whole(), "nor for the second read");
        let first = pixels(read.document());
        assert!(first != expected);
        if changed {
            std::fs::write(&path, b"another file").unwrap();
        }
        cms::with_active(under(cms::DEVICE_CMYK), || {
            assert!(read.read_left(), "to decode again");
            read.finish_read().unwrap();
            assert!(pixels(read.document()) == if changed { first } else { expected.clone() }, "changed: {changed}");
            let r = open_read(&mut Session::new(), read).unwrap();
            let notes = r["warnings"].as_array().unwrap().iter().filter(|w| *w == load::OLD_INK_COLORS).count();
            assert_eq!(notes, usize::from(changed), "{r}");
        });
    }
}

/// A 16-bit CMYK file's opaque layers keep their 16-bit inks, high and low bytes alike.
#[test]
fn sixteen_bit_cmyk_layers_keep_their_inks() {
    let stored = [0xbf12_u16, 0x7f34, 0x3f56, 0xdf78];
    let opaque = L { inks: Some([0; 4]), wide_inks: Some(stored), ..layer("Opaque", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let (s, r) = open(&cmyk_file(2, 2, &[opaque], 16, &[]), json!({}));
    let d = &s.doc().unwrap().doc;
    let blob = cmyk_blob(d, &d.layers[0].children().unwrap()[0]);
    assert!(blob.is_cmyk16(), "{r}");
    assert_eq!(blob.cmyk_icc_profile(), None, "the file has no profile");
    let expected: Vec<u8> = stored.iter().flat_map(|v| (65535 - v).to_ne_bytes()).collect();
    assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), expected);
}

/// VectorCraft's own PSD export opens with the layers it wrote: groups as layers of sublayers,
/// hidden ones hidden, with their opacity and blend mode.
#[test]
fn psd_exports_open_with_their_layers() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 40})).unwrap();
    s.execute("layer.new", &json!({"name": "Blue"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50, "blend": "Multiply"})).unwrap();
    s.execute("layer.new", &json!({"name": "Off"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap();
    let off = s.doc().unwrap().doc.layers.last().unwrap().id;
    s.execute("layer.setProps", &json!({"id": off.0, "visible": false})).unwrap();
    for (options, top) in [
        (json!({"hiddenLayers": true}), vec![("Layer 1", true), ("Blue", true), ("Off", false)]),
        (json!({"maxEditability": true}), vec![("Layer 1", true), ("Blue", true)]),
    ] {
        let r = s.execute("document.export", &merge(json!({"format": "psd"}), options.clone())).unwrap();
        let f = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        let (back, r) = open(&f, json!({"hiddenLayers": true}));
        let d = &back.doc().unwrap().doc;
        let got: Vec<(&str, bool)> = d.layers.iter().map(|l| (name(l), l.visible)).collect();
        assert_eq!(got, top, "{options}: {r}");
        if options["maxEditability"] == true {
            // Each layer a group: its objects become sublayers, the rectangle's opacity and blend mode
            // on its own.
            let blue = d.layers[1].children().unwrap();
            assert_eq!(blue.len(), 1, "{options}");
            assert!(blue[0].blend == BlendMode::Multiply && (blue[0].opacity - 0.5).abs() < 0.01, "{options}");
        }
    }
}

/// Objects with blend modes inside a layer look the same when the export is opened from its layers;
/// one whose blend mode is lost is named once in the reply, whatever the number of artboards.
#[test]
fn a_psd_export_keeps_the_blend_modes_inside_a_layer_or_names_what_it_loses() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let square = |s: &mut Session, color: &str, x: f64, y: f64, side: f64| {
        let r = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": side, "height": side})).unwrap();
        s.execute("paint.setFill", &json!({"color": color, "ids": [r["id"]]})).unwrap();
        r["id"].as_u64().unwrap()
    };
    square(&mut s, "#ff8000", 0.0, 0.0, 40.0);
    s.execute("layer.new", &json!({"name": "Shading"})).unwrap();
    square(&mut s, "#00a0ff", 30.0, 20.0, 15.0);
    square(&mut s, "#c0c0c0", 20.0, 5.0, 30.0);
    s.execute("transparency.set", &json!({"blend": "Multiply"})).unwrap();
    let (a, b) = (square(&mut s, "#406080", 2.0, 2.0, 12.0), square(&mut s, "#ffffff", 20.0, 2.0, 6.0));
    s.execute("transparency.set", &json!({"ids": [a], "blend": "Screen"})).unwrap();
    s.execute("object.group", &json!({"ids": [a, b]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 60})).unwrap();

    let page = craft_geom::Rect::new(0.0, 0.0, 60.0, 40.0);
    let look = |s: &Session| vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, page, 1.0, true).to_straight();
    let r = s.execute("document.export", &json!({"format": "psd"})).unwrap();
    assert_eq!(r["warnings"], json!([]));
    let (back, r) = open(&vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap(), json!({}));
    let (want, got) = (look(&s), look(&back));
    assert_eq!(want.len(), got.len());
    let off = want.iter().zip(&got).filter(|(a, b)| a.abs_diff(**b) > 3).count();
    assert_eq!(off, 0, "the layers draw what the document shows: {r}");

    // Over a background color, which the art doesn't blend with: the squares reach past the orange.
    let r = s.execute("document.export", &json!({"format": "psd", "background": "#3366cc"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let (layered, flat) = (look(&open(&bytes, json!({})).0), look(&open(&bytes, json!({"layers": false})).0));
    let off = layered.iter().zip(&flat).filter(|(a, b)| a.abs_diff(**b) > 3).count();
    assert_eq!((layered.len(), off), (flat.len(), 0), "the layers draw what the merged image shows");

    // A knockout layer stays one pixel layer: named once for two artboards over it, on one line.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let shading = std::sync::Arc::make_mut(&mut doc.layers[1]);
    shading.knockout = vectorcraft_doc::Knockout::On;
    shading.name = Some(format!("Shading\n\u{2028}{}", "x".repeat(40)));
    let board = doc.artboards[0].clone();
    doc.artboards.push(board);
    let r = s.execute("document.export", &json!({"format": "psd", "useArtboards": true})).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 2);
    let name = format!("Shading  {}…", "x".repeat(31));
    assert_eq!(r["warnings"], json!([format!("blend modes were lost in the PSD layers: art in “{name}” no longer blends with the layers below it")]));
    let r = s.execute("document.export", &json!({"format": "psd", "layers": false})).unwrap();
    assert_eq!(r["warnings"], json!([]), "one flat image keeps the look");
}

#[test]
fn files_without_layers_or_with_damaged_layers_open_as_their_merged_image() {
    // No layer records: the merged image, without a warning.
    let flat = {
        let mut f = file(2, 2, &[layer("x", [0, 0, 2, 2], [9, 9, 9, 255])], 8, false, false);
        // The layer and mask section emptied: 4 length bytes of 0, after the header and two
        // empty sections.
        let at = 26 + 8;
        let len = u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) as usize;
        f.splice(at..at + 4 + len, 0u32.to_be_bytes());
        f
    };
    let (_, r) = open(&flat, json!({}));
    assert_eq!(r["warnings"], json!([]), "{r}");
    // Layer info of just the count (negative: the merged image has transparency) has no layers.
    let count_only = {
        let mut f = flat.clone();
        let at = 26 + 8;
        f.splice(at..at + 4, [&10u32.to_be_bytes()[..], &2u32.to_be_bytes(), &(-1i16).to_be_bytes(), &[0, 0, 0, 0]].concat());
        f
    };
    let (s, r) = open(&count_only, json!({}));
    assert_eq!((&r["warnings"], s.doc().unwrap().doc.layers[0].children().map(Vec::len)), (&json!([]), Some(1)), "{r}");
    // A channel cut short: the merged image, with a warning.
    let mut cut = file(4, 4, &[layer("x", [0, 0, 4, 4], [9, 9, 9, 255])], 8, false, false);
    let at = cut.windows(4).position(|w| w == [0, 0, 0, 18]).unwrap();
    cut[at..at + 4].copy_from_slice(&1000u32.to_be_bytes());
    let (s, r) = open(&cut, json!({}));
    assert!(r["warnings"][0].as_str().unwrap().starts_with("the layers can't be read"), "{r}");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().map(Vec::len), Some(1));
    // Groups nested past the limit.
    let mut deep: Vec<L> = (0..=psdlayers::MAX_DEPTH).map(|_| group_end()).collect();
    deep.push(layer("x", [0, 0, 1, 1], [0, 0, 0, 255]));
    let (_, r) = open(&file(2, 2, &deep, 8, false, false), json!({}));
    assert!(r["warnings"][0].as_str().unwrap().contains("nested too deeply"), "{r}");
    // Groups within the limit but deeper than a document may nest: the deepest merge into the
    // group around them, with the warning.
    let mut deep: Vec<L> = (0..40).map(|_| group_end()).collect();
    deep.push(layer("x", [0, 0, 1, 1], [0, 0, 0, 255]));
    deep.extend((0..40).map(|_| group("g", b"norm")));
    let (s, r) = open(&file(2, 2, &deep, 8, false, false), json!({}));
    assert_eq!(r["warnings"], json!([vectorcraft_doc::depth::merged_note()]), "{r}");
    fn depth(n: &Node) -> usize {
        1 + n.children().map_or(0, |c| c.iter().map(|c| depth(c)).max().unwrap_or(0))
    }
    assert!(s.doc().unwrap().doc.layers.iter().map(|l| depth(l)).max().unwrap() <= vectorcraft_doc::MAX_DEPTH);
}

/// A record whose layer mask or name is cut short opens the merged image with a warning, rather
/// than a layer without its mask or name.
#[test]
fn records_with_a_damaged_mask_or_name_open_as_the_merged_image() {
    let good = file(4, 4, &[layer("x", [0, 0, 4, 4], [9, 9, 9, 255])], 8, false, false);
    // The record's extra data: an empty mask section, empty blending ranges, then the name.
    let at = good.windows(10).position(|w| w == [0, 0, 0, 0, 0, 0, 0, 0, 1, b'x']).unwrap();
    // A mask section of 4 bytes, too short for a mask's place, default color and flags.
    let mut short_mask = good.clone();
    short_mask[at + 3] = 4;
    // A name longer than the record's extra data.
    let mut long_name = good.clone();
    long_name[at + 8] = 0xff;
    for f in [short_mask, long_name] {
        let (s, r) = open(&f, json!({}));
        assert!(r["warnings"][0].as_str().unwrap().starts_with("the layers can't be read"), "{r}");
        assert_eq!(s.doc().unwrap().doc.layers[0].children().map(Vec::len), Some(1), "{r}");
    }
}

/// A layer in a mode VectorCraft lacks above a pass-through group merges with the group's layers
/// blending onto what is below the group, as they do without the merge.
#[test]
fn merges_keep_pass_through_groups_blending_with_what_is_below() {
    let layers = [
        layer("Bottom", [0, 0, 2, 2], [100, 200, 50, 255]),
        group_end(),
        L { blend: b"mul ", ..layer("Multiply", [0, 0, 2, 2], [128, 128, 128, 255]) },
        group("Pass", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [0, 0, 0, 255]) },
    ];
    let (s, r) = open(&file(2, 2, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    let names: Vec<&str> = d.layers.iter().map(|l| name(l)).collect();
    assert_eq!(names, ["Bottom + Pass + Dodge"], "{r}");
    // 100, 200 and 50 times 128/255.
    assert_eq!(image_of(&s, &d.layers[0]).1.get_pixel(1, 1).0, [50, 100, 25, 255]);
    // At half opacity, or with a layer mask, the group's layers still blend with what is below
    // it, and the result fades back toward it: halfway from (100, 200, 50) to (50, 100, 25).
    let mut masked = group("Pass", b"pass");
    masked.mask = Some(([0, 0, 2, 2], 0, 0, vec![128, 128, 128, 128]));
    for top in [L { opacity: 128, ..group("Pass", b"pass") }, masked] {
        let mut layers = layers.clone();
        layers[3] = top;
        let (s, r) = open(&file(2, 2, &layers, 8, false, false), json!({}));
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom + Pass + Dodge"], "{r}");
        let px = image_of(&s, &d.layers[0]).1.get_pixel(1, 1).0;
        // test-lint: allow all-unguarded a pixel is a `[u8; 4]`, never empty
        assert!(px.iter().zip([75, 150, 38, 255]).all(|(&a, b)| a.abs_diff(b) <= 1), "{px:?}");
    }
}

/// `file.place` of `f` with `p` into a new 100 × 100 pt document, centred on (50, 50).
fn place(f: &[u8], p: Value) -> (Session, crate::cmd::Result<Value>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let r = s.execute("file.place", &merge(json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(f), "at": [50, 50]}), p));
    (s, r)
}

/// The layers of a CMYK file whose inks became RGB, placed as objects, have the pixels of a place under
/// the CMYK space in force when they are placed, also when the file was read under another. An opaque
/// layer keeps its inks. When a second read gives the merged image instead of the layers, the layers of
/// the first one are placed in the colors they have, and the reply says so once.
#[test]
fn placed_layers_whose_inks_became_rgb_take_the_cmyk_space_in_force() {
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::placed_layers_whose_inks_became_rgb_take_the_cmyk_space_in_force") {
        return;
    }
    let ink = |name, alpha| L { inks: Some([255, 127, 255, 55]), ..layer(name, [0, 0, 2, 2], [0, 0, 0, alpha]) };
    let f = cmyk_file(2, 2, &[ink("Opaque", 255), ink("Faded", 128)], 8, &[]);
    let use_cmyk = |cmyk: &str| cms::set_active(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap();
    let images = |s: &Session, r: &Value| {
        let group = placed(s, r);
        let layers: Vec<_> = group.children().unwrap().iter().map(|l| cmyk_blob(&s.doc().unwrap().doc, l).clone()).collect();
        assert_eq!(layers.iter().map(vectorcraft_doc::ImageBlob::is_cmyk).collect::<Vec<_>>(), [true, false], "{r}");
        layers.into_iter().map(|blob| blob.bytes.to_vec()).collect::<Vec<_>>()
    };
    let at_once = |cmyk: &str| {
        use_cmyk(cmyk);
        let (s, r) = place(&f, json!({"layers": true}));
        images(&s, &r.unwrap())
    };
    let (generic, device) = (at_once(cms::GENERIC_CMYK), at_once(cms::DEVICE_CMYK));
    assert!(generic[0] == device[0] && generic[1] != device[1], "the spaces give the faded layer other colors");

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let p = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "at": [50, 50], "layers": true});
    use_cmyk(cms::GENERIC_CMYK);
    let read = s.prepare_place(&p).unwrap().read().unwrap();
    use_cmyk(cms::DEVICE_CMYK);
    let r = s.place_read(read).unwrap();
    assert!(images(&s, &r) == device, "decoded again");

    let merged = cmyk_file(2, 2, &[], 8, &[]);
    let (s, r) = place(&merged, json!({"layers": true}));
    assert!(matches!(placed(&s, &r.unwrap()).kind, NodeKind::Image(_)), "a file without layers gives its merged image");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    use_cmyk(cms::GENERIC_CMYK);
    let job = s.prepare_place(&json!({"path": "layers.psd", "at": [50, 50], "layers": true})).unwrap();
    // The file has other bytes once it was read.
    let read = job.with_bytes(share_file(f)).read().unwrap().with_file_now(merged);
    use_cmyk(cms::DEVICE_CMYK);
    let r = s.place_read(read).unwrap();
    assert!(images(&s, &r) == generic, "the layers of the first read");
    let kept = r["warnings"].as_array().unwrap().iter().filter(|w| *w == load::OLD_INK_COLORS).count();
    assert_eq!(kept, 1, "{r}");
}

/// The one object `file.place` placed.
fn placed(s: &Session, r: &Value) -> Node {
    let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

#[test]
fn placing_layers_reports_a_cut_in_the_merged_image() {
    let file = file(2, 2, &[layer("Red", [0, 0, 2, 2], [255, 0, 0, 255])], 8, false, false);
    for (bytes, warnings) in [(file.as_slice(), json!([])), (&file[..file.len() - 1], json!([super::psdread::MERGED_CUT_SHORT]))] {
        let (s, result) = place(bytes, json!({"layers": true}));
        let reply = result.unwrap();
        assert_eq!(reply["warnings"], warnings);
        let group = placed(&s, &reply);
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        let children = group.children().unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(pixels_of(&s, &children[0]).1.get_pixel(1, 1).0, [255, 0, 0, 255]);
    }
}

#[test]
fn placing_with_layers_embeds_the_layers_as_one_group() {
    let f = file(8, 8, &stack(), 8, false, false);
    let (mut s, r) = place(&f, json!({"layers": true}));
    let r = r.unwrap();
    assert_eq!((&r["format"], &r["linked"], &r["warnings"]), (&json!("psd"), &json!(false), &json!([HIDDEN_1])), "{r}");
    let g = placed(&s, &r);
    assert!(matches!(g.kind, NodeKind::Group { clip: false, .. }), "one group, unclipped: its layers lie on the canvas");
    assert_eq!(name(&g), "layers.psd");
    let kids = g.children().unwrap();
    assert_eq!(kids.iter().map(|c| name(c)).collect::<Vec<_>>(), ["Bottom", "Folder", "Screens", "Faded"], "bottom first");
    // A layer is its image, where the merged image would put it: the 8 pt canvas centred on (50, 50).
    let ((x, y), px) = pixels_of(&s, &kids[0]);
    assert_eq!(((x, y), px.dimensions(), px.get_pixel(3, 3).0), ((46.0, 46.0), (8, 8), [255, 0, 0, 255]));
    // A group is a group of its layers; a pass-through group isn't isolated, another mode's is.
    let folder = &kids[1];
    assert!(matches!(folder.kind, NodeKind::Group { .. }) && !folder.isolate && folder.blend == BlendMode::Normal);
    let inner = folder.children().unwrap();
    assert_eq!(inner.iter().map(|c| name(c)).collect::<Vec<_>>(), ["Inner A"], "the hidden layer is left out");
    assert!(matches!(inner[0].kind, NodeKind::Image(_)) && inner[0].blend == BlendMode::Multiply && (inner[0].opacity - 128.0 / 255.0).abs() < 1e-6);
    let screens = &kids[2];
    assert!(screens.isolate && screens.blend == BlendMode::Screen);
    let ((x, y), px) = pixels_of(&s, &screens.children().unwrap()[0]);
    assert_eq!(((x, y), px.get_pixel(0, 0).0), ((48.0, 48.0), [10, 20, 30, 128]));
    assert!((kids[3].opacity - 102.0 / 255.0).abs() < 1e-6, "fill opacity: {}", kids[3].opacity);
    // One undo step.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers.len(), 1);
    assert!(s.doc().unwrap().doc.layers.iter().all(|l| l.children().is_none_or(Vec::is_empty)));
    // Hidden layers come in hidden when asked for.
    let (s, r) = place(&f, json!({"layers": true, "hiddenLayers": true}));
    let r = r.unwrap();
    assert_eq!(r["warnings"], json!([]), "{r}");
    let g = placed(&s, &r);
    let inner: Vec<(&str, bool)> = g.children().unwrap()[1].children().unwrap().iter().map(|c| (name(c), c.visible)).collect();
    assert_eq!(inner, [("Inner A", true), ("Inner B", false)]);
    // Without `layers`, the merged image, in the same box.
    let (s, r) = place(&f, json!({}));
    let r = r.unwrap();
    let flat = placed(&s, &r);
    let ((x, y), px) = pixels_of(&s, &flat);
    assert_eq!(((x, y), px.dimensions(), px.get_pixel(0, 0).0), ((46.0, 46.0), (8, 8), [128, 128, 128, 255]), "{r}");
}

#[test]
fn placed_layers_keep_their_masks_and_are_clipped_to_the_canvas() {
    let mut masked = layer("Masked", [0, 0, 8, 8], [255, 255, 255, 255]);
    masked.mask = Some(([2, 2, 4, 4], 0, 0, vec![255, 128, 0, 255]));
    let (s, r) = place(&file(8, 8, &[masked], 8, false, false), json!({"layers": true}));
    let g = placed(&s, &r.unwrap());
    let kids = g.children().unwrap();
    assert!(matches!(kids[0].kind, NodeKind::Image(_)), "the layer is its image");
    let m = kids[0].extras().mask.as_deref().expect("the layer mask as the image's opacity mask");
    let ((x, y), px) = pixels_of(&s, &m.art);
    assert_eq!(((x, y), px.dimensions(), m.clip), ((48.0, 48.0), (2, 2), true), "the mask moves with its layer");
    // A layer that reaches past the canvas: the group is clipped to the canvas, as the merged
    // image shows only the canvas.
    let over = layer("Over", [-2, -2, 6, 6], [0, 255, 0, 255]);
    let (s, r) = place(&file(8, 8, &[layer("Bottom", [0, 0, 8, 8], [255, 0, 0, 255]), over], 8, false, false), json!({"layers": true}));
    let r = r.unwrap();
    let g = placed(&s, &r);
    assert!(matches!(g.kind, NodeKind::Group { clip: true, .. }), "{r}");
    let kids = g.children().unwrap();
    let b = kids[2].geometric_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
    assert!(matches!(kids[2].kind, NodeKind::Path { clipping: true, .. }));
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (46.0, 46.0, 54.0, 54.0), "the clipping path is the canvas");
    assert_eq!(kids[..2].iter().map(|c| name(c)).collect::<Vec<_>>(), ["Bottom", "Over"]);
    assert_eq!(pixels_of(&s, &kids[1]).0, (44.0, 44.0));
    // A hidden layer that reaches past the canvas clips the group too, so showing it later draws
    // only the canvas. Left out, it doesn't.
    let mut hidden = layer("Hidden", [-2, -2, 6, 6], [0, 255, 0, 255]);
    hidden.hidden = true;
    let f = file(8, 8, &[layer("Bottom", [0, 0, 8, 8], [255, 0, 0, 255]), hidden], 8, false, false);
    let (s, r) = place(&f, json!({"layers": true, "hiddenLayers": true}));
    let r = r.unwrap();
    let g = placed(&s, &r);
    assert!(matches!(g.kind, NodeKind::Group { clip: true, .. }), "{r}");
    assert_eq!(g.children().unwrap()[..2].iter().map(|c| (name(c), c.visible)).collect::<Vec<_>>(), [("Bottom", true), ("Hidden", false)]);
    let (s, r) = place(&f, json!({"layers": true}));
    assert!(matches!(placed(&s, &r.unwrap()).kind, NodeKind::Group { clip: false, .. }));
}

#[test]
fn placing_with_layers_never_links_and_refuses_values_it_cant_use() {
    let f = file(8, 8, &stack(), 8, false, false);
    let dir = std::env::temp_dir().join(format!("vc-psd-place-layers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("layers.psd");
    std::fs::write(&path, &f).unwrap();
    let from_path = |p: Value| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let r = s.execute("file.place", &merge(json!({"path": path.to_str().unwrap()}), p));
        (s, r)
    };
    // From a path, `layers` embeds: `link` is then false unless given, and `link: true` is refused.
    let (s, r) = from_path(json!({"layers": true}));
    let r = r.unwrap();
    assert_eq!(r["linked"], json!(false), "{r}");
    assert!(matches!(placed(&s, &r).kind, NodeKind::Group { .. }));
    let (s, r) = from_path(json!({"layers": true, "link": true}));
    assert!(r.unwrap_err().to_string().contains("a linked PSD file is placed as its flat image"));
    assert_eq!(s.doc().unwrap().doc.layers.len(), 1);
    assert!(s.doc().unwrap().doc.layers.iter().all(|l| l.children().is_none_or(Vec::is_empty)), "nothing is placed");
    // Without `layers` the file is linked as before.
    let (s, r) = from_path(json!({}));
    let r = r.unwrap();
    assert_eq!(r["linked"], json!(true), "{r}");
    assert!(matches!(placed(&s, &r).kind, NodeKind::Image(_)));
    // A file without layers is embedded as its merged image, without a warning.
    let flat = {
        let mut f = file(2, 2, &[layer("x", [0, 0, 2, 2], [9, 9, 9, 255])], 8, false, false);
        let at = 26 + 8;
        let len = u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) as usize;
        f.splice(at..at + 4 + len, 0u32.to_be_bytes());
        f
    };
    std::fs::write(&path, &flat).unwrap();
    let (s, r) = from_path(json!({"layers": true}));
    let r = r.unwrap();
    assert_eq!((&r["linked"], &r["warnings"]), (&json!(false), &json!([])), "{r}");
    assert!(matches!(placed(&s, &r).kind, NodeKind::Image(_)));
    // Layers that are all left out: the merged image, with the importer's warnings.
    let mut gone = layer("Gone", [0, 0, 2, 2], [9, 9, 9, 255]);
    gone.hidden = true;
    let (s, r) = place(&file(2, 2, &[gone], 8, false, false), json!({"layers": true}));
    let r = r.unwrap();
    assert_eq!((&r["linked"], r["warnings"].as_array().map(Vec::len)), (&json!(false), Some(1)), "{r}");
    assert!(matches!(placed(&s, &r).kind, NodeKind::Image(_)));
    // Layers that can't be read: the merged image, with a warning.
    let mut cut = file(4, 4, &[layer("x", [0, 0, 4, 4], [9, 9, 9, 255])], 8, false, false);
    let at = cut.windows(4).position(|w| w == [0, 0, 0, 18]).unwrap();
    cut[at..at + 4].copy_from_slice(&1000u32.to_be_bytes());
    let (s, r) = place(&cut, json!({"layers": true}));
    let r = r.unwrap();
    assert!(r["warnings"][0].as_str().unwrap().starts_with("the layers can't be read"), "{r}");
    assert!(matches!(placed(&s, &r).kind, NodeKind::Image(_)));
    // Values the command can't use are errors, and nothing is placed.
    for (p, why) in [
        (json!({"hiddenLayers": true}), "hiddenLayers applies to a PSD file placed with layers: true"),
        (json!({"layers": true, "link": true}), "a linked PSD file is placed as its flat image"),
        (json!({"layers": "yes"}), "layers must be true or false"),
        (json!({"layers": true, "hiddenLayers": 1}), "hiddenLayers must be true or false"),
    ] {
        let (s, r) = place(&f, p.clone());
        assert!(r.unwrap_err().to_string().contains(why), "{p}");
        assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "{p}");
        assert!(s.doc().unwrap().doc.layers.iter().all(|l| l.children().is_none_or(Vec::is_empty)), "{p}");
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let q = s.execute("file.place.queue", &json!({"paths": [path.to_str().unwrap()], "layers": "yes"}));
    assert!(q.unwrap_err().to_string().contains("`layers` must be true or false"));
    std::fs::remove_dir_all(&dir).ok();
}

/// The names and visibility of the opened document's layers, and where the first one's image is.
fn comp_state(s: &Session) -> (Vec<(String, bool)>, (f64, f64)) {
    let d = &s.doc().unwrap().doc;
    let layers = d.layers.iter().map(|l| (name(l).to_string(), l.visible)).collect();
    (layers, image_of(s, &d.layers[0]).0)
}

#[test]
fn a_layer_comp_in_a_spot_psd_uses_its_editable_layers_and_warns() {
    let solo = with_comps(layer("Editable", [0, 0, 2, 2], [9, 9, 9, 255]), vec![comp_setting(&[1], vec![("enab", D::Bool(true))])]);
    let mut resources = comps_resource(&[(1, "Proof", "", 1)]);
    let mut display = 1u32.to_be_bytes().to_vec();
    display.extend([0, 0, 0, 0, 0, 0, 255, 255, 0, 0, 0, 100, 2]);
    for (id, data) in [(1077u16, display.as_slice()), (1006, b"\x09PressBlue".as_slice())] {
        resources.extend(b"8BIM");
        resources.extend(id.to_be_bytes());
        resources.extend([0; 2]);
        resources.extend((data.len() as u32).to_be_bytes());
        resources.extend(data);
        resources.resize(resources.len().next_multiple_of(2), 0);
    }
    let mut f = file_in(2, 2, &[solo], 8, (false, false), 3, &resources);
    let count = 42 + resources.len();
    f[count..count + 2].copy_from_slice(&1i16.to_be_bytes());
    for command in ["document.open", "file.place"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        let data = vectorcraft_format::base64_encode(&f);
        let merged = s.execute(command, &json!({"name":"spot.psd", "dataBase64":data, "layers":true})).unwrap();
        assert!(merged["warnings"].as_array().unwrap().iter().any(|w| w == super::PSD_KEEP_SPOTS), "{command}: {merged}");
        assert!(s.doc().unwrap().doc.swatch("PressBlue").unwrap().spot, "{command}");
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        let editable = s.execute(command, &json!({"name":"spot.psd", "dataBase64":data, "layers":true, "layerComp":"Proof"})).unwrap();
        assert!(
            editable["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("selected layer comp")),
            "{command}: {editable}"
        );
        let d = &s.doc().unwrap().doc;
        assert!(d.swatch("PressBlue").is_none(), "{command}");
        let mut found = false;
        d.walk(|node| found |= name(node) == "Editable");
        assert!(found, "{command}: the editable comp layer is present");
    }
}

#[test]
fn a_layer_comp_sets_the_layers_visibility_position_and_appearance() {
    let f = comps_file();
    let shown = || vec![("One".to_string(), true), ("Two".to_string(), true)];
    // Without layerComp, the layers as the file stores them.
    let (s, _) = open(&f, json!({}));
    assert_eq!(comp_state(&s), (shown(), (0.0, 0.0)));
    // A comp that records visibility hides Two, and doesn't apply the move it doesn't record.
    let (s, r) = open(&f, json!({"layerComp": "Hide Two"}));
    assert_eq!(comp_state(&s), (vec![("One".to_string(), true)], (0.0, 0.0)), "{r}");
    assert_eq!(r["warnings"], json!([HIDDEN_1]));
    let (s, _) = open(&f, json!({"layerComp": "Hide Two", "hiddenLayers": true}));
    assert_eq!(comp_state(&s).0, [("One".to_string(), true), ("Two".to_string(), false)]);
    // One that records position moves One; chosen by its id too.
    for comp in [json!("Move One"), json!(2)] {
        let (s, r) = open(&f, json!({ "layerComp": comp }));
        assert_eq!(comp_state(&s), (shown(), (10.0, 2.0)), "{r}");
    }
    // One that records appearance sets One's opacity (times its fill) and blend mode, not its place.
    let (s, _) = open(&f, json!({"layerComp": 3}));
    let one = &s.doc().unwrap().doc.layers[0];
    assert!((one.opacity - 0.125).abs() < 1e-6 && one.blend == BlendMode::Multiply, "{} {:?}", one.opacity, one.blend);
    assert_eq!(comp_state(&s), (shown(), (0.0, 0.0)));
    // Placed with its layers, as a comp too.
    let (s, r) = place(&f, json!({"layers": true, "layerComp": "Hide Two"}));
    let g = placed(&s, &r.unwrap());
    let names: Vec<&str> = g.children().unwrap().iter().map(|c| name(c)).collect();
    assert_eq!(names, ["One"]);
}

#[test]
fn a_layer_comp_moves_the_group_mask_and_leaves_its_child_in_place() {
    let mut folder = group("Folder", b"norm");
    folder.mask = Some(([0, 0, 1, 1], 255, 0, vec![0]));
    let setting = comp_setting(&[1], vec![("Ofst", D::Obj(vec![("Hrzn", D::Long(3)), ("Vrtc", D::Long(2))]))]);
    let layers = [group_end(), layer("Child", [1, 2, 6, 7], [255, 0, 0, 255]), with_comps(folder, vec![setting])];
    let f = file_in(8, 8, &layers, 8, (false, false), 3, &comps_resource(&[(1, "Move group", "", 2)]));
    let positions = |s: &Session| {
        let folder = &s.doc().unwrap().doc.layers[0];
        let child = &folder.children().unwrap()[0];
        let mask = folder.extras().mask.as_deref().unwrap();
        (image_of(s, child).0, pixels_of(s, &mask.art).0)
    };
    let (original, _) = open(&f, json!({}));
    let (moved, _) = open(&f, json!({"layerComp": 1}));
    let (child, (x, y)) = positions(&original);
    assert_eq!(positions(&moved), (child, (x + 3.0, y + 2.0)));
}

#[test]
fn a_layer_comp_overrides_the_stored_knockout() {
    let resources = comps_resource(&[(1, "Change knockout", "", 4)]);
    let cases = [(1, "none", &["Lower", "Cut"][..]), (0, "shallow", &["Lower + Cut"][..]), (1, "deep", &["Lower", "Cut"][..])];
    for (stored, recorded, expected) in cases {
        let options = D::Obj(vec![("knockout", D::Enum("knockout", recorded))]);
        let setting = comp_setting(&[1], vec![("blendOptions", options)]);
        let cut = knockout(layer("Cut", [0, 0, 2, 2], [0, 0, 255, 255]), stored, 255);
        let layers = knockout_stack(b"norm", with_comps(cut, vec![setting]));
        let f = file_in(4, 4, &layers, 8, (false, false), 3, &resources);
        let (s, r) = open(&f, json!({"layerComp": 1}));
        assert_eq!(knockout_names(&s).1, expected, "{recorded}");
        let warnings = if recorded == "deep" { json!(["the knockout of 1 layer wasn't applied"]) } else { json!([]) };
        assert_eq!(r["warnings"], warnings, "{recorded}");
    }
}

#[test]
fn layer_comps_that_cant_apply_are_refused() {
    let f = comps_file();
    let b64 = vectorcraft_format::base64_encode(&f);
    let refused = |p: Value| {
        let e = Session::new().execute("document.open", &merge(json!({"name": "layers.psd", "dataBase64": b64}), p.clone()));
        e.expect_err(&p.to_string()).to_string()
    };
    assert!(refused(json!({"layerComp": "Nowhere"})).contains("no layer comp named `Nowhere`"));
    assert!(refused(json!({"layerComp": 9})).contains("no layer comp with id 9"));
    assert!(refused(json!({"layerComp": ""})).contains("layerComp must be"));
    assert!(refused(json!({"layerComp": 1.5})).contains("layerComp must be"));
    assert!(refused(json!({"layerComp": "Hide Two", "layers": false})).contains("opened with its layers"));
    // A file without comps lists none.
    let plain = vectorcraft_format::base64_encode(&file(4, 4, &[layer("x", [0, 0, 2, 2], [9, 9, 9, 255])], 8, false, false));
    let e = Session::new().execute("document.open", &json!({"name": "a.psd", "dataBase64": plain, "layerComp": "Hide Two"}));
    assert!(e.unwrap_err().to_string().contains("no layer comp named"));
    // Another format.
    let svg = vectorcraft_format::base64_encode(br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"/>"#);
    let e = Session::new().execute("document.open", &json!({"name": "a.svg", "dataBase64": svg, "layerComp": 1}));
    assert!(e.unwrap_err().to_string().contains("applies to a PSD or PSB file"));
    let txt = vectorcraft_format::base64_encode(b"Some words");
    let e = Session::new().execute("document.open", &json!({"name": "a.txt", "dataBase64": txt, "layerComp": 1}));
    assert!(e.unwrap_err().to_string().contains("applies to a PSD or PSB file"));
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let e = s.execute("file.place", &json!({"name": "a.txt", "dataBase64": txt, "layerComp": 1}));
    assert!(e.unwrap_err().to_string().contains("placed with layers: true"));
    // Placed without layers.
    let (_, r) = place(&f, json!({"layerComp": 1}));
    assert!(r.unwrap_err().to_string().contains("placed with layers: true"));
    let (_, r) = place(&f, json!({"layers": true, "layerComp": "Nowhere"}));
    assert!(r.unwrap_err().to_string().contains("no layer comp named"));
    // The place cursor's files each come in as they store their layers.
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let q = s.execute("file.place.queue", &json!({"files": [{"name": "a.psd", "dataBase64": b64}], "layers": true, "layerComp": 1}));
    assert!(q.unwrap_err().to_string().contains("give it to file.place"));
}

/// A comp that shows no layer can't be placed. A layer with unreadable settings for the selected
/// comp comes in as the file stores it, with a warning.
#[test]
fn layer_comps_that_show_nothing_or_cant_be_read_are_said() {
    let off = with_comps(layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]), vec![comp_setting(&[1], vec![("enab", D::Bool(false))])]);
    let f = file_in(4, 4, &[off], 8, (false, false), 3, &comps_resource(&[(1, "Off", "", 1)]));
    let (_, r) = place(&f, json!({"layers": true, "layerComp": 1}));
    assert!(r.unwrap_err().to_string().contains("shows no layer with art"));
    let (s, r) = place(&f, json!({"layers": true, "layerComp": 1, "hiddenLayers": true}));
    let g = placed(&s, &r.unwrap());
    assert_eq!(g.children().unwrap().iter().map(|c| (name(c), c.visible)).collect::<Vec<_>>(), [("Solo", false)]);
    // The `cmls` item says it is longer than the block holds.
    let mut cut = layer("Cut", [0, 0, 2, 2], [9, 9, 9, 255]);
    let mut shmd = 1u32.to_be_bytes().to_vec();
    shmd.extend(b"8BIMcmls");
    shmd.extend([0; 4]);
    shmd.extend(100u32.to_be_bytes());
    shmd.extend([0; 4]);
    cut.blocks.push((*b"shmd", shmd));
    let f = file_in(4, 4, &[cut, layer("Fine", [2, 2, 4, 4], [1, 2, 3, 255])], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)]));
    let (s, r) = open(&f, json!({"layerComp": "Any"}));
    assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]));
    assert!(super::load::is_loss_of("psd", r["warnings"][0].as_str().unwrap()));
    assert_eq!(s.doc().unwrap().doc.layers.len(), 2);
    let (_, r) = open(&f, json!({}));
    assert_eq!(r["warnings"], json!([]));
    // A `cmls` item without a list of settings can't be read either.
    let mut listless = layer("Listless", [0, 0, 2, 2], [9, 9, 9, 255]);
    let mut cmls = 16u32.to_be_bytes().to_vec();
    cmls.extend(desc(&[("LyrI", D::Long(1))]));
    let mut shmd = 1u32.to_be_bytes().to_vec();
    shmd.extend(b"8BIMcmls");
    shmd.extend([0; 4]);
    shmd.extend((cmls.len() as u32).to_be_bytes());
    shmd.extend(cmls);
    listless.blocks.push((*b"shmd", shmd));
    // Effects a comp switches on aren't drawn, and the warnings say so.
    let shadow = D::Obj(vec![("masterFXSwitch", D::Bool(true)), ("DrSh", D::Obj(vec![("enab", D::Bool(true))]))]);
    let lit = with_comps(layer("Lit", [2, 2, 4, 4], [1, 2, 3, 255]), vec![comp_setting(&[1], vec![("Lefx", shadow)])]);
    let f = file_in(4, 4, &[listless, lit], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)]));
    let (_, r) = open(&f, json!({"layerComp": 1}));
    let unread = "1 layer's settings for the layer comp can't be read: it came in as the file stores it";
    assert_eq!(r["warnings"], json!(["the layer effects of 1 layer weren't drawn", unread]));
    let (_, r) = open(&f, json!({}));
    assert_eq!(r["warnings"], json!([]));
    let bad_enab = with_comps(layer("Bad Enable", [0, 0, 2, 2], [9, 9, 9, 255]), vec![comp_setting(&[1], vec![("enab", D::Long(1))])]);
    let f = file_in(4, 4, &[bad_enab], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)]));
    let (_, r) = open(&f, json!({"layerComp": 1}));
    assert_eq!(r["warnings"], json!([unread]));
    // A file with comps and no layer records: the merged image isn't what the comp shows.
    let flat = vectorcraft_format::base64_encode(&file_in(4, 4, &[], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)])));
    let e = Session::new().execute("document.open", &json!({"name": "a.psd", "dataBase64": flat, "layerComp": 1}));
    assert!(e.unwrap_err().to_string().contains("no layers for the layer comp"));
    // PSD bytes named as a text file open as text, which takes no comp.
    let e = Session::new().execute("document.open", &json!({"name": "a.txt", "dataBase64": flat, "layerComp": 1}));
    assert!(e.unwrap_err().to_string().contains("applies to a PSD or PSB file"));
}

#[test]
fn an_empty_layer_metadata_block_warns_when_importing_a_comp() {
    let mut solo = layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]);
    solo.blocks.push((*b"shmd", vec![]));
    let f = file_in(4, 4, &[solo], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)]));
    let (_, r) = open(&f, json!({"layerComp": 1}));
    assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]));
    let (_, r) = open(&f, json!({}));
    assert_eq!(r["warnings"], json!([]));
}

#[test]
fn a_truncated_layer_metadata_block_warns_when_importing_a_comp() {
    let mut solo = layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]);
    solo.blocks.push((*b"shmd", vec![0; 4]));
    let mut f = file_in(4, 4, &[solo], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)]));
    let length = f.windows(8).position(|w| w == b"8BIMshmd").unwrap() + 8;
    f[length..length + 4].copy_from_slice(&8u32.to_be_bytes());
    let (_, r) = open(&f, json!({"layerComp": 1}));
    assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]));
    let (_, r) = open(&f, json!({}));
    assert_eq!(r["warnings"], json!([]));
}

#[test]
fn a_layer_metadata_block_cut_in_its_length_warns_when_importing_a_comp() {
    let mut solo = layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]);
    solo.extra_tail = b"8BIMshmd\0\0";
    let f = file_in(4, 4, &[solo], 8, (false, false), 3, &comps_resource(&[(1, "Any", "", 7)]));
    let (_, r) = open(&f, json!({"layerComp": 1}));
    assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]));
    let (_, r) = open(&f, json!({}));
    assert_eq!(r["warnings"], json!([]));
}

#[test]
fn a_damaged_entry_for_another_layer_comp_does_not_block_the_selected_entry() {
    let offset = D::Obj(vec![("Hrzn", D::Long(2)), ("Vrtc", D::Long(1))]);
    let settings = vec![comp_setting(&[2], vec![("enab", D::Text("invalid"))]), comp_setting(&[1], vec![("Ofst", offset)])];
    let solo = with_comps(layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]), settings);
    let f = file_in(4, 4, &[solo], 8, (false, false), 3, &comps_resource(&[(1, "Move", "", 2), (2, "Show", "", 1)]));
    let (s, r) = open(&f, json!({"layerComp": 1}));
    assert_eq!(r["warnings"], json!([]));
    assert_eq!(comp_state(&s).1, (2.0, 1.0));
}

#[test]
fn a_visibility_only_comp_applies_visibility_with_unreadable_position_and_appearance() {
    let setting = comp_setting(&[1], vec![("enab", D::Bool(false)), ("Ofst", D::Text("invalid")), ("blendOptions", D::Text("invalid"))]);
    let solo = with_comps(layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]), vec![setting]);
    let f = file_in(4, 4, &[solo], 8, (false, false), 3, &comps_resource(&[(1, "Hide", "", 1)]));
    let (s, r) = open(&f, json!({"layerComp": 1, "hiddenLayers": true}));
    assert_eq!(r["warnings"], json!([]));
    assert_eq!(comp_state(&s).0, [("Solo".to_string(), false)]);
}

#[test]
fn an_unreadable_comp_list_warns_unless_a_valid_entry_lists_the_comp() {
    let resources = comps_resource(&[(1, "Hide", "", 1)]);
    for comp_list in [None, Some(D::Long(1)), Some(D::List(vec![D::Long(1), D::Text("invalid")]))] {
        let mut invalid = vec![("enab", D::Bool(false))];
        if let Some(comp_list) = comp_list {
            invalid.push(("compList", comp_list));
        }
        let invalid = D::Obj(invalid);
        for found in [false, true] {
            let mut settings = vec![invalid.clone()];
            if found {
                settings.push(comp_setting(&[1], vec![("enab", D::Bool(false))]));
            }
            let solo = with_comps(layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]), settings);
            let f = file_in(4, 4, &[solo], 8, (false, false), 3, &resources);
            let (s, r) = open(&f, json!({"layerComp": 1, "hiddenLayers": true}));
            let unread = "1 layer's settings for the layer comp can't be read: it came in as the file stores it";
            assert_eq!(r["warnings"], if found { json!([]) } else { json!([unread]) });
            assert_eq!(comp_state(&s).0, [("Solo".to_string(), !found)]);
        }
    }
}

#[test]
fn invalid_layer_comp_appearance_keeps_the_layer_as_stored() {
    let invalid = [
        ("Opct", D::Text("50")),
        ("fillOpacity", D::Text("50")),
        ("Md  ", D::Text("Mltp")),
        ("Md  ", D::Enum("BlnM", "unknown")),
        ("knockout", D::Text("shallow")),
        ("knockout", D::Enum("knockout", "unknown")),
    ];
    let resources = comps_resource(&[(1, "Change appearance", "", 5)]);
    for (key, value) in invalid {
        let setting = comp_setting(&[1], vec![("enab", D::Bool(false)), ("blendOptions", D::Obj(vec![(key, value)]))]);
        let solo = with_comps(layer("Solo", [0, 0, 2, 2], [9, 9, 9, 255]), vec![setting]);
        let f = file_in(4, 4, &[solo], 8, (false, false), 3, &resources);
        let (s, r) = open(&f, json!({"layerComp": 1, "hiddenLayers": true}));
        assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]), "{key}");
        assert_eq!(comp_state(&s).0, [("Solo".to_string(), true)], "{key}");
    }
}

#[test]
fn a_layer_comp_move_outside_the_coordinate_range_keeps_the_layer_and_mask_in_place() {
    let resources = comps_resource(&[(1, "Move", "", 2)]);
    let positions = |s: &Session| {
        let solo = &s.doc().unwrap().doc.layers[0];
        let mask = solo.extras().mask.as_deref().unwrap();
        (image_of(s, solo).0, pixels_of(s, &mask.art).0)
    };
    for dx in [f64::from(i32::MAX) + 1.0, f64::from(i32::MAX) - 3.0, crate::MAX_COORD + 1.0, crate::MAX_COORD - 3.0] {
        let mut solo = layer("Solo", [0, 1, 2, 3], [9, 9, 9, 255]);
        solo.mask = Some(([1, 3, 2, 4], 255, 0, vec![0]));
        let offset = D::Obj(vec![("Hrzn", D::Unit(b"#Pxl", dx)), ("Vrtc", D::Long(0))]);
        let solo = with_comps(solo, vec![comp_setting(&[1], vec![("Ofst", offset)])]);
        let f = file_in(4, 4, &[solo], 8, (false, false), 3, &resources);
        let (original, _) = open(&f, json!({}));
        let (s, r) = open(&f, json!({"layerComp": 1}));
        assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]), "{dx}");
        assert_eq!(positions(&s), positions(&original), "{dx}");
    }
}

#[test]
fn a_layer_comp_warns_when_it_picks_internal_comps_for_placed_layers() {
    let layers = ["One", "Two"].map(|name| {
        let placed = D::Obj(vec![("placedLayerCompID", D::Long(0))]);
        let specific = D::Obj(vec![("placedLayerSettings", placed)]);
        with_comps(layer(name, [0, 0, 2, 2], [9, 9, 9, 255]), vec![comp_setting(&[1, 2], vec![("layerSpecific", specific)])])
    });
    let resources = comps_resource(&[(1, "Pick Internal Comps", "", 4), (2, "Keep Internal Comps", "", 0)]);
    let warnings = [
        "1 placed layer shows its stored pixels, not the layer comp the comp picks for it",
        "2 placed layers show their stored pixels, not the layer comps the comp picks for them",
    ];
    for (i, warning) in warnings.into_iter().enumerate() {
        let f = file_in(4, 4, &layers[..=i], 8, (false, false), 3, &resources);
        let (_, r) = open(&f, json!({"layerComp": 1}));
        assert_eq!(r["warnings"], json!([warning]));
        assert!(super::load::is_loss_of("psd", warning));
        let (_, r) = open(&f, json!({"layerComp": 2}));
        assert_eq!(r["warnings"], json!([]));
    }
}

/// How much mask `m` shows of a layer at each of `points`, of 255: its gray value there, or what it
/// gives beyond its pixels.
fn mask_values<const N: usize>(s: &Session, m: &vectorcraft_doc::OpacityMask, points: [(i64, i64); N]) -> [u8; N] {
    let ((left, top), px) = pixels_of(s, &m.art);
    points.map(|(x, y)| {
        let at = (u32::try_from(x - left as i64), u32::try_from(y - top as i64));
        match at {
            (Ok(x), Ok(y)) if x < px.width() && y < px.height() => px.get_pixel(x, y).0[0],
            _ => u8::from(!m.clip) * 255,
        }
    })
}

/// Whether mask `m` shows a layer fully at each of `points` (`None` where it shows it in part).
fn shown_at(s: &Session, m: &vectorcraft_doc::OpacityMask, points: [(i64, i64); 4]) -> [Option<bool>; 4] {
    mask_values(s, m, points).map(|v| if matches!(v, 0 | 255) { Some(v == 255) } else { None })
}

/// A solid color fill layer that stores no pixels comes in as the path of its vector mask, filled
/// with its color: read from a fill layer's block or a shape's, and in CMYK in a CMYK file. With
/// its vector mask switched off it covers the canvas.
#[test]
fn a_solid_color_shape_without_pixels_comes_in_as_its_path() {
    let outline = [square(1, 0.25, 0.25, 0.75, 0.5)];
    let mut shape = layer("Shape", [0; 4], [0; 4]);
    shape.blocks.push((*b"vscg", [&b"SoCo"[..], &red()].concat()));
    shape.blocks.push((*b"vsms", vector_mask(0, false, &outline)));
    let layers = [solid_shape("Fill", 0, &outline), shape, solid_shape("Off", 4, &outline)];
    let (s, r) = open(&file(16, 16, &layers, 8, false, false), json!({}));
    let d = &s.doc().unwrap().doc;
    assert_eq!(r["warnings"], json!([]), "{r}");
    for l in &d.layers[..2] {
        let kids = l.children().unwrap();
        assert_eq!(path_of(&kids[0]), ([4.0, 4.0, 12.0, 8.0], vectorcraft_color::Color::from_display_rgb([1.0, 0.0, 0.0])), "{}", name(l));
        assert!(l.extras().mask.is_none(), "the path isn't masked again");
    }
    assert_eq!(image_of(&s, &d.layers[2]).1.dimensions(), (16, 16), "with its vector mask switched off");
    let mut inks = layer("Inks", [0; 4], [0; 4]);
    inks.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 50.0), (b"Blck", 0.0)])));
    inks.blocks.push((*b"vmsk", vector_mask(0, false, &outline)));
    let (s, r) = open(&cmyk_file(16, 16, &[inks], 8, &[]), json!({}));
    let kids = s.doc().unwrap().doc.layers[0].children().unwrap();
    assert_eq!(path_of(&kids[0]).1, vectorcraft_color::Color::cmyk(0.0, 1.0, 0.5, 0.0), "{r}");
}

/// A path can't carry a profile: in a file with an RGB profile, a solid shape's RGB numbers are
/// converted from it, the red of a profile whose red and green are swapped into green, and its
/// Grayscale color, which isn't in the file's numbers, stays.
#[test]
fn a_solid_color_shape_is_converted_from_the_embedded_profile() {
    let outline = [square(1, 0.25, 0.25, 0.75, 0.5)];
    let mut gray = layer("Gray", [0; 4], [0; 4]);
    gray.blocks.push((*b"SoCo", descriptor(&[(b"Gry ", 50.0)])));
    gray.blocks.push((*b"vmsk", vector_mask(0, false, &outline)));
    let icc = super::tests_psdread::icc_resource(&super::tests_psdread::swapped_rgb_profile());
    let (s, r) = open(&file_in(16, 16, &[solid_shape("Red", 0, &outline), gray], 8, (false, false), 3, &icc), json!({}));
    let layers = &s.doc().unwrap().doc.layers;
    for (l, want) in layers.iter().zip([[0.0, 1.0, 0.0], [0.5; 3]]) {
        let color = path_of(&l.children().unwrap()[0]).1;
        let vectorcraft_color::Color::Rgb { r: red, g: green, b: blue } = color else { panic!("{}: {color:?}", name(l)) };
        let near = [red, green, blue].iter().zip(want).all(|(got, want)| (got - want).abs() < 0.005);
        assert!(near, "{}: {color:?}, not {want:?}", name(l));
    }
    assert_eq!(layers.len(), 2, "{r}");
}

/// In a file with a gray profile, a solid shape's Grayscale color is converted from it (50% black is
/// 0.572 of sRGB's range at a gamma of 1.8), and its color in another model stays.
#[test]
fn a_solid_color_shape_is_converted_from_the_embedded_gray_profile() {
    use super::tests_psdread::{gray_profile, icc_resource};
    let outline = [square(1, 0.25, 0.25, 0.75, 0.5)];
    let mut gray = layer("Gray", [0; 4], [0; 4]);
    gray.blocks.push((*b"SoCo", descriptor(&[(b"Gry ", 50.0)])));
    gray.blocks.push((*b"vmsk", vector_mask(0, false, &outline)));
    let icc = icc_resource(&gray_profile(&[461]));
    let (s, r) = open(&file_in(16, 16, &[solid_shape("Red", 0, &outline), gray], 8, (false, false), 1, &icc), json!({}));
    let layers = &s.doc().unwrap().doc.layers;
    assert_eq!(layers.len(), 2, "{r}");
    for (l, want) in layers.iter().zip([[1.0, 0.0, 0.0], [0.572; 3]]) {
        let color = path_of(&l.children().unwrap()[0]).1;
        let vectorcraft_color::Color::Rgb { r: red, g: green, b: blue } = color else { panic!("{}: {color:?}", name(l)) };
        let near = [red, green, blue].iter().zip(want).all(|(got, want)| (got - want).abs() < 0.005);
        assert!(near, "{}: {color:?}, not {want:?}", name(l));
    }
}

/// The RGB color 200, 40, 90 of a fill layer, for [`descriptor`].
const CRIMSON: [(&[u8], f64); 3] = [(b"Rd  ", 200.0), (b"Grn ", 40.0), (b"Bl  ", 90.0)];

/// A solid color fill layer that stores no pixels and comes in as a path, in the color that `values`
/// give ([`descriptor`]).
fn shape_of(name: &'static str, values: &[(&[u8], f64)]) -> L {
    let mut l = layer(name, [0; 4], [0; 4]);
    l.blocks.push((*b"SoCo", descriptor(values)));
    l.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.25, 0.25, 0.75, 0.5)])));
    l
}

/// The color numbers of `n`, a path, or an image of one color, as an opaque pixel stores them.
fn numbers_of(d: &vectorcraft_doc::Document, n: &Node) -> [u8; 4] {
    if matches!(n.kind, NodeKind::Image(_)) {
        return super::tests_psdread::tagged_png(cmyk_blob(d, n)).1.get_pixel(0, 0).0;
    }
    let color = path_of(n).1;
    let vectorcraft_color::Color::Rgb { r, g, b } = color else { panic!("{}: {color:?}", name(n)) };
    let [r, g, b] = [r, g, b].map(|v| (v * 255.0).round() as u8);
    [r, g, b, 255]
}

/// A solid color shape that comes in as a path follows the RGB policy as the pixels of a layer with the
/// same numbers do, opened and placed: Off keeps the numbers without the profile, and Convert to
/// Working Space converts them. Under Preserve Embedded Profiles the pixels keep the profile, and the
/// path has the color it gives them. A file with only a shape has the same warning and unsaved changes.
#[test]
fn a_solid_color_shape_follows_the_rgb_policy() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile};
    use vectorcraft_color::cms;
    let icc = icc_resource(&swapped_rgb_profile());
    let layers = [layer("Pixels", [0, 0, 2, 2], [200, 40, 90, 255]), shape_of("Shape", &CRIMSON)];
    let [both, alone] = [&layers[..], &layers[1..]].map(|layers| file_in(16, 16, layers, 8, (false, false), 3, &icc));
    let (stored, shown) = ([200, 40, 90, 255], [40, 200, 90, 255]);
    let cases = [
        (cms::Policy::Off, Some("was not used"), [stored, stored]),
        (cms::Policy::Convert, Some("were converted"), [shown, shown]),
        (cms::Policy::PreserveEmbedded, None, [stored, shown]),
    ];
    for (rgb_policy, says, colors) in cases {
        let settings = cms::ColorSettings { rgb_policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        for (f, names, colors) in [(&both, &["Pixels", "Shape"][..], &colors[..]), (&alone, &["Shape"][..], &colors[1..])] {
            let check = |how: &str, d: &vectorcraft_doc::Document, objects: &[std::sync::Arc<Node>]| {
                let found: Vec<&str> = objects.iter().map(|n| name(n)).collect();
                assert_eq!(found, names, "{rgb_policy:?}, {how}");
                for (n, want) in objects.iter().zip(colors) {
                    let got = numbers_of(d, n);
                    assert!(near(got, *want, 1), "{rgb_policy:?}, {how}, {}: {got:?}, not {want:?}", name(n));
                }
            };
            let (s, r) = cms::with_active(std::sync::Arc::clone(&active), || open(f, json!({})));
            let ds = s.doc().unwrap();
            let opened: Vec<_> = ds.doc.layers.iter().map(|l| l.children().unwrap()[0].clone()).collect();
            check("opened", &ds.doc, &opened);
            let warnings = r["warnings"].as_array().unwrap();
            assert_eq!(warnings.len(), usize::from(says.is_some()), "{rgb_policy:?}, {names:?}: {warnings:?}");
            if let Some(says) = says {
                assert!(warnings[0].as_str().unwrap().contains(says), "{rgb_policy:?}, {names:?}: {warnings:?}");
            }
            assert_eq!(ds.is_dirty(), says.is_some(), "{rgb_policy:?}, {names:?}: unsaved changes");

            let (s, r) = cms::with_active(std::sync::Arc::clone(&active), || place(f, json!({"layers": true})));
            let r = r.unwrap();
            assert_eq!(r["warnings"], json!([]), "{rgb_policy:?}, {names:?}");
            check("placed", &s.doc().unwrap().doc, placed(&s, &r).children().unwrap());
        }
    }
}

/// In a file whose profile is the document's RGB space, a solid color shape has the file's numbers under
/// every RGB policy, also for a color outside sRGB, and there is no warning.
#[test]
fn a_solid_color_shape_in_the_documents_rgb_space_keeps_its_numbers() {
    use super::tests_psdread::{icc_resource, near};
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::a_solid_color_shape_in_the_documents_rgb_space_keeps_its_numbers") {
        return;
    }
    let icc = icc_resource(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    let green = shape_of("Shape", &[(b"Rd  ", 0.0), (b"Grn ", 255.0), (b"Bl  ", 0.0)]);
    let f = file_in(16, 16, &[layer("Pixels", [0, 0, 2, 2], [0, 255, 0, 255]), green], 8, (false, false), 3, &icc);
    for rgb_policy in [cms::Policy::Off, cms::Policy::PreserveEmbedded, cms::Policy::Convert] {
        cms::set_active(&cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), rgb_policy, ..Default::default() }).unwrap();
        let (s, r) = open(&f, json!({}));
        assert_eq!((&r["warnings"], s.doc().unwrap().is_dirty()), (&json!([]), false), "{rgb_policy:?}");
        let opened = [0, 1].map(|i| {
            let d = &s.doc().unwrap().doc;
            numbers_of(d, &d.layers[i].children().unwrap()[0])
        });
        let (s, r) = place(&f, json!({"layers": true}));
        let r = r.unwrap();
        assert_eq!(r["warnings"], json!([]), "{rgb_policy:?}");
        let group = placed(&s, &r);
        let put = [0, 1].map(|i| numbers_of(&s.doc().unwrap().doc, &group.children().unwrap()[i]));
        for (what, got) in [("opened pixels", opened[0]), ("opened shape", opened[1]), ("placed pixels", put[0]), ("placed shape", put[1])] {
            assert!(near(got, [0, 255, 0, 255], 1), "{rgb_policy:?}, {what}: {got:?}");
        }
    }
}

/// The layers of an RGB file without a profile, placed as objects, have the file's numbers in the
/// document's RGB space under every RGB policy, as its merged image has: pixels carry the document's
/// profile, and a solid color shape has the numbers themselves. A profile assigned to the document while
/// the file is read counts. A layer mask carries no profile, also when its layer has the same pixels.
#[test]
fn placing_untagged_psd_layers_keeps_rgb_numbers_in_the_documents_profile() {
    use super::tests_psdread::{near, tagged_png};
    use vectorcraft_color::cms;

    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::placing_untagged_psd_layers_keeps_rgb_numbers_in_the_documents_profile") {
        return;
    }
    let (crimson, gray) = ([200, 40, 90, 255], [128, 128, 128, 255]);
    let mut masked = layer("Masked", [0, 0, 1, 1], gray);
    masked.mask = Some(([0, 0, 1, 1], 0, 0, vec![128]));
    let layers = [layer("Pixels", [0, 0, 2, 2], crimson), shape_of("Shape", &CRIMSON), masked];
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    for depth in [8, 16] {
        let mut f = file(16, 16, &layers, depth, false, false);
        let plane = 16 * 16 * usize::from(depth / 8);
        let merged_at = f.len() - 4 * plane;
        for (samples, value) in f[merged_at..].chunks_exact_mut(plane).zip(crimson) {
            samples.fill(value);
        }
        let params = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
        for rgb_policy in [cms::Policy::Off, cms::Policy::PreserveEmbedded, cms::Policy::Convert] {
            cms::set_active(&cms::ColorSettings { rgb: cms::SRGB.into(), rgb_policy, ..Default::default() }).unwrap();
            for read_first in [false, true] {
                let what = format!("{depth} bits, {rgb_policy:?}, read before the profile is assigned: {read_first}");
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
                let layered = merge(params.clone(), json!({"layers": true}));
                let read = read_first.then(|| s.prepare_place(&layered).unwrap().read().unwrap());
                s.execute("edit.assignProfile", &json!({"rgb": cms::WIDE_GAMUT_RGB})).unwrap();
                let layered = match read {
                    Some(read) => s.place_read(read).unwrap(),
                    None => s.execute("file.place", &layered).unwrap(),
                };
                let merged = s.execute("file.place", &params).unwrap();
                let d = &s.doc().unwrap().doc;
                let (group, merged) = (placed(&s, &layered), placed(&s, &merged));
                let [pixels, shape, masked] = group.children().unwrap().as_slice() else { panic!("{what}: {layered}") };
                let got = numbers_of(d, shape);
                assert!(near(got, crimson, 1), "{what}, the shape: {got:?}");
                let mask = &masked.extras().mask.as_deref().expect("a mask").art;
                let images = [
                    ("the layer", &**pixels, true, crimson),
                    ("the merged image", &merged, true, crimson),
                    ("the masked layer", &**masked, true, gray),
                    ("the mask", &**mask, false, gray),
                ];
                for (which, node, tagged, numbers) in images {
                    let (stored, px) = tagged_png(cmyk_blob(d, node));
                    assert!(stored.as_deref() == tagged.then_some(&*icc), "{what}, {which}: the profile");
                    assert_eq!(px.get_pixel(0, 0).0, numbers, "{what}, {which}: the numbers");
                }
            }
        }
    }
}

/// The Lab and Grayscale colors of fill layers are not numbers of an RGB file. Without a profile in the file, they stay
/// the same colors in a document with another RGB space, placed or opened with that profile assigned: the image of
/// such a fill names sRGB as its space, also beside a layer with the same pixels, and a shape has the color converted
/// into the document's space. So does a merge with such a fill, unless its mask hides it. An RGB fill and the pixels of
/// a layer have the file's numbers in the document's space.
#[test]
fn fills_in_other_colors_than_rgb_keep_them_in_a_file_without_a_profile() {
    use super::tests_psdread::{near, tagged_png};
    use vectorcraft_color::cms;
    use vectorcraft_doc::named_space::{NamedSpace, named_rgb_space};

    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::fills_in_other_colors_than_rgb_keep_them_in_a_file_without_a_profile") {
        return;
    }
    let fill = |title, values: &[(&[u8], f64)]| L { blocks: vec![(*b"SoCo", descriptor(values))], ..layer(title, [0; 4], [0; 4]) };
    let gray: [(&[u8], f64); 1] = [(b"Gry ", 50.0)];
    // L 87.8, a −79.3, b 81.0 is sRGB's green.
    let lab: [(&[u8], f64); 3] = [(b"Lmnc", 87.8), (b"A   ", -79.3), (b"B   ", 81.0)];
    let low = || layer("Low", [0, 0, 16, 16], [10, 20, 30, 255]);
    let dodge = || L { blend: b"lddg", ..fill("Dodge", &gray) };
    let hidden = L { mask: Some(([0, 0, 16, 16], 0, 0, vec![0; 256])), ..dodge() };
    let apart = [
        layer("Pixels", [0, 0, 16, 16], [128, 128, 128, 255]),
        fill("Gray", &gray),
        fill("Lab", &lab),
        fill("Rgb", &CRIMSON),
        shape_of("Lab shape", &lab),
        shape_of("Rgb shape", &CRIMSON),
    ];
    let settings = cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() };
    let [r, g, b] = cms::Cms::new(&settings).unwrap().srgb_to_rgb([0.0, 1.0, 0.0]).map(|v| (v * 255.0).round() as u8);
    let wide_green = [r, g, b, 255];
    assert!(!near(wide_green, [0, 255, 0, 255], 20), "the space has other numbers for the color: {wide_green:?}");
    // The numbers of each object, by how much they may differ, and whether an image has the document's profile.
    let files = [
        (
            file(16, 16, &apart, 8, false, false),
            vec![
                ([128, 128, 128, 255], 0, Some(true)),
                ([128, 128, 128, 255], 0, Some(false)),
                ([0, 255, 0, 255], 8, Some(false)),
                ([200, 40, 90, 255], 0, Some(true)),
                (wide_green, 8, None),
                ([200, 40, 90, 255], 1, None),
            ],
        ),
        (file(16, 16, &[low(), dodge()], 8, false, false), vec![([138, 148, 158, 255], 1, Some(false))]),
        (file(16, 16, &[low(), hidden], 8, false, false), vec![([10, 20, 30, 255], 0, Some(true))]),
    ];
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
    for (f, wanted) in &files {
        let check = |how: &str, d: &vectorcraft_doc::Document, objects: &[std::sync::Arc<Node>]| {
            assert_eq!(objects.len(), wanted.len(), "{how}");
            for (n, (numbers, by, tagged)) in objects.iter().zip(wanted) {
                let got = numbers_of(d, n);
                assert!(near(got, *numbers, *by), "{how}, {}: {got:?}, not {numbers:?}", name(n));
                let Some(tagged) = *tagged else { continue };
                let blob = cmyk_blob(d, n);
                assert!(tagged_png(blob).0.as_deref() == tagged.then_some(&*icc), "{how}, {}: the profile", name(n));
                assert_eq!(named_rgb_space(&blob.bytes), (!tagged).then_some(NamedSpace::Srgb), "{how}, {}", name(n));
            }
        };
        for rgb_policy in [cms::Policy::Off, cms::Policy::PreserveEmbedded, cms::Policy::Convert] {
            cms::set_active(&cms::ColorSettings { rgb_policy, ..settings.clone() }).unwrap();
            let (s, r) = place(f, json!({"layers": true}));
            check(&format!("placed, {rgb_policy:?}"), &s.doc().unwrap().doc, placed(&s, &r.unwrap()).children().unwrap());
        }
        cms::set_active(&cms::ColorSettings::default()).unwrap();
        let (s, r) = open(f, json!({"profileChoice": "assign", "assignProfile": cms::WIDE_GAMUT_RGB}));
        // A file whose images all name sRGB lacks no profile, so there is nothing to answer.
        let asked = wanted.iter().any(|(_, _, tagged)| *tagged == Some(true));
        assert_eq!(r.get("profileChoice").is_some(), asked, "{r}");
        let d = &s.doc().unwrap().doc;
        let opened: Vec<_> = d.layers.iter().map(|l| l.children().unwrap()[0].clone()).collect();
        check("opened", d, &opened);
    }
}

/// A color outside sRGB in a file with another RGB profile can be inside a larger RGB space of the document.
/// A solid color shape has it there under Preserve Embedded Profiles too: the numbers that Convert to
/// Working Space gives the pixels of a layer with the same color.
#[test]
fn a_solid_color_shape_keeps_a_color_outside_srgb_in_a_larger_rgb_space() {
    use super::tests_psdread::{icc_resource, near};
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::a_solid_color_shape_keeps_a_color_outside_srgb_in_a_larger_rgb_space") {
        return;
    }
    let icc = icc_resource(&cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap());
    let green = shape_of("Shape", &[(b"Rd  ", 0.0), (b"Grn ", 255.0), (b"Bl  ", 0.0)]);
    let f = file_in(16, 16, &[layer("Pixels", [0, 0, 2, 2], [0, 255, 0, 255]), green], 8, (false, false), 3, &icc);
    // The numbers of the pixels and of the shape, opened and then placed.
    let colors = |rgb_policy| {
        cms::set_active(&cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), rgb_policy, ..Default::default() }).unwrap();
        let (s, _) = open(&f, json!({}));
        let d = &s.doc().unwrap().doc;
        let opened = [0, 1].map(|i| numbers_of(d, &d.layers[i].children().unwrap()[0]));
        let (s, r) = place(&f, json!({"layers": true}));
        let group = placed(&s, &r.unwrap());
        [opened, [0, 1].map(|i| numbers_of(&s.doc().unwrap().doc, &group.children().unwrap()[i]))]
    };
    let converted = colors(cms::Policy::Convert);
    let preserved = colors(cms::Policy::PreserveEmbedded);
    for (how, [want, shape], [pixels, shown]) in [("opened", converted[0], preserved[0]), ("placed", converted[1], preserved[1])] {
        assert_eq!(pixels, [0, 255, 0, 255], "{how}: the pixels keep the profile");
        assert!(!near(want, pixels, 20), "{how}: {want:?} are not the converted numbers");
        for (policy, got) in [("Convert", shape), ("Preserve", shown)] {
            assert!(near(got, want, 1), "{how}, {policy}: {got:?}, not {want:?}");
        }
    }
}

/// Without a conversion for the rendering intent in the file's profile, Convert to Working Space leaves a
/// solid color shape in the color that the profile shows. There is one warning, and the opened document has
/// no unsaved changes.
#[test]
fn a_solid_color_shape_that_cannot_be_converted_keeps_its_color_with_a_warning() {
    use super::tests_psdread::{icc_resource, near, one_way_rgb_profile};
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::a_solid_color_shape_that_cannot_be_converted_keeps_its_color_with_a_warning") {
        return;
    }
    let icc = one_way_rgb_profile();
    let f = file_in(16, 16, &[shape_of("Shape", &CRIMSON)], 8, (false, false), 3, &icc_resource(&icc));
    let own = cms::IccProfile::from_bytes(None, &icc).unwrap();
    let crimson = [200.0, 40.0, 90.0].map(|v: f32| v / 255.0);
    let [r, g, b] = own.to_srgb(&crimson, cms::Intent::RelativeColorimetric).unwrap().map(|v| (v * 255.0).round() as u8);
    cms::set_active(&cms::ColorSettings { intent: cms::Intent::Saturation, rgb_policy: cms::Policy::Convert, ..Default::default() }).unwrap();
    let check = |how: &str, s: &Session, shape: &Node, reply: &Value| {
        let got = numbers_of(&s.doc().unwrap().doc, shape);
        assert!(near(got, [r, g, b, 255], 1), "{how}: {got:?}, not {:?}", [r, g, b]);
        let warnings = reply["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{how}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains("did not change the image"), "{how}: {warnings:?}");
    };
    let (s, reply) = open(&f, json!({}));
    let opened = s.doc().unwrap();
    check("opened", &s, &opened.doc.layers[0].children().unwrap()[0], &reply);
    assert!(!opened.is_dirty(), "no color was converted");
    let (s, reply) = place(&f, json!({"layers": true}));
    let reply = reply.unwrap();
    check("placed", &s, &placed(&s, &reply).children().unwrap()[0], &reply);
}

/// With `colorMode` `cmyk`, a solid color shape has the inks of the color that the RGB policy gives it:
/// under Off, those of the same numbers in a file without a profile. `grays` `black` puts a gray on the
/// black plate.
#[test]
fn a_solid_color_shape_opened_in_cmyk_mode_follows_the_rgb_policy() {
    use super::tests_psdread::{icc_resource, swapped_rgb_profile};
    use vectorcraft_color::{Color, cms};
    let layers = [shape_of("Color", &CRIMSON), shape_of("Gray", &[(b"Rd  ", 128.0), (b"Grn ", 128.0), (b"Bl  ", 128.0)])];
    let tagged = file_in(16, 16, &layers, 8, (false, false), 3, &icc_resource(&swapped_rgb_profile()));
    let plain = file(16, 16, &layers, 8, false, false);
    let inks = |f: &[u8], rgb_policy| {
        let settings = cms::ColorSettings { rgb_policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        let (s, _) = cms::with_active(active, || open(f, json!({"colorMode": "cmyk", "grays": "black"})));
        let layers = &s.doc().unwrap().doc.layers;
        assert_eq!(layers.len(), 2);
        [0, 1].map(|i| {
            let color = path_of(&layers[i].children().unwrap()[0]).1;
            let Color::Cmyk { c, m, y, k } = color else { panic!("{}: {color:?}", name(&layers[i])) };
            [c, m, y, k].map(|v| (v * 100.0).round())
        })
    };
    let [color, gray] = inks(&tagged, cms::Policy::Off);
    assert_eq!(color, inks(&plain, cms::Policy::PreserveEmbedded)[0], "the same numbers without a profile");
    assert!(color[1] > color[0], "a red has more magenta than cyan: {color:?}");
    let shown = inks(&tagged, cms::Policy::PreserveEmbedded)[0];
    assert!(shown[0] > shown[1], "the profile shows the numbers as a green: {shown:?}");
    assert_eq!(gray[..3], [0.0; 3], "{gray:?}");
    assert!(gray[3] > 30.0, "{gray:?}");
}

/// The CMYK color of a solid color shape of a CMYK file follows the CMYK policy as the file's opaque
/// layers do, opened and placed: Preserve Numbers keeps its inks, and Convert to Working Space gives the
/// ones that print the same color. Under Preserve Embedded Profiles they stay, without a warning.
#[test]
fn a_cmyk_color_shape_follows_the_cmyk_policy() {
    use vectorcraft_color::{Color, cms};
    let (profile, resources) = profile_resource(cms::FOGRA52_CMYK);
    let shape = shape_of("Shape", &[(b"Cyn ", 25.0), (b"Mgnt", 50.0), (b"Ylw ", 75.0), (b"Blck", 10.0)]);
    let f = cmyk_file(16, 16, &[shape], 8, &resources);
    let own = std::sync::Arc::new(cms::IccProfile::from_bytes(None, &profile).unwrap());
    let percent = |color: Color| {
        let Color::Cmyk { c, m, y, k } = color else { panic!("{color:?}") };
        [c, m, y, k].map(|v| (v * 100.0).round())
    };
    let stored = [25.0, 50.0, 75.0, 10.0];
    for (cmyk_policy, says) in
        [(cms::Policy::PreserveEmbedded, None), (cms::Policy::PreserveNumbers, Some("was not used")), (cms::Policy::Convert, Some("were converted"))]
    {
        let settings = cms::ColorSettings { cmyk_policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        let want = if cmyk_policy == cms::Policy::Convert {
            let converted = percent(active.tagged_cmyk(&own, [0.25, 0.5, 0.75, 0.1]).unwrap());
            assert_ne!(converted, stored, "the profiles differ");
            converted
        } else {
            stored
        };
        let (s, r) = cms::with_active(std::sync::Arc::clone(&active), || open(&f, json!({})));
        let ds = s.doc().unwrap();
        assert_eq!(percent(path_of(&ds.doc.layers[0].children().unwrap()[0]).1), want, "{cmyk_policy:?}, opened");
        assert_eq!(ds.is_dirty(), says.is_some(), "{cmyk_policy:?}: unsaved changes");
        let warnings = r["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), usize::from(says.is_some()), "{cmyk_policy:?}: {warnings:?}");
        if let Some(says) = says {
            assert!(warnings[0].as_str().unwrap().contains(says), "{cmyk_policy:?}: {warnings:?}");
        }
        let (s, r) = cms::with_active(active, || place(&f, json!({"layers": true})));
        let r = r.unwrap();
        assert_eq!(r["warnings"], json!([]), "{cmyk_policy:?}");
        assert_eq!(percent(path_of(&placed(&s, &r).children().unwrap()[0]).1), want, "{cmyk_policy:?}, placed");
    }
}

/// Without a conversion for the rendering intent in the file's CMYK profile, Convert to Working Space leaves
/// the inks of a solid color shape as they are. There is one warning, and the opened document has no unsaved
/// changes.
#[test]
fn a_cmyk_color_shape_that_cannot_be_converted_keeps_its_inks_with_a_warning() {
    use super::tests_psdread::{icc_resource, one_way_ink_profile};
    use vectorcraft_color::{Color, cms};
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::a_cmyk_color_shape_that_cannot_be_converted_keeps_its_inks_with_a_warning") {
        return;
    }
    let shape = shape_of("Shape", &[(b"Cyn ", 25.0), (b"Mgnt", 50.0), (b"Ylw ", 75.0), (b"Blck", 10.0)]);
    let f = cmyk_file(16, 16, &[shape], 8, &icc_resource(&one_way_ink_profile()));
    cms::set_active(&cms::ColorSettings { intent: cms::Intent::Saturation, cmyk_policy: cms::Policy::Convert, ..Default::default() }).unwrap();
    let check = |how: &str, shape: &Node, reply: &Value| {
        let color = path_of(shape).1;
        let Color::Cmyk { c, m, y, k } = color else { panic!("{how}: {color:?}") };
        assert_eq!([c, m, y, k].map(|v| (v * 100.0).round()), [25.0, 50.0, 75.0, 10.0], "{how}");
        let warnings = reply["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{how}: {warnings:?}");
        assert!(warnings[0].as_str().unwrap().contains("did not change the image"), "{how}: {warnings:?}");
    };
    let (s, reply) = open(&f, json!({}));
    let opened = s.doc().unwrap();
    check("opened", &opened.doc.layers[0].children().unwrap()[0], &reply);
    assert!(!opened.is_dirty(), "no color was converted");
    let (s, reply) = place(&f, json!({"layers": true}));
    let reply = reply.unwrap();
    check("placed", &placed(&s, &reply).children().unwrap()[0], &reply);
}

/// The black point of a CMYK profile without a table from Lab can't be measured. Convert to Working Space
/// converts the shapes of such a file without black-point compensation, with one warning for all of them.
#[test]
fn cmyk_color_shapes_convert_with_one_warning_when_black_point_compensation_is_skipped() {
    use super::tests_psdread::{icc_resource, one_way_ink_profile};
    use crate::cmd::colormgmt::CMYK_BPC_WARNING;
    use vectorcraft_color::{Color, cms};

    let icc = one_way_ink_profile();
    let values: [(&[u8], f64); 4] = [(b"Cyn ", 25.0), (b"Mgnt", 50.0), (b"Ylw ", 75.0), (b"Blck", 10.0)];
    let shapes = [shape_of("First", &values), shape_of("Second", &values)];
    let f = cmyk_file(16, 16, &shapes, 8, &icc_resource(&icc));
    let settings = cms::ColorSettings { cmyk_policy: cms::Policy::Convert, ..Default::default() };
    let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
    let own = std::sync::Arc::new(cms::IccProfile::from_bytes(None, &icc).unwrap());
    let (want, skipped) = active.tagged_cmyk_with_status(&own, [0.25, 0.5, 0.75, 0.1]).unwrap();
    assert!(skipped);
    assert_ne!(want, Color::cmyk(0.25, 0.5, 0.75, 0.1));

    let check = |how: &str, shapes: &[std::sync::Arc<Node>], reply: &Value| {
        let colors: Vec<_> = shapes.iter().map(|shape| path_of(shape).1).collect();
        assert_eq!(colors, [want; 2], "{how}");
        let warnings = reply["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| w.as_str() == Some(CMYK_BPC_WARNING)).count(), 1, "{how}: {warnings:?}");
    };
    let (s, reply) = cms::with_active(std::sync::Arc::clone(&active), || open(&f, json!({"layers": true})));
    let opened = s.doc().unwrap();
    assert_eq!(opened.doc.layers.len(), 2);
    let colors: Vec<_> = opened.doc.layers.iter().flat_map(|layer| layer.children().unwrap().iter().cloned()).collect();
    check("opened", &colors, &reply);
    let (s, reply) = cms::with_active(active, || place(&f, json!({"layers": true})));
    let reply = reply.unwrap();
    check("placed", placed(&s, &reply).children().unwrap(), &reply);
}

/// A file with only a solid color shape has the profile question of an image file: one about its RGB or
/// CMYK profile when it embeds one, and one about a missing profile when it doesn't. The answer acts on
/// the shape's color.
#[test]
fn a_file_with_only_a_solid_color_shape_has_the_profile_question() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile};
    use vectorcraft_color::cms;
    let shape = [shape_of("Shape", &CRIMSON)];
    let tagged = file_in(16, 16, &shape, 8, (false, false), 3, &icc_resource(&swapped_rgb_profile()));
    for (choice, want) in [("useEmbedded", [40, 200, 90, 255]), ("convert", [40, 200, 90, 255]), ("discard", [200, 40, 90, 255])] {
        let (s, r) = open(&tagged, json!({"profileChoice": choice}));
        assert_eq!(r["profileChoice"], json!({"issue": "mismatch", "model": "rgb", "choice": choice}), "{r}");
        let ds = s.doc().unwrap();
        let got = numbers_of(&ds.doc, &ds.doc.layers[0].children().unwrap()[0]);
        assert!(near(got, want, 1), "{choice}: {got:?}, not {want:?}");
        assert_eq!(ds.is_dirty(), choice != "useEmbedded", "{choice}: unsaved changes");
    }
    let (s, r) = open(&file(16, 16, &shape, 8, false, false), json!({"profileChoice": "leave"}));
    assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "rgb", "choice": "leave"}), "{r}");
    let d = &s.doc().unwrap().doc;
    assert!(near(numbers_of(d, &d.layers[0].children().unwrap()[0]), [200, 40, 90, 255], 1));

    let inked = [shape_of("Shape", &[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 50.0), (b"Blck", 0.0)])];
    for (resources, issue, choice) in [(profile_resource(cms::FOGRA52_CMYK).1, "mismatch", "discard"), (vec![], "missing", "leave")] {
        let (s, r) = open(&cmyk_file(16, 16, &inked, 8, &resources), json!({"profileChoice": choice}));
        assert_eq!(r["profileChoice"], json!({"issue": issue, "model": "cmyk", "choice": choice}), "{r}");
        let color = path_of(&s.doc().unwrap().doc.layers[0].children().unwrap()[0]).1;
        assert_eq!(color, vectorcraft_color::Color::cmyk(0.0, 1.0, 0.5, 0.0), "{issue}");
    }
}

/// An RGB profile assigned as a file without one opens leaves the numbers of a solid color shape as they
/// are, as it does those of a layer's pixels.
#[test]
fn an_assigned_profile_keeps_the_numbers_of_a_solid_color_shape() {
    use super::tests_psdread::near;
    // The open puts the assigned profile in use for the whole process.
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::an_assigned_profile_keeps_the_numbers_of_a_solid_color_shape") {
        return;
    }
    let layers = [layer("Pixels", [0, 0, 2, 2], [200, 40, 90, 255]), shape_of("Shape", &CRIMSON)];
    let p = json!({"profileChoice": "assign", "assignProfile": vectorcraft_color::cms::WIDE_GAMUT_RGB});
    let (s, r) = open(&file(16, 16, &layers, 8, false, false), p);
    assert_eq!(r["profileChoice"], json!({"issue": "missing", "model": "rgb", "choice": "assign"}), "{r}");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.len(), 2);
    for l in &d.layers {
        let got = numbers_of(d, &l.children().unwrap()[0]);
        assert!(near(got, [200, 40, 90, 255], 1), "{}: {got:?}", name(l));
    }
}

/// When Color Settings change after a file was read, a solid color shape of it opens, and is placed, in
/// the color that the new settings give, with the warnings of the new ones.
#[test]
fn a_solid_color_shape_takes_the_color_settings_in_force_when_it_comes_in() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile};
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::a_solid_color_shape_takes_the_color_settings_in_force_when_it_comes_in") {
        return;
    }
    let f = file_in(16, 16, &[shape_of("Shape", &CRIMSON)], 8, (false, false), 3, &icc_resource(&swapped_rgb_profile()));
    let under = |rgb: &str, rgb_policy| cms::ColorSettings { rgb: rgb.into(), rgb_policy, ..Default::default() };
    let keeps = under(cms::SRGB, cms::Policy::PreserveEmbedded);
    let off = under(cms::SRGB, cms::Policy::Off);
    let wide = under(cms::WIDE_GAMUT_RGB, cms::Policy::PreserveEmbedded);
    let [r, g, b] = cms::Cms::new(&wide).unwrap().srgb_to_rgb([40.0, 200.0, 90.0].map(|v| v / 255.0)).map(|v| (v * 255.0).round() as u8);
    assert!(r.abs_diff(40) > 10, "the spaces differ: {r}, {g}, {b}");
    for (what, before, now, want, warned) in [
        ("to Off", &keeps, &off, [200, 40, 90, 255], 1),
        ("from Off", &off, &keeps, [40, 200, 90, 255], 0),
        ("another working space", &keeps, &wide, [r, g, b, 255], 0),
    ] {
        cms::set_active(before).unwrap();
        let mut read = read_for_open("layers.psd", &f, None, &json!({}), false, false).unwrap();
        read.finish_read().unwrap();
        let mut s = Session::new();
        cms::set_active(now).unwrap();
        assert!(read.read_left(), "{what}");
        read.finish_read().unwrap();
        let r = open_read(&mut s, read).unwrap();
        assert_eq!(r["warnings"].as_array().unwrap().len(), warned, "{what}: {r}");
        let d = &s.doc().unwrap().doc;
        let got = numbers_of(d, &d.layers[0].children().unwrap()[0]);
        assert!(near(got, want, 1), "{what}, opened: {got:?}, not {want:?}");

        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        let p = json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": true});
        cms::set_active(before).unwrap();
        let read = s.prepare_place(&p).unwrap().read().unwrap();
        cms::set_active(now).unwrap();
        let r = s.place_read(read).unwrap();
        let got = numbers_of(&s.doc().unwrap().doc, &placed(&s, &r).children().unwrap()[0]);
        assert!(near(got, want, 1), "{what}, placed: {got:?}, not {want:?}");
    }
}

/// The vector mask of a layer with pixels, and of a group, becomes an opacity mask holding its
/// path: white, clipping to it, or black when it is inverted; switched off when it is disabled, and
/// not linked when it isn't.
#[test]
fn vector_masks_become_opacity_masks_of_their_path() {
    use vectorcraft_color::Color;
    let outline = [square(1, 0.25, 0.25, 0.75, 0.5)];
    for (flags, color, clip, disabled, linked) in [
        (0, Color::WHITE, true, false, true),
        (1, Color::BLACK, false, false, true),
        (2, Color::WHITE, true, false, false),
        (4, Color::WHITE, true, true, true),
    ] {
        let masked = |mut l: L| {
            l.blocks.push((*b"vmsk", vector_mask(flags, false, &outline)));
            l
        };
        let layers = [
            masked(layer("Pixels", [0, 0, 16, 16], [1, 2, 3, 255])),
            group_end(),
            layer("In", [0, 0, 16, 16], [1, 2, 3, 255]),
            masked(group("Group", b"norm")),
        ];
        let (s, r) = open(&file(16, 16, &layers, 8, false, false), json!({}));
        assert_eq!(r["warnings"], json!([]), "{flags}: {r}");
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.layers.len(), 2);
        for l in &d.layers {
            let m = l.extras().mask.as_deref().expect("a mask");
            assert_eq!(path_of(&m.art), ([4.0, 4.0, 12.0, 8.0], color), "{flags} {}", name(l));
            assert_eq!((m.clip, m.disabled, m.linked), (clip, disabled, linked), "{flags} {}", name(l));
        }
    }
}

/// A layer mask and a vector mask show a layer where both do. Where the file stores the two
/// combined, the layer mask on its own is used with the path; the combined one is used when the
/// path can't be read or the layer mask on its own isn't stored.
#[test]
fn a_layer_mask_and_a_vector_mask_combine_once() {
    // The layer mask shows the left half; the vector mask the top half.
    let half = vec![255u8; 8 * 16];
    let top = vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 0.5)]);
    let points = [(4, 4), (12, 4), (4, 12), (12, 12)];
    let quarter = [Some(true), Some(false), Some(false), Some(false)];
    let softer = [Some(true), None, Some(false), Some(false)];
    let masked = |flags: u8, pixels: Vec<u8>, tail: Vec<u8>, user: Option<Vec<u8>>, vector: &[u8]| {
        let mut l = layer("Masked", [0, 0, 16, 16], [1, 2, 3, 255]);
        l.mask = Some(([0, 0, 16, 8], 0, flags, pixels));
        l.mask_tail = tail;
        l.user_mask = user;
        l.blocks.push((*b"vmsk", vector.to_vec()));
        l
    };
    let user = || user_place([0, 0, 16, 8], 0, 0);
    // The combined pixels are stored as 0 over the left half where they must not be used.
    let cases = [
        ("apart", masked(0, half.clone(), vec![0, 0], None, &top), quarter),
        ("both stored", masked(8, vec![0; 8 * 16], user(), Some(half.clone()), &top), quarter),
        // A density of the layer mask, after its place or before it.
        ("density last", masked(8 | 16, vec![0; 8 * 16], [user(), vec![1, 100]].concat(), Some(half.clone()), &top), softer),
        ("density first", masked(8 | 16, vec![0; 8 * 16], [vec![1, 100], user()].concat(), Some(half.clone()), &top), softer),
        ("unreadable path", masked(8, half.clone(), user(), Some(vec![0; 8 * 16]), &top[..20]), [Some(true), Some(false), Some(true), Some(false)]),
        (
            "user mask without a place",
            masked(8 | 16, half.clone(), vec![0; 8], Some(vec![0; 8 * 16]), &top),
            [Some(true), Some(false), Some(true), Some(false)],
        ),
        ("no user mask pixels", masked(8, half.clone(), user(), None, &top), [Some(true), Some(false), Some(true), Some(false)]),
    ];
    for (what, l, want) in cases {
        let (s, r) = open(&file(16, 16, &[l], 8, false, false), json!({}));
        assert_eq!(r["warnings"], json!([]), "{what}: {r}");
        let m = s.doc().unwrap().doc.layers[0].extras().mask.as_deref().expect("a mask");
        assert_eq!(shown_at(&s, m, points), want, "{what}");
    }
    // Without a user mask, the combined pixels are the path's: only the path is used.
    let (s, _) = open(&file(16, 16, &[masked(8, half, vec![0, 0], None, &top)], 8, false, false), json!({}));
    let m = s.doc().unwrap().doc.layers[0].extras().mask.as_deref().unwrap();
    assert_eq!(path_of(&m.art).0, [0.0, 0.0, 16.0, 8.0]);
    // A vector mask that is switched off is left out beside a layer mask that is on.
    let off = vector_mask(4, false, &[square(1, 0.0, 0.0, 1.0, 0.5)]);
    let (s, _) = open(&file(16, 16, &[masked(0, vec![255; 8 * 16], vec![0, 0], None, &off)], 8, false, false), json!({}));
    let m = s.doc().unwrap().doc.layers[0].extras().mask.as_deref().unwrap();
    assert_eq!((m.disabled, shown_at(&s, m, points)), (false, [Some(true), Some(false), Some(true), Some(false)]));
}

/// The densities of a layer mask and of a vector mask make what they hide show in part, over the
/// whole layer; a feather isn't applied, which the warnings say.
#[test]
fn mask_densities_apply_and_feathers_are_said() {
    let top = vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 0.5)]);
    let mask_of = |tail: Vec<u8>, vector: Option<&[u8]>| {
        let mut l = layer("Masked", [0, 0, 16, 16], [1, 2, 3, 255]);
        l.mask = Some(([0, 0, 8, 16], 0, 16, vec![255; 8 * 16]));
        l.mask_tail = tail;
        if let Some(v) = vector {
            l.mask.as_mut().unwrap().2 |= 8;
            l.blocks.push((*b"vmsk", v.to_vec()));
        }
        let (s, r) = open(&file(16, 16, &[l], 8, false, false), json!({}));
        let mask = s.doc().unwrap().doc.layers[0].extras().mask.as_deref().unwrap().clone();
        (s, mask, r["warnings"].clone())
    };
    // The mask's size, and its values in the half it shows and in the half it hides.
    let gray = |s: &Session, m: &vectorcraft_doc::OpacityMask| (pixels_of(s, &m.art).1.dimensions(), mask_values(s, m, [(3, 3), (3, 12)]));
    // A density of 100 of 255 hides that much of 255.
    let softened = ((16, 16), [255, 155]);
    let (s, m, warnings) = mask_of(vec![1, 100], None);
    assert_eq!((gray(&s, &m), warnings), (softened, json!([])), "the layer mask's density");
    let (s, m, warnings) = mask_of(vec![4, 100], Some(&top));
    assert_eq!((gray(&s, &m), warnings), (softened, json!([])), "the vector mask's density");
    // Without its feather, a mask keeps its hard edges: the layer mask's pixels, the vector mask's path.
    let feather = |bit: u8| [&[bit][..], &2.0f64.to_be_bytes()].concat();
    let said = json!(["the mask feather of 1 layer wasn't applied"]);
    let (s, m, warnings) = mask_of(feather(2), None);
    assert_eq!((gray(&s, &m), warnings), (((16, 8), [255, 0]), said.clone()), "the layer mask's feather");
    let (_, m, warnings) = mask_of(feather(8), Some(&top));
    assert_eq!((path_of(&m.art).0, m.clip, warnings), ([0.0, 0.0, 16.0, 8.0], true, said), "the vector mask's feather");
}

/// A mask at a lower density covers its layer's pixels only, and stays unlinked. One of a group
/// covers the canvas; when that needs more memory than allowed, the density isn't applied, which
/// the warnings say, and the layers still come in.
#[test]
fn a_mask_at_a_lower_density_is_as_large_as_its_layer() {
    let mut small = layer("Small", [4, 4, 8, 8], [1, 2, 3, 255]);
    small.mask = Some(([0, 0, 0, 0], 0, 8 | 16, vec![]));
    small.mask_tail = vec![4, 100];
    small.blocks.push((*b"vmsk", vector_mask(2, false, &[square(1, 0.0, 0.0, 0.375, 1.0)])));
    let (s, _) = open(&file(16, 16, &[small], 8, false, false), json!({}));
    let m = s.doc().unwrap().doc.layers[0].extras().mask.as_deref().unwrap();
    let ((x, y), px) = pixels_of(&s, &m.art);
    assert_eq!(((x, y), px.dimensions(), m.linked), ((4.0, 4.0), (4, 4), false));
    assert_eq!((px.get_pixel(1, 1).0[0], px.get_pixel(2, 1).0[0]), (255, 155));
    let mut folder = group("Folder", b"norm");
    folder.mask = Some(([0, 0, 8, 16], 0, 16, vec![255; 8 * 16]));
    folder.mask_tail = vec![1, 100];
    let f = file(16, 16, &[group_end(), layer("In", [0, 0, 4, 4], [1, 2, 3, 255]), folder], 8, false, false);
    // The group's gray mask takes 5 bytes a pixel: 640 for the half it is stored over, 1280 for the canvas.
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for (allowed, clip, said) in
        [(2000, false, vec![]), (700, true, vec!["the mask density of 1 layer wasn't applied: the mask needs more memory than allowed"])]
    {
        let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        assert_eq!(warnings, said, "{allowed}");
        assert_eq!(doc.layers[0].extras().mask.as_deref().map(|m| m.clip), Some(clip), "{allowed}");
    }
    // A small layer mask that fits, beside a vector mask as large as the canvas, which doesn't.
    let mut folder = group("Folder", b"norm");
    folder.mask = Some(([0, 0, 1, 1], 255, 0, vec![0]));
    folder.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
    let f = file(16, 16, &[group_end(), layer("In", [0, 0, 4, 4], [1, 2, 3, 255]), folder], 8, false, false);
    for (allowed, clip, said) in [(2000, true, vec![]), (700, false, vec!["the vector masks of 1 layer weren't applied"])] {
        let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        assert_eq!(warnings, said, "{allowed}");
        assert_eq!(doc.layers[0].extras().mask.as_deref().map(|m| m.clip), Some(clip), "{allowed}");
    }
}

/// A gradient shape without pixels isn't drawn, and neither is a layer clipped to it, also when its
/// path can't be read and the file stores its vector mask drawn.
#[test]
fn a_layer_clipped_to_an_undrawn_shape_with_a_drawn_mask_is_left_out() {
    let mut gradient = layer("Gradient", [0; 4], [0; 4]);
    gradient.blocks.push((*b"GdFl", vec![0; 8]));
    gradient.blocks.push((*b"vmsk", vector_mask(0, false, &[square(7, 0.0, 0.0, 0.5, 0.5)])));
    gradient.mask = Some(([0, 0, 2, 2], 0, 8, vec![255; 4]));
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) };
    let (s, r) = open(&file(4, 4, &[layer("Under", [0, 0, 1, 1], [1, 2, 3, 255]), gradient, clipped], 8, false, false), json!({}));
    assert_eq!(s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"]);
    assert!(r["warnings"].to_string().contains("1 layer clipped to a fill layer that wasn't drawn was left out"), "{r}");
}

/// A shape layer that stores its pixels has its vector mask in them: it comes in as them, without
/// a mask made of the path again. One that stores none is said not to be drawn when it holds a
/// gradient, and so is a stroke that is switched on; a fill that is switched off draws nothing.
#[test]
fn shapes_that_store_pixels_arent_masked_again_and_undrawn_parts_are_said() {
    let outline = [square(1, 0.25, 0.25, 0.75, 0.5)];
    let mut stored = L { rect: [4, 4, 8, 12], rgba: [255, 0, 0, 255], ..solid_shape("Stored", 0, &outline) };
    stored.mask = Some(([4, 4, 8, 12], 0, 8, vec![0; 32]));
    stored.blocks.push((*b"vstk", b"strokeEnabledbool\x01".to_vec()));
    let (s, r) = open(&file(16, 16, &[stored], 8, false, false), json!({}));
    let l = &s.doc().unwrap().doc.layers[0];
    assert_eq!((image_of(&s, l).0, l.extras().mask.is_none(), &r["warnings"]), ((4.0, 4.0), true, &json!([])));
    let mut stroked = solid_shape("Stroked", 0, &outline);
    stroked.blocks.push((*b"vstk", b"strokeEnabledbool\x01fillEnabledbool\x01".to_vec()));
    let mut unfilled = solid_shape("Unfilled", 0, &outline);
    unfilled.blocks.push((*b"vstk", b"strokeEnabledbool\x01fillEnabledbool\x00".to_vec()));
    let mut gradient = layer("Gradient", [0; 4], [0; 4]);
    gradient.blocks.push((*b"vscg", b"GdFl\x00\x00\x00\x10".to_vec()));
    gradient.blocks.push((*b"vmsk", vector_mask(0, false, &outline)));
    let (s, r) = open(&file(16, 16, &[stroked, unfilled, gradient], 8, false, false), json!({}));
    assert_eq!(s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Stroked"]);
    let w = r["warnings"].to_string();
    assert!(w.contains("the strokes of 2 shape layers weren't drawn") && w.contains("1 fill layer was not drawn"), "{w}");
}

/// A layer clipped to a shape shows inside the shape only, and an adjustment layer changes only
/// what its vector mask shows.
#[test]
fn clips_and_adjustments_go_through_vector_masks() {
    let left = || square(1, 0.0, 0.0, 0.5, 1.0);
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) };
    let (s, r) = open(&file(4, 4, &[solid_shape("Shape", 0, &[left()]), clipped], 8, false, false), json!({}));
    let l = &s.doc().unwrap().doc.layers[0];
    assert_eq!((name(l), &r["warnings"]), ("Shape + Clipped", &json!([])));
    let m = l.extras().mask.as_deref().expect("the shape's vector mask");
    assert_eq!((path_of(&m.art).0, m.clip), ([0.0, 0.0, 2.0, 4.0], true));
    assert_eq!(image_of(&s, l).1.dimensions(), (2, 4), "the merge covers the shape, not the canvas");
    let mut invert = adjustment("Invert", b"nvrt", &[]);
    invert.blocks.push((*b"vmsk", vector_mask(0, false, &[left()])));
    let (s, r) = open(&file(4, 1, &[layer("Red", [0, 0, 1, 4], [255, 0, 0, 255]), invert], 8, false, false), json!({}));
    let (cyan, red) = ([0, 255, 255, 255], [255, 0, 0, 255]);
    assert_eq!(row_of(&s, &s.doc().unwrap().doc.layers[0]), [cyan, cyan, red, red], "{r}");
}

/// A layer comp that moves a layer moves its vector mask with it.
#[test]
fn a_layer_comp_moves_the_vector_mask() {
    let mut l = layer("One", [0, 0, 8, 8], [1, 2, 3, 255]);
    l.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 0.25, 0.25)])));
    let offset = D::Obj(vec![("Hrzn", D::Long(3)), ("Vrtc", D::Long(2))]);
    let l = with_comps(l, vec![comp_setting(&[1], vec![("Ofst", offset)])]);
    let f = file_in(16, 16, &[l], 8, (false, false), 3, &comps_resource(&[(1, "Move", "", 2)]));
    let (s, _) = open(&f, json!({"layerComp": 1}));
    let l = &s.doc().unwrap().doc.layers[0];
    let m = l.extras().mask.as_deref().unwrap();
    assert_eq!((image_of(&s, l).0, path_of(&m.art).0), ((3.0, 2.0), [3.0, 2.0, 7.0, 6.0]));
    // A move that would take the path past the coordinate limit leaves the shape where it is.
    let far = D::Obj(vec![("Hrzn", D::Unit(b"#Pxl", crate::MAX_COORD - 3.0)), ("Vrtc", D::Long(0))]);
    let shape = with_comps(solid_shape("Shape", 0, &[square(1, 0.0, 0.0, 0.25, 0.25)]), vec![comp_setting(&[1], vec![("Ofst", far)])]);
    let f = file_in(16, 16, &[shape], 8, (false, false), 3, &comps_resource(&[(1, "Move", "", 2)]));
    let (s, r) = open(&f, json!({"layerComp": 1}));
    assert_eq!(r["warnings"], json!(["1 layer's settings for the layer comp can't be read: it came in as the file stores it"]));
    assert_eq!(path_of(&s.doc().unwrap().doc.layers[0].children().unwrap()[0]).0, [0.0, 0.0, 4.0, 4.0]);
}

/// A solid shape placed with its file's layers is one path of its color, like an opened one.
#[test]
fn a_placed_solid_shape_is_a_path() {
    let f = file(16, 16, &[solid_shape("Shape", 0, &[square(1, 0.25, 0.25, 0.75, 0.5)])], 8, false, false);
    let (s, r) = place(&f, json!({"layers": true}));
    let g = placed(&s, &r.unwrap());
    let shape = &g.children().unwrap()[0];
    let ([left, top, right, bottom], color) = path_of(shape);
    assert_eq!((name(shape), right - left, bottom - top), ("Shape", 8.0, 4.0));
    assert_eq!(color, vectorcraft_color::Color::from_display_rgb([1.0, 0.0, 0.0]));
}

/// A vector mask that can't be read isn't applied when the mask the file draws from it is switched
/// off with the layer mask: the warnings say so, and a solid shape isn't drawn over the canvas.
#[test]
fn an_unreadable_vector_mask_beside_a_disabled_layer_mask_is_said() {
    let unreadable = [square(7, 0.0, 0.0, 0.5, 0.5)];
    let mut pixels = layer("Pixels", [0, 0, 4, 4], [1, 2, 3, 255]);
    pixels.blocks.push((*b"vmsk", vector_mask(0, false, &unreadable)));
    let off = |l: L| L { mask: Some(([0, 0, 2, 2], 0, 2 | 8, vec![255; 4])), ..l };
    let (s, r) = open(&file(4, 4, &[off(pixels), off(solid_shape("Shape", 0, &unreadable))], 8, false, false), json!({}));
    assert_eq!(s.doc().unwrap().doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Pixels"]);
    assert!(r["warnings"].to_string().contains("the vector masks of 2 layers weren't applied"), "{r}");
}

/// A document, the bytes of its images and the warnings, or the error.
type Outcome = std::result::Result<(Value, Vec<Vec<u8>>, Vec<String>), String>;

/// What `loaded` gave.
fn outcome(loaded: Result<Loaded>) -> Outcome {
    let loaded = loaded.map_err(|e| e.to_string())?;
    let images = loaded.doc.images.values().map(|blob| blob.bytes.to_vec()).collect();
    Ok((serde_json::to_value(&loaded.doc).unwrap(), images, loaded.warnings))
}

/// A folder with the file `f`, and its path.
fn on_disk(f: &[u8]) -> (vectorcraft_testkit::TempDir, std::path::PathBuf) {
    let dir = vectorcraft_testkit::TempDir::new("psd-parts");
    let path = dir.join("layers.psd");
    std::fs::write(&path, f).unwrap();
    (dir, path)
}

/// The file `f` read from disk in parts, as [`outcome`] says.
fn read_in_parts(f: &[u8], layers: bool) -> Outcome {
    let (_dir, path) = on_disk(f);
    let file = OpenFile::open(&path).unwrap();
    let opts = LoadOptions { layers, ..LoadOptions::default() };
    let read = outcome(super::load::load_source_with("layers.psd", reader::Source::File(&file), &opts));
    assert!(!file.is_held_whole());
    read
}

/// A PSD or PSB file on disk opens as the same bytes in memory do, whatever its channels are packed
/// with, with its layers or as its merged image, also when it is cut short.
#[test]
fn a_file_on_disk_opens_as_one_in_memory() {
    let in_memory = |f: &[u8], layers| outcome(load_with("layers.psd", f, &LoadOptions { layers, ..LoadOptions::default() }));
    let zipped = |zip| {
        let mut layers = stack();
        for l in &mut layers {
            l.zip = zip;
        }
        layers
    };
    let files = [
        ("raw", file(8, 8, &zipped(None), 8, false, false)),
        ("PackBits", file(8, 8, &zipped(None), 8, true, true)),
        ("ZIP", file(8, 8, &zipped(Some(false)), 16, false, false)),
        ("ZIP with prediction", file(8, 8, &zipped(Some(true)), 32, false, true)),
    ];
    for (what, f) in &files {
        for layers in [true, false] {
            let read = read_in_parts(f, layers);
            assert_eq!(read.as_ref().unwrap().0["layers"].as_array().unwrap().len(), if layers { 4 } else { 1 }, "{what}");
            assert_eq!(read, in_memory(f, layers), "{what}, layers {layers}");
        }
    }
    let (_, whole) = &files[0];
    let merged = whole.len() - 4 * 8 * 8 - 2;
    let rows = whole[merged + 2..].as_chunks::<8>().0.iter();
    let mut packbits = 1u16.to_be_bytes().to_vec();
    packbits.extend(rows.clone().flat_map(|_| 2u16.to_be_bytes()));
    packbits.extend(rows.clone().flat_map(|row| [249, row[0]]));
    let mut compressed = vec![("PackBits", 2 + 32 * 2 + 1, packbits)];
    for (what, method) in [("ZIP", 2u16), ("ZIP with prediction", 3)] {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        for row in rows.clone() {
            let row = if method == 3 { predict(row, 8) } else { row.to_vec() };
            std::io::Write::write_all(&mut z, &row).unwrap();
        }
        let mut image = method.to_be_bytes().to_vec();
        image.extend(z.finish().unwrap());
        compressed.push((what, 2 + (image.len() - 2) / 2, image));
    }
    let raw = in_memory(whole, false).unwrap();
    for (what, cut, image) in compressed {
        let mut f = whole[..merged].to_vec();
        f.extend(image);
        assert_eq!(read_in_parts(&f, false).unwrap(), raw, "{what}");
        assert_eq!(in_memory(&f, false).unwrap(), raw, "{what}");
        f.truncate(merged + cut);
        let error = in_memory(&f, false).unwrap_err();
        assert_eq!(read_in_parts(&f, false).unwrap_err(), error, "{what}, cut short");
    }
    // The first bytes tell the format.
    for len in (6..whole.len()).step_by(7) {
        let cut = &whole[..len];
        assert_eq!(read_in_parts(cut, true), in_memory(cut, true), "cut to {len} bytes");
    }
}

/// Opening the layers of a file leaves its merged image and its large metadata on disk, and so does
/// `document.psdInfo`.
#[test]
fn the_merged_image_is_not_read_for_the_layers() {
    // Metadata of 3 MiB and a byte, padded, before the resource that is read.
    let mut resources = b"8BIM\x04\x24\0\0\0\x30\0\x01".to_vec();
    resources.resize(resources.len() + (3 << 20) + 2, 7);
    resources.extend(comps_resource(&[(1, "Move", "", 2)]));
    let layers = [layer("One", [0, 0, 4, 4], [255, 0, 0, 255]), layer("Two", [4, 4, 8, 8], [0, 255, 0, 255])];
    let f = file_in(1024, 1024, &layers, 8, (false, false), 3, &resources);
    let len = f.len() as u64;
    let (_dir, path) = on_disk(&f);
    let path = path.to_string_lossy();
    let steps = |id: &str| {
        let seen = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
        let reports = seen.clone();
        let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |done, total, what| {
            if what == vectorcraft_doc::source::READ_STEP {
                reports.borrow_mut().push((done, total));
            }
        });
        let mut s = Session::new();
        let run = || s.execute(id, &json!({"path": path})).unwrap();
        let r = vectorcraft_doc::cancel::scope(&vectorcraft_doc::cancel::CancelToken::new(), Some(sink), run);
        (r, seen.take())
    };
    // Every MiB read is reported, and the end of the read as the whole file. The file is checked once more
    // after its profile is told, which reports the end again.
    let (_, opened) = steps("document.open");
    assert_eq!(opened, [(len, len); 2]);
    let (info, told) = steps("document.psdInfo");
    assert_eq!((&info["layers"], &info["layerComps"][0]["name"], told), (&json!(2), &json!("Move"), vec![(len, len)]));
    // A file cut short in its resources, and one whose last resource is cut short, read the same from disk.
    let cut_resource = file_in(8, 8, &layers, 8, (false, false), 3, &resources[..2 << 20]);
    for f in [&f[..2 << 20], &cut_resource] {
        assert_eq!(read_in_parts(f, true), outcome(load_with("layers.psd", f, &LoadOptions::default())));
    }
}

/// The options for layers and slices leave the file on disk, and so do those for its colors.
#[test]
fn the_layer_options_leave_the_file_on_disk() {
    let (_dir, path) = on_disk(&comps_file());
    let path = path.to_string_lossy().into_owned();
    let mut s = Session::new();
    let mut read_whole = |id: &str, p: Value| {
        super::access::FILES_READ.with(|r| r.borrow_mut().clear());
        s.execute(id, &merge(json!({"path": path}), p)).unwrap();
        super::access::FILES_READ.with(|r| r.take())
    };
    for p in [json!({}), json!({"layers": false}), json!({"hiddenLayers": true, "importSlices": false}), json!({"layerComp": 1})] {
        assert_eq!(read_whole("document.open", p.clone()), [""; 0], "{p}");
    }
    assert_eq!(read_whole("document.psdInfo", json!({})), [""; 0]);
    assert_eq!(read_whole("document.open", json!({"colorMode": "cmyk"})), [""; 0]);
}

/// A file larger than Place holds stays on disk whatever part of it is placed, and comes in as from memory.
/// A linked one keeps the size and hash of its file. One that changes while its layers are read places nothing.
#[test]
fn a_large_file_is_placed_from_disk_as_from_memory() {
    let mut f = comps_file();
    // The reader stops at the end of the merged image.
    f.resize(MAX_HELD_DRAWING as usize + 1, 0);
    let (_dir, path) = on_disk(&f);
    let name = path.to_string_lossy().into_owned();
    let placed = |p: Value| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        super::access::FILES_READ.with(|r| r.borrow_mut().clear());
        s.execute("file.place", &p).unwrap();
        let read = super::access::FILES_READ.with(|r| r.take());
        let doc = &s.doc().unwrap().doc;
        let images: Vec<_> = doc.images.iter().map(|(key, blob)| (key.clone(), blob.bytes.to_vec())).collect();
        (read, serde_json::to_value(&doc.layers).unwrap(), images)
    };
    let data = vectorcraft_format::base64_encode(&f);
    for p in [json!({"link": false}), json!({"layers": true}), json!({"layers": true, "hiddenLayers": true, "layerComp": 1})] {
        let (read, objects, images) = placed(merge(json!({"path": name}), p.clone()));
        assert_eq!(read, [""; 0], "{p}");
        let (_, held, held_images) = placed(merge(json!({"name": "layers.psd", "dataBase64": data}), p.clone()));
        assert_eq!(objects, held, "{p}");
        assert!(images == held_images, "{p}: the images differ");
    }

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    super::access::FILES_READ.with(|r| r.borrow_mut().clear());
    s.execute("file.place", &json!({"path": name})).unwrap();
    assert_eq!(super::access::FILES_READ.with(|r| r.take()), [""; 0]);
    let st = s.doc().unwrap();
    let [id] = st.selection.objects[..] else { panic!("one object is placed") };
    let NodeKind::Image(image) = &st.doc.node(id).unwrap().kind else { panic!("not an image") };
    let (link, whole) = (image.link.as_ref().unwrap(), crate::cmd::links::link_info(&name, &f));
    assert_eq!((&link.path, link.size, &link.hash), (&whole.path, whole.size, &whole.hash));

    let nodes = st.doc.node_count();
    let job = s.prepare_place(&json!({"path": name, "layers": true})).unwrap().with_file(std::sync::Arc::new(OpenFile::open(&path).unwrap()));
    std::fs::write(&path, comps_file()).unwrap();
    assert_eq!(job.read().err().map(|e| e.to_string()), Some(vectorcraft_doc::source::SourceError::Changed.to_string()));
    assert_eq!(s.doc().unwrap().doc.node_count(), nodes);
}

/// A layer comp reads its settings and the shape's vector mask at their offsets on disk.
#[test]
fn a_layer_comp_reads_its_settings_and_vector_mask_from_disk() {
    let offset = D::Obj(vec![("Hrzn", D::Long(3)), ("Vrtc", D::Long(2))]);
    let shape = solid_shape("Shape", 0, &[square(1, 0.0, 0.0, 0.25, 0.25)]);
    let shape = with_comps(shape, vec![comp_setting(&[1], vec![("Ofst", offset)])]);
    let shaped = file_in(16, 16, &[shape], 8, (false, false), 3, &comps_resource(&[(1, "Move", "", 2)]));
    let opts = LoadOptions { layer_comp: Some(PsdCompChoice::Id(1)), hidden_layers: true, ..LoadOptions::default() };
    for (f, has_shape) in [(comps_file(), false), (shaped, true)] {
        let (_dir, path) = on_disk(&f);
        let file = OpenFile::open(&path).unwrap();
        let read = load::load_source_with("layers.psd", reader::Source::File(&file), &opts);
        assert!(!file.is_held_whole());
        let layers = &read.as_ref().unwrap().doc.layers;
        if has_shape {
            assert_eq!(path_of(&layers[0].children().unwrap()[0]).0, [3.0, 2.0, 7.0, 6.0]);
        } else {
            let visibility = layers.iter().map(|l| (name(l), l.visible)).collect::<Vec<_>>();
            assert_eq!(visibility, [("One", true), ("Two", false)]);
        }
        assert_eq!(outcome(read), outcome(load_with("layers.psd", &f, &opts)));
    }
}

/// PSD info reports a source fault while reading resources, even though it decodes no pixels.
#[test]
fn psd_info_reports_a_file_that_stops_being_readable() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::{READ_STEP, SourceError};

    let mut resources = super::tests_psdread::icc_resource(&vec![0; 2 << 20]);
    resources.extend(comps_resource(&[(1, "Move", "", 2)]));
    let layers = [layer("One", [0, 0, 4, 4], [255, 0, 0, 255])];
    // The merged image leaves room for the resource read to report before the end of the file.
    let f = file_in(512, 512, &layers, 8, (false, false), 3, &resources);
    for cancels in [true, false] {
        let (_dir, path) = on_disk(&f);
        let token = CancelToken::new();
        let (stop, at) = (token.clone(), path.clone());
        let stopped = std::cell::Cell::new(false);
        let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
            if what != READ_STEP || done == total || stopped.replace(true) {
                return;
            }
            if cancels {
                stop.cancel();
            } else {
                std::fs::File::options().write(true).open(&at).unwrap().set_len(1 << 20).unwrap();
            }
        });
        let mut s = Session::new();
        let info = scope(&token, Some(sink), || s.execute("document.psdInfo", &json!({"path": path.to_string_lossy()})));
        let expected = if cancels { crate::EngineError::Cancelled } else { SourceError::Changed.into() };
        assert_eq!(info.unwrap_err().to_string(), expected.to_string());
    }
}

/// PSD info that is canceled while the slices of a file held in memory are read says so.
#[test]
fn psd_info_canceled_in_the_slices_is_a_cancellation() {
    use vectorcraft_doc::cancel::{CancelToken, scope};

    // One slice made by the user, 4 x 4 px, in version 6 of the resource.
    let mut slices = 6u32.to_be_bytes().to_vec();
    slices.extend([0; 16 + 4]);
    for v in [1u32, 1, 0, 2, 0, 1, 0, 0, 4, 4, 0, 0, 0, 0] {
        slices.extend(v.to_be_bytes());
    }
    // No HTML text, an empty cell text, the alignments and the background color.
    slices.extend([0; 1 + 4 + 8 + 4 + 1]);
    let mut resource = [b"8BIM".as_slice(), &1050u16.to_be_bytes(), &[0, 0], &(slices.len() as u32).to_be_bytes()].concat();
    resource.extend(&slices);
    let f = file_in(8, 8, &[layer("One", [0, 0, 4, 4], [255, 0, 0, 255])], 8, (false, false), 3, &resource);
    let tell = || super::psdinfo::tell(vectorcraft_doc::source::Source::Borrowed(&f));
    assert_eq!(tell().unwrap()["slices"], json!(1));

    let token = CancelToken::new();
    token.cancel();
    let canceled = scope(&token, None, tell);
    assert!(matches!(canceled, Err(crate::EngineError::Cancelled)), "{canceled:?}");
}

/// A file that is canceled or changes while its layers are read opens nothing, not its merged image.
#[test]
fn a_layered_file_that_stops_being_readable_opens_nothing() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::SourceError;

    let f = file(1024, 1024, &[layer("One", [0, 0, 1024, 1024], [255, 0, 0, 255])], 8, false, false);
    for cancels in [true, false] {
        let (_dir, path) = on_disk(&f);
        let token = CancelToken::new();
        let (stop, at) = (token.clone(), path.clone());
        let stopped = std::cell::Cell::new(false);
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what != vectorcraft_doc::source::READ_STEP || stopped.replace(true) {
                return;
            }
            if cancels {
                stop.cancel();
            } else {
                std::fs::File::options().write(true).open(&at).unwrap().set_len(1 << 20).unwrap();
            }
        });
        let mut s = Session::new();
        let opened = scope(&token, Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy()})));
        let expected = if cancels { crate::EngineError::Cancelled } else { SourceError::Changed.into() };
        assert_eq!(opened.unwrap_err().to_string(), expected.to_string());
        assert_eq!(s.documents().len(), 0);
    }
}

/// A file whose spot plates are damaged, and that changes before its merged image is read in their place, has
/// no layer decoded for the placement.
#[test]
fn a_damaged_spot_file_that_changes_decodes_no_layer_for_the_placement() {
    use std::cell::Cell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::{READ_STEP, SourceError};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
    // Reads `f` for a placement with its layers, and cuts its last 5 bytes off after the report with the number
    // `cut` → the error, the number of reports and that of the layers decoded.
    let read = |f: &[u8], cut: usize| {
        let (_dir, path) = on_disk(f);
        let file = std::sync::Arc::new(OpenFile::open(&path).unwrap());
        let job = s.prepare_place(&json!({"path": path.to_string_lossy(), "layers": true})).unwrap().with_file(file);
        let reports = Rc::new(Cell::new(0));
        let (seen, left) = (Rc::clone(&reports), f.len() as u64 - 5);
        let sink: ProgressSink = Rc::new(move |_, _, what| {
            if what != READ_STEP {
                return;
            }
            seen.set(seen.get() + 1);
            if seen.get() == cut {
                std::fs::File::options().write(true).open(&path).unwrap().set_len(left).unwrap();
            }
        });
        psdlayers::ALPHA_DECODES.set(0);
        let read = scope(&CancelToken::new(), Some(sink), || job.read());
        (read.err().map(|e| e.to_string()), reports.get(), psdlayers::ALPHA_DECODES.get())
    };
    let sound = file(1, 1, &[layer("Red layer", [0, 0, 1, 1], [255, 0, 0, 255])], 8, false, false);
    let (error, _, decoded) = read(&sound, 0);
    assert_eq!(error, None);
    assert_ne!(decoded, 0, "the layer of a file without spot channels is decoded on this thread");

    let f = file_with_damaged_spots();
    let (error, reports, decoded) = read(&f, 0);
    assert_eq!((error, decoded), (None, 0), "the merged image is placed");
    assert!(reports > 3, "{reports} reports");
    // The last report comes after the file was checked.
    for cut in 1..reports {
        let (error, _, decoded) = read(&f, cut);
        assert_eq!((error, decoded), (Some(SourceError::Changed.to_string()), 0), "cut after report {cut}");
    }
}

/// Canceling a disk read in the ZIP decoder reports the cancel and opens nothing.
#[test]
fn canceling_a_zipped_layer_read_opens_nothing() {
    use std::io::Write;
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::READ_STEP;

    const SIDE: i32 = 2048;
    let mut state = 0x1234_5678u32;
    let alpha: Vec<u8> = (0..SIDE * SIDE / 4)
        .flat_map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()
        })
        .collect();
    let mut zip = flate2::write::ZlibEncoder::new(2u16.to_be_bytes().to_vec(), flate2::Compression::default());
    zip.write_all(&alpha).unwrap();
    let zip = zip.finish().unwrap();
    assert!(zip.len() > 3 << 20);

    let layers = [L { zip: Some(false), ..layer("One", [0, 0, SIDE, SIDE], [255, 0, 0, 255]) }];
    let mut f = file(SIDE as u32, SIDE as u32, &layers, 8, false, false);
    // The layer and mask section follows the header and the two empty sections.
    const SECTION: usize = 34;
    let length = |bytes: &[u8], at: usize| u32::from_be_bytes(*bytes[at..].first_chunk().unwrap()) as usize;
    let old_section = length(&f, SECTION);
    let info_len = length(&f, SECTION + 4);
    let mut info = f[SECTION + 8..SECTION + 8 + info_len].to_vec();
    // The four channel entries follow the layer count, bounds and channel count.
    const FIRST_LENGTH: usize = 2 + 16 + 2 + 2;
    // The extra data follows the four channel entries, blend signature and key, and flags.
    const EXTRA_LENGTH: usize = FIRST_LENGTH - 2 + 4 * 6 + 12;
    let start = EXTRA_LENGTH + 4 + length(&info, EXTRA_LENGTH);
    let end = start + (0..4).map(|i| length(&info, FIRST_LENGTH + i * 6)).sum::<usize>();
    let old_alpha = length(&info, FIRST_LENGTH);
    info.truncate(end);
    info.splice(start..start + old_alpha, zip.iter().copied());
    info.resize(info.len().next_multiple_of(2), 0);
    info[FIRST_LENGTH..FIRST_LENGTH + 4].copy_from_slice(&(zip.len() as u32).to_be_bytes());
    let section = [&(info.len() as u32).to_be_bytes()[..], &info, &[0; 4]].concat();
    f.splice(SECTION..SECTION + 4 + old_section, (section.len() as u32).to_be_bytes().into_iter().chain(section));

    let (_dir, path) = on_disk(&f);
    let token = CancelToken::new();
    let stop = token.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
        if what == READ_STEP && done < total && !stop.is_cancelled() {
            stop.cancel();
        }
    });
    super::access::FILES_READ.with(|r| r.borrow_mut().clear());
    let mut s = Session::new();
    let opened = scope(&token, Some(sink), || s.execute("document.open", &json!({"path": path.to_string_lossy()})));
    assert_eq!(opened.unwrap_err().to_string(), crate::EngineError::Cancelled.to_string());
    assert_eq!(s.documents().len(), 0);
    assert_eq!(super::access::FILES_READ.with(|r| r.take()), [""; 0]);
}
