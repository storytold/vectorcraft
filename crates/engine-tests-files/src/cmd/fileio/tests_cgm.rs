//! Binary CGM files through the commands: `document.open` by extension or by content, File › Place
//! as one group clipped to the picture's frame, the dialogs' filters and the format list, and
//! files that aren't binary CGM, or a CGM export, refused with a message.

use serde_json::json;
use vectorcraft_doc::NodeKind;

use super::*;

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// One element, padded to an even length.
fn el(class: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut b = ((class << 12) | (id << 5) | data.len() as u16).to_be_bytes().to_vec();
    b.extend(data);
    if data.len() % 2 == 1 {
        b.push(0);
    }
    b
}

fn words(v: &[i16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// A binary CGM whose picture is 1000 × 500 units at 0.2 mm a unit (200 × 100 mm): a solid
/// rectangle and a line.
fn picture() -> Vec<u8> {
    let mut b = el(0, 1, b"\x04logo");
    b.extend(el(1, 1, &words(&[1])));
    b.extend(el(0, 3, b"\x01p"));
    b.extend(el(2, 1, &[words(&[1]), 0.2f32.to_be_bytes().to_vec()].concat()));
    b.extend(el(2, 6, &words(&[0, 0, 1000, 500])));
    b.extend(el(0, 4, &[]));
    b.extend(el(5, 22, &words(&[1])));
    b.extend(el(4, 11, &words(&[100, 100, 400, 300])));
    b.extend(el(4, 1, &words(&[0, 450, 1000, 450])));
    b.extend(el(0, 5, &[]));
    b.extend(el(0, 2, &[]));
    b
}

const MM: f64 = 72.0 / 25.4;

#[test]
fn document_open_reads_a_picture() {
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "part.cgm", "dataBase64": b64(&picture())})).unwrap();
    assert_eq!((r["format"].as_str(), r["title"].as_str()), (Some("cgm"), Some("part.cgm")), "{r}");
    assert_eq!(r["warnings"], json!([]));
    let st = s.doc().unwrap();
    let size = st.doc.artboards[0].rect.size();
    assert!((size.width - 200.0 * MM).abs() < 1e-3 && (size.height - 100.0 * MM).abs() < 1e-3, "{size:?}");
    let mut paths = vec![];
    st.doc.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            paths.push(n.clone());
        }
    });
    assert_eq!(paths.len(), 2);
    let b = paths[0].geometric_bounds().unwrap();
    assert!((b.x0 - 20.0 * MM).abs() < 1e-3 && (b.width() - 60.0 * MM).abs() < 1e-3, "{b:?}");
    assert!(st.path.is_none(), "opened as artwork: Save asks for a name");

    // A CGM opens by its content under a name no format reads.
    for name in ["part.CGM", "part.bin", "part"] {
        let r = Session::new().execute("document.open", &json!({"name": name, "dataBase64": b64(&picture())})).unwrap();
        assert_eq!(r["format"].as_str(), Some("cgm"), "{name}: {r}");
    }
    assert_eq!(detect("part.dat", &picture()).map(|f| f.id), Some("cgm"));
}

#[test]
fn file_place_places_a_picture_as_one_clipped_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let data = b64(&picture());
    let info = s.execute("file.place.info", &json!({"name": "part.cgm", "dataBase64": data})).unwrap();
    assert_eq!(info["format"], "cgm", "{info}");
    assert!((info["width"].as_f64().unwrap() - 200.0 * MM).abs() < 1e-3, "{info}");
    let r = s.execute("file.place", &json!({"name": "part.cgm", "dataBase64": data, "at": [400, 400]})).unwrap();
    assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("cgm"), Some(1)), "{r}");
    let doc = &s.doc().unwrap().doc;
    let group = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    assert_eq!(group.name.as_deref(), Some("part.cgm"));
    let NodeKind::Group { clip: true, .. } = &group.kind else { panic!("a clipping group, got {:?}", group.kind) };
    let b = group.geometric_bounds().unwrap();
    assert!((b.width() - 200.0 * MM).abs() < 1e-3 && (b.height() - 100.0 * MM).abs() < 1e-3, "{b:?}");
}

#[test]
fn files_that_are_not_cgm_are_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let e = s.execute("document.open", &json!({"name": "old.cgm", "dataBase64": b64(&[0; 64])})).expect_err("refused");
    assert!(e.to_string().contains("not a CGM file"), "{e}");
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), (100.0, 50.0).into());
    assert!(s.execute("file.place", &json!({"name": "old.cgm", "dataBase64": b64(&[0; 64])})).is_err());
    let e = s.execute("document.open", &json!({"name": "text.cgm", "dataBase64": b64(b"BEGMF 'x';")})).expect_err("refused");
    assert!(e.to_string().contains("only binary CGM files"), "{e}");
    let e = s.execute("document.export", &json!({"format": "cgm"})).expect_err("refused").to_string();
    assert!(e.contains("CGM files can be opened but not written"), "{e}");
}

#[test]
fn the_dialogs_and_the_format_list_name_cgm() {
    assert!(OPEN_EXTS.contains(&"cgm") && PLACE_EXTS.contains(&"cgm") && UNASSOCIATED_EXTS.contains(&"cgm"));
    assert_eq!(format_for_name("a.cgm").map(|f| f.id), Some("cgm"));
    let filter = ("CGM", &["cgm"][..]);
    assert!(open_filters().any(|f| f == filter) && place_filters().any(|f| f == filter));
    let r = Session::new().execute("document.formats", &json!({})).unwrap();
    let f = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "cgm").unwrap().clone();
    assert_eq!((f["read"].as_bool(), f["write"].as_bool(), f["raster"].as_bool()), (Some(true), Some(false), Some(false)), "{f}");
    assert_eq!(f["mime"], "image/cgm");
    assert!(writable_format(None, Some("x/part.cgm")).is_err());
}
