//! Raster export options: resolution (stored in the file), background, anti-aliasing and
//! interlacing, also on Export for Screens and Rasterize.

use super::*;
use serde_json::{Value, json};

include!("../../tests/support/cmd/fileio/tests_raster.rs");

#[test]
fn raster_export_defaults_to_document_resolution() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 72, "height": 36, "rasterEffectsPpi": 300})).unwrap();
    assert_eq!(s.doc().unwrap().doc.raster_effects_ppi, 300.0);
    for format in ["png", "psd"] {
        for (options, size, ppi) in [
            (json!({}), (300, 150), 300.0),
            (json!({"scale": 1}), (72, 36), 72.0),
            (json!({"scale": 2}), (144, 72), 144.0),
            (json!({"ppi": 150, "scale": 2}), (150, 75), 150.0),
        ] {
            let mut params = options;
            params["format"] = json!(format);
            let bytes = b64(&s.execute("document.export", &params).unwrap());
            assert_eq!(super::ppi::resolution(&bytes), Some((ppi, ppi)), "{params}");
            let image = super::load::raster_image(&bytes).unwrap();
            assert_eq!((image.width, image.height), size, "{params}");
        }
    }
}

#[test]
fn raster_export_default_uses_the_sanitised_document_resolution() {
    // A stored resolution that isn't finite or is outside 1–2400 ppi exports at the resolution the
    // document reports (72 when not finite, else clamped), not at a zero, huge or failed size.
    for (stored, (width, height), size) in [(f64::NAN, (72, 36), (72, 36)), (0.0, (144, 72), (2, 1)), (1e9, (36, 18), (1200, 600))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": width, "height": height})).unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).raster_effects_ppi = stored;
        for format in ["png", "psd"] {
            let bytes = b64(&s.execute("document.export", &json!({"format": format})).unwrap());
            let image = super::load::raster_image(&bytes).unwrap();
            assert_eq!((image.width, image.height), size, "{format} with a stored {stored} ppi");
        }
    }
}

/// Print as Bitmap cuts a large transparent Bitmap Rasterize off on the image's own pixels: the
/// 40% black art leaves the printed image white.
#[test]
fn print_as_bitmap_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    let s = large_transparent_bitmap(false);
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"advanced": {"printAsBitmap": true}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let bitmap = crate::cmd::printadvanced::prepare("file.print", doc, &set, &s.prefs.flattener_presets, false).unwrap().unwrap();
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
    let img = vectorcraft_render::Renderer::new().render_region_with(&bitmap, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &opts);
    let at = (50 * img.width as usize + 50) * 4;
    let printed: [u8; 4] = img.pixels[at..at + 4].try_into().unwrap();
    let [r, g, b, a] = printed;
    assert!(r.min(g).min(b).min(a) >= 250, "Print as Bitmap cuts the art off on the image's own pixels: {printed:?}");
    let at = (10 * img.width as usize + 10) * 4;
    let printed = &img.pixels[at..at + 4];
    assert!(printed[..3].iter().all(|&c| c <= 5) && printed[3] == 255, "Print as Bitmap keeps the opaque art: {printed:?}");
}
