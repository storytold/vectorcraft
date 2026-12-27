//! PICT pictures through the commands: `document.open` by extension or by content, File › Place as
//! one group clipped to the picture's frame, `document.export` of one artboard or each, the dialogs'
//! filters and the format list, and files that aren't pictures refused with a message.

use serde_json::json;
use vectorcraft_doc::NodeKind;

use super::*;

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// A version 2 PICT file of a 200 × 100 pt frame: a red rectangle and a line.
fn picture() -> Vec<u8> {
    picture_of(&[0x1A, -1, 0, 0, 0x31, 10, 20, 50, 80, 0x20, 70, 10, 70, 190])
}

/// A version 2 PICT file of a 200 × 100 pt frame with the opcodes and data `ops`.
fn picture_of(ops: &[i16]) -> Vec<u8> {
    let words = |v: &[i16]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
    let mut b = vec![0; 512];
    b.extend(words(&[0, 0, 0, 100, 200]));
    b.extend([0x00, 0x11, 0x02, 0xFF, 0x0C, 0x00]);
    b.extend(words(&[-1, 0]));
    b.extend([0; 20]);
    b.extend(words(ops));
    b.extend(words(&[0xFF]));
    b
}

#[test]
fn a_wrapped_drawing_wins_only_while_readable() {
    // The first Macintosh chunk contains a complete PICT. The second holds the drawing.
    for version in 8..=11 {
        let mut bytes = picture();
        let size = u32::try_from(bytes.len() - 9).unwrap();
        bytes[..5].copy_from_slice(&[0x1c, 0, 1, 0x80, 4]);
        bytes[5..9].copy_from_slice(&size.to_be_bytes());
        let drawing = vectorcraft_freehand::synth::demo_at(version);
        bytes.extend([0x1c, 8, 10, 0x80, 4]);
        bytes.extend(u32::try_from(drawing.len()).unwrap().to_be_bytes());
        let start = bytes.len();
        bytes.extend(drawing);
        assert!(vectorcraft_metafile::is_pict(&bytes));
        assert_eq!(load("drawing.pct", &bytes).unwrap().format.id, "freehand");

        // Keep the dictionary and record list intact. Damage only the first record
        // (its length in FH8, the zlib header in later versions).
        bytes[start + 12..start + 16].fill(0xff);
        assert!(vectorcraft_freehand::read(&bytes, vectorcraft_freehand::Limits::default()).is_err());
        let mut s = Session::new();
        let p = json!({"name": "picture.fh11", "dataBase64": b64(&bytes)});
        for cmd in ["document.open", "file.place.info", "file.place"] {
            let result = s.execute(cmd, &p).unwrap();
            assert_eq!(result["format"], "pict", "{cmd} after FH{version}");
        }
    }
}

#[test]
fn document_open_reads_a_picture() {
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "logo.pct", "dataBase64": b64(&picture())})).unwrap();
    assert_eq!((r["format"].as_str(), r["title"].as_str()), (Some("pict"), Some("logo.pct")), "{r}");
    assert_eq!(r["warnings"], json!([]));
    let st = s.doc().unwrap();
    assert_eq!(st.doc.artboards[0].rect.size(), (200.0, 100.0).into());
    let mut paths = vec![];
    st.doc.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            paths.push(n.clone());
        }
    });
    assert_eq!(paths.len(), 2);
    let b = paths[0].geometric_bounds().unwrap();
    assert!((b.x0 - 20.0).abs() < 1e-9 && (b.width() - 60.0).abs() < 1e-9, "{b:?}");
    // Opened as artwork: Save asks for a name.
    assert!(st.path.is_none());

    // A picture opens by its content under a name no format reads, and in each of its names.
    for name in ["logo.PICT", "logo.pic", "logo.bin", "logo"] {
        let r = Session::new().execute("document.open", &json!({"name": name, "dataBase64": b64(&picture())})).unwrap();
        assert_eq!(r["format"].as_str(), Some("pict"), "{name}: {r}");
    }
    assert_eq!(detect("logo.dat", &picture()).map(|f| f.id), Some("pict"));
    assert_eq!(detect("bare.dat", &picture()[512..]).map(|f| f.id), Some("pict"));
}

#[test]
fn file_place_places_a_picture_as_one_clipped_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let data = b64(&picture());
    let info = s.execute("file.place.info", &json!({"name": "logo.pct", "dataBase64": data})).unwrap();
    assert_eq!(info["format"], "pict", "{info}");
    assert!((info["width"].as_f64().unwrap() - 200.0).abs() < 1e-9, "{info}");
    let r = s.execute("file.place", &json!({"name": "logo.pct", "dataBase64": data, "at": [150, 150]})).unwrap();
    assert_eq!((&r["format"], r["ids"].as_array().map(Vec::len)), (&json!("pict"), Some(1)), "{r}");
    let doc = &s.doc().unwrap().doc;
    let group = doc.node(vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    assert_eq!(group.name.as_deref(), Some("logo.pct"));
    let NodeKind::Group { clip: true, .. } = &group.kind else { panic!("a clipping group, got {:?}", group.kind) };
    let b = group.geometric_bounds().unwrap();
    assert!((b.width() - 200.0).abs() < 1e-6 && (b.height() - 100.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn a_placed_picture_keeps_its_colors_over_other_art() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300, "colorMode": "rgb"})).unwrap();
    // All of the frame in blue, then in red in the adMin mode, which takes the darker of two colors.
    let blue = picture_of(&[0x1A, 0, 0, -1, 0x31, 0, 0, 100, 200]);
    let red = picture_of(&[0x1A, -1, 0, 0, 0x08, 39, 0x31, 0, 0, 100, 200]);
    let mut isolated = vec![];
    for picture in [blue, red] {
        let r = s.execute("file.place", &json!({"name": "logo.pct", "dataBase64": b64(&picture), "at": [150, 150]})).unwrap();
        let id = vectorcraft_doc::NodeId(r["ids"][0].as_u64().unwrap());
        isolated.push(s.doc().unwrap().doc.node(id).unwrap().isolate);
    }
    assert_eq!(isolated, [false, true]);
    let region = craft_geom::Rect::new(145.0, 145.0, 155.0, 155.0);
    let shown = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true);
    let [r, g, b, _] = shown.pixels.as_chunks::<4>().0[55];
    assert!(r >= 253 && g <= 2 && b <= 2, "red over blue, as the picture opens: {:?}", (r, g, b));
}

#[test]
fn files_that_are_not_pictures_are_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let e = s.execute("document.open", &json!({"name": "old.pct", "dataBase64": b64(&[0; 600])})).expect_err("refused");
    assert!(e.to_string().contains("not a PICT file"), "{e}");
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.size(), (100.0, 50.0).into());
    assert!(s.execute("file.place", &json!({"name": "old.pct", "dataBase64": b64(&[0; 600])})).is_err());
    // Other formats' files aren't taken for pictures by their content.
    // A file that starts with a PNG signature and holds a picture's version opcodes at byte 522.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(&picture()[8..]);
    assert!(detect("x.png", &png).is_none_or(|f| f.id != "pict"));
}

fn data(r: &serde_json::Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

#[test]
fn document_export_writes_a_picture_that_opens_again() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": second + 50.0, "y": 5, "width": 20, "height": 10})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 30, "height": 40})).unwrap();
    let r = s.execute("document.export", &json!({"format": "pict"})).unwrap();
    assert_eq!((r["format"].as_str(), &r["warnings"]), (Some("pict"), &json!([])), "{r}");
    let bytes = data(&r);
    assert_eq!(detect("x.bin", &bytes).map(|f| f.id), Some("pict"));
    assert_eq!(writable_format(None, Some("x/logo.pct")).unwrap().id, "pict");
    // The first artboard: its red rectangle, in place.
    let mut back = Session::new();
    back.execute("document.open", &json!({"name": "logo.pct", "dataBase64": b64(&bytes)})).unwrap();
    let doc = &back.doc().unwrap().doc;
    assert_eq!(doc.artboards[0].rect.size(), (100.0, 100.0).into());
    let mut paths = vec![];
    doc.walk(|n| {
        if let NodeKind::Path { .. } = n.kind {
            paths.push(n.clone());
        }
    });
    assert_eq!(paths.len(), 1);
    let b = paths[0].geometric_bounds().unwrap();
    let want = craft_geom::Rect::new(10.0, 20.0, 40.0, 60.0);
    assert!([b.x0 - want.x0, b.y0 - want.y0, b.x1 - want.x1, b.y1 - want.y1].iter().all(|d| d.abs() < 0.07), "{b:?}");
    assert_eq!(paths[0].appearance.fill().and_then(|f| f.paint.color()).map(|c| c.to_rgba8(1.0)), Some([255, 0, 0, 255]));
    // Use Artboards: one picture each.
    let r = s.execute("document.export", &json!({"format": "pict", "useArtboards": true})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files[1]["name"].as_str().unwrap().ends_with("-Artboard-2.pct"), "{files:?}");
}

#[test]
fn the_dialogs_and_the_format_list_name_pict() {
    let exts = ["pct", "pic", "pict"];
    for e in exts {
        assert!(OPEN_EXTS.contains(&e) && PLACE_EXTS.contains(&e) && UNASSOCIATED_EXTS.contains(&e), "{e}");
        assert_eq!(format_for_name(&format!("a.{e}")).map(|f| f.id), Some("pict"), "{e}");
    }
    let filter = ("PICT", &exts[..]);
    assert!(open_filters().any(|f| f == filter) && place_filters().any(|f| f == filter));
    let r = Session::new().execute("document.formats", &json!({})).unwrap();
    let f = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "pict").unwrap().clone();
    assert_eq!((f["read"].as_bool(), f["write"].as_bool(), f["raster"].as_bool()), (Some(true), Some(true), Some(false)), "{f}");
    assert_eq!(f["mime"], "image/x-pict");
}
