// Tests may unwrap and panic (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use craft_geom::{Rect, shapes};
use vectorcraft_doc::{Appearance, Document, Node};
use vectorcraft_format::{FormatError, SaveOptions, VERSION, save_with};

use super::*;

/// A 400 × 200 artboard with an ellipse on it.
fn doc() -> Document {
    let mut d = Document::new(400.0, 200.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    d.insert(Some(l), 0, Node::path(id, shapes::ellipse(Rect::new(20.0, 20.0, 380.0, 180.0)), Appearance::default_art())).unwrap();
    d
}

/// A `w` × `h` PNG of one opaque colour.
fn png(w: u32, h: u32) -> Vec<u8> {
    encode_png(&image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 60, 255])))
}

fn encode_png(img: &image::RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

fn saved(preview: Option<Vec<u8>>, compress: bool) -> Vec<u8> {
    save_with(&doc(), &SaveOptions { preview, compress, ..SaveOptions::default() }).unwrap()
}

#[test]
fn fit_keeps_proportions_within_the_bounds() {
    assert_eq!(fit(256, 128, 512.0, 512.0), Some((512, 256)));
    assert_eq!(fit(128, 256, 512.0, 512.0), Some((256, 512)));
    assert_eq!(fit(256, 128, 64.0, 16.0), Some((32, 16)));
    assert_eq!(fit(256, 1, 16.0, 16.0), Some((16, 1)), "never thinner than a pixel");
    assert_eq!(fit(256, 256, 1e9, 1e9), Some((MAX_THUMBNAIL_SIDE, MAX_THUMBNAIL_SIDE)), "capped");
    for (w, h, mw, mh) in [(0, 1, 9.0, 9.0), (1, 0, 9.0, 9.0), (1, 1, f64::NAN, 9.0), (1, 1, 9.0, f64::INFINITY), (1, 1, 0.5, 9.0), (1, 1, -3.0, 9.0)]
    {
        assert_eq!(fit(w, h, mw, mh), None, "{w}×{h} into {mw}×{mh}");
    }
}

#[test]
fn thumbnails_are_the_embedded_preview_scaled() {
    for compress in [false, true] {
        for (w, h) in [(256, 128), (2000, 1000)] {
            let t = thumbnail(&saved(Some(png(w, h)), compress), 512.0, 512.0).unwrap();
            assert_eq!((t.width, t.height), (512, 256), "{w}×{h}, compress {compress}");
            assert_eq!(t.rgba.len(), 512 * 256 * 4);
            assert_eq!(t.rgba[..4], [200, 30, 60, 255]);
        }
    }
    let same = thumbnail(&saved(Some(png(256, 128)), false), 256.0, 256.0).unwrap();
    assert_eq!((same.width, same.height), (256, 128));
}

#[test]
fn files_from_before_the_rename_and_older_versions_have_thumbnails() {
    let text = String::from_utf8(saved(Some(png(64, 32)), false)).unwrap();
    let legacy = text.replacen("\"format\":\"vectorcraft\"", "\"format\":\"drawcraft\"", 1);
    let expected = Picture { width: 128, height: 64, rgba: [200, 30, 60, 255].repeat(128 * 64) };
    assert_eq!(thumbnail(legacy.as_bytes(), 128.0, 128.0).unwrap(), expected);
    for version in 1..VERSION {
        let bytes = save_with(&doc(), &SaveOptions { version, preview: Some(png(64, 32)), ..SaveOptions::default() }).unwrap();
        assert_eq!(thumbnail(&bytes, 128.0, 128.0).unwrap(), expected, "version {version}");
    }
}

#[test]
fn transparent_pixels_do_not_tint_scaled_thumbnails() {
    let img = image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 0]).unwrap();
    let bytes = saved(Some(encode_png(&img)), false);
    let scaled = thumbnail(&bytes, 1.0, 1.0).unwrap();
    assert_eq!(scaled.rgba[..3], [255, 0, 0]);
    assert!((1..255).contains(&scaled.rgba[3]));
    assert_eq!(thumbnail(&bytes, 2.0, 1.0).unwrap().rgba, img.into_raw());
}

#[test]
fn rgba_conversion_counts_both_buffers() {
    let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(1, 1, image::Rgb([30, 60, 90])));
    assert!(matches!(rgba_within_budget(rgb.clone(), 6), Err(QuickLookError::BadPreview(_))));
    let rgba = rgba_within_budget(rgb, 7).unwrap();
    assert_eq!(rgba.get_pixel(0, 0).0, [30, 60, 90, 255]);
    assert_eq!(rgba_within_budget(image::DynamicImage::ImageRgba8(rgba), 4).unwrap().into_raw(), [30, 60, 90, 255]);
}

#[test]
fn files_without_anything_to_show_are_errors() {
    assert!(matches!(thumbnail(&saved(None, false), 128.0, 128.0), Err(QuickLookError::NoPreview)));
    let text = String::from_utf8(saved(Some(png(64, 32)), false)).unwrap();
    let newer = text.replacen(&format!("\"version\":{VERSION}"), "\"version\":99", 1);
    let e = thumbnail(newer.as_bytes(), 128.0, 128.0).unwrap_err();
    assert!(matches!(e, QuickLookError::Format(FormatError::TooNew(99))), "{e}");
    assert_eq!(e.code(), 3);
    assert!(matches!(preview(newer.as_bytes()), Err(QuickLookError::Format(FormatError::TooNew(99)))));
    for junk in [&b""[..], b"{}", b"not a document", b"\x1f\x8b\x08\x00junk", b"{\"format\":\"vectorcraft\",\"version\":4,\"preview\":7}"] {
        assert!(thumbnail(junk, 128.0, 128.0).is_err(), "{junk:?}");
        assert!(preview(junk).is_err(), "{junk:?}");
    }
    // Bytes that aren't a PNG, and a PNG larger than the extensions decode.
    assert!(matches!(thumbnail(&saved(Some(b"\x89PNG not really".to_vec()), false), 99.0, 99.0), Err(QuickLookError::BadPreview(_))));
    assert!(matches!(thumbnail(&saved(Some(png(MAX_EMBEDDED_SIDE + 1, 1)), false), 99.0, 99.0), Err(QuickLookError::BadPreview(_))));
    assert!(matches!(thumbnail(&saved(Some(png(8, 8)), false), f64::NAN, 99.0), Err(QuickLookError::Empty)));
}

#[test]
fn reading_stops_at_the_cap() {
    let dir = std::env::temp_dir().join(format!("vc-quicklook-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("doc.vectorcraft");
    std::fs::write(&path, saved(None, true)).unwrap();
    let len = std::fs::metadata(&path).unwrap().len();
    assert_eq!(read_file(&path, len).unwrap().len() as u64, len);
    assert!(matches!(read_file(&path, len - 1), Err(QuickLookError::TooLarge(n)) if n == len));
    assert!(matches!(read_file(&dir.join("missing.vectorcraft"), MAX_FILE), Err(QuickLookError::Read(_))));
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn reading_rejects_a_fifo_without_waiting_for_a_writer() {
    let pipe = std::env::temp_dir().join(format!("vc-quicklook-{}.fifo", std::process::id()));
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let (send, recv) = std::sync::mpsc::channel();
    let path = pipe.clone();
    std::thread::spawn(move || send.send(read_file(&path, MAX_FILE)));
    let result = recv.recv_timeout(std::time::Duration::from_secs(10));
    std::fs::remove_file(pipe).unwrap();
    assert!(matches!(result.unwrap(), Err(QuickLookError::Read(message)) if message == "not a regular file"));
}

#[test]
fn space_bar_returns_the_saved_png() {
    let embedded = png(256, 128);
    for compress in [false, true] {
        let reply = preview(&saved(Some(embedded.clone()), compress)).unwrap();
        assert_eq!(reply.png, embedded);
        assert_eq!((reply.width, reply.height), (256, 128));
    }
    assert!(matches!(preview(&saved(None, true)), Err(QuickLookError::NoPreview)));
    assert!(matches!(preview(&saved(Some(b"bad PNG".to_vec()), false)), Err(QuickLookError::BadPreview(_))));
}

#[test]
fn space_bar_shows_retina_previews_at_two_pixels_a_point() {
    let side = vectorcraft_format::PREVIEW_SIDE;
    let retina = preview(&saved(Some(png(side, side / 2)), true)).unwrap();
    assert_eq!(retina.points(), (f64::from(side / 2), f64::from(side / 4)));
    let older = preview(&saved(Some(png(256, 128)), false)).unwrap();
    assert_eq!(older.points(), (256.0, 128.0), "a preview from before keeps one pixel a point");
    let just_over = Preview { png: Vec::new(), width: 100, height: vectorcraft_format::PREVIEW_MAX + 1 };
    assert_eq!(just_over.points(), (50.0, f64::from(vectorcraft_format::PREVIEW_MAX + 1) / 2.0));
}

#[test]
fn retina_thumbnails_scale_the_large_preview_down() {
    let side = vectorcraft_format::PREVIEW_SIDE;
    let bytes = saved(Some(png(side, side / 2)), true);
    // Finder's 256-point icon on a Retina screen asks for 512 pixels, on another screen for 256.
    for request in [512.0, 256.0, 32.0] {
        let t = thumbnail(&bytes, request, request).unwrap();
        assert_eq!((f64::from(t.width), f64::from(t.height)), (request, request / 2.0), "{request} px");
        assert_eq!(t.rgba[..4], [200, 30, 60, 255]);
    }
    let whole = thumbnail(&bytes, f64::from(side), f64::from(side)).unwrap();
    assert_eq!((whole.width, whole.height), (side, side / 2), "the largest preview VectorCraft saves decodes whole");
}
