//! Clipboard flavours (M4.57): PNG, PDF and plain text out; bitmaps, plain text and PDF in; the
//! Clipboard Handling preferences.

use serde_json::{Value, json};

use crate::cmd::clipboard::{BITMAP, EMF, EPS, SVG};
use crate::*;

use crate::cmd::clipboard::{AICB, FREEHAND_8, FREEHAND_9, art_command, read_art};

include!("support/clipflavours.rs");

/// An image read apart from the session (off the UI thread in the desktop app) loads as
/// `clipboard.importImage` loads its bytes: the same reply and clipboard, and the same errors.
#[test]
fn an_image_read_apart_loads_as_import_image_loads_it() {
    let mut bmp = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(30, 20, image::Rgb([200, 40, 40]))).into();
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
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Bmp, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| bmp.extend_from_slice(&__b))
    }
    .unwrap();
    let (mut at_once, mut apart) = (session(), session());
    let p = json!({"mime": "image/bmp", "center": [100, 80]});
    let mut with_data = p.clone();
    with_data["dataBase64"] = json!(vectorcraft_format::base64_encode(&bmp));
    let r = run(&mut at_once, "clipboard.importImage", with_data);
    let read = crate::cmd::clipboard::read_image(&bmp).unwrap();
    assert_eq!(apart.import_image_read(read, &p).unwrap(), r);
    assert_eq!(apart.clipboard, at_once.clipboard);
    assert!(apart.image_hand_off.is_none());
    // Errors: bytes that aren't a picture, and a type that isn't a bitmap.
    let not_a_picture = at_once.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(b"hello")})).unwrap_err();
    assert_eq!(crate::cmd::clipboard::read_image(b"hello").err().map(|e| e.to_string()), Some(not_a_picture.to_string()));
    let read = crate::cmd::clipboard::read_image(&bmp).unwrap();
    let svg = apart.import_image_read(read, &json!({"mime": SVG})).unwrap_err();
    assert!(svg.to_string().contains("isn't a bitmap"), "{svg}");
    assert!(apart.image_hand_off.is_none() && apart.clipboard == at_once.clipboard, "nothing loaded");
}

/// Art read on another thread loads what its command loads from the same bytes, with the same reply
/// and the same error, and leaves nothing handed over.
#[test]
fn art_read_apart_loads_as_its_command_does() {
    let mut other = session();
    copy_red_square(&mut other);
    let emf = decode(&run(&mut other, "document.export", json!({"format": "emf"})));
    let eps = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n1 0 0 setrgbcolor 0 0 30 30 rectfill\nshowpage\n".to_vec();
    let cases = [
        (FREEHAND_9, vectorcraft_freehand::synth::demo_at(9)),
        (FREEHAND_8, vectorcraft_freehand::synth::demo_at(8)),
        (AICB, LEGACY_PATHS.to_vec()),
        (EPS, eps),
        (EPS, PREVIEW_EPS.to_vec()),
        (EMF, emf),
    ];
    for (mime, bytes) in cases {
        let cmd = art_command(mime).unwrap();
        let (mut at_once, mut apart) = (session(), session());
        let r = run(&mut at_once, cmd, json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "center": [100, 80]}));
        let read = read_art(mime, &bytes).unwrap_or_else(|e| panic!("{mime}: {e}"));
        assert_eq!(read.is_preview(), r["preview"] == true, "{mime}: {r}");
        assert_eq!(apart.import_art_read(read, &json!({"center": [100, 80]})).unwrap(), r, "{mime}");
        assert!(r["count"].as_u64().unwrap() > 0, "{mime}: {r}");
        assert_eq!(apart.clipboard, at_once.clipboard, "{mime}");
        assert!(apart.art_hand_off.is_none(), "{mime}");
        // Bytes of another form are the command's error, and the clipboard keeps what it held.
        let refused = at_once.execute(cmd, &json!({"dataBase64": vectorcraft_format::base64_encode(b"hello")})).unwrap_err();
        assert_eq!(read_art(mime, b"hello").err().map(|e| e.to_string()), Some(refused.to_string()), "{mime}");
        assert_eq!(apart.clipboard, at_once.clipboard, "{mime}: the clipboard changed");
    }
    // A type with its own reader elsewhere is not read as art.
    assert!(read_art(SVG, b"<svg/>").is_err() && art_command(SVG).is_none() && art_command(BITMAP).is_none());
}

/// Without a document the command is refused, and the art handed over is dropped.
#[test]
fn art_handed_to_a_refused_command_is_dropped() {
    let mut s = Session::new();
    let read = read_art(AICB, LEGACY_PATHS).unwrap();
    assert!(s.import_art_read(read, &json!({})).is_err());
    assert!(s.art_hand_off.is_none() && s.clipboard.is_empty());
}
