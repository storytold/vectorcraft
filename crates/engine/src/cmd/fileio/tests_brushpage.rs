//! Exports whose page or crop is the size of their art hold the brush art of brushed strokes: EPS,
//! PNG, PDF and SVG of the art's bounds, Export for Screens of the full document, Save for Web and
//! Export Selection. HP-GL, DXF and DWG measure their pages by plain paths and strokes.

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId};

use super::*;

/// A session on a 100 × 100 document with one line from 50, 40 to 50, 60 on its first artboard,
/// selected. Its black 1 pt stroke has the 3 pt. Round brush with a 20 pt nib, which paints it from
/// 40, 30 to 60, 70. Also the line's id, and the artboard's top-left corner.
fn nib_session() -> (Session, NodeId, Point) {
    let mut d = Document::new(100.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(&mut d, &lib);
    let at = d.artboards[0].rect.origin();
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let line = shapes::line(Point::new(at.x + 50.0, at.y + 40.0), Point::new(at.x + 50.0, at.y + 60.0));
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::path(id, line, look)).unwrap();
    let mut s = Session::new();
    s.add_document(d, None);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    (s, id, at)
}

/// The brush art's box with the artboard's corner at 0, 0.
const NIB: Rect = Rect::new(40.0, 30.0, 60.0, 70.0);

/// Is each side of `got` within `by` of `want`'s?
fn near(got: Rect, want: Rect, by: f64) -> bool {
    [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].iter().all(|d| d.abs() <= by)
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

/// The numbers of DSC comment `%%{key}:` of an EPS file.
fn dsc_box(eps: &[u8], key: &str) -> Rect {
    let ps = String::from_utf8(vectorcraft_eps::sections(eps).unwrap().0.to_vec()).unwrap();
    let prefix = format!("%%{key}:");
    let line = ps.lines().find_map(|l| l.strip_prefix(&prefix)).unwrap();
    let v: Vec<f64> = line.split_whitespace().map(|n| n.parse().unwrap()).collect();
    Rect::new(v[0], v[1], v[2], v[3])
}

/// The width and height in the header of a PNG file.
fn png_size(png: &[u8]) -> (f64, f64) {
    let side = |at: usize| f64::from(u32::from_be_bytes(png[at..at + 4].try_into().unwrap()));
    (side(16), side(20))
}

/// An EPS without artboards, and the central file written beside one file per artboard, are bounded
/// by the brush art.
#[test]
fn an_eps_page_of_the_art_holds_its_brush_art() {
    let (mut s, _, _) = nib_session();
    // The box is y up from the artboard's bottom-left corner; the art's y is the same either way.
    let eps = b64(&s.execute("document.export", &json!({"format": "eps"})).unwrap());
    for key in ["BoundingBox", "HiResBoundingBox"] {
        assert!(near(dsc_box(&eps, key), NIB, 1.0), "{key}: {:?}", dsc_box(&eps, key));
    }
    let selection = b64(&s.execute("document.exportSelection", &json!({"format": "eps"})).unwrap());
    let b = dsc_box(&selection, "HiResBoundingBox");
    assert!((b.width() - 20.0).abs() <= 1.0 && (b.height() - 40.0).abs() <= 1.0, "{b:?}");
}

#[test]
fn the_art_s_bounds_of_an_export_hold_its_brush_art() {
    let (mut s, _, at) = nib_session();
    let nib = NIB + at.to_vec2();
    let doc = s.doc().unwrap().doc.clone();
    for format in ["png", "pdf", "svg", "eps"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(near(b, nib, 0.5), "{format}: {b:?}");
    }
    let web = crate::cmd::webexport::WebSettings { clip_to_artboard: false, ..Default::default() };
    let (b, _) = crate::cmd::webexport::region(&doc, &web).unwrap();
    assert!(near(b, nib, 0.5), "Save for Web: {b:?}");

    let png = b64(&s.execute("document.export", &json!({"format": "png", "useArtboards": false})).unwrap());
    let (w, h) = png_size(&png);
    assert!((w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "{w} × {h}");
}

#[test]
fn export_for_screens_of_the_full_document_holds_its_brush_art() {
    let (mut s, _, _) = nib_session();
    let r = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "png"}]})).unwrap();
    let (w, h) = png_size(&b64(&r["files"][0]));
    assert!((w - 20.0).abs() <= 1.0 && (h - 40.0).abs() <= 1.0, "{w} × {h}");
}

#[test]
fn export_selection_crops_to_the_brush_art() {
    let (mut s, id, at) = nib_session();
    let nib = NIB + at.to_vec2();
    let r = s.execute("document.exportSelection", &json!({"format": "svg"})).unwrap();
    let v: Vec<f64> = r["bounds"].as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
    let b = Rect::new(v[0], v[1], v[0] + v[2], v[1] + v[3]);
    assert!(near(b, nib, 0.5), "{b:?}");
    let doc = &s.doc().unwrap().doc;
    let b = export::export_crop(doc, &[id]).unwrap();
    assert!(near(b, nib, 0.5), "{b:?}");
}

/// HP-GL, DXF and DWG measure the document or selection by its plain paths and strokes.
#[test]
fn a_cad_page_leaves_out_brush_art() {
    let (mut s, _, at) = nib_session();
    let doc = s.doc().unwrap().doc.clone();
    for format in ["hpgl", "dxf", "dwg"] {
        let b = export_art_bounds(&doc, format).unwrap();
        assert!(b.x0 > at.x + 48.0 && b.x1 < at.x + 52.0, "{format}: {b:?}");
        // DWG writing is unavailable in some builds.
        if format != "dwg" {
            let r = s.execute("document.exportSelection", &json!({"format": format})).unwrap();
            let (x, w) = (r["bounds"][0].as_f64().unwrap(), r["bounds"][2].as_f64().unwrap());
            assert!(x > at.x + 48.0 && w < 4.0, "{format}: {r}");
        }
    }
}
