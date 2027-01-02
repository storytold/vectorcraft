//! JPEG Options: colour model, coding method, scans, profile and image maps; JPEG files named
//! `.jpe`, `.jfif`, `.jfi` and `.jif` open and place.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_jpeg.rs");

/// The JPEG's SOF marker and the number of components in its frame header.
fn frame(file: &[u8]) -> (u8, u8) {
    let mut i = 2;
    while !(0xC0..=0xC2).contains(&file[i + 1]) {
        i += 2 + u16::from_be_bytes([file[i + 2], file[i + 3]]) as usize;
    }
    (file[i + 1], file[i + 9])
}

#[test]
fn jpeg_options_reach_the_file() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let jpg = |s: &mut Session, p: Value| b64(&s.execute("document.export", &merge(json!({"format": "jpg"}), p)).unwrap());
    assert_eq!(frame(&jpg(&mut s, json!({}))), (0xC0, 3), "baseline RGB by default");
    assert_eq!(frame(&jpg(&mut s, json!({"colorModel": "cmyk"}))), (0xC0, 4));
    assert_eq!(frame(&jpg(&mut s, json!({"colorModel": "grayscale"}))), (0xC0, 1));
    assert_eq!(frame(&jpg(&mut s, json!({"method": "progressive", "scans": 5}))).0, 0xC2);
    let icc = |f: &[u8]| f.windows(12).any(|w| w == b"ICC_PROFILE\0");
    assert!(icc(&jpg(&mut s, json!({}))) && !icc(&jpg(&mut s, json!({"embedIcc": false}))));
    assert!(jpg(&mut s, json!({"quality": 0})).len() < jpg(&mut s, json!({"quality": 100})).len());
    for bad in [json!({"colorModel": "lab"}), json!({"method": "fast"}), json!({"imageMap": "both"})] {
        assert!(s.execute("document.export", &merge(json!({"format": "jpg"}), bad.clone())).is_err(), "{bad}");
    }
    let r = s.execute("document.formats", &json!({})).unwrap();
    let jpg = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "jpg").unwrap();
    for k in ["colorModel", "method", "scans", "embedIcc", "imageMap"] {
        assert!(jpg["options"].get(k).is_some(), "{k}");
    }
}

/// The profile of a JPEG, and whether its samples are color or gray, are read at every width that the
/// format has, also past the 16384 pixels that the reader of its headers takes.
#[test]
fn the_profile_of_a_jpeg_is_read_at_any_width() {
    use image::ExtendedColorType::{L8, Rgb8};
    use image::ImageEncoder as _;
    use vectorcraft_color::cms::{DISPLAY_P3, GRAY, icc_bytes};

    let (gray, p3) = (icc_bytes(GRAY).unwrap().to_vec(), icc_bytes(DISPLAY_P3).unwrap().to_vec());
    for (width, kind, icc) in [(8, L8, gray.clone()), (8, Rgb8, p3.clone()), (8, Rgb8, vec![]), (20_000, L8, gray), (20_000, Rgb8, p3)] {
        let mut file = vec![];
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut file);
        encoder.set_icc_profile(icc.clone()).unwrap();
        encoder.encode(&vec![128; width as usize * usize::from(kind.channel_count())], width, 1, kind).unwrap();
        assert_eq!(pixel_icc(&file), Some((icc, kind == Rgb8)), "{width} pixels wide, {kind:?}");
    }
}

/// An image map links to web, mail and relative URLs, and leaves out an object with a `javascript:`,
/// `vbscript:`, `data:` or `file:` URL, with one warning. With no other link, no map is written.
#[test]
fn an_image_map_leaves_out_script_and_file_urls_with_a_warning() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let export = |s: &mut Session, kind: &str| {
        let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": kind})).unwrap();
        let map = r["linked"].as_array().and_then(|l| l.first()).map(|m| String::from_utf8(b64(m)).unwrap());
        let warned = r["warnings"].as_array().into_iter().flatten().filter(|w| *w == imagemap::LINKS_LEFT_OUT).count();
        (map, warned)
    };
    for kind in ["client", "server"] {
        for url in ["https://example.com/a", "mailto:a@example.com", "page.html", "#part", "a/b.html?t=1:2"] {
            s.execute("attributes.set", &json!({"url": url, "imageMap": "rectangle"})).unwrap();
            let (map, warned) = export(&mut s, kind);
            assert!(map.is_some_and(|m| m.contains(url)) && warned == 0, "{kind} {url}");
        }
        for url in ["javascript:alert(1)", " JavaScript:alert(1)", "java\tscript:alert(1)", "VBScript:x", "data:text/html,x", "file:///etc/passwd"] {
            s.execute("attributes.set", &json!({"url": url, "imageMap": "rectangle"})).unwrap();
            assert_eq!(export(&mut s, kind), (None, 1), "{kind} {url:?}");
        }
    }
    // Beside a left-out object, the other links are still written.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    s.execute("attributes.set", &json!({"url": "page.html", "imageMap": "rectangle"})).unwrap();
    let (map, warned) = export(&mut s, "client");
    let map = map.expect("the map of the other object");
    assert!(map.contains("href=\"page.html\"") && !map.contains("file:"), "{map}");
    assert_eq!(warned, 1);
    // Without an image map there is nothing to warn about.
    assert_eq!(export(&mut s, "none"), (None, 0));
}
