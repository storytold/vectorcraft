//! Native and `.ai` save options: each artboard to a separate file (a master file too), Include
//! Linked Files, Embed ICC Profiles, Create PDF-Compatible File and the `.ai` Use Compression.

use serde_json::{Value, json};

use crate::*;

include!("support/saveoptions.rs");

/// The anchors of every path in `n` and the art it holds.
fn all_anchors(n: &vectorcraft_doc::Node, out: &mut Vec<craft_geom::Point>) {
    if let NodeKind::Path { path, .. } = &n.kind {
        out.extend(path.subpaths.iter().flat_map(|sp| sp.anchors.iter().map(|a| a.p)));
    }
    for c in n.children().into_iter().flatten() {
        all_anchors(c, out);
    }
}

#[test]
fn the_preview_and_pdf_of_a_save_at_a_precision_show_the_rounded_art() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let anchors = json!([{"x": 10.4, "y": 20.3}, {"x": 80.6, "y": 30.7}, {"x": 45.35, "y": 85.65}]);
    s.execute("path.create", &json!({"anchors": anchors, "closed": true})).unwrap();
    let file = bytes_of(&s.execute("file.saveCopy", &json!({"precision": 0, "pdfCompatible": true, "preview": true})).unwrap()["dataBase64"]);
    // The embedded PDF, opened, has the path on whole points.
    let pdf = vectorcraft_format::pdf_content(&file).unwrap();
    let mut t = Session::new();
    t.execute("document.open", &json!({"name": "x.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)})).unwrap();
    let mut got = vec![];
    for l in &t.doc().unwrap().doc.layers {
        all_anchors(l, &mut got);
    }
    for (x, y) in [(10.0, 20.0), (81.0, 31.0), (45.0, 86.0)] {
        assert!(got.iter().any(|p| (p.x - x).abs() < 1e-3 && (p.y - y).abs() < 1e-3), "({x}, {y}) not in {got:?}");
    }
    assert!(got.iter().all(|p| (p.x - p.x.round()).abs() < 1e-3 && (p.y - p.y.round()).abs() < 1e-3), "{got:?}");
    // The preview is the one the saved document draws, not the exact art's.
    let preview = vectorcraft_format::preview(&file);
    assert!(preview.is_some());
    assert_eq!(preview, crate::cmd::fileio::preview_png(&vectorcraft_format::load(&file).unwrap()).unwrap());
    assert_ne!(preview, crate::cmd::fileio::preview_png(&s.doc().unwrap().doc).unwrap());
}

/// A document with an instance of the last of `count` symbols. The art of each symbol is an instance of the one
/// before it, and that of the first is a square.
fn nested_symbols(count: usize) -> vectorcraft_doc::Document {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, Symbol};
    let mut doc = Document::new(100.0, 100.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 60.0, 60.0));
    let mut art = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::solid(Color::rgb8(200, 0, 0)), Paint::None, 0.0));
    for i in 0..count {
        let name = format!("s{i}");
        doc.symbols.push(Symbol { dynamic: false, name: name.clone(), art: std::sync::Arc::new(art) });
        art = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: craft_geom::Affine::IDENTITY });
    }
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, art).unwrap();
    doc
}

/// Where no deep thread can be started, a native file of a document that needs one for its PDF copy is saved without
/// the copy, with a warning, and holds the whole document. The next save with such a thread adds the copy.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_native_save_without_a_thread_for_its_pdf_copy_keeps_the_document() {
    use vectorcraft_doc::depth::{MAX_DEPTH, draws_past_max_depth, fail_deep_threads};

    use crate::cmd::fileio::NO_PDF_COPY;
    let dir = vectorcraft_testkit::TempDir::new("native-no-pdf-copy");
    for (name, symbols, pdf, left_out) in
        [("deep", MAX_DEPTH, true, true), ("deep without a copy", MAX_DEPTH, false, false), ("shallow", 1, true, false)]
    {
        let path = dir.join(format!("{name}.vectorcraft"));
        let mut s = Session::new();
        s.add_document(nested_symbols(symbols), None);
        let doc = s.doc().unwrap().doc.clone();
        assert_eq!(draws_past_max_depth(&doc), symbols == MAX_DEPTH, "{name}");

        fail_deep_threads(true);
        let saved = s.execute("document.save", &json!({"path": path.to_string_lossy(), "pdfCompatible": pdf}));
        fail_deep_threads(false);
        let warnings = if left_out { json!([NO_PDF_COPY]) } else { json!([]) };
        assert_eq!(saved.unwrap()["warnings"], warnings, "{name}");
        let file = std::fs::read(&path).unwrap();
        assert_eq!(vectorcraft_format::pdf_content(&file).is_some(), pdf && !left_out, "{name}");
        let back = vectorcraft_format::load(&file).unwrap();
        assert_eq!((&back.layers, &back.symbols), (&doc.layers, &doc.symbols), "{name}");

        // The file itself keeps the choice, so a new session adds the copy too.
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
        let again = s.execute("document.save", &json!({})).unwrap();
        assert_eq!(again["warnings"], json!([]), "{name}");
        assert_eq!(vectorcraft_format::pdf_content(&std::fs::read(&path).unwrap()).is_some(), pdf, "{name}");
    }
}

/// With a file per artboard, the warning names the artboards whose files have no PDF copy, also when the file of
/// the whole document has none either.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_names_the_artboards_whose_files_have_no_pdf_copy() {
    use vectorcraft_doc::depth::{MAX_DEPTH, fail_deep_threads};

    use crate::cmd::fileio::NO_PDF_COPY;
    let dir = vectorcraft_testkit::TempDir::new("native-no-pdf-copy-artboards");
    let mut doc = nested_symbols(MAX_DEPTH);
    doc.artboards[0].name = "Deep".into();
    let mut shallow = doc.artboards[0].clone();
    shallow.id = doc.next_artboard_id();
    shallow.name = "Shallow".into();
    shallow.rect = craft_geom::Rect::new(200.0, 0.0, 300.0, 100.0);
    doc.artboards.push(shallow);
    let mut s = Session::new();
    s.add_document(doc, None);

    let path = dir.join("set.vectorcraft");
    fail_deep_threads(true);
    let saved = s.execute("document.save", &json!({"path": path.to_string_lossy(), "separateArtboards": true}));
    fail_deep_threads(false);
    let saved = saved.unwrap();
    assert_eq!(saved["warnings"], json!([NO_PDF_COPY, format!("in the file of artboard “Deep”: {NO_PDF_COPY}")]));
    let files = saved["files"].as_array().unwrap();
    let has_pdf = |file: &Value| vectorcraft_format::pdf_content(&std::fs::read(file.as_str().unwrap()).unwrap()).is_some();
    assert_eq!(files.iter().map(has_pdf).collect::<Vec<_>>(), [false, false, true], "{files:?}");
}
