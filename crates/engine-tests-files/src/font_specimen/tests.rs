use super::*;
use craft_geom::shapes;

fn glyph_document() -> Result<Document, String> {
    let mut doc = Document::new(600., 1000.);
    doc.artboards[0].name = "A".into();
    let layer = doc.layers[0].id;
    let node = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(50., 200., 500., 800.)), Appearance::default_art());
    doc.insert(Some(layer), 0, node).map_err(|e| e.to_string())?;
    Ok(doc)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn font_exports_only_record_successful_file_writes() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.add_document(glyph_document()?, None);
    let dir = vectorcraft_testkit::TempDir::new("font-export-journal");
    for (id, name, mut params) in [
        ("document.exportFont", "proof.ttf", json!({"family":"Proof","format":"ttf"})),
        (COMMAND, "proof.pdf", json!({"family":"Proof","sizes":[12]})),
    ] {
        let start = session.journal.len();
        let inline = session.execute(id, &params).map_err(|e| e.to_string())?;
        assert!(inline["dataBase64"].is_string(), "{id} returns the bytes");
        assert!(session.journal_for_action(start).is_empty(), "{id} records no step for bytes");

        params["path"] = json!("");
        assert!(session.execute(id, &params).is_err(), "{id} refuses an empty path");
        assert!(session.journal_for_action(start).is_empty(), "{id} records no step for a refused request");

        params["path"] = json!(dir.join("missing-folder").join(name));
        assert!(session.execute(id, &params).is_err(), "{id} cannot write to a missing folder");
        assert!(session.journal_for_action(start).is_empty(), "{id} records no step for a failed write");

        let path = dir.join(name);
        params["path"] = json!(path);
        session.execute(id, &params).map_err(|e| e.to_string())?;
        assert!(path.is_file(), "{id} writes the requested file");
        assert_eq!(session.journal_for_action(start), [(id.to_owned(), params)], "{id} records the successful write with its path");
    }
    Ok(())
}

#[test]
fn pathless_font_exports_read_the_dialog_preview() -> Result<(), String> {
    let mut doc = glyph_document()?;
    doc.artboards[0].name = "Unmapped".into();
    let mut session = crate::Session::new();
    session.add_document(doc, None);
    session.begin_interaction("Rename Artboard").map_err(|e| e.to_string())?;
    session.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
    session.preview("artboard.rename", &json!({"index":0,"name":"A"})).map_err(|e| e.to_string())?;
    for (id, params) in [("document.exportFont", json!({"family":"Proof","format":"ttf"})), (COMMAND, json!({"family":"Proof","sizes":[12]}))] {
        let glyphs = session.execute(id, &params).map(|result| result["glyphs"].as_u64()).map_err(|e| e.to_string());
        assert_eq!(glyphs, Ok(Some(1)), "{id} exports the mapped glyph in the preview");
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn font_file_exports_survive_canceling_a_dialog_preview() -> Result<(), String> {
    let mut doc = glyph_document()?;
    let rect = doc.default_new_artboard_rect();
    doc.artboards.push(vectorcraft_doc::Artboard { id: 2, name: "B".into(), rect, ..doc.artboards[0].clone() });
    let layer = doc.layers[0].id;
    let glyph = shapes::rectangle(Rect::new(rect.x0 + 50., 200., rect.x0 + 500., 800.));
    let node = Node::path(doc.alloc_id(), glyph, Appearance::default_art());
    doc.insert(Some(layer), 1, node).map_err(|e| e.to_string())?;

    let mut session = crate::Session::new();
    session.add_document(doc, None);
    let dir = vectorcraft_testkit::TempDir::new("font-export-preview");
    for (id, name, params) in [
        ("document.exportFont", "proof.ttf", json!({"family":"Proof","format":"ttf"})),
        (COMMAND, "proof.pdf", json!({"family":"Proof","sizes":[12]})),
    ] {
        let start = session.journal.len();
        session.begin_interaction("Rename Artboard").map_err(|e| e.to_string())?;
        session.doc_mut().unwrap().interaction.as_mut().unwrap().dialog = true;
        session.preview("artboard.rename", &json!({"index":1,"name":"Unmapped"})).map_err(|e| e.to_string())?;

        let path = dir.join(name);
        let mut file_params = params.clone();
        file_params["path"] = json!(path);
        let written = session.execute(id, &file_params).map_err(|e| e.to_string())?;
        let inline = session.execute(id, &params).map_err(|e| e.to_string())?;
        assert!(inline["dataBase64"].is_string(), "{id} returns the preview bytes");
        assert_eq!(inline["glyphs"].as_u64(), Some(1), "{id} reads the preview without a path");

        session.cancel_interaction().map_err(|e| e.to_string())?;
        assert!(path.is_file(), "{id} writes the requested file");
        assert_eq!(session.journal_for_action(start), [(id.to_owned(), file_params)], "{id} keeps the file step after canceling the preview");
        assert_eq!(written["glyphs"].as_u64(), Some(2), "{id} writes the base drawing");
    }
    Ok(())
}

#[test]
fn export_font_specimen_writes_a_pdf_from_the_artboards() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.add_document(glyph_document()?, None);
    let params = json!({"family":"Proof","sizes":[36, 12]});
    let result = session.execute(COMMAND, &params).map_err(|e| e.to_string())?;
    assert_eq!((result["format"].as_str(), result["pages"].as_u64(), result["glyphs"].as_u64()), (Some("pdf"), Some(1), Some(1)));
    assert_eq!(result["sizes"], json!([36., 12.]));
    assert_eq!(result.get("comparisonSize"), Some(&Value::Null));
    let data = result["dataBase64"].as_str().ok_or("no PDF data")?;
    let bytes = vectorcraft_format::base64_decode(data).ok_or("the PDF data is not base64")?;
    assert!(bytes.starts_with(b"%PDF-"), "the specimen is a PDF");
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/FontFile") && !text.contains("/ToUnicode"), "the title, captions and labels are outlines, not text in an embedded font");
    let token = cancel::CancelToken::new();
    token.cancel();
    let result = cancel::scope(&token, None, || session.execute(COMMAND, &params));
    assert!(matches!(result, Err(crate::EngineError::Cancelled)), "{result:?}");
    for bad_sizes in [json!([]), json!([12, 12]), json!([3]), json!([300]), json!(["12"])] {
        let error = session.execute(COMMAND, &json!({"family":"Proof","sizes":bad_sizes})).err().ok_or("bad sizes were accepted")?.to_string();
        assert!(error.contains("point sizes"), "{bad_sizes}: {error}");
    }
    assert!(session.execute(COMMAND, &json!({"family":"Proof","format":"pdf"})).is_err(), "an unknown option is refused");
    assert!(session.execute(COMMAND, &json!({})).is_err(), "a family is required when none is saved");
    Ok(())
}

#[test]
fn export_font_specimen_reports_the_axis_comparison_size() -> Result<(), String> {
    let mut doc = Document::new(600., 1000.);
    doc.artboards[0].name = "A".into();
    doc.artboards.push(vectorcraft_doc::Artboard { id: 2, name: "B".into(), rect: doc.default_new_artboard_rect(), ..doc.artboards[0].clone() });
    let layer = doc.layers[0].id;
    for (index, width) in [300., 400.].into_iter().enumerate() {
        let x = doc.artboards[index].rect.x0;
        let glyph = shapes::rectangle(Rect::new(x + 50., 200., x + 50. + width, 800.));
        let node = Node::path(doc.alloc_id(), glyph, Appearance::default_art());
        doc.insert(Some(layer), index, node).map_err(|e| e.to_string())?;
    }
    let mut session = crate::Session::new();
    session.add_document(doc, None);
    for (sizes, comparison_size) in [(&[36., 12., 24.][..], 24.), (&[48., 36.][..], 36.)] {
        let params = json!({"family":"Proof","sample":"A","features":{"weightMasters":"A=B"},"sizes":sizes});
        let result = session.execute(COMMAND, &params).map_err(|e| e.to_string())?;
        assert_eq!(result["sizes"], json!(sizes));
        assert_eq!(result["comparisonSize"], json!(comparison_size));
    }
    Ok(())
}

/// The specimen refuses to replace the drawing's own file and the file a saved drawing was read from.
#[test]
fn export_font_specimen_refuses_both_files_of_an_open_drawing() -> Result<(), String> {
    let mut session = crate::Session::new();
    session.add_document(Document::new(600., 1000.), None);
    let folder = std::env::temp_dir().join("vectorcraft-font-specimen-save-as");
    let saved = folder.join("saved.pdf").to_string_lossy().into_owned();
    let source = folder.join("source.pdf").to_string_lossy().into_owned();
    let state = session.active_mut().ok_or("missing drawing")?;
    state.path = Some(saved.clone());
    state.links_from = Some(source.clone());
    for path in [saved, source] {
        let error = session.execute(COMMAND, &json!({"family":"Proof","path":path})).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(error.contains("Choose a specimen destination other than an open drawing."), "{path}: {error}");
    }
    Ok(())
}
