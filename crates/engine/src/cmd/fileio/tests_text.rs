//! Export As Text, WebP options and Save for Office Documents.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_text.rs");

fn text(s: &mut Session, x: f64, y: f64, t: &str) -> u64 {
    s.execute("text.create", &json!({"x": x, "y": y, "text": t})).unwrap()["id"].as_u64().unwrap()
}

#[test]
fn text_export_writes_the_stories_in_stacking_order() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    text(&mut s, 10.0, 200.0, "Back story\nsecond line");
    let front = text(&mut s, 10.0, 40.0, "Front");
    // A thread of two frames is one story, written once.
    let a =
        s.execute("text.create", &json!({"x": 10, "y": 80, "text": "Threaded words", "area": {"width": 120, "height": 40}})).unwrap()["id"].clone();
    let b = s.execute("text.create", &json!({"x": 200, "y": 80, "text": "", "area": {"width": 120, "height": 40}})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    // Hidden objects are left out.
    let hidden = text(&mut s, 10.0, 260.0, "Hidden");
    s.execute("select.set", &json!({"ids": [hidden]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();

    let export = |s: &mut Session, p: Value| b64(&s.execute("document.export", &merge(json!({"format": "txt"}), p)).unwrap());
    let utf8 = String::from_utf8(export(&mut s, json!({}))).unwrap();
    assert_eq!(utf8, "Back story\nsecond line\nFront\nThreaded words\n", "back to front, one line ending after each line");
    let crlf = export(&mut s, json!({"lineEndings": "crlf"}));
    assert_eq!(String::from_utf8(crlf).unwrap(), utf8.replace('\n', "\r\n"));
    let utf16 = export(&mut s, json!({"encoding": "utf16"}));
    assert_eq!(&utf16[..2], [0xFF, 0xFE], "byte order mark");
    let units: Vec<u16> = utf16[2..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    assert_eq!(String::from_utf16(&units).unwrap(), utf8);
    // Only the selection.
    s.execute("select.set", &json!({"ids": [front]})).unwrap();
    assert_eq!(export(&mut s, json!({"selectionOnly": true})), b"Front\n");
    for bad in [json!({"encoding": "latin1"}), json!({"lineEndings": "cr"})] {
        assert!(s.execute("document.export", &merge(json!({"format": "txt"}), bad.clone())).is_err(), "{bad}");
    }
    // A .txt path picks the format.
    let dir = std::env::temp_dir().join(format!("vc-text-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("story.txt");
    assert_eq!(s.execute("document.export", &json!({"path": path.to_string_lossy()})).unwrap()["format"], "txt");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), utf8);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn text_export_ends_a_line_at_a_forced_line_break() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    text(&mut s, 10.0, 40.0, "One\u{2028}Two");
    let file = b64(&s.execute("document.export", &json!({"format": "txt", "lineEndings": "crlf"})).unwrap());
    assert_eq!(String::from_utf8(file).unwrap(), "One\r\nTwo\r\n");
}

#[test]
fn webp_is_lossless_by_default_and_lossy_when_asked() {
    let mut s = varied_art();
    let export = |s: &mut Session, p: Value| -> (Vec<u8>, Value) {
        let r = s.execute("document.export", &merge(json!({"format": "webp", "background": "white"}), p)).unwrap();
        (b64(&r), r["warnings"].clone())
    };
    let (lossless, warnings) = export(&mut s, json!({}));
    assert_eq!(webp_chunks(&lossless), [*b"VP8X", *b"ICCP", *b"VP8L"], "lossless with the profile by default");
    assert_eq!(warnings, json!([]));
    // Quality doesn't change a lossless file.
    assert_eq!(export(&mut s, json!({"lossless": true, "quality": 10})).0, lossless);

    let (lossy, warnings) = export(&mut s, json!({"lossless": false}));
    assert_eq!(webp_chunks(&lossy), [*b"VP8X", *b"ICCP", *b"VP8 "], "opaque art has no alpha chunk");
    assert_eq!(warnings, json!([]), "no note: the file is lossy");
    assert_eq!(export(&mut s, json!({"lossless": false, "quality": 90})).0, lossy, "quality 90 by default");
    // At quality 90 each channel stays within 4 levels of the exact pixels on average.
    let ((w, h, exact), (lw, lh, near)) = (rgba(&lossless), rgba(&lossy));
    assert_eq!((lw, lh), (w, h));
    assert_eq!((w, h), (120, 80));
    let diff: u64 = exact.iter().zip(&near).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
    let mean = diff as f64 / exact.len() as f64;
    assert!(mean <= 4.0, "mean difference {mean}");
    // Lower quality, smaller file.
    let low = export(&mut s, json!({"lossless": false, "quality": 10})).0;
    let high = export(&mut s, json!({"lossless": false, "quality": 95})).0;
    assert_eq!(webp_chunks(&low), [*b"VP8X", *b"ICCP", *b"VP8 "]);
    assert!(low.len() < high.len(), "{} vs {} bytes", low.len(), high.len());
    for q in [0, 100] {
        let file = export(&mut s, json!({"lossless": false, "quality": q, "embedIcc": false})).0;
        assert_eq!(webp_chunks(&file), [*b"VP8 "], "quality {q}: a plain lossy file without the profile");
    }
}
