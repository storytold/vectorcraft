use serde_json::json;

use super::CMYK_EXPORTS;
use crate::Session;

/// PDF preflight exports a CMYK document once for each revision and set of artboards, however
/// often the panel checks again, and does not export an RGB document or for Screen output.
#[test]
fn the_cmyk_check_exports_once_a_revision() {
    let exports = || CMYK_EXPORTS.with(std::cell::Cell::get);
    let mut s = Session::new();
    let rectangle = |s: &mut Session, x: f64| {
        s.execute("shape.rectangle", &json!({ "x": x, "y": 10, "width": 40, "height": 40 })).unwrap();
    };
    s.execute("file.new", &json!({ "width": 200, "height": 100 })).unwrap();
    rectangle(&mut s, 10.0);
    let before = exports();
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before, "an RGB document");

    s.execute("file.new", &json!({ "width": 200, "height": 100, "colorMode": "cmyk" })).unwrap();
    rectangle(&mut s, 10.0);
    let before = exports();
    let first = s.execute("document.preflight", &json!({})).unwrap();
    let again = s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 1, "checking again at the same revision");
    assert_eq!(first["outputWarnings"], again["outputWarnings"]);
    s.execute("document.preflight", &json!({ "output": "screen" })).unwrap();
    assert_eq!(exports(), before + 1, "screen output");

    rectangle(&mut s, 60.0);
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 2, "an edit");
    s.execute("artboard.new", &json!({ "x": 300, "y": 0, "width": 200, "height": 100 })).unwrap();
    s.execute("document.preflight", &json!({ "artboards": [0] })).unwrap();
    s.execute("document.preflight", &json!({ "artboards": [1] })).unwrap();
    assert_eq!(exports(), before + 4, "each set of artboards");
}

/// A 4 × 4 PNG of one color.
fn png(rgb: [u8; 3]) -> Vec<u8> {
    let image = craft_image_codecs::Image::from_raw(4, 4, craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, rgb.repeat(16))
        .unwrap();
    craft_image_codecs::encode(&image, craft_image_codecs::Format::Png, &Default::default()).unwrap()
}

/// A linked file that changes on disk, which the export reads, is checked again without an edit.
#[test]
fn the_cmyk_check_runs_again_when_a_linked_file_changes() {
    let exports = || CMYK_EXPORTS.with(std::cell::Cell::get);
    let dir = vectorcraft_testkit::temp_dir("preflight-cmyk-link");
    let path = dir.join("red.png");
    std::fs::write(&path, png([200, 50, 10])).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 200, "height": 100, "colorMode": "cmyk" })).unwrap();
    s.execute("file.place", &json!({ "path": path.to_string_lossy(), "link": true })).unwrap();
    let before = exports();
    s.execute("document.preflight", &json!({})).unwrap();
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 1);
    std::fs::write(&path, png([10, 200, 50])).unwrap();
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 2, "the linked file changed");
    let _ = std::fs::remove_dir_all(&dir);
}
