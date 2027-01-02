//! AVIF Open, Place, pixel, color and resolution regressions using original synthetic fixtures
//! (quadrants of four colors and four mid tones, written with libavif's `avifenc`; most are
//! lossless, so colors are compared within a small tolerance for the 10-bit and 4:2:0 ones).

use super::*;
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
use serde_json::json;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_avifread.rs");

/// Only Open and Place convert an AVIF file's colors and orientation, so its bytes are refused
/// where a stored image is read, even with the decoder in the build.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn avif_bytes_are_not_read_as_a_stored_image() {
    use vectorcraft_doc::decode::{decode_image, decode_stored, decode_within};
    assert!(craft_image_codecs::decode(QUADRANTS).is_ok(), "the build has the decoder");
    assert_eq!(vectorcraft_doc::header_size(QUADRANTS), None);
    let errors = [
        decode_within(QUADRANTS, MAX_RASTER_ALLOC).err(),
        decode_image(craft_image_codecs::Format::Avif, QUADRANTS, MAX_RASTER_ALLOC).err(),
        decode_stored(QUADRANTS, &Default::default()).err(),
    ];
    for e in errors {
        assert!(matches!(e, Some(craft_image_codecs::CodecError::Unsupported { .. })), "{e:?}");
    }
    assert!(matches!(vectorcraft_trace::Raster::decode(QUADRANTS), Err(vectorcraft_trace::TraceError::Decode(_))));
    assert!(matches!(vectorcraft_trace::Raster::decode_to_fit(QUADRANTS), Err(vectorcraft_trace::TraceError::Decode(_))));
    assert!(matches!(vectorcraft_trace::decode_alpha(QUADRANTS), Err(vectorcraft_trace::TraceError::Decode(_))));
}

/// SVG import itself leaves a linked AVIF file as a placeholder and says so.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn an_svg_link_to_an_avif_file_becomes_a_placeholder() {
    use vectorcraft_doc::{LinkInfo, NodeKind};
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image href="turned.avif" width="16" height="32"/></svg>"#;
    let read = |path: &str| path.ends_with("turned.avif").then(|| (ROTATED.to_vec(), LinkInfo::new(path)));
    let options = vectorcraft_svg::ImportOptions { folder: Some("art"), file: None, read: Some(&read) };
    let (doc, warnings) = vectorcraft_svg::import_with(svg, &options).unwrap();
    assert!(warnings.iter().any(|w| w.contains("turned.avif") && w.contains("placeholder")), "{warnings:?}");
    let mut keys = vec![];
    doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            keys.push(im.key.clone());
        }
    });
    let [key] = &keys[..] else { panic!("one image: {keys:?}") };
    assert!(doc.images[key].is_proxy(), "a placeholder, not the file's pixels");
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
#[test]
fn a_copied_avif_file_pastes_as_its_image() {
    use crate::cmd::clipboard::{FILE_HEAD, PASTE_ORDER, file_flavour};
    let mime = file_flavour("copied.avif", &QUADRANTS[..QUADRANTS.len().min(FILE_HEAD)], &PASTE_ORDER);
    assert_eq!(mime, Some("image/avif"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(QUADRANTS), "mime": mime})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let blob = s.doc().unwrap().doc.images.values().next().unwrap();
    assert_quadrants(&image::load_from_memory(&blob.bytes).unwrap().to_rgba8(), 32, 1, "pasted");
}
