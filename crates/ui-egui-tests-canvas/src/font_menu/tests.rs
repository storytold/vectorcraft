use std::sync::Arc;

/// The font list draws each family's sample in its own face, and egui hints text by default, so a TrueType face
/// without hinting instructions goes through the automatic hinter. A Hebrew letter in such a face that is a bar 20
/// by 700 thousandths of an em lays out. The layout runs on a thread of its own, and the test fails when it has not
/// ended after 300 s.
#[test]
fn a_face_without_hinting_instructions_lays_out_a_tall_hebrew_letter() {
    use egui::epaint::text::{FontData, FontDefinitions, FontFamily, FontId, FontTweak, Fonts, TextOptions};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let mut glyph = FileGlyph { ch: '\u{5d1}', outline: Default::default(), advance: 300.0 };
    glyph.outline.move_to((0.0, 0.0));
    glyph.outline.line_to((0.0, 700.0));
    glyph.outline.line_to((20.0, 700.0));
    glyph.outline.line_to((20.0, 0.0));
    glyph.outline.close_path();
    let info = FileFontInfo { family: "Unhinted Bar".into(), style: "Regular".into(), ..Default::default() };
    let bytes = build_file_font(&info, &[glyph]).unwrap();
    let family = FontFamily::Name("Unhinted Bar".into());
    let mut definitions = FontDefinitions::empty();
    definitions.font_data.insert("Unhinted Bar".into(), Arc::new(FontData::from_owned(bytes).tweak(FontTweak::default())));
    definitions.families.insert(family.clone(), vec!["Unhinted Bar".into()]);
    let options = TextOptions::default();
    assert!(options.font_hinting, "egui hints text by default");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut fonts = Fonts::new(options, definitions);
        let mut view = fonts.with_pixels_per_point(1.0);
        let font_id = FontId::new(14.0, family);
        let in_face = view.has_glyph(&font_id, '\u{5d1}');
        let galley = view.layout_no_wrap("\u{5d1}".into(), font_id, egui::Color32::BLACK);
        tx.send((in_face, galley.size())).ok()
    });
    let (in_face, size) = rx.recv_timeout(std::time::Duration::from_secs(300)).unwrap_or_else(|e| panic!("laying out U+05D1: {e}"));
    assert!(in_face, "the face maps U+05D1");
    assert!(size.x > 0.0, "the letter is laid out with its advance: {size:?}");
}
