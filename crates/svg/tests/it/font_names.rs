//! The names type is written with: a face that the weight, slant and width don't lead to in its
//! family (Skinny beside Bulky, both weight 400) goes by its own names before the family's, in SVG,
//! in CSS and in embedded fonts' rules, and SVG import reads those names back to the face.

use craft_geom::Point;
use craft_svg::tree::usvg::roxmltree;
use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
use vectorcraft_svg::{CssOptions, ExportOptions, Profile, Styling, css_rules, export_full, import};
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{FamilyStyle, family_style, family_style_version, localized_font, named_copy};

/// Adds the faces of `family` in `faces` to the fonts.
fn install(family: &str, faces: &[FamilyStyle<'_>]) {
    for face in faces {
        FontDb::global().add_font(family_style(family, *face).unwrap());
    }
}

/// A document with a text in each of `styles` of `family`.
fn doc(family: &str, styles: &[&str]) -> (Document, Vec<vectorcraft_doc::NodeId>) {
    let mut d = Document::new(300.0, 300.0);
    let mut ids = vec![];
    for (i, style) in styles.iter().enumerate() {
        let st = CharStyle { font_family: family.into(), font_style: (*style).into(), size: 24.0, ..CharStyle::default() };
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(10.0, 50.0 * (i + 1) as f64), "Name", st))));
        ids.push(n.id);
        let l = d.layers[0].id;
        d.insert(Some(l), i, n).unwrap();
    }
    (d, ids)
}

/// The `font-family` and `font-style` of the CSS of type in `style` of `family`, and the warnings.
fn css(family: &str, style: &str) -> (String, Option<String>, Vec<String>) {
    let (d, ids) = doc(family, &[style]);
    let sheet = css_rules(&d, &ids, &CssOptions::default());
    let prop = |name: &str| sheet.rules[0].props.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone());
    (prop("font-family").unwrap(), prop("font-style"), sheet.warnings.clone())
}

/// The family and style of each type object `svg` opens with, sorted.
fn read_back(svg: &str) -> Vec<(String, String)> {
    let mut found = vec![];
    import(svg).unwrap().walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let st = &t.runs[0].style;
            found.push((st.font_family.clone(), st.font_style.clone()));
        }
    });
    found.sort();
    found
}

/// The families of the `@font-face` rules in `svg`, sorted.
fn embedded_families(svg: &str) -> Vec<String> {
    let svg = svg.replace("&quot;", "\"");
    let mut families: Vec<String> = svg.split("@font-face{font-family:").skip(1).map(|r| r.split(';').next().unwrap().to_string()).collect();
    families.sort();
    families
}

/// Each style of a family whose styles have no word in CSS is written under its own legacy family
/// name, an upright and a slanted face that share one told apart by `font-style`, and each reads
/// back to its own family and style.
#[test]
fn styles_css_has_no_word_for_go_by_their_own_names() {
    const FAMILY: &str = "Namtest Display";
    let (bulky, skinny) = ("Namtest Display Bulky", "Namtest Display Skinny");
    let face = |style, legacy, postscript, italic| FamilyStyle { style, legacy, postscript, weight: 400, italic };
    install(
        FAMILY,
        &[
            face("Bulky", (bulky, "Regular"), "NamtestDisplay-Bulky", false),
            face("Bulky Slant", (bulky, "Italic"), "NamtestDisplay-BulkySlant", true),
            face("Skinny", (skinny, "Regular"), "NamtestDisplay-Skinny", false),
            face("Skinny Slant", (skinny, "Italic"), "NamtestDisplay-SkinnySlant", true),
        ],
    );
    let written = |style| css(FAMILY, style);
    let names = |legacy: &str, postscript: &str| format!("'{legacy}', {postscript}, '{FAMILY}', sans-serif");
    let italic = Some("italic".to_string());
    assert_eq!(written("Bulky"), (names(bulky, "NamtestDisplay-Bulky"), None, vec![]));
    assert_eq!(written("Bulky Slant"), (names(bulky, "NamtestDisplay-BulkySlant"), italic.clone(), vec![]));
    assert_eq!(written("Skinny"), (names(skinny, "NamtestDisplay-Skinny"), None, vec![]));
    assert_eq!(written("Skinny Slant"), (names(skinny, "NamtestDisplay-SkinnySlant"), italic, vec![]));

    let styles = ["Bulky", "Bulky Slant", "Skinny", "Skinny Slant"];
    let o = export_full(&doc(FAMILY, &styles).0, &ExportOptions::default(), None);
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);
    assert_eq!(read_back(&o.svg), styles.map(|s| (FAMILY.to_string(), s.to_string())), "{}", o.svg);

    // Embedded, each face has a rule under the first name its type lists.
    let o = export_full(&doc(FAMILY, &["Bulky", "Skinny"]).0, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    assert_eq!(embedded_families(&o.svg), [format!("\"{bulky}\""), format!("\"{skinny}\"")], "{}", o.svg);
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);
}

/// Quoted legacy names with commas, apostrophes and backslashes identify their own faces.
#[test]
fn quoted_legacy_names_round_trip() {
    const FAMILY: &str = "Quotetest Sans";
    install(
        FAMILY,
        &[
            FamilyStyle { style: "Bulky", legacy: ("Quotetest, Bulky's", "Regular"), postscript: "QuotetestSans-Bulky", weight: 400, italic: false },
            FamilyStyle {
                style: "Skinny",
                legacy: ("Quotetest, Skinny's\\Face", "Regular"),
                postscript: "QuotetestSans-Skinny",
                weight: 400,
                italic: false,
            },
        ],
    );
    assert!(css(FAMILY, "Bulky").0.starts_with(r"'Quotetest, Bulky\'s',"));
    assert!(css(FAMILY, "Skinny").0.starts_with(r"'Quotetest, Skinny\'s\\Face',"));
    let styles = ["Bulky", "Skinny"];
    let o = export_full(&doc(FAMILY, &styles).0, &ExportOptions::default(), None);
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);
    assert_eq!(read_back(&o.svg), styles.map(|s| (FAMILY.to_string(), s.to_string())), "{}", o.svg);
}

/// Type whose face isn't installed opens in the family and style it had, whatever the face's own
/// names look like, with its family installed or not, in each way styles are written. A run the
/// family's name alone gives, after one with names of its own, keeps its style.
#[test]
fn a_missing_face_keeps_the_family_and_style_it_was_exported_with() {
    let face = |style, legacy, postscript, weight| FamilyStyle { style, legacy: (legacy, "Regular"), postscript, weight, italic: false };
    install(
        "Heretest Sans",
        &[
            face("Bulky Cut", "Heretest, Bulky's", "HeretestSans-BulkyCut", 400),
            face("Skinny", "Heretest, Skinny's\\Face", "HeretestSans-Skinny", 400),
            face("Black", "Heretest Sans Black", "HeretestSans-Black", 900),
        ],
    );
    install("Parttest Sans", &[face("Bulky Cut", "Parttest, Bulky's", "ParttestSans-BulkyCut", 400)]);
    let styles = ["Skinny", "Bulky Cut", "Black"];
    let (mut d, ids) = doc("Heretest Sans", &styles[..1]);
    let NodeKind::Text(t) = &mut d.node_mut(ids[0]).unwrap().kind else { panic!("text") };
    for style in &styles[1..] {
        let mut run = t.runs[0].clone();
        run.style.font_style = (*style).into();
        t.runs.push(run);
    }
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        let svg = export_full(&d, &ExportOptions { styling, ..Default::default() }, None).svg;
        for start in ["Heretest", "Parttest", "Gonetest"] {
            // The same file, from a machine with other fonts.
            let svg = svg.replace("Heretest", start);
            let mut found = vec![];
            import(&svg).unwrap().walk(|n| {
                if let NodeKind::Text(t) = &n.kind {
                    found.extend(t.runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_style.clone())));
                }
            });
            assert_eq!(found, styles.map(|s| (format!("{start} Sans"), s.to_string())), "{svg}");
        }
    }
}

#[test]
fn missing_runs_with_shared_face_names_keep_their_styles() {
    const FAMILY: &str = "Runsharetest Sans";
    const LEGACY: &str = "Runsharetest Sans Cut";
    let face = |style, legacy, postscript, weight| FamilyStyle { style, legacy, postscript, weight, italic: false };
    install(
        FAMILY,
        &[
            face("Regular", (LEGACY, "Regular"), "RunsharetestSans-Cut", 400),
            face("Bold", (LEGACY, "Bold"), "RunsharetestSans-Cut", 700),
            face("Alternate Regular", ("Runsharetest Sans Alternate", "Regular"), "RunsharetestSans-Alternate", 400),
            face("Alternate Bold", ("Runsharetest Sans Alternate", "Bold"), "RunsharetestSans-AlternateBold", 700),
        ],
    );
    // Each rival ties in CSS matching, and the shared PostScript name is omitted.
    let names = format!("'{LEGACY}', '{FAMILY}', sans-serif");
    for style in ["Regular", "Bold"] {
        assert_eq!(css(FAMILY, style).0, names);
    }
    let (mut d, ids) = doc(FAMILY, &["Regular"]);
    let NodeKind::Text(t) = &mut d.node_mut(ids[0]).unwrap().kind else { panic!("text") };
    let mut run = t.runs[0].clone();
    run.style.font_style = "Bold".into();
    t.runs.push(run);
    for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
        let svg = export_full(&d, &ExportOptions { styling, ..Default::default() }, None).svg;
        let xml = roxmltree::Document::parse_with_options(&svg, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }).unwrap();
        for (style, weight) in [("Regular", 400), ("Bold", 700)] {
            let face = format!("\"{LEGACY}\", \"{FAMILY}\", \"{style}\", {weight} normal");
            assert!(xml.descendants().any(|n| n.attribute("data-vc-face") == Some(face.as_str())), "{svg}");
        }
        let svg = svg.replace("Runsharetest", "Missingrunsharetest");
        let mut found = vec![];
        import(&svg).unwrap().walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                found.extend(t.runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_style.clone())));
            }
        });
        assert_eq!(found, ["Regular", "Bold"].map(|s| ("Missingrunsharetest Sans".to_string(), s.to_string())), "{svg}");
    }
}

/// Face metadata applies while the list, weight and slant match and the first name belongs to the family or is missing.
#[test]
fn what_export_says_of_a_face_goes_with_its_list() {
    let face = |style, legacy, postscript| FamilyStyle { style, legacy, postscript, weight: 400, italic: true };
    install("Sharetest Sans", &[face("Skinny Slant", ("Sharetest Sans Skinny", "Italic"), "SharetestSans-SkinnySlant")]);
    install("Sharetest Other", &[face("Slant", ("Sharetest Other", "Italic"), "SharetestOther-Slant")]);
    for (list, said, family, style) in [
        (
            "'Sharetest Sans Skinny', SharetestSans-Skinny, 'Sharetest Sans'",
            "'Sharetest Sans Skinny', 'Sharetest Sans', 'Skinny', 400 normal",
            "Sharetest Sans",
            "Skinny",
        ),
        ("'Sharetest Other', SaidSans-X, 'Said Sans'", "'Sharetest Other', 'Said Sans', 'X', 400 normal", "Sharetest Other", "Regular"),
        ("'Said Names', SaidSans-X, 'Said Sans'", "'Said Names', 'Said Sans'", "Said Names", "Regular"),
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="{list}" data-vc-face="{said}">A</text></svg>"#);
        assert_eq!(read_back(&svg), [(family.to_string(), style.to_string())], "{list}");
    }
    for (list, family, style) in [
        ("'Edited Names', EditedSans-X, 'Edited Sans'", "Edited Sans", "Skinny Cut"),
        ("'Another Font', EditedSans-X, 'Edited Sans'", "Another Font", "Regular"),
        ("'Another Font', serif", "Another Font", "Regular"),
        ("'Edited Sans', serif", "Edited Sans", "Regular"),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="{list}" data-vc-face="'Edited Names', 'Edited Sans', 'Skinny Cut', 400 normal">A</text></svg>"#
        );
        assert_eq!(read_back(&svg), [(family.to_string(), style.to_string())], "{list}");
    }
    let too_long = format!(", 400 normal{}", " ".repeat(4096));
    for (declared, recorded, family, style) in [
        ("", too_long.as_str(), "Edited Names", "Regular"),
        (r#"font-weight="bold" font-style="italic""#, ", 700 italic", "Edited Sans", "Skinny Cut"),
        (r#"style="font-weight:700; font-style:italic""#, ", 700 italic", "Edited Sans", "Skinny Cut"),
        (r#"font-weight="400" font-style="italic""#, ", 700 italic", "Edited Names", "Italic"),
        (r#"font-weight="bold" font-style="normal""#, ", 700 italic", "Edited Names", "Bold"),
        (r#"font-weight="normal" font-style="normal""#, ", 400 normal", "Edited Sans", "Skinny Cut"),
        ("", "", "Edited Names", "Regular"),
        ("", ", 0 normal", "Edited Names", "Regular"),
        ("", ", 400 invalid", "Edited Names", "Regular"),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'Edited Names', EditedSans-X, 'Edited Sans'" data-vc-face="'Edited Names', 'Edited Sans', 'Skinny Cut'{recorded}" {declared}>A</text></svg>"#
        );
        assert_eq!(read_back(&svg), [(family.to_string(), style.to_string())], "{svg}");
    }
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><g style="font-weight:bold; font-style:italic"><text x="1" y="20" font-family="'Edited Names', EditedSans-X, 'Edited Sans'" data-vc-face="'Edited Names', 'Edited Sans', 'Skinny Cut', 700 italic">A<tspan font-weight="normal">B</tspan></text></g></svg>"#;
    let mut found = vec![];
    import(svg).unwrap().walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found.extend(t.runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_style.clone())));
        }
    });
    assert_eq!(found, [("Edited Sans", "Skinny Cut"), ("Edited Names", "Italic")].map(|(f, s)| (f.to_string(), s.to_string())));
}

/// A legacy family name that CSS reads as a word of its own is quoted, and leads back to the face.
#[test]
fn a_legacy_name_that_is_a_css_word_is_quoted() {
    const FAMILY: &str = "Keywordtest Sans";
    let face = |style, legacy, postscript| FamilyStyle { style, legacy: (legacy, "Regular"), postscript, weight: 400, italic: false };
    install(FAMILY, &[face("Inline", "initial", "KeywordtestSans-Inline"), face("Block", "Keywordtest Sans Block", "KeywordtestSans-Block")]);
    assert_eq!(css(FAMILY, "Inline"), (format!("'initial', KeywordtestSans-Inline, '{FAMILY}', sans-serif"), None, vec![]));
    let o = export_full(&doc(FAMILY, &["Inline"]).0, &ExportOptions::default(), None);
    assert_eq!(read_back(&o.svg), [(FAMILY.to_string(), "Inline".to_string())], "{}", o.svg);
}

/// A family whose styles CSS words tell apart is written by its own name alone, though each face
/// has a legacy family of its own; a slant the style's name doesn't say is written when it is what
/// leads to the face.
#[test]
fn styles_css_words_tell_apart_go_by_the_family() {
    const FAMILY: &str = "Wordtest Sans";
    let face = |style, legacy, postscript, weight, italic| FamilyStyle { style, legacy, postscript, weight, italic };
    install(
        FAMILY,
        &[
            face("Upright", (FAMILY, "Regular"), "WordtestSans-Upright", 400, false),
            face("Slant", (FAMILY, "Italic"), "WordtestSans-Slant", 400, true),
            face("Light", ("Wordtest Sans Light", "Regular"), "WordtestSans-Light", 300, false),
            face("Black", ("Wordtest Sans Black", "Regular"), "WordtestSans-Black", 900, false),
        ],
    );
    let alone = format!("'{FAMILY}', sans-serif");
    for (style, slant) in [("Upright", None), ("Slant", Some("italic")), ("Light", None), ("Black", None)] {
        assert_eq!(css(FAMILY, style), (alone.clone(), slant.map(str::to_string), vec![]), "{style}");
    }
}

/// A CSS weight can select a different face from the style name used by import.
#[test]
fn css_weight_and_import_style_disagree() {
    const FAMILY: &str = "Weighttest Sans";
    install(
        FAMILY,
        &[
            FamilyStyle {
                style: "Skinny",
                legacy: ("Weighttest Sans Skinny", "Regular"),
                postscript: "WeighttestSans-Skinny",
                weight: 500,
                italic: false,
            },
            FamilyStyle { style: "Regular", legacy: (FAMILY, "Regular"), postscript: "WeighttestSans-Regular", weight: 350, italic: false },
        ],
    );
    assert_eq!(css(FAMILY, "Skinny"), (format!("'Weighttest Sans Skinny', WeighttestSans-Skinny, '{FAMILY}', sans-serif"), None, vec![]));
    let (names, slant, warnings) = css(FAMILY, "Regular");
    assert_eq!((names, slant), (format!("WeighttestSans-Regular, '{FAMILY}', sans-serif"), None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Weighttest Sans Regular") && warnings[0].contains("only by its PostScript name"));
    let styles = ["Regular", "Skinny"];
    let o = export_full(&doc(FAMILY, &styles).0, &ExportOptions::default(), None);
    assert_eq!(o.warnings, warnings);
    assert_eq!(read_back(&o.svg), styles.map(|s| (FAMILY.to_string(), s.to_string())), "{}", o.svg);
}

/// A face whose legacy family name is the family's goes by its PostScript name.
#[test]
fn a_face_without_a_legacy_family_goes_by_its_postscript_name() {
    const FAMILY: &str = "Posttest Sans";
    for style in ["Inline", "Block"] {
        FontDb::global().add_font(named_copy(false, (FAMILY, style, "Version 1.000", &format!("PosttestSans-{style}"))).unwrap());
    }
    let (names, slant, warnings) = css(FAMILY, "Inline");
    assert_eq!((names, slant), (format!("PosttestSans-Inline, '{FAMILY}', sans-serif"), None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Posttest Sans Inline") && warnings[0].contains("only by its PostScript name"));
    let d = doc(FAMILY, &["Block", "Inline"]).0;
    let o = export_full(&d, &ExportOptions::default(), None);
    assert!(o.warnings.contains(&warnings[0]), "{:?}", o.warnings);
    assert_eq!(read_back(&o.svg), ["Block", "Inline"].map(|s| (FAMILY.to_string(), s.to_string())), "{}", o.svg);
    let embedded = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    assert!(embedded.warnings.is_empty(), "{:?}", embedded.warnings);
}

/// Each version of a face uses its own PostScript name.
#[test]
fn font_names_follow_the_requested_version() {
    const FAMILY: &str = "Versiontest Sans";
    let db = FontDb::global();
    for (style, version, postscript) in
        [("Inline", "1.0", "VersiontestSans-InlineOne"), ("Inline", "2.0", "VersiontestSans-InlineTwo"), ("Block", "1.0", "VersiontestSans-Block")]
    {
        assert_eq!(db.add_font(named_copy(false, (FAMILY, style, version, postscript)).unwrap()), 1);
    }
    let (mut d, ids) = doc(FAMILY, &["Inline", "Inline"]);
    for (id, version) in ids.into_iter().zip(["1.0", "2.0"]) {
        let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("text") };
        t.runs[0].style.font_version = Some(version.into());
    }
    let o = export_full(&d, &ExportOptions::default(), None);
    for postscript in ["VersiontestSans-InlineOne", "VersiontestSans-InlineTwo"] {
        assert!(o.svg.contains(&format!("{postscript}, ")), "{}", o.svg);
    }
    assert_eq!(read_back(&o.svg), ["Inline", "Inline"].map(|s| (FAMILY.to_string(), s.to_string())), "{}", o.svg);
}

/// Each version of a face uses its own legacy family name, which leads back to the face.
#[test]
fn legacy_names_follow_the_requested_version() {
    const FAMILY: &str = "Legacyversiontest Sans";
    let face = |style, legacy, postscript| FamilyStyle { style, legacy: (legacy, "Regular"), postscript, weight: 400, italic: false };
    install(FAMILY, &[face("Block", "Legacyversiontest Sans Block", "LegacyversiontestSans-Block")]);
    let versions = [("Version 1.000", "Legacyversiontest Sans One"), ("Version 2.000", "Legacyversiontest Sans Two")];
    for (version, legacy) in versions {
        let bytes = family_style_version(FAMILY, face("Inline", legacy, "LegacyversiontestSans-Inline"), version).unwrap();
        assert_eq!(FontDb::global().add_font(bytes), 1);
    }
    for (version, legacy) in versions {
        let (mut d, ids) = doc(FAMILY, &["Inline"]);
        let NodeKind::Text(t) = &mut d.node_mut(ids[0]).unwrap().kind else { panic!("text") };
        t.runs[0].style.font_version = Some(version.into());
        let o = export_full(&d, &ExportOptions::default(), None);
        // Attributes hold an apostrophe as `&apos;`.
        assert!(o.svg.replace("&apos;", "'").contains(&format!("'{legacy}', LegacyversiontestSans-Inline, ")), "{}", o.svg);
        assert!(o.warnings.is_empty(), "{:?}", o.warnings);
        // The legacy name alone, without the family and style export writes beside it.
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'{legacy}'">A</text></svg>"#);
        assert_eq!(read_back(&svg), [(FAMILY.to_string(), "Inline".to_string())], "{legacy}");
    }
}

/// Of the faces that share a legacy family name, the one drawn nearest to the weight is read: a
/// style is drawn in its first version, whatever the weight of another.
#[test]
fn a_shared_legacy_name_leads_to_a_face_as_it_is_drawn() {
    const FAMILY: &str = "Drawnversiontest Sans";
    const LEGACY: &str = "Drawnversiontest Sans Cut";
    let face = |style, postscript, weight| FamilyStyle { style, legacy: (LEGACY, "Regular"), postscript, weight, italic: false };
    for (face, version) in [
        (face("Inline", "DrawnversiontestSans-InlineOne", 400), "Version 1.000"),
        (face("Inline", "DrawnversiontestSans-InlineTwo", 500), "Version 2.000"),
        (face("Block", "DrawnversiontestSans-Block", 450), "Version 1.000"),
    ] {
        assert_eq!(FontDb::global().add_font(family_style_version(FAMILY, face, version).unwrap()), 1);
    }
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'{LEGACY}'" font-weight="500">A</text></svg>"#);
    assert_eq!(read_back(&svg), [(FAMILY.to_string(), "Block".to_string())]);
}

/// A later version of a style, which type isn't drawn in, doesn't make another style ambiguous.
#[test]
fn a_later_version_of_a_style_is_no_rival() {
    const FAMILY: &str = "Rivaltest Sans";
    let face = |style, postscript, weight| FamilyStyle { style, legacy: (FAMILY, style), postscript, weight, italic: false };
    install(FAMILY, &[face("Regular", "RivaltestSans-Regular", 400), face("Bold", "RivaltestSans-Bold", 700)]);
    let later = family_style_version(FAMILY, face("Bold", "RivaltestSans-BoldTwo", 400), "Version 2.000").unwrap();
    assert_eq!(FontDb::global().add_font(later), 1);
    assert_eq!(css(FAMILY, "Regular"), (format!("'{FAMILY}', sans-serif"), None, vec![]));
}

/// The style export records beside a legacy family name that two faces share is read, not the one
/// nearest to the weight.
#[test]
fn a_recorded_style_wins_over_a_shared_legacy_name() {
    const LEGACY: &str = "Recordtest Sans Cut";
    let face = |style, legacy, postscript, weight| FamilyStyle { style, legacy: (LEGACY, legacy), postscript, weight, italic: false };
    install("Recordtest Sans", &[face("Inline", "Regular", "RecordtestSans-Inline", 400), face("Block", "Bold", "RecordtestSans-Block", 500)]);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'{LEGACY}'" data-vc-face="'{LEGACY}', '{LEGACY}', 'Bold', 400 normal">A</text></svg>"#
    );
    assert_eq!(read_back(&svg), [(LEGACY.to_string(), "Bold".to_string())]);
}

/// Faces that only their family's name names open in their own styles, also when their weights are
/// those of other styles, and beside a run in the style that the weight and slant do lead to.
#[test]
fn faces_nothing_names_open_in_their_own_styles() {
    let face = |family, style, weight| FamilyStyle { style, legacy: (family, "Regular"), postscript: "Unnamedtest", weight, italic: false };
    // Skinny is nearest the weight 400 it is written with, which reads as Regular.
    const HEAVY: &str = "Unnamedheavytest Sans";
    install(HEAVY, &[face(HEAVY, "Skinny", 500), face(HEAVY, "Regular", 350)]);
    assert_eq!(css(HEAVY, "Skinny"), (format!("'{HEAVY}', sans-serif"), None, vec![]));
    const PLAIN: &str = "Unnamedplaintest Sans";
    install(PLAIN, &[face(PLAIN, "Inline", 500), face(PLAIN, "Regular", 400)]);
    for (family, styles) in [(HEAVY, ["Skinny", "Regular"]), (PLAIN, ["Inline", "Regular"])] {
        let (mut d, ids) = doc(family, &styles[..1]);
        let NodeKind::Text(t) = &mut d.node_mut(ids[0]).unwrap().kind else { panic!("text") };
        let mut run = t.runs[0].clone();
        run.style.font_style = styles[1].into();
        t.runs.push(run);
        for styling in [Styling::PresentationAttributes, Styling::InlineStyle, Styling::StyleEntities, Styling::InternalCss] {
            let svg = export_full(&d, &ExportOptions { styling, ..Default::default() }, None).svg;
            let mut found = vec![];
            import(&svg).unwrap().walk(|n| {
                if let NodeKind::Text(t) = &n.kind {
                    found.extend(t.runs.iter().map(|r| (r.style.font_family.clone(), r.style.font_style.clone())));
                }
            });
            assert_eq!(found, styles.map(|s| (family.to_string(), s.to_string())), "{svg}");
        }
    }
}

/// Faces that no name tells apart, and a style that isn't installed, are warned about: by the
/// export, by the CSS, and by a profile that leaves embedded fonts out. An export that embeds its
/// fonts gives the second face a family of its own, so each has a rule that only its type is drawn
/// with, and each reads back to its own style.
#[test]
fn a_face_nothing_names_is_warned_about() {
    const FAMILY: &str = "Clashtest Sans";
    for style in ["Inline", "Block"] {
        FontDb::global().add_font(named_copy(false, (FAMILY, style, "Version 1.000", "ClashtestSans")).unwrap());
    }
    let no_name = |w: &[String]| w.iter().filter(|w| w.contains("Clashtest Sans Inline") && w.contains("has no name")).count();
    let (names, _, warnings) = css(FAMILY, "Inline");
    assert_eq!((names.as_str(), no_name(&warnings)), ("'Clashtest Sans', sans-serif", 1), "{warnings:?}");
    let d = doc(FAMILY, &["Inline", "Block"]).0;
    let warned = |o: ExportOptions| export_full(&d, &o, None).warnings;
    assert_eq!(no_name(&warned(ExportOptions::default())), 1);
    assert_eq!(no_name(&warned(ExportOptions { embed_fonts: true, profile: Profile::Tiny12, ..Default::default() })), 1);
    let embedded = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    assert!(embedded.warnings.is_empty(), "{:?}", embedded.warnings);
    assert_eq!(embedded_families(&embedded.svg), ["\"Clashtest Sans Block\"", "\"Clashtest Sans\""], "{}", embedded.svg);
    let own = "font-family=\"&apos;Clashtest Sans Block&apos;, &apos;Clashtest Sans&apos;, sans-serif\"";
    assert_eq!(embedded.svg.replace('\'', "&apos;").matches(own).count(), 1, "{}", embedded.svg);
    assert_eq!(read_back(&embedded.svg), ["Block", "Inline"].map(|s| (FAMILY.to_string(), s.to_string())), "{}", embedded.svg);

    let missing = |style| css("No Such Font", style).2.iter().any(|w| w.contains("isn't installed"));
    assert!(missing("Skinny") && !missing("Light Italic"), "a weight and a slant are all of Light Italic");
}

/// The family name an embedded font is given beside another of its family isn't an installed family's,
/// and import finds the face's own family after three other names.
#[test]
fn an_embedded_font_is_not_named_as_an_installed_family() {
    const FAMILY: &str = "Twintest Sans";
    for style in ["Inline", "Block"] {
        FontDb::global().add_font(named_copy(false, (FAMILY, style, "Version 1.000", "TwintestSans")).unwrap());
    }
    FontDb::global().add_font(named_copy(false, ("Twintest Sans Block", "Regular", "Version 1.000", "TwintestOther")).unwrap());
    let o = export_full(&doc(FAMILY, &["Inline", "Block"]).0, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
    assert_eq!(embedded_families(&o.svg), ["\"Twintest Sans Block 2\"", "\"Twintest Sans\""], "{}", o.svg);
    assert_eq!(read_back(&o.svg), ["Block", "Inline"].map(|s| (FAMILY.to_string(), s.to_string())), "{}", o.svg);

    let names = "'Fourtest Cut 2', 'Fourtest Cut', Fourtest-Cut, Fourtest";
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="{names}, sans-serif" data-vc-face="'Fourtest Cut 2', 'Fourtest', 'Cut', 400 normal">A</text></svg>"#
    );
    assert_eq!(read_back(&svg), [("Fourtest".to_string(), "Cut".to_string())]);
}

/// Embedded fonts whose family is written in another case are told apart too: a reader takes both
/// spellings for one family. One font in both spellings has one rule.
#[test]
fn embedded_fonts_named_alike_but_for_case_are_told_apart() {
    const FAMILY: &str = "Uppertest Sans";
    for style in ["Inline", "Block"] {
        FontDb::global().add_font(named_copy(false, (FAMILY, style, "Version 1.000", "UppertestSans")).unwrap());
    }
    let cases: [(&str, &[&str]); 2] = [("Block", &["\"Uppertest Sans\"", "\"uppertest sans Block\""]), ("Inline", &["\"Uppertest Sans\""])];
    for (second, families) in cases {
        let (mut d, ids) = doc(FAMILY, &["Inline", second]);
        let NodeKind::Text(t) = &mut d.node_mut(ids[1]).unwrap().kind else { panic!("type") };
        t.runs[0].style.font_family = FAMILY.to_lowercase();
        let o = export_full(&d, &ExportOptions { embed_fonts: true, ..Default::default() }, None);
        assert_eq!(embedded_families(&o.svg), families, "{second}: {}", o.svg);
    }
}

/// A name of the face that another family has is left out: it would lead to that family. Its
/// PostScript name, which reads the same without the spaces and hyphens, leads back to the face.
#[test]
fn a_name_another_family_has_is_not_listed() {
    const FAMILY: &str = "Taketest Sans";
    let face = |style, legacy, postscript| FamilyStyle { style, legacy: (legacy, "Regular"), postscript, weight: 400, italic: false };
    install(FAMILY, &[face("Inline", "Taketest Sans Inline", "TaketestSans-Inline"), face("Block", "Taketest Sans Block", "TaketestSans-Block")]);
    FontDb::global().add_font(named_copy(false, ("Taketest Sans Inline", "Regular", "Version 1.000", "OtherSans-Regular")).unwrap());
    let (names, slant, warnings) = css(FAMILY, "Inline");
    assert_eq!((names, slant), (format!("TaketestSans-Inline, '{FAMILY}', sans-serif"), None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Taketest Sans Inline") && warnings[0].contains("only by its PostScript name"));
    assert_eq!(css(FAMILY, "Block"), (format!("'Taketest Sans Block', TaketestSans-Block, '{FAMILY}', sans-serif"), None, vec![]));
    let o = export_full(&doc(FAMILY, &["Inline"]).0, &ExportOptions::default(), None);
    assert_eq!(read_back(&o.svg), [(FAMILY.to_string(), "Inline".to_string())], "{}", o.svg);
    // Each name alone: the PostScript name the face's, in any weight, the other the other family's.
    for (name, weight, family, style) in [
        ("TaketestSans-Inline", 400, FAMILY, "Inline"),
        ("TaketestSans-Inline", 700, FAMILY, "Inline"),
        ("Taketest Sans Inline", 700, "Taketest Sans Inline", "Bold"),
    ] {
        let svg =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'{name}'" font-weight="{weight}">A</text></svg>"#);
        assert_eq!(read_back(&svg), [(family.to_string(), style.to_string())], "{name} {weight}");
    }
}

/// Without the face, a list that starts with its PostScript name opens in the family and style
/// export wrote beside it, also when another installed family's name reads the same without the
/// spaces and hyphens. When another installed face has that PostScript name, the list opens in that face.
#[test]
fn a_missing_face_is_not_another_family_spelled_alike() {
    for (family, style, postscript) in [
        ("Losttest Sans Inline", "Regular", "LosttestOther-Regular"),
        ("Losttest Sans Block", "Regular", "LosttestOther-Block"),
        ("Losttest Cuts", "Cut", "LosttestSans-Block"),
    ] {
        FontDb::global().add_font(named_copy(false, (family, style, "Version 1.000", postscript)).unwrap());
    }
    for (style, found) in [("Inline", ("Losttest Sans", "Inline")), ("Block", ("Losttest Cuts", "Cut"))] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="LosttestSans-{style}, 'Losttest Sans', sans-serif" data-vc-face="'LosttestSans-{style}', 'Losttest Sans', '{style}', 400 normal">A</text></svg>"#
        );
        assert_eq!(read_back(&svg), [(found.0.to_string(), found.1.to_string())], "{style}");
    }
}

/// A legacy family name that is another face's PostScript name leads to that other face.
#[test]
fn a_name_another_face_of_the_same_family_has_is_not_listed() {
    const FAMILY: &str = "Sametest Sans";
    let face = |style, legacy, postscript| FamilyStyle { style, legacy: (legacy, "Regular"), postscript, weight: 400, italic: false };
    install(FAMILY, &[face("Inline", "SametestSans-Block", "SametestSans-Inline"), face("Block", "Sametest Sans Block", "SametestSans-Block")]);
    let (names, slant, warnings) = css(FAMILY, "Inline");
    assert_eq!((names, slant), (format!("SametestSans-Inline, '{FAMILY}', sans-serif"), None));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Sametest Sans Inline") && warnings[0].contains("only by its PostScript name"));
}

/// Without the face a list names, its text opens in the face's family and style when the family is
/// installed. Any other list keeps its first family, for the missing font to be named: one whose
/// family is missing too, and one of families, whose names can begin alike.
#[test]
fn a_list_whose_face_is_missing_opens_in_the_family() {
    install(
        "Hyphentest-Sans",
        &[FamilyStyle {
            style: "Regular",
            legacy: ("Hyphentest-Sans", "Regular"),
            postscript: "Hyphentest-Sans-Regular",
            weight: 400,
            italic: false,
        }],
    );
    for (list, family, style) in [
        ("Hyphentest-Sans-Skinny, 'Hyphentest-Sans'", "Hyphentest-Sans", "Skinny"),
        ("'Missing, Sans', serif", "Missing, Sans", "Regular"),
        (r"'Missing, Sans\'s\\Face', serif", "Missing, Sans's\\Face", "Regular"),
        ("'Missing Sans, serif", "Missing Sans", "Regular"),
        (r"'Missing\2c Sans', serif", "Missing,Sans", "Regular"),
        ("Missing  Sans, serif", "Missing  Sans", "Regular"),
        ("'Source Sans 3 Inline', SourceSans3-Inline, 'Source Sans 3', sans-serif", "Source Sans 3", "Inline"),
        ("'Source Sans 3 Bulky', SourceSans3-BulkySlant, 'Source Sans 3'", "Source Sans 3", "BulkySlant"),
        ("SourceSans3-Inline, 'Source Sans 3', sans-serif", "Source Sans 3", "Inline"),
        ("'Missing Sans Inline', MissingSans-Inline, 'Missing Sans', sans-serif", "Missing Sans Inline", "Regular"),
        ("'Source Sans 3 Narrow', 'Source Sans 3'", "Source Sans 3 Narrow", "Regular"),
        ("'Source Sans 3 Slab', SourceSans3-Regular, 'Source Sans 3'", "Source Sans 3 Slab", "Regular"),
        ("'Missing Sans', SourceSans3-Inline, 'Source Sans 3'", "Missing Sans", "Regular"),
    ] {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="{list}">A</text></svg>"#);
        assert_eq!(read_back(&svg), [(family.to_string(), style.to_string())], "{list}");
    }
}

/// A legacy family name gives its own face whatever weight is asked for with it, and a PostScript
/// name the face it is the name of; a family's own name keeps the style asked for.
#[test]
fn a_face_named_in_a_file_opens_as_its_family_and_style() {
    const FAMILY: &str = "Opentest Sans";
    let face = |style, legacy, postscript, weight| FamilyStyle { style, legacy, postscript, weight, italic: false };
    install(
        FAMILY,
        &[
            face("Regular", (FAMILY, "Regular"), "OpentestSans-Regular", 400),
            face("Poster", ("Opentest Sans Poster", "Regular"), "OpentestSans-Poster", 900),
        ],
    );
    for (family, weight, style) in [
        ("Opentest Sans Poster", 400, "Poster"),
        ("Opentest Sans Poster", 700, "Poster"),
        ("OpentestSans-Poster", 400, "Poster"),
        (FAMILY, 700, "Bold"),
    ] {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'{family}', serif" font-weight="{weight}">A</text></svg>"#
        );
        assert_eq!(read_back(&svg), [(FAMILY.to_string(), style.to_string())], "{family} {weight}");
    }
}

/// A family's name in another spelling or language keeps the weight and slant asked for, though its
/// Regular has the same PostScript or full name.
#[test]
fn a_family_name_that_a_face_has_too_keeps_the_style() {
    const FAMILY: &str = "Spellingtest Neue";
    let face = |style, legacy, postscript, weight| FamilyStyle { style, legacy, postscript, weight, italic: false };
    install(
        FAMILY,
        &[
            face("Regular", (FAMILY, "Regular"), "SpellingtestNeue", 400),
            face("Bold", (FAMILY, "Bold"), "SpellingtestNeue-Bold", 700),
            face("Skinny", ("Spellingtest Neue Skinny", "Regular"), "SpellingtestNeue-Skinny", 400),
        ],
    );
    const LOCAL: &str = "綴り試験";
    FontDb::global().add_font(localized_font("Spellinglocal", LOCAL, "Regular", LOCAL).unwrap());
    // A family without the style asked for: the face of the name only when it is as asked.
    const CUTS: &str = "Spellingtest Cuts";
    install(
        CUTS,
        &[
            face("Inline", ("Spellingtest Cuts Inline", "Regular"), "SpellingtestCuts", 400),
            face("Block", ("Spellingtest Cuts Block", "Regular"), "SpellingtestCuts-Block", 400),
        ],
    );
    for (name, weight, family, style) in [
        ("SpellingtestNeue", 700, FAMILY, "Bold"),
        ("SpellingtestNeue", 400, FAMILY, "Regular"),
        ("SpellingtestNeue-Skinny", 700, FAMILY, "Skinny"),
        (LOCAL, 700, "Spellinglocal", "Bold"),
        ("SpellingtestCuts", 400, CUTS, "Inline"),
        ("SpellingtestCuts", 700, CUTS, "Bold"),
    ] {
        let svg =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><text x="1" y="20" font-family="'{name}'" font-weight="{weight}">A</text></svg>"#);
        assert_eq!(read_back(&svg), [(family.to_string(), style.to_string())], "{name} {weight}");
    }
    // Export lists such a name for the face that the weight and slant give with it.
    assert_eq!(css(FAMILY, "Regular").0, format!("SpellingtestNeue, '{FAMILY}', sans-serif"));
}
