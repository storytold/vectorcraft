//! Type 1 fonts embedded in the file: their encrypted part (`eexec`) is read for their glyphs
//! (Adobe Type 1 Font Format, chapters 6 and 7), so their type keeps the font's own widths, and
//! glyphs that stand for no character are drawn from their outlines. The font is the one of
//! [`vectorcraft_testkit::type1`].

use vectorcraft_doc::{NodeKind, TextObject};
use vectorcraft_testkit::type1::{OWN, cs, font, font_private, font_with};

use super::tests::{all, bounds, check, program_warnings, read};
use crate::import::import;

fn texts(r: &crate::Imported) -> Vec<TextObject> {
    all(&r.document)
        .iter()
        .filter_map(|n| match &n.kind {
            NodeKind::Text(t) => Some((**t).clone()),
            _ => None,
        })
        .collect()
}

fn program(encoding: &str, hex: bool, body: &str) -> crate::Imported {
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    import(&[head, font(encoding, hex), format!("{body}\nshowpage\n%%EOF\n").into_bytes()].concat()).unwrap()
}

#[test]
fn embedded_type1_type_keeps_the_fonts_widths() {
    for hex in [true, false] {
        let r = program(OWN, hex, "/TestOne findfont 50 scalefont setfont 10 20 moveto (AB) show");
        assert!(program_warnings(&r.warnings).is_empty(), "{:?}", r.warnings);
        let t = texts(&r);
        assert_eq!(t.len(), 1, "{:?}", all(&r.document));
        assert_eq!(t[0].plain_text(), "AB");
        assert_eq!(t[0].runs[0].style.font_family, "Test One");
        // B starts where A's 600 units end, whatever the font laid out.
        let o: Vec<f64> = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]).glyphs.iter().map(|g| g.origin.x).collect();
        assert!((o[1] - o[0] - 30.0).abs() < 0.05, "{o:?}");
    }
}

/// Type in an embedded font whose family isn't available keeps the font's name and shows in the
/// fallback font, and the import says so as PDF import does: each such family once, in the order
/// its type comes. A family that is available isn't named.
#[test]
fn type_in_fonts_that_arent_available_is_named_in_a_warning() {
    let r = program(
        OWN,
        false,
        "/TestOne findfont 50 scalefont setfont 10 20 moveto (AB) show 10 60 moveto (BA) show \
         /Nowhere-Bold 12 selectfont 10 80 moveto (x) show /Inter-Regular 12 selectfont 10 90 moveto (y) show",
    );
    assert_eq!(texts(&r).iter().map(|t| t.runs[0].style.font_family.as_str()).collect::<Vec<_>>(), ["Test One", "Test One", "Nowhere", "Inter"]);
    // PDF import's words: the font the file carries draws its type, the one it only names doesn't.
    assert_eq!(
        r.warnings,
        [
            "fonts that aren't available show as the file draws them, in the fonts it carries, until their text is edited (then in the fallback font): Test One",
            "fonts that aren't available show in the fallback font until they are: Nowhere",
        ]
    );
    // A font found by name keeps no glyphs of the file's: it shows in the fallback font, as before.
    let by_name: Vec<_> = texts(&r).into_iter().filter(|t| t.runs[0].style.font_family != "Test One").collect();
    assert_eq!(by_name.len(), 2);
    assert!(by_name.iter().all(|t| t.file_fonts.is_none()));
}

/// The glyphs of type laid out in the document's fonts: each one's outline (text space) and origin,
/// and whether a font the file carries draws it.
fn laid_out(t: &TextObject) -> Vec<(craft_geom::Rect, f64, bool)> {
    use kurbo::Shape;
    let db = vectorcraft_text::FontDb::global();
    vectorcraft_text::layout(db, t).glyphs.iter().map(|g| (g.outline.bounding_box(), g.origin.x, db.is_file_font(g.font_id))).collect()
}

/// Type in a Type 1 font the file carries, whose family isn't available, is drawn with the file's
/// glyphs, as PDF import keeps a PDF's fonts (#4568): A the square and B the triangle, at the
/// font's own advances (no tracking makes up for a stand-in's), not in the fallback font.
#[test]
fn embedded_type1_type_draws_with_the_files_glyphs() {
    draws_the_files_glyphs(&program(OWN, false, "/TestOne findfont 50 scalefont setfont 10 20 moveto (AB) show"));
}

/// "AB" in `/TestOne` drawn with the file's glyphs: the square and the triangle, B starting where
/// A's 600 units end.
fn draws_the_files_glyphs(r: &crate::Imported) {
    let t = &texts(r)[0];
    assert!(t.file_fonts.is_some(), "{:?}", r.warnings);
    let glyphs = laid_out(t);
    assert_eq!(glyphs.len(), 2);
    assert!(glyphs.iter().all(|g| g.2), "every glyph the file's: {glyphs:?}");
    // The square is 400 by 500 units, the triangle 500 by 400, at 50 points an em.
    let (a, b) = (glyphs[0].0, glyphs[1].0);
    assert!((a.width() - 20.0).abs() < 0.05 && (a.height() - 25.0).abs() < 0.05, "{a:?}");
    assert!((b.width() - 25.0).abs() < 0.05 && (b.height() - 20.0).abs() < 0.05, "{b:?}");
    // B starts where A's 600 units end, with no tracking.
    assert!((glyphs[1].1 - glyphs[0].1 - 30.0).abs() < 0.05, "{glyphs:?}");
    assert!(t.runs.iter().all(|r| r.style.tracking == 0.0), "{:?}", t.runs);
}

/// The encrypted part's other definitions are stepped over whole when looking for its
/// `CharStrings`: strings with escaped and nested parentheses, nested procedures holding comments
/// and strings, comments, hexadecimal strings and dictionaries. `CharStrings` written inside a
/// string or a comment, with a charstring of its own, isn't taken for the font's.
#[test]
fn the_encrypted_parts_other_definitions_are_stepped_over() {
    let extra: &[u8] = b"/OtherSubrs [ { (a\\) } (b) {c) { % } ( {\n} } ] ND\n\
        /p { {} (}) /CharStrings 2 dict dup begin /A 1 RD x ND end } def\n\
        /x <0A 0b\n 1F> def\n\
        /d << /k (() /CharStrings 2 dict) /m << >> >> def\n\
        % /CharStrings 2 dict dup begin /A 1 RD x ND end\n\
        (/CharStrings 2 \\( dict dup begin /A 1 RD x ND end) pop\n";
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    let body = b"/TestOne findfont 50 scalefont setfont 10 20 moveto (AB) show\nshowpage\n%%EOF\n".to_vec();
    let r = import(&[head, font_private(OWN, false, &[], None, extra), body].concat()).unwrap();
    draws_the_files_glyphs(&r);
}

/// A family whose regular style the file carries but whose bold it only names: the regular is
/// drawn in the kept font and the bold in the fallback font, and the warning says both.
#[test]
fn a_carried_style_leaves_a_named_style_of_its_family_in_the_fallback_warning() {
    let r = program(OWN, false, "/TestOne findfont 50 scalefont setfont 10 20 moveto (A) show /TestOne-Bold 12 selectfont 10 80 moveto (x) show");
    assert_eq!(texts(&r).iter().map(|t| t.runs[0].style.font_style.as_str()).collect::<Vec<_>>(), ["Regular", "Bold"]);
    assert_eq!(
        r.warnings,
        [
            "fonts that aren't available show as the file draws them, in the fonts it carries, until their text is edited (then in the fallback font): Test One",
            "fonts that aren't available show in the fallback font until they are: Test One",
        ]
    );
}

/// Type in a font the file only names keeps the fallback font, and the spacing set for it, also
/// when its family and style are those of a font the file carries (`TestOne-Roman` beside the
/// embedded `TestOne`): only type shown in the carried font gets the font kept from it.
#[test]
fn a_named_font_in_a_carried_family_and_style_keeps_the_fallback_font() {
    let r = program(OWN, false, "/TestOne findfont 50 scalefont setfont 10 20 moveto (A) show /TestOne-Roman 50 selectfont 10 60 moveto (AA) show");
    let t = texts(&r);
    assert_eq!(t.len(), 2, "{:?}", all(&r.document));
    assert_eq!((t[1].runs[0].style.font_family.as_str(), t[1].runs[0].style.font_style.as_str()), ("Test One", "Regular"));
    assert!(t[0].file_fonts.is_some());
    assert!(t[1].file_fonts.is_none(), "the named font's type isn't drawn in the carried font");
    // The warning says so for each: one drawn as the file draws it, one in the fallback font.
    assert_eq!(
        r.warnings,
        [
            "fonts that aren't available show as the file draws them, in the fonts it carries, until their text is edited (then in the fallback font): Test One",
            "fonts that aren't available show in the fallback font until they are: Test One",
        ]
    );
}

/// A character the file draws with a different glyph from the one the kept font already has for
/// it (here a second font of the same name whose A is a narrower square) can't go in that font:
/// that string comes in as outlines, the first stays type in the file's glyphs.
#[test]
fn a_second_glyph_for_a_character_keeps_its_type_as_outlines() {
    let narrow = cs(&[(&[0, 600], 13), (&[100, 0], 21), (&[200, 0], 5), (&[0, 500], 5), (&[-200, 0], 5), (&[], 9), (&[], 14)]);
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
    let file = [
        head,
        font(OWN, false),
        b"/TestOne findfont 50 scalefont setfont 10 20 moveto (A) show\n".to_vec(),
        font_with(OWN, false, &[], Some(narrow)),
        b"/TestOne findfont 50 scalefont setfont 10 60 moveto (A) show\nshowpage\n%%EOF\n".to_vec(),
    ]
    .concat();
    let r = import(&file).unwrap();
    let t = texts(&r);
    assert_eq!(t.len(), 1, "{:?}", all(&r.document));
    let glyphs = laid_out(&t[0]);
    assert_eq!(glyphs.len(), 1);
    assert!(glyphs.iter().all(|g| g.2));
    let paths: Vec<_> = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| bounds(n)).collect();
    assert!(paths.iter().any(|b| (b.width() - 10.0).abs() < 0.05 && (b.height() - 25.0).abs() < 0.05), "the narrow A as outlines: {paths:?}");
}

#[test]
fn embedded_type1_fonts_measure_and_outline_their_glyphs() {
    let fonts = String::from_utf8(font(OWN, true)).unwrap();
    check(&format!("{fonts} /TestOne findfont 50 scalefont setfont (AB) stringwidth pop 55 sub abs 0.01 lt"));
    check(&format!(
        "{fonts} /TestOne findfont 50 scalefont setfont newpath 10 20 moveto (A) true charpath pathbbox 45 sub abs 0.01 lt \
         exch 35 sub abs 0.01 lt and exch 20 sub abs 0.01 lt and exch 15 sub abs 0.01 lt and"
    ));
    check(&format!("{fonts} /TestOne findfont /CharStrings get /A known"));
}

/// A glyph whose name says no character (`g1`) is drawn from the font.
#[test]
fn embedded_type1_glyphs_without_a_character_are_drawn() {
    let r = program(OWN, true, "/TestOne findfont 50 scalefont setfont 10 20 moveto (C) show");
    assert!(texts(&r).is_empty());
    let paths: Vec<_> = all(&r.document).iter().filter(|n| matches!(n.kind, NodeKind::Path { .. })).map(|n| bounds(n)).collect();
    assert_eq!(paths.len(), 1);
    assert!((paths[0].x0 - 10.0).abs() < 0.01 && (paths[0].width() - 25.0).abs() < 0.01 && (paths[0].height() - 20.0).abs() < 0.01, "{paths:?}");
}

/// A font in the standard encoding takes the standard names of its codes (PLRM 3rd ed.,
/// Appendix E.5), so its glyphs and widths are found.
#[test]
fn standard_encoding_fonts_find_their_glyphs() {
    let fonts = String::from_utf8(font("StandardEncoding", true)).unwrap();
    check(&format!("{fonts} /TestOne findfont 50 scalefont setfont (AB) stringwidth pop 55 sub abs 0.01 lt"));
    let r = read(&format!("{fonts} /TestOne findfont 50 scalefont setfont 10 20 moveto (AB) show"));
    assert_eq!(texts(&r)[0].plain_text(), "AB");
}

/// A font found by name (its program not in the file), re-encoded with glyph names at other
/// codes, sets the characters its names say, not its codes read as Latin-1.
#[test]
fn named_fonts_set_the_characters_their_glyph_names_say() {
    let r = read(
        "/Helvetica findfont dup length dict begin { 1 index /FID ne { def } { pop pop } ifelse } forall\n\
         /Encoding 256 array 0 1 255 { 1 index exch /.notdef put } for dup 1 /H put dup 2 /i put dup 3 /eacute put def\n\
         currentdict end /Helv-Re exch definefont pop /Helv-Re 20 selectfont 10 20 moveto (\\001\\002\\003) show",
    );
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "Hié");
}

/// Names that only the Adobe Glyph List has, of Cyrillic and Central European letters, set those
/// letters too. A name for a small capital, which has no character of its own, leaves its code.
#[test]
fn named_fonts_set_the_letters_of_the_glyph_list() {
    let r = read(
        "/Helvetica findfont dup length dict begin { 1 index /FID ne { def } { pop pop } ifelse } forall\n\
         /Encoding StandardEncoding 256 array copy dup 200 /afii10049 put dup 201 /ccaron put dup 202 /ohungarumlaut put dup 65 /Asmall put def\n\
         currentdict end /Helv-Re exch definefont pop /Helv-Re 20 selectfont 10 20 moveto (\\310\\311\\312A) show",
    );
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "ЯčőA");
}

/// A font whose encoding is a copy of `StandardEncoding` (a different array, so not known as the
/// standard encoding) still finds each code's glyph by its character's name, not `.notdef`.
#[test]
fn copied_standard_encodings_find_their_glyphs() {
    let fonts = String::from_utf8(font("StandardEncoding 256 array copy", true)).unwrap();
    check(&format!("{fonts} /TestOne findfont 50 scalefont setfont (AB) stringwidth pop 55 sub abs 0.01 lt"));
    let r = read(&format!("{fonts} /TestOne findfont 50 scalefont setfont 10 20 moveto (AB) show"));
    assert_eq!(texts(&r)[0].plain_text(), "AB");
}

/// Subroutines 1 to 8 each calling the one below four times (`callsubr` 10, `return` 11), and
/// A a square drawn after calling subroutine 8: a few bytes that run some 260,000 operations.
fn heavy_font() -> String {
    let mut subrs = vec![cs(&[(&[], 11)])];
    for k in 1..=8 {
        subrs.push(cs(&[(&[k - 1], 10), (&[k - 1], 10), (&[k - 1], 10), (&[k - 1], 10), (&[], 11)]));
    }
    let a = cs(&[(&[0, 600], 13), (&[8], 10), (&[100, 0], 21), (&[400, 0], 5), (&[0, 500], 5), (&[-400, 0], 5), (&[], 9), (&[], 14)]);
    String::from_utf8(font_with(OWN, true, &subrs, Some(a))).unwrap()
}

/// Running a glyph's charstrings counts the bytes of every subroutine call, for the operation
/// budget; and the glyph still draws.
#[test]
fn running_a_type1_glyph_counts_its_subroutine_calls() {
    let program = heavy_font();
    let at = program.find("eexec\n").unwrap() + "eexec\n".len();
    let font = super::type1::parse(&program.as_bytes()[at..]).unwrap();
    let gid = font.font.glyph_names().find(|(_, n)| *n == "A").unwrap().0.to_u32();
    let font = super::type1::Embedded::Type1(std::rc::Rc::new(font));
    let (outline, w) = font.glyph(gid).unwrap();
    assert!((w - 0.6).abs() < 1e-9 && !outline.elements().is_empty(), "{w}");
    let work = font.take_work();
    assert!(work > 4u64.pow(8), "{work}");
    assert_eq!(font.take_work(), 0);
    check(&format!("{program} /TestOne findfont 50 scalefont setfont (A) stringwidth pop 30 sub abs 0.01 lt"));
}

/// The evaluator limits each glyph, not the file: measuring a glyph whose subroutines run a
/// quarter of a million operations in a loop ends within the operation budget.
#[test]
fn type1_glyphs_measured_in_a_loop_run_out_of_the_budget() {
    super::tests::runs_out_of_budget(&format!("{} /TestOne findfont 50 scalefont setfont {{ (A) stringwidth pop pop }} loop", heavy_font()));
}

/// One long string of a costly glyph pays for each glyph as it is measured: a million copies of
/// the glyph above stop at the operation budget after a few hundred, instead of all running first.
#[test]
fn a_long_string_of_type1_glyphs_runs_out_of_the_budget() {
    super::tests::runs_out_of_budget(&format!(
        "{} /TestOne findfont 50 scalefont setfont /s 1000000 string def 0 1 999999 {{ s exch 65 put }} for s stringwidth pop pop",
        heavy_font()
    ));
}

/// `eexec`'s search for `cleartomark` reads the encrypted part: on a large reusable file in a
/// loop it runs out of the operation budget instead of reading megabytes a pass for free.
#[test]
fn eexec_on_a_large_file_in_a_loop_runs_out_of_the_budget() {
    super::tests::runs_out_of_budget(
        "/s 4000000 string def s 3999980 (cleartomark) putinterval /f s /ReusableStreamDecode filter def\n\
         { f resetfile f eexec cleartomark } loop",
    );
}
