//! #3575: a native file holding an object, artboard, guide or ruler origin beyond the canvas
//! (`MAX_COORD`) opened, but every move then failed with "result would exceed the canvas": edits
//! check those. Opening it now removes them (or resets the ruler origin) and says so.

use serde_json::{Value, json};
use vectorcraft_doc::source::Source;
use vectorcraft_doc::{BeyondCanvas, CanvasKind};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio::{BEYOND_CANVAS, EDITING_LEFT_OUT, dxfimport};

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

/// An SVG file of `width` × 100 px with a square at `x`, opened and put on the standard canvas.
fn opened_svg(width: f64, x: f64) -> Session {
    let (mut s, _) = opened_drawing(width, &format!(r#"<rect x="{x}" width="10" height="10"/>"#));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).canvas = CanvasKind::Standard;
    s
}

/// An SVG file of `width` × 100 px that draws `art`.
fn drawing(width: f64, art: &str) -> String {
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="100">{art}</svg>"#)
}

/// [`drawing`], opened, with the warnings of the reply.
fn opened_drawing(width: f64, art: &str) -> (Session, Vec<String>) {
    let mut s = Session::new();
    let data = vectorcraft_format::base64_encode(drawing(width, art).as_bytes());
    let reply = s.execute("document.open", &json!({"name": "wide.svg", "dataBase64": data})).unwrap();
    (s, canvas_notes(&reply))
}

/// The warnings of `reply` about the canvas.
fn canvas_notes(reply: &Value) -> Vec<String> {
    let warnings = reply["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap());
    warnings.filter(|w| w.contains("beyond the canvas")).map(String::from).collect()
}

/// The warning that `n` objects beyond the infinite canvas were removed.
fn removed(objects: usize) -> Vec<String> {
    BeyondCanvas { objects, canvas: CanvasKind::Infinite, ..BeyondCanvas::default() }.notes()
}

/// How many objects the open document has.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers.iter().filter_map(|layer| layer.children()).map(Vec::len).sum()
}

const NEAR: &str = r#"<rect x="5" y="5" width="10" height="10"/>"#;

#[test]
fn an_imported_file_opens_on_the_canvas_that_holds_its_art() {
    let dir = vectorcraft_testkit::TempDir::new("imported-far");
    let rows: [(&str, &str, CanvasKind, usize, usize); _] = [
        ("near", "", CanvasKind::Standard, 1, 0),
        ("far", r#"<rect x="9000000" width="10" height="10"/>"#, CanvasKind::Infinite, 2, 0),
        ("background", r#"<rect x="-9000000" y="-9000000" width="18000000" height="18000000"/>"#, CanvasKind::Infinite, 2, 0),
        ("farthest", r#"<rect x="3000000000" width="10" height="10"/>"#, CanvasKind::Standard, 1, 1),
    ];
    for (name, art, canvas, kept, gone) in rows {
        let (mut s, notes) = opened_drawing(100.0, &format!("{art}{NEAR}"));
        assert_eq!((objects(&s), s.doc().unwrap().doc.canvas), (kept, canvas), "{name}");
        assert_eq!(notes, removed(gone), "{name}");
        // The native file holds the same art.
        let path = dir.join(format!("{name}.vectorcraft"));
        assert_canvas_warnings(&s.execute("document.save", &json!({"path": path})).unwrap(), 0);
        let mut s = Session::new();
        let reply = s.execute("document.open", &json!({"path": path})).unwrap();
        assert_eq!((objects(&s), canvas_notes(&reply)), (kept, vec![]), "{name}, saved and opened");
    }
}

#[test]
fn a_background_larger_than_the_standard_canvas_is_exported() {
    let art = r##"<rect x="-9000000" y="-9000000" width="18000000" height="18000000" fill="#ff0000"/>"##;
    let (mut s, _) = opened_drawing(100.0, art);
    let dir = vectorcraft_testkit::TempDir::new("imported-background");
    let native = dir.join("background.vectorcraft");
    s.execute("document.save", &json!({"path": native})).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": native})).unwrap();
    let png = dir.join("background.png");
    s.execute("document.export", &json!({"path": png, "format": "png"})).unwrap();
    let image = image::open(&png).unwrap().to_rgba8();
    let corners = [(0, 0), (image.width() - 1, image.height() - 1)].map(|(x, y)| image.get_pixel(x, y).0);
    assert_eq!(corners, [[255, 0, 0, 255]; 2]);
}

#[test]
fn placed_and_pasted_files_tell_what_they_lose_beyond_the_canvas() {
    let svg = drawing(100.0, &format!(r#"<rect x="3000000000" width="10" height="10"/>{NEAR}"#));
    let data = vectorcraft_format::base64_encode(svg.as_bytes());
    let page = crate::lossy_overwrite::pdf_drawing("10 10 20 20 re f 3000000000 10 1024 20 re f");
    let calls: [(&str, Value); _] = [
        ("file.place", json!({"name": "far.svg", "dataBase64": data})),
        ("file.place", json!({"name": "far.pdf", "dataBase64": vectorcraft_format::base64_encode(page.as_bytes())})),
        ("clipboard.importSvg", json!({"svg": svg})),
    ];
    for (command, params) in calls {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let reply = s.execute(command, &params).unwrap();
        assert_eq!(canvas_notes(&reply), removed(1), "{command} {}", params["name"]);
    }
}

/// Placing moves the art, and with `rect` scales it, so that it can lie on the canvas however far from the
/// origin the file draws it.
#[test]
fn a_placed_file_keeps_far_art_that_fits_where_it_goes() {
    let far = r#"<rect x="3000000000" y="3000000000" width="1024" height="1024"/>"#;
    let svg = |art: &str| json!({"name": "far.svg", "dataBase64": vectorcraft_format::base64_encode(drawing(100.0, art).as_bytes())});
    let page = crate::lossy_overwrite::pdf_pages("3000000000 10 1024 1024 re f", 1, 3_100_000_000);
    let pdf = json!({"name": "far.pdf", "crop": "bounding", "dataBase64": vectorcraft_format::base64_encode(page.as_bytes())});
    let dir = vectorcraft_testkit::TempDir::new("placed-far");
    let path = dir.join("far.pdf");
    std::fs::write(&path, page.as_bytes()).unwrap();
    let linked_pdf = json!({"path": path, "crop": "bounding", "link": true});
    let wide = concat!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="3100000000" height="3100000000">"#,
        r#"<rect width="3100000000" height="3100000000"/></svg>"#,
    );
    let cropped_svg = json!({"name": "wide.svg", "crop": "crop", "dataBase64": vectorcraft_format::base64_encode(wide.as_bytes())});
    let layer = |id: &str, display: &str, art: &str| {
        let mark = r#"xmlns:i="http://www.inkscape.org/namespaces/inkscape" i:groupmode="layer""#;
        format!(r#"<g {mark} id="{id}" display="{display}">{art}</g>"#)
    };
    // The near square is in a hidden layer, which is not placed.
    let hidden_layer = svg(&format!("{}{}", layer("hidden", "none", NEAR), layer("shown", "inline", far)));
    let rect = json!([0, 10, 100, 100]);
    let rows: [(&str, Value, (&str, Value)); _] = [
        ("SVG with a hidden layer", hidden_layer, ("at", json!([50, 60]))),
        ("SVG", svg(far), ("at", json!([50, 60]))),
        ("PDF", pdf, ("at", json!([50, 60]))),
        ("linked PDF", linked_pdf, ("at", json!([50, 60]))),
        ("cropped SVG, scaled", cropped_svg, ("rect", rect.clone())),
        ("near and far, scaled", svg(&format!("{far}{NEAR}")), ("rect", rect)),
    ];
    for (what, mut params, (place, value)) in rows {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        params[place] = value;
        let reply = s.execute("file.place", &params).unwrap();
        assert_eq!((objects(&s), canvas_notes(&reply)), (1, vec![]), "{what}");
        assert_eq!(reply["linked"], json!(what == "linked PDF"), "{what}");
        let bounds = s.doc().unwrap().doc.art_bounds().unwrap();
        assert!((bounds.center() - craft_geom::Point::new(50.0, 60.0)).hypot() < 1.0, "{what}: {bounds:?}");
        assert!(bounds.width() > 50.0, "{what}: {bounds:?}");
    }
}

/// Replace gives the new art the scale of the placed document it replaces, here 1%.
#[test]
fn art_too_large_for_the_canvas_replaces_a_document_placed_small() {
    let dir = vectorcraft_testkit::TempDir::new("replaced-small");
    let path = dir.join("small.pdf");
    std::fs::write(&path, crate::lossy_overwrite::pdf_drawing("10 10 80 80 re f")).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("file.place", &json!({"path": path, "link": true, "rect": [0, 0, 1, 1]})).unwrap();
    let large = drawing(100.0, r#"<rect x="3000000000" y="3000000000" width="10240000" height="10240000"/>"#);
    let data = vectorcraft_format::base64_encode(large.as_bytes());
    let reply = s.execute("file.place", &json!({"name": "large.svg", "dataBase64": data, "replace": true})).unwrap();
    assert_eq!((objects(&s), canvas_notes(&reply)), (1, vec![]));
    let bounds = s.doc().unwrap().doc.art_bounds().unwrap();
    assert!((bounds.width() - 102_400.0).abs() < 1.0, "{bounds:?}");
}

/// A box scales the art by the size that it has with its strokes. A wide stroke makes a short line large, and the
/// box then scales it so small that a hidden object far away is on the canvas too. With a thin stroke it is not.
#[test]
fn a_stroke_counts_toward_the_scale_that_keeps_far_art() {
    for (weight, gone) in [(1000, 0), (1, 1)] {
        let line = format!(r##"<path d="M0 50H10" fill="none" stroke="#000" stroke-width="{weight}"/>"##);
        let hidden = |id: &str, x: f64| format!(r#"<rect id="{id}" display="none" x="{x}" y="50" width="1024" height="10"/>"#);
        let svg = drawing(100.0, &format!(r#"{line}<g id="kept">{}{}</g>"#, hidden("near", 0.0), hidden("far", 3e9)));
        let data = vectorcraft_format::base64_encode(svg.as_bytes());
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let reply = s.execute("file.place", &json!({"name": "line.svg", "dataBase64": data, "rect": [0, 0, 1, 1]})).unwrap();
        assert_eq!(canvas_notes(&reply), removed(gone), "a stroke of {weight}");
    }
}

/// The placed document that Replace swaps is 1% high and has its full width. Art takes that scale on each axis.
#[test]
fn far_art_that_replaces_a_stretched_document_is_measured_on_each_axis() {
    let dir = vectorcraft_testkit::TempDir::new("replaced-stretched");
    let path = dir.join("stretched.pdf");
    std::fs::write(&path, crate::lossy_overwrite::pdf_drawing("10 10 80 80 re f")).unwrap();
    let high = r#"<rect x="3000000000" y="3000000000" width="1024" height="10000000"/>"#.to_string();
    let wide = format!(r#"{NEAR}<rect x="3000000000" width="1024" height="10"/>"#);
    for (what, art, gone, (width, height)) in [("high", high, 0, (1024.0, 100_000.0)), ("wide", wide, 1, (10.0, 0.1))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("file.place", &json!({"path": path, "link": true, "rect": [0, 0, 100, 100]})).unwrap();
        s.execute("object.scale", &json!({"sx": 100, "sy": 1})).unwrap();
        let data = vectorcraft_format::base64_encode(drawing(100.0, &art).as_bytes());
        let reply = s.execute("file.place", &json!({"name": "art.svg", "dataBase64": data, "replace": true})).unwrap();
        assert_eq!((objects(&s), canvas_notes(&reply)), (1, removed(gone)), "{what}");
        let bounds = s.doc().unwrap().doc.art_bounds().unwrap();
        assert!((bounds.width() - width).abs() < 1.0 && (bounds.height() - height).abs() < 1.0, "{what}: {bounds:?}");
    }
}

/// A group of hidden art can still be edited, so it is pasted when another object is removed.
#[test]
fn hidden_art_is_pasted_without_the_art_beyond_the_canvas() {
    let hidden = r#"<g id="kept"><rect id="hidden" display="none" x="5" y="5" width="10" height="10"/></g>"#;
    let svg = drawing(100.0, &format!(r#"{hidden}<rect x="3000000000" width="1024" height="10"/>"#));
    let reply = Session::new().execute("clipboard.importSvg", &json!({"svg": svg, "center": [0, 0]})).unwrap();
    assert_eq!(canvas_notes(&reply), removed(1));
    assert_eq!(reply["count"], json!(1));
}

#[test]
fn a_file_with_all_its_art_beyond_the_canvas_tells_why_nothing_is_pasted() {
    let svg = drawing(100.0, r#"<rect x="3000000000" width="1024" height="10"/>"#);
    let pdf = vectorcraft_format::base64_encode(crate::lossy_overwrite::pdf_drawing("3000000000 10 1024 20 re f").as_bytes());
    for (command, params) in [("clipboard.importSvg", json!({"svg": svg})), ("clipboard.importPdf", json!({"dataBase64": pdf}))] {
        let error = Session::new().execute(command, &params).unwrap_err().to_string();
        assert!(error.contains(&removed(1).concat()), "{command}: {error}");
    }
}

/// A page and a ruler guide of an SVG file that a standard canvas cannot hold.
#[test]
fn an_svg_with_a_far_page_or_guide_opens_on_an_infinite_canvas() {
    let page = r#"<i:page xmlns:i="http://www.inkscape.org/namespaces/inkscape" x="9000000" width="100" height="100"/>"#;
    let guide =
        r#"<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing"><vc:guide orientation="vertical" position="9000000"/></vc:settings></metadata>"#;
    for (art, far_pages, guides) in [(page, 1, 0), (guide, 0, 1)] {
        let (s, notes) = opened_drawing(100.0, &format!("{art}{NEAR}"));
        let doc = &s.doc().unwrap().doc;
        let pages = doc.artboards.iter().filter(|a| !CanvasKind::Standard.contains_rect(a.rect)).count();
        assert_eq!((pages, doc.ruler_guides().len(), doc.canvas), (far_pages, guides, CanvasKind::Infinite), "{art}");
        assert_eq!(notes, removed(0), "{art}");
    }
}

/// The second of two linked pages lies beyond the standard canvas, where the row of pages puts it.
#[test]
fn linked_pages_open_on_the_canvas_that_holds_their_row() {
    let dir = vectorcraft_testkit::TempDir::new("linked-far");
    for (side, canvas) in [(1000, CanvasKind::Standard), (3_000_000, CanvasKind::Infinite)] {
        let path = dir.join(format!("{side}.pdf"));
        std::fs::write(&path, crate::lossy_overwrite::pdf_pages("10 10 20 20 re f", 2, side)).unwrap();
        let mut s = Session::new();
        let reply = s.execute("document.open", &json!({"path": path, "linkPages": true})).unwrap();
        assert_eq!((objects(&s), canvas_notes(&reply)), (2, vec![]), "{side}");
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.artboards.len(), doc.canvas), (2, canvas), "{side}");
    }
}

/// A line of 100,000 in is 7,200,000 pt long. The error gives the reason that the preview of the drawing shows.
#[test]
fn a_dxf_drawing_too_large_for_the_standard_canvas_opens_only_when_fitted() {
    for (inches, fit, opens) in [(100, false, true), (100_000, false, false), (100_000, true, true)] {
        let dxf = format!("0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n{inches}\n21\n0\n0\nENDSEC\n0\nEOF\n");
        let data = vectorcraft_format::base64_encode(dxf.as_bytes());
        let params = json!({"unit": "in", "fit": fit});
        let options = dxfimport::options("document.open", Some(&params)).unwrap();
        let (_, _, refused) = dxfimport::import_drawing_held(Source::Borrowed(dxf.as_bytes()), &options, None).unwrap();
        assert_eq!(refused.is_none(), opens, "{inches} in, fit: {fit}, {refused:?}");
        let mut s = Session::new();
        let reply = s.execute("document.open", &json!({"name": "line.dxf", "dataBase64": data, "dxf": params}));
        if let Some(why) = refused {
            let error = reply.unwrap_err().to_string();
            assert!(error.contains(&why), "{error}");
        } else {
            reply.unwrap();
            assert_eq!((objects(&s), s.doc().unwrap().doc.canvas), (1, CanvasKind::Standard), "{inches} in, fit: {fit}");
        }
    }
}

/// The file still has the object, so saving over it asks first.
#[test]
fn saving_over_a_file_with_an_object_beyond_the_canvas_asks_first() {
    let dir = vectorcraft_testkit::TempDir::new("imported-far-overwrite");
    for (x, asks) in [("9000000", false), ("3000000000", true)] {
        let path = dir.join(format!("{x}.svg"));
        std::fs::write(&path, drawing(100.0, &format!(r#"<rect x="{x}" width="10" height="10"/>{NEAR}"#))).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": path})).unwrap();
        let saved = s.execute("document.export", &json!({"path": path, "format": "svg"}));
        assert_eq!(saved.is_err_and(|e| e.to_string().contains("acknowledgeLoss")), asks, "{x}");
        s.execute("document.export", &json!({"path": path, "format": "svg", "acknowledgeLoss": true})).unwrap();
    }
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
    let refused = vectorcraft_format::FormatError::ArtboardsBeyondCanvas(vectorcraft_doc::MAX_COORD).to_string();
    assert!(e.contains(&refused), "{e}");
    assert_eq!(std::fs::read(&native).unwrap(), b"as before");
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    let r = s.execute("document.export", &json!({"path": svg, "format": "svg", "preserveEditing": true})).unwrap();
    let svg = std::fs::read_to_string(&svg).unwrap();
    assert!(vectorcraft_svg::editing_data(&svg).is_none());
    assert!(r["warnings"].as_array().unwrap().contains(&json!(format!("{EDITING_LEFT_OUT}{refused}"))), "{r}");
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
    assert_canvas_warnings(&s.execute("file.package", &params).unwrap(), 1);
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
    assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains(BEYOND_CANVAS)).count(), expected, "{warnings:?}");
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
