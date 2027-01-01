use super::*;

fn mapped() -> BTreeSet<char> {
    "ABCVToaﬁfiÅÄᴀ😀,=कख".chars().collect()
}

fn classes() -> crate::kerning::KerningClasses {
    let mut classes = crate::kerning::KerningClasses::default();
    classes.add_class(true, "A", "AÅ").unwrap();
    classes
}

#[test]
fn a_kerning_block_takes_the_place_of_the_kerning_classes() {
    let current = Features { kerning_classes: classes(), ..Default::default() };
    let kerned = import("feature kern { pos A V -80; } kern;", &current, "", &mapped()).unwrap();
    assert!(kerned.features.kerning_classes.is_empty());
    let other = import("feature smcp { sub a by uni1D00; } smcp;", &current, "", &mapped()).unwrap();
    assert_eq!(other.features.kerning_classes, current.kerning_classes);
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
fn vertical_forms_travel_with_vertical_writing() {
    let imported = import("feature vert { sub A by B; } vert;", &Features::default(), "", &mapped()).unwrap().features;
    assert!(imported.vertical_writing.enabled, "the font writes the rules only with vertical metrics");
    assert_eq!(imported.vertical_writing.substitutes, "A=B");
    let file = export(&imported, "", &mapped()).unwrap();
    assert!(file.contains("feature vert"));
    assert_eq!(import(&file, &Features::default(), "", &mapped()).unwrap().features, imported);

    let mut off = imported.clone();
    off.vertical_writing.enabled = false;
    assert!(!export(&off, "", &mapped()).unwrap().contains("vert"), "a font without vertical writing has no vertical forms");
    let cleared = import("feature vert {} vert;", &imported, "", &mapped()).unwrap().features.vertical_writing;
    assert!(cleared.enabled && cleared.substitutes.is_empty());
    assert!(import("feature vert { sub A by A; } vert;", &imported, "", &mapped()).is_err());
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

/// The place of a rule that cannot be imported, or of text that is no feature code, is on the error's second line, so
/// the first line is the same message for every place.
#[test]
fn an_import_error_names_its_place_on_the_second_line() -> Result<(), String> {
    let error_of = |source: &str| match import(source, &Features::default(), "", &mapped()) {
        Ok(_) => Err(format!("unexpectedly imported {source}")),
        Err(error) => error.split_once('\n').map(|(error, place)| (error.to_owned(), place.to_owned())).ok_or(error),
    };
    for [first, moved] in [
        ["feature kern { pos A missing -60; } kern;", "\n\nfeature kern { pos A missing -60; } kern;"],
        ["feature kern { nonsense; } kern;", "\n\nfeature kern { nonsense; } kern;"],
    ] {
        let ((error, place), (moved_error, moved_place)) = (error_of(first)?, error_of(moved)?);
        assert_eq!(error, moved_error);
        assert!(place.starts_with("1:") && moved_place.starts_with("3:"), "{place}, {moved_place}");
    }
    Ok(())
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
        Features { kerning_classes: classes(), ..Default::default() },
    ] {
        assert!(export(&features, "", &mapped()).unwrap_err().contains("does not yet support"));
    }
    let invalid = Features { small_caps: "A=B, A=C".into(), ..Default::default() };
    assert!(export(&invalid, "", &mapped()).unwrap_err().contains("Duplicate"));
    assert!(export(&Features::default(), "AV -20, AV -30", &mapped()).unwrap_err().contains("Duplicate"));
}

#[test]
fn export_refuses_right_to_left_kerning_pairs() -> Result<(), String> {
    let features = Features::default();
    let mapped = "אב.!AV".chars().collect();
    for pairs in ["אב -80", "א. -20", ".! -30"] {
        let error = export(&features, pairs, &mapped).unwrap_err();
        assert!(error.contains("kerning pairs in text from right to left"), "{error}");
    }
    let file = export(&features, "AV -20", &mapped)?;
    assert_eq!(import(&file, &features, "", &mapped)?.pairs, "AV -20");

    let mapped = ".!AV".chars().collect();
    let pairs = ".! -30, AV -20";
    let file = export(&features, pairs, &mapped)?;
    assert_eq!(import(&file, &features, "", &mapped)?.pairs, pairs);
    Ok(())
}
