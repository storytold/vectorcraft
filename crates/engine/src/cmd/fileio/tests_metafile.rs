//! EMF and WMF through the commands: export of one artboard or each, raster effects as images,
//! open, place, paste, and the format lists.

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use super::*;

fn session(width: f64, height: f64, artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height, "artboards": artboards})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

/// The EMF's record types.
fn emf_kinds(b: &[u8]) -> Vec<u32> {
    let mut out = vec![];
    let mut at = 0;
    while at + 8 <= b.len() {
        out.push(u32_at(b, at));
        at += u32_at(b, at + 4) as usize;
    }
    out
}

/// Two 100 pt artboards side by side, a red rectangle on each.
fn two_boards() -> Session {
    let mut s = session(100.0, 100.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("shape.rectangle", &json!({"x": second + 10.0, "y": 10, "width": 30, "height": 30})).unwrap();
    s
}

#[test]
fn export_writes_an_emf_or_wmf_of_one_artboard() {
    let mut s = two_boards();
    let r = s.execute("document.export", &json!({"format": "emf"})).unwrap();
    assert_eq!(r["format"], "emf");
    let emf = b64(&r);
    assert_eq!(vectorcraft_metafile::sniff(&emf), Some(vectorcraft_metafile::Kind::Emf));
    // The first artboard's frame in 0.01 mm.
    let side = (100.0 * 2540.0 / 72.0f64).round() as i32;
    assert_eq!([i32_at(&emf, 24), i32_at(&emf, 28), i32_at(&emf, 32), i32_at(&emf, 36)], [0, 0, side, side]);
    assert_eq!(emf_kinds(&emf).iter().filter(|k| **k == 62).count(), 1, "one rectangle on it");
    // The second artboard alone; serialize gives the same bytes.
    let second = b64(&s.execute("document.export", &json!({"format": "emf", "artboard": 1})).unwrap());
    assert_eq!(emf_kinds(&second).iter().filter(|k| **k == 62).count(), 1);
    assert_eq!(b64(&s.execute("document.serialize", &json!({"format": "emf"})).unwrap()), emf);
    let wmf = b64(&s.execute("document.export", &json!({"format": "wmf"})).unwrap());
    assert_eq!(vectorcraft_metafile::sniff(&wmf), Some(vectorcraft_metafile::Kind::Wmf));
    assert_eq!(writable_format(None, Some("x/pic.wmf")).unwrap().id, "wmf");
    assert_eq!(writable_format(Some("EMF"), None).unwrap().id, "emf");
    // One file holds one artboard.
    assert!(s.execute("document.export", &json!({"format": "emf", "artboards": [0, 1]})).is_err());
}

#[test]
fn use_artboards_writes_one_picture_each_or_the_art() {
    let mut s = two_boards();
    let r = s.execute("document.export", &json!({"format": "wmf", "useArtboards": true})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 2);
    assert!(files[0]["name"].as_str().unwrap().ends_with("-Artboard-1.wmf"), "{files:?}");
    // Without artboards: the bounds of the art (both rectangles).
    let r = s.execute("document.export", &json!({"format": "emf", "useArtboards": false})).unwrap();
    let emf = b64(&r);
    let width_pt = f64::from(i32_at(&emf, 32)) / 2540.0 * 72.0;
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    assert!((width_pt - (second + 30.0)).abs() < 0.05, "{width_pt}");
}

#[test]
fn raster_effects_are_written_as_images() {
    let mut s = session(200.0, 200.0, 1);
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 60, "height": 60})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let r = s.execute("document.export", &json!({"format": "emf"})).unwrap();
    assert!(r["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("raster effects")), "{r}");
    let kinds = emf_kinds(&b64(&r));
    assert!(kinds.contains(&114), "the shadow is an image with transparency");
}

#[test]
fn cropped_pdf_and_emf_keep_overlapping_opaque_raster_padding() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    for (x, trim, expected) in [(110, false, true), (110, true, true), (700, true, false)] {
        let mut s = session(100.0, 100.0, 1);
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 30, "width": 12, "height": 12})).unwrap()["id"].clone();
        s.execute("effect.apply", &json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}, "ids": [id]})).unwrap();
        s.execute("document.rasterEffectsSettings", &json!({"resolution": 72, "background": "white", "clippingMask": false, "addAround": 20}))
            .unwrap();
        with_trim_inner_lobes(trim, || {
            let pdf = b64(&s.execute("document.serialize", &json!({"format": "pdf", "artboard": 0, "preserveEditing": false})).unwrap());
            let emf = b64(&s.execute("document.serialize", &json!({"format": "emf", "artboard": 0})).unwrap());
            let pdf_has_image = String::from_utf8_lossy(&pdf).contains("/Subtype/Image");
            let emf_has_image = emf_kinds(&emf).iter().any(|k| matches!(k, 81 | 114));
            assert_eq!((pdf_has_image, emf_has_image), (expected, expected), "PDF and EMF, source x={x}, trim={trim}");
        });
    }
}

/// An export refused for an empty or non-finite artboard among the chosen ones, or for no
/// artboard, gives the same error as before and turns no raster effect into an image; an export
/// that goes ahead does so once, and writes what `document.export` writes.
#[test]
fn a_refused_export_turns_no_raster_effects_into_images() {
    use craft_geom::Rect;
    use vectorcraft_metafile::Kind;
    let mut s = two_boards();
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let run = |doc: &vectorcraft_doc::Document, p: Value, kind: Kind| {
        let mut calls = 0;
        let r = super::metafile::encode_flattening(doc, &p, Some(true), kind, |d| {
            calls += 1;
            crate::cmd::rasterfx::flatten_raster_effects_noting(d)
        });
        (r.map(|e| e.files).map_err(|e| e.to_string()), calls)
    };
    for kind in [Kind::Emf, Kind::Wmf] {
        let (files, calls) = run(&doc, json!({}), kind);
        assert_eq!(calls, 1, "{kind:?}");
        let files = files.unwrap();
        assert_eq!(files.len(), 2, "{kind:?}");
        let r = s.execute("document.export", &json!({"format": kind.id(), "useArtboards": true})).unwrap();
        let written: Vec<Vec<u8>> = r["files"].as_array().unwrap().iter().map(b64).collect();
        assert_eq!(files.into_iter().map(|(_, b)| b).collect::<Vec<_>>(), written, "{kind:?}");
        // The first artboard is fine; the second is empty, or has a corner that isn't finite.
        let x = doc.artboards[0].rect.x1 + 10.0;
        for empty in [Rect::new(x, 0.0, x, 100.0), Rect::new(0.0, 0.0, f64::NAN, 100.0), Rect::new(0.0, 0.0, 100.0, f64::INFINITY)] {
            let mut bad_doc = doc.clone();
            bad_doc.artboards[1].rect = empty;
            for p in [json!({}), json!({"artboards": [0, 1]}), json!({"artboards": [1]})] {
                let (files, calls) = run(&bad_doc, p.clone(), kind);
                let e = files.err().unwrap_or_default();
                assert!(e.contains("the export region is empty"), "{kind:?} {p}: {e}");
                assert_eq!(calls, 0, "{kind:?} {p}");
            }
        }
        // Reversed corners are an artboard like any other.
        let mut flipped = doc.clone();
        let r1 = flipped.artboards[1].rect;
        flipped.artboards[1].rect = Rect::new(r1.x1, r1.y1, r1.x0, r1.y0);
        let (files, calls) = run(&flipped, json!({}), kind);
        assert_eq!((files.map(|f| f.len()), calls), (Ok(2), 1), "{kind:?}");
        // No artboard to write.
        let mut none = doc.clone();
        none.artboards.clear();
        let (files, calls) = run(&none, json!({}), kind);
        let e = files.err().unwrap_or_default();
        assert!(e.contains("the document has no artboard"), "{kind:?}: {e}");
        assert_eq!(calls, 0, "{kind:?}");
    }
    // Through the command, the refusal reads as it did.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[1].rect = Rect::new(0.0, 0.0, 0.0, 100.0);
    let e = s.execute("document.export", &json!({"format": "emf", "useArtboards": true})).unwrap_err().to_string();
    assert!(e.contains("the export region is empty"), "{e}");
}

/// Two placed images whose pixel data can't be decoded are left out of an EMF or WMF, and
/// `warnings` holds the note raster exports give, once, without naming either image's key.
#[test]
fn images_that_cant_be_decoded_give_the_raster_note_once() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(200.0, 100.0, 1);
    crate::tests_menucmds::place_undecodable_png(&mut s);
    crate::tests_menucmds::place_undecodable_png_sized(&mut s, 32, 16);
    let keys: Vec<String> = s.doc().unwrap().doc.images.keys().cloned().collect();
    assert_eq!(keys.len(), 2);
    for format in ["emf", "wmf"] {
        let r = s.execute("document.export", &json!({"format": format})).unwrap();
        let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert_eq!(w.iter().filter(|w| **w == NOTE).count(), 1, "{format}: {w:?}");
        assert!(!w.iter().any(|w| keys.iter().any(|k| w.contains(k.as_str()))), "{format}: {w:?}");
    }
}

/// Raster effects are images in an EMF, WMF or PICT, made for every artboard. One that lacks a
/// damaged image gives the note raster exports give, once, also beside another damaged image, and
/// only in a picture that shows it.
#[test]
fn metafiles_note_an_image_missing_from_a_raster_effect() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(100.0, 100.0, 2);
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 28, 14);
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    super::tests_pdf::image_in_effect(&mut s, cut, (boards[1].x0 + 20.0, boards[1].y0 + 20.0), &blur);
    let notes = |s: &mut Session, format: &str, pick: &Value| {
        let mut p = pick.clone();
        p["format"] = json!(format);
        let r = s.execute("document.export", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        r["warnings"].as_array().unwrap().iter().filter(|w| *w == NOTE).count()
    };
    for format in ["emf", "wmf", "pict"] {
        for (pick, count) in [(json!({"artboard": 0}), 0), (json!({"artboard": 1}), 1), (json!({"useArtboards": true}), 1)] {
            assert_eq!(notes(&mut s, format, &pick), count, "{format} {pick}");
        }
    }
    // The writer misses this one itself.
    let plain = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 36, 9);
    let at = s.doc().unwrap().doc.node(plain).and_then(|n| n.geometric_bounds()).unwrap();
    let (dx, dy) = (boards[1].x0 + 55.0 - at.x0, boards[1].y0 + 70.0 - at.y0);
    s.execute("object.move", &json!({"ids": [plain.0], "dx": dx, "dy": dy})).unwrap();
    for format in ["emf", "wmf", "pict"] {
        assert_eq!(notes(&mut s, format, &json!({"artboard": 1})), 1, "{format} with a second damaged image");
    }
}

#[test]
fn metafiles_open_and_place() {
    let mut s = two_boards();
    let emf = b64(&s.execute("document.export", &json!({"format": "emf"})).unwrap());
    let wmf = b64(&s.execute("document.export", &json!({"format": "wmf"})).unwrap());
    for (name, bytes) in [("pic.emf", &emf), ("pic.wmf", &wmf)] {
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        assert_eq!(r["format"], &name[4..]);
        assert_eq!(r["warnings"], json!([]));
        let st = s.doc().unwrap();
        let ab = st.doc.artboards[0].rect;
        assert!((ab.width() - 100.0).abs() < 0.05 && (ab.height() - 100.0).abs() < 0.05, "{ab:?}");
        let fill = st.doc.layers[0].children().unwrap().iter().find(|n| matches!(n.kind, NodeKind::Path { .. })).unwrap().clone();
        let b = fill.geometric_bounds().unwrap();
        assert!((b.x0 - 10.0).abs() < 0.05 && (b.width() - 30.0).abs() < 0.05, "{b:?}");
        // Save can't write the file back: the document has no path.
        assert!(s.doc().unwrap().path.is_none());
    }
    // Placed: one group clipped to the picture's frame, named after the file.
    let mut s = session(300.0, 300.0, 1);
    let r = s.execute("file.place", &json!({"name": "pic.emf", "dataBase64": vectorcraft_format::base64_encode(&emf), "at": [150, 150]})).unwrap();
    assert_eq!(r["format"], "emf");
    assert!((r["width"].as_f64().unwrap() - 100.0).abs() < 0.05);
    let st = s.doc().unwrap();
    let placed = st.doc.layers[0].children().unwrap().last().unwrap().clone();
    assert_eq!(placed.name.as_deref(), Some("pic.emf"));
    assert!(matches!(placed.kind, NodeKind::Group { clip: true, .. }));
    let ext = crate::cmd::fileio::PLACE_EXTS;
    assert!(ext.contains(&"emf") && ext.contains(&"wmf") && OPEN_EXTS.contains(&"emf") && OPEN_EXTS.contains(&"wmf"));
}

#[test]
fn formats_list_emf_and_wmf() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    for k in ["readable", "writable"] {
        let ids: Vec<&str> = r[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(ids.contains(&"emf") && ids.contains(&"wmf"), "{k}: {ids:?}");
    }
    let emf = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "emf").unwrap();
    assert_eq!(emf["mime"], "image/emf");
    assert!(emf["options"]["useArtboards"].is_object());
    assert!(open_filters().any(|(label, ext)| label == "EMF" && ext == ["emf"]));
    assert!(place_filters().any(|(label, ext)| label == "WMF" && ext == ["wmf"]));
    // Export for Screens writes the screen formats only.
    let mut s = two_boards();
    assert!(s.execute("document.exportForScreens", &json!({"formats": [{"format": "emf"}]})).is_err());
}

/// A placeable WMF of 1 × 1 inch: a rectangle filled with a cross hatch.
fn hatched_wmf() -> Vec<u8> {
    let words = |w: &[u16]| w.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    // The placeable header's key, handle, box, units an inch and reserved words, and their sum.
    let head = [0xCDD7, 0x9AC6, 0, 0, 0, 1000, 1000, 1000, 0, 0];
    let mut v = words(&head);
    v.extend(words(&[head.iter().fold(0, |a, w| a ^ w)]));
    let records: [&[u16]; 6] = [
        &[0x020B, 0, 0],               // SetWindowOrg
        &[0x020C, 1000, 1000],         // SetWindowExt
        &[0x02FC, 2, 0x00FF, 0, 4],    // CreateBrushIndirect: a red cross hatch
        &[0x012D, 0],                  // SelectObject
        &[0x041B, 900, 900, 100, 100], // Rectangle (bottom, right, top, left)
        &[0x0000],                     // EOF
    ];
    let size = 9 + records.iter().map(|r| r.len() + 2).sum::<usize>();
    v.extend(words(&[1, 9, 0x0300, size as u16, 0, 1, 7, 0, 0]));
    for r in records {
        v.extend(words(&[r.len() as u16 + 2, 0]));
        v.extend(words(r));
    }
    v
}

/// From the corner of the object `n` holds that a pattern fills to the corner of its first tile.
fn tile_offset(n: &vectorcraft_doc::Node) -> Option<craft_geom::Vec2> {
    let mut found = None;
    n.walk(&mut |n| {
        if let vectorcraft_color::Paint::Pattern { xf, .. } = n.appearance.fill_paint() {
            found = n.geometric_bounds().map(|b| xf.translation() - b.origin().to_vec2());
        }
    });
    found
}

#[test]
fn pasted_hatches_move_with_the_objects_they_fill() {
    let data = vectorcraft_format::base64_encode(&hatched_wmf());
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "pic.wmf", "dataBase64": data})).unwrap();
    let opened = s.doc().unwrap().doc.layers[0].children().unwrap().iter().find_map(|n| tile_offset(n)).unwrap();
    let mut s = session(300.0, 300.0, 1);
    s.execute("clipboard.importEmf", &json!({"dataBase64": data, "center": [150, 150]})).unwrap();
    let check = |s: &Session, at: f64| {
        let doc = &s.doc().unwrap().doc;
        // The topmost object with a pattern: the last one pasted.
        let (n, pasted) = doc.layers[0].children().unwrap().iter().rev().find_map(|n| Some((n, tile_offset(n)?))).unwrap();
        let b = n.geometric_bounds().unwrap();
        assert!((b.center().x - at).abs() < 0.05, "{b:?}");
        assert!((pasted - opened).hypot() < 1e-6, "{pasted:?}, opened with {opened:?}");
    };
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    check(&s, 150.0);
    s.execute("edit.paste", &json!({"center": [201, 103]})).unwrap();
    check(&s, 201.0);
}

#[test]
fn a_pasted_metafile_becomes_objects() {
    let mut src = two_boards();
    let emf = b64(&src.execute("document.export", &json!({"format": "emf"})).unwrap());
    let mut s = session(300.0, 300.0, 1);
    let r = s.execute("clipboard.importEmf", &json!({"dataBase64": vectorcraft_format::base64_encode(&emf), "center": [150, 150]})).unwrap();
    assert_eq!(r["count"], 1);
    s.execute("edit.paste", &json!({"center": [150, 150]})).unwrap();
    let pasted = s.doc().unwrap().doc.layers[0].children().unwrap().clone();
    assert_eq!(pasted.len(), 1);
    let b = pasted[0].geometric_bounds().unwrap();
    assert!((b.center().x - 150.0).abs() < 0.05 && (b.width() - 30.0).abs() < 0.05, "{b:?}");
    assert!(s.execute("clipboard.importEmf", &json!({"dataBase64": vectorcraft_format::base64_encode(b"%PDF-1.7")})).is_err());
}
