fn place_glyph_in_copy(doc: &Document) -> Result<Artboard, String> {
    let mut session = vectorcraft_engine::Session::new();
    session.add_document(doc.clone(), None);
    session.execute("document.addGlyphArtboard", &serde_json::json!({"character": "B"})).map_err(|error| error.to_string())?;
    Ok(session.doc().map_err(|error| error.to_string())?.doc.artboards[doc.artboards.len()].clone())
}
