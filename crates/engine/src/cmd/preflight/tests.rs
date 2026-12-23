use craft_image_codecs::{ChannelLayout, Format, Image, SampleType};
use serde_json::json;

use super::CMYK_EXPORTS;
use crate::Session;

#[test]
fn print_preflight_rechecks_prepared_art_when_plate_results_change() {
    use std::sync::Arc;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let mut cache = super::super::print::PreviewArtCache::default();
    let mut checks = super::PlateChecks::default();
    let p = json!({"output": "print"});
    let mut prepare = |checks: &super::PlateChecks| {
        super::check_with_plates(&mut s, &p, Some(checks.clone()), Some(&mut cache)).unwrap();
        cache.prepared_art().unwrap()
    };
    let before = prepare(&checks);
    checks.changed.insert(vectorcraft_doc::NodeId(id));
    let changed = prepare(&checks);
    assert!(!Arc::ptr_eq(&before, &changed), "a changed fingerprint invalidates art even when file metadata is unchanged");
    assert!(Arc::ptr_eq(&changed, &prepare(&checks)), "the same worker result can reuse prepared art");
    checks.changed.clear();
    assert!(!Arc::ptr_eq(&changed, &prepare(&checks)), "a restored fingerprint also invalidates art");
}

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

/// A linked file rewritten with the same size and modification time it was placed with (a write
/// within the file system's time step) is found modified, and preflight checks it again.
#[test]
fn a_linked_file_rewritten_with_the_same_size_and_time_is_checked_again() {
    let exports = || CMYK_EXPORTS.with(std::cell::Cell::get);
    let dir = vectorcraft_testkit::TempDir::new("preflight-cmyk-same-stamp");
    let path = dir.join("red.png");
    let (red, green) = (png([200, 50, 10]), png([10, 200, 50]));
    assert_eq!(red.len(), green.len());
    std::fs::write(&path, &red).unwrap();
    let placed_at = std::fs::metadata(&path).unwrap().modified().unwrap();
    // The links' clock stays at the file's time, within its time step, for the whole test.
    let ms = placed_at.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let _clock = super::super::links::test_clock::at(ms);
    let mut s = Session::new();
    s.execute("file.new", &json!({ "width": 200, "height": 100, "colorMode": "cmyk" })).unwrap();
    s.execute("file.place", &json!({ "path": path.to_string_lossy(), "link": true })).unwrap();
    let before = exports();
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 1);

    std::fs::write(&path, &green).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(placed_at).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), placed_at);
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["links"][0]["status"], "modified", "{check}");
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 2, "the linked file changed");
}

/// A link placed with no trusted time must still read its bytes after an unchanged probe
/// observes an older time. Reusing that probe's hash would hide a later same-stamp rewrite.
#[test]
fn a_timestamp_less_link_is_rechecked_after_an_unchanged_settled_probe() {
    let dir = vectorcraft_testkit::TempDir::new("preflight-cached-stamp");
    let path = dir.join("photo.png");
    let (red, green) = (png([200, 50, 10]), png([10, 200, 50]));
    assert_eq!(red.len(), green.len());
    std::fs::write(&path, &red).unwrap();
    let placed_at = std::fs::metadata(&path).unwrap().modified().unwrap();
    let ms = placed_at.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let _clock = super::super::links::test_clock::at(ms);
    let mut s = Session::new();
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let old = placed_at - std::time::Duration::from_secs(10);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
    let exports = || CMYK_EXPORTS.with(std::cell::Cell::get);
    let before = exports();
    for _ in 0..2 {
        let check = s.execute("links.check", &json!({})).unwrap();
        assert_eq!(check["links"][0]["status"], "ok", "{check}");
        s.execute("document.preflight", &json!({})).unwrap();
    }
    assert_eq!(exports(), before + 1, "unchanged content reuses preflight");
    std::fs::write(&path, &green).unwrap();
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["links"][0]["status"], "modified", "{check}");
    s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(exports(), before + 2, "changed content invalidates preflight");
    std::fs::remove_file(&path).unwrap();
    let check = s.execute("links.check", &json!({})).unwrap();
    assert_eq!(check["links"][0]["status"], "missing", "{check}");
}

/// A blend step that shows a hidden linked image of a key reports the image's missing file, on the
/// blend and with the image's own id as the source; a step that copies the other key does not.
#[test]
fn a_blend_step_reports_the_missing_link_of_a_hidden_key() {
    for (steps, copied) in [(1, false), (2, true)] {
        let dir = vectorcraft_testkit::TempDir::new("preflight-blend-link");
        let path = dir.join("photo.png");
        std::fs::write(&path, png([200, 50, 10])).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("file.place", &json!({"path": path, "link": true, "x": 5, "y": 5})).unwrap();
        let image = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        let shown = s.execute("shape.rectangle", &json!({"x": 130, "y": 5, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [image.0, shown]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": steps})).unwrap();
        s.edit("Hide", |d, _| {
            d.node_mut(image).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        s.execute("links.check", &json!({})).unwrap();
        let report = s.execute("document.preflight", &json!({})).unwrap();
        let sources: Vec<_> =
            report["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "missingLink").map(|f| f["sourceId"].as_u64()).collect();
        assert_eq!(sources, if copied { vec![Some(image.0)] } else { vec![] }, "{steps} steps: {report}");
    }
}

/// Between two copies of a linked image, a blend step reports the missing file of the copy it is
/// made from: the hidden one has a finding only when a step nearer it draws it.
#[test]
fn a_blend_step_reports_the_missing_link_of_the_copy_it_draws() {
    for (steps, hidden_drawn) in [(1, false), (2, true)] {
        let dir = vectorcraft_testkit::TempDir::new("preflight-blend-copies");
        let path = dir.join("photo.png");
        std::fs::write(&path, png([200, 50, 10])).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("file.place", &json!({"path": path, "link": true, "x": 5, "y": 5})).unwrap();
        s.execute("edit.duplicate", &json!({"dx": 100})).unwrap();
        let ids: Vec<_> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id).collect();
        let [hidden, shown] = ids[..] else { panic!("two images: {ids:?}") };
        s.execute("select.set", &json!({"ids": [hidden.0, shown.0]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": steps})).unwrap();
        s.edit("Hide", |d, _| {
            d.node_mut(hidden).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        s.execute("links.check", &json!({})).unwrap();
        let report = s.execute("document.preflight", &json!({})).unwrap();
        let sources: std::collections::BTreeSet<_> =
            report["findings"].as_array().unwrap().iter().filter(|f| f["code"] == "missingLink").filter_map(|f| f["sourceId"].as_u64()).collect();
        let drawn = if hidden_drawn { vec![hidden.0, shown.0] } else { vec![shown.0] };
        assert_eq!(sources, drawn.into_iter().collect(), "{steps} steps: {report}");
    }
}

#[test]
fn modified_preview_links_refresh_warnings_for_later_file_contents() {
    let exports = || CMYK_EXPORTS.with(std::cell::Cell::get);
    let dir = vectorcraft_testkit::TempDir::new("preflight-modified-preview");
    let path = dir.join("photo.png");
    let document = dir.join("poster.vectorcraft");
    std::fs::write(&path, preview_png(ChannelLayout::Rgb, &[200, 50, 10])).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600, "colorMode": "cmyk"})).unwrap();
    s.execute("file.place", &json!({"path": path.to_string_lossy(), "link": true})).unwrap();
    s.execute("document.save", &json!({"path": document.to_string_lossy()})).unwrap();
    std::fs::write(&path, preview_png(ChannelLayout::Gray, &[128])).unwrap();
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    s.execute("document.open", &json!({"path": document.to_string_lossy()})).unwrap();
    let statuses = super::super::links::statuses(s.doc().unwrap());
    assert_eq!(statuses.values().map(|(status, _, preview)| (status.as_str(), *preview)).collect::<Vec<_>>(), [("modified", true)]);
    let before = exports();
    let untouched = (s.doc().unwrap().revision, s.doc().unwrap().history.undo.len(), s.journal.len());
    let gray = s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(gray["outputWarnings"], json!([]));

    std::fs::write(&path, preview_png(ChannelLayout::Rgb, &[10, 200, 50])).unwrap();
    assert_eq!(super::super::links::statuses(s.doc().unwrap()), statuses);
    let rgb = s.execute("document.preflight", &json!({})).unwrap();
    let warnings = rgb["outputWarnings"].as_array().unwrap();
    assert!(warnings.iter().any(|warning| warning.as_str().is_some_and(|text| text.starts_with(vectorcraft_pdf::CMYK_DOCUMENT))), "{rgb}");

    std::fs::write(&path, preview_png(ChannelLayout::Gray, &[64])).unwrap();
    assert_eq!(s.execute("document.preflight", &json!({})).unwrap()["outputWarnings"], json!([]));
    assert_eq!(exports(), before + 3);
    assert_eq!((s.doc().unwrap().revision, s.doc().unwrap().history.undo.len(), s.journal.len()), untouched);
}

fn preview_png(layout: ChannelLayout, color: &[u8]) -> Vec<u8> {
    let image = Image::from_raw(512, 512, layout, SampleType::U8, color.repeat(512 * 512)).unwrap();
    craft_image_codecs::encode(&image, Format::Png, &Default::default()).unwrap()
}

/// Add a valid PNG text chunk before IEND without changing any pixel samples.
fn pad_png(mut png: Vec<u8>, padding: usize) -> Vec<u8> {
    let end = png.split_off(png.len() - 12);
    let text_len = b"Padding\0".len() + padding;
    png.extend_from_slice(&u32::try_from(text_len).unwrap().to_be_bytes());
    let chunk = png.len();
    png.extend_from_slice(b"tEXtPadding\0");
    png.resize(chunk + 4 + text_len, b' ');
    png.extend_from_slice(&crc32fast::hash(&png[chunk..]).to_be_bytes());
    png.extend(end);
    png
}

#[test]
fn preview_links_refresh_warnings_when_file_metadata_matches() {
    let dir = vectorcraft_testkit::TempDir::new("preflight-preview-file-metadata");
    let path = dir.join("photo.png");
    let document = dir.join("poster.vectorcraft");
    let gray = preview_png(ChannelLayout::Gray, &[128]);
    let rgb = preview_png(ChannelLayout::Rgb, &[200, 50, 10]);
    let padded = gray.len().max(rgb.len());
    let gray_padding = padded - gray.len();
    let rgb_padding = padded - rgb.len();
    let gray = pad_png(gray, gray_padding);
    let rgb = pad_png(rgb, rgb_padding);
    assert_eq!(gray.len(), rgb.len());
    std::fs::write(&path, &gray).unwrap();
    // A time the link keeps: older than the file system's time step.
    let modified = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 600, "colorMode": "cmyk"})).unwrap();
    s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    s.execute("document.save", &json!({"path": document})).unwrap();
    std::fs::remove_file(&path).unwrap();

    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    s.execute("document.open", &json!({"path": document})).unwrap();
    let write = |bytes: &[u8]| {
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(modified).unwrap();
    };
    write(&gray);
    let statuses = super::super::links::statuses(s.doc().unwrap());
    assert_eq!(statuses.values().map(|(status, _, preview)| (status.as_str(), *preview)).collect::<Vec<_>>(), [("ok", true)]);
    let first = s.execute("document.preflight", &json!({})).unwrap();
    assert_eq!(first["outputWarnings"], json!([]));

    write(&rgb);
    assert_eq!(super::super::links::statuses(s.doc().unwrap()), statuses);
    let second = s.execute("document.preflight", &json!({})).unwrap();
    assert!(
        second["outputWarnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning.as_str().is_some_and(|text| text.starts_with(vectorcraft_pdf::CMYK_DOCUMENT))),
        "{second}"
    );
}
