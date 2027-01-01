use std::sync::Arc;

use craft_geom::Rect;
use image::DynamicImage;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::color_mask::{ColorMask, MaskBackground};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeId, NodeKind};

use super::{APPLY_COLOR_MASK, COLOR_MASK, REMOVE_COLOR_MASK};
use crate::Session;

const WHITE: [u8; 4] = [255, 255, 255, 255];
const RED: [u8; 4] = [200, 0, 0, 255];

fn png(img: DynamicImage) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let __dyn: image::DynamicImage = img;
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// 12 × 10 pixels: white, with a red block from (3, 3) to (9, 7) that holds one white pixel at
/// (6, 5).
fn framed() -> Vec<u8> {
    png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(12, 10, |x, y| {
        let block = (3..9).contains(&x) && (3..7).contains(&y);
        image::Rgba(if block && (x, y) != (6, 5) { RED } else { WHITE })
    })))
}

/// Hide white wherever it is, exactly.
fn hide_white() -> Value {
    json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0})
}

/// A session with `bytes` opened as a document, its image selected.
fn open(bytes: &[u8]) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    (s, id)
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn image_of(d: &Document, id: NodeId) -> ImageObject {
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("an image") };
    (**im).clone()
}

fn mask_of(d: &Document, id: NodeId) -> Option<ColorMask> {
    Document::color_mask_of(d.node(id).unwrap()).cloned()
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// The straight RGBA of pixel (`x`, `y`) of image `id` as `d` draws it, on nothing.
fn drawn(d: &Document, id: NodeId, x: u32, y: u32) -> [u8; 4] {
    drawn_at(d, pixel_at(d, id, x, y))
}

/// Where the center of pixel (`x`, `y`) of image `id` is in `d`.
fn pixel_at(d: &Document, id: NodeId, x: u32, y: u32) -> craft_geom::Point {
    image_of(d, id).xf * craft_geom::Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5)
}

/// The straight RGBA that `d` draws at `at`, on nothing.
fn drawn_at(d: &Document, at: craft_geom::Point) -> [u8; 4] {
    let r = vectorcraft_render::Renderer::new().render_region(d, Rect::new(at.x - 0.5, at.y - 0.5, at.x + 0.5, at.y + 0.5), 1.0, false);
    let px = r.to_straight();
    [px[0], px[1], px[2], px[3]]
}

#[test]
fn the_mask_hides_the_chosen_colors_while_the_pixels_stay() {
    let (mut s, id) = open(&framed());
    let before = (image_of(doc(&s), id), doc(&s).images[&image_of(doc(&s), id).key].bytes.clone(), undo_len(&s));
    assert_eq!(drawn(doc(&s), id, 0, 0), WHITE);
    let r = s.execute(COLOR_MASK, &hide_white()).unwrap();
    assert_eq!(r, json!({"changed": 1, "ids": [id.0], "hidden": 12 * 10 - 6 * 4 + 1}));
    let d = doc(&s);
    assert_eq!(image_of(d, id), before.0, "the image object is as it was");
    assert_eq!(d.images[&before.0.key].bytes, before.1, "its pixels are as they were");
    let m = mask_of(d, id).unwrap();
    assert_eq!((m.from.as_str(), m.background, m.contiguous), (before.0.key.as_str(), MaskBackground::Colors, false));
    assert_eq!(drawn(d, id, 0, 0)[3], 0, "white is hidden");
    assert_eq!(drawn(d, id, 6, 5)[3], 0, "inside the block too");
    assert_eq!(drawn(d, id, 4, 4), RED, "the red shows");
    assert_eq!(undo_len(&s), before.2 + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(mask_of(doc(&s), id), None);
    assert_eq!(drawn(doc(&s), id, 0, 0), WHITE);
}

#[test]
fn the_mask_is_edited_reported_and_removed() {
    let (mut s, id) = open(&framed());
    let r = s.execute(COLOR_MASK, &json!({})).unwrap();
    assert_eq!(
        r,
        json!({"background": "edges", "colors": "#ffffff", "contiguous": true, "match": "distance", "tolerance": 10.0, "softness": 10.0, "masked": false})
    );
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let steps = undo_len(&s);
    // The same settings again: nothing changes.
    assert_eq!(s.execute(COLOR_MASK, &hide_white()).unwrap()["changed"], 0);
    assert_eq!(undo_len(&s), steps, "no undo step");
    // Contiguous: the white inside the block shows again.
    let r = s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#ffffff", "tolerance": 0, "softness": 0})).unwrap();
    assert_eq!(r["changed"], 1);
    assert_eq!((drawn(doc(&s), id, 0, 0)[3], drawn(doc(&s), id, 6, 5)), (0, WHITE));
    let r = s.execute(COLOR_MASK, &json!({})).unwrap();
    assert_eq!(
        r,
        json!({"background": "colors", "colors": "#ffffff", "contiguous": true, "match": "distance", "tolerance": 0.0, "softness": 0.0, "masked": true})
    );
    let steps = undo_len(&s);
    assert_eq!(s.execute(REMOVE_COLOR_MASK, &json!({})).unwrap(), json!({"changed": 1, "ids": [id.0]}));
    assert_eq!(undo_len(&s), steps + 1);
    assert_eq!((mask_of(doc(&s), id), drawn(doc(&s), id, 0, 0)), (None, WHITE));
    // Nothing left to remove: the command is not enabled, and adds no undo step.
    let e = s.execute(REMOVE_COLOR_MASK, &json!({})).unwrap_err();
    assert!(e.to_string().contains("select an image with a color mask"), "{e}");
    assert_eq!(undo_len(&s), steps + 1);
}

#[test]
fn applying_the_mask_makes_it_part_of_the_pixels() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let m = mask_of(doc(&s), id).unwrap();
    let steps = undo_len(&s);
    assert_eq!(s.execute(APPLY_COLOR_MASK, &json!({})).unwrap(), json!({"changed": 1, "ids": [id.0]}));
    let d = doc(&s);
    assert_eq!((image_of(d, id).key, mask_of(d, id)), (m.key.clone(), None));
    let px = craft_image_codecs::decode(&d.images[&m.key].bytes)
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
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(4, 4).0), (0, RED));
    assert_eq!(drawn(d, id, 0, 0)[3], 0);
    assert_eq!(undo_len(&s), steps + 1);
    assert!(s.execute(APPLY_COLOR_MASK, &json!({})).is_err(), "no mask left");
}

/// The bytes of the first `data:image/png;base64,` image in `svg`.
fn svg_image(svg: &str) -> DynamicImage {
    let at = svg.find("data:image/png;base64,").expect("an embedded PNG") + "data:image/png;base64,".len();
    let end = at + svg[at..].find('"').unwrap();
    craft_image_codecs::decode(&vectorcraft_format::base64_decode(&svg[at..end]).unwrap())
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
}

#[test]
fn outputs_write_the_masked_pixels() {
    let (mut s, _) = open(&framed());
    let export =
        |s: &Session, format: &str| crate::cmd::fileio::encode_all(doc(s), format, &json!({"useArtboards": true})).unwrap().files.remove(0).1;
    let (png0, svg0, pdf0, eps0) = (export(&s, "png"), export(&s, "svg"), export(&s, "pdf"), export(&s, "eps"));
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let alpha = |bytes: &[u8]| {
        craft_image_codecs::decode(bytes)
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
            .to_rgba8()
            .get_pixel(0, 0)
            .0[3]
    };
    assert_eq!((alpha(&png0), alpha(&export(&s, "png"))), (255, 0), "PNG");
    let svg_alpha = |bytes: &[u8]| svg_image(std::str::from_utf8(bytes).unwrap()).to_rgba8().get_pixel(0, 0).0[3];
    assert_eq!((svg_alpha(&svg0), svg_alpha(&export(&s, "svg"))), (255, 0), "SVG");
    let has = |bytes: &[u8], what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
    assert!(!has(&pdf0, b"/SMask") && has(&export(&s, "pdf"), b"/SMask"), "PDF: the image with an alpha channel");
    assert!(!has(&eps0, b"/MaskColor") && has(&export(&s, "eps"), b"/MaskColor"), "EPS: the hidden pixels masked out");
}

#[test]
fn the_mask_saves_and_opens_again() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let saved = vectorcraft_format::save_file(doc(&s));
    let back = vectorcraft_format::load(&saved).unwrap();
    assert_eq!(mask_of(&back, id), mask_of(doc(&s), id));
    let m = mask_of(&back, id).unwrap();
    assert_eq!(back.images[&m.key].bytes, doc(&s).images[&m.key].bytes, "the masked pixels are saved with it");
    assert_eq!(back.images[&m.from].bytes, doc(&s).images[&m.from].bytes, "and the image's own");
    assert_eq!(drawn(&back, id, 0, 0)[3], 0);
}

#[test]
fn copy_and_paste_carry_the_mask() {
    let (mut s, _) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    super::super::DECODES.with(|c| c.set(0));
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(super::super::DECODES.with(|c| c.get()), 0, "the masked pixels come along, so nothing is decoded to make them again");
    let id = s.doc().unwrap().selection.objects[0];
    let d = doc(&s);
    let m = mask_of(d, id).expect("the pasted image keeps its mask");
    assert!(m.made_for(&image_of(d, id)) && d.images.contains_key(&m.key), "with its masked pixels");
    assert_eq!(drawn(d, id, 0, 0)[3], 0);
    assert_eq!(drawn(d, id, 4, 4), RED);
}

#[test]
fn new_pixels_take_the_mask_again() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    // Crop Image cuts the image's own pixels, and the masked ones with them.
    let r = s.execute("object.cropImage", &json!({"rect": [0, 0, 6, 5]})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap_or(id.0));
    let d = doc(&s);
    let (im, m) = (image_of(d, id), mask_of(d, id).unwrap());
    assert_eq!(m.from, im.key, "the mask is the cropped pixels'");
    assert_eq!((drawn(d, id, 0, 0)[3], drawn(d, id, 4, 4)), (0, RED));
    // The command with the same settings hides the same of the cropped image: nothing changes.
    let steps = undo_len(&s);
    assert_eq!(s.execute(COLOR_MASK, &hide_white()).unwrap()["changed"], json!(0));
    assert_eq!(undo_len(&s), steps);
    // Pixels put in place by any edit (a link read again) take it too.
    let blue = png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(6, 5, |x, _| image::Rgba(if x < 3 { WHITE } else { [0, 0, 200, 255] }))));
    s.edit("Swap", |d, _| {
        let blob = ImageBlob::png(blue);
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.key = key;
        }
        Ok(())
    })
    .unwrap();
    let d = doc(&s);
    assert_eq!(mask_of(d, id).unwrap().from, image_of(d, id).key);
    assert_eq!((drawn(d, id, 0, 0)[3], drawn(d, id, 4, 0)), (0, [0, 0, 200, 255]));
}

/// 12 × 10 pixels: `back`, with a red block from (3, 3) to (9, 7).
fn on_color(back: [u8; 3]) -> DynamicImage {
    let back = [back[0], back[1], back[2], 255];
    DynamicImage::ImageRgba8(image::RgbaImage::from_fn(12, 10, |x, y| {
        image::Rgba(if (3..9).contains(&x) && (3..7).contains(&y) { RED } else { back })
    }))
}

/// Hide green where it reaches in from an edge.
fn hide_green() -> Value {
    json!({"background": "colors", "colors": "#00ff00", "tolerance": 15, "softness": 0})
}

/// Pixel (`x`, `y`) of the own pixels of image `id`, as its file stores it.
fn own_pixel(d: &Document, id: NodeId, x: usize, y: usize) -> [u8; 4] {
    let (w, _, px) = d.images[&image_of(d, id).key].rgba().unwrap();
    px.as_chunks::<4>().0[y * w as usize + x]
}

/// Recolors change a masked image's colors: the pixels the mask hid stay hidden and the others stay
/// shown, also when the image is cropped later. Undo gives the mask back.
#[test]
fn a_recolor_keeps_the_hidden_pixels_hidden() {
    for (command, params) in [
        ("edit.colors.invert", json!({})),
        ("edit.colors.adjustBalance", json!({"mode": "cmyk", "k": 20, "convert": true})),
        ("edit.colors.toGrayscale", json!({})),
        ("recolor.apply", json!({"map": {"#00ff00": "#0000ff", "#c80000": "#ffff00"}})),
    ] {
        let (mut s, id) = open(&png(on_color([0, 255, 0])));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        let (before, steps) = (doc(&s).clone(), undo_len(&s));
        s.execute(command, &params).unwrap();
        assert_eq!(undo_len(&s), steps + 1, "{command}");
        let d = doc(&s);
        let (im, m) = (image_of(d, id), mask_of(d, id).unwrap());
        assert_ne!(im.key, image_of(&before, id).key, "{command}: recolored");
        assert_eq!(m.from, im.key, "{command}: the mask is the new pixels'");
        assert_eq!(drawn(d, id, 1, 1)[3], 0, "{command}: the background is hidden");
        let block = drawn(d, id, 4, 4);
        assert!(block[3] == 255 && block != RED, "{command}: the block shows, recolored: {block:?}");
        assert_eq!(m.colors, [own_pixel(d, id, 1, 1)].map(|[r, g, b, _]| [r, g, b]), "{command}: the key color is recolored too");

        let r = s.execute("object.cropImage", &json!({"rect": [0, 0, 6, 5]})).unwrap();
        let cropped = NodeId(r["id"].as_u64().unwrap_or(id.0));
        let d = doc(&s);
        assert_eq!((drawn(d, cropped, 1, 1)[3], drawn(d, cropped, 4, 4)[3]), (0, 255), "{command}: cropped");

        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(doc(&s).layers, before.layers, "{command}: undone");
    }
}

/// Convert to Indexed Color keeps the mask's soft edge, though a palette image has none: the pixels
/// shown are the image's new ones, each as transparent as before.
#[test]
fn convert_to_indexed_color_keeps_the_mask_soft() {
    let mut img = on_color([0, 255, 0]).into_rgba8();
    img.put_pixel(2, 4, image::Rgba([90, 255, 0, 255]));
    let (mut s, id) = open(&png(DynamicImage::ImageRgba8(img)));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#00ff00", "tolerance": 15, "softness": 20})).unwrap();
    let soft = drawn(doc(&s), id, 2, 4)[3];
    assert!((1..128).contains(&soft), "partly hidden: {soft}");
    s.execute("edit.colors.toIndexed", &json!({"reduction": "gray", "dither": "none"})).unwrap();
    let d = doc(&s);
    assert_eq!([(1, 1), (2, 4), (4, 4)].map(|(x, y)| drawn(d, id, x, y)[3]), [0, soft, 255]);
    let (w, _, shown) = d.images[&mask_of(d, id).unwrap().key].rgba().unwrap();
    assert_eq!(shown.as_chunks::<4>().0[4 * w as usize + 4], own_pixel(d, id, 4, 4), "the image's new color");
}

/// `img` masked with `mask` and then recolored with each of `maps` in turn: its document and image.
fn masked_then_recolored(img: image::RgbaImage, mask: &Value, maps: &[Value]) -> (Session, NodeId) {
    let (mut s, id) = open(&png(DynamicImage::ImageRgba8(img)));
    s.execute(COLOR_MASK, mask).unwrap();
    for map in maps {
        s.execute("recolor.apply", &json!({"map": map})).unwrap();
    }
    (s, id)
}

/// The straight RGBA of the pixels that image `id` shows through its mask, row by row, with their
/// width.
fn shown_pixels(d: &Document, id: NodeId) -> (usize, Vec<[u8; 4]>) {
    let (w, _, px) = d.images[&mask_of(d, id).unwrap().key].rgba().unwrap();
    (w as usize, px.as_chunks::<4>().0.to_vec())
}

/// A one-pixel green background around a red ring around an island of the same green, 20 × 20.
fn island() -> image::RgbaImage {
    image::RgbaImage::from_fn(20, 20, |x, y| {
        let edge = [x, y, 19 - x, 19 - y].into_iter().min().unwrap();
        image::Rgba(if edge == 1 { RED } else { [5, 250, 5, 255] })
    })
}

/// Crop Image cuts the masked pixels as they are: after a recolor, what it leaves of the image shows
/// exactly what it showed before, though the art took the hidden color, the hidden pixels' color
/// moved away from the key color, the crop opens an island that Contiguous keeps, or an edge is
/// soft. The crop is one undo step.
#[test]
fn a_crop_after_a_recolor_shows_the_same_pixels() {
    let mut soft_edge = on_color([0, 255, 0]).into_rgba8();
    soft_edge.put_pixel(2, 4, image::Rgba([90, 255, 0, 255]));
    let soft = json!({"background": "colors", "colors": "#00ff00", "tolerance": 15, "softness": 20});
    let cases = [
        (on_color([0, 255, 0]).into_rgba8(), hide_green(), json!({"#c80000": "#00ff00"}), [0, 0, 6, 5]),
        (on_color([5, 250, 5]).into_rgba8(), hide_green(), json!({"#05fa05": "#0000ff"}), [0, 0, 6, 5]),
        (island(), hide_green(), json!({"#c80000": "#0000ff"}), [0, 0, 10, 10]),
        (soft_edge, soft, json!({"#c80000": "#00ff00"}), [1, 1, 5, 6]),
    ];
    for (img, mask, map, rect) in cases {
        let (mut s, id) = masked_then_recolored(img, &mask, std::slice::from_ref(&map));
        let (before, steps) = (doc(&s).clone(), undo_len(&s));
        let (w, px) = shown_pixels(&before, id);
        let [x0, y0, cw, ch] = rect;
        let want: Vec<[u8; 4]> = (y0..y0 + ch).flat_map(|y| (x0..x0 + cw).map(move |x| y * w + x)).map(|i| px[i]).collect();
        assert!(want.iter().any(|p| p[3] == 0) && want.iter().any(|p| p[3] == 255), "{map}: part hidden, part shown");

        s.execute("object.cropImage", &json!({"rect": rect})).unwrap();
        assert_eq!(undo_len(&s), steps + 1, "{map}");
        let d = doc(&s);
        assert_eq!(shown_pixels(d, id), (cw, want), "{map}");
        let (m, old) = (mask_of(d, id).unwrap(), mask_of(&before, id).unwrap());
        assert_eq!(m.from, image_of(d, id).key, "{map}: the mask is the cut pixels'");
        assert_eq!(ColorMask { key: old.key.clone(), from: old.from.clone(), ..m }, old, "{map}: with the same settings");

        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(doc(&s).layers, before.layers, "{map}: undone");
    }
}

/// Crop Image that resamples or draws the image (a new resolution, between pixels, turned) treats
/// the masked pixels as the image's own: the hidden ones stay hidden, though the art has their color.
#[test]
fn a_resampled_or_drawn_crop_keeps_the_hidden_pixels_hidden() {
    for (case, turn, params) in [
        ("resampled", 0, json!({"rect": [0, 0, 6, 6], "ppi": 36})),
        ("between pixels", 0, json!({"rect": [0.5, 0.5, 5, 5]})),
        ("between pixels, resampled", 0, json!({"rect": [0.5, 0.5, 5, 5], "ppi": 36})),
        ("turned", 90, json!({"rect": [2, 0, 4, 5]})),
    ] {
        let (mut s, id) = masked_then_recolored(on_color([0, 255, 0]).into_rgba8(), &hide_green(), &[json!({"#c80000": "#00ff00"})]);
        if turn != 0 {
            s.execute("object.rotate", &json!({"angle": turn})).unwrap();
        }
        s.execute("object.cropImage", &params).unwrap();
        let d = doc(&s);
        let (_, shown) = shown_pixels(d, id);
        let (first, last) = (shown[0], shown[shown.len() - 1]);
        // Resampling can leave a trace of the art beside its edge.
        assert!(first[3] < 16, "{case}: the background's corner is hidden: {first:?}");
        assert!(last[3] > 239 && last[1] > 239, "{case}: the block's corner shows in its color: {last:?}");
        assert_eq!(own_pixel(d, id, 0, 0)[3], 255, "{case}: the image keeps the hidden pixels");
        s.execute(REMOVE_COLOR_MASK, &json!({})).unwrap();
        assert_eq!(mask_of(doc(&s), id), None, "{case}");
    }
}

/// Crop Image's trim cuts the image's own clear pixels away, and the masked pixels to the same box.
#[test]
fn trimming_keeps_the_hidden_pixels_hidden() {
    let mut img = on_color([0, 255, 0]).into_rgba8();
    for (x, y, p) in img.enumerate_pixels_mut() {
        if x == 0 || y == 0 {
            p.0[3] = 0;
        }
    }
    let (mut s, id) = masked_then_recolored(img, &hide_green(), &[json!({"#c80000": "#00ff00"})]);
    let r = s.execute("object.cropImage", &json!({"trim": true})).unwrap();
    assert_eq!((&r["trimmed"], &r["width"], &r["height"]), (&json!(true), &json!(11), &json!(9)));
    let (w, shown) = shown_pixels(doc(&s), id);
    assert_eq!(w, 11);
    assert_eq!([(0, 0), (1, 2), (2, 2), (7, 5), (8, 5)].map(|(x, y): (usize, usize)| shown[y * w + x][3]), [0, 0, 255, 255, 0]);
}

/// A hidden pixel of a 16-bit image stays hidden through a crop and a trim however faint it is, also
/// when its alpha is less than one of 255 levels.
#[test]
fn a_crop_keeps_a_faint_16_bit_pixel_hidden() {
    let row = [[0, 0, 0, 0], [65535, 65535, 65535, 1], [51400, 0, 0, 65535], [51400, 0, 0, 65535]];
    let img = png(DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(4, 1, |x, _| image::Rgba(row[x as usize]))));
    for params in [json!({"rect": [1, 0, 3, 1]}), json!({"trim": true})] {
        let (mut s, id) = open(&img);
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 5, "softness": 0})).unwrap();
        s.execute("object.cropImage", &params).unwrap();
        let d = doc(&s);
        let alphas = |key: &str| {
            let img = image::load_from_memory(&d.images[key].bytes).unwrap().into_rgba16();
            img.pixels().map(|p| p.0[3]).collect::<Vec<_>>()
        };
        assert_eq!(alphas(&image_of(d, id).key), [1, 65535, 65535], "{params}: the image's own pixels");
        assert_eq!(alphas(&mask_of(d, id).unwrap().key), [0, 65535, 65535], "{params}: what the mask shows");
    }
}

/// A crop to pixels that are all hidden shows none of them, also after another recolor. A crop to
/// pixels that all show leaves a mask that hides nothing.
#[test]
fn a_crop_to_hidden_or_shown_pixels_alone() {
    let (mut s, id) = masked_then_recolored(island(), &hide_green(), &[json!({"#05fa05": "#0000ff"})]);
    s.execute("object.cropImage", &json!({"rect": [0, 0, 20, 1]})).unwrap();
    let all_hidden = |s: &Session| shown_pixels(doc(s), id).1.iter().all(|p| p[3] == 0);
    assert!(all_hidden(&s), "cropped");
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(own_pixel(doc(&s), id, 0, 0), [255, 255, 0, 255], "recolored");
    assert!(all_hidden(&s), "recolored");

    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.cropImage", &json!({"rect": [2, 2, 10, 10]})).unwrap();
    let d = doc(&s);
    assert_eq!(mask_of(d, id).unwrap().key, image_of(d, id).key, "the island: nothing of it is hidden");
    assert_eq!(drawn(d, id, 0, 0), [0, 0, 255, 255]);
}

/// A recolor recolors each of the mask's colors on its own, as the image's pixels in that color are,
/// and adds none for hidden pixels whose color parts from them.
#[test]
fn each_key_color_is_recolored_on_its_own() {
    let mask = json!({"background": "colors", "colors": "#00ff00, #ffffff", "tolerance": 15, "softness": 0});
    let map = json!({"#00fa00": "#ff00ff", "#ffffff": "#0000ff"});
    let (s, id) = masked_then_recolored(on_color([0, 250, 0]).into_rgba8(), &mask, &[map]);
    let d = doc(&s);
    assert_eq!([(1, 1), (4, 4)].map(|(x, y)| drawn(d, id, x, y)[3]), [0, 255]);
    assert_eq!(mask_of(d, id).unwrap().colors, [[0, 255, 0], [0, 0, 255]]);
}

/// Masked pixels that can't be read can't be cut: the mask is made for the cut pixels from its
/// colors, whether the crop copies the pixels or draws them.
#[test]
fn a_crop_makes_masked_pixels_it_cannot_read_again() {
    for rect in [json!([0, 0, 6, 5]), json!([0.5, 0.5, 5, 4])] {
        let (mut s, id) = open(&png(on_color([0, 255, 0])));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        let masked = mask_of(doc(&s), id).unwrap().key;
        s.edit("Damage", |d, _| {
            let blob = d.images.get_mut(&masked).unwrap();
            let end = blob.bytes.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
            *blob = ImageBlob::png(blob.bytes[..end].to_vec());
            Ok(())
        })
        .unwrap();
        s.execute("object.cropImage", &json!({"rect": rect})).unwrap();
        let (_, shown) = shown_pixels(doc(&s), id);
        assert_eq!((shown[0][3], shown[shown.len() - 1][3]), (0, 255), "{rect}");
    }
}

/// An image whose file has an EXIF orientation is drawn as stored, so its mask hides the pixels as
/// they are stored, before and after a recolor. Masked pixels made when the orientation still
/// turned them are made again by a recolor and by Crop Image.
#[test]
fn an_exif_orientation_does_not_turn_the_mask() {
    let half = image::RgbImage::from_fn(32, 16, |x, _| image::Rgb(if x < 16 { [200, 0, 0] } else { [0, 255, 0] }));
    let mut bytes = Vec::new();
    half.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Jpeg).unwrap();
    // An EXIF segment after the start marker, with one entry: Orientation (0x0112), a short, 3
    // (turned by 180 degrees).
    let tiff = [b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 1, 0x12, 0, 3, 0, 0, 0, 1, 0, 3, 0, 0, 0, 0, 0, 0];
    let segment = [&[0xff, 0xe1, 0, 2 + 6 + tiff.len() as u8][..], b"Exif\0\0", &tiff].concat();
    bytes.splice(2..2, segment);
    assert!(vectorcraft_doc::cmyk::exif_orientation(&bytes).is_some(), "the file has the orientation");
    let blob = ImageBlob::new("image/jpeg", bytes);
    let (mut s, id) = open(&png(DynamicImage::ImageRgb8(half)));
    s.edit("Swap", |d, _| {
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.key = key;
        }
        Ok(())
    })
    .unwrap();
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    let shown = |s: &Session| [4, 28].map(|x| drawn(doc(s), id, x, 4)[3]);
    assert_eq!(shown(&s), [255, 0], "masked");
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(shown(&s), [255, 0], "recolored");

    s.execute("edit.undo", &json!({})).unwrap();
    s.edit("Turn", |d, _| {
        let mask = mask_of(d, id).unwrap();
        let shown = image::load_from_memory(&d.images[&mask.key].bytes).unwrap();
        let turned = ImageBlob::png(png(shown.rotate180()));
        let key = turned.content_key();
        d.images.insert(key.clone(), turned);
        d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(ColorMask { key, ..mask }));
        Ok(())
    })
    .unwrap();
    assert_eq!(shown(&s), [0, 255], "turned");
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!(shown(&s), [255, 0], "made again");

    for rect in [json!([0, 0, 24, 16]), json!([0.5, 0.5, 23, 15])] {
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(shown(&s), [0, 255], "turned");
        s.execute("object.cropImage", &json!({"rect": rect})).unwrap();
        assert_eq!([4, 20].map(|x| drawn(doc(&s), id, x, 4)[3]), [255, 0], "cropped to {rect}");
    }
}

/// A mask that finds its colors in the image, and one whose list of colors a file made longer than
/// a mask takes, keep the pixels they hide hidden; the list stays as it is.
#[test]
fn a_recolor_leaves_colors_the_mask_does_not_use() {
    for (background, colors) in [(MaskBackground::Edges, vec![]), (MaskBackground::Colors, vec![[0, 255, 0]; 17])] {
        let (mut s, id) = open(&png(on_color([0, 255, 0])));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        s.edit("Change", |d, _| {
            let mask = ColorMask { background, colors: colors.clone(), ..mask_of(d, id).unwrap() };
            d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(mask));
            Ok(())
        })
        .unwrap();
        s.execute("edit.colors.invert", &json!({})).unwrap();
        let d = doc(&s);
        assert_eq!((drawn(d, id, 1, 1)[3], drawn(d, id, 4, 4)[3]), (0, 255), "{background:?}");
        assert_eq!(mask_of(d, id).unwrap().colors, colors, "{background:?}");
    }
}

/// Counting the locked objects a recolor would have changed does not make their masks.
#[test]
fn a_locked_masked_image_is_counted_without_making_its_mask() {
    let (mut s, id) = open(&png(on_color([0, 255, 0])));
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    s.execute("edit.duplicate", &json!({})).unwrap();
    s.edit("Lock", |d, _| {
        d.node_mut(id).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let before = mask_of(doc(&s), id);
    super::super::DECODES.with(|c| c.set(0));
    let r = s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!((&r["changed"], &r["notChanged"]["locked"]), (&json!(1), &json!(1)), "{r}");
    assert_eq!(super::super::DECODES.with(|c| c.get()), 3, "only the unlocked copy's own, masked and recolored pixels");
    assert_eq!(mask_of(doc(&s), id), before);
}

/// A color that becomes the mask's key color is not hidden, whether the mask hid pixels before or not.
#[test]
fn a_recolor_into_the_key_color_hides_nothing_more() {
    for back in [[0, 255, 0], [255, 255, 255]] {
        let (mut s, id) = open(&png(on_color(back)));
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#00ff00", "contiguous": false, "tolerance": 0, "softness": 0})).unwrap();
        let hidden = drawn(doc(&s), id, 1, 1)[3];
        s.execute("recolor.apply", &json!({"map": {"#c80000": "#00ff00"}})).unwrap();
        let d = doc(&s);
        assert_eq!(drawn(d, id, 4, 4), [0, 255, 0, 255], "the block, recolored, on {back:?}");
        assert_eq!(drawn(d, id, 1, 1)[3], hidden, "the background {back:?}");
        assert_eq!(mask_of(d, id).unwrap().from, image_of(d, id).key);
    }
}

/// Convert to CMYK leaves an image with pixels a mask hides, and its mask, as they are, however often
/// it runs, so the mask can still be changed. With a mask that hides nothing the image becomes a
/// CMYK image, and the mask's key color is converted with it.
#[test]
fn convert_to_cmyk_leaves_a_masked_image_as_it_is() {
    for (back, cmyk) in [([0, 255, 0], false), ([255, 255, 255], true)] {
        let (mut s, id) = open(&png(on_color(back)));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        let (before, steps) = (doc(&s).clone(), undo_len(&s));
        for changed in [usize::from(cmyk), 0] {
            let r = s.execute("edit.colors.toCMYK", &json!({})).unwrap();
            assert_eq!(r["changed"], changed, "{back:?}");
            assert_eq!(r.get("warning").is_none(), cmyk, "{back:?}: an image left as it is gives a warning: {r}");
        }
        assert_eq!(undo_len(&s), steps + usize::from(cmyk), "{back:?}");
        let d = doc(&s);
        assert_eq!(d.layers == before.layers, !cmyk, "{back:?}");
        // The image's inks have 8 bits each, so its key color can be a level off.
        let want = if cmyk { Color::rgb8(0, 255, 0).separated().to_rgba8(1.0) } else { [0, 255, 0, 255] };
        let colors = &mask_of(d, id).unwrap().colors;
        assert!(colors.len() == 1 && colors[0].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2), "{back:?}: the key color {colors:?}, not {want:?}");
        assert_eq!(d.images[&image_of(d, id).key].is_cmyk(), cmyk, "{back:?}");
        assert_eq!(drawn(d, id, 4, 4)[3], 255, "{back:?}");
        assert_eq!(s.execute(COLOR_MASK, &hide_white()).is_err(), cmyk, "{back:?}: a CMYK image can't be masked");
    }
}

/// Convert to CMY recolors the mask's colors with the image: black becomes the lighter mix of the
/// three inks, and the mask, which hides nothing, stays with the CMYK image.
#[test]
fn convert_to_cmy_recolors_the_key_color_with_the_image() {
    let (mut s, id) = open(&png(on_color([255, 255, 255])));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#000000", "tolerance": 0, "softness": 0})).unwrap();
    s.execute("edit.colors.toCMY", &json!({})).unwrap();
    let d = doc(&s);
    let (key, mask) = (image_of(d, id).key, mask_of(d, id).unwrap());
    assert!(d.images[&key].is_cmyk());
    assert_ne!(mask.colors, [[0, 0, 0]], "the key color is recolored");
    assert_eq!((mask.from, mask.key), (key.clone(), key), "the mask hides nothing");
}

/// The key color is a color of the image's file, so it is recolored through the profile the file
/// embeds, as the image's pixels are.
#[test]
fn a_recolor_maps_the_key_color_through_the_image_profile() {
    let mut img = craft_image_codecs::decode(&png(on_color([20, 200, 60]))).unwrap();
    img.icc = Some(vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec());
    let tagged = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = open(&tagged);
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#14c83c", "tolerance": 0, "softness": 0})).unwrap();
    assert_eq!(drawn(doc(&s), id, 1, 1)[3], 0, "the mask matches the file's color");
    s.execute("edit.colors.invert", &json!({})).unwrap();
    let d = doc(&s);
    let [r, g, b, _] = own_pixel(d, id, 1, 1);
    assert_ne!([r, g, b], [235, 55, 195], "converted from the profile before it is inverted");
    assert_eq!(mask_of(d, id).unwrap().colors, [[r, g, b]]);
    assert_eq!((drawn(d, id, 1, 1)[3], drawn(d, id, 4, 4)[3]), (0, 255));
}

/// Convert to Grayscale and Convert to Indexed Color read the image's pixels through its profile, and
/// recolor the key color as those pixels are.
#[test]
fn gray_and_indexed_conversions_map_the_key_color_through_the_image_profile() {
    let mut img = craft_image_codecs::decode(&png(on_color([200, 0, 200]))).unwrap();
    img.icc = Some(vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec());
    let tagged = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    for (command, params) in [("edit.colors.toGrayscale", json!({})), ("edit.colors.toIndexed", json!({"reduction": "gray", "dither": "none"}))] {
        let (mut s, id) = open(&tagged);
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#c800c8", "tolerance": 0, "softness": 0})).unwrap();
        s.execute(command, &params).unwrap();
        let d = doc(&s);
        let [r, g, b, _] = own_pixel(d, id, 1, 1);
        let colors = mask_of(d, id).unwrap().colors;
        assert_eq!(colors.len(), 1, "{command}");
        let near = |[kr, kg, kb]: [u8; 3]| kr.abs_diff(r) <= 1 && kg.abs_diff(g) <= 1 && kb.abs_diff(b) <= 1;
        assert!(near(colors[0]), "{command}: {:?}, not {:?}", colors[0], [r, g, b]);
        assert_eq!((drawn(d, id, 1, 1)[3], drawn(d, id, 4, 4)[3]), (0, 255), "{command}");
    }
}

/// Unembed to BMP writes the colors a tagged image shows, and the mask hides the same background in
/// the file's numbers.
#[test]
fn unembed_to_bmp_converts_the_key_color_with_the_image() {
    let mut img = craft_image_codecs::decode(&png(on_color([20, 200, 60]))).unwrap();
    img.icc = Some(vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec());
    let tagged = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let (mut s, id) = open(&tagged);
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#14c83c", "tolerance": 0, "softness": 0})).unwrap();
    let dir = crate::tests::links::Folder::new("unembed-mask-colors");
    s.execute("links.unembed", &json!({"id": id.0, "path": dir.file("green.bmp")})).unwrap();
    let d = doc(&s);
    let [r, g, b, _] = own_pixel(d, id, 1, 1);
    assert_ne!([r, g, b], [20, 200, 60], "converted to sRGB");
    assert_eq!(mask_of(d, id).unwrap().colors, [[r, g, b]]);
    assert_eq!((drawn(d, id, 1, 1)[3], drawn(d, id, 4, 4)[3]), (0, 255));
}

/// Dark 16-bit grays with the same 8-bit number, which their profile spreads apart, are all hidden by a
/// mask of that number, also in the BMP file that Unembed writes.
#[test]
fn unembed_to_bmp_keeps_every_16_bit_gray_of_the_key_color_hidden() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    use vectorcraft_color::cms;
    // The built-in gray profile with a tone curve of one entry, a gamma of 1 in 8.8 fixed point.
    let mut linear = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
    let be = |icc: &[u8], at: usize| u32::from_be_bytes(icc[at..at + 4].try_into().unwrap()) as usize;
    let entry = (0..be(&linear, 128)).map(|i| 132 + i * 12).find(|&i| &linear[i..i + 4] == b"kTRC").unwrap();
    let start = be(&linear, entry + 4);
    linear[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
    linear[start..start + 14].copy_from_slice(b"curv\0\0\0\0\0\0\0\x01\x01\0");

    // Columns of two grays that are 1 at 8 bits, and of a light one.
    let row = [131u16, 200, 40_000].map(|gray| [gray; 4]).concat();
    let img = Image::from_u16(12, 10, ChannelLayout::Gray, &row.repeat(10)).unwrap().with_icc(Some(linear));
    let shown = vectorcraft_doc::source_icc::shown_rgba8(&img);
    assert_ne!(shown[..4], shown[16..20], "the two grays show apart");
    let (mut s, id) = open(&craft_image_codecs::encode(&img, Format::Png, &EncodeOptions::default()).unwrap());
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#010101", "contiguous": false, "tolerance": 0, "softness": 0})).unwrap();
    let dir = crate::tests::links::Folder::new("unembed-mask-grays");
    s.execute("links.unembed", &json!({"id": id.0, "path": dir.file("gray.bmp")})).unwrap();
    let d = doc(&s);
    let [r, g, b, _] = own_pixel(d, id, 1, 1);
    assert_ne!([r, g, b], [1; 3], "converted to sRGB");
    assert_eq!(mask_of(d, id).unwrap().colors, [[r, g, b]]);
    assert_eq!([2, 6, 10].map(|x| drawn(d, id, x, 5)[3]), [0, 0, 255]);
}

/// A mask made from sRGB pixels, tagged or not, hides the same shown color in new pixels that carry
/// a wide-gamut profile and in the sRGB pixels that replace those. Its colors stay as they are
/// when the profile does.
#[test]
fn new_pixels_with_a_profile_take_the_key_color_in_its_numbers() {
    use vectorcraft_color::cms::{Intent, SRGB, WIDE_GAMUT_RGB, icc_bytes};
    let (icc, srgb) = (icc_bytes(WIDE_GAMUT_RGB).unwrap(), icc_bytes(SRGB).unwrap());
    let profile = vectorcraft_doc::source_icc::source_profile(Some(&icc), true).unwrap();
    let own = profile.from_srgb([20u8, 200, 60].map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
    let own = <[f32; 3]>::try_from(own).unwrap().map(|v| (v * 255.0).round() as u8);
    assert!(own[0].abs_diff(20) > 20, "the numbers differ by far more than the mask's tolerance: {own:?}");
    let tagged = |pixels: DynamicImage, icc: Option<&std::sync::Arc<[u8]>>| {
        let mut img = craft_image_codecs::decode(&png(pixels)).unwrap();
        img.icc = icc.map(|icc| icc.to_vec());
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
    };
    let swap = |s: &mut Session, id: NodeId, png: Vec<u8>| {
        let blob = ImageBlob::png(png);
        s.edit("Swap", |d, _| {
            let key = blob.content_key();
            d.images.insert(key.clone(), blob);
            if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
                im.key = key;
            }
            Ok(())
        })
        .unwrap();
    };
    for start in [None, Some(&srgb)] {
        let (mut s, id) = open(&tagged(on_color([20, 200, 60]), start));
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#14c83c", "tolerance": 1, "softness": 0})).unwrap();
        let hidden = |s: &Session| (mask_of(doc(s), id).unwrap().colors, drawn(doc(s), id, 1, 1)[3], drawn(doc(s), id, 4, 4)[3]);
        swap(&mut s, id, tagged(on_color(own), Some(&icc)));
        assert_eq!(hidden(&s), (vec![own], 0, 255));
        let mut dotted = on_color(own).into_rgba8();
        dotted.put_pixel(5, 5, image::Rgba([0, 0, 200, 255]));
        swap(&mut s, id, tagged(DynamicImage::ImageRgba8(dotted), Some(&icc)));
        assert_eq!(hidden(&s), (vec![own], 0, 255), "converted once");
        // Back in sRGB, the color is the one the mask was given, within a rounding step.
        swap(&mut s, id, tagged(on_color([20, 200, 60]), None));
        let (colors, back, block) = hidden(&s);
        assert_eq!((colors.len(), back, block), (1, 0, 255));
        assert!(colors[0].iter().zip([20u8, 200, 60]).all(|(c, v)| c.abs_diff(v) <= 2), "{colors:?}");
    }
}

/// New pixels whose profile has no conversion from sRGB take the key color as the numbers that show
/// nearest to it, so the mask still hides the background it was given. White stays white in a
/// profile that shows the lightness of its red alone, where many numbers show as white.
#[test]
fn a_profile_nothing_converts_into_takes_the_numbers_nearest_to_the_key_color() {
    use crate::cmd::fileio::tests_psdread::{one_way_color_profile, one_way_rgb_profile};
    use vectorcraft_color::cms::Intent;
    for (icc, own, moves) in [(one_way_color_profile(), [20u8, 200, 60], true), (one_way_rgb_profile(), [255; 3], false)] {
        let profile = vectorcraft_doc::source_icc::source_profile(Some(&icc), true).unwrap();
        assert!(profile.from_srgb([0.5; 3], Intent::RelativeColorimetric).is_none(), "the fixture has no inverse");
        let shown = profile.to_srgb(&own.map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let shown = shown.map(|v| (v * 255.0).round() as u8);
        assert_eq!(shown[0].abs_diff(own[0]) > 40, moves, "the numbers differ by far more than the mask's tolerance: {shown:?}");
        let (mut s, id) = open(&png(on_color(shown)));
        let key = format!("#{:02x}{:02x}{:02x}", shown[0], shown[1], shown[2]);
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": key, "tolerance": 3, "softness": 0})).unwrap();
        let mut img = craft_image_codecs::decode(&png(on_color(own))).unwrap();
        img.icc = Some(icc);
        let tagged = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
        let blob = ImageBlob::png(tagged);
        s.edit("Swap", |d, _| {
            let key = blob.content_key();
            d.images.insert(key.clone(), blob);
            if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
                im.key = key;
            }
            Ok(())
        })
        .unwrap();
        let colors = mask_of(doc(&s), id).unwrap().colors;
        assert_eq!(colors.len(), 1);
        assert!(colors[0].iter().zip(own).all(|(c, v)| c.abs_diff(v) <= 3), "{colors:?}, not {own:?}");
        assert_eq!((drawn(doc(&s), id, 1, 1)[3], drawn(doc(&s), id, 4, 4)[3]), (0, 255), "{own:?}");
    }
}

/// A document can hold an image with a wide-gamut profile beside masked pixels and a key color in
/// sRGB. Color Mask gives that color in the image's own numbers, so running it again hides the
/// same pixels. A recolor, Unembed to BMP and Unembed to TIFF keep them hidden too, with the color in
/// the numbers of the new pixels.
#[test]
fn a_key_color_in_srgb_is_read_in_the_numbers_of_a_tagged_image() {
    use vectorcraft_color::cms::{Intent, WIDE_GAMUT_RGB, icc_bytes};
    const SHOWN: [u8; 3] = [20, 200, 60];
    let icc = icc_bytes(WIDE_GAMUT_RGB).unwrap();
    let profile = vectorcraft_doc::source_icc::source_profile(Some(&icc), true).unwrap();
    let own = profile.from_srgb(SHOWN.map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
    let own = <[f32; 3]>::try_from(own).unwrap().map(|v| (v * 255.0).round() as u8);
    assert!(own[0].abs_diff(SHOWN[0]) > 20, "the numbers differ by far more than the mask's tolerance: {own:?}");
    let mut img = craft_image_codecs::decode(&png(on_color(own))).unwrap();
    img.icc = Some(icc.to_vec());
    let tagged = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let opened = || {
        let (mut s, id) = open(&tagged);
        let mut masked = on_color(SHOWN).into_rgba8();
        for px in masked.pixels_mut().filter(|px| px.0[..3] == SHOWN) {
            px.0[3] = 0;
        }
        let masked = ImageBlob::png(png(DynamicImage::ImageRgba8(masked)));
        s.edit("Older mask", |d, _| {
            let (key, from) = (masked.content_key(), image_of(d, id).key);
            d.images.insert(key.clone(), masked);
            d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(ColorMask {
                key,
                from,
                background: MaskBackground::Colors,
                colors: vec![SHOWN],
                contiguous: true,
                measure: Default::default(),
                tolerance: 1.0,
                softness: 0.0,
            }));
            Ok(())
        })
        .unwrap();
        assert_eq!(mask_of(doc(&s), id).unwrap().colors, [SHOWN], "the mask is up to date");
        (s, id)
    };
    // The key color is the background's number, and the mask hides the background alone.
    let check = |s: &Session, id: NodeId, what: &str| {
        let d = doc(s);
        let bytes = &d.images[&image_of(d, id).key].bytes;
        let (numbers, _) = vectorcraft_doc::decode::decode_within(bytes, vectorcraft_doc::MAX_RASTER_ALLOC).unwrap().unwrap();
        let [r, g, b, _] = numbers.to_rgba8().get_pixel(1, 1).0;
        let colors = mask_of(d, id).unwrap().colors;
        assert_eq!(colors.len(), 1, "{what}");
        assert!(colors[0].iter().zip([r, g, b]).all(|(c, v)| c.abs_diff(v) <= 1), "{what}: {colors:?}, not {:?}", [r, g, b]);
        assert_eq!((drawn(d, id, 1, 1)[3], drawn(d, id, 4, 4)[3]), (0, 255), "{what}");
    };

    let (mut s, id) = opened();
    let mut settings = s.execute(COLOR_MASK, &json!({})).unwrap();
    assert_eq!(settings["colors"], format!("#{:02x}{:02x}{:02x}", own[0], own[1], own[2]));
    settings.as_object_mut().unwrap().remove("masked");
    assert_eq!(s.execute(COLOR_MASK, &settings).unwrap()["changed"], 1);
    check(&s, id, "Color Mask again");

    let (mut s, id) = opened();
    s.execute("edit.colors.invert", &json!({})).unwrap();
    check(&s, id, "inverted");

    let dir = crate::tests::links::Folder::new("unembed-older-mask");
    for name in ["green.bmp", "green.tif"] {
        let (mut s, id) = opened();
        s.execute("links.unembed", &json!({"id": id.0, "path": dir.file(name)})).unwrap();
        check(&s, id, name);
    }
}

/// Convert to Grayscale and Convert to Indexed Color read a tagged image's pixels through its
/// profile, and the key color with them.
#[test]
fn a_gray_conversion_maps_the_key_color_through_the_image_profile() {
    for (command, params) in [("edit.colors.toGrayscale", json!({})), ("edit.colors.toIndexed", json!({"reduction": "gray", "dither": "none"}))] {
        // Both color spaces hold this color, so nothing of its lightness is clipped.
        let gray = |icc: Option<Vec<u8>>| {
            let mut img = craft_image_codecs::decode(&png(on_color([180, 120, 60]))).unwrap();
            img.icc = icc;
            let file = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
            let (mut s, id) = open(&file);
            s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#b4783c", "tolerance": 0, "softness": 0})).unwrap();
            s.execute(command, &params).unwrap();
            let d = doc(&s);
            let [r, g, b, _] = own_pixel(d, id, 1, 1);
            assert_eq!(mask_of(d, id).unwrap().colors, [[r, g, b]], "{command}: the key color is the pixels' new color");
            r
        };
        let wide = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        assert_ne!(gray(Some(wide)), gray(None), "{command}: the profile changes the gray");
    }
}

/// The mask of a CMYK image hides nothing. Once a recolor or Crop Image makes the image RGB, it
/// hides its colors again.
#[test]
fn a_mask_returns_when_a_cmyk_image_becomes_rgb() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 5, "softness": 0})).unwrap();
    s.edit("Swap", |d, _| {
        let inks = (0..12 * 10).flat_map(|i| if i % 12 < 3 { [0u8; 4] } else { [0, 200, 200, 0] }).collect();
        let blob = ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks::new(12, 10, inks).unwrap()).unwrap();
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.key = key;
        }
        Ok(())
    })
    .unwrap();
    for (command, params) in [("edit.colors.toRGB", json!({})), ("object.cropImage", json!({"rect": [0, 0, 8, 5]}))] {
        assert_eq!(drawn(doc(&s), id, 1, 1)[3], 255, "a CMYK image shows all its pixels");
        s.execute(command, &params).unwrap();
        let d = doc(&s);
        assert_eq!((drawn(d, id, 1, 1)[3], drawn(d, id, 5, 1)[3]), (0, 255), "{command}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

/// A mask whose masked pixels the document lost is made from the recolored pixels with its key
/// color recolored.
#[test]
fn a_recolor_makes_missing_masked_pixels_again() {
    let (mut s, id) = open(&png(on_color([0, 255, 0])));
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    let masked = mask_of(doc(&s), id).unwrap().key;
    s.edit("Lose", |d, _| {
        d.images.remove(&masked);
        Ok(())
    })
    .unwrap();
    assert_eq!(drawn(doc(&s), id, 1, 1), [0, 255, 0, 255], "its own pixels");
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!((drawn(doc(&s), id, 1, 1)[3], drawn(doc(&s), id, 4, 4)[3]), (0, 255));
}

#[test]
fn a_document_read_with_new_pixels_takes_the_mask_again() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let mut d = doc(&s).clone();
    let blob = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba(WHITE)))));
    let red = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 4, |x, _| image::Rgba(if x == 0 { WHITE } else { RED })))));
    let key = red.content_key();
    d.images.insert(key.clone(), red);
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.key = key.clone();
    }
    assert_eq!(drawn(&d, id, 0, 0), WHITE, "until the mask is made again, the image's own pixels");
    super::refresh(None, &mut d);
    assert_eq!(mask_of(&d, id).unwrap().from, key);
    assert_eq!(drawn(&d, id, 0, 0)[3], 0);
    // Pixels the mask would hide entirely: the mask stays, hiding nothing.
    let all = blob.content_key();
    d.images.insert(all.clone(), blob);
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.key = all.clone();
    }
    super::refresh(None, &mut d);
    let m = mask_of(&d, id).unwrap();
    assert_eq!((m.key.as_str(), m.from.as_str(), m.colors.as_slice()), (all.as_str(), all.as_str(), &[[255, 255, 255]][..]));
    assert_eq!(drawn(&d, id, 0, 0), WHITE);
}

/// A new document with a selected 12 × 10 image of `blob` under `key`, linked to `/nowhere/art.png`.
fn linked(key: &str, blob: ImageBlob) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let key = key.to_string();
    let id = s
        .edit("Place", |d, sel| {
            d.images.insert(key.clone(), blob);
            let id = d.alloc_id();
            let im = ImageObject {
                key,
                width: 12,
                height: 10,
                xf: Default::default(),
                link: Some(vectorcraft_doc::LinkInfo::new("/nowhere/art.png")),
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, vectorcraft_doc::Node::new(id, NodeKind::Image(Box::new(im))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    (s, id)
}

/// A linked image keeps its link; outputs that refer to linked files write its masked pixels, and
/// applying the mask embeds it.
#[test]
fn a_linked_image_stays_linked_and_outputs_its_masked_pixels() {
    let (mut s, id) = linked("linked", ImageBlob::png(framed()));
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let d = doc(&s);
    assert_eq!((image_of(d, id).key.as_str(), image_of(d, id).link.map(|l| l.path)), ("linked", Some("/nowhere/art.png".to_string())));
    assert_eq!(drawn(d, id, 0, 0)[3], 0);
    // Images written as files beside the SVG: the masked pixels are written, not a link to the
    // linked file.
    let r = s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let text = r["text"].as_str().unwrap();
    assert!(!text.contains("/nowhere/art.png"), "{text}");
    assert_eq!(r["linked"].as_array().map(Vec::len), Some(1), "{r}");
    let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    assert_eq!(svg_image(r["text"].as_str().unwrap()).to_rgba8().get_pixel(0, 0).0[3], 0);
    let m = mask_of(doc(&s), id).unwrap();
    s.execute(APPLY_COLOR_MASK, &json!({})).unwrap();
    let im = image_of(doc(&s), id);
    assert_eq!((im.key, im.link), (m.key, None), "applied: the masked pixels, embedded");
}

/// A mask that hides nothing (no pixel matches) leaves a linked image linked in outputs, and
/// applying it only takes it off: the image keeps its pixels and its link.
#[test]
fn a_mask_that_hides_nothing_keeps_the_link() {
    let (mut s, id) = linked("linked", ImageBlob::png(framed()));
    let r = s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#0000ff", "contiguous": false, "tolerance": 0, "softness": 0})).unwrap();
    assert_eq!((r["changed"].as_u64(), r["hidden"].as_u64()), (Some(1), Some(0)));
    assert_eq!(mask_of(doc(&s), id).unwrap().key, "linked", "the masked pixels are the image's own");
    let r = s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    assert!(r["text"].as_str().unwrap().contains("/nowhere/art.png"), "{r}");
    assert_eq!(s.execute(APPLY_COLOR_MASK, &json!({})).unwrap()["changed"], 1);
    let im = image_of(doc(&s), id);
    assert_eq!((im.key.as_str(), im.link.map(|l| l.path), mask_of(doc(&s), id)), ("linked", Some("/nowhere/art.png".to_string()), None));
}

/// Color Mask refuses a linked image that shows its preview and an image too large to change,
/// with its own command's errors.
#[test]
fn color_mask_refuses_previews_and_images_too_large() {
    let preview = std::sync::Arc::new(framed());
    let (mut s, id) =
        linked("missing", ImageBlob { mime: "image/png".into(), bytes: preview.clone(), proxy: Some(preview), file_font: Default::default() });
    let e = s.execute(COLOR_MASK, &hide_white()).unwrap_err().to_string();
    assert!(e.contains(COLOR_MASK) && e.contains("the linked image shows its preview: embed or relink it first"), "{e}");
    assert_eq!(mask_of(doc(&s), id), None);
    // Without settings, the dialog's query reads the settings and opens on the defaults.
    assert_eq!(s.execute(COLOR_MASK, &json!({})).unwrap()["masked"], json!(false));
    let (mut s, _) = open(&crate::tests_linkspanel::png_header(10_632, 10_631));
    let e = s.execute(COLOR_MASK, &hide_white()).unwrap_err().to_string();
    assert!(e.contains(COLOR_MASK) && e.contains("an image of 10632 × 10631 pixels is too large to change"), "{e}");
}

/// Crop Image off the pixel grid cuts the image's own pixels, so the hidden colors stay in them
/// and show again once the mask is removed.
#[test]
fn cropping_off_the_pixel_grid_keeps_the_hidden_colors_in_the_pixels() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    s.execute("object.cropImage", &json!({"rect": [0.5, 0.5, 6, 5]})).unwrap();
    let d = doc(&s);
    let (im, m) = (image_of(d, id), mask_of(d, id).unwrap());
    assert_eq!(m.from, im.key, "the mask is made for the cut pixels");
    let own = craft_image_codecs::decode(&d.images[&im.key].bytes)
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
    assert_eq!(own.dimensions(), (6, 5), "the cut's pixels");
    assert!(own.pixels().all(|p| p.0[3] == 255), "the cut pixels are the image's own, white included");
    assert_eq!(drawn(d, id, 0, 0)[3], 0, "white is hidden");
    s.execute(REMOVE_COLOR_MASK, &json!({"ids": [id.0]})).unwrap();
    assert_eq!(drawn(doc(&s), id, 0, 0)[3], 255);
}

/// Apply Color Mask on a mask made for older pixels makes it again for the image's own pixels,
/// and masked pixels of another size than the object records keep its place and size.
#[test]
fn applying_a_mask_made_for_older_pixels_makes_it_again_and_keeps_the_size() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let before = doc(&s).node(id).unwrap().geometric_bounds().unwrap();
    // Pixels twice the size, put in place without an edit, so no refresh has run.
    let big = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(24, 20, |x, y| {
        let block = (6..18).contains(&x) && (6..14).contains(&y);
        image::Rgba(if block { RED } else { WHITE })
    }))));
    let key = big.content_key();
    let st = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut st.doc);
    d.images.insert(key.clone(), big);
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.key = key.clone();
    }
    assert_eq!(s.execute(APPLY_COLOR_MASK, &json!({})).unwrap()["changed"], 1);
    let d = doc(&s);
    let im = image_of(d, id);
    assert_ne!(im.key, key, "the masked pixels of the new pixels");
    assert_eq!((im.width, im.height, mask_of(d, id)), (24, 20, None));
    let after = d.node(id).unwrap().geometric_bounds().unwrap();
    assert!((after.width() - before.width()).abs() < 1e-9 && (after.height() - before.height()).abs() < 1e-9, "{before:?} {after:?}");
    let px = craft_image_codecs::decode(&d.images[&im.key].bytes)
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
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(10, 10).0), (0, RED));
}

/// A 12 × 10 grayscale image without alpha: white, with a black block from (3, 3) to (9, 7).
fn gray_framed() -> Vec<u8> {
    png(DynamicImage::ImageLuma8(image::GrayImage::from_fn(12, 10, |x, y| {
        image::Luma([if (3..9).contains(&x) && (3..7).contains(&y) { 0 } else { 255 }])
    })))
}

/// Masked pixels have an alpha channel: a grayscale image colorized with a process color can't
/// take a mask, and a masked one can't take a process color.
#[test]
fn a_process_color_does_not_colorize_masked_gray_pixels() {
    const REFUSED: &str = "a process color can't colorize a grayscale image with transparency";
    let (mut s, id) = open(&gray_framed());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert!(doc(&s).node(id).unwrap().extras().colorize.is_some(), "a gray image without alpha takes a process color");
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    let e = s.execute(COLOR_MASK, &hide_white()).unwrap_err().to_string();
    assert!(e.contains(REFUSED), "{e}");
    assert_eq!((doc(&s), undo_len(&s)), (&before, steps));
    // Black colorizes gray pixels with alpha: the mask is set, then a process color is refused.
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    assert_eq!(s.execute(COLOR_MASK, &hide_white()).unwrap()["changed"], 1);
    let e = s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap_err().to_string();
    assert!(e.contains(REFUSED), "{e}");
}

/// Another image that already has an alpha channel and a process colorize color, as an opened file
/// can hold, neither lets a grayscale image colorized with a process color take a mask nor stops a
/// mask on an image that can take one.
#[test]
fn another_image_colorized_with_transparency_does_not_change_the_refusal() {
    const REFUSED: &str = "a process color can't colorize a grayscale image with transparency";
    let (mut s, id) = open(&gray_framed());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let held = ImageBlob::png(png(DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_pixel(2, 2, image::LumaA([128, 100])))));
    s.edit("Place", |d, _| {
        let key = held.content_key();
        d.images.insert(key.clone(), held.clone());
        let other = d.alloc_id();
        let im = ImageObject { key, width: 2, height: 2, xf: Default::default(), link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(other, NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
        d.insert(d.default_layer(), 0, n)?;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.doc().unwrap().selection.objects, vec![id], "only the gray image is selected");
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    let e = s.execute(COLOR_MASK, &hide_white()).unwrap_err().to_string();
    assert!(e.contains(COLOR_MASK) && e.contains(REFUSED), "{e}");
    assert_eq!((doc(&s), undo_len(&s)), (&before, steps), "with another image refused already, nothing changes");
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    assert_eq!(s.execute(COLOR_MASK, &hide_white()).unwrap()["changed"], 1, "an image colorized with black takes the mask beside the other");
    let m = mask_of(doc(&s), id).unwrap();
    let masked = craft_image_codecs::decode(&doc(&s).images[&m.key].bytes)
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
        .to_luma_alpha8();
    assert_eq!((masked.get_pixel(0, 0).0[1], masked.get_pixel(4, 4).0[1]), (0, 255), "white is hidden and black shows");
}

/// The mask is made from the image's own pixels: a grayscale image colorized with a process color
/// is refused even when an earlier mask, as an opened file can hold, shows color pixels.
#[test]
fn a_gray_image_whose_earlier_mask_shows_color_pixels_is_refused() {
    let (mut s, id) = open(&gray_framed());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let rgb = ImageBlob::png(framed());
    s.edit("Mask", |d, _| {
        let key = rgb.content_key();
        d.images.insert(key.clone(), rgb.clone());
        let from = image_of(d, id).key;
        let mask = ColorMask { key, from, ..mask_of_settings() };
        d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    let e = s.execute(COLOR_MASK, &hide_white()).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!((doc(&s), undo_len(&s)), (&before, steps));
}

/// Remove Background clears the image's own pixels: a grayscale image colorized with a process
/// color is refused even when an earlier mask, as an opened file can hold, shows color pixels.
#[test]
fn remove_background_refuses_a_gray_image_whose_earlier_mask_shows_color_pixels() {
    let (mut s, id) = open(&gray_framed());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let rgb = ImageBlob::png(framed());
    let key = rgb.content_key();
    s.edit("Mask", |d, _| {
        d.images.insert(key.clone(), rgb.clone());
        let from = image_of(d, id).key;
        let mask = ColorMask { key: key.clone(), from, ..mask_of_settings() };
        d.node_mut(id).unwrap().extras_mut().color_mask = Some(Box::new(mask));
        Ok(())
    })
    .unwrap();
    let d = doc(&s);
    let n = d.node(id).unwrap();
    let NodeKind::Image(im) = &n.kind else { panic!("an image") };
    assert_eq!(d.shown_image(n, im).key, key, "the image shows the color pixels");
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    let e = s.execute(super::super::REMOVE_BACKGROUND, &hide_white()).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!((doc(&s), undo_len(&s)), (&before, steps));
}

/// A mask that hides nothing leaves the image's own pixels without transparency, so a grayscale
/// image colorized with a process color takes it.
#[test]
fn a_mask_that_hides_nothing_on_a_gray_image_colorized_with_a_process_color_is_set() {
    let (mut s, id) = open(&gray_framed());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let none = json!({"background": "colors", "colors": "#808080", "contiguous": false, "tolerance": 0, "softness": 0});
    let r = s.execute(COLOR_MASK, &none).unwrap();
    assert_eq!((r["changed"].as_u64(), r["hidden"].as_u64()), (Some(1), Some(0)));
    let (m, im) = (mask_of(doc(&s), id).unwrap(), image_of(doc(&s), id));
    assert_eq!(m.key, im.key, "the masked pixels are the image's own");
    assert!(doc(&s).node(id).unwrap().extras().colorize.is_some(), "the image stays colorized");
}

/// New gray pixels whose colors a mask hides would take transparency, which a process color can't
/// colorize: the mask made again for them hides nothing, and Apply Color Mask refuses them.
#[test]
fn new_gray_pixels_under_a_process_color_are_not_masked() {
    const REFUSED: &str = "a process color can't colorize a grayscale image with transparency";
    let gray = json!({"background": "colors", "colors": "#808080", "contiguous": false, "tolerance": 0, "softness": 0});
    let swapped =
        || ImageBlob::png(png(DynamicImage::ImageLuma8(image::GrayImage::from_fn(12, 10, |x, _| image::Luma([if x < 6 { 128 } else { 0 }])))));
    let setup = || {
        let (mut s, id) = open(&gray_framed());
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        assert_eq!(s.execute(COLOR_MASK, &gray).unwrap()["hidden"], 0, "no pixel is gray yet");
        (s, id)
    };
    // Pixels put in place by an edit: the mask is made again for them and hides nothing.
    let (mut s, id) = setup();
    s.edit("Swap", |d, _| {
        let blob = swapped();
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.key = key;
        }
        Ok(())
    })
    .unwrap();
    let d = doc(&s);
    let (im, m) = (image_of(d, id), mask_of(d, id).unwrap());
    assert_eq!((m.from.as_str(), m.key.as_str()), (im.key.as_str(), im.key.as_str()), "the mask hides nothing");
    assert_eq!(crate::cmd::paint::check_colorized(d), Ok(()));
    // Pixels put in place without an edit: Apply Color Mask makes the mask again and refuses it.
    let (mut s, id) = setup();
    let blob = swapped();
    let key = blob.content_key();
    let st = s.doc_mut().unwrap();
    let d = std::sync::Arc::make_mut(&mut st.doc);
    d.images.insert(key.clone(), blob);
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.key = key;
    }
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    let e = s.execute(APPLY_COLOR_MASK, &json!({})).unwrap_err().to_string();
    assert!(e.contains(APPLY_COLOR_MASK) && e.contains(REFUSED), "{e}");
    assert_eq!((doc(&s), undo_len(&s)), (&before, steps));
}

/// A mask that hides white, made for another document's image (only its settings are of use).
fn mask_of_settings() -> ColorMask {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    mask_of(doc(&s), id).unwrap()
}

/// Images outside the layers (a symbol's art, opacity-mask art) take their masks again too when
/// their own pixels are replaced, as Update Link replaces them there. Objects that share an opacity
/// mask go on sharing it.
#[test]
fn masks_outside_the_layers_are_made_again() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let mut d = doc(&s).clone();
    let masked = d.node(id).unwrap().clone();
    let red = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 4, |x, _| image::Rgba(if x == 0 { WHITE } else { RED })))));
    let key = red.content_key();
    d.images.insert(key.clone(), red);
    let mut moved = masked.clone();
    if let NodeKind::Image(im) = &mut moved.kind {
        im.key = key.clone();
    }
    d.symbols.push(vectorcraft_doc::Symbol { name: "Logo".into(), art: std::sync::Arc::new(moved.clone()), dynamic: false });
    let mask = vectorcraft_doc::OpacityMask::new(moved, false);
    let holders = [0, 1].map(|i| {
        let id = d.alloc_id();
        let mut holder = vectorcraft_doc::Node::new(id, NodeKind::Group { children: vec![], clip: false });
        holder.extras_mut().mask = Some(Box::new(mask.clone()));
        d.insert(d.default_layer(), i, holder).unwrap();
        id
    });
    super::refresh(None, &mut d);
    let from = |n: &vectorcraft_doc::Node| Document::color_mask_of(n).unwrap().from.clone();
    assert_eq!(from(&d.symbols.last().unwrap().art), key, "in the symbol's art");
    let [art, other] = holders.map(|id| &d.node(id).unwrap().extras().mask.as_ref().unwrap().art);
    assert_eq!(from(art), key, "in the opacity mask's art");
    assert!(std::sync::Arc::ptr_eq(art, other), "the two objects share the opacity mask");
    let m = Document::color_mask_of(art).unwrap();
    let px = craft_image_codecs::decode(&d.images[&m.key].bytes)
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
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(1, 0).0), (0, RED));
}

/// An image with a color mask is at the bottom of 40 levels of opacity masks, and the two objects of a level share
/// their mask. The objects go on sharing it when the image gets its color mask again.
#[test]
fn deeply_shared_opacity_masks_keep_one_copy_of_their_color_masked_image() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let masked = doc(&s).node(id).unwrap().clone();
    let before = s.doc().unwrap().doc.clone();
    let tree = |d: &mut Document, mut art: Node| {
        for _ in 0..40 {
            let mask = vectorcraft_doc::OpacityMask::new(art, false);
            let children = (0..2).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))))).collect();
            art = Node::group(d.alloc_id(), children);
        }
        Arc::new(art)
    };

    let mut d = before.clone();
    let up_to_date = {
        let d = Arc::make_mut(&mut d);
        let art = tree(d, masked.clone());
        d.symbols.push(vectorcraft_doc::Symbol { name: "Logo".into(), art: art.clone(), dynamic: false });
        art
    };
    super::refresh(Some(&before), Arc::make_mut(&mut d));
    assert!(Arc::ptr_eq(&d.symbols.last().unwrap().art, &up_to_date));

    let old = d.clone();
    let doc = Arc::make_mut(&mut d);
    let red = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 4, |x, _| image::Rgba(if x == 0 { WHITE } else { RED })))));
    let key = red.content_key();
    doc.images.insert(key.clone(), red);
    let mut outdated = masked;
    let NodeKind::Image(im) = &mut outdated.kind else { panic!("an image") };
    im.key = key.clone();
    let outdated = tree(doc, outdated);
    doc.symbols.last_mut().unwrap().art = outdated;
    super::refresh(Some(&old), doc);

    let mut art = &doc.symbols.last().unwrap().art;
    for _ in 0..40 {
        let [one, two] = &art.children().unwrap()[..] else { panic!("two mask owners") };
        let [one, two] = [one, two].map(|n| &n.extras().mask.as_ref().unwrap().art);
        assert!(Arc::ptr_eq(one, two));
        art = one;
    }
    let NodeKind::Image(im) = &art.kind else { panic!("an image") };
    assert_eq!(im.key, key);
    assert_eq!(Document::color_mask_of(art).unwrap().from, im.key);
}

/// `ids` stand in for the selection: an image that is not selected is changed by its id.
#[test]
fn images_given_by_id_need_not_be_selected() {
    let (mut s, id) = open(&framed());
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(
        s.execute(COLOR_MASK, &json!({"ids": [id.0], "background": "colors", "colors": "#fff", "tolerance": 0, "softness": 0})).unwrap()["changed"],
        1
    );
    assert_eq!(s.execute(REMOVE_COLOR_MASK, &json!({"ids": [id.0]})).unwrap()["changed"], 1);
    s.execute(COLOR_MASK, &json!({"ids": [id.0], "background": "colors", "colors": "#fff", "tolerance": 0, "softness": 0})).unwrap();
    assert_eq!(s.execute(APPLY_COLOR_MASK, &json!({"ids": [id.0]})).unwrap()["changed"], 1);
    assert_eq!(mask_of(doc(&s), id), None);
}

#[test]
fn what_cannot_be_masked_is_refused_and_nothing_changes() {
    let (mut s, id) = open(&framed());
    let steps = undo_len(&s);
    let e = s.execute(COLOR_MASK, &json!({"tolerance": 101})).unwrap_err();
    assert!(e.to_string().contains("`tolerance` must be from 0 to 100"), "{e}");
    let e = s
        .execute(COLOR_MASK, &json!({"background": "colors", "colors": "#fff, #c80000", "contiguous": false, "tolerance": 0, "softness": 0}))
        .unwrap_err();
    assert!(e.to_string().contains("the mask would hide every pixel"), "{e}");
    assert_eq!((mask_of(doc(&s), id), undo_len(&s)), (None, steps));
    let inks = vectorcraft_doc::cmyk::Inks::new(4, 2, [0, 0, 0, 0].repeat(8)).unwrap();
    let (mut s, _) = open(&ImageBlob::cmyk_tiff(&inks).unwrap().bytes);
    let e = s.execute(COLOR_MASK, &hide_white()).unwrap_err();
    assert!(e.to_string().contains("a CMYK image can't take a color mask"), "{e}");
    // Without settings, the dialog's query reads the settings and opens on the defaults.
    assert_eq!(s.execute(COLOR_MASK, &json!({})).unwrap()["masked"], json!(false));
}

/// Remove Color Mask and Apply Color Mask refuse an object in `ids` that is not an image, as
/// Color Mask does.
#[test]
fn an_object_that_is_not_an_image_is_refused() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 4, "height": 4})).unwrap()["id"].as_u64().unwrap();
    let steps = undo_len(&s);
    for cmd in [COLOR_MASK, REMOVE_COLOR_MASK, APPLY_COLOR_MASK] {
        let mut p = if cmd == COLOR_MASK { hide_white() } else { json!({}) };
        p["ids"] = json!([id.0, rect]);
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains(&format!("object {rect} is not an image")), "{cmd}: {e}");
    }
    assert!(mask_of(doc(&s), id).is_some());
    assert_eq!(undo_len(&s), steps);
}

/// A mask that can't be made for the image's pixels (they are missing) is not made again on every
/// later edit: the art holding it is left as it is.
#[test]
fn a_mask_that_cannot_be_made_is_not_made_again_on_every_edit() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let mut d = doc(&s).clone();
    if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
        im.key = "gone".into();
    }
    super::refresh(None, &mut d);
    assert_eq!(mask_of(&d, id).unwrap().key, "gone", "it hides nothing");
    let layer = d.layers[0].clone();
    super::refresh(None, &mut d);
    assert!(std::sync::Arc::ptr_eq(&layer, &d.layers[0]), "the second pass changes nothing");
}

/// The original of a pattern being edited takes its masks again too.
#[test]
fn the_pattern_being_edited_takes_its_masks_again() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let mut d = doc(&s).clone();
    let mut art = d.node(id).unwrap().clone();
    let red = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 4, |x, _| image::Rgba(if x == 0 { WHITE } else { RED })))));
    let key = red.content_key();
    d.images.insert(key.clone(), red);
    if let NodeKind::Image(im) = &mut art.kind {
        im.key = key.clone();
    }
    let original = vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]);
    d.pattern_edit = Some(vectorcraft_doc::PatternEdit { pattern: "Tile".into(), layer: NodeId(999_999), original: Some(original) });
    super::refresh(None, &mut d);
    let original = d.pattern_edit.as_ref().and_then(|e| e.original.as_ref()).unwrap();
    assert_eq!(Document::color_mask_of(&original.art[0]).unwrap().from, key);
}

/// A linked file read again as the document opens (Update Links: Automatically) takes the mask
/// for its new pixels.
#[test]
fn a_linked_file_read_again_on_open_takes_the_mask_again() {
    let dir = crate::tests_links::Folder::new("color-mask");
    let pic = dir.file("art.png");
    crate::tests_links::write(&pic, &framed());
    let mut s = crate::tests_links::session();
    let id = crate::tests_links::place(&mut s, &pic);
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let saved = dir.file("art.vectorcraft");
    crate::tests_links::save(&mut s, &saved);
    // New pixels in the file: blue where the block was red.
    let blue = png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(12, 10, |x, y| {
        image::Rgba(if (3..9).contains(&x) && (3..7).contains(&y) { [0, 0, 200, 255] } else { WHITE })
    })));
    crate::tests_links::write(&pic, &blue);
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = crate::tests_links::open(&mut s, &saved);
    assert_eq!(r["updatedLinks"][0]["ids"], json!([id.0]), "{r}");
    let d = doc(&s);
    let (im, m) = (image_of(d, id), mask_of(d, id).unwrap());
    assert_eq!(m.from, im.key, "made for the file's new pixels");
    let px = craft_image_codecs::decode(&d.images[&m.key].bytes)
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
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(4, 4).0), (0, [0, 0, 200, 255]));
}

/// The bytes of every file `format` writes for `d` with `p`.
fn written(d: &Document, format: &str, p: Value) -> Vec<Vec<u8>> {
    crate::cmd::fileio::encode_all(d, format, &p).unwrap().files.into_iter().map(|f| f.1).collect()
}

/// `out` for the opened image without a mask, with one hiding its red block, and with the mask
/// removed again: the mask changes what is written, and removing it gives the same output as
/// before. (Outputs that flatten see-through pixels over the white page show the hidden block as
/// white.)
fn written_with_the_mask<T: PartialEq + std::fmt::Debug>(out: impl Fn(&Document) -> T) {
    let (mut s, _) = open(&framed());
    let plain = out(doc(&s));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#c80000", "contiguous": false, "tolerance": 0, "softness": 0})).unwrap();
    let masked = out(doc(&s));
    s.execute(REMOVE_COLOR_MASK, &json!({})).unwrap();
    assert_ne!(plain, masked, "the masked pixels are written");
    assert_eq!(out(doc(&s)), plain, "without the mask, the image's own");
}

#[test]
fn dxf_writes_the_masked_pixels() {
    written_with_the_mask(|d| written(d, "dxf", json!({})));
}

#[test]
fn emf_and_wmf_write_the_masked_pixels() {
    written_with_the_mask(|d| written(d, "emf", json!({})));
    written_with_the_mask(|d| written(d, "wmf", json!({})));
}

#[test]
fn legacy_ai_writes_the_masked_pixels() {
    // Each export can fall in a different minute. Compare every byte except the generated date.
    written_with_the_mask(|d| {
        written(d, "ai", json!({"aiVersion": 7}))
            .into_iter()
            .map(|bytes| {
                let lines = bytes.split_inclusive(|byte| *byte == b'\n');
                lines.filter(|line| !line.starts_with(b"%%CreationDate:")).flatten().copied().collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    });
}

#[test]
fn ai_editing_data_writes_the_masked_pixels() {
    let o = vectorcraft_eps::AiEditingOptions { title: "art".into(), created: Some(0), ..Default::default() };
    written_with_the_mask(|d| vectorcraft_eps::export_ai_editing(d, &o).unwrap().program);
}

/// PDF/X-1a and PDF/X-3 flatten a masked image, whose hidden pixels are transparency, and write no
/// soft mask.
#[test]
fn pdf_x1a_and_x3_flatten_the_hidden_pixels() {
    for standard in ["pdfX1a", "pdfX3"] {
        let (mut s, _) = open(&framed());
        let export = |s: &mut Session| {
            let v = s.execute("document.exportPdf", &json!({"standard": standard, "compression": {"compressText": false}})).unwrap();
            let bytes = vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap();
            (String::from_utf8_lossy(&bytes).into_owned(), v["warnings"].to_string())
        };
        let (_, warnings) = export(&mut s);
        assert!(!warnings.contains("flattened"), "{standard}, an opaque image: {warnings}");
        s.execute(COLOR_MASK, &hide_white()).unwrap();
        let (text, warnings) = export(&mut s);
        assert!(warnings.contains("flattened"), "{standard}: {warnings}");
        assert!(!text.contains("/SMask"), "{standard}");
    }
}

/// The legacy .ai flattens a masked image, whose hidden pixels are transparency, as it flattens an
/// image whose background was removed, and `transparentImages: "omit"` leaves both out.
#[test]
fn legacy_ai_flattens_a_masked_image_as_a_see_through_one() {
    let warnings = |s: &Session, p: &Value| crate::cmd::fileio::encode_all(doc(s), "ai", p).unwrap().notes();
    let (mut masked, _) = open(&framed());
    masked.execute(COLOR_MASK, &hide_white()).unwrap();
    let (mut cleared, _) = open(&framed());
    cleared.execute(super::super::REMOVE_BACKGROUND, &hide_white()).unwrap();
    for (p, said) in [(json!({"aiVersion": 7}), "are flattened"), (json!({"aiVersion": 7, "transparentImages": "omit"}), "are left out")] {
        let w = warnings(&masked, &p);
        assert!(w.iter().any(|w| w.contains("transparent images") && w.contains(said)), "{p}: {w:?}");
        assert_eq!(w, warnings(&cleared, &p), "{p}");
    }
}

/// A live color adjustment recolors the masked pixels too: the hidden colors stay hidden on the
/// canvas and in outputs that apply the adjustment.
#[test]
fn a_live_color_adjustment_keeps_the_hidden_colors_hidden() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let d = doc(&s);
    assert_eq!(drawn(d, id, 1, 1)[3], 0, "the hidden white");
    let block = drawn(d, id, 4, 4);
    assert!(block[3] == 255 && block != RED, "the red block, recolored: {block:?}");
    let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let px = svg_image(r["text"].as_str().unwrap()).to_rgba8();
    assert_eq!(px.get_pixel(1, 1).0[3], 0, "SVG: the hidden white");
    assert!(px.get_pixel(4, 4).0[3] == 255 && px.get_pixel(4, 4).0 != RED, "SVG: the red block, recolored");
}

/// An image whose masked pixels are missing from the document is drawn and expanded from its own
/// pixels with a live color adjustment, as it is drawn without one.
#[test]
fn a_live_color_adjustment_recolors_the_image_when_its_masked_pixels_are_missing() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let mut d = doc(&s).clone();
    let masked = mask_of(&d, id).unwrap().key;
    assert!(d.images.remove(&masked).is_some(), "the masked pixels were in the document");
    assert_eq!(drawn(&d, id, 1, 1), WHITE, "the white shows");
    let block = drawn(&d, id, 4, 4);
    assert!(block[3] == 255 && block != RED, "the red block, recolored: {block:?}");
    let node = d.node(id).unwrap().clone();
    let out = vectorcraft_render::effects::adjust_in_document(&mut d, &node, None).unwrap();
    let NodeKind::Image(im) = &out.kind else { panic!("an image") };
    assert_ne!(im.key, image_of(&d, id).key, "the expanded image is recolored");
    assert_eq!(Document::color_mask_of(&out), None, "the expanded image has no mask to make again from the recolored pixels");
    let px = craft_image_codecs::decode(&d.images[&im.key].bytes)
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
    assert_eq!(px.get_pixel(1, 1).0, WHITE, "the expanded image shows the white");
}

/// An envelope warp draws the image's masked pixels in its pieces.
#[test]
fn an_envelope_warp_draws_the_masked_pixels() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let (white, red) = (pixel_at(doc(&s), id, 1, 1), pixel_at(doc(&s), id, 4, 4));
    s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 0})).unwrap();
    assert_eq!(drawn_at(doc(&s), white)[3], 0, "the hidden white");
    assert!(drawn_at(doc(&s), red)[3] > 0, "the red block");
}

/// A geometry effect draws the image's masked pixels, and Expand Appearance keeps the mask on the
/// image it makes.
#[test]
fn a_transform_effect_keeps_the_mask() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let moved = |p: craft_geom::Point| craft_geom::Point::new(p.x + 30.0, p.y);
    let (white, red) = (moved(pixel_at(doc(&s), id, 1, 1)), moved(pixel_at(doc(&s), id, 4, 4)));
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 30}})).unwrap();
    assert_eq!(drawn_at(doc(&s), white)[3], 0, "the hidden white");
    assert_eq!(drawn_at(doc(&s), red), RED, "the red block");
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let mut masks = vec![];
    doc(&s).walk(|n| masks.extend(Document::color_mask_of(n).cloned()));
    assert_eq!(masks.len(), 1, "the expanded image keeps its mask");
}

/// A pattern whose tile holds a masked image counts as one with a see-through image, so outputs
/// without transparency expand it before they flatten.
#[test]
fn a_pattern_tile_with_a_masked_image_counts_as_see_through() {
    let href = format!("data:image/png;base64,{}", vectorcraft_format::base64_encode(&framed()));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100" viewBox="0 0 100 100"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="12" height="10"><image width="12" height="10" xlink:href="{href}"/></pattern></defs><rect width="100" height="100" fill="url(#p)"/></svg>"##
    );
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "p.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    let mut d = doc(&s).clone();
    let see_through =
        |d: &Document| crate::cmd::expand::has_transparent_image_patterns(d, &crate::cmd::flatten::see_through_images(d), &|_, _| false);
    assert!(!see_through(&d), "an opaque tile");
    let hidden = png(DynamicImage::ImageRgba8(image::RgbaImage::from_fn(12, 10, |x, _| image::Rgba(if x == 0 { [0; 4] } else { RED }))));
    d.images.insert("masked".into(), ImageBlob::png(hidden));
    fn image_in(n: &mut vectorcraft_doc::Node) -> Option<&mut vectorcraft_doc::Node> {
        if matches!(n.kind, NodeKind::Image(_)) {
            return Some(n);
        }
        n.children_mut()?.iter_mut().find_map(|c| image_in(std::sync::Arc::make_mut(c)))
    }
    let node = d.patterns.iter_mut().flat_map(|p| p.art.iter_mut()).find_map(|a| image_in(std::sync::Arc::make_mut(a))).unwrap();
    let NodeKind::Image(im) = &node.kind else { panic!("the tile's image") };
    let from = im.key.clone();
    node.extras_mut().color_mask = Some(Box::new(ColorMask {
        key: "masked".into(),
        from,
        background: MaskBackground::Colors,
        colors: vec![[255, 255, 255]],
        contiguous: false,
        measure: vectorcraft_doc::color_mask::MaskMatch::Distance,
        tolerance: 0.0,
        softness: 0.0,
    }));
    assert!(see_through(&d), "the tile shows its masked pixels");
}

/// SVG writes a colorized gray image with a mask as the coverage of its masked pixels, shared by
/// the objects that show it.
#[test]
fn svg_writes_a_colorized_masked_image_as_it_shows() {
    let (mut s, _) = open(&gray_framed());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#000000", "contiguous": false, "tolerance": 0, "softness": 0})).unwrap();
    s.execute("edit.duplicate", &json!({})).unwrap();
    let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let text = r["text"].as_str().unwrap();
    assert_eq!(text.matches("data:image/png;base64,").count(), 1, "one shared image: {text}");
    assert_eq!(svg_image(text).to_rgba8().get_pixel(4, 4).0[3], 0, "the hidden black block covers nothing");
}

/// The opened masked image moved into what `wrap` makes of it (given the document, to take ids
/// from, and the image node).
fn wrapped(wrap: impl FnOnce(&mut Document, vectorcraft_doc::Node) -> vectorcraft_doc::Node) -> (Session, NodeId) {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    s.edit("Wrap", |d, _| {
        let (parent, index, _) = d.position(id).unwrap();
        let image = (*d.remove(id)?).clone();
        let holder = wrap(d, image);
        d.insert(parent, index, holder)?;
        Ok(())
    })
    .unwrap();
    (s, id)
}

/// The rectangle of the opened image's frame (12 × 10 at the origin) filled with `fill`.
fn frame(d: &mut Document, fill: vectorcraft_color::Paint) -> vectorcraft_doc::Node {
    let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 10.0));
    vectorcraft_doc::Node::path(d.alloc_id(), rect, vectorcraft_doc::Appearance::basic(fill, vectorcraft_color::Paint::None, 0.0))
}

/// An image in a clip group of its own frame, which the canvas draws straight into the clipping
/// path, shows its masked pixels.
#[test]
fn a_clipped_image_draws_its_masked_pixels() {
    let (s, id) = wrapped(|d, image| {
        let clip = frame(d, vectorcraft_color::Paint::None);
        vectorcraft_doc::Node::new(
            d.alloc_id(),
            NodeKind::Group { children: vec![std::sync::Arc::new(clip), std::sync::Arc::new(image)], clip: true },
        )
    });
    assert_eq!((drawn(doc(&s), id, 0, 0)[3], drawn(doc(&s), id, 4, 4)), (0, RED));
}

/// An image whose opacity mask is one white shape, which the canvas draws straight into the
/// shape, shows its masked pixels.
#[test]
fn an_image_masked_by_a_white_shape_draws_its_masked_pixels() {
    let (s, id) = wrapped(|d, image| {
        let white = frame(d, vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
        image.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true))))
    });
    assert_eq!((drawn(doc(&s), id, 0, 0)[3], drawn(doc(&s), id, 4, 4)), (0, RED));
}

/// Pasting into a document that has other pixels under the image's names renames them, and the
/// mask follows: the masked pixels come along under their new name, nothing is decoded again.
#[test]
fn paste_renames_the_masked_pixels_with_the_image() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let m = mask_of(doc(&s), id).unwrap();
    let masked = doc(&s).images[&m.key].bytes.clone();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let other = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba(RED)))));
    s.edit("Taken names", |d, _| {
        d.images.insert(m.key.clone(), other.clone());
        d.images.insert(m.from.clone(), other.clone());
        Ok(())
    })
    .unwrap();
    super::super::DECODES.with(|c| c.set(0));
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(super::super::DECODES.with(|c| c.get()), 0, "nothing is decoded to make the mask again");
    let id = s.doc().unwrap().selection.objects[0];
    let d = doc(&s);
    let (im, pasted) = (image_of(d, id), mask_of(d, id).unwrap());
    assert!(pasted.key != m.key && pasted.from != m.from, "renamed: {pasted:?}");
    assert!(pasted.made_for(&im));
    assert_eq!(d.images[&pasted.key].bytes, masked);
    assert_eq!((drawn(d, id, 0, 0)[3], drawn(d, id, 4, 4)), (0, RED));
}

/// Placing a document (as an editable copy) whose image has a mask brings the masked pixels, and
/// the mask follows names the placing document already uses for other pixels.
#[test]
fn placing_a_document_brings_the_masked_pixels() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let m = mask_of(doc(&s), id).unwrap();
    let file = vectorcraft_format::save_file(doc(&s));
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let other = ImageBlob::png(png(DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba(RED)))));
    s.edit("Taken names", |d, _| {
        d.images.insert(m.from.clone(), other.clone());
        Ok(())
    })
    .unwrap();
    super::super::DECODES.with(|c| c.set(0));
    let r =
        s.execute("file.place", &json!({"name": "art.vectorcraft", "dataBase64": vectorcraft_format::base64_encode(&file), "link": false})).unwrap();
    assert_eq!(super::super::DECODES.with(|c| c.get()), 0, "nothing is decoded to make the mask again: {r}");
    let d = doc(&s);
    let mut found = vec![];
    for root in d.art_roots() {
        root.walk(&mut |n| {
            if let (NodeKind::Image(im), Some(m)) = (&n.kind, Document::color_mask_of(n)) {
                found.push(((**im).clone(), m.clone()));
            }
        });
    }
    let [(im, placed)] = found.as_slice() else { panic!("one masked image: {found:?}") };
    assert!(placed.made_for(im) && placed.from != m.from, "the image was renamed and the mask follows: {placed:?}");
    let px = craft_image_codecs::decode(&d.images[&placed.key].bytes)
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
    assert_eq!((px.get_pixel(0, 0).0[3], px.get_pixel(4, 4).0), (0, RED));
}
