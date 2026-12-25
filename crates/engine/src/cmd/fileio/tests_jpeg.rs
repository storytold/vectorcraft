//! JPEG Options: colour model, coding method, scans, profile and image maps; JPEG files named
//! `.jpe`, `.jfif`, `.jfi` and `.jif` open and place.

use serde_json::{Value, json};

use super::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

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

#[test]
fn image_maps_list_the_objects_with_a_url() {
    let mut s = session();
    // Areas cover the visual bounds: no stroke, so they are the shapes' own.
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 5, "width": 20, "height": 10})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/a?b=1&c=2", "imageMap": "rectangle"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 35, "y": 20, "width": 20, "height": 10})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/round", "imageMap": "polygon"})).unwrap();
    // A URL without a map shape makes no area.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 30, "width": 5, "height": 5})).unwrap();
    s.execute("attributes.set", &json!({"url": "https://example.com/none"})).unwrap();

    let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "client", "ppi": 144})).unwrap();
    let linked = r["linked"].as_array().unwrap();
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0]["name"], "Untitled-1.html");
    let html = String::from_utf8(b64(&linked[0])).unwrap();
    assert!(html.contains("<img src=\"Untitled-1.jpg\" width=\"120\" height=\"80\" usemap=\"#Untitled-1\""), "{html}");
    assert!(html.contains("<area shape=\"rect\" coords=\"20,10,60,30\" href=\"https://example.com/a?b=1&amp;c=2\""), "{html}");
    let poly = html.lines().find(|l| l.contains("shape=\"poly\"")).expect("a polygon area");
    assert!(poly.contains("coords=\"70,50,") && !poly.contains(",70,50\""), "the ellipse's outline, not closed twice: {poly}");
    assert!(html.find("example.com/round") < html.find("example.com/a?"), "topmost first: {html}");
    assert!(!html.contains("example.com/none"));

    let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
    let map = String::from_utf8(b64(&r["linked"][0])).unwrap();
    assert_eq!(r["linked"][0]["name"], "Untitled-1.map");
    assert!(map.lines().any(|l| l == "rect https://example.com/a?b=1&c=2 10,5 30,15"), "{map}");
    assert!(map.lines().any(|l| l.starts_with("poly https://example.com/round ")), "{map}");

    // Written next to the image, named after it.
    let dir = std::env::temp_dir().join(format!("vc-imagemap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pic.jpeg");
    let r = s.execute("document.export", &json!({"path": path.to_string_lossy(), "imageMap": "client"})).unwrap();
    assert_eq!(r["linked"][0], dir.join("pic.html").to_string_lossy().as_ref());
    assert!(std::fs::read_to_string(dir.join("pic.html")).unwrap().contains("src=\"pic.jpeg\""));
    let _ = std::fs::remove_dir_all(dir);
    // A document portal folder keeps only the answered name: the map beside the image is refused,
    // and the message names the image map among the options to change.
    let portal = "/run/user/1000/doc/a1b2c3d4/pic.jpeg";
    let error = s.execute("document.export", &json!({"path": portal, "imageMap": "client"})).unwrap_err().to_string();
    assert!(error.contains("only “pic.jpeg”") && error.contains("1 other file ") && error.contains("an image map"), "{error}");
    assert!(error.contains("change the options so that the export writes only “pic.jpeg”"), "{error}");
    // One file only: Export for Screens can't add the map.
    assert!(s.execute("document.exportForScreens", &json!({"formats": [{"format": "jpg", "imageMap": "client"}]})).is_err());
}

/// The area of a symbol instance covers its symbol's art, the strokes in it included, as the area of
/// the same art outside a symbol does. So does the area of a group that holds the instance.
#[test]
fn an_image_map_area_covers_the_art_of_a_symbol_instance() {
    let mut s = session();
    // The box of 10 × 10 pt with a 4 pt stroke paints from 2 pt outside its path.
    s.execute("shape.rectangle", &json!({"x": 20, "y": 15, "width": 10, "height": 10})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let area = |s: &mut Session, url: &str| {
        s.execute("attributes.set", &json!({"url": url, "imageMap": "rectangle"})).unwrap();
        let r = s.execute("document.export", &json!({"format": "jpg", "imageMap": "server"})).unwrap();
        let map = String::from_utf8(b64(&r["linked"][0])).unwrap();
        let start = format!("rect {url} ");
        map.lines().find_map(|l| l.strip_prefix(start.as_str())).unwrap_or_else(|| panic!("no area for {url}: {map}")).to_owned()
    };
    let plain = area(&mut s, "https://example.com/path");
    assert_eq!(plain, "18,13 32,27");
    s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
    assert_eq!(area(&mut s, "https://example.com/instance"), plain, "the instance");
    s.execute("object.group", &json!({})).unwrap();
    assert_eq!(area(&mut s, "https://example.com/group"), plain, "a group of the instance");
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

/// JPEG files named `.jpe`, `.jfif`, `.jfi` or `.jif` open and place as JPEG, in any case; the
/// dialogs and a drop on the window take them by their extension, the desktop packaging doesn't
/// associate them, and an export picks JPEG by extension only for `.jpg` and `.jpeg` (an explicit
/// `format: "jpg"` writes JPEG to any name).
#[test]
fn jpe_and_jfif_files_open_and_place() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 20})).unwrap();
    let jpg = b64(&s.execute("document.export", &json!({"format": "jpg"})).unwrap());
    let data = vectorcraft_format::base64_encode(&jpg);
    for name in ["art.jpe", "ART.JPE", "art.jfif", "ART.JFIF", "art.jfi", "art.Jif"] {
        assert_eq!(readable_format_for_name(name).map(|f| f.id), Some("jpg"), "{name}");
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": data})).unwrap();
        assert_eq!((&r["format"], &r["warnings"]), (&json!("jpg"), &json!([])), "{name}: {r}");
        s.execute("file.new", &json!({"width": 600, "height": 600})).unwrap();
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": data})).unwrap();
        assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("jpg"), Some(1)), "{name}: {r}");
    }
    let jpeg = ("JPEG", &["jpg", "jpeg", "jpe", "jfif", "jfi", "jif"][..]);
    assert!(open_filters().any(|f| f == jpeg) && place_filters().any(|f| f == jpeg));
    for ext in ["jpe", "jfif", "jfi", "jif"] {
        assert!(OPEN_EXTS.contains(&ext) && PLACE_EXTS.contains(&ext) && UNASSOCIATED_EXTS.contains(&ext), "{ext}");
        assert!(!export_extensions().contains(&ext), "{ext}");
        let path = format!("x.{ext}");
        assert!(format_for_name(&path).is_none() && writable_format(None, Some(&path)).is_err(), "{ext}");
        assert_eq!(writable_format(Some("jpg"), Some(&path)).map(|f| f.id), Ok("jpg"), "{ext}");
        assert!(s.execute("document.export", &json!({"path": path})).is_err(), "{ext}");
    }
}
