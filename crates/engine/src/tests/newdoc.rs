//! File → New (`file.new`, `file.newPresets*`): artboard layouts, orientation, bleed, colour mode,
//! raster effects resolution, background, presets, Recent and Saved.

use serde_json::json;

use crate::*;

include!("support/newdoc.rs");

#[test]
fn a_pristine_new_document_starts_art_in_its_own_color_mode() {
    use vectorcraft_color::{Color, Paint};
    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let rgb = vectorcraft_tools::PaintDefaults::default();
    let mut s = Session::new();
    for mode in ["cmyk", "rgb", "cmyk"] {
        s.execute("file.new", &json!({"colorMode": mode})).unwrap();
        let (fill, stroke) = if mode == "cmyk" { (&white, &black) } else { (&rgb.fill, &rgb.stroke) };
        assert_eq!((&s.paint.fill, &s.paint.stroke), (fill, stroke), "{mode}");
        assert_eq!(s.paint.stroke_width, 1.0);
    }
    let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap();
    let id = rect["id"].as_u64().unwrap();
    assert_eq!(look(&s, id), (white.clone(), black.clone(), Some(1.0)));
    s.execute("paint.setFill", &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(look(&s, id), (white.clone(), black.clone(), Some(1.0)));
    s.execute("graphicStyle.apply", &json!({"name": "Default Graphic Style", "ids": [id]})).unwrap();
    assert_eq!(look(&s, id), (white.clone(), black.clone(), Some(1.0)));
    assert_eq!((&s.paint.fill, &s.paint.stroke), (&white, &black));
    assert!(s.docs[0].doc.layers[0].children().is_none_or(Vec::is_empty));
    assert!(s.docs[1].doc.layers[0].children().is_none_or(Vec::is_empty));
}
