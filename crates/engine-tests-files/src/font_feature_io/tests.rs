#[test]
fn document_feature_file_commands_exchange_a_draft_and_save_the_file() {
    use serde_json::json;
    let mut doc = vectorcraft_doc::Document::new(300., 300.);
    doc.artboards[0].name = "A".into();
    let mut board = doc.artboards[0].clone();
    board.id = doc.next_artboard_id();
    board.name = "V".into();
    board.rect = craft_geom::Rect::new(350., 0., 650., 300.);
    doc.artboards.push(board);
    let mut session = crate::Session::new();
    session.add_document(doc, None);
    let revision = session.active().unwrap().revision;
    let result = session
        .execute(
            "document.importFontFeatures",
            &json!({
                "source": "\u{feff}feature kern { pos A V -80; } kern;",
                "features": {"stylisticSets": {"1": "A=V"}}, "pairs": "AV -20"
            }),
        )
        .unwrap();
    assert_eq!(result["pairs"], "AV -80");
    assert_eq!(result["features"]["stylisticSets"]["1"], "A=V");
    assert_eq!(session.active().unwrap().revision, revision);
    assert!(!session.active().unwrap().doc.unknown.contains_key(crate::font_export::KEY));

    let draft = json!({"features": result["features"], "pairs": result["pairs"]});
    let exported = session.execute("document.exportFontFeatures", &draft).unwrap();
    let source = exported["source"].as_str().unwrap();
    assert_eq!(exported["bytes"], source.len());
    let imported = session.execute("document.importFontFeatures", &json!({"source": source})).unwrap();
    assert_eq!(imported, result);

    let folder = vectorcraft_testkit::TempDir::new("feature-exchange");
    let path = folder.join("features.fea");
    let mut file_params = draft.clone();
    file_params["path"] = json!(path);
    let saved = session.execute("document.exportFontFeatures", &file_params).unwrap();
    assert_eq!(saved["bytes"], source.len());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    assert_eq!(session.execute("document.importFontFeatures", &json!({"path": path})).unwrap(), result);

    let invalid = session.execute("document.importFontFeatures", &json!({"source": "feature kern { pos A B -80; } kern;"})).unwrap_err();
    assert!(invalid.to_string().contains("not mapped"));
    assert_eq!(session.active().unwrap().revision, revision);
}
