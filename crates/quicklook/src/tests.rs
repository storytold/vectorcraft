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
fn finder_refuses_a_document_past_the_json_budget() {
    use std::io::Write as _;

    let dir = std::env::temp_dir().join(format!("vc-finder-budget-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("preview.vectorcraft");
    let valid = saved(Some(png(64, 32)), false);
    std::fs::write(&path, saved(Some(png(64, 32)), true)).unwrap();
    let compressed = finder_preview(&path).unwrap();
    assert_eq!((compressed.width, compressed.height), (64, 32));
    assert_eq!(compressed.png, png(64, 32));
    std::fs::write(&path, &valid).unwrap();
    let image = finder_thumbnail(&path, 64.0, 64.0).unwrap();
    assert_eq!((image.width, image.height), (64, 32));
    assert_eq!(image.rgba[..4], [200, 30, 60, 255]);

    // Keep the same valid preview under an envelope larger than the Finder budget.
    let mut file = File::create(&path).unwrap();
    file.write_all(b"{\"padding\":\"").unwrap();
    std::io::copy(&mut std::io::repeat(b'x').take(FINDER_CAPS.json), &mut file).unwrap();
    file.write_all(b"\",").unwrap();
    file.write_all(valid.strip_prefix(b"{").unwrap()).unwrap();
    drop(file);
    assert!(matches!(finder_thumbnail(&path, 64.0, 64.0), Err(QuickLookError::FinderReadLimit)));
    assert!(matches!(finder_preview(&path), Err(QuickLookError::FinderReadLimit)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn streaming_preview_stops_at_the_end_of_the_requested_blob() {
    use std::io::Cursor;
    use vectorcraft_format::{BLOB_MAGIC, preview_from_reader};

    let png = png(64, 32);
    let native = saved(None, false);
    let document = std::str::from_utf8(native.strip_prefix(b"{").unwrap()).unwrap();
    let json = format!("{{\"preview\":{{\"mime\":\"image/png\",\"blob\":[50,{}]}},{document}", png.len());
    let caps = ReadCaps { json: json.len() as u64, blobs: 50 + png.len() as u64 };
    let mut bytes = json.into_bytes();
    bytes.extend_from_slice(BLOB_MAGIC);
    bytes.extend_from_slice(&[0; 50]);
    bytes.extend_from_slice(&png);
    let end = bytes.len();
    bytes.resize(end + (128 << 10), 3);
    let mut input = Cursor::new(&bytes);
    assert_eq!(preview_from_reader(&mut input, caps).unwrap(), Some(png));
    assert_eq!(input.position() as usize, end);
    assert!(matches!(preview_from_reader(Cursor::new(&bytes), ReadCaps { blobs: caps.blobs - 1, ..caps }), Err(FormatError::TooBig)));

    let mut input = Cursor::new(&bytes);
    let picture = thumbnail_from_reader(&mut input, bytes.len() as u64, 64.0, 64.0, || false).unwrap();
    assert_eq!((picture.width, picture.height), (64, 32));
    assert_eq!(picture.rgba[..4], [200, 30, 60, 255]);
    // BufReader may read ahead, but the thumbnail must leave the bulk of the document tail unread.
    assert!(input.position() < bytes.len() as u64 - (64 << 10));
    assert!(matches!(thumbnail_from_reader(Cursor::new(&bytes), end as u64 - 1, 64.0, 64.0, || false), Err(QuickLookError::ReadLimit)));
}

#[test]
fn streaming_thumbnail_reports_read_errors_and_retries_interrupted_reads() {
    struct FailingReader<'a>(&'a [u8]);

    impl Read for FailingReader<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(io::Error::other("document read failed"));
            }
            self.0.read(buf)
        }
    }

    struct InterruptedOnce<'a> {
        bytes: &'a [u8],
        interrupt: bool,
    }

    impl Read for InterruptedOnce<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if std::mem::take(&mut self.interrupt) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            self.bytes.read(buf)
        }
    }

    let bytes = saved(Some(png(64, 32)), false);
    let reader = FailingReader(&bytes[..bytes.len() / 2]);
    let result = thumbnail_from_reader(reader, bytes.len() as u64, 64.0, 64.0, || false);
    assert!(matches!(result, Err(QuickLookError::Read(message)) if message == "document read failed"));

    let reader = InterruptedOnce { bytes: &bytes, interrupt: true };
    let picture = thumbnail_from_reader(reader, bytes.len() as u64, 64.0, 64.0, || false).unwrap();
    assert_eq!(picture, thumbnail(&bytes, 64.0, 64.0).unwrap());
}

#[test]
fn streaming_thumbnail_stops_before_the_next_read_when_canceled() {
    use std::cell::Cell;

    struct FirstChunk<'a> {
        bytes: &'a [u8],
        read: &'a Cell<bool>,
    }

    impl Read for FirstChunk<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            assert!(!self.read.replace(true), "the inner reader is called only for the first chunk");
            self.bytes.read(buf)
        }
    }

    let bytes = saved(Some(png(64, 32)), false);
    let read = Cell::new(false);
    let reader = FirstChunk { bytes: &bytes[..bytes.len() / 2], read: &read };
    let result = thumbnail_from_reader(reader, bytes.len() as u64, 64.0, 64.0, || read.get());
    assert!(read.get(), "the first chunk was read");
    assert!(matches!(result, Err(QuickLookError::Read(message)) if message == "preview read canceled"));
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
    for junk in [&b""[..], b"{}", b"not a document", b"\x1f\x8b\x08\x00junk", b"{\"format\":\"vectorcraft\",\"version\":4,\"preview\":7}"] {
        assert!(thumbnail(junk, 128.0, 128.0).is_err(), "{junk:?}");
    }
    // Bytes that aren't a PNG, and a PNG larger than the reader decodes.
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
    let streamed = thumbnail_from_opened(open_regular(&path).unwrap(), len - 1, 64.0, 64.0, || false);
    assert!(matches!(streamed, Err(QuickLookError::TooLarge(n)) if n == len));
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
fn thumbnails_scale_the_large_preview_down() {
    let side = vectorcraft_format::PREVIEW_SIDE;
    let bytes = saved(Some(png(side, side / 2)), true);
    for request in [512.0, 256.0, 32.0] {
        let t = thumbnail(&bytes, request, request).unwrap();
        assert_eq!((f64::from(t.width), f64::from(t.height)), (request, request / 2.0), "{request} px");
        assert_eq!(t.rgba[..4], [200, 30, 60, 255]);
    }
    let whole = thumbnail(&bytes, f64::from(side), f64::from(side)).unwrap();
    assert_eq!((whole.width, whole.height), (side, side / 2), "the largest preview VectorCraft saves decodes whole");
}

#[test]
fn thumbnails_down_to_a_size_never_enlarge_the_preview() {
    let bytes = saved(Some(png(256, 128)), false);
    let t = thumbnail_down_to(&bytes, 128).unwrap().unwrap();
    assert_eq!((t.width, t.height), (128, 64));
    assert_eq!(thumbnail_down_to(&bytes, 256).unwrap().map(|t| (t.width, t.height)), Some((256, 128)), "the preview's own size");
    assert!(thumbnail_down_to(&bytes, 257).unwrap().is_none(), "a smaller preview is not scaled up");
    assert!(matches!(thumbnail_down_to(&saved(None, false), 64), Err(QuickLookError::NoPreview)));
    let png = t.to_png().unwrap();
    let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
    assert_eq!(back.color(), image::ColorType::Rgba8);
    assert_eq!(back.into_rgba8().into_raw(), t.rgba, "the PNG holds the scaled pixels");
}
