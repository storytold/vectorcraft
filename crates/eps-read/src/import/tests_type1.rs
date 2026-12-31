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

/// A program that sets a copy of Helvetica, 20 points, whose encoding has the names `names` (`dup 200 /ccaron
/// put …`), and runs `body`.
pub(super) fn helvetica_with(names: &str, body: &str) -> crate::Imported {
    let setup = named_font_setup("Helvetica", names);
    read(&format!("{setup} {body}"))
}

/// Set a named font with a custom encoding without changing its font name.
fn named_font_setup(font: &str, names: &str) -> String {
    format!(
        "/{font} findfont dup length dict begin {{ 1 index /FID ne {{ def }} {{ pop pop }} ifelse }} forall\n\
         /Encoding StandardEncoding 256 array copy {names} def currentdict end /TestEncoding exch definefont pop\n\
         /TestEncoding 20 selectfont"
    )
}

/// Install the synthetic font that forms lam with alef through a required ligature.
pub(super) fn required_ligature_setup() -> String {
    static FONT: std::sync::Once = std::sync::Once::new();
    FONT.call_once(|| {
        let font = vectorcraft_text::test_fonts::lam_alef_font(b"rlig").unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    });
    named_font_setup("LamtestRlig-Regular", "dup 200 /uni0627 put dup 201 /uni0644 put dup 202 /uni06440627 put")
}

/// Separate positioned lam and alef while keeping the required ligature of a single code.
#[test]
fn required_ligatures_only_split_across_codes() {
    let setup = required_ligature_setup();
    let r = read(&format!("{setup} 10 20 moveto (\\310\\311) [20 20] xshow 10 50 moveto (\\312) show"));
    let t = texts(&r);
    let [separate, joined] = t.as_slice() else { panic!("{t:#?}") };
    let mut drawn = drawn_at(separate);
    drawn.sort_by(|a, b| a.1.total_cmp(&b.1));
    let [(alef, left), (lam, right)] = drawn.as_slice() else { panic!("{drawn:?}") };
    assert_eq!((*alef, *lam), ('\u{0627}', '\u{0644}'));
    assert!((right - left - 20.0).abs() < 0.05, "{drawn:?}");
    assert_eq!(drawn_at(joined).len(), 1);
}

/// In one string, letters of separate codes are placed one by one and those of one code stay joined, also where
/// the string is set in several pieces.
#[test]
fn a_ligature_of_one_code_stays_beside_letters_of_separate_codes() {
    let setup = required_ligature_setup();
    // Lam and alef joined at the left, then alef and lam.
    for moves in ["20 20 20", "20 300 20"] {
        let r = read(&format!("{setup} 10 20 moveto (\\312\\310\\311) [{moves}] xshow"));
        let mut drawn: Vec<(char, f64)> = texts(&r).iter().flat_map(drawn_at).collect();
        drawn.sort_by(|a, b| a.1.total_cmp(&b.1));
        let [(joined, first), (alef, left), (lam, right)] = drawn.as_slice() else { panic!("{moves}: {drawn:?}") };
        assert_eq!((*joined, *alef, *lam), ('\u{0644}', '\u{0627}', '\u{0644}'), "{moves}");
        assert!((first - 10.0).abs() < 0.05, "{moves}: {drawn:?}");
        assert!((left - first - 20.0).abs() < 0.05, "{moves}: {drawn:?}");
        let apart = if moves == "20 20 20" { 20.0 } else { 300.0 };
        assert!((right - left - apart).abs() < 0.05, "{moves}: {drawn:?}");
    }
}

/// Set a standard ligature of one left-to-right code and keep the next code at the file's position.
#[test]
fn a_left_to_right_ligature_of_one_code_keeps_the_files_spacing() {
    static FONT: std::sync::Once = std::sync::Once::new();
    FONT.call_once(|| {
        let font = vectorcraft_text::test_fonts::ligature_caret_font(None).unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    });
    let setup = named_font_setup("CarettestSans-Regular", "dup 200 /f_i put");
    for (codes, first, second) in [("\\310i", 'f', 'i'), ("i\\310", 'i', 'f')] {
        let program = format!("{setup} 10 20 moveto ({codes}) [20 300] xshow");
        let r = read(&program);
        let drawn: Vec<_> = texts(&r).iter().flat_map(drawn_at).collect();
        let [(a, left), (b, right)] = drawn.as_slice() else { panic!("{codes}: {drawn:?}") };
        assert_eq!((*a, *b), (first, second), "{codes}");
        assert!((left - 10.0).abs() < 0.05, "{codes}: {drawn:?}");
        assert!((right - 30.0).abs() < 0.05, "{codes}: {drawn:?}");
        check(&format!("{setup} gsave nulldevice 10 20 moveto ({codes}) [20 300] xshow currentpoint pop grestore 330 sub abs 0.01 lt"));
    }
}

/// Type at a code whose glyph name says no character has the code's own letter, with a warning that counts as a
/// loss when the type or its outline is painted. Measuring it, and a name of a code that shows nothing, give none.
#[test]
fn glyph_names_that_say_no_character_are_noted_where_type_shows() {
    use super::text::UNREAD_NAMES;
    let names = "dup 200 /nosuchglyph put dup 201 /controlHT put dup 202 /.notdef put dup 32 /nosuchblank put";
    let cases = [
        // The code is that of a space.
        ("( ) show", 1),
        ("(A ) [20 3 20 0] xyshow", 1),
        ("( ) stringwidth pop pop", 0),
        ("(\\310) show", 1),
        ("(A\\310) [20 20] xshow", 1),
        ("(\\310) false charpath fill", 1),
        ("(\\310) stringwidth pop pop", 0),
        ("(\\310) false charpath newpath", 0),
        // The second code stays on the baseline and has no paint.
        ("{pop pop nulldevice} (A ) kshow", 0),
        ("{pop pop nulldevice} (A\\310) kshow", 0),
        // The second code moves across the baseline and is not painted.
        ("{pop pop 0 5 rmoveto nulldevice} (A\\310) kshow", 0),
        ("{pop pop 0 5 rmoveto nulldevice} (\\310A) kshow", 1),
        ("(A) show", 0),
        ("(A\\311) show", 0),
        ("(A\\312) show", 0),
    ];
    for (shown, notes) in cases {
        let r = helvetica_with(names, &format!("10 20 moveto {shown} 0 0 5 5 rectfill"));
        assert_eq!(r.warnings.iter().filter(|w| w.as_str() == UNREAD_NAMES).count(), notes, "{shown}: {:?}", r.warnings);
    }
}

/// Measure exactly the advances used by the outlines of reordered text.
#[test]
fn reordered_stringwidth_agrees_with_charpath() {
    let setup = required_ligature_setup();
    check(&format!(
        "{setup} newpath 10 20 moveto (A\\310\\3111) true charpath currentpoint pop 10 sub \
         (A\\310\\3111) stringwidth pop sub abs 0.01 lt"
    ));
}

/// Measure separate right-to-left codes by the same advances that show uses.
#[test]
fn right_to_left_stringwidth_agrees_with_show() {
    let setup = required_ligature_setup();
    check(&format!(
        "{setup} gsave nulldevice 10 20 moveto (\\310\\311) show currentpoint pop grestore 10 sub \
         (\\310\\311) stringwidth pop sub abs 0.01 lt"
    ));
}

/// Letters that join between a Latin letter and a number, which are drawn one code at a time, are measured
/// as they join, by `stringwidth`, `charpath` and `show`.
#[test]
fn joined_letters_in_mixed_text_measure_as_they_show() {
    static FONT: std::sync::Once = std::sync::Once::new();
    FONT.call_once(|| {
        let font = vectorcraft_text::test_fonts::joining_alternates_font().unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    });
    // Teh and beh, as they are drawn from the left: beh is typed first.
    let setup = named_font_setup("JointestSans-Regular", "dup 200 /uni062A put dup 201 /uni0628 put");
    let shown = "gsave nulldevice 10 20 moveto (A\\310\\3111) show currentpoint pop grestore 10 sub";
    let outlined = "newpath 10 20 moveto (A\\310\\3111) true charpath currentpoint pop 10 sub";
    for moved in [shown, outlined] {
        check(&format!("{setup} {moved} (A\\310\\3111) stringwidth pop sub abs 0.01 lt"));
    }
    // The outlines are where the letters show: the number ends as far before the end as it does alone.
    let right = |text: &str| format!("newpath 10 20 moveto ({text}) true charpath pathbbox pop 3 1 roll pop pop 10 sub ({text}) stringwidth pop sub");
    check(&format!("{setup} {} {} sub abs 0.01 lt", right("A\\310\\3111"), right("1")));
    let alone = "(A) stringwidth pop (\\310) stringwidth pop add (\\311) stringwidth pop add (1) stringwidth pop add";
    check(&format!("{setup} {alone} (A\\310\\3111) stringwidth pop sub abs 0.1 gt"));
    // The outline of the number, the last one, lies where the joined letters end.
    let right = |text: &str| format!("newpath 10 20 moveto ({text}) true charpath pathbbox pop exch pop exch pop");
    let (whole, number) = (right("A\\310\\3111"), right("1"));
    check(&format!("{setup} {whole} {number} sub (A\\310\\311) stringwidth pop sub abs 0.01 lt"));
}

/// The extra movement of a code of both directions is put after the character drawn at its right end, so its
/// own characters stay together.
#[test]
fn a_code_of_both_directions_is_tracked_after_its_rightmost_character() {
    let r = helvetica_with("dup 200 /uni004105D00031 put", "10 20 moveto (\\310) [90] xshow");
    let t = texts(&r);
    let [t] = t.as_slice() else { panic!("{t:#?}") };
    assert_eq!(t.plain_text(), "A\u{5D0}1");
    let tracked: Vec<_> = t.runs.iter().filter(|run| run.style.tracking != 0.0).map(|run| run.text.as_str()).collect();
    assert_eq!(tracked, ["\u{5D0}"]);
}

/// A letter and the combining mark after it in one code are tracked together, whichever of them is drawn at
/// the code's right end, and the next code starts where the file puts it.
#[test]
fn a_mark_in_a_code_is_tracked_with_its_letter() {
    let cases = [
        ("dup 200 /uni00410301 put dup 201 /B put", ["A\u{301}", "B"].as_slice(), 'A', 'B'),
        ("dup 200 /uni05D005B7 put dup 201 /uni05D1 put", &["\u{5D1}", "\u{5D0}\u{5B7}"], '\u{5D0}', '\u{5D1}'),
        // The second code has the letter with the mark at its right end.
        ("dup 200 /uni05D0 put dup 201 /uni0061030105D1 put", &["a\u{301}", "\u{5D1}", "\u{5D0}"], '\u{5D0}', '\u{5D1}'),
    ];
    for (names, runs, first, second) in cases {
        let t = texts(&helvetica_with(names, "10 20 moveto (\\310\\311) [30 40] xshow"));
        let [t] = t.as_slice() else { panic!("{t:#?}") };
        assert_eq!(t.runs.iter().map(|run| run.text.as_str()).collect::<Vec<_>>(), runs);
        let drawn = drawn_at(t);
        let x = |c: char| drawn.iter().find(|(d, _)| *d == c).unwrap().1;
        assert!((x(second) - x(first) - 30.0).abs() < 0.05, "{drawn:?}");
    }
}

/// Start a stretch at a mark that tracking cannot reach in either writing direction.
#[test]
fn a_mark_beyond_tracking_starts_a_stretch() {
    let names = "dup 200 /uni0301 put dup 201 /afii57664 put";
    for (letter, next) in [("A", "B"), ("\\311", "1")] {
        let r = helvetica_with(names, &format!("currentfont 0.25 scalefont setfont 10 20 moveto ({letter}\\310{next}) [60 0 8] xshow"));
        let t = texts(&r);
        let mark = t.iter().find(|t| t.plain_text().starts_with('\u{0301}')).unwrap_or_else(|| panic!("{t:#?}"));
        let origin = craft_geom::Point::ZERO;
        assert!(((mark.xf * origin).x - (t[0].xf * origin).x - 60.0).abs() < 0.05);
    }
}

/// Position a combining mark and the next letter at the points given by `xshow`.
#[test]
fn xshow_positions_a_combining_mark_from_its_own_code() {
    let setup = named_font_setup("Inter-Regular", "dup 200 /uni0301 put");
    let r = read(&format!(
        "{setup} 10 20 moveto (A\\310B) [40 0 15] xshow \
         50 50 moveto (\\310) show 50 80 moveto (B) show"
    ));
    let t = texts(&r);
    let [positioned, mark_alone, next_alone] = t.as_slice() else { panic!("{t:#?}") };
    let drawn = drawn_at(positioned);
    let [('A', _), ('\u{0301}', mark), ('B', next)] = drawn.as_slice() else { panic!("{drawn:?}") };
    let reference = [drawn_at(mark_alone), drawn_at(next_alone)].concat();
    let [('\u{0301}', expected_mark), ('B', expected_next)] = reference.as_slice() else { panic!("{reference:?}") };
    assert!((mark - expected_mark).abs() < 0.05, "{drawn:?} vs {reference:?}");
    assert!((next - expected_next).abs() < 0.05, "{drawn:?} vs {reference:?}");
}

/// Compare the memory peak of equal byte strings with different decoded lengths.
#[test]
fn expanded_glyph_names_count_their_extra_characters() {
    use super::obj::Op;
    use super::tests_strings::after;

    let setup = named_font_setup("Helvetica", "dup 200 /uni05D005D105D205D305D405D505D605D7 put");
    let peak = |byte| {
        let body = format!("{setup} 10 20 moveto /s 128 string def 0 1 127 {{ s exch {byte} put }} for s");
        let mut it = after(body.as_bytes());
        let before = it.allocated();
        it.peak = before;
        assert_eq!(it.op(Op::StringWidth), Ok(()));
        let peak = it.peak - before;
        assert_eq!(it.allocated(), before);
        it.release();
        peak
    };
    assert!(peak(200) > peak(65));
}

/// The characters of `t` with where each is drawn across the page.
fn drawn_at(t: &TextObject) -> Vec<(char, f64)> {
    let text = t.plain_text();
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    layout.glyphs.iter().filter_map(|g| Some((text.get(g.byte..)?.chars().next()?, (t.xf * g.origin).x))).collect()
}

/// Hebrew letters, shown from left to right, are typed in reading order, from the right, and each stays
/// where the file puts it. A space at the left end keeps its place too.
#[test]
fn hebrew_names_set_letters_in_reading_order_where_the_file_shows_them() {
    let names = "dup 200 /afii57664 put dup 201 /afii57665 put dup 202 /uni05D2 put";
    let r = helvetica_with(names, "10 20 moveto (\\310\\311\\312) [30 40 50] xshow 10 60 moveto ( \\310) [20 30] xshow 10 90 moveto (A) show");
    let t = texts(&r);
    let [word, spaced, latin] = t.as_slice() else { panic!("{t:#?}") };
    assert_eq!(word.plain_text(), "\u{5D2}\u{5D1}\u{5D0}");
    assert_eq!(word.para.direction, Some(vectorcraft_doc::ParaDirection::RightToLeft));
    let start = drawn_at(latin)[0].1;
    for (t, c, x) in [(word, '\u{5D0}', 0.0), (word, '\u{5D1}', 30.0), (word, '\u{5D2}', 70.0), (spaced, '\u{5D0}', 20.0)] {
        let drawn = drawn_at(t);
        let at = drawn.iter().find(|(d, _)| *d == c).unwrap().1;
        assert!((at - start - x).abs() < 0.05, "{c} at {x}: {drawn:?}");
    }
    assert_eq!(latin.para.direction, None, "type without such letters keeps its paragraph as it was");
}

/// A file that shows Hebrew in reading order, moving back after each letter, keeps the letters' places.
#[test]
fn letters_shown_from_the_right_keep_their_places() {
    let names = "dup 200 /afii57664 put dup 201 /afii57665 put";
    let r = helvetica_with(names, "50 20 moveto (\\310\\311) [-15 -15] xshow");
    let t = texts(&r);
    let drawn: Vec<(char, f64)> = t.iter().flat_map(drawn_at).collect();
    let [(first, x0), (second, x1)] = drawn.as_slice() else { panic!("{drawn:?}") };
    assert_eq!((*first, *second), ('\u{5D0}', '\u{5D1}'));
    assert!((x0 - x1 - 15.0).abs() < 0.05, "{drawn:?}");
}

/// A Latin letter, a Hebrew one and a number would be laid out in another order as one line: each is type of
/// its own, in the place the file gives it.
#[test]
fn text_that_a_line_would_reorder_keeps_the_files_order() {
    let r = helvetica_with("dup 200 /afii57664 put", "10 20 moveto (A\\3101) [20 20 20] xshow");
    let drawn: Vec<(char, f64)> = texts(&r).iter().flat_map(drawn_at).collect();
    assert_eq!(drawn.iter().map(|d| d.0).collect::<String>(), "A\u{5D0}1");
    let steps: Vec<f64> = drawn.windows(2).map(|w| ((w[1].1 - w[0].1) * 10.0).round() / 10.0).collect();
    assert_eq!(steps, [20.0, 20.0], "{drawn:?}");
}

/// Keep a Hebrew word together when another stretch uses separate objects.
#[test]
fn only_reordered_stretches_are_split() {
    let names = "dup 200 /afii57664 put dup 201 /afii57665 put dup 202 /uni05D2 put";
    let r = helvetica_with(names, "0.2 0.2 scale 10 20 moveto (A\\3101\\310\\311\\312) [20 20 300 20 20 20] xshow");
    let shown: Vec<_> = texts(&r).iter().map(TextObject::plain_text).collect();
    assert_eq!(shown, ["A", "א", "1", "גבא"]);
}

/// Keep a mark in its letter group when the text needs reordering.
#[test]
fn reordered_text_keeps_a_mark_with_its_letter() {
    let names = "dup 200 /afii57664 put dup 201 /uni0301 put";
    let r = helvetica_with(names, "10 20 moveto (A\\311\\3101) [20 0 20 20] xshow");
    let shown: Vec<_> = texts(&r).iter().map(TextObject::plain_text).collect();
    assert_eq!(shown, ["A\u{0301}", "\u{05D0}", "1"]);
}

/// Outline a reordered base and mark together.
#[test]
fn reordered_charpath_outlines_a_mark_with_its_letter() {
    let names = "dup 200 /afii57664 put dup 201 /uni0301 put";
    let outlines = |body| {
        let r = helvetica_with(names, body);
        all(&r.document)
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Path { path, .. } => Some(path.to_bezpath().elements().to_vec()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let grouped = outlines("newpath 10 20 moveto (A\\311) true charpath (\\310) true charpath (1) true charpath fill");
    assert!(!grouped.is_empty());
    assert_eq!(outlines("newpath 10 20 moveto (A\\311\\3101) true charpath fill"), grouped);
}

/// A name made of others sets the letters it is made of: a ligature's, and that of a name with a suffix.
/// A name of a character that never shows sets nothing, not the letter at its code.
#[test]
fn named_fonts_set_the_letters_of_ligature_names() {
    let names = "dup 200 /f_f_i put dup 201 /a.sc put dup 202 /uniFFFD put dup 65 /uni202E put";
    let r = helvetica_with(names, "10 20 moveto (\\310\\311\\312A) show");
    assert_eq!(texts(&r).iter().map(|t| t.plain_text()).collect::<String>(), "ffia");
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
