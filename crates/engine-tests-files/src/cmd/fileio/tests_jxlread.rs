//! Reading JPEG XL images: the bare codestream and the container, alpha, 16-bit samples, the size
//! check before decoding, and damaged files refused without a panic.

use serde_json::json;
use zune_core::bit_depth::BitDepth;
use zune_core::colorspace::ColorSpace;
use zune_core::options::EncoderOptions;

use super::jxlread::{decode, is_jxl};
use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_jxlread.rs");

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// The pixels of the one image the active document holds.
fn stored_pixels(s: &Session) -> Vec<[u8; 4]> {
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.images.len(), 1);
    let blob = doc.images.values().next().unwrap();
    assert_eq!(blob.mime, "image/png", "stored as PNG");
    image::load_from_memory(&blob.bytes).unwrap().to_rgba8().pixels().map(|p| p.0).collect()
}

#[test]
fn jxl_images_open_and_place_with_their_pixels_and_alpha() {
    let bare = rgba8();
    let boxed = container(&bare);
    assert!(is_jxl(&bare) && is_jxl(&boxed) && !is_jxl(b"\xff\xd8\xff"));
    for (name, bytes) in [("bare.jxl", &bare), ("boxed.jxl", &boxed), ("named-wrong.png", &boxed)] {
        let mut s = Session::new();
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": b64(bytes)})).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(r["format"], "jxl", "{name}: told by its content");
        let ab = s.doc().unwrap().doc.artboards[0].rect;
        assert_eq!((ab.width(), ab.height()), (3.0, 2.0), "{name}: 72 ppi, one point a pixel");
        assert_eq!(stored_pixels(&s), RGBA, "{name}");
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": b64(bytes)})).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(3.0), Some(2.0)), "{name}: {r}");
        assert_eq!(stored_pixels(&s), RGBA, "{name}: placed");
    }
    assert!(OPEN_EXTS.contains(&"jxl") && PLACE_EXTS.contains(&"jxl"));
    assert!(open_filters().any(|f| f == ("JPEG XL", &["jxl"][..])) && place_filters().any(|f| f == ("JPEG XL", &["jxl"][..])));
}

#[test]
fn container_exif_resolution_sizes_open_and_place() {
    let bare = rgba8();
    let mut f = container(&[]);
    f.truncate(32);
    let mut exif = Vec::new();
    exif.extend(4u32.to_be_bytes());
    exif.extend(b"Exif");
    exif.extend(b"II*\0");
    exif.extend(8u32.to_le_bytes());
    exif.extend(3u16.to_le_bytes());
    for (tag, value) in [(282u16, 50u32), (283, 58), (296, 2)] {
        exif.extend(tag.to_le_bytes());
        exif.extend((if tag == 296 { 3u16 } else { 5 }).to_le_bytes());
        exif.extend(1u32.to_le_bytes());
        exif.extend(value.to_le_bytes());
    }
    exif.extend(0u32.to_le_bytes());
    for value in [144u32, 1, 72, 1] {
        exif.extend(value.to_le_bytes());
    }
    f.extend((8 + exif.len() as u32).to_be_bytes());
    f.extend(b"Exif");
    f.extend(&exif);
    f.extend((8 + bare.len() as u32).to_be_bytes());
    f.extend(b"jxlc");
    f.extend(&bare);
    assert_eq!(super::ppi::resolution(&f), Some((144.0, 72.0)));
    assert_eq!(super::ppi::resolution(&bare), None);
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "resolved.jxl", "dataBase64": b64(&f)})).unwrap();
    let rect = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((rect.width(), rect.height()), (1.5, 2.0));
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let r = s.execute("file.place", &json!({"name": "resolved.jxl", "dataBase64": b64(&f)})).unwrap();
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(1.5), Some(2.0)));
    assert_eq!(super::ppi::resolution(&s.doc().unwrap().doc.images.values().next().unwrap().bytes), Some((144.0, 72.0)));
}

/// A `.jxl` file copied in a file manager pastes as its image.
#[test]
fn a_copied_jxl_file_pastes_as_its_image() {
    use crate::cmd::clipboard::{FILE_HEAD, PASTE_ORDER, file_flavour};
    let f = container(&rgba8());
    let mime = file_flavour("copied.jxl", &f[..f.len().min(FILE_HEAD)], &PASTE_ORDER);
    assert_eq!(mime, Some("image/jxl"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let r = s.execute("clipboard.importImage", &json!({"dataBase64": b64(&f), "mime": mime})).unwrap();
    assert_eq!((r["pixelWidth"].as_u64(), r["pixelHeight"].as_u64()), (Some(3), Some(2)), "{r}");
    s.execute("edit.paste", &json!({})).unwrap();
    assert_eq!(stored_pixels(&s), RGBA);
}

#[test]
fn sixteen_bit_samples_become_eight_bits() {
    let rgb: [[u16; 3]; 4] = [[0x0000, 0x8080, 0xffff], [0x1234, 0x80ff, 0x7f00], [0xff00, 0x00ff, 0x4000], [0xc000, 0x0101, 0xfefe]];
    let samples: Vec<u8> = rgb.as_flattened().iter().flat_map(|v| v.to_ne_bytes()).collect();
    let f = jxl(2, 2, ColorSpace::RGB, BitDepth::Sixteen, &samples);
    let to8 = |v: u16| (f64::from(v) / 65535.0 * 255.0).round() as u8;
    let want: Vec<[u8; 4]> = rgb.iter().map(|p| [to8(p[0]), to8(p[1]), to8(p[2]), 255]).collect();
    assert_eq!(decode(&f, 1 << 30).unwrap().0.pixels().map(|p| p.0).collect::<Vec<_>>(), want);
    // Gray, 16 bits, in the container, opened as a document.
    let gray: Vec<u8> = [0xffffu16, 0x8080, 0x0000, 0x4040].iter().flat_map(|v| v.to_ne_bytes()).collect();
    let f = container(&jxl(2, 2, ColorSpace::Luma, BitDepth::Sixteen, &gray));
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "gray.jxl", "dataBase64": b64(&f)})).unwrap();
    assert_eq!(stored_pixels(&s), [[255, 255, 255, 255], [128, 128, 128, 255], [0, 0, 0, 255], [64, 64, 64, 255]]);
}

/// A bare codestream that is only a header: `w` × `h` pixels and default metadata.
fn header_only(w: u32, h: u32) -> Vec<u8> {
    // Each field's bits, read from the lowest bit of each byte up: `div8`, the height as a U32
    // (selector 3: 1 + 30 bits), `ratio` 0, the width likewise, then `all_default` for the
    // metadata and `default_m` for the transform data.
    let fields = [(0, 1), (3, 2), (h - 1, 30), (0, 3), (3, 2), (w - 1, 30), (1, 1), (1, 1)];
    let (mut out, mut acc, mut n) = (vec![0xff, 0x0a], 0u64, 0);
    for (v, bits) in fields {
        acc |= u64::from(v) << n;
        n += bits;
        while n >= 8 {
            out.push(acc as u8);
            (acc, n) = (acc >> 8, n - 8);
        }
    }
    out.push(acc as u8);
    out
}

#[test]
fn an_image_too_large_is_refused_from_its_header() {
    // The header of a 100000 × 100000 image (40 GB as RGBA), with no pixel data after it.
    let huge = header_only(100_000, 100_000);
    assert_eq!(decode(&huge, MAX_RASTER_ALLOC).unwrap_err(), "an image of 100000 × 100000 pixels is too large to draw");
    let mut s = Session::new();
    let e = s.execute("document.open", &json!({"name": "huge.jxl", "dataBase64": b64(&huge)})).unwrap_err().to_string();
    assert!(e.contains("too large to draw"), "{e}");
    // The allowance counts RGBA bytes: 3 × 2 pixels take 24.
    assert!(decode(&rgba8(), 23).unwrap_err().contains("too large"));
    assert!(decode(&rgba8(), 1 << 20).is_ok());
}

/// The decoder's buffers take more than the image as RGBA. When they need more than the allowance,
/// the image is too large to draw, as when its size alone is.
#[test]
fn an_image_whose_decoder_buffers_pass_the_allowance_is_too_large() {
    assert_eq!(decode(&rgba8(), 24).unwrap_err(), "an image of 3 × 2 pixels is too large to draw");
    let gray: Vec<u8> = (0..64 * 64).map(|i| (i % 251) as u8).collect();
    let f = container(&jxl(64, 64, ColorSpace::Luma, BitDepth::Eight, &gray));
    assert_eq!(decode(&f, 64 * 64 * 4).unwrap_err(), "an image of 64 × 64 pixels is too large to draw");
    assert!(decode(&f, 1 << 20).is_ok());
    // A file cut short is still reported as cut short or unreadable.
    let e = decode(&f[..f.len() - 3], 1 << 20).unwrap_err();
    assert!(!e.contains("too large"), "{e}");
}

/// A container's Exif and Brotli-compressed boxes are left out: an unreadable `brob` box before the
/// codestream doesn't stop the image from opening.
#[test]
fn metadata_boxes_are_not_read() {
    let mut f = container(&[]);
    f.truncate(32); // the signature and `ftyp`
    let mut boxed = |ty: &[u8], body: &[u8]| {
        f.extend((8 + body.len() as u32).to_be_bytes());
        f.extend(ty);
        f.extend(body);
    };
    boxed(b"Exif", &[0, 0, 0, 0, b'M', b'M', 0, 42]);
    boxed(b"brob", &[b'x', b'm', b'l', b' ', 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]);
    boxed(b"jxlc", &rgba8());
    assert_eq!(decode(&f, 1 << 30).unwrap().0.pixels().map(|p| p.0).collect::<Vec<_>>(), RGBA);
}

#[test]
fn damaged_files_are_refused_without_a_panic() {
    let good = rgba8();
    for n in 0..good.len() {
        assert!(decode(&good[..n], 1 << 30).is_err(), "cut at {n}");
    }
    // Every byte changed in turn: an error or an image, never a panic.
    for i in 0..good.len() {
        for v in [0, 1, 0x7f, 0x80, 0xff] {
            let mut f = good.clone();
            f[i] = v;
            let _ = decode(&f, 1 << 30);
        }
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let cut = &good[..good.len() - 3];
    assert!(s.execute("file.place", &json!({"name": "cut.jxl", "dataBase64": b64(cut)})).is_err());
}

/// A JPEG XL export holds the pixels and the transparency the PNG export does, in an image of more
/// than one coded group, and an export too small for the encoder is refused with the reason.
#[test]
fn exported_jxl_images_hold_the_exported_pixels() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 240, "height": 150})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 60})).unwrap();
    let mut file = |format: &str, options: serde_json::Value| {
        let mut p = options;
        p["format"] = json!(format);
        let r = s.execute("document.serialize", &p).map_err(|e| e.to_string())?;
        Ok::<_, String>(vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap())
    };
    let png = image::load_from_memory(&file("png", json!({"scale": 2})).unwrap()).unwrap().to_rgba8();
    let bytes = file("jxl", json!({"scale": 2})).unwrap();
    assert!(is_jxl(&bytes));
    let read = image::load_from_memory(&super::load::raster_image(&bytes).unwrap().blob.bytes).unwrap().to_rgba8();
    assert!(png.pixels().any(|p| p[3] == 0) && png.pixels().any(|p| (1..255).contains(&p[3])), "clear and partly clear pixels");
    assert!(read == png, "{:?} and {:?}: other pixels", read.dimensions(), png.dimensions());
    for rect in [[0, 0, 50, 1], [0, 0, 1, 50]] {
        let e = file("jxl", json!({"rect": rect})).unwrap_err();
        assert!(e.contains("too small for JPEG XL"), "{rect:?}: {e}");
    }
    assert!(is_jxl(&file("jxl", json!({"rect": [0, 0, 2, 2]})).unwrap()), "the smallest image");
}
