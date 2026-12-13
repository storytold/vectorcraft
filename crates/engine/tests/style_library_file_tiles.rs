//! `.vcstyles` libraries cannot carry the files their pattern tiles show.

use std::path::Path;

use serde_json::json;
use vectorcraft_engine::{EngineError, Session};
use vectorcraft_testkit::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn session(size: u32) -> Result<Session, EngineError> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": size, "height": size}))?;
    Ok(s)
}

#[test]
fn saving_a_library_refuses_to_drop_an_embedded_image_tile() -> TestResult {
    let files = TempDir::new("style-library-image-tile");
    let image = files.join("tile.png");
    let mut source = session(12)?;
    source.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 12, "height": 12}))?;
    source.execute("document.export", &json!({"format": "png", "path": image}))?;
    assert_library_save_refuses_file_tile(&image, false, &files.join("export.vcstyles"))
}

#[test]
fn saving_a_library_refuses_to_drop_a_placed_document_tile() -> TestResult {
    let files = TempDir::new("style-library-document-tile");
    let document = files.join("tile.vectorcraft");
    let mut source = session(12)?;
    source.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 12, "height": 12}))?;
    source.execute("document.save", &json!({"path": document}))?;
    assert_library_save_refuses_file_tile(&document, true, &files.join("export.vcstyles"))
}

fn assert_library_save_refuses_file_tile(source: &Path, link: bool, path: &Path) -> TestResult {
    let mut s = session(120)?;
    let art = s.execute("file.place", &json!({"path": source, "link": link}))?["ids"][0].as_u64().ok_or("missing placed art id")?;
    s.execute("object.pattern.make", &json!({"name": "File Tile", "ids": [art], "edit": false}))?;
    let shape = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40}))?["id"].as_u64().ok_or("missing shape id")?;
    s.execute("paint.setFill", &json!({"ids": [shape], "swatch": "File Tile"}))?;
    s.execute("graphicStyle.new", &json!({"name": "File Pattern", "id": shape}))?;

    std::fs::write(path, "existing file")?;
    let error = match s.execute("graphicStyle.saveLibrary", &json!({"path": path})) {
        Err(error) => error.to_string(),
        Ok(saved) => return Err(format!("saving would drop the file the pattern tile shows: {saved}").into()),
    };
    assert!(error.contains("File Pattern") && error.contains("File Tile"), "{error}");
    assert_eq!(std::fs::read_to_string(path)?, "existing file");

    let subset = s.execute("graphicStyle.saveLibrary", &json!({"names": ["Sunshine"]}))?;
    assert_eq!(subset["count"], 1, "an unrelated style can still be saved");
    Ok(())
}
