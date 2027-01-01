//! `document.exportPdf {createLayers}` writes PDF layers that reopen as layers, and
//! `advanced.overprint` keeps overprinting in the file or drops it.

use serde_json::{Value, json};

use super::*;

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn warnings(v: &Value) -> Vec<String> {
    v["warnings"].as_array().expect("warnings").iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

/// A document with a rectangle on "Layer 1" and one on a hidden, non-printing layer "Notes".
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let notes = s.execute("layer.new", &json!({"name": "Notes"})).unwrap()["id"].as_u64().unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("layer.setProps", &json!({"id": notes, "visible": false, "printable": false})).unwrap();
    s
}

#[test]
fn export_pdf_create_layers_writes_layers_that_reopen_as_layers() {
    let mut s = session();
    let v = s.execute("document.exportPdf", &json!({"createLayers": true, "preserveEditing": false})).unwrap();
    assert!(warnings(&v).is_empty(), "{:?}", warnings(&v));
    let back = vectorcraft_pdf::import(&b64(&v)).unwrap();
    let layers: Vec<(String, bool, bool)> = back
        .layers
        .iter()
        .map(|l| (l.name.clone().unwrap_or_default(), l.visible, matches!(l.kind, vectorcraft_doc::NodeKind::Layer { printable: true, .. })))
        .collect();
    assert_eq!(layers, [("Layer 1".to_string(), true, true), ("Notes".to_string(), false, false)]);
    // The default preset carries the editing data too.
    let v = s.execute("document.exportPdf", &json!({"createLayers": true})).unwrap();
    assert!(warnings(&v).is_empty(), "{:?}", warnings(&v));
    assert!(vectorcraft_pdf::editing(&b64(&v)).is_some_and(|e| e.intact));
    // At PDF 1.4 there are no PDF layers.
    let v = s.execute("document.exportPdf", &json!({"createLayers": true, "compatibility": "1.4"})).unwrap();
    assert!(warnings(&v).iter().any(|w| w.contains("PDF 1.5")), "{:?}", warnings(&v));
}

#[test]
fn export_pdf_overprint_is_preserved_or_discarded() {
    let mut s = session();
    s.execute("select.all", &json!({})).unwrap();
    // The rectangles' strokes are black (their white fills would knock out: discardWhiteOverprint).
    s.execute("object.setOverprint", &json!({"stroke": true})).unwrap();
    let overprints = |s: &mut Session, p: Value| {
        let v = s.execute("document.exportPdf", &p).unwrap();
        let states = String::from_utf8_lossy(&b64(&v)).matches("/OP true/op true/OPM 1").count();
        // The strokes are written in RGB, whose overprint leaves no process ink below, with one warning.
        assert_eq!(warnings(&v).iter().filter(|w| w.contains("overprint")).count(), states, "{:?}", warnings(&v));
        states
    };
    assert_eq!(overprints(&mut s, json!({"compression": {"compressText": false}})), 1);
    assert_eq!(overprints(&mut s, json!({"advanced": {"overprint": "discard"}})), 0);
}

/// The box of a layer's form takes in a drop shadow and its blur, which fall outside the path.
#[test]
fn a_pdf_layer_is_as_large_as_its_art_with_its_drop_shadow() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {"x": 30, "y": 20, "blur": 6}})).unwrap();
    let v = s.execute("document.exportPdf", &json!({"createLayers": true, "preserveEditing": false})).unwrap();
    let file = b64(&v);
    let text = String::from_utf8_lossy(&file);
    let form = text.split("/Subtype/Form").find(|form| form.contains("/VCLayer true")).expect("the layer's form");
    let bbox: Vec<f64> = form.split("/BBox[").nth(1).unwrap().split(']').next().unwrap().split(' ').map(|v| v.parse().unwrap()).collect();
    let [x0, y0, x1, y1] = bbox[..] else { panic!("{bbox:?}") };
    // The path is at 10 60 40 90 and its shadow at 40 40 70 70, with the blur round it.
    assert!(x0 <= 10.0 && y0 <= 37.0 && x1 >= 73.0 && y1 >= 90.0, "{bbox:?}");
    assert!(x1 < 200.0 && y0 > 0.0, "smaller than the page: {bbox:?}");
}

/// A `.ai` file's PDF part, which apps that don't read the native document open, has the layers
/// and sublayers as PDF layers, the hidden ones with their art (#372).
#[test]
fn ai_files_write_their_layers_and_sublayers_as_pdf_layers() {
    let mut s = session();
    let layer1 = s.execute("document.inspect", &json!({})).unwrap()["layers"][1]["id"].as_u64().unwrap();
    let sub = s.execute("layer.newSublayer", &json!({"parent": layer1, "name": "Sketch"})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": sub})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 40, "width": 20, "height": 20})).unwrap();
    s.execute("layer.setProps", &json!({"id": sub, "visible": false})).unwrap();
    // Name, shown and what it holds (sublayers by name), top-level layers in paint order.
    fn rows(layers: &[std::sync::Arc<vectorcraft_doc::Node>]) -> Vec<(String, bool, Vec<String>)> {
        layers
            .iter()
            .map(|l| {
                let held =
                    l.children().into_iter().flatten().map(|c| c.name.clone().filter(|_| c.is_layer()).unwrap_or_else(|| "art".into())).collect();
                (l.name.clone().unwrap_or_default(), l.visible, held)
            })
            .collect()
    }
    let v = s.execute("document.export", &json!({"format": "ai"})).unwrap();
    // Each layer is as large as its art with the 1 pt strokes, y up from the bottom of the page (#15758):
    // "Layer 1" with its sublayer, "Sketch" and "Notes".
    let file = b64(&v);
    for area in ["[9 19 31 71]", "[9 19 31 41]", "[49 49 71 71]"] {
        assert!(String::from_utf8_lossy(&file).contains(&format!("/BBox{area}")), "{area}");
    }
    let back = vectorcraft_pdf::import(&file).unwrap();
    let art = || "art".to_string();
    assert_eq!(rows(&back.layers), [("Layer 1".to_string(), true, vec![art(), "Sketch".into()]), ("Notes".to_string(), false, vec![art()])]);
    let sketch = back.layers.first().and_then(|l| l.children()?.last().cloned()).unwrap();
    assert_eq!(rows(&[sketch]), [("Sketch".to_string(), false, vec![art()])]);
    // Asked not to, it writes none.
    let v = s.execute("document.export", &json!({"format": "ai", "createLayers": false})).unwrap();
    assert_eq!(vectorcraft_pdf::import(&b64(&v)).unwrap().layers.len(), 1);
}

/// A clipping layer whose clipping path has a fill and a stroke looks the same after its sublayers are
/// written as PDF layers and opened again, where the layer has that path as its clipping path.
#[test]
fn a_clipping_layer_with_sublayers_reopens_with_the_same_picture() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind};

    let mut d = Document::new(120.0, 60.0);
    d.layers.clear();
    let look = |fill: Color, stroke: Paint| Appearance::basic(Paint::solid(fill), stroke, 4.0);
    let oval = shapes::ellipse(Rect::new(20.0, 10.0, 100.0, 50.0));
    let mut oval = Node::path(d.alloc_id(), oval, look(Color::rgb(1.0, 0.8, 0.0), Paint::solid(Color::rgb(0.0, 0.0, 0.0))));
    oval.set_clipping_path(true);
    let mut art = vec![oval];
    for (name, x, color) in [("Below", 10.0, Color::rgb(1.0, 0.0, 0.0)), ("Above", 70.0, Color::rgb(0.0, 0.0, 1.0))] {
        let square = shapes::rectangle(Rect::new(x, 15.0, x + 40.0, 35.0));
        let square = Node::path(d.alloc_id(), square, look(color, Paint::None));
        let mut sublayer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        if let NodeKind::Layer { children, .. } = &mut sublayer.kind {
            children.push(square.into());
        }
        art.push(sublayer);
    }
    let mut main = Node::layer(d.alloc_id(), "Main", LayerColor::Preset(0));
    if let NodeKind::Layer { children, clip, .. } = &mut main.kind {
        children.extend(art.into_iter().map(std::sync::Arc::new));
        *clip = true;
    }
    d.layers.push(main.into());

    let settings: vectorcraft_pdf::PdfSettings = serde_json::from_value(json!({"createLayers": true})).unwrap();
    let file = vectorcraft_pdf::export_with_report(&d, &vectorcraft_pdf::PdfOptions { settings, ..Default::default() }).unwrap();
    let back = vectorcraft_pdf::import(&file.bytes).unwrap();
    assert!(matches!(back.layers[0].kind, NodeKind::Layer { clip: true, .. }), "{:?}", back.layers[0].kind);
    let picture = |d: &Document| vectorcraft_render::Renderer::new().render_region(d, Rect::new(0.0, 0.0, 120.0, 60.0), 2.0, true).pixels;
    let (drawn, reopened) = (picture(&d), picture(&back));
    assert_eq!(drawn.len(), reopened.len());
    let off = drawn.iter().zip(&reopened).filter(|(a, b)| a.abs_diff(**b) > 8).count();
    assert!(off * 200 < drawn.len(), "{off} of {} values differ", drawn.len());
}
