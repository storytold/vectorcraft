use super::super::{Font, Selection, assemble, draw_one};
use super::*;
use crate::font_export::{KEY, export_saved};
use serde_json::json;
use vectorcraft_doc::Document;

/// The files of a font source, by their path in the font folder.
type Files = Vec<(String, Vec<u8>)>;

/// A box from 50 to 250 across and from the baseline to 350.
const BOX: &str = "<contour><point x='50' y='0' type='line'/><point x='250' y='0' type='line'/><point x='250' y='350' type='line'/><point x='50' y='350' type='line'/></contour>";

fn plist(body: &str) -> Vec<u8> {
    format!("<?xml version='1.0'?><plist version='1.0'>{body}</plist>").into_bytes()
}

/// A font source with `glyphs`, each a name, the code of its character or nothing, and its outline. Every glyph is 300
/// units wide. `more` adds property lists.
fn font(glyphs: &[(&str, &str, &str)], more: &[(&str, &str)]) -> Files {
    let mut files: Files = vec![
        ("metainfo.plist".into(), plist("<dict><key>formatVersion</key><integer>3</integer></dict>")),
        ("layercontents.plist".into(), plist("<array><array><string>public.default</string><string>glyphs</string></array></array>")),
    ];
    let mut contents = String::new();
    for (index, (name, code, outline)) in glyphs.iter().enumerate() {
        contents.push_str(&format!("<key>{name}</key><string>g{index}.glif</string>"));
        let unicode = if code.is_empty() { String::new() } else { format!("<unicode hex='{code}'/>") };
        let glyph = format!("<glyph name='{name}' format='2'><advance width='300'/>{unicode}<outline>{outline}</outline></glyph>");
        files.push((format!("glyphs/g{index}.glif"), glyph.into_bytes()));
    }
    files.push(("glyphs/contents.plist".into(), plist(&format!("<dict>{contents}</dict>"))));
    files.extend(more.iter().map(|(name, body)| ((*name).to_owned(), plist(body))));
    files
}

fn archive(files: &Files) -> Result<Vec<u8>, String> {
    let files: Vec<_> = files.iter().map(|(name, bytes)| (format!("Test.ufo/{name}"), bytes)).collect();
    vectorcraft_zip::store(&files)
}

fn read(files: &Files) -> Result<FontSource, String> {
    Ok(from_archive(&archive(files)?).ok_or("The archive was not recognized.")??.font)
}

fn import(source: &FontSource, characters: &str, names: &[String]) -> Result<Document, String> {
    draw_one(&Font::Source(source), characters, names)
}

/// The kerning pairs and the features that the drawing saves.
fn saved(doc: &Document) -> Result<(String, Features), String> {
    let settings = doc.unknown.get(KEY).ok_or("Missing font settings")?;
    let features = serde_json::from_value(settings["features"].clone()).map_err(|error| error.to_string())?;
    Ok((settings["pairs"].as_str().ok_or("Missing kerning pairs")?.to_owned(), features))
}

/// The outline of the glyph of `ch` with its components, and its advance.
fn outline(source: &FontSource, ch: char) -> Result<(BezPath, f64), String> {
    let glyph = source.glyphs.values().find(|glyph| glyph.unicodes.contains(&ch)).ok_or("Missing glyph")?;
    let mut path = BezPath::new();
    append_outline(source, glyph, Affine::IDENTITY, &mut path)?;
    Ok((path, glyph.width))
}

/// The bounds and the advance of the glyph of `ch` in a font source that the drawing exports.
fn exported(doc: &Document, ch: char) -> Result<(Rect, f64), String> {
    let source = from_archive(&export_saved(doc, "ufoz")?).ok_or("The export was not recognized.")??;
    let (path, advance) = outline(&source.font, ch)?;
    Ok((path.bounding_box().round(), advance))
}

#[test]
fn a_source_keeps_its_metrics_and_information_at_1000_units_per_em() -> Result<(), String> {
    let info = "<dict><key>familyName</key><string>Source Sans</string><key>styleName</key><string>Bold Italic</string>\
        <key>italicAngle</key><integer>-12</integer><key>unitsPerEm</key><integer>500</integer><key>ascender</key><integer>400</integer>\
        <key>descender</key><integer>-100</integer><key>openTypeHheaAscender</key><integer>450</integer><key>capHeight</key><integer>350</integer>\
        <key>xHeight</key><real>250.2</real><key>versionMajor</key><integer>2</integer><key>versionMinor</key><integer>5</integer>\
        <key>copyright</key><string>Owner</string><key>openTypeNameLicenseURL</key><string>not a link</string></dict>";
    let source = read(&font(&[("A", "0041", BOX), ("space", "0020", "")], &[("fontinfo.plist", info)]))?;
    assert_eq!(characters(&source, 2), (vec![' ', 'A'], false));
    assert_eq!(characters(&source, 1), (vec![' '], true));
    let doc = import(&source, "A", &[])?;
    assert_eq!(doc.artboards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["U+0041"]);
    let (_, features) = saved(&doc)?;
    assert_eq!(doc.unknown[KEY]["family"], "Source Sans");
    assert_eq!(doc.unknown[KEY]["baseline"], 800);
    assert_eq!((features.style, features.italic_angle), (Style::BoldItalic, -12));
    assert_eq!((features.metadata.version.as_str(), features.metadata.copyright.as_str()), ("2.005", "Owner"));
    assert_eq!(features.metadata.license_url, "", "a font cannot store this link");
    let metrics = features.font_metrics;
    assert_eq!((metrics.ascent, metrics.descent), (Some(900), None), "the drawing gives a descent of 200");
    assert_eq!((metrics.cap_height, metrics.x_height, metrics.space_advance), (Some(700), Some(500), 600));
    assert_eq!((features.glyph_metrics[&'A'].advance, features.glyph_metrics[&'A'].left_bearing), (600, 100));
    assert_eq!(exported(&doc, 'A')?, (Rect::new(100., 0., 500., 700.), 600.));
    Ok(())
}

/// A source lists the numbers of the bits of its embedding restriction. Bits without a meaning are left out.
#[test]
fn a_source_keeps_its_embedding_restriction() -> Result<(), String> {
    for (bits, fs_type, written) in [
        ("<integer>1</integer>", 0x2, Some(vec![1])),
        ("<integer>8</integer><integer>2</integer>", 0x104, Some(vec![2, 8])),
        ("<integer>0</integer><integer>40</integer><string>1</string>", 0, None),
        ("", 0, None),
    ] {
        let info = format!("<dict><key>openTypeOS2Type</key><array>{bits}</array></dict>");
        let doc = import(&read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", info.as_str())]))?, "A", &[])?;
        for format in ["ttf", "otf"] {
            let bytes = export_saved(&doc, format)?;
            let font = skrifa::FontRef::new(&bytes).map_err(|error| error.to_string())?;
            let os2 = skrifa::raw::TableProvider::os2(&font).map_err(|error| error.to_string())?;
            assert_eq!(os2.fs_type(), fs_type, "{format} {bits}");
        }
        let exported = from_archive(&export_saved(&doc, "ufoz")?).ok_or("The export was not recognized.")??;
        let values = exported.font.font_info.get("openTypeOS2Type").and_then(Value::as_array);
        assert_eq!(values.map(|values| values.iter().filter_map(Value::as_int).collect::<Vec<_>>()), written, "{bits}");
    }
    Ok(())
}

#[test]
fn a_source_keeps_its_localized_names() -> Result<(), String> {
    let encoded = |id: u16, platform: u16, encoding: u16, language: u32, text: &str| {
        format!(
            "<dict><key>nameID</key><integer>{id}</integer><key>platformID</key><integer>{platform}</integer>\
             <key>encodingID</key><integer>{encoding}</integer><key>languageID</key><integer>{language}</integer>\
             <key>string</key><string>{text}</string></dict>"
        )
    };
    let record = |id, platform, language, text| encoded(id, platform, 1, language, text);
    let records = [
        encoded(1, 3, 10, 0x411, "𠮷書体"),
        record(1, 3, 0x411, "吉書体"),
        encoded(1, 3, 2, 0x412, "Another encoding"),
        record(1, 3, 0x1_0412, "Out of range"),
        "<dict><key>nameID</key><string>1</string></dict><string>Not a record</string>".to_owned(),
        record(1, 3, 0x40c, "Affiche"),
        encoded(1, 3, 10, 0x40c, " "),
        record(1, 3, 0x804, "海报"),
        record(2, 3, 0x407, "Fett"),
        record(1, 3, 0x409, "English"),
        record(1, 1, 1, "Macintosh"),
        record(5, 3, 0x40c, "Version 1"),
        record(14, 3, 0x40c, "not a link"),
        record(1, 3, 0x7fff, "Unknown language"),
    ];
    let info = format!("<dict><key>openTypeNameRecords</key><array>{}</array></dict>", records.concat());
    let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", info.as_str())]))?;
    let doc = import(&source, "A", &[])?;
    let expected = [
        ("de-DE", LocalizedField::Style, "Fett"),
        ("fr-FR", LocalizedField::Family, "Affiche"),
        ("ja-JP", LocalizedField::Family, "𠮷書体"),
        ("zh-CN", LocalizedField::Family, "海报"),
    ];
    let expected = expected.map(|(language, field, text)| LocalizedName { language: language.into(), field, text: text.into() });
    assert_eq!(saved(&doc)?.1.metadata.localized_names, expected);

    let exported = from_archive(&export_saved(&doc, "ufoz")?).ok_or("The export was not recognized.")??;
    assert_eq!(metadata(&exported.font.font_info).localized_names, expected, "the drawing exports the names that it read");

    // All 16 descriptions fit only because the short encoding 10 record counts instead of the first one.
    let long = "A".repeat(2048);
    let mut records: Vec<_> = (0x401..=0x412).filter(|&id| !matches!(id, 0x409 | 0x40a)).map(|id| record(10, 3, id, &long)).collect();
    records.push(encoded(10, 3, 10, 0x401, "Short description"));
    let info = format!("<dict><key>openTypeNameRecords</key><array>{}</array></dict>", records.concat());
    let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", &info)]))?;
    assert_eq!(metadata(&source.font_info).localized_names.len(), 16);
    Ok(())
}

#[test]
fn selection_bit_seven_prefers_typographic_vertical_metrics() -> Result<(), String> {
    for (bit, expected) in [(6, (Some(900), Some(-250), 10)), (7, (Some(850), Some(-150), 25))] {
        let info = format!(
            "<dict><key>openTypeOS2Selection</key><array><integer>{bit}</integer></array>\
             <key>openTypeHheaAscender</key><integer>900</integer><key>openTypeHheaDescender</key><integer>-250</integer>\
             <key>openTypeHheaLineGap</key><integer>10</integer><key>openTypeOS2TypoAscender</key><integer>850</integer>\
             <key>openTypeOS2TypoDescender</key><integer>-150</integer><key>openTypeOS2TypoLineGap</key><integer>25</integer></dict>"
        );
        let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", info.as_str())]))?;
        let metrics = saved(&import(&source, "A", &[])?)?.1.font_metrics;
        assert_eq!((metrics.ascent, metrics.descent, metrics.line_gap), expected);
    }
    Ok(())
}

#[test]
fn a_source_keeps_the_distance_between_vertical_lines() -> Result<(), String> {
    let field =
        |name, value: Option<i32>| value.map_or_else(String::new, |value| format!("<key>openTypeVheaVertTypo{name}</key><integer>{value}</integer>"));
    // At 500 units per em, the gap of 25 becomes 50. Each missing side of the line spans 500 drawing units.
    for (ascender, descender, gap) in [(Some(350), Some(-225), 200), (None, Some(-300), 150), (Some(350), None, 250), (Some(0), Some(0), 50)] {
        let info = format!(
            "<dict><key>unitsPerEm</key><integer>500</integer>{}{}{}</dict>",
            field("Ascender", ascender),
            field("Descender", descender),
            field("LineGap", Some(25)),
        );
        let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", &info)]))?;
        let vertical = saved(&import(&source, "A", &[])?)?.1.vertical_writing;
        assert!(vertical.enabled);
        assert_eq!(vertical.line_gap, gap, "{ascender:?}, {descender:?}");
    }
    Ok(())
}

/// A vertical origin gives a glyph its own metrics even when its height is zero. A height alone does not.
#[test]
fn a_glyph_can_have_vertical_metrics_of_its_own() -> Result<(), String> {
    let mut files = font(&[("A", "0041", BOX), ("B", "0042", BOX), ("space", "0020", "")], &[]);
    let read_with = |files: &Files| saved(&import(&read(files)?, "AB", &[])?).map(|(_, features)| features.vertical_writing);
    assert!(!read_with(&files)?.enabled);
    let origin = "<lib><dict><key>public.verticalOrigin</key><integer>650</integer></dict></lib>";
    let (_, space) = files.iter_mut().find(|(name, _)| name == "glyphs/g2.glif").ok_or("Missing space")?;
    *space = format!("<glyph name='space' format='2'><advance width='300' height='0'/><unicode hex='0020'/>{origin}</glyph>").into_bytes();
    for (height, lib, expected) in [(900, "", None), (900, origin, Some((900, Some(650)))), (0, origin, Some((1000, Some(650))))] {
        let (_, glyph) = files.iter_mut().find(|(name, _)| name == "glyphs/g0.glif").ok_or("Missing glyph")?;
        *glyph =
            format!("<glyph name='A' format='2'><advance width='300' height='{height}'/><unicode hex='0041'/><outline>{BOX}</outline>{lib}</glyph>")
                .into_bytes();
        let vertical = read_with(&files)?;
        assert_eq!(vertical.enabled.then_some((vertical.advance, vertical.origin)), expected, "{height}, {lib}");
        if vertical.enabled {
            assert_eq!(vertical.space_advance, Some(0));
        }
        if height == 0 {
            let metric = vertical.glyph_metrics.get(&'A').ok_or("Missing metrics of A")?;
            assert_eq!((metric.advance, metric.top_bearing), (0, 300));
        }
    }
    Ok(())
}

#[test]
fn the_first_source_with_a_chosen_vertical_glyph_sets_the_line_metrics() -> Result<(), String> {
    let mut first = read(&font(&[("A", "0041", BOX), ("B", "0042", BOX), ("space", "0020", "")], &[]))?;
    first.glyphs.get_mut("B").ok_or("Missing B")?.lib.insert("public.verticalOrigin".into(), Value::Integer(800));
    first.glyphs.get_mut("space").ok_or("Missing space")?.height = 250.;
    let info = "<dict><key>openTypeVheaVertTypoLineGap</key><integer>120</integer></dict>";
    let mut second = read(&font(&[("C", "0043", BOX), ("space", "0020", "")], &[("fontinfo.plist", info)]))?;
    second.glyphs.get_mut("C").ok_or("Missing C")?.height = 1000.;
    second.glyphs.get_mut("space").ok_or("Missing space")?.height = 420.;
    let fonts = [
        (0, &Font::Source(&first), Selection { characters: "A".into(), names: vec![] }),
        (1, &Font::Source(&second), Selection { characters: "C".into(), names: vec![] }),
    ];
    let doc = assemble(&fonts, &[0, 1]).map_err(|(_, error)| error)?;
    let vertical = saved(&doc)?.1.vertical_writing;
    assert!(vertical.enabled);
    assert_eq!((vertical.line_gap, vertical.space_advance), (120, Some(420)));
    Ok(())
}

#[test]
fn a_rounded_component_offset_keeps_the_vertical_origin() -> Result<(), String> {
    let base = BOX.replace("350", "350.4");
    let raised = "<component base='A' yOffset='100.4'/>";
    let info = "<dict><key>openTypeVheaVertTypoLineGap</key><integer>0</integer></dict>";
    let mut source = read(&font(&[("A", "0041", &base), ("B", "0042", raised)], &[("fontinfo.plist", info)]))?;
    source.glyphs.get_mut("A").ok_or("Missing A")?.height = 1000.;
    let b = source.glyphs.get_mut("B").ok_or("Missing B")?;
    b.height = 1000.;
    b.lib.insert("public.verticalOrigin".into(), Value::Integer(900));
    let doc = import(&source, "AB", &[])?;
    let features = saved(&doc)?.1;
    assert_eq!(features.components, "B=A@0:100");
    // The source top of 450.8 rounds to 451. The recipe top of 450.4 rounds to 450.
    assert_eq!(features.vertical_writing.glyph_metrics[&'B'].top_bearing, 450);
    let bytes = export_saved(&doc, "otf")?;
    let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
    assert_eq!(face.glyph_y_origin(face.glyph_index('B').ok_or("Missing B")?), Some(900));
    Ok(())
}

#[test]
fn a_glyph_with_a_large_default_bearing_is_offered() -> Result<(), String> {
    let below = BOX.replace("y='0'", "y='-600'").replace("y='350'", "y='-500'");
    let mut source = read(&font(&[("A", "0041", &below)], &[]))?;
    let a = source.glyphs.get_mut("A").ok_or("Missing A")?;
    a.height = 1000.;
    a.lib.insert("public.verticalOrigin".into(), Value::Integer(16000));
    assert!(draws(&source, &FontGlyph::Character('A')));
    let vertical = saved(&import(&source, "A", &[])?)?.1.vertical_writing;
    assert_eq!(vertical.origin, Some(16000));
    assert!(vertical.glyph_metrics.is_empty());
    Ok(())
}

#[test]
fn a_vertical_metric_out_of_range_gives_way_to_the_next_one() -> Result<(), String> {
    let info = "<dict><key>openTypeHheaAscender</key><integer>17000</integer>\
                <key>openTypeOS2TypoAscender</key><integer>900</integer></dict>";
    let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", info)]))?;
    assert_eq!(saved(&import(&source, "A", &[])?)?.1.font_metrics.ascent, Some(900));
    Ok(())
}

#[test]
fn components_become_rules_only_when_a_recipe_can_hold_them() -> Result<(), String> {
    let accented = "<component base='A'/><component base='acute' xOffset='20' yOffset='100'/>";
    let mirrored = "<component base='A' xScale='-1' xOffset='300'/>";
    let source = read(&font(&[("A", "0041", BOX), ("acute", "00B4", BOX), ("Aacute", "00C1", accented), ("Lambda", "039B", mirrored)], &[]))?;
    let doc = import(&source, "ÁA´Λ", &[])?;
    let (_, features) = saved(&doc)?;
    assert_eq!(features.components, "Á=A+\\u{b4}@20:100");
    assert_eq!(features.glyph_metrics.keys().copied().collect::<Vec<_>>(), ['A', '´', 'Λ']);
    assert_eq!(doc.children(Some(doc.layers[0].id)).map(Vec::len), Some(3), "the composed glyph has no drawing");
    assert_eq!(exported(&doc, 'Á')?, (Rect::new(50., 0., 270., 450.), 300.));
    assert_eq!(exported(&doc, 'Λ')?, (Rect::new(50., 0., 250., 350.), 300.));

    // Without the accent among the chosen characters, the glyph keeps its outline.
    let doc = import(&source, "ÁA", &[])?;
    assert_eq!(saved(&doc)?.1.components, "");
    assert_eq!(exported(&doc, 'Á')?, (Rect::new(50., 0., 270., 450.), 300.));

    // A mirrored contour winds like the contours it is drawn with.
    assert_eq!(outline(&source, 'A')?.0.area(), outline(&source, 'Λ')?.0.area());
    Ok(())
}

#[test]
fn a_component_moved_outside_the_font_coordinate_limit_is_refused() -> Result<(), String> {
    let raised = "<component base='A' yOffset='16000'/>";
    let source = read(&font(&[("A", "0041", BOX), ("B", "0042", raised)], &[]))?;
    let error = import(&source, "AB", &[]).err().ok_or("The glyph was accepted.")?;
    assert_eq!(error, "Keep outlines within 16,000 units of the origin.\nB");
    Ok(())
}

#[test]
fn a_nested_recipe_that_rounds_outside_the_font_coordinate_limit_keeps_its_outline() -> Result<(), String> {
    let near_edge = "<component base='A' xOffset='15749.5'/>";
    let at_edge = "<component base='B' xOffset='0.5'/>";
    let source = read(&font(&[("A", "0041", BOX), ("B", "0042", near_edge), ("C", "0043", at_edge)], &[]))?;
    let doc = import(&source, "CBA", &[])?;
    let (_, features) = saved(&doc)?;
    assert!(!features.glyph_metrics.contains_key(&'B'));
    assert!(features.glyph_metrics.contains_key(&'C'));
    assert_eq!(exported(&doc, 'C')?, (Rect::new(15800., 0., 16000., 350.), 300.));
    Ok(())
}

#[test]
fn components_that_cut_into_each_other_keep_the_outline_of_the_source() -> Result<(), String> {
    let inner = "<contour><point x='100' y='100' type='line'/><point x='100' y='200' type='line'/><point x='200' y='200' type='line'/><point x='200' y='100' type='line'/></contour>";
    let cut = "<component base='A'/><component base='B'/>";
    let doc = import(&read(&font(&[("A", "0041", BOX), ("B", "0042", inner), ("C", "0043", cut)], &[]))?, "ABC", &[])?;
    assert_eq!(saved(&doc)?.1.components, "");
    let source = from_archive(&export_saved(&doc, "ufoz")?).ok_or("The export was not recognized.")??;
    assert_eq!(outline(&source.font, 'C')?.0.area().abs().round(), 60_000., "the counter stays open");
    Ok(())
}

#[test]
fn overlapping_contours_can_cancel_even_when_the_components_have_the_same_area_sign() -> Result<(), String> {
    let inner = "<contour><point x='100' y='100' type='line'/><point x='100' y='200' type='line'/><point x='200' y='200' type='line'/><point x='200' y='100' type='line'/></contour>";
    let above = BOX.replace("'350'", "'710'").replace("'0'", "'360'");
    let second = format!("{inner}{above}");
    let cut = "<component base='A'/><component base='B'/>";
    let source = read(&font(&[("A", "0041", BOX), ("B", "0042", second.as_str()), ("C", "0043", cut)], &[]))?;
    assert_eq!(outline(&source, 'A')?.0.area().signum(), outline(&source, 'B')?.0.area().signum());
    let doc = import(&source, "ABC", &[])?;
    assert!(saved(&doc)?.1.components.is_empty());
    let exported = from_archive(&export_saved(&doc, "ufoz")?).ok_or("The export was not recognized.")??;
    assert_eq!(outline(&exported.font, 'C')?.0.area().abs().round(), 130_000.);
    Ok(())
}

#[test]
fn a_component_with_another_advance_keeps_its_outline() -> Result<(), String> {
    let mut files = font(&[("A", "0041", BOX), ("B", "0042", "<component base='A'/>")], &[]);
    let wide = files.iter_mut().find(|(name, _)| name == "glyphs/g1.glif").ok_or("Missing glyph")?;
    wide.1 = b"<glyph name='B' format='2'><advance width='420'/><unicode hex='0042'/><outline><component base='A'/></outline></glyph>".to_vec();
    let doc = import(&read(&files)?, "AB", &[])?;
    assert_eq!(saved(&doc)?.1.components, "");
    assert_eq!(exported(&doc, 'B')?, (Rect::new(50., 0., 250., 350.), 420.));
    Ok(())
}

#[test]
fn contours_follow_the_point_types_of_the_source() -> Result<(), String> {
    let path = |points: &str| {
        let contour = format!("<contour>{points}</contour>");
        let source = read(&font(&[("A", "0041", contour.as_str())], &[]))?;
        outline(&source, 'A').map(|(path, _)| path)
    };
    let mut expected = BezPath::new();
    expected.move_to((0., 0.));
    expected.quad_to((0., 100.), (50., 100.));
    expected.quad_to((100., 100.), (100., 0.));
    expected.close_path();
    let implied = "<point x='0' y='0' type='line'/><point x='0' y='100'/><point x='100' y='100'/><point x='100' y='0' type='qcurve'/>";
    assert_eq!(path(implied)?, expected);

    let mut expected = BezPath::new();
    expected.move_to((0., 50.));
    expected.quad_to((0., 0.), (50., 0.));
    expected.quad_to((100., 0.), (100., 50.));
    expected.quad_to((100., 100.), (50., 100.));
    expected.quad_to((0., 100.), (0., 50.));
    expected.close_path();
    let off_curve = "<point x='0' y='0'/><point x='100' y='0'/><point x='100' y='100'/><point x='0' y='100'/>";
    assert_eq!(path(off_curve)?, expected);

    // The controls of the first point come after the last point.
    let mut expected = BezPath::new();
    expected.move_to((0., 0.));
    expected.line_to((100., 0.));
    expected.curve_to((100., 50.), (0., 50.), (0., 0.));
    expected.close_path();
    let cubic = "<point x='0' y='0' type='curve'/><point x='100' y='0' type='line'/><point x='100' y='50'/><point x='0' y='50'/>";
    assert_eq!(path(cubic)?, expected);

    let anchor = "<point x='10' y='20' type='move' name='top'/>";
    assert!(path(anchor)?.elements().is_empty());
    let open = "<point x='0' y='0' type='move'/><point x='100' y='0' type='line'/><point x='100' y='90' type='line'/>";
    let error = path(open).err().ok_or("An open contour was accepted")?;
    assert!(error.starts_with("Close every contour"), "{error}");
    Ok(())
}

#[test]
fn glyphs_without_a_character_get_artboards_with_their_names_and_advances() -> Result<(), String> {
    let overhang = BOX.replace("'250'", "'340'");
    let source = read(&font(&[(".notdef", "", BOX), ("A", "0041", BOX), ("A.alt", "", BOX), ("f_i", "", overhang.as_str())], &[]))?;
    assert_eq!(unencoded(&source), [".notdef", "A.alt", "f_i"]);
    let doc = import(&source, "", &["f_i".into(), "A.alt".into()])?;
    assert_eq!(doc.artboards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["glyph:f_i", "glyph:A.alt"]);
    let baseline = doc.unknown[KEY]["baseline"].as_u64().ok_or("Missing baseline")? as u16;
    let letters = crate::font_export::collect(&doc, "", baseline)?;
    let named = |name: &str| letters.named_glyphs.get(name).map(|(path, advance)| (path.bounding_box().round(), *advance));
    assert_eq!(named("f_i"), Some((Rect::new(50., 0., 340., 350.), 300)));
    assert_eq!(named("A.alt"), Some((Rect::new(50., 0., 250., 350.), 300)));
    for (name, message) in [("A", "Import this glyph by its character."), ("missing", "The font source has no glyph of this name.")] {
        let error = import(&source, "", &[name.into()]).err().ok_or("The name was accepted")?;
        assert!(error.starts_with(message), "{error}");
    }
    Ok(())
}

/// A drawing goes back to a UFO source with its glyphs that have no character, also when only case tells their names apart.
#[test]
fn glyphs_without_a_character_are_exported_to_a_source() -> Result<(), String> {
    let overhang = BOX.replace("'250'", "'340'");
    let glyphs = [("A", "0041", BOX), ("A.alt", "", BOX), ("a.alt", "", overhang.as_str())];
    let doc = import(&read(&font(&glyphs, &[]))?, "A", &["a.alt".into(), "A.alt".into()])?;
    let exported = from_archive(&export_saved(&doc, "ufoz")?).ok_or("The export was not recognized.")??.font;
    assert_eq!(unencoded(&exported), ["A.alt", "a.alt"]);
    let named = |name: &str| {
        let glyph = exported.glyphs.get(name).ok_or("Missing glyph")?;
        let mut path = BezPath::new();
        append_outline(&exported, glyph, Affine::IDENTITY, &mut path)?;
        Ok::<_, String>((path.bounding_box().round(), glyph.width))
    };
    assert_eq!(named("A.alt")?, (Rect::new(50., 0., 250., 350.), 300.));
    assert_eq!(named("a.alt")?, (Rect::new(50., 0., 340., 350.), 300.));
    let refused = export_saved(&doc, "svg").err().ok_or("An SVG font has no place for these glyphs")?;
    assert!(refused.contains("named glyphs"), "{refused}");
    Ok(())
}

#[test]
fn unusable_names_for_glyphs_without_a_character_are_refused() -> Result<(), String> {
    let source = read(&font(&[("alt ", "", BOX), ("space", "", BOX)], &[]))?;
    for name in ["alt ", "space"] {
        let error = import(&source, "", &[name.into()]).err().ok_or("The name was accepted.")?;
        assert!(error.starts_with("Use a glyph name of 1 to 63 ASCII letters"), "{error}");
        assert_eq!(error.lines().last(), Some(name));
    }
    Ok(())
}

#[test]
fn a_named_glyph_beside_its_advance_width_is_refused() -> Result<(), String> {
    let beside = "<component base='A' xOffset='-300'/>";
    let source = read(&font(&[("A", "0041", BOX), ("mark", "", beside)], &[]))?;
    let error = import(&source, "A", &["mark".into()]).err().ok_or("The glyph was accepted")?;
    assert_eq!(error, "Move the outline of this glyph inside its advance width in the font source.\nmark");
    Ok(())
}

/// Kerning at 500 units per em, with a first group named `first`.
fn kerned(first: &str) -> Files {
    let glyphs = [("A", "0041", BOX), ("O", "004F", BOX), ("T", "0054", BOX), ("V", "0056", BOX), ("O.alt", "", BOX)];
    let groups = format!(
        "<dict><key>public.kern1.{first}</key><array><string>A</string><string>V</string></array>\
        <key>public.kern2.round</key><array><string>O</string><string>O.alt</string><string>T</string></array></dict>"
    );
    let kerning = format!(
        "<dict><key>A</key><dict><key>O</key><integer>5</integer><key>public.kern2.round</key><integer>-10</integer></dict>\
        <key>public.kern1.{first}</key><dict><key>V</key><integer>-20</integer><key>public.kern2.round</key><integer>-40</integer></dict></dict>"
    );
    font(
        &glyphs,
        &[
            ("fontinfo.plist", "<dict><key>unitsPerEm</key><integer>500</integer></dict>"),
            ("groups.plist", groups.as_str()),
            ("kerning.plist", kerning.as_str()),
        ],
    )
}

#[test]
fn kerning_groups_become_classes_and_the_closest_rule_wins() -> Result<(), String> {
    let doc = import(&read(&kerned("slant"))?, "AOTV", &[])?;
    let (pairs, features) = saved(&doc)?;
    assert_eq!(pairs, "AO 10, AT -20, AV -40, VV -40");
    let classes = features.kerning_classes;
    let members = |classes: &[KerningClass]| classes.iter().map(|class| (class.name.clone(), class.glyphs.concat())).collect::<Vec<_>>();
    assert_eq!(members(&classes.left), [("slant".to_owned(), "AV".to_owned())]);
    assert_eq!(members(&classes.right), [("round".to_owned(), "OT".to_owned())]);
    let adjustments: Vec<_> = classes.pairs.iter().map(|pair| (pair.left.as_str(), pair.right.as_str(), pair.amount)).collect();
    assert_eq!(adjustments, [("slant", "round", -80)]);
    Ok(())
}

#[test]
fn kerning_class_slots_go_to_groups_with_multiple_characters_first() -> Result<(), String> {
    let mut source = read(&font(&[("A", "0041", BOX)], &[]))?;
    let mut selected = BTreeMap::from([("A", vec!['A']), ("B", vec!['B'])]);
    let names: Vec<_> = (0..128).map(|index| format!("glyph{index:03}")).collect();
    for (index, name) in names.iter().enumerate() {
        let ch = char::from_u32(0xe000 + index as u32).ok_or("Invalid test character")?;
        selected.insert(name.as_str(), vec![ch]);
        source.groups.insert(format!("public.kern1.{name}"), vec![name.clone()]);
    }
    source.groups.insert("public.kern1.multi".into(), vec!["A".into(), "B".into()]);
    source.groups.insert("public.kern2.right".into(), vec!["B".into()]);
    for (group, amount) in [("glyph126", -10.), ("glyph127", -20.), ("multi", -30.)] {
        source.kerning.insert(format!("public.kern1.{group}"), BTreeMap::from([("public.kern2.right".into(), amount)]));
    }
    let (pairs, classes) = kerning(&source, &selected, 1., &KerningClasses::default())?;
    assert_eq!(classes.left.len(), MAX_CLASSES);
    assert_eq!(classes.pairs.iter().map(|pair| pair.left.as_str()).collect::<Vec<_>>(), ["glyph126", "multi"]);
    assert_eq!(pairs, "\u{e07f}B -20");

    // An earlier font of the drawing took every class of the left side.
    let class = |index: usize| KerningClass { name: format!("taken{index}"), glyphs: vec!["C".into()] };
    let taken = KerningClasses { left: (0..MAX_CLASSES).map(class).collect(), ..Default::default() };
    let (pairs, classes) = kerning(&source, &selected, 1., &taken)?;
    assert!(classes.left.is_empty() && classes.pairs.is_empty());
    assert!(pairs.contains("AB -30") && pairs.contains("BB -30"), "{pairs}");
    Ok(())
}

#[test]
fn a_zero_between_two_groups_stays_an_authored_value() -> Result<(), String> {
    let mut files = kerned("slant");
    let kerning = "<dict><key>public.kern1.slant</key><dict><key>public.kern2.round</key><integer>0</integer></dict></dict>";
    files.retain(|(name, _)| name != "kerning.plist");
    files.push(("kerning.plist".into(), plist(kerning)));
    let (_, features) = saved(&import(&read(&files)?, "AO", &[])?)?;
    assert_eq!(features.kerning_classes.pairs.iter().map(|pair| pair.amount).collect::<Vec<_>>(), [0]);
    Ok(())
}

#[test]
fn the_style_of_the_family_comes_before_the_style_map() -> Result<(), String> {
    for (name, map, expected) in [
        ("Bold Italic", "italic", Style::BoldItalic),
        ("Regular", "bold", Style::Regular),
        ("Semibold Italic", "bold italic", Style::BoldItalic),
        ("Medium Italic", "regular", Style::Regular),
        ("Light", "regular", Style::Regular),
    ] {
        let info = format!("<dict><key>styleName</key><string>{name}</string><key>styleMapStyleName</key><string>{map}</string></dict>");
        let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", info.as_str())]))?;
        assert_eq!(saved(&import(&source, "A", &[])?)?.1.style, expected, "{name}, {map}");
    }
    Ok(())
}

#[test]
fn an_unmapped_style_uses_the_final_word_or_the_angle_when_unnamed() -> Result<(), String> {
    for (entries, expected) in [
        ("<key>styleName</key><string>Medium Italic</string><key>italicAngle</key><integer>-12</integer>", Style::Italic),
        ("<key>styleName</key><string>Medium oBliQuE  </string><key>styleMapStyleName</key><string>Medium</string>", Style::Italic),
        ("<key>styleName</key><string>Italic Medium</string><key>italicAngle</key><integer>-12</integer>", Style::Regular),
        ("<key>italicAngle</key><real>-0.5</real>", Style::Italic),
        ("<key>italicAngle</key><integer>0</integer>", Style::Regular),
        ("<key>italicAngle</key><string>-12</string>", Style::Regular),
        ("", Style::Regular),
    ] {
        let info = format!("<dict>{entries}</dict>");
        let source = read(&font(&[("A", "0041", BOX)], &[("fontinfo.plist", info.as_str())]))?;
        assert_eq!(saved(&import(&source, "A", &[])?)?.1.style, expected, "{entries}");
    }
    Ok(())
}

#[test]
fn a_group_whose_name_no_class_can_have_becomes_individual_pairs() -> Result<(), String> {
    let doc = import(&read(&kerned(&"n".repeat(65)))?, "AOTV", &[])?;
    let (pairs, features) = saved(&doc)?;
    assert_eq!(pairs, "AO 10, AT -20, AV -40, VO -80, VT -80, VV -40");
    assert!(features.kerning_classes.left.is_empty() && features.kerning_classes.pairs.is_empty());
    Ok(())
}

/// Each source keeps the kerning of its own glyphs. A class whose name the first source uses gets another one, and the
/// first source gives the font information.
#[test]
fn the_kerning_of_several_sources_is_kept_apart() -> Result<(), String> {
    let info = |family: &str| format!("<dict><key>familyName</key><string>{family}</string></dict>");
    let source = |family: &str, left: &str, right: &str, amount: i32| {
        let glyphs = [(left, format!("{:04X}", left.as_bytes()[0])), (right, format!("{:04X}", right.as_bytes()[0]))];
        let glyphs: Vec<_> = glyphs.iter().map(|(name, code)| (*name, code.as_str(), BOX)).collect();
        let groups = format!(
            "<dict><key>public.kern1.side</key><array><string>{left}</string></array>\
            <key>public.kern2.side</key><array><string>{right}</string></array></dict>"
        );
        let kerning = format!("<dict><key>public.kern1.side</key><dict><key>public.kern2.side</key><integer>{amount}</integer></dict></dict>");
        let info = info(family);
        read(&font(&glyphs, &[("fontinfo.plist", info.as_str()), ("groups.plist", groups.as_str()), ("kerning.plist", kerning.as_str())]))
    };
    let (first, second) = (source("First", "A", "V", -40)?, source("Second", "T", "O", -70)?);
    let chosen = |characters: &str| Selection { characters: characters.into(), names: Vec::new() };
    let (first, second) = (Font::Source(&first), Font::Source(&second));
    let doc = assemble(&[(0, &first, chosen("AV")), (1, &second, chosen("TO"))], &[1, 0, 1, 0]).map_err(|(_, error)| error)?;
    assert_eq!(doc.artboards.iter().map(|board| board.name.as_str()).collect::<Vec<_>>(), ["U+0054", "U+0041", "U+004F", "U+0056"]);
    assert_eq!(doc.unknown[KEY]["family"], "First");
    let (_, features) = saved(&doc)?;
    let names = |classes: &[KerningClass]| classes.iter().map(|class| (class.name.clone(), class.glyphs.concat())).collect::<Vec<_>>();
    let named = |classes: [(&str, &str); 2]| classes.map(|(name, glyphs)| (name.to_owned(), glyphs.to_owned()));
    assert_eq!(names(&features.kerning_classes.left), named([("side", "A"), ("side 2", "T")]));
    assert_eq!(names(&features.kerning_classes.right), named([("side", "V"), ("side 2", "O")]));
    let pairs: Vec<_> = features.kerning_classes.pairs.iter().map(|pair| (pair.left.as_str(), pair.right.as_str(), pair.amount)).collect();
    assert_eq!(pairs, [("side", "side", -40), ("side 2", "side 2", -70)]);
    Ok(())
}

/// The glyphs offered for an import are those that it accepts.
#[test]
fn only_glyphs_that_can_be_imported_are_offered() -> Result<(), String> {
    let outside = BOX.replace("x='", "x='9");
    let open = BOX.replacen("type='line'", "type='move'", 1);
    let source = read(&font(
        &[
            ("A", "0041", BOX),
            ("A.old", "0042", BOX),
            ("B", "0042", BOX),
            ("C", "0043", &open),
            ("space", "0020", ""),
            ("A.alt", "", BOX),
            ("blank", "", ""),
            ("far", "", &outside),
        ],
        &[],
    ))?;
    let offered = |source: FontSource| -> Result<_, String> {
        let contents = super::super::Contents::folder(ReadSource { font: source, sha256: String::new(), size: 0 });
        let browse = crate::FontOutlineBrowse { name: "Test.ufoz".into(), path: None, contents: contents.into(), faces: None };
        let offered = browse.importable(0).map_err(|error| error.to_string())?;
        Ok((offered.characters.to_vec(), offered.glyphs.to_vec()))
    };
    let mut wide = source.clone();
    wide.glyphs.get_mut("A").ok_or("Missing A")?.width = 1e6;
    assert_eq!(offered(source)?, (vec!['A'], vec!["A.alt".to_owned()]));
    assert_eq!(offered(wide)?.0, Vec::<char>::new(), "a drawing cannot hold the advance of A");
    Ok(())
}

#[test]
fn only_a_chosen_character_must_have_one_glyph() -> Result<(), String> {
    let source = read(&font(&[("A", "0041", BOX), ("A.old", "0041", BOX), ("B", "0042", BOX), ("space", "0020", "")], &[]))?;
    assert_eq!(import(&source, "B", &[])?.artboards.len(), 1);
    for (characters, message) in [
        ("A", "More than one glyph of the font source has this character."),
        ("C", "The font does not map this character."),
        ("BB", "Enter distinct characters with visible outlines."),
        (" ", "Enter distinct characters with visible outlines."),
    ] {
        let error = import(&source, characters, &[]).err().ok_or("The characters were accepted")?;
        assert!(error.starts_with(message), "{error}");
    }
    Ok(())
}

/// A record can give its sizes in a ZIP64 field while the archive has only the 32-bit end record.
#[test]
fn an_archive_counts_the_sizes_in_its_zip64_fields() -> Result<(), String> {
    let files = font(&[("A", "0041", BOX)], &[]);
    let expanded = files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>();
    let mut zip = archive(&files)?;
    let size = |zip: &[u8]| Ok::<_, String>(from_archive(zip).ok_or("The archive was not recognized.")??.size);
    assert_eq!(size(&zip)?, expanded);

    // The record of the last file, a 46-byte header and the name, ends at the 22-byte end record.
    let (name, bytes) = files.last().ok_or("Missing fixture file")?;
    let end = zip.len() - 22;
    let record = end - 46 - format!("Test.ufo/{name}").len();
    let directory = zip[end + 12..end + 16].try_into().map(u32::from_le_bytes).map_err(|_| "Missing directory size")?;
    zip[end + 12..end + 16].copy_from_slice(&(directory + 20).to_le_bytes());
    zip[record + 20..record + 28].fill(0xFF);
    zip[record + 30..record + 32].copy_from_slice(&20_u16.to_le_bytes());
    // The id and length of the field, then the unpacked and the packed size of the stored file.
    let mut field = vec![1, 0, 16, 0];
    field.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    field.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    drop(zip.splice(end..end, field));
    assert_eq!(size(&zip)?, expanded);
    Ok(())
}

#[test]
fn commands_read_archives_and_check_the_glyph_names() -> Result<(), String> {
    let data = |bytes: &[u8]| vectorcraft_format::base64_encode(bytes);
    let files = font(&[("A", "0041", BOX), ("A.alt", "", BOX)], &[]);
    let ufoz = archive(&files)?;
    let mut session = crate::Session::new();
    let input = json!({"name": "Test.ufoz", "dataBase64": data(&ufoz)});
    let browse = super::super::FontOutlineBrowse::read(&input).map_err(|error| error.to_string())?;
    assert_eq!(browse.size() - ufoz.len(), files.iter().map(|(_, bytes)| bytes.len()).sum::<usize>());
    let coverage = session.execute("document.fontFileCoverage", &input).map_err(|error| error.to_string())?;
    let hash = craft_font_store::sha256_hex(&ufoz);
    assert_eq!(coverage, json!({"faceIndex": 0, "characters": "A", "glyphs": ["A.alt"], "coveragePartial": false, "sourceSha256": hash}));
    let ttf = export_saved(&import(&read(&font(&[("A", "0041", BOX)], &[]))?, "A", &[])?, "ttf")?;
    let standalone =
        session.execute("document.fontFileCoverage", &json!({"name": "Test.ttf", "dataBase64": data(&ttf)})).map_err(|error| error.to_string())?;
    assert!(standalone.get("sourceSha256").is_none());
    for (bytes, options, message) in [
        (&ufoz, json!({}), "Enter 1 to 256 characters to import."),
        (&ufoz, json!({"glyphs": ["A.alt", "A.alt"]}), "Supply a list of distinct glyph names."),
        (&ufoz, json!({"glyphs": "A.alt"}), "Supply a list of distinct glyph names."),
        (&ufoz, json!({"characters": "A", "faceIndex": 1}), "The font file has no face at that index."),
        (&ttf, json!({"characters": "A", "glyphs": ["A.alt"]}), "Choose glyphs by name only from a UFO font source."),
        (&ttf, json!({"characters": "A", "sourceSha256": hash}), "Supply sourceSha256 only for a UFO font source."),
        (&ufoz, json!({"characters": "A", "sourceSha256": 7}), "Supply the font source's SHA-256 as text."),
        (&ufoz, json!({"characters": "A", "sourceSha256": "old"}), "The selected font source changed. Choose it again."),
    ] {
        let mut params = options.clone();
        params["name"] = json!("Test");
        params["dataBase64"] = json!(data(bytes));
        let error = session.execute("document.importFontOutlines", &params).err().ok_or("The options were accepted")?.to_string();
        assert!(error.contains(message), "{options}: {error}");
    }
    assert!(session.documents().is_empty());
    let params = json!({"name": "Test.ufoz", "dataBase64": data(&ufoz), "glyphs": ["A.alt"], "sourceSha256": hash});
    let imported = session.execute("document.importFontOutlines", &params).map_err(|error| error.to_string())?;
    assert_eq!((&imported["glyphs"], &imported["warning"]), (&json!(1), &json!(LIMITATIONS)));
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_font_folder_is_read_where_it_lies_and_never_outside_it() -> Result<(), String> {
    let folder = crate::tests_links::Folder::new("ufo-import");
    let io = |error: std::io::Error| error.to_string();
    std::fs::create_dir_all(folder.file("Test.ufo/glyphs")).map_err(io)?;
    let files = font(&[("A", "0041", BOX), ("A.alt", "", BOX)], &[]);
    for (name, bytes) in &files {
        std::fs::write(folder.file(&format!("Test.ufo/{name}")), bytes).map_err(io)?;
    }
    let path = folder.file("Test.ufo");
    let mut session = crate::Session::new();
    let faces = session.execute("document.fontCollectionFaces", &json!({"path": path})).map_err(|error| error.to_string())?;
    assert_eq!(faces, json!({"collection": false}));
    let font = crate::FontOutlineBrowse::read(&json!({"path": path})).map_err(|error| error.to_string())?;
    assert_eq!((font.name(), font.is_source()), ("Test.ufo", true));
    let params = font.import_source(0, "A", &["A.alt".into()], None);
    assert_eq!(params["path"], json!(path));
    let coverage = session.execute("document.fontFileCoverage", &json!({"path": path})).map_err(|error| error.to_string())?;
    let mut framed = Vec::new();
    for name in ["metainfo.plist", "layercontents.plist", "glyphs/contents.plist", "glyphs/g0.glif", "glyphs/g1.glif"] {
        let (_, bytes) = files.iter().find(|(file, _)| file == name).ok_or("Missing fixture file")?;
        framed.extend_from_slice(&(name.len() as u64).to_be_bytes());
        framed.extend_from_slice(name.as_bytes());
        framed.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        framed.extend_from_slice(bytes);
    }
    assert_eq!(coverage["sourceSha256"], craft_font_store::sha256_hex(&framed));
    assert_eq!(params["sha256"], coverage["sourceSha256"]);
    let params = json!({"sources": [params]});
    session.execute("document.importFontOutlines", &params).map_err(|error| error.to_string())?;
    let state = session.active().ok_or("Missing drawing")?;
    assert_eq!(state.doc.artboards.len(), 2);
    assert_eq!(state.imported_from.as_deref(), Some(path.as_str()));

    // The import left the features of the source out, so a file in its folder is not replaced unasked.
    let features = folder.file("Test.ufo/features.fea");
    std::fs::write(&features, "# source features\n").map_err(io)?;
    let known = crate::cmd::fileio::KnownFiles::new([path.as_str()]);
    // Another name of a file of the source, outside the folder.
    let linked = folder.file("linked.fea");
    std::fs::hard_link(&features, &linked).map_err(io)?;
    for target in [features.clone(), folder.file("Test.ufo/glyphs/../features.fea"), linked] {
        let error = session.execute("document.exportFontFeatures", &json!({"path": target})).err().ok_or("A source file was replaced")?;
        assert!(error.to_string().contains("acknowledgeLoss"), "{error}");
        assert!(known.contains(target.as_ref()), "{target}");
    }
    assert_eq!(std::fs::read_to_string(&features).map_err(io)?, "# source features\n");
    let beside = folder.file("Test.ufo.fea");
    std::fs::write(&beside, "").map_err(io)?;
    std::fs::hard_link(&beside, folder.file("beside.fea")).map_err(io)?;
    assert!(!known.contains(beside.as_ref()));
    // The font folder is not listed outside the read roots: a file with several names may then be one of the source, so
    // the export asks, but it is not known to be one.
    let root = folder.file("");
    let roots = crate::file_access::AutomationRoots::new(&[], &[std::path::Path::new(&root)])?;
    crate::file_access::confine(roots.as_ref(), || {
        let error = session.execute("document.exportFontFeatures", &json!({"path": beside})).err().ok_or("A possible source was replaced")?;
        assert!(error.to_string().contains("acknowledgeLoss"), "{error}");
        assert!(!known.contains(beside.as_ref()));
        Ok::<_, String>(())
    })?;
    session.execute("document.exportFontFeatures", &json!({"path": beside})).map_err(|error| error.to_string())?;
    std::fs::remove_file(&features).map_err(io)?;

    let glyph = folder.file("Test.ufo/glyphs/g0.glif");
    let mut bytes = std::fs::read(&glyph).map_err(io)?;
    bytes.push(b'\n');
    std::fs::write(&glyph, bytes).map_err(io)?;
    let error = session.execute("document.importFontOutlines", &params).err().ok_or("A changed source was accepted")?.to_string();
    assert!(error.contains("The selected font changed. Choose it again.\nTest.ufo"), "{error}");
    let params = json!({"path": path, "characters": "A", "sourceSha256": coverage["sourceSha256"]});
    let error = session.execute("document.importFontOutlines", &params).err().ok_or("A changed source was accepted")?.to_string();
    assert!(error.contains("The selected font source changed. Choose it again."), "{error}");
    assert_eq!(session.documents().len(), 1);
    #[cfg(unix)]
    {
        let outside = folder.file("outside.glif");
        std::fs::rename(&glyph, &outside).map_err(io)?;
        std::os::unix::fs::symlink(&outside, &glyph).map_err(io)?;
        let error = read_folder(&path).err().ok_or("A link to a file outside the folder was followed")?;
        assert!(error.contains("outside the font folder"), "{error}");
    }
    std::fs::remove_file(&glyph).map_err(io)?;
    let error = read_folder(&path).err().ok_or("A missing glyph file was accepted")?;
    assert!(error.contains("g0.glif"), "{error}");
    Ok(())
}
