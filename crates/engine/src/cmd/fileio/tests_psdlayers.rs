//! Opening PSD and PSB files with their layers as layers (`document.open`'s `layers` and
//! `hiddenLayers`): names, visibility, opacity, blend modes, groups, layer masks, clipped layers
//! and blend modes VectorCraft lacks merged, 16-bit and PSB files, VectorCraft's own PSD export
//! read back, and damaged files read without a panic. Placing them with their layers as objects
//! (`file.place`'s `layers` and `hiddenLayers`), and `document.psdInfo`.

use craft_psd::path::{PsdKnot, PsdSubpath, VectorMaskBlock};
use serde_json::{Value, json};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Node, NodeKind};

use super::*;

include!("../../tests/support/cmd/fileio/tests_psdlayers.rs");

/// A CMYK document of `w` × `h` pixels at 72 ppi holding `layers` (bottom first, their inks in
/// [`L::inks`]), with image resources `resources`.
fn cmyk_file(w: u32, h: u32, layers: &[L], depth: u16, resources: &[u8]) -> Vec<u8> {
    file_in(w, h, layers, depth, (false, false), 4, resources)
}

/// The warning for one hidden layer left out.
const HIDDEN_1: &str = "1 layer was left out (hidden layers and the layers clipped to them)";

fn open(f: &[u8], p: Value) -> (Session, Value) {
    let mut s = Session::new();
    let r = s.execute("document.open", &merge(json!({"name": "layers.psd", "dataBase64": vectorcraft_format::base64_encode(f)}), p)).unwrap();
    (s, r)
}

fn name(n: &Node) -> &str {
    n.name.as_deref().unwrap_or("")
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

/// A merge whose canvases would need more memory than allowed leaves the layer in the Normal mode,
/// with a warning.
#[test]
fn a_merge_past_the_memory_allowed_leaves_the_layer_normal() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [layer("Bottom", [0, 0, 2, 2], [100, 50, 0, 255]), L { blend: b"lddg", ..layer("Dodge", [2, 2, 4, 4], [100, 100, 100, 255]) }];
    let f = file(4, 4, &layers, 8, false, false);
    // Each 2 × 2 layer fits 128 bytes (16 a pixel), and so does the first canvas of the merge with
    // the layer beside it; the 4 × 4 canvas of both doesn't.
    let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Bottom", BlendMode::Normal), ("Dodge", BlendMode::Normal)]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    // With room for it, the merge is made.
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom + Dodge"]);
    // A merge onto a canvas that already covers the layer holds both: two 4 × 4 canvases take 512
    // bytes, past 300, although the canvas of the two 1 × 1 layers below fits (288 bytes).
    let layers = [
        layer("Bottom", [0, 0, 1, 1], [100, 50, 0, 255]),
        layer("Corner", [3, 3, 4, 4], [0, 50, 100, 255]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 4, 4], [100, 100, 100, 255]) },
    ];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 300, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom", "Corner", "Dodge"]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Bottom + Corner + Dodge"]);
    // A group below whose layers each fit, but whose canvas (4 × 4 with both 1 × 1 layers held, 288
    // bytes) doesn't fit 100: the layers stay, and the layer comes in Normal.
    let layers = [
        group_end(),
        layer("Left", [0, 0, 1, 1], [100, 50, 0, 255]),
        layer("Right", [3, 3, 4, 4], [0, 50, 100, 255]),
        group("Pair", b"norm"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [100, 100, 100, 255]) },
    ];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 100, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Pair", BlendMode::Normal), ("Dodge", BlendMode::Normal)]);
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Left", "Right"]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Pair + Dodge"]);
    // A layer below whose pixels fit (128 bytes) but whose canvas (16 bytes a pixel, 256) doesn't
    // fit 200: the same.
    let layers = [layer("Big", [0, 0, 4, 4], [100, 50, 0, 255]), L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [100, 100, 100, 255]) }];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Big", BlendMode::Normal), ("Dodge", BlendMode::Normal)]);
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    // A clipped layer whose merge doesn't fit (the base's canvas and its transparency, 20 bytes a
    // pixel, beside the clipped layer's canvas, 16: 576 bytes, past 300) comes in unclipped.
    let layers = [layer("Base", [0, 0, 4, 4], [255, 0, 0, 255]), L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 0, 255, 255]) }];
    let f = file(4, 4, &layers, 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 300, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base", "Clipped"]);
    assert_eq!(warnings, ["1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"]);
    let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Clipped"]);
}

/// A merge that can't be made counts nothing that the merges inside it counted: here the merge
/// in a group at half opacity fails inside the outer merge's attempt (the copy of what is below the
/// group takes the room) and succeeds when the group comes in.
#[test]
fn a_merge_that_cant_be_made_counts_only_itself() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        layer("Under", [0, 0, 2, 2], [100, 50, 0, 255]),
        group_end(),
        layer("Inner", [0, 0, 2, 2], [10, 10, 10, 255]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 2, 2], [20, 20, 20, 255]) },
        L { opacity: 128, ..group("Pass", b"pass") },
        L { blend: b"diss", ..layer("Top", [0, 0, 2, 2], [0, 0, 0, 255]) },
    ];
    let (doc, warnings) = psdlayers::import(&file(2, 2, &layers, 8, false, false), false, 150, cms).unwrap().unwrap();
    let got: Vec<(&str, BlendMode)> = doc.layers.iter().map(|l| (name(l), l.blend)).collect();
    assert_eq!(got, [("Under", BlendMode::Normal), ("Pass", BlendMode::Normal), ("Top", BlendMode::Normal)]);
    assert_eq!(doc.layers[1].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Inner + Dodge"]);
    assert_eq!(
        warnings,
        [
            "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them",
            "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed",
        ]
    );
}

/// Layers in modes VectorCraft lacks, one after another, merge onto the canvas the first merge made
/// without copying it: 300 of them over a 64 × 64 canvas (64 KiB) open within an allowance that a
/// copy for each would pass. Merges that need a copy of that canvas each, past the allowance, open
/// the merged image instead.
#[test]
fn merges_onto_a_merge_reuse_its_canvas() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let dodge = |rect: [i32; 4]| L { blend: b"lddg", ..layer("d", rect, [1, 1, 1, 255]) };
    let mut layers = vec![layer("Bottom", [0, 0, 1, 1], [0, 0, 0, 255]), dodge([63, 63, 64, 64])];
    layers.extend((0..300).map(|_| dodge([1, 1, 2, 2])));
    let (doc, warnings) = psdlayers::import(&file(64, 64, &layers, 8, false, false), false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!((doc.layers.len(), warnings.len()), (1, 1), "{warnings:?}");
    assert!(name(&doc.layers[0]).starts_with("Bottom + d + d") && name(&doc.layers[0]).matches(" + d").count() == 301);
    // A Normal layer between each pair: every merge copies the 64 KiB canvas, and 150 of them pass
    // eight times the allowance of 1 MiB.
    let mut layers = vec![layer("Bottom", [0, 0, 1, 1], [0, 0, 0, 255]), dodge([63, 63, 64, 64])];
    for _ in 0..150 {
        layers.extend([layer("n", [1, 1, 2, 2], [1, 1, 1, 255]), dodge([2, 2, 3, 3])]);
    }
    let e = psdlayers::import(&file(64, 64, &layers, 8, false, false), false, 1 << 20, cms).err();
    assert!(e.as_deref().is_some_and(|e| e.contains("take more memory to read than allowed")), "{e:?}");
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

/// A layer with a Knockout value of `knko` and a fill opacity of `fill`.
fn knockout(l: L, knko: u8, fill: u8) -> L {
    let mut l = l;
    l.blocks.push((*b"knko", vec![knko, 0, 0, 0]));
    l.blocks.push((*b"iOpa", vec![fill]));
    l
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

/// A knockout's merge whose canvases would need more memory than allowed leaves the layers apart,
/// with a warning. One at 0 fill beside the painted pixels below it cuts nothing, and stays apart
/// whatever the memory.
#[test]
fn a_knockout_merge_past_the_memory_allowed_leaves_the_layers_apart() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let stack = |cut: [i32; 4]| {
        let layers = [
            group_end(),
            layer("Lower", [0, 0, 2, 2], [255, 0, 0, 255]),
            knockout(layer("Cut", cut, [0, 0, 255, 255]), 1, 0),
            group("Group", b"norm"),
        ];
        file(4, 4, &layers, 8, false, false)
    };
    let names = |doc: &vectorcraft_doc::Document| doc.layers[0].children().unwrap().iter().map(|c| name(c).to_string()).collect::<Vec<_>>();
    let f = stack([1, 1, 3, 3]);
    // Each 2 × 2 layer fits 128 bytes (16 a pixel), but not the canvas of the layer below with the
    // knockout's canvas held beside it.
    let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap().unwrap();
    assert_eq!(names(&doc), ["Lower", "Cut"]);
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(names(&doc), ["Lower + Cut"]);
    assert!(warnings.is_empty(), "{warnings:?}");
    for max_alloc in [128, 1 << 20] {
        let (doc, warnings) = psdlayers::import(&stack([2, 2, 4, 4]), false, max_alloc, cms).unwrap().unwrap();
        assert_eq!(names(&doc), ["Lower", "Cut"], "{max_alloc}");
        assert!(warnings.is_empty(), "{max_alloc}: {warnings:?}");
    }
}

/// A knockout that cuts nothing gives back what drawing the layers below it counted: here a
/// knockout at 0 fill beside a group, whose own knockout doesn't fit 192 bytes while the outer
/// knockout's canvas is held, but merges when the group comes in.
#[test]
fn a_knockout_that_cuts_nothing_doesnt_keep_what_drawing_below_it_counted() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        group_end(),
        group_end(),
        layer("Opaque", [0, 0, 2, 2], [255, 0, 0, 255]),
        knockout(layer("Inner cut", [0, 0, 1, 2], [0, 0, 255, 255]), 1, 0),
        group("Inner", b"norm"),
        knockout(layer("Outer cut", [2, 2, 4, 4], [0, 0, 255, 255]), 1, 0),
        group("Outer", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 192, cms).unwrap().unwrap();
    let outer = doc.layers[0].children().unwrap();
    assert_eq!(outer.iter().map(|c| name(c)).collect::<Vec<_>>(), ["Inner", "Outer cut"], "{warnings:?}");
    assert_eq!(outer[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Opaque + Inner cut"], "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A knockout merge that can't be made leaves the import the whole allowance for reading the layers
/// apart: here the merge decodes 22 layers over one another before the layer beside them makes its
/// canvas too large, which used up nearly all of eight times 64 KiB. The merge has that allowance
/// also after five layers below the group were read, and a knockout at 0 fill over 22 transparent
/// layers, which cuts no paint after they are drawn, leaves the same room.
#[test]
fn a_knockout_merge_not_made_leaves_room_to_read_the_layers() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut layers = vec![group_end()];
    layers.extend((0..22).map(|_| layer("Lower", [0, 0, 32, 32], [255, 0, 0, 255])));
    layers.push(layer("Beside", [0, 64, 32, 96], [0, 255, 0, 255]));
    layers.extend([knockout(layer("Cut", [0, 0, 32, 32], [0, 0, 255, 255]), 1, 0), group("Group", b"norm")]);
    let (doc, warnings) = psdlayers::import(&file(96, 32, &layers, 8, false, false), false, 64 << 10, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().len(), 24, "{warnings:?}");
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    let mut after_five = vec![layer("Outside", [0, 0, 32, 32], [0, 0, 0, 255]); 5];
    after_five.extend(layers);
    let (doc, warnings) = psdlayers::import(&file(96, 32, &after_five, 8, false, false), false, 64 << 10, cms).unwrap().unwrap();
    assert_eq!((doc.layers.len(), doc.layers[5].children().unwrap().len()), (6, 24), "{warnings:?}");
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    let mut layers = vec![group_end()];
    layers.extend((0..22).map(|_| layer("Lower", [0, 0, 32, 32], [255, 0, 0, 0])));
    layers.extend([knockout(layer("Cut", [0, 0, 32, 32], [0, 0, 255, 255]), 1, 0), group("Group", b"norm")]);
    let (doc, warnings) = psdlayers::import(&file(32, 32, &layers, 8, false, false), false, 64 << 10, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().len(), 23, "{warnings:?}");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A hidden knockout in a mode VectorCraft lacks is left out without being drawn, hidden layers
/// asked for: here its pixels are larger than the memory allowed for one image.
#[test]
fn a_hidden_knockout_in_a_mode_vectorcraft_lacks_is_left_out_unread() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [
        group_end(),
        layer("Lower", [0, 0, 2, 2], [255, 0, 0, 255]),
        L { hidden: true, blend: b"diss", ..knockout(layer("Cut", [0, 0, 8, 8], [0, 0, 255, 255]), 1, 255) },
        group("Group", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(8, 8, &layers, 8, false, false), true, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Lower"]);
    assert_eq!(warnings, [HIDDEN_1]);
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

/// The knockout of a layer that another is clipped to isn't applied, also when the clipped layer's
/// merge with it needs more memory than allowed and the two come in apart.
#[test]
fn a_clipping_base_knockout_isnt_applied_when_its_clip_doesnt_fit() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    // The 4 × 4 clipped layer and its 2 × 2 base don't fit 320 bytes together for the clip; the
    // base's knockout merge with the 2 × 2 layer below would.
    let layers = [
        group_end(),
        layer("Lower", [0, 0, 2, 2], [255, 0, 0, 255]),
        knockout(layer("Base", [0, 0, 2, 2], [0, 0, 255, 255]), 1, 0),
        L { clipped: true, ..layer("Clipped", [0, 0, 4, 4], [0, 255, 0, 255]) },
        group("Group", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 320, cms).unwrap().unwrap();
    assert_eq!(doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect::<Vec<_>>(), ["Lower", "Base", "Clipped"], "{warnings:?}");
    assert_eq!(
        warnings,
        ["the knockout of 1 layer wasn't applied", "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"]
    );
}

/// A knockout group that comes in as a layer counts each layer clipped in it once in the warnings,
/// though its layers are also drawn for the knockout: one clipped to a fill that isn't drawn, and
/// one that a merge past the memory allowed leaves unclipped.
#[test]
fn a_knockout_group_that_comes_in_as_a_layer_counts_its_clipped_layers_once() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let empty = L { bare: true, ..layer("Empty", [0, 0, 2, 2], [0, 0, 0, 0]) };
    // A fill whose vector mask can't be read, with a layer clipped to it: neither is drawn.
    let mut soco = vec![0; 8];
    for (key, v) in [(b"Rd  doub", 255.0f64), (b"Grn doub", 0.0), (b"Bl  doub", 51.0)] {
        soco.extend(key);
        soco.extend(v.to_be_bytes());
    }
    let mut outline = layer("Outline", [0, 0, 0, 0], [0; 4]);
    outline.blocks.push((*b"SoCo", soco));
    outline.blocks.push((*b"vsms", vec![0; 8]));
    let on_outline = L { clipped: true, ..layer("On outline", [0, 0, 2, 2], [1, 1, 1, 255]) };
    // Each 2 × 2 layer fits 128 bytes, and so do the two drawn together, but not the merge of the
    // clipped one with the one below.
    let base = layer("Base", [0, 0, 2, 2], [255, 0, 0, 255]);
    let clipped = L { clipped: true, ..layer("Clipped", [0, 0, 2, 2], [0, 0, 255, 255]) };
    for (inner, said) in [
        (vec![outline, on_outline], "1 layer clipped to a fill layer that wasn't drawn was left out"),
        (vec![base, clipped], "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed"),
    ] {
        let mut layers = vec![layer("Outside", [0, 0, 4, 4], [0, 255, 0, 255]), group_end(), empty.clone(), group_end()];
        layers.extend(inner);
        layers.extend([knockout(group("Cut", b"norm"), 1, 255), group("Group", b"norm")]);
        let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Outside", "Group"]);
        assert!(warnings.iter().any(|w| w == said), "{said}: {warnings:?}");
    }
}

/// A pass-through group that draws nothing still counts what its layers count in it, also when it
/// is drawn again inside a group that merges: a knockout above a Multiply layer isn't applied in a
/// pass-through group, though drawn alone it would be.
#[test]
fn a_pass_through_group_that_draws_nothing_still_counts_its_unapplied_knockouts() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let empty = |name: &'static str, blend: &'static [u8; 4]| L { bare: true, blend, ..layer(name, [0, 0, 2, 2], [0, 0, 0, 0]) };
    let layers = [
        layer("Lower", [0, 0, 4, 4], [255, 0, 0, 255]),
        group_end(),
        empty("Empty", b"norm"),
        group_end(),
        empty("Multiplied", b"mul "),
        knockout(empty("Cut", b"norm"), 1, 255),
        knockout(group("Through", b"pass"), 1, 255),
        group("Dissolved", b"diss"),
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Lower + Dissolved"], "{warnings:?}");
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied".to_string(), psdlayers::MERGED_WARNING.replace("{modes}", "Dissolve")]);
}

/// A group that draws nothing is drawn once, however deep the groups like it nest: here each holds
/// a layer that stores no pixels and, above it, the next group, with a knockout. The import walks
/// at most as many layer lists as the file has records, with isolated groups, with groups that
/// alternate with pass-through ones, with pass-through groups inside the outermost one (whose
/// knockouts aren't applied), and with a layer in a mode VectorCraft lacks in each (a merge of
/// nothing, a canvas without pixels).
#[test]
fn groups_that_draw_nothing_are_drawn_once_however_deep_they_nest() {
    const LEVELS: usize = 48;
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let empty = |name: &'static str, blend: &'static [u8; 4]| L { bare: true, blend, ..layer(name, [0, 0, 2, 2], [0, 0, 0, 0]) };
    // Which levels are pass-through groups.
    let none: fn(usize) -> bool = |_| false;
    let odd: fn(usize) -> bool = |k| k % 2 == 1;
    let all: fn(usize) -> bool = |k| k > 0;
    for (case, pass, dissolve, warned) in [
        ("isolated", none, false, vec![]),
        ("alternating", odd, false, vec![]),
        ("pass-through", all, false, vec![format!("the knockout of {} layers wasn't applied", LEVELS - 1)]),
        ("dissolved", none, true, vec![psdlayers::MERGED_WARNING.replace("{modes}", "Dissolve")]),
    ] {
        let mut layers = vec![layer("Outside", [0, 0, 4, 4], [0, 255, 0, 255])];
        for _ in 0..=LEVELS {
            layers.push(group_end());
            if dissolve {
                layers.push(empty("Dissolved", b"diss"));
            }
            layers.push(empty("Empty", b"norm"));
        }
        for k in (0..=LEVELS).rev() {
            let g = group("Group", if pass(k) { b"pass" } else { b"norm" });
            layers.push(if k == 0 { g } else { knockout(g, 1, 255) });
        }
        psdlayers::WALKS.set((0, layers.len()));
        let imported = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 1 << 20, cms);
        let (walked, _) = psdlayers::WALKS.replace((0, usize::MAX));
        let (doc, warnings) = imported.unwrap().unwrap();
        assert!(walked <= layers.len(), "{case}: {walked} walks for {} records", layers.len());
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Outside", "Group"], "{case}");
        let mut expected = warned;
        expected.push(vectorcraft_doc::depth::merged_note());
        assert_eq!(warnings, expected, "{case}");
    }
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

/// An adjustment layer of key `key` with `data`, storing no pixels.
fn adjustment(name: &'static str, key: &[u8; 4], data: &[u8]) -> L {
    L { blocks: vec![(*key, data.to_vec())], ..layer(name, [0, 0, 0, 0], [0; 4]) }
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

/// The layer of a pass-through group's sublayers whose name ends with `end`.
fn sublayer<'d>(folder: &'d Node, end: &str) -> &'d Node {
    let children = folder.children().map(Vec::as_slice).unwrap_or_default();
    let names: Vec<&str> = children.iter().map(|c| name(c)).collect();
    children.iter().find(|c| name(c).ends_with(end)).unwrap_or_else(|| panic!("no sublayer ending with {end} in {names:?}"))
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

/// An adjustment layer whose merge needs more memory than allowed isn't applied: the layers below
/// it stay as they are, with a warning.
#[test]
fn an_adjustment_merge_past_the_memory_allowed_isnt_applied() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [layer("Under", [0, 0, 2, 2], [10, 20, 30, 255]), layer("Beside", [2, 2, 4, 4], [1, 2, 3, 255]), adjustment("Invert", b"nvrt", &[])];
    let f = file(4, 4, &layers, 8, false, false);
    // Each 2 × 2 layer fits 128 bytes; the 4 × 4 canvas of both doesn't.
    let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Beside"]);
    assert_eq!(warnings, ["1 adjustment layer was not applied"]);
    let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Beside + Invert"]);
    assert!(warnings.is_empty(), "{warnings:?}");
    // Clipped: the base's canvas with its shape doesn't fit 300 bytes, so the adjustment is left
    // out rather than applied to everything below.
    let layers = [layer("Base", [0, 0, 4, 4], [10, 20, 30, 255]), L { clipped: true, ..adjustment("Invert", b"nvrt", &[]) }];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 300, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base"]);
    assert_eq!(warnings, ["1 adjustment layer was not applied"]);
    // A layer clipped to an Invert layer whose merge doesn't fit comes in unclipped, and the Invert
    // layer isn't applied to the layers below it.
    let layers = [
        layer("Under", [0, 0, 2, 2], [10, 20, 30, 255]),
        adjustment("Invert", b"nvrt", &[]),
        L { clipped: true, ..layer("Photo", [0, 0, 4, 4], [1, 2, 3, 255]) },
    ];
    let (doc, warnings) = psdlayers::import(&file(4, 4, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under", "Photo"], "{warnings:?}");
    assert!(warnings.iter().any(|w| w == "1 adjustment layer was not applied"), "{warnings:?}");
}

/// An adjustment layer whose layer mask is too large for the memory allowed isn't applied, merged
/// with the layers below it or clipped to one, and the file still opens with its layers.
#[test]
fn an_adjustment_mask_past_the_memory_allowed_isnt_applied() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    // The 100 × 100 mask takes more than 128 bytes; the 1-pixel layer below it doesn't.
    let masked = |clipped: bool| L { clipped, mask: Some(([0, 0, 100, 100], 255, 0, vec![0; 10_000])), ..adjustment("Invert", b"nvrt", &[]) };
    for clipped in [false, true] {
        let f = file(1, 1, &[layer("Under", [0, 0, 1, 1], [10, 20, 30, 255]), masked(clipped)], 8, false, false);
        let (doc, warnings) = psdlayers::import(&f, false, 128, cms).unwrap_or_else(|e| panic!("{clipped}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"], "{clipped}: {warnings:?}");
        assert_eq!(warnings, ["1 adjustment layer was not applied"], "{clipped}");
        // With the memory for it, the mask's black leaves the layer as it was.
        let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Invert"], "{clipped}: {warnings:?}");
        assert!(warnings.is_empty(), "{clipped}: {warnings:?}");
    }
}

/// An adjustment layer's mask is read beside the canvases it changes: a 100 × 1 mask fits 256 bytes
/// alone, but not beside a 6 × 1 canvas, so the layer isn't applied. With the memory for both, it is.
#[test]
fn an_adjustment_mask_counts_the_canvas_it_changes() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let masked = |clipped: bool| L { clipped, mask: Some(([0, 0, 1, 100], 255, 0, vec![255; 100])), ..adjustment("Invert", b"nvrt", &[]) };
    for clipped in [false, true] {
        let f = file(6, 1, &[layer("Under", [0, 0, 1, 6], [10, 20, 30, 255]), masked(clipped)], 8, false, false);
        let (doc, warnings) = psdlayers::import(&f, false, 256, cms).unwrap_or_else(|e| panic!("{clipped}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under"], "{clipped}: {warnings:?}");
        assert_eq!(warnings, ["1 adjustment layer was not applied"], "{clipped}");
        let (doc, warnings) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Invert"], "{clipped}: {warnings:?}");
        assert!(warnings.is_empty(), "{clipped}: {warnings:?}");
    }
}

/// An adjustment layer whose mask is too large to read is left out without stopping the clip or the
/// merge around it: a layer clipped above it still clips to the base, and a layer in a mode
/// VectorCraft lacks above a pass-through group holding it still merges in its mode.
#[test]
fn an_adjustment_mask_too_large_leaves_the_clip_and_merge_around_it() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let masked = |clipped: bool| L { clipped, mask: Some(([0, 0, 100, 100], 255, 0, vec![255; 10_000])), ..adjustment("Invert", b"nvrt", &[]) };
    let layers = [layer("Base", [0, 0, 1, 1], [200, 0, 0, 255]), masked(true), L { clipped: true, ..layer("Photo", [0, 0, 1, 2], [0, 0, 255, 255]) }];
    let (doc, warnings) = psdlayers::import(&file(2, 1, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Photo"], "{warnings:?}");
    assert_eq!(warnings, ["1 adjustment layer was not applied"]);
    // Gray 100 under Linear Dodge's gray 20 gives gray 120.
    let layers = [
        layer("Under", [0, 0, 1, 1], [100, 100, 100, 255]),
        group_end(),
        masked(false),
        group("Folder", b"pass"),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [20, 20, 20, 255]) },
    ];
    let (doc, warnings) = psdlayers::import(&file(1, 1, &layers, 8, false, false), false, 128, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Under + Folder + Dodge"], "{warnings:?}");
    let merged = "layers in blend modes VectorCraft doesn't have (Linear Dodge) were merged with the layers below them";
    assert_eq!(warnings, ["1 adjustment layer was not applied", merged]);
    let Some([c]) = doc.layers[0].children().map(Vec::as_slice) else { panic!("the merged layer holds one image") };
    let NodeKind::Image(img) = &c.kind else { panic!("the merged layer holds an image") };
    let px = craft_image_codecs::decode(&doc.images[&img.key].bytes).unwrap().to_rgba8();
    assert_eq!(px, [120, 120, 120, 255]);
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

/// `layers` in `levels` groups, one inside the other, each with a layer mask that shows only column
/// 1, below Invert in a pass-through group over an opaque layer. A layer in a mode VectorCraft lacks
/// on top merges it all.
fn in_masked_groups(levels: usize, layers: impl IntoIterator<Item = L>) -> Vec<L> {
    let mut all = vec![layer("Under", [0, 0, 1, 3], [10, 20, 30, 255])];
    all.extend(std::iter::repeat_n(group_end(), levels + 1));
    all.extend(layers);
    let masked = L { mask: Some(([0, 1, 1, 2], 0, 0, vec![255])), ..group("Masked", b"norm") };
    all.extend(std::iter::repeat_n(masked, levels));
    all.push(adjustment("Invert", b"nvrt", &[]));
    all.push(group("Folder", b"pass"));
    all.push(L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 3], [0, 0, 0, 255]) });
    all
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

/// What is decoded to find out whether a group's mask hides its layers has an allowance for the
/// whole import. Past it nothing more is decoded for that, the layers are taken to draw, and a
/// warning says so.
#[test]
fn decoding_to_find_what_a_group_mask_hides_is_limited() {
    let photo = || layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255]);
    let holed = || L { alpha: Some(vec![255, 0, 255]), ..photo() };
    let inside = [holed(), holed(), holed(), holed(), photo()];
    let count = inside.len();
    let f = file(3, 1, &in_masked_groups(1, inside), 8, false, false);
    // Each transparency takes 3 bytes: 8 bytes are room for two at most.
    for (allowance, decoded, warned) in [(u64::MAX, count..=count + 2, false), (8, 1..=2, true)] {
        psdlayers::LOOK_DECODES.set(0);
        psdlayers::LOOK_ALLOWANCE.set(allowance);
        let imported = psdlayers::import(&f, false, 1 << 20, |c| [c[0], c[1], c[2]]);
        psdlayers::LOOK_ALLOWANCE.set(u64::MAX);
        let decodes = psdlayers::LOOK_DECODES.get();
        assert!(decoded.contains(&decodes), "{allowance}: {decodes} decodes");
        let (doc, warnings) = imported.unwrap().unwrap();
        assert!(!doc.layers.is_empty(), "{allowance}");
        assert_eq!(warnings.iter().any(|w| w == psdlayers::UNCHECKED_WARNING), warned, "{allowance}: {warnings:?}");
    }
}

/// Whether a group's mask hides its layers is asked for the group and again for the adjustment
/// layers kept below it: a mask whose data is cut short is read for that once, as an intact one is.
#[test]
fn a_damaged_group_mask_is_read_once_to_find_what_it_hides() {
    let layers = in_masked_groups(1, [layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255])]);
    let cut_short = |l: &L| L { mask: l.mask.clone().map(|(rect, default, flags, _)| (rect, default, flags, vec![])), ..l.clone() };
    for layers in [layers.clone(), layers.iter().map(cut_short).collect()] {
        psdlayers::LOOK_MASKS.set(0);
        // A damaged mask may leave the file without layers: only the reads matter here.
        let _ = psdlayers::import(&file(3, 1, &layers, 8, false, false), false, 1 << 20, |c| [c[0], c[1], c[2]]);
        assert_eq!(psdlayers::LOOK_MASKS.get(), 1);
    }
}

/// An import that is canceled stops with an error before it decodes a layer.
#[test]
fn a_canceled_layer_import_decodes_nothing() {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let f = file(3, 1, &in_masked_groups(1, [layer("Photo", [0, 0, 1, 3], [100, 100, 100, 255])]), 8, false, false);
    let token = CancelToken::new();
    token.cancel();
    psdlayers::LOOK_DECODES.set(0);
    let imported = scope(&token, None, || psdlayers::import(&f, false, 1 << 20, |c| [c[0], c[1], c[2]]));
    assert_eq!(imported.err().as_deref(), Some("cancelled"));
    assert_eq!(psdlayers::LOOK_DECODES.get(), 0);

    // An opaque CMYK layer, which nothing asks about before it is drawn.
    let opaque = L { inks: Some([191, 127, 63, 223]), ..layer("Opaque", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let f = cmyk_file(1, 1, &[opaque], 8, &[]);
    psdlayers::ALPHA_DECODES.set(0);
    let imported = scope(&token, None, || psdlayers::import(&f, false, 1 << 20, |c| [c[0], c[1], c[2]]));
    assert_eq!(imported.err().as_deref(), Some("cancelled"));
    assert_eq!(psdlayers::ALPHA_DECODES.get(), 0);
}

/// A transparency is read to find what a group mask hides only when it fits the memory allowed
/// together with the bits made from it.
#[test]
fn the_bits_of_the_shown_pixels_count_against_the_memory_allowed() {
    let mut layers = in_masked_groups(1, [layer("Photo", [0, 0, 1, 100], [100, 100, 100, 255])]);
    // One pixel each, so that both fit where the wide layer doesn't.
    for l in layers.iter_mut().filter(|l| ["Under", "Dodge"].contains(&l.name)) {
        *l = L { blend: l.blend, ..layer(l.name, [0, 0, 1, 1], [10, 20, 30, 255]) };
    }
    let f = file(100, 1, &layers, 8, false, false);
    let reads = |allowed: u64| {
        psdlayers::LOOK_DECODES.set(0);
        // The wide layer is too large to draw either way: only the reads matter here.
        let _ = psdlayers::import(&f, false, allowed, |c| [c[0], c[1], c[2]]);
        psdlayers::LOOK_DECODES.get()
    };
    // The wide layer has 100 bytes of transparency and up to 14 of bits.
    assert_eq!(reads(114), reads(113) + 1);
}

/// Two sets of pixels meet where both have one, whichever columns of the canvas they start at and
/// whether either has all of its place.
#[test]
fn shown_pixels_meet_where_both_have_one() {
    let rows = |pattern: &'static [&'static str]| move |x: usize, y: usize| pattern[y].as_bytes()[x] == b'#';
    let (ring, dot): (&[&str], &[&str]) = (&["###########", "#.........#", "###########"], &["...", ".#.", "..."]);
    let block: &[&str] = &["##", "##"];
    let read = |pattern: &'static [&'static str], left: i64, top: i64| {
        let place = [left, top, left + pattern[0].len() as i64, top + pattern.len() as i64];
        psdlayers::Shown::read(place, rows(pattern)).unwrap()
    };
    let has = |pattern: &'static [&'static str], x: i64, y: i64| {
        let (w, h) = (pattern[0].len() as i64, pattern.len() as i64);
        (0..w).contains(&x) && (0..h).contains(&y) && rows(pattern)(x as usize, y as usize)
    };
    for other in [dot, block, ring] {
        for (left, top) in (-13..=13).flat_map(|left| (-3..=3).map(move |top| (left, top))) {
            let expected = (0..3).any(|y| (0..11).any(|x| has(ring, x, y) && has(other, x - left, y - top)));
            // The same offset from a canvas column that is a multiple of eight, and from one that isn't.
            for at in [-8, 5] {
                let (a, b) = (read(ring, at, 0), read(other, at + left, top));
                assert_eq!((a.meets(&b), b.meets(&a)), (expected, expected), "{other:?} at {left}, {top} from {at}");
            }
        }
    }
    assert!(!read(&["..", ".."], 0, 0).meets(&psdlayers::Shown::solid([0, 0, 2, 2])));
}

/// Damaged Invert, Threshold and Posterize layers, masked and clipped, open without a panic.
#[test]
fn damaged_adjustment_layers_never_panic() {
    let layers = [
        layer("A", [0, 0, 2, 2], [255, 0, 0, 255]),
        L { mask: Some(([0, 0, 1, 1], 0, 0, vec![200])), ..adjustment("Invert", b"nvrt", &[]) },
        L { clipped: true, ..adjustment("Threshold", b"thrs", &[0, 128, 0, 0]) },
        adjustment("Posterize", b"post", &[0, 3, 0, 0]),
    ];
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let good = file(2, 2, &layers, 8, false, false);
    assert!(psdlayers::import(&good, true, 1 << 30, cms).unwrap().is_some());
    for i in 0..good.len() {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            let _ = psdlayers::import(&f, true, 1 << 30, cms);
            let _ = psdlayers::import(&f, false, 64, cms);
        }
    }
    for n in 0..good.len() {
        let _ = psdlayers::import(&good[..n], true, 1 << 30, cms);
    }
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

/// A descriptor's numbers: each key (a 4-character key after a length of 0, a longer one after its
/// length), then `doub` and the value, or for `H   `, `UntF`, `#Ang` and the value.
fn descriptor(values: &[(&[u8], f64)]) -> Vec<u8> {
    let mut d = vec![0; 8];
    for (key, v) in values {
        d.extend(if key.len() == 4 { 0u32 } else { key.len() as u32 }.to_be_bytes());
        d.extend(*key);
        d.extend(if *key == b"H   " { &b"UntF#Ang"[..] } else { b"doub" });
        d.extend(v.to_be_bytes());
    }
    d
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

/// The CMYK image blob `n`, an image object, refers to.
fn cmyk_blob<'d>(d: &'d vectorcraft_doc::Document, n: &Node) -> &'d vectorcraft_doc::ImageBlob {
    let NodeKind::Image(img) = &n.kind else { panic!("{} isn't an image", name(n)) };
    &d.images[&img.key]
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
            let unused = r["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("so its inks show through")).count();
            assert_eq!(unused, notes, "{what}: {r}");
        }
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

/// The generic CMYK profile, and the image resources that embed it in a file (resource 1039).
fn cmyk_profile_resource() -> (std::sync::Arc<[u8]>, Vec<u8>) {
    profile_resource(vectorcraft_color::cms::GENERIC_CMYK)
}

/// The built-in CMYK profile `name`, and the image resources that embed it in a file.
fn profile_resource(name: &str) -> (std::sync::Arc<[u8]>, Vec<u8>) {
    let profile = vectorcraft_color::cms::icc_bytes(name).unwrap();
    let resources = image_resource(&profile);
    (profile, resources)
}

/// The image resources that embed ICC profile `profile` in a file.
fn image_resource(profile: &[u8]) -> Vec<u8> {
    let mut resources = b"8BIM".to_vec();
    resources.extend(1039u16.to_be_bytes());
    resources.extend([0, 0]);
    resources.extend((profile.len() as u32).to_be_bytes());
    resources.extend(profile);
    resources.resize(resources.len().next_multiple_of(2), 0);
    resources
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

/// The copies of the gray profile the layers carry take at most the memory allowed for one image:
/// with room for one and a half, one of two layers carries it, and the other holds the sRGB grays the
/// profile shows (128 as 146 at a gamma of 1.8).
#[test]
fn gray_layers_past_the_profile_allowance_are_srgb() {
    use super::tests_psdread::{gray_profile, icc_resource, near, tagged_png};
    let icc = gray_profile(&[461]);
    let layers = ["One", "Two"].map(|title| layer(title, [0, 0, 1, 1], [128, 0, 0, 255]));
    let f = file_in(1, 1, &layers, 8, (false, false), 1, &icc_resource(&icc));
    let (doc, warnings) = psdlayers::import(&f, false, icc.len() as u64 * 3 / 2, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!((doc.layers.len(), warnings), (2, vec![]));
    for (l, (tagged, gray)) in doc.layers.iter().zip([(true, 128), (false, 146)]) {
        let (stored, px) = tagged_png(cmyk_blob(&doc, &l.children().unwrap()[0]));
        assert!(stored.as_ref() == tagged.then_some(&icc), "{}: the profile", name(l));
        let got = px.get_pixel(0, 0).0;
        assert!(near(got, [gray, gray, gray, 255], 1), "{}: {got:?}, not {gray}", name(l));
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

/// A fill that can't be converted into the file's profile, whose merge needs more memory than
/// allowed, leaves the merge below it with the file's numbers and profile.
#[test]
fn a_merge_not_made_with_an_unconvertible_fill_keeps_the_profile_below() {
    use super::tests_psdread::{icc_resource, one_way_rgb_profile, tagged_png};
    let icc = one_way_rgb_profile();
    let layers = [
        layer("Low", [0, 0, 1, 1], [128, 40, 90, 255]),
        L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 1], [10, 0, 0, 255]) },
        L { blend: b"lddg", blocks: vec![(*b"SoCo", descriptor(&[(b"Gry ", 50.0)]))], ..layer("Fill", [0, 0, 0, 0], [0; 4]) },
    ];
    // The fill's 32 × 32 canvas takes 16,384 bytes, and the merge's another 16,384 beside it.
    let allowed = 20_000;
    assert!(icc.len() < allowed, "the profile fits: {}", icc.len());
    let f = file_in(32, 32, &layers, 8, (false, false), 3, &icc_resource(&icc));
    let (doc, warnings) = psdlayers::import(&f, false, allowed as u64, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Low + Dodge", "Fill"], "{warnings:?}");
    let (stored, px) = tagged_png(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]));
    assert!(stored.as_deref() == Some(&icc[..]), "the merge below keeps the profile");
    assert_eq!(px.get_pixel(0, 0).0, [138, 40, 90, 255]);
}

/// The layer mask of a fill that can't be converted into the file's profile is read once for all the
/// layers clipped to the fill: reading its 1,024 bytes for each of 200 empty ones would take more than
/// the import's allowance, 8 times the 20,000 bytes allowed for one image.
#[test]
fn a_clipping_base_mask_is_read_once_for_its_clipped_layers() {
    use super::tests_psdread::{icc_resource, one_way_rgb_profile};
    let icc = one_way_rgb_profile();
    let mut layers = vec![L {
        blocks: vec![(*b"SoCo", descriptor(&[(b"Gry ", 50.0)]))],
        mask: Some(([0, 0, 32, 32], 0, 0, vec![255; 1024])),
        ..layer("Fill", [0, 0, 0, 0], [0; 4])
    }];
    layers.extend((0..200).map(|_| L { clipped: true, ..layer("Empty", [0, 0, 0, 0], [0; 4]) }));
    let f = file_in(32, 32, &layers, 8, (false, false), 3, &icc_resource(&icc));
    let (doc, warnings) = psdlayers::import(&f, false, 20_000, |c| [c[0], c[1], c[2]]).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Fill"], "{warnings:?}");
}

/// The copies of the RGB profile the layers carry take at most the memory allowed for one image:
/// with room for two and a half, two of four layers carry it, and the others hold sRGB pixels.
#[test]
fn layer_profiles_fit_the_allowance_for_one_image() {
    use super::tests_psdread::{icc_resource, near, swapped_rgb_profile, tagged_png};
    let icc = swapped_rgb_profile();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [60, 90, 120, 150].map(|b| layer("Layer", [0, 0, 1, 1], [200, 40, b, 255]));
    let f = file_in(1, 1, &layers, 8, (false, false), 3, &icc_resource(&icc));
    let tagged = |allowed: usize| {
        let (doc, warnings) = psdlayers::import(&f, false, allowed as u64, cms).unwrap().unwrap();
        assert_eq!((doc.layers.len(), warnings), (4, vec![]));
        let mut tagged = 0;
        for (l, b) in doc.layers.iter().zip([60, 90, 120, 150]) {
            let (stored, px) = tagged_png(cmyk_blob(&doc, &l.children().unwrap()[0]));
            let got = px.get_pixel(0, 0).0;
            if let Some(stored) = stored {
                assert!(stored == icc);
                assert_eq!(got, [200, 40, b, 255]);
                tagged += 1;
            } else {
                assert!(near(got, [40, 200, b, 255], 1), "{got:?} for blue {b}");
            }
        }
        tagged
    };
    assert_eq!(tagged(icc.len() * 5 / 2), 2);
    assert_eq!(tagged(icc.len() * 4), 4);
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
    }
}

/// A CMYK profile that nothing converts into gives one warning when a layer comes in as RGB, and
/// none when the layers keep their inks, a solid color fill's included, though a hidden layer that is
/// left out was drawn as RGB first.
#[test]
fn a_one_way_cmyk_profile_warns_when_a_layer_becomes_rgb() {
    let resources = super::tests_psdread::icc_resource(&super::tests_psdread::one_way_ink_profile());
    let ink = |alpha| L { inks: Some([0, 255, 255, 255]), ..layer("Cyan", [0, 0, 1, 1], [0, 0, 0, alpha]) };
    let color = descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)]);
    let fill = L { blocks: vec![(*b"SoCo", color)], ..layer("Fill", [0, 0, 0, 0], [0; 4]) };
    let (_, r) = open(&cmyk_file(1, 1, &[fill, ink(255)], 8, &resources), json!({}));
    assert_eq!(r["warnings"], json!([]), "kept inks");
    let hidden = L { hidden: true, ..knockout(ink(255), 1, 255) };
    let layers = [group_end(), ink(255), hidden, group("Group", b"norm")];
    let (_, r) = open(&cmyk_file(1, 1, &layers, 8, &resources), json!({"hiddenLayers": true}));
    assert_eq!(r["warnings"], json!([HIDDEN_1]), "a hidden knockout left out");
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
        let inks = L { rect: [0, left, 1, left + 1], clipped: true, ..ink(255) };
        let layers = [gradient.clone(), L { clipped: true, ..red() }, inks];
        let (s, r) = open(&cmyk_file(1, 1, &layers, 8, &resources), json!({}));
        assert_eq!(s.doc().unwrap().doc.layers.len(), 1, "inks at {left}: merged");
        let warnings = r["warnings"].as_array().unwrap();
        let said = warnings.iter().filter(|w| w.as_str() == Some(super::psdread::UNUSABLE_INK_PROFILE)).count();
        assert_eq!(said, want, "inks at {left}: {warnings:?}");
    }
}

/// Every layer kept as inks holds its own copy of the file's profile, which counts against the
/// import's memory allowance (eight times the allowance for one image): as many 1 × 1 layers as
/// that allowance holds, with 4 bytes of inks and a profile each, fit, and one more doesn't.
#[test]
fn kept_inks_count_their_profile_against_the_allowance() {
    let (profile, resources) = cmyk_profile_resource();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers =
        |n: usize| -> Vec<L> { (0..n as i32).map(|x| L { inks: Some([0, 0, 0, 0]), ..layer("Ink", [0, x, 1, x + 1], [0, 0, 0, 255]) }).collect() };
    // Room for one layer's inks and their TIFF, with three copies of the profile.
    let allowed = psdlayers::ink_tiff_bytes(4, profile.len() as u64);
    let fit = (8 * allowed / (profile.len() as u64 + 4)) as usize;
    let file = |n: usize| cmyk_file(n as u32, 1, &layers(n), 8, &resources);
    let (doc, _) = psdlayers::import(&file(fit), false, allowed, cms).unwrap().unwrap();
    assert_eq!(doc.images.values().filter(|b| b.is_cmyk()).count(), 1, "the identical layers share one image");
    assert_eq!(doc.layers.len(), fit);
    let e = psdlayers::import(&file(fit + 1), false, allowed, cms).err();
    assert!(e.as_deref().is_some_and(|e| e.contains("take more memory to read than allowed")), "{e:?}");
}

/// Inks are kept only when they, the TIFF made from them and three copies of the profile fit the
/// allowance for one image together: beside the profiles and the TIFF's headroom, 8 bytes for a
/// 1 × 1 layer and 16 for a fill over a 2 × 1 canvas. Past that, each comes in as RGB.
#[test]
fn kept_inks_and_their_tiff_fit_the_allowance_for_one_image() {
    let (profile, resources) = cmyk_profile_resource();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut fill = layer("Fill", [0, 0, 0, 0], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)])));
    let layers = [fill, L { inks: Some([0, 0, 0, 0]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
    let f = cmyk_file(2, 1, &layers, 8, &resources);
    let kept = |extra: u64| -> Vec<bool> {
        let allowed = 3 * profile.len() as u64 + 16 + (1 << 20) + extra;
        let (doc, _) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        doc.layers.iter().map(|l| cmyk_blob(&doc, &l.children().unwrap()[0]).is_cmyk()).collect()
    };
    assert_eq!(kept(7), [false, false]);
    assert_eq!(kept(8), [false, true]);
    assert_eq!(kept(16), [true, true]);
}

/// The allowance covers the TIFF writer's reservation (its samples, 16 bytes of strip tables per
/// MiB of samples and one more, and 1 MiB of headroom) beside the inks, for samples spanning more
/// than one strip, at either depth.
#[test]
fn kept_inks_allow_for_the_tiff_strip_tables() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let ink = L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 513, 512], [0, 0, 0, 255]) };
        let f = cmyk_file(512, 513, &[ink], depth, &[]);
        let samples = 4 * 512 * 513 * u64::from(depth / 8);
        let allowed = 2 * samples + 16 * (samples / (1 << 20) + 1) + (1 << 20);
        for (limit, kept) in [(allowed - 1, false), (allowed, true)] {
            let (doc, warnings) = psdlayers::import(&f, false, limit, cms).unwrap().unwrap();
            assert_eq!(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]).is_cmyk(), kept, "{depth}: {warnings:?}");
        }
    }
}

/// Opaque layers use Deflate when its growing output fits the allowance, or an uncompressed
/// TIFF when only that writer fits. Both keep the same inks at either depth.
#[test]
fn kept_inks_compress_only_when_the_writer_fits() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let ink = L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 512, 512], [0, 0, 0, 255]) };
        let f = cmyk_file(512, 512, &[ink], depth, &[]);
        let pixel = if depth == 8 { vec![64, 128, 192, 32] } else { [64u16, 128, 192, 32].iter().flat_map(|v| (v * 257).to_ne_bytes()).collect() };
        let expected = pixel.repeat(512 * 512);
        let samples = expected.len() as u64;
        for (allowed, compressed) in [(32 << 20, true), (psdlayers::ink_tiff_bytes(samples, 0), false)] {
            let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
            assert!(warnings.is_empty(), "{depth}: {warnings:?}");
            let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
            assert!(blob.is_cmyk());
            assert_eq!(blob.is_cmyk16(), depth == 16);
            if compressed {
                assert!(blob.bytes.len() < expected.len() / 10, "a solid layer compresses well");
            } else {
                assert!(blob.bytes.len() >= expected.len(), "the TIFF is uncompressed");
            }
            assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), expected);
        }
    }
}

/// PackBits-compressed channels in a CMYK PSB keep all four inks at either depth.
#[test]
fn packbits_cmyk_psb_layers_keep_their_inks() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let ink = L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 2, 3], [0, 0, 0, 255]) };
        let f = file_in(3, 2, &[ink], depth, (true, true), 4, &[]);
        let (doc, warnings) = psdlayers::import(&f, false, 16 << 20, cms).unwrap().unwrap();
        assert!(warnings.is_empty(), "{depth}: {warnings:?}");
        let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
        assert!(blob.is_cmyk());
        assert_eq!(blob.is_cmyk16(), depth == 16);
        let pixel = if depth == 8 { vec![64, 128, 192, 32] } else { [64u16, 128, 192, 32].iter().flat_map(|v| (v * 257).to_ne_bytes()).collect() };
        assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), pixel.repeat(6));
    }
}

/// Memory fallbacks count opaque layers and canvas fills once each, in both warning forms.
/// Transparent layers are RGB without that warning, even when their inks wouldn't fit.
#[test]
fn cmyk_memory_fallbacks_warn_but_transparency_does_not() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut fill = layer("Fill", [0; 4], [0; 4]);
    fill.blocks.push((*b"SoCo", descriptor(&[(b"Cyn ", 0.0), (b"Mgnt", 100.0), (b"Ylw ", 60.0), (b"Blck", 20.0)])));
    let opaque = L { inks: Some([191, 127, 63, 223]), ..layer("Opaque", [0, 0, 1, 1], [0, 0, 0, 255]) };
    let faded = L { rgba: [0, 0, 0, 128], ..opaque.clone() };
    for depth in [8, 16] {
        for (layers, expected) in [
            (vec![faded.clone()], vec![]),
            (vec![opaque.clone(), faded.clone()], vec!["1 CMYK layer came in as RGB: its inks need more memory than allowed"]),
            (vec![fill.clone(), opaque.clone(), faded.clone()], vec!["2 CMYK layers came in as RGB: their inks need more memory than allowed"]),
        ] {
            let (doc, warnings) = psdlayers::import(&cmyk_file(1, 1, &layers, depth, &[]), false, 256, cms).unwrap().unwrap();
            assert_eq!(warnings, expected, "{depth}");
            assert_eq!(doc.layers.len(), layers.len());
            assert!(doc.layers.iter().all(|l| !cmyk_blob(&doc, &l.children().unwrap()[0]).is_cmyk()));
            let faded = cmyk_blob(&doc, &doc.layers.last().unwrap().children().unwrap()[0]);
            assert_eq!(craft_image_codecs::decode(&faded.bytes).unwrap().data()[3], 128);
        }
    }
    let (doc, warnings) =
        psdlayers::import(&file(1, 1, &[layer("RGB", [0, 0, 1, 1], [64, 128, 192, 255])], 8, false, false), false, 256, cms).unwrap().unwrap();
    assert_eq!(doc.layers.len(), 1);
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// When the inks don't fit, the transparency read respects the RGBA path's allowance before
/// allocating a decoded plane.
#[test]
fn cmyk_transparency_is_not_read_past_the_allowance() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for (depth, allowed) in [(8, 9), (16, 14)] {
        let faded = L { inks: Some([191, 127, 63, 223]), ..layer("Faded", [0, 0, 1, 1], [0, 0, 0, 128]) };
        let f = cmyk_file(1, 1, &[faded], depth, &[]);
        psdlayers::ALPHA_DECODES.set(0);
        let e = psdlayers::import(&f, false, allowed - 1, cms).err();
        assert!(e.as_deref().is_some_and(|e| e.contains("too large to read")), "{depth}: {e:?}");
        assert_eq!(psdlayers::ALPHA_DECODES.get(), 0);
        let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        assert_eq!(psdlayers::ALPHA_DECODES.get(), 1);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(doc.layers.len(), 1);
    }
}

/// Hide channel `index` of the first layer in synthetic PSD layer info.
fn hide_channel(f: &mut [u8], info: &[u8], index: usize) {
    let start = f.windows(info.len()).position(|b| b == info).unwrap();
    // After the layer count, bounds and channel count, each entry is a 2-byte id and a 4-byte
    // length. Change the channel's id to an unused id so its samples are no longer read.
    let at = start + 20 + index * 6;
    f[at..at + 2].copy_from_slice(&(-3i16).to_be_bytes());
}

/// An opaque layer keeps its inks without a warning when the native read fits but the RGBA read
/// doesn't, with or without a transparency channel. A transparent layer still needs the RGBA read.
#[test]
fn cmyk_native_read_fits_without_room_for_rgba() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let mut layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1000, 1200], [0, 0, 0, 255]) }];
    let allowed = psdlayers::ink_tiff_bytes(4 * 1200 * 1000, 0);
    for zip in [None, Some(false), Some(true)] {
        layers[0].zip = zip;
        let mut f = cmyk_file(1200, 1000, &layers, 8, &[]);
        for transparency in [true, false] {
            if !transparency {
                hide_channel(&mut f, &layer_info(&layers, 8, false, false), 0);
            }
            let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
            let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
            assert!(blob.is_cmyk(), "{transparency}: {zip:?}");
            assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), [64, 128, 192, 32].repeat(1200 * 1000));
            assert!(warnings.is_empty(), "{transparency}: {zip:?}: {warnings:?}");
        }
    }
    layers[0].rgba[3] = 128;
    for zip in [None, Some(false), Some(true)] {
        layers[0].zip = zip;
        let f = cmyk_file(1200, 1000, &layers, 8, &[]);
        let e = psdlayers::import(&f, false, allowed, cms).err();
        assert!(e.as_deref().is_some_and(|e| e.contains("too large to read")), "{zip:?}: {e:?}");
    }
}

/// ZIP planes retain only the admitted sample bytes, including at sizes where a growing
/// decoder would reserve more. Prediction and raw channels use the same bound.
#[test]
fn zipped_layer_planes_stay_within_the_sample_budget() {
    for depth in [8, 16] {
        for zip in [None, Some(false), Some(true)] {
            let data = channel(191, 1200 * 1000, 1200, depth, false, false, zip);
            let plane = super::psdread::layer_channel(&data, 1000, 1200 * usize::from(depth / 8), false, depth).unwrap();
            let raw = channel(191, 1200 * 1000, 1200, depth, false, false, None);
            assert_eq!(plane, raw[2..], "{depth}: {zip:?}");
            assert!(plane.capacity() <= raw.len() - 2, "the admitted sample bytes cover the retained plane: {depth} {zip:?}");
        }
    }
}

/// ZIP reads stop at the admitted length and reject short or corrupt streams rather than
/// returning a partially initialized plane, with and without prediction.
#[test]
fn zipped_layer_planes_bound_output_and_reject_damaged_data() {
    for zip in [Some(false), Some(true)] {
        let data = channel(191, 4, 4, 8, false, false, zip);
        let plane = super::psdread::layer_channel(&data, 1, 2, false, 8).unwrap();
        assert_eq!(plane, [191, 191]);
        assert!(plane.capacity() <= 2);
        let short = super::psdread::layer_channel(&data, 1, 5, false, 8).unwrap_err();
        assert!(short.contains("cut short"), "{short}");
        let mut corrupt = data;
        corrupt[2] = 0;
        let error = super::psdread::layer_channel(&corrupt, 1, 4, false, 8).unwrap_err();
        assert!(error.contains("can't be read"), "{error}");
    }
}

/// Without a transparency channel, an opaque layer still keeps its inks when they fit, or warns
/// when it comes in as RGB, without reading a transparency plane.
#[test]
fn cmyk_memory_fallback_without_a_transparency_channel() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
    let info = layer_info(&layers, 8, false, false);
    let mut f = cmyk_file(1, 1, &layers, 8, &[]);
    hide_channel(&mut f, &info, 0);
    for (allowed, kept) in [(256, false), (psdlayers::ink_tiff_bytes(4, 0), true)] {
        psdlayers::ALPHA_DECODES.set(0);
        let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
        assert_eq!(psdlayers::ALPHA_DECODES.get(), 0);
        assert_eq!(cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]).is_cmyk(), kept);
        assert_eq!(warnings.is_empty(), kept, "{warnings:?}");
    }
}

/// A missing ink channel takes the RGB path without a memory warning, even under a small allowance.
#[test]
fn cmyk_layer_with_a_missing_ink_channel_is_rgb_without_a_warning() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for depth in [8, 16] {
        let layers = [L { inks: Some([191, 127, 63, 223]), ..layer("Ink", [0, 0, 1, 1], [0, 0, 0, 255]) }];
        let mut f = cmyk_file(1, 1, &layers, depth, &[]);
        // Transparency is entry 0; magenta is entry 2. The RGB path reads a missing channel as
        // zero, which CMYK's inversion turns into full magenta ink before conversion.
        hide_channel(&mut f, &layer_info(&layers, depth, false, false), 2);
        for allowed in [256, 16 << 20] {
            let (doc, warnings) = psdlayers::import(&f, false, allowed, cms).unwrap().unwrap();
            assert!(warnings.is_empty(), "{depth}: {warnings:?}");
            let blob = cmyk_blob(&doc, &doc.layers[0].children().unwrap()[0]);
            assert!(!blob.is_cmyk());
            assert_eq!(craft_image_codecs::decode(&blob.bytes).unwrap().data(), [64, 255, 192, 255]);
        }
    }
}

/// A merge reads RGB without an ink warning. When its canvas doesn't fit, the layers kept apart
/// count once each, after the failed trial's drawing has been rolled back.
#[test]
fn cmyk_memory_warnings_count_only_layers_kept_after_merge_trials() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    for (left, merged) in [(1, true), (100, false)] {
        let lower = L { inks: Some([191, 127, 63, 223]), ..layer("Lower", [0, 0, 1, 1], [0, 0, 0, 255]) };
        let top = L { blend: b"diss", rect: [0, left, 1, left + 1], ..lower.clone() };
        let (doc, warnings) = psdlayers::import(&cmyk_file(101, 1, &[lower, top], 8, &[]), false, 256, cms).unwrap().unwrap();
        assert_eq!(doc.layers.len(), if merged { 1 } else { 2 }, "{warnings:?}");
        let expected = if merged {
            vec![psdlayers::MERGED_WARNING.replace("{modes}", "Dissolve")]
        } else {
            vec![
                "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed".to_string(),
                "2 CMYK layers came in as RGB: their inks need more memory than allowed".to_string(),
            ]
        };
        assert_eq!(warnings, expected);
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

#[test]
fn damaged_layers_never_panic() {
    let mut masked = layer("Masked", [0, 0, 3, 3], [1, 2, 3, 255]);
    // A vector mask of two subpaths, drawn in channel −2, the user mask on its own, and densities.
    masked.mask = Some(([1, 1, 2, 2], 0, 8 | 16, vec![200]));
    masked.mask_tail = [&user_place([1, 1, 2, 2], 0, 0)[..], &[1 | 4, 200, 100]].concat();
    masked.user_mask = Some(vec![90]);
    masked.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0), square(2, 0.25, 0.25, 0.5, 0.5)])));
    let layers = [
        layer("A", [0, 0, 3, 3], [255, 0, 0, 255]),
        group_end(),
        masked,
        solid_shape("Shape", 0, &[square(1, 0.0, 0.0, 0.5, 0.5)]),
        L { clipped: true, ..layer("C", [0, 0, 3, 3], [0, 0, 255, 255]) },
        L { blend: b"lbrn", ..layer("D", [0, 0, 2, 2], [9, 9, 9, 255]) },
        group("G", b"pass"),
    ];
    for (rle, psb) in [(false, false), (true, true)] {
        let good = file(3, 3, &layers, 8, rle, psb);
        let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
        assert!(psdlayers::import(&good, true, 1 << 30, cms).unwrap().is_some());
        for i in 0..good.len() {
            for v in [0, 1, 0x7f, 0x80, 0xff] {
                let mut f = good.clone();
                f[i] = v;
                let _ = psdlayers::import(&f, true, 1 << 30, cms);
                let _ = psdlayers::info(&f);
            }
        }
        for n in 0..good.len() {
            let _ = psdlayers::import(&good[..n], true, 1 << 30, cms);
            let _ = psdlayers::info(&good[..n]);
        }
        // A layer past the memory allowed is refused, not read.
        assert!(psdlayers::import(&good, true, 64, cms).unwrap_err().contains("too large"));
    }
    // Many layers that each fit the memory allowed for one image, but not all together (8 bytes a
    // pixel to read an 8 × 8 layer; 4 a pixel decoded, against 8 times the allowance).
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let many: Vec<L> = (0..20).map(|_| layer("x", [0, 0, 8, 8], [1, 2, 3, 255])).collect();
    assert!(psdlayers::import(&file(8, 8, &many[..16], 8, false, false), false, 512, cms).unwrap().is_some());
    let e = psdlayers::import(&file(8, 8, &many, 8, false, false), false, 512, cms).err();
    assert!(e.as_deref().is_some_and(|e| e.contains("take more memory to read than allowed")), "{e:?}");
    // Looking through those layers' transparency for pixels that draw, below an adjustment layer,
    // takes nothing from the allowance.
    let mut clear: Vec<L> = (0..16).map(|_| layer("x", [0, 0, 8, 8], [1, 2, 3, 0])).collect();
    clear.push(adjustment("Invert", b"nvrt", &[]));
    let opened = psdlayers::import(&file(8, 8, &clear, 8, false, false), false, 512, cms);
    assert!(opened.as_ref().is_ok_and(Option::is_some), "{:?}", opened.err());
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use vectorcraft_color::cms;
    if !crate::tests::in_own_process("cmd::fileio::tests_psdlayers::placed_layers_whose_inks_became_rgb_take_the_cmyk_space_in_force") {
        return;
    }
    /// A file with other bytes once it was read.
    struct Rewritten(Vec<u8>, Vec<u8>, AtomicBool);
    impl AsRef<[u8]> for Rewritten {
        fn as_ref(&self) -> &[u8] {
            if self.2.swap(true, Ordering::Relaxed) { &self.1 } else { &self.0 }
        }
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
    let read = job.with_bytes(std::sync::Arc::new(Rewritten(f, merged, AtomicBool::new(false)))).read().unwrap();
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
    let b = kids[0].geometric_bounds_with(&s.doc().unwrap().doc.symbol_boxes()).unwrap();
    assert!(matches!(kids[0].kind, NodeKind::Path { clipping: true, .. }));
    assert_eq!((b.x0, b.y0, b.x1, b.y1), (46.0, 46.0, 54.0, 54.0), "the clipping path is the canvas");
    assert_eq!(kids[1..].iter().map(|c| name(c)).collect::<Vec<_>>(), ["Bottom", "Over"]);
    assert_eq!(pixels_of(&s, &kids[2]).0, (44.0, 44.0));
    // A hidden layer that reaches past the canvas clips the group too, so showing it later draws
    // only the canvas. Left out, it doesn't.
    let mut hidden = layer("Hidden", [-2, -2, 6, 6], [0, 255, 0, 255]);
    hidden.hidden = true;
    let f = file(8, 8, &[layer("Bottom", [0, 0, 8, 8], [255, 0, 0, 255]), hidden], 8, false, false);
    let (s, r) = place(&f, json!({"layers": true, "hiddenLayers": true}));
    let r = r.unwrap();
    let g = placed(&s, &r);
    assert!(matches!(g.kind, NodeKind::Group { clip: true, .. }), "{r}");
    assert_eq!(g.children().unwrap()[1..].iter().map(|c| (name(c), c.visible)).collect::<Vec<_>>(), [("Bottom", true), ("Hidden", false)]);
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

/// A file whose comps or layer settings are damaged, or cut short, reads without a panic: the comps
/// listed, and the layers as each comp records them.
#[test]
fn damaged_layer_comps_never_panic() {
    let good = comps_file();
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let comp = |id| PsdLayerComp { id, name: String::new(), comment: String::new(), visibility: true, position: true, appearance: true };
    let read = |f: &[u8]| {
        let _ = super::psdcomps::comps(f);
        for id in [1, 2, 3] {
            let _ = psdlayers::import_comp(f, true, Some(&comp(id)), 1 << 30, cms);
        }
    };
    assert_eq!(super::psdcomps::comps(&good).unwrap().len(), 3);
    for i in 0..good.len() {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            read(&f);
        }
    }
    for n in 0..good.len() {
        read(&good[..n]);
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
        let (_, r) = open(&f, json!({"layerComp": 2}));
        assert_eq!(r["warnings"], json!([]));
    }
}

/// A closed rectangle of a vector mask, its edges as fractions of the canvas, combined with what
/// is before it by `operation` (1 add, 2 subtract, 3 intersect, 0 exclude, −1 the same component).
fn square(operation: i16, left: f64, top: f64, right: f64, bottom: f64) -> PsdSubpath {
    let knots = [(left, top), (right, top), (right, bottom), (left, bottom)].map(|p| PsdKnot { linked: true, pre: p, anchor: p, post: p });
    PsdSubpath { closed: true, operation, knots: knots.to_vec() }
}

/// The data of a `vmsk` block: its flags (1 invert, 2 not linked, 4 disabled), whether it starts
/// filled, and its subpaths.
fn vector_mask(flags: u32, full: bool, subpaths: &[PsdSubpath]) -> Vec<u8> {
    VectorMaskBlock { version: 3, flags, path: craft_psd::path::PathData::from_subpaths(subpaths, full) }.to_bytes()
}

/// A solid red fill layer that stores no pixels, shaped by a vector mask.
fn solid_shape(name: &'static str, flags: u32, subpaths: &[PsdSubpath]) -> L {
    let mut l = layer(name, [0; 4], [0; 4]);
    l.blocks.push((*b"SoCo", red()));
    l.blocks.push((*b"vmsk", vector_mask(flags, false, subpaths)));
    l
}

fn red() -> Vec<u8> {
    descriptor(&[(b"redFloat", 1.0), (b"greenFloat", 0.0), (b"blueFloat", 0.0)])
}

/// The mask data fields of the user mask on its own: its flags, default color, and its place as
/// top, left, bottom, right.
fn user_place(rect: [i32; 4], default: u8, flags: u8) -> Vec<u8> {
    let mut d = vec![flags, default];
    d.extend(rect.iter().flat_map(|v| v.to_be_bytes()));
    d
}

/// The box of `n`, a path, as left, top, right, bottom, and its fill color.
fn path_of(n: &Node) -> ([f64; 4], vectorcraft_color::Color) {
    assert!(matches!(n.kind, NodeKind::Path { .. }), "{} isn't a path", name(n));
    let b = n.geometric_bounds().unwrap();
    ([b.x0, b.y0, b.x1, b.y1], n.appearance.fill().and_then(|f| f.paint.color()).unwrap())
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

/// The canvas of a 16 × 16 file, for reading a vector mask alone.
const FRAME: psdvector::Frame = psdvector::Frame { size: (16.0, 16.0), shift: (0.0, 0.0), limit: (1000.0, 1000.0) };

/// The subpaths of a vector mask add, subtract, intersect and exclude in order; one that says −1
/// belongs to the component before it. A first one that subtracts or intersects cuts a full canvas.
#[test]
fn vector_mask_subpaths_combine_as_their_operations_say() {
    // Only in the first square, in both, only in the second, and in neither.
    let points = [(2, 2), (6, 6), (10, 10), (14, 14)];
    let cases = [
        (0, [1, 1], [true, true, true, false]),
        (0, [1, 2], [true, false, false, false]),
        (0, [1, 3], [false, true, false, false]),
        (0, [1, 0], [true, false, true, false]),
        (0, [1, -1], [true, false, true, false]),
        (0, [2, 1], [false, true, true, true]),
        (0, [2, 2], [false, false, false, true]),
        (0, [3, 1], [true, true, true, false]),
        (1, [1, 2], [false, true, true, true]),
    ];
    for (flags, [a, b], want) in cases {
        let data = vector_mask(flags, false, &[square(a, 0.0, 0.0, 0.5, 0.5), square(b, 0.25, 0.25, 0.75, 0.75)]);
        let mask = psdvector::VectorMask::read(&data, FRAME, 255, &mut 100).unwrap().unwrap();
        let (left, top, gray, outside) = mask.gray([0, 0, 16, 16]).unwrap();
        let got = points.map(|(x, y): (i64, i64)| {
            let at = (u32::try_from(x - left), u32::try_from(y - top));
            let v = match at {
                (Ok(x), Ok(y)) if x < gray.width() && y < gray.height() => gray.get_pixel(x, y).0[0],
                _ => outside,
            };
            assert!(matches!(v, 0 | 255), "{flags} {a} {b}: {v} at {x}, {y}");
            v == 255
        });
        assert_eq!(got, want, "flags {flags}, operations {a} and {b}");
    }
}

/// A vector mask without a path hides the layer, unless it starts filled or is inverted. One of
/// another version, cut short, with an unknown operation or a point past the coordinate limit, and
/// one whose subpaths need more knots combined than allowed, can't be read.
#[test]
fn a_vector_mask_that_cant_be_read_is_told_from_an_empty_one() {
    let read = |data: &[u8], allowance: usize| psdvector::VectorMask::read(data, FRAME, 255, &mut { allowance });
    let empty = read(&vector_mask(0, false, &[]), 0).unwrap().expect("an empty path hides the layer");
    assert_eq!(empty.gray([0, 0, 16, 16]).unwrap().3, 0);
    assert!(!empty.is_plain());
    assert!(read(&vector_mask(0, true, &[]), 0).unwrap().is_none());
    assert!(read(&vector_mask(1, false, &[]), 0).unwrap().is_none());
    let one = vector_mask(0, false, &[square(1, 0.0, 0.0, 0.5, 0.5)]);
    assert!(read(&one, 0).unwrap().is_some(), "one component needs no combining");
    let mut version = one.clone();
    version[3] = 2;
    let far = vector_mask(0, false, &[square(1, 0.0, 0.0, 100.0, 0.5)]);
    let operation = vector_mask(0, false, &[square(7, 0.0, 0.0, 0.5, 0.5)]);
    for (what, data) in
        [("version", &version[..]), ("cut short", &one[..one.len() - 26]), ("far", &far), ("operation", &operation), ("no flags", &one[..4])]
    {
        assert!(read(data, 100).is_err(), "{what}");
    }
    let two = vector_mask(0, false, &[square(1, 0.0, 0.0, 0.5, 0.5), square(2, 0.25, 0.25, 0.75, 0.75)]);
    assert!(read(&two, 5).is_err() && read(&two, 100).is_ok());
}

/// A closed subpath of one knot with both handles drawn out is a loop that shows what it encloses.
/// An open one, and a closed one without both handles, encloses nothing.
#[test]
fn a_loop_of_one_knot_is_part_of_the_vector_mask() {
    let anchor = (0.25, 0.25);
    let read = |closed: bool, pre: (f64, f64), post: (f64, f64)| {
        let knot = PsdKnot { linked: false, pre, anchor, post };
        let data = vector_mask(0, false, &[PsdSubpath { closed, operation: 1, knots: vec![knot] }]);
        psdvector::VectorMask::read(&data, FRAME, 255, &mut 100).unwrap().unwrap()
    };
    // From (4, 4) out to (7, 7) and back.
    let mask = read(true, (0.25, 0.75), (0.75, 0.25));
    assert!(mask.is_plain());
    let (left, top, gray, outside) = mask.gray([0, 0, 16, 16]).unwrap();
    assert_eq!((left, top, outside), (4, 4, 0));
    assert_eq!(gray.get_pixel(1, 1).0[0], 255, "the pixel at 5, 5 is inside the loop");
    for (closed, pre, post) in [(false, (0.25, 0.75), (0.75, 0.25)), (true, anchor, anchor), (true, anchor, (0.75, 0.25))] {
        assert!(!read(closed, pre, post).is_plain(), "{closed} {pre:?} {post:?}");
    }
}

/// A merge whose layer has a vector mask too large to read in the memory allowed isn't made: the
/// layers stay apart and keep their masks. Below a layer in a mode VectorCraft lacks, in an
/// isolated and in a pass-through group, and clipped to a layer.
#[test]
fn a_vector_mask_past_the_memory_allowed_leaves_the_merge_unmade() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let folder = |mode: &'static [u8; 4]| {
        let mut g = group("Folder", mode);
        g.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
        g
    };
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let burn = || L { blend: b"lbrn", ..small("Burn") };
    let normal = "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed";
    let unclipped = "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed";
    let cases = [
        ("isolated", vec![group_end(), small("In"), folder(b"norm"), burn()], ["Folder", "Burn"], 0, normal),
        ("pass-through", vec![group_end(), small("In"), folder(b"pass"), burn()], ["Folder", "Burn"], 0, normal),
        ("clipped", vec![small("Base"), group_end(), small("In"), L { clipped: true, ..folder(b"norm") }], ["Base", "Folder"], 1, unclipped),
    ];
    for (what, layers, names, masked, said) in cases {
        let f = file(16, 16, &layers, 8, false, false);
        // The mask's 16 × 16 pixels take 256 bytes; each layer's canvas takes 64.
        let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap_or_else(|e| panic!("{what}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), names, "{what}: {warnings:?}");
        assert_eq!(warnings, [said], "{what}");
        let mask = doc.layers[masked].extras().mask.as_deref().unwrap_or_else(|| panic!("{what}: no mask"));
        assert_eq!(path_of(&mask.art).0, [0.0, 0.0, 16.0, 16.0], "{what}");
        // With the memory for it, the merge is made.
        let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), [names.join(" + ")], "{what}");
    }
    // A pass-through group that draws nothing doesn't need its mask: the merge around it is made.
    let nothing = |name: &'static str| L { bare: true, ..layer(name, [0, 0, 1, 1], [0; 4]) };
    let f = file(16, 16, &[small("Base"), group_end(), nothing("In"), folder(b"pass"), burn()], 8, false, false);
    let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Base + Folder + Burn"], "{warnings:?}");
}

/// A merge that would draw a solid color shape without stored pixels in more memory than allowed
/// isn't made: the shape still comes in as its path. Below and in a mode VectorCraft lacks, in a
/// group, on both sides of a clip, and as a knockout.
#[test]
fn a_shape_past_the_memory_allowed_leaves_the_merge_unmade() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let shape = || solid_shape("Shape", 0, &[square(1, 0.0, 0.0, 1.0, 1.0)]);
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let burn = || L { blend: b"lbrn", ..small("Burn") };
    let normal = "1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed";
    let unclipped = "1 layer clipped to the layer below came in unclipped: the merge needs more memory than allowed";
    let cases = [
        ("below", vec![shape(), burn()], ["Shape", "Burn"], 0, normal),
        ("in the mode", vec![small("Base"), L { blend: b"lbrn", ..shape() }], ["Base", "Shape"], 1, normal),
        ("in a group", vec![group_end(), shape(), group("Folder", b"norm"), burn()], ["Folder", "Burn"], 0, normal),
        ("clip base", vec![shape(), L { clipped: true, ..small("Top") }], ["Shape", "Top"], 0, unclipped),
        ("clipped", vec![small("Base"), L { clipped: true, ..shape() }], ["Base", "Shape"], 1, unclipped),
    ];
    let whole = |mut n: &Node| {
        while let Some(kids) = n.children() {
            n = &kids[0];
        }
        assert_eq!(path_of(n), ([0.0, 0.0, 16.0, 16.0], vectorcraft_color::Color::from_display_rgb([1.0, 0.0, 0.0])));
    };
    for (what, layers, names, at, said) in cases {
        let f = file(16, 16, &layers, 8, false, false);
        // The shape's 16 × 16 pixels take 1,024 bytes; each other layer's canvas takes 64.
        let (doc, warnings) = psdlayers::import(&f, false, 200, cms).unwrap_or_else(|e| panic!("{what}: {e}")).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), names, "{what}: {warnings:?}");
        assert_eq!(warnings, [said], "{what}");
        whole(&doc.layers[at]);
        // With the memory for it, the merge is made.
        let (doc, _) = psdlayers::import(&f, false, 1 << 20, cms).unwrap().unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), [names.join(" + ")], "{what}");
    }
    let layers = [group_end(), small("Lower"), knockout(shape(), 1, 255), group("Group", b"norm")];
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 200, cms).unwrap().unwrap();
    assert_eq!(warnings, ["the knockout of 1 layer wasn't applied"]);
    whole(sublayer(&doc.layers[0], "Shape"));
}

/// A group holding a shape or a mask that never fits the memory allowed isn't drawn again for each
/// merge around it: 40 nested groups, each with a layer in a mode VectorCraft lacks above the next
/// group, walk at most as many layer lists as the file has records.
#[test]
fn groups_past_the_memory_allowed_are_drawn_once_however_deep_they_nest() {
    const LEVELS: usize = 40;
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let all = [square(1, 0.0, 0.0, 1.0, 1.0)];
    let masked = |blend: &'static [u8; 4]| {
        let mut g = group("Masked", blend);
        g.blocks.push((*b"vmsk", vector_mask(0, false, &all)));
        vec![group_end(), small("In"), g]
    };
    // On a canvas 16 pixels wide, the shape takes 1,024 bytes to read and 4,096 for its canvas, and
    // the mask 256; on one 64 pixels wide, the mask takes 4,096. The last case has a layer below the
    // next group in each one.
    for (case, blend, inner, side, allowed, below) in [
        ("a shape in isolated groups", b"norm", vec![solid_shape("Shape", 0, &all)], 16, 200, false),
        ("a shape in pass-through groups", b"pass", vec![solid_shape("Shape", 0, &all)], 16, 200, false),
        ("a shape whose canvas doesn't fit", b"norm", vec![solid_shape("Shape", 0, &all)], 16, 1500, false),
        ("the mask of an isolated group", b"norm", masked(b"norm"), 16, 200, false),
        ("the mask of a pass-through group", b"pass", masked(b"pass"), 16, 200, false),
        ("the mask of a pass-through group above layers", b"pass", masked(b"pass"), 64, 4000, true),
    ] {
        let mut layers = vec![];
        for _ in 0..LEVELS {
            layers.push(group_end());
            layers.extend(below.then(|| small("Below")));
        }
        layers.extend(inner);
        for _ in 0..LEVELS {
            layers.extend([L { blend: b"lbrn", ..small("Burn") }, group("Group", blend)]);
        }
        psdlayers::WALKS.set((0, layers.len()));
        let imported = psdlayers::import(&file(side, side, &layers, 8, false, false), false, allowed, cms);
        let (walked, _) = psdlayers::WALKS.replace((0, usize::MAX));
        let (doc, warnings) = imported.unwrap_or_else(|e| panic!("{case}: {e}, after {walked} walks for {} records", layers.len())).unwrap();
        assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Group"], "{case}: {warnings:?}");
    }
}

/// A group that can't be drawn beside a knockout's canvas is drawn again for a merge that holds
/// less: beside "K", the knockout inside "M" isn't made and leaves pixels for M's mask, which is too
/// large to read; for "Burn" it is made and leaves none.
#[test]
fn a_group_too_large_beside_a_knockout_still_merges_without_it() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let mut masked = group("M", b"norm");
    masked.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
    let layers = [
        group_end(),
        group_end(),
        group_end(),
        small("Lower"),
        knockout(small("Cut"), 1, 0),
        masked,
        group("Folder", b"norm"),
        knockout(small("K"), 1, 255),
        L { blend: b"lbrn", ..small("Burn") },
        group("Outer", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 200, cms).unwrap().unwrap();
    let names: Vec<&str> = doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect();
    assert_eq!(names, ["Folder + K + Burn"], "{warnings:?}");
}

/// The same with the mask of a pass-through group: beside "K", "Top" isn't clipped to "P", whose
/// mask is too large to read; for "Burn" it is, and the two leave no pixels for the mask to hide.
#[test]
fn a_pass_through_mask_too_large_beside_a_knockout_still_merges_without_it() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str| layer(name, [0, 0, 2, 2], [100, 50, 0, 255]);
    let mut pass = group("P", b"pass");
    pass.blocks.push((*b"vmsk", vector_mask(0, false, &[square(1, 0.0, 0.0, 1.0, 1.0)])));
    let layers = [
        group_end(),
        group_end(),
        group_end(),
        layer("Clear", [0, 0, 2, 2], [100, 50, 0, 0]),
        pass,
        L { clipped: true, ..small("Top") },
        group("Folder", b"norm"),
        knockout(small("K"), 1, 255),
        L { blend: b"lbrn", ..small("Burn") },
        group("Outer", b"norm"),
    ];
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 200, cms).unwrap().unwrap();
    let names: Vec<&str> = doc.layers[0].children().unwrap().iter().map(|c| name(c)).collect();
    assert_eq!(names, ["Folder + K + Burn"], "{warnings:?}");
}

/// A pass-through group that can't be drawn beside the copy of what is below it is still drawn
/// alone: "Cut", a knockout at 0 fill between "Left" and "Right", cuts nothing and isn't said.
#[test]
fn a_group_too_large_onto_a_canvas_is_still_drawn_alone() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let small = |name: &'static str, rect: [i32; 4]| layer(name, rect, [100, 50, 0, 255]);
    let layers = [
        group_end(),
        small("Left", [0, 0, 1, 1]),
        small("Right", [0, 15, 1, 16]),
        group_end(),
        small("Middle", [0, 7, 2, 9]),
        knockout(group("Cut", b"pass"), 1, 0),
        group("Folder", b"norm"),
        L { blend: b"lbrn", ..small("Burn", [0, 0, 1, 1]) },
    ];
    // The canvas of "Left" and "Right" takes 256 bytes, and 32 more while it is made; beside a copy
    // of it, the 64 bytes of Middle's canvas don't fit.
    let (doc, warnings) = psdlayers::import(&file(16, 16, &layers, 8, false, false), false, 288, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Folder", "Burn"], "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("knockout")), "{warnings:?}");
}

/// A merge that would read an opaque CMYK layer as RGBA past the memory allowed isn't made when the
/// layer's inks fit: both layers come in with their inks.
#[test]
fn a_cmyk_layer_whose_rgba_read_doesnt_fit_leaves_the_merge_unmade() {
    let cms = |c: [f32; 4]| [c[0], c[1], c[2]];
    let lower = L { inks: Some([191, 127, 63, 223]), ..layer("Lower", [0, 0, 1000, 1200], [0, 0, 0, 255]) };
    let top = L { blend: b"diss", rect: [0, 0, 1, 1], name: "Top", ..lower.clone() };
    let allowed = psdlayers::ink_tiff_bytes(4 * 1200 * 1000, 0);
    let (doc, warnings) = psdlayers::import(&cmyk_file(1200, 1000, &[lower, top], 8, &[]), false, allowed, cms).unwrap().unwrap();
    assert_eq!(doc.layers.iter().map(|l| name(l)).collect::<Vec<_>>(), ["Lower", "Top"], "{warnings:?}");
    assert_eq!(warnings, ["1 layer in blend modes VectorCraft doesn't have came in as Normal: the merge needs more memory than allowed"]);
    let inks: Vec<bool> = doc.layers.iter().map(|l| cmyk_blob(&doc, &l.children().unwrap()[0]).is_cmyk()).collect();
    assert_eq!(inks, [true, true], "each layer keeps its inks");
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

/// The vector masks of the layers that show are read before those of hidden layers and of the
/// layers in hidden groups, which would otherwise use up what the file's masks may take.
#[test]
fn layers_that_show_come_before_hidden_ones() {
    use psdlayers::Item;
    let items = [Item::Group(2, vec![Item::Layer(0), Item::Layer(1)]), Item::Layer(3), Item::Group(5, vec![Item::Layer(4)])];
    assert_eq!(psdlayers::shown_first(&items, &|i| matches!(i, 2 | 4)), [3, 5, 2, 0, 1, 4]);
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
