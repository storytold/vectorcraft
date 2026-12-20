use super::*;

fn mapped() -> BTreeSet<char> {
    "ABCVToaﬁfiÅÄᴀ😀,=कख".chars().collect()
}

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

#[test]
fn supported_layout_rules_round_trip_using_exported_glyph_names() {
    let features = Features {
        ligatures: "fi=ﬁ".into(),
        alternates: "A=ÅÄ".into(),
        small_caps: "a=ᴀ".into(),
        stylistic_sets: [(1, "B=C".into()), (20, "C=😀".into())].into(),
        contextual: "ABA=C".into(),
        ..Default::default()
    };
    let pairs = "AV -60, To -30";
    let file = export(&features, pairs, &mapped()).unwrap();
    assert!(file.contains("\\uniFB01"));
    assert!(file.contains("\\u1F600"));
    assert!(file.contains("feature ss20"));
    assert!(file.contains("rsub"));
    let restored = import(&file, &Features::default(), "", &mapped()).unwrap();
    assert_eq!(restored.features, features);
    assert_eq!(restored.pairs, pairs);
}

#[test]
fn a_supported_compact_feature_field_keeps_its_full_rule_budget() {
    let mut mapped: BTreeSet<char> = (0..600).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect();
    mapped.insert('A');
    let small_caps = (0..600).map(|i| format!("{}=A", char::from_u32(0x4e00 + i).unwrap())).collect::<Vec<_>>().join(",");
    assert_eq!(small_caps.len(), 3599);
    let features = Features { small_caps, ..Default::default() };
    let file = export(&features, "", &mapped).unwrap();
    let restored = import(&file, &Features::default(), "", &mapped).unwrap();
    assert_eq!(restored.features, features);
}

#[test]
fn import_replaces_named_fields_and_keeps_other_font_settings() {
    let original = Features {
        ligatures: "fi=ﬁ".into(),
        alternates: "A=Å".into(),
        stylistic_sets: [(1, "B=C".into()), (2, "C=B".into())].into(),
        fractions: "1/2=½".into(),
        preview_alternate: 2,
        ..Default::default()
    };
    let source = "feature kern { pos A V -80; } kern; feature ss01 {} ss01; feature salt { sub A from [uni00C4 uni00C5]; } salt;";
    let imported = import(source, &original, "AV -20", &mapped()).unwrap();
    let mut expected = original.clone();
    expected.alternates = "A=ÄÅ".into();
    expected.stylistic_sets.remove(&1);
    assert_eq!(imported.features, expected);
    assert_eq!(imported.pairs, "AV -80");
}

#[test]
fn unsupported_or_unmapped_rules_report_errors_without_changing_settings() {
    let original = Features { ligatures: "fi=ﬁ".into(), ..Default::default() };
    for (source, message) in [
        ("feature kern { pos A missing -60; } kern;", "not mapped"),
        ("feature smcp { sub A by B; sub A by C; } smcp;", "Duplicate"),
        ("feature ss01 {} ss01; feature ss01 {} ss01;", "one ss01 feature block"),
        ("feature liga { sub A by B; } liga;", "2 to 32"),
        ("feature liga { sub uni0915 uni0916 by A; } liga;", "Required-script"),
        ("feature salt { sub A from [B B]; } salt;", "distinct"),
        ("feature smcp { sub uni002C by A; } smcp;", "cannot be represented"),
        ("feature frac { sub A B by C; } frac;", "not supported"),
        ("feature aalt { sub A by B; } aalt;", "not supported"),
    ] {
        let error = match import(source, &original, "AV -20", &mapped()) {
            Ok(_) => panic!("unexpectedly imported {source}"),
            Err(error) => error,
        };
        assert!(error.contains(message), "{source}: {error}");
        assert_eq!(original.ligatures, "fi=ﬁ");
    }
}

#[test]
fn import_rejects_rules_that_exceed_the_project_field_limit() {
    let mut mapped = mapped();
    let mut source = String::from("feature smcp {\n");
    for ch in '\u{4e00}'..='\u{50ff}' {
        mapped.insert(ch);
        source.push_str(&format!("sub {} by A;\n", production_name(ch)));
    }
    source.push_str("} smcp;");
    let error = match import(&source, &Features::default(), "", &mapped) {
        Ok(_) => panic!("oversized field imported"),
        Err(error) => error,
    };
    assert!(error.contains("4,096"), "{error}");
}

#[test]
fn export_refuses_layout_settings_the_file_cannot_preserve() {
    for features in [
        Features { fractions: "1/2=½".into(), ..Default::default() },
        Features { base_anchors: "A=top".into(), ..Default::default() },
        Features { mark_anchors: "A=top".into(), ..Default::default() },
        Features { ligature_carets: "ﬁ=100".into(), ..Default::default() },
    ] {
        assert!(export(&features, "", &mapped()).unwrap_err().contains("does not yet support"));
    }
    let invalid = Features { small_caps: "A=B, A=C".into(), ..Default::default() };
    assert!(export(&invalid, "", &mapped()).unwrap_err().contains("Duplicate"));
    assert!(export(&Features::default(), "AV -20, AV -30", &mapped()).unwrap_err().contains("Duplicate"));
}
