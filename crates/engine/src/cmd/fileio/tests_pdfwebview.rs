//! `document.exportPdf {thumbnails, fastWebView}`: each page's thumbnail is the page drawn small
//! (its bleed and marks too, without the layers the page leaves out), and the file is linearised.

use serde_json::{Value, json};

use super::*;

include!("../../tests/support/cmd/fileio/tests_pdfwebview.rs");

#[test]
fn fast_web_view_through_every_pdf_path() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 3})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    let linearised = |pdf: &[u8]| String::from_utf8_lossy(&pdf[..200.min(pdf.len())]).contains("/Linearized 1");
    let (pdf, warnings) = export(&mut s, json!({"fastWebView": true, "thumbnails": true}));
    assert!(linearised(&pdf) && warnings.is_empty(), "{warnings:?}");
    // Reopened: the pages, and the document the editing data carries.
    s.execute("file.close", &json!({})).unwrap();
    let v = s.execute("document.open", &json!({"dataBase64": vectorcraft_format::base64_encode(&pdf), "name": "web.pdf"})).unwrap();
    assert!(v.is_object());
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 3);
    assert!(s.doc().unwrap().doc.layers[0].children().unwrap().iter().any(|n| n.path_data().is_some()), "the ellipse is back");
    // document.export takes the same options; without them the file isn't linearised.
    let v = s.execute("document.export", &json!({"format": "pdf", "fastWebView": true, "range": "2"})).unwrap();
    assert!(linearised(&vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()));
    assert!(!linearised(&export(&mut s, json!({})).0));
}
