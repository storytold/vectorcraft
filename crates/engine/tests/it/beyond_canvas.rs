//! #3575: a native file holding an object, artboard, guide or ruler origin beyond the canvas
//! (`MAX_COORD`) opened, but every move then failed with "result would exceed the canvas": edits
//! check those. Opening it now removes them (or resets the ruler origin) and says so.

use serde_json::{Value, json};
use vectorcraft_engine::Session;

/// A saved two-rectangle document as JSON, with its first rectangle 1e17 pt down when `far_object`.
fn document(far_object: bool) -> Value {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 30})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap();
    let mut v: Value = serde_json::from_slice(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    if far_object {
        let far = &mut v["document"]["layers"][0]["kind"]["children"][0]["kind"];
        far["path"]["subpaths"][0]["anchors"].as_array_mut().unwrap().iter_mut().for_each(|a| a["p"][1] = json!(a["p"][1].as_f64().unwrap() + 1e17));
        far["live"]["xf"][5] = json!(far["live"]["xf"][5].as_f64().unwrap() + 1e17);
    }
    v
}

/// Open `v` from a file, select everything and move it: → the open reply's warnings.
fn open_and_move(v: &Value, tag: &str) -> (Session, Value) {
    let path = std::env::temp_dir().join(format!("vectorcraft-beyond-canvas-{tag}-{}.vectorcraft", std::process::id()));
    std::fs::write(&path, serde_json::to_vec(v).unwrap()).unwrap();
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({"path": path}));
    let _ = std::fs::remove_file(&path);
    let opened = opened.unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 5})).expect("everything left can be moved");
    (s, opened["warnings"].clone())
}

#[test]
fn an_object_beyond_the_canvas_is_removed_on_open() {
    let (s, warnings) = open_and_move(&document(true), "object");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1, "the far rectangle is gone, the other stays");
    assert!(warnings.to_string().contains("1 object beyond the canvas"), "{warnings}");
}

#[test]
fn an_artboard_a_guide_or_a_ruler_origin_beyond_the_canvas_no_longer_blocks_edits() {
    let mut v = document(false);
    let mut far = v["document"]["artboards"][0].clone();
    far["id"] = json!(9);
    far["rect"] = json!({"x0": 0.0, "y0": 1e17, "x1": 100.0, "y1": 1e17 + 100.0});
    v["document"]["artboards"].as_array_mut().unwrap().push(far);
    v["document"]["guides"] = json!([{"vertical": false, "pos": 1e17}, {"vertical": true, "pos": 50.0}]);
    v["document"]["ruler_origin"] = json!([1e17, 0.0]);
    let (s, warnings) = open_and_move(&v, "setup");
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.artboards.len(), d.ruler_guides().len(), d.ruler_origin.x), (1, 1, 0.0));
    let starts = ["1 artboard beyond the canvas", "1 guide beyond the canvas", "the ruler origin lay beyond the canvas"];
    let warnings: Vec<&str> = warnings.as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
    assert_eq!(warnings.len(), starts.len(), "{warnings:?}");
    for (warning, start) in warnings.iter().zip(starts) {
        assert!(warning.starts_with(start), "{warnings:?}");
    }
}

/// An SVG file of `width` × 100 px with a square at `x`, opened.
fn opened_svg(width: f64, x: f64) -> Session {
    let svg = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="100"><rect x="{x}" width="10" height="10"/></svg>"##);
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "wide.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    s
}

/// A native file is not written when it could not be opened again, and what is at its path stays. An
/// SVG file of the same document is written.
#[test]
fn an_artboard_larger_than_the_canvas_is_not_saved_to_a_native_file() {
    let dir = vectorcraft_testkit::TempDir::new("wide-artboard");
    let (native, svg) = (dir.join("wide.vectorcraft"), dir.join("wide.svg"));
    std::fs::write(&native, "as before").unwrap();
    let mut s = opened_svg(5e6, 10.0);
    let e = s.execute("document.save", &json!({"path": native})).unwrap_err().to_string();
    assert!(e.contains("every artboard reaches beyond the canvas"), "{e}");
    assert_eq!(std::fs::read(&native).unwrap(), b"as before");
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    let r = s.execute("document.export", &json!({"path": svg, "format": "svg", "preserveEditing": true})).unwrap();
    let svg = std::fs::read_to_string(&svg).unwrap();
    assert!(vectorcraft_svg::editing_data(&svg).is_none());
    assert!(
        r["warnings"].as_array().unwrap().iter().any(|w| {
            w.as_str().is_some_and(|w| w.starts_with("Editing data was left out:") && w.contains("every artboard reaches beyond the canvas"))
        }),
        "{r}"
    );
}

/// Saving art beyond the canvas gives a warning: opening the file removes it.
#[test]
fn saving_an_object_beyond_the_canvas_gives_a_warning() {
    let dir = vectorcraft_testkit::TempDir::new("far-object");
    let path = dir.join("far.vectorcraft");
    for (x, told) in [(10.0, 0), (9e6, 1)] {
        let r = opened_svg(100.0, x).execute("document.save", &json!({"path": path})).unwrap();
        assert_canvas_warnings(&r, told);
    }
}

#[test]
fn packaging_warns_about_the_drawing_area_center_beyond_the_canvas() {
    let dir = vectorcraft_testkit::TempDir::new("package-beyond-canvas");
    let mut s = opened_svg(100.0, 10.0);
    s.execute("document.save", &json!({"path": dir.join("art.vectorcraft")})).unwrap();
    let params = json!({"copyFonts": false, "report": false});
    assert_canvas_warnings(&s.execute("file.package", &params).unwrap(), 0);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.canvas_center = Some(craft_geom::Point::new(9e6, 0.0));
    let r = s.execute("file.package", &params).unwrap();
    assert_canvas_warnings(&r, 1);
    assert!(r["warnings"].to_string().contains("the center of the drawing area"), "{r}");
}

#[test]
fn saving_ai_with_art_beyond_the_canvas_gives_a_warning() {
    let dir = vectorcraft_testkit::TempDir::new("far-ai");
    let path = dir.join("far.ai");
    for (x, told) in [(10.0, 0), (9e6, 1)] {
        let params = json!({"path": path, "pdfCompatible": false, "editingData": false});
        let r = opened_svg(100.0, x).execute("document.save", &params).unwrap();
        assert_canvas_warnings(&r, told);
    }
}

#[test]
fn exporting_pdf_with_editing_data_warns_about_a_ruler_origin_beyond_the_canvas() {
    for (x, told) in [(0.0, 0), (9e6, 1)] {
        let mut s = opened_svg(100.0, 10.0);
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).ruler_origin.x = x;
        let r = s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap();
        assert_canvas_warnings(&r, told);
    }
}

#[test]
fn exporting_svg_with_editing_data_warns_about_art_beyond_the_canvas() {
    for format in ["svg", "svgz"] {
        for (x, told) in [(10.0, 0), (9e6, 1)] {
            let r = opened_svg(100.0, x).execute("document.export", &json!({"format": format, "preserveEditing": true})).unwrap();
            assert_canvas_warnings(&r, told);
        }
    }
}

#[test]
fn exporting_several_eps_files_warns_once_about_a_ruler_origin_beyond_the_canvas() {
    for (x, told) in [(0.0, 0), (9e6, 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).ruler_origin.x = x;
        let params = json!({"format": "eps", "useArtboards": true, "previewFormat": "none", "thumbnails": false});
        let r = s.execute("document.export", &params).unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), 3);
        assert_canvas_warnings(&r, told);
    }
}

fn assert_canvas_warnings(reply: &Value, expected: usize) {
    let warnings = reply["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("beyond the canvas")).count(), expected, "{warnings:?}");
}

#[test]
fn a_file_whose_artboards_all_lie_beyond_the_canvas_is_refused() {
    let mut v = document(false);
    v["document"]["artboards"][0]["rect"] = json!({"x0": 0.0, "y0": 1e17, "x1": 100.0, "y1": 1e17 + 100.0});
    let path = std::env::temp_dir().join(format!("vectorcraft-beyond-canvas-pages-{}.vectorcraft", std::process::id()));
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
    let r = Session::new().execute("document.open", &json!({"path": path}));
    let _ = std::fs::remove_file(&path);
    let e = r.unwrap_err().to_string();
    assert!(e.contains("artboards all lie beyond the canvas"), "{e}");
}
