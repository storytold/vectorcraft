//! #5235: type in a script whose letters reorder as they are set (here Devanagari) opens as type
//! only when that type draws what the file drew; otherwise the file's glyphs stay, as outlines.
//! The file is written from scratch from the PDF specification (ISO 32000-1 §9.7, composite
//! fonts), its font program a test font built in code over Source Sans 3
//! ([`vectorcraft_text::test_fonts::matra_font`]): Ka draws Source Sans 3's `a` and the vowel sign
//! I, set before its consonant, draws its `i`.

use kurbo::{Rect, Shape};
use vectorcraft_color::BlendMode;
use vectorcraft_doc::{Document, Knockout, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, JOINING_LETTERS, MATRA_FAMILY, joining_alternates_font, matra_font};

use crate::tests_import_fidelity::stream;
use crate::*;

const KA: char = 'क';
const SIGN_I: char = '\u{093F}';

/// A test font built in code, the family it is added as and the characters its ToUnicode map names.
struct TestFont {
    program: Vec<u8>,
    family: &'static str,
    chars: Vec<char>,
    /// More glyphs of some of these characters, which features give.
    forms: Vec<(char, u32)>,
}

impl TestFont {
    /// [`matra_font`]: Ka and the vowel sign I.
    fn matra() -> Self {
        Self { program: matra_font().expect("the test font builds"), family: MATRA_FAMILY, chars: vec![KA, SIGN_I], forms: vec![] }
    }

    /// [`joining_alternates_font`]: beh, teh, noon and alef, each mapped to its isolated form.
    fn arabic() -> Self {
        let program = joining_alternates_font().expect("the test font builds");
        Self { program, family: JOINING_ALTERNATES_FAMILY, chars: JOINING_LETTERS.to_vec(), forms: vec![] }
    }

    /// The font's glyph of `c` (Source Sans 3's glyph of the Latin letter that draws it) and its
    /// advance in thousandths of an em.
    fn glyph(&self, c: char) -> (u32, f64) {
        let face = FontDb::global().face(self.family, "Regular").expect("the test font is added");
        let g = face.glyph_for(c);
        (g, (face.advance(g) * 1000.0 / face.units_per_em()).round())
    }

    /// Each character that the ToUnicode map names, with its glyph and the advance of that in thousandths of an
    /// em.
    fn mapped(&self) -> Vec<(char, u32, f64)> {
        let face = FontDb::global().face(self.family, "Regular").expect("the test font is added");
        let usual = self.chars.iter().map(|&c| (c, face.glyph_for(c)));
        let advance = |g| (face.advance(g) * 1000.0 / face.units_per_em()).round();
        usual.chain(self.forms.iter().copied()).map(|(c, g)| (c, g, advance(g))).collect()
    }
}

/// A 300 × 200 pt page showing the glyphs of `drawn`, in that order, in the test font at 40 pt
/// from (20, 100): a Type 0 font (Identity-H, two-byte glyph ids) with the font program embedded
/// and a ToUnicode map naming each glyph's character. `sign_width`: the advance the file gives
/// the vowel sign, in thousandths of an em (`None`: the font's).
fn page(drawn: &[char], sign_width: Option<f64>) -> Vec<u8> {
    page_with(|id| format!("[{}] TJ", drawn.iter().map(|&c| id(c)).collect::<String>()), "", &[], sign_width)
}

/// [`page`] showing glyphs with the text operators `ops` makes (after the position of the first
/// glyph) from a function giving a character's glyph id in hex, and `extra` more resources: a
/// graphics state, to set between glyphs or before them, with `objects` it refers to (the first
/// is object `first_extra(1) + 4`).
fn page_with(ops: impl Fn(&dyn Fn(char) -> String) -> String, extra: &str, objects: &[String], sign_width: Option<f64>) -> Vec<u8> {
    page_in("Identity-H", ops, extra, objects, sign_width)
}

/// [`page_with`] with the Type 0 font's encoding `encoding` (`Identity-V`: vertical writing).
fn page_in(encoding: &str, ops: impl Fn(&dyn Fn(char) -> String) -> String, extra: &str, objects: &[String], sign_width: Option<f64>) -> Vec<u8> {
    page_of(&TestFont::matra(), encoding, ops, extra, objects, sign_width)
}

/// [`page_in`] in test font `font`.
fn page_of(
    font: &TestFont,
    encoding: &str,
    ops: impl Fn(&dyn Fn(char) -> String) -> String,
    extra: &str,
    objects: &[String],
    sign_width: Option<f64>,
) -> Vec<u8> {
    pages_of(font, encoding, &[&ops], extra, "", objects, sign_width)
}

/// Text operators, from a function giving a character's glyph id in hex.
type Ops<'a> = dyn Fn(&dyn Fn(char) -> String) -> String + 'a;

/// [`page_of`] with a page for each of `ops`, all with the same resources, and `catalog` more
/// entries in the catalog. The first of `objects` is object `first_extra(ops.len()) + 4`.
fn pages_of(font: &TestFont, encoding: &str, ops: &[&Ops<'_>], extra: &str, catalog: &str, objects: &[String], sign_width: Option<f64>) -> Vec<u8> {
    FontDb::global().add_font(font.program.clone());
    let (program, glyph) = (&font.program, |c| font.glyph(c));
    let name = format!("{}-Regular", font.family.replace(' ', ""));
    let hex: String = program.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
    let n = first_extra(ops.len());
    let mapped = font.mapped();
    let rows: Vec<String> = mapped.iter().map(|&(c, gid, _)| format!("<{gid:04X}> <{:04X}>", c as u32)).collect();
    let width = |c: char, own: f64| sign_width.filter(|_| c == SIGN_I).unwrap_or(own);
    let widths: Vec<String> = mapped.iter().map(|&(c, gid, own)| format!("{gid} [{}]", width(c, own))).collect();
    let objs = [
        stream(&format!("/Length1 {} /Filter /ASCIIHexDecode", program.len()), &hex),
        format!(
            "<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1024 /Descent -400 /CapHeight 660 /StemV 80 /FontFile2 {n} 0 R >>"
        ),
        format!(
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /CIDToGIDMap /Identity /DW 1000 /W [{}] >>",
            n + 1,
            widths.join(" ")
        ),
        stream(
            "",
            &format!(
                "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /Test-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange {} beginbfchar\n{}\nendbfchar endcmap CMapName currentdict /CMap defineresource pop end end",
                rows.len(),
                rows.join("\n")
            ),
        ),
    ];
    let refs: Vec<&str> = objs.iter().chain(objects).map(String::as_str).collect();
    let resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /{encoding} /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >> >> {extra}",
        n + 2,
        n + 3
    );
    let contents: Vec<String> = ops.iter().map(|ops| format!("BT /F1 40 Tf 20 100 Td {} ET", ops(&|c| format!("<{:04X}>", glyph(c).0)))).collect();
    let pages: Vec<PdfPage> = contents.iter().map(|c| PdfPage { resources: resources.clone(), ..PdfPage::new(300.0, 200.0, c) }).collect();
    pdf_with_catalog(&pages, &refs, catalog, None)
}

fn open(bytes: &[u8]) -> ImportReport {
    import_with_report(bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap()
}

fn texts(d: &Document) -> Vec<String> {
    let mut v = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            v.push(t.plain_text());
        }
    });
    v
}

fn outlines(d: &Document) -> usize {
    let mut n = 0;
    d.walk(|node| n += usize::from(is_glyph_outlines(node)));
    n
}

/// The file draws ककि as it is set: Ka, then the vowel sign before the Ka it follows in reading
/// order (Unicode Standard, section 12.1, rule R15). Read glyph by glyph that is किक, which type
/// would draw with the sign in front of the first Ka. In reading order it draws the file's glyphs.
#[test]
fn a_syllable_drawn_out_of_reading_order_is_read_in_it() {
    let report = open(&page(&[KA, SIGN_I, KA], None));
    assert_eq!(texts(&report.document), [format!("{KA}{KA}{SIGN_I}")]);
    assert_eq!(outlines(&report.document), 0);
    assert!(!report.warnings.iter().any(|w| is_outlines_note(w)), "{:?}", report.warnings);
}

/// A Ka in a form of its font, drawn after its vowel sign in the usual form, is read before the sign and opens with
/// the feature that gives the form. A letter and its vowel sign take a feature together: where it has another form
/// for the sign too, no type draws the file's glyphs, and the line keeps its outlines.
#[test]
fn a_letter_in_another_form_is_read_before_its_sign() {
    use vectorcraft_text::test_fonts::{Substitution, source_sans_gid, with_features};
    let [sign, form] = ['i', 'b'].map(|c| u32::from(source_sans_gid(c).expect("a glyph of the base font")));
    // The glyph of `a` draws Ka, and that of `i` draws the sign.
    let opened = |family: &'static str, postscript: &str, pairs: &[(char, char)]| {
        let names = (family, "Regular", "Version 1.000", postscript);
        let base = matra_font().expect("the test font builds");
        let program = with_features(&base, names, &[(b"ss01", &[0])], &[Substitution::Single(pairs)]).expect("the test font builds");
        let font = TestFont { program, family, chars: vec![KA, SIGN_I], forms: vec![(KA, form)] };
        open(&page_of(&font, "Identity-H", |id| format!("[{}<{form:04X}>] TJ", id(SIGN_I)), "", &[], None))
    };
    let both = opened("Matra Signtest Sans", "MatraSigntestSans-Regular", &[('a', 'b'), ('i', 'j')]);
    assert_eq!((texts(&both.document), outlines(&both.document)), (vec![], 1));
    let report = opened("Matra Formtest Sans", "MatraFormtestSans-Regular", &[('a', 'b')]);
    assert_eq!(outlines(&report.document), 0);
    assert!(!report.warnings.iter().any(|w| is_outlines_note(w) || w == crate::import_forms::LOST_FORMS_NOTE), "{:?}", report.warnings);
    let (mut runs, mut glyphs) = (vec![], vec![]);
    report.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            runs.extend(t.runs.iter().map(|run| (run.text.clone(), run.style.features.join(" "))));
            glyphs.extend(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().map(|g| g.gid));
        }
    });
    assert_eq!(runs, [(format!("{KA}{SIGN_I}"), "ss01".to_string())]);
    assert_eq!(glyphs, [sign, form]);
}

/// A syllable put in reading order keeps the place the file gives it, on a line whose syllables the
/// file sets 4 pt and then 6 pt apart: its glyphs share one tracking, and stay together.
#[test]
fn a_syllable_read_in_order_keeps_its_place() {
    let drawn = |id: &dyn Fn(char) -> String| format!("[{} -100 {}{} -150 {}] TJ", id(KA), id(SIGN_I), id(KA), id(KA));
    let report = open(&page_with(drawn, "", &[], None));
    assert_eq!(texts(&report.document), [format!("{KA}{KA}{SIGN_I}{KA}")]);
    assert_eq!(outlines(&report.document), 0);
    let mut lefts = vec![];
    report.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            lefts.extend(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().map(|g| (t.xf * g.origin).x));
        }
    });
    assert_eq!(lefts.len(), 4, "{lefts:?}");
    let font = TestFont::matra();
    let (ka, sign) = (font.glyph(KA).1 * 0.04, font.glyph(SIGN_I).1 * 0.04);
    let first = lefts[0];
    for (left, along) in lefts.iter().zip([0.0, ka + 4.0, ka + 4.0 + sign, 2.0 * ka + 10.0 + sign]) {
        assert!((left - first - along).abs() < 0.8, "{along} in {lefts:?}");
    }
}

/// A line keeps the file's glyphs, with the note, when the order of its characters is not certain:
/// a vowel sign drawn after the last consonant, with none after it to belong to, or one drawn in
/// the color of the consonant before it and not of its own, which type can't draw as one syllable.
#[test]
fn a_line_whose_order_is_not_certain_keeps_the_files_glyphs() {
    let no_consonant = page(&[KA, KA, SIGN_I], None);
    let two_colors = page_with(|id| format!("0 g {} Tj {} Tj 1 0 0 rg {} Tj", id(KA), id(SIGN_I), id(KA)), "", &[], None);
    for (bytes, paths) in [(no_consonant, 1), (two_colors, 2)] {
        let report = open(&bytes);
        assert_eq!(texts(&report.document), [""; 0], "no type that draws something else");
        assert_eq!(outlines(&report.document), paths);
        assert!(report.warnings.iter().any(|w| w == RESHAPED_TEXT_NOTE), "{:?}", report.warnings);
        assert!(report.warnings.iter().all(|w| !is_outlines_note(w) || w == RESHAPED_TEXT_NOTE), "{:?}", report.warnings);
    }
}

/// The test font has no dotted circle, so type of a vowel sign with no Ka before it draws the file's
/// glyphs in their places. A sign and the Ka after it are read in reading order all the same. A sign
/// alone, or two signs before one Ka, keep the file's glyphs, with the note.
#[test]
fn a_line_that_starts_with_a_sign_is_not_type_in_the_order_drawn() {
    let report = open(&page(&[SIGN_I, KA], None));
    assert_eq!(texts(&report.document), [format!("{KA}{SIGN_I}")]);
    assert_eq!(outlines(&report.document), 0);
    for drawn in [vec![SIGN_I], vec![SIGN_I, SIGN_I, KA]] {
        let report = open(&page(&drawn, None));
        assert_eq!(texts(&report.document), [""; 0], "{drawn:?}");
        assert_eq!(outlines(&report.document), 1, "{drawn:?}");
        assert!(report.warnings.iter().any(|w| w == RESHAPED_TEXT_NOTE), "{:?}", report.warnings);
    }
}

/// A line whose reading order is certain keeps the file's glyphs, with the note, when type in that
/// order would draw them in other places: here the file sets the Ka after its vowel sign more than
/// 10 pt further on than the font does, and the type of one syllable keeps the two together.
#[test]
fn a_syllable_its_type_would_draw_elsewhere_keeps_the_files_glyphs() {
    let report = open(&page(&[KA, SIGN_I, KA], Some(600.0)));
    let sign = TestFont::matra().glyph(SIGN_I).1;
    assert!((600.0 - sign) * 0.04 > 10.0, "the font's own advance is {sign}");
    assert_eq!(texts(&report.document), [""; 0], "no type that draws something else");
    assert_eq!(outlines(&report.document), 1);
    assert!(report.warnings.iter().any(|w| w == RESHAPED_TEXT_NOTE), "{:?}", report.warnings);
}

/// Letters the file draws in reading order make type that draws the same: they stay type.
#[test]
fn letters_drawn_in_reading_order_stay_type() {
    let report = open(&page(&[KA, KA], None));
    assert_eq!(texts(&report.document), [format!("{KA}{KA}")]);
    assert_eq!(outlines(&report.document), 0);
    assert!(!report.warnings.iter().any(|w| is_outlines_note(w)), "{:?}", report.warnings);
}

const BEH: char = JOINING_LETTERS[0];
const ALEF: char = JOINING_LETTERS[3];

/// The file draws two isolated behs. Editable Arabic type joins them into initial and final
/// forms, so its appearance may change while the text remains editable.
#[test]
fn an_arabic_line_whose_type_joins_differently_stays_editable() {
    let bytes = page_of(&TestFont::arabic(), "Identity-H", |id| format!("[{}{}] TJ", id(BEH), id(BEH)), "", &[], None);
    let report = open(&bytes);
    assert_eq!(texts(&report.document), [format!("{BEH}{BEH}")]);
    assert_eq!(outlines(&report.document), 0);
    assert!(!report.warnings.iter().any(|warning| warning == RESHAPED_TEXT_NOTE));
}

/// Beh then alef, which don't join, drawn from left to right as right-to-left type sets them (alef
/// on the right): type of them draws the same glyphs in the same places, so it stays type.
#[test]
fn an_arabic_line_drawn_as_its_type_sets_it_stays_type() {
    let bytes = page_of(&TestFont::arabic(), "Identity-H", |id| format!("[{}{}] TJ", id(BEH), id(ALEF)), "", &[], None);
    let report = open(&bytes);
    assert_eq!(texts(&report.document), [format!("{ALEF}{BEH}")]);
    assert_eq!(outlines(&report.document), 0);
}

/// A mark the file gives no advance (as fonts do for the signs they set over a letter) belongs to
/// the line of its letter in a font written horizontally: it is not a glyph of vertical type, set
/// as an object of its own. Here the line it stays on then reads कि, whose sign type would set
/// before the Ka, so the line keeps the file's glyphs, the mark with them.
#[test]
fn a_mark_without_an_advance_stays_with_its_line() {
    let report = open(&page(&[KA, SIGN_I], Some(0.0)));
    assert_eq!(texts(&report.document), [""; 0], "the mark is no type of its own");
    assert_eq!(outlines(&report.document), 1, "both glyphs, as one path");
}

/// Dashed glyphs drawn out of reading order are read in it as any others are, and every character
/// of the type keeps the dashes.
#[test]
fn dashed_glyphs_drawn_out_of_reading_order_keep_their_dashes() {
    let bytes = page_with(|id| format!("1 Tr 2 w [3 2] 0 d {} Tj {} Tj {} Tj", id(KA), id(SIGN_I), id(KA)), "", &[], None);
    let report = open(&bytes);
    assert_eq!(texts(&report.document), [format!("{KA}{KA}{SIGN_I}")]);
    assert_eq!(outlines(&report.document), 0);
    assert!(!report.warnings.iter().any(|w| is_outlines_note(w)), "{:?}", report.warnings);
    let mut dashed = String::new();
    report.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let runs = t.runs.iter().filter(|r| r.style.stroke_dash.as_ref().is_some_and(|d| d.pattern == [3.0, 2.0] && d.offset == 0.0));
            dashed.extend(runs.map(|r| r.text.as_str()));
        }
    });
    assert_eq!(dashed, format!("{KA}{KA}{SIGN_I}"), "the type stroked with the file's dashes");
}

/// The file's glyphs are outlines of one path when drawn alike, and a path each when a stroke
/// property other than the width (here the dash) differs between them: the first glyph's would
/// otherwise be drawn on all.
#[test]
fn outlined_glyphs_stroked_differently_stay_apart() {
    // Stroked (`1 Tr`) at the same width: a Ka solid, a Ka dashed, and a solid Ka with a sign after
    // it, which has no consonant to belong to.
    let alike = page_with(|id| format!("1 Tr 2 w {} Tj {} Tj {} Tj {} Tj", id(KA), id(KA), id(KA), id(SIGN_I)), "", &[], None);
    let apart = page_with(|id| format!("1 Tr 2 w {} Tj [3 2] 0 d {} Tj [] 0 d {} Tj {} Tj", id(KA), id(KA), id(KA), id(SIGN_I)), "", &[], None);
    assert_eq!(outlines(&open(&alike).document), 1, "drawn alike: one path");
    assert_eq!(outlines(&open(&apart).document), 3, "solid, dashed, solid: a path each");
}

/// A sign dashed apart from the solid Ka on each side is a run of its own, which type does not
/// move in front of the Ka before it: the three glyphs stay type, the dash on the sign.
#[test]
fn a_sign_dashed_apart_from_its_letters_stays_type() {
    let report = open(&page_with(|id| format!("1 Tr 2 w {} Tj [3 2] 0 d {} Tj [] 0 d {} Tj", id(KA), id(SIGN_I), id(KA)), "", &[], None));
    assert_eq!(outlines(&report.document), 0);
    let mut runs = vec![];
    report.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            runs.push(t.runs.iter().map(|r| (r.text.clone(), r.style.stroke_dash.is_some())).collect::<Vec<_>>());
        }
    });
    assert_eq!(runs, [[(KA.to_string(), false), (SIGN_I.to_string(), true), (KA.to_string(), false)]]);
}

/// The knockout groups of `d`: the blend mode of each, whether it has a soft mask, and how many
/// objects it holds.
fn knockout_groups(d: &Document) -> Vec<(BlendMode, bool, usize)> {
    let mut v = vec![];
    d.walk(|n| {
        if n.knockout == Knockout::On {
            v.push((n.blend, n.extras().mask.is_some(), n.children().map_or(0, |c| c.len())));
        }
    });
    v
}

/// How many pixels of `d` have less green than half-opaque red or blue on white leaves (128): two
/// layers of it do, one doesn't.
fn twice_covered(d: &Document) -> usize {
    vectorcraft_testkit::raster::render_artboard(d).count(|p| p[1] < 110)
}

/// Starts a text object where [`page`] does, after what is set before it: a graphics state with
/// `TK` can't be set within one.
const BEGIN: &str = "BT /F1 40 Tf 20 100 Td";

/// `bytes` opened as type where it can be (`TextAs::Text`), and with all glyphs as outlines.
fn both_ways(bytes: &[u8]) -> [Document; 2] {
    [TextAs::Text, TextAs::Outlines].map(|text_as| import_with_report(bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document)
}

/// The glyphs of a text object are one element in text knockout, on unless the file turns it off
/// (`TK` false): see-through ones do not composite where they overlap. Drawn alike they are one
/// path, whether one operator shows them or several. With knockout off each is a path of its own.
#[test]
fn outlined_translucent_glyphs_composite_only_with_text_knockout_off() {
    // The second Ka starts 12 pt back, over the first.
    let several = |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg /G gs {BEGIN} {} Tj [300 {}] TJ {} Tj", id(KA), id(KA), id(SIGN_I));
    let one = |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg /G gs {BEGIN} [{} 300 {}{}] TJ", id(KA), id(KA), id(SIGN_I));
    for (tk, paths) in [("", 1), ("/TK true", 1), ("/TK false", 3)] {
        let state = format!("/ExtGState << /G << /ca 0.5 {tk} >> >>");
        for bytes in [page_with(several, &state, &[], None), page_with(one, &state, &[], None)] {
            let d = open(&bytes).document;
            assert_eq!(texts(&d), [""; 0], "{tk}");
            assert_eq!(outlines(&d), paths, "{tk}");
            assert_eq!(knockout_groups(&d), [], "{tk}: glyphs drawn alike need no group");
            assert_eq!(twice_covered(&d) > 0, paths > 1, "{tk}: darker where they overlap");
        }
    }
    // Opened as outlines, the file's text knockout counts too.
    for (tk, paths) in [("", 1), ("/TK false", 3)] {
        let bytes = page_with(several, &format!("/ExtGState << /G << /ca 0.5 {tk} >> >>"), &[], None);
        let d = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document;
        assert_eq!(outlines(&d), paths, "{tk}");
    }
}

/// Glyphs that show through each other where they overlap (`TK` false, ISO 32000-1, 9.3.8) come in as
/// outlines, with the note, where type of them would stay type: one object draws its glyphs as one.
/// Those with text knockout on, with nothing below them showing or side by side stay type.
#[test]
fn overlapping_type_with_text_knockout_off_shows_through_as_outlines() {
    let open_as = |set: &str, state: &str, kern: u32| {
        let ops = |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg {set} /G gs {BEGIN} [{} {kern} {}] TJ", id(KA), id(KA));
        open(&page_with(ops, &format!("/ExtGState << /G << {state} >> >>"), &[], None))
    };
    // The second Ka starts 12 pt back, over the first.
    for (state, kern, shows) in [
        ("/ca 0.5 /TK false", 300, true),
        ("/BM /Multiply /TK false", 300, true),
        ("/ca 0.5", 300, false),
        ("/ca 0.5 /TK true", 300, false),
        ("/TK false", 300, false),
        ("/ca 0.5 /TK false", 0, false),
    ] {
        let report = open_as("", state, kern);
        let d = &report.document;
        let type_set = if shows { vec![] } else { vec![format!("{KA}{KA}")] };
        assert_eq!((texts(d), outlines(d)), (type_set, if shows { 2 } else { 0 }), "{state} {kern}");
        assert_eq!(report.warnings.iter().any(|w| w == OVERLAPPING_GLYPHS_NOTE), shows, "{state} {kern}: {:?}", report.warnings);
        if state.contains("/ca") {
            assert_eq!(twice_covered(d) > 0, shows, "{state} {kern}: darker where they overlap");
        }
    }
    // Filled and stroked, each glyph's stroke replaces its own fill only, also when one of them is opaque.
    for state in ["/ca 0.5 /CA 0.5", "/ca 0.5 /CA 1", "/ca 1 /CA 0.5"] {
        let report = open_as("0 0 1 RG 4 w 2 Tr", &format!("{state} /TK false"), 300);
        let d = &report.document;
        assert_eq!((texts(d), outlines(d)), (vec![], 4), "{state}");
        assert_eq!(knockout_groups(d), [(BlendMode::Normal, false, 2); 2], "{state}: the fill and the stroke of each glyph");
    }
}

/// Opaque glyphs stay live type where they overlap, even when the same run contains see-through
/// text that fills and strokes with text knockout off.
#[test]
fn overlapping_opaque_type_stays_type_after_see_through_fill_and_stroke() {
    let ops = |id: &dyn Fn(char) -> String| {
        let ka = id(KA);
        format!("ET q 0 0 1 RG 4 w 2 Tr /G gs {BEGIN} [{ka} -500 {ka} -500 {ka}] TJ ET Q BT /F1 40 Tf 20 40 Td [{ka} 300 {ka}] TJ")
    };
    let report = open(&page_with(ops, "/ExtGState << /G << /ca 0.5 /CA 0.5 /TK false >> >>", &[], None));
    assert!(texts(&report.document).contains(&format!("{KA}{KA}")));
    assert!(!report.warnings.iter().any(|w| w == OVERLAPPING_GLYPHS_NOTE), "{:?}", report.warnings);
}

/// The fill and the stroke of each glyph stay together, and its neighbor shows through them, when one of
/// the two is opaque and opaque type is drawn before or after them with no path between.
#[test]
fn a_see_through_fill_or_stroke_stays_with_its_opaque_part_beside_opaque_type() {
    for state in ["/ca 0.5 /CA 1", "/ca 1 /CA 0.5"] {
        for opaque_first in [false, true] {
            let ops = |id: &dyn Fn(char) -> String| {
                let ka = id(KA);
                let shown = format!("q 0 0 1 RG 4 w 2 Tr /G gs {BEGIN} [{ka} 300 {ka}] TJ ET Q");
                let opaque = format!("BT /F1 40 Tf 20 40 Td [{ka} 300 {ka}] TJ ET");
                let (first, second) = if opaque_first { (opaque, shown) } else { (shown, opaque) };
                format!("ET {first} {second} BT")
            };
            let d = open(&page_with(ops, &format!("/ExtGState << /G << {state} /TK false >> >>"), &[], None)).document;
            assert_eq!((texts(&d), outlines(&d)), (vec![format!("{KA}{KA}")], 4), "{state} {opaque_first}");
            assert_eq!(knockout_groups(&d), [(BlendMode::Normal, false, 2); 2], "{state} {opaque_first}");
        }
    }
}

/// Where only the strokes of glyphs side by side overlap, the text of an operator that fills and
/// strokes stays type, and a warning tells that the strokes do not show through each other.
#[test]
fn type_whose_strokes_alone_overlap_with_text_knockout_off_stays_type_with_a_warning() {
    let ops = |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg 0 0 1 RG 10 w 2 Tr /G gs {BEGIN} [{}{}] TJ", id(KA), id(KA));
    for (tk, warns) in [("/TK false", true), ("", false)] {
        let report = open(&page_with(ops, &format!("/ExtGState << /G << /ca 0.5 /CA 0.5 {tk} >> >>"), &[], None));
        assert_eq!((texts(&report.document), outlines(&report.document)), (vec![format!("{KA}{KA}")], 0), "{tk}");
        assert_eq!(report.warnings.iter().any(|w| w.contains("only the stroke of a letter")), warns, "{tk}: {:?}", report.warnings);
    }
}

/// The strokes of see-through glyphs replace the fills below them (`Tr` 2), which the reader draws
/// first: both are in one knockout group for each text object. With knockout off the fill and the
/// stroke of each glyph are a group of their own (ISO 32000-1, 11.7.4.4).
#[test]
fn outlined_translucent_glyphs_filled_and_stroked_do_not_show_the_fill_through_the_stroke() {
    let set = "1 0 0 rg 0 0 1 RG 4 w 2 Tr /G gs";
    let text = |id: &dyn Fn(char) -> String| format!("[{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
    let one = |id: &dyn Fn(char) -> String| format!("ET {set} {BEGIN} {}", text(id));
    let two = |id: &dyn Fn(char) -> String| format!("ET {set} {BEGIN} {} ET BT /F1 40 Tf 20 40 Td {}", text(id), text(id));
    for stroke in [0.5, 0.25] {
        let state = |tk: &str| format!("/ExtGState << /G << /ca 0.5 /CA {stroke} {tk} >> >>");
        for (bytes, objects) in [(page_with(one, &state(""), &[], None), 1), (page_with(two, &state(""), &[], None), 2)] {
            for d in both_ways(&bytes) {
                assert_eq!(texts(&d), [""; 0], "{stroke}");
                assert_eq!(outlines(&d), 2 * objects, "{stroke}: the fills and the strokes");
                assert_eq!(knockout_groups(&d), vec![(BlendMode::Normal, false, 2); objects], "{stroke}");
                assert_eq!(twice_covered(&d), 0, "{stroke}: the fill doesn't show through the stroke");
            }
        }
        for d in both_ways(&page_with(one, &state("/TK false"), &[], None)) {
            assert_eq!((outlines(&d), knockout_groups(&d)), (6, vec![(BlendMode::Normal, false, 2); 3]), "{stroke}");
        }
    }
}

/// See-through strokes that match outlined fills in the same text object use the fill line's warning.
#[test]
fn translucent_strokes_use_the_reshaping_warning_of_their_fills() {
    let ops = |id: &dyn Fn(char) -> String| {
        let ka = id(KA);
        let sign = id(SIGN_I);
        format!("ET 1 0 0 rg 0 0 1 RG 4 w /G gs {BEGIN} [{ka}{ka}{sign}] TJ 1 0 0 1 20 100 Tm 1 Tr [{ka}{ka}] TJ")
    };
    let report = open(&page_with(ops, "/ExtGState << /G << /ca 0.5 /CA 0.5 >> >>", &[], None));
    assert!(texts(&report.document).is_empty());
    assert!(report.warnings.iter().any(|w| w == RESHAPED_TEXT_NOTE), "{:?}", report.warnings);
    assert!(!report.warnings.iter().any(|w| w == OVERLAPPING_GLYPHS_NOTE), "{:?}", report.warnings);
}

/// An operator whose kerning goes back far draws two lines, and strokes both after it filled both:
/// the fills and the strokes of the two are one knockout group.
#[test]
fn outlined_translucent_lines_filled_and_stroked_by_one_operator_are_one_group() {
    // The second line starts 80 pt back from the end of the first (50 pt long) and ends over its start.
    let ops = |id: &dyn Fn(char) -> String| {
        let glyphs = [KA, KA, SIGN_I].map(id).concat();
        format!("ET 1 0 0 rg 0 0 1 RG 4 w 2 Tr /G gs BT /F1 40 Tf 150 100 Td [{glyphs} 2000 {glyphs}] TJ")
    };
    let d = open(&page_with(ops, "/ExtGState << /G << /ca 0.5 /CA 0.5 >> >>", &[], None)).document;
    assert_eq!(texts(&d), [""; 0]);
    assert_eq!(knockout_groups(&d), [(BlendMode::Normal, false, 3)], "the fills of each line, and the strokes");
    assert_eq!(outlines(&d), 3);
    assert_eq!(twice_covered(&d), 0);
}

/// Text stroked over the same text filled in another text object composites with it: the two are not
/// one element. Text filled and stroked by one operator (`Tr` 2) after them is one of its own, a
/// knockout group.
#[test]
fn outlined_translucent_text_stroked_in_another_text_object_composites() {
    let text = |id: &dyn Fn(char) -> String| format!("[{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
    for (after, paths, groups) in [("", 2, vec![]), ("ET BT /F1 40 Tf 20 40 Td 2 Tr", 4, vec![(BlendMode::Normal, false, 2)])] {
        let ops = |id: &dyn Fn(char) -> String| {
            let more = if after.is_empty() { String::new() } else { format!("{after} {}", text(id)) };
            format!("ET 1 0 0 rg 0 0 1 RG 4 w /G gs {BEGIN} {} ET {BEGIN} 1 Tr {} {more}", text(id), text(id))
        };
        for d in both_ways(&page_with(ops, "/ExtGState << /G << /ca 0.5 /CA 0.5 >> >>", &[], None)) {
            assert_eq!((outlines(&d), knockout_groups(&d)), (paths, groups.clone()), "{after}");
            assert!(twice_covered(&d) > 0, "{after}");
        }
    }
}

/// With text knockout off, a stroke, see-through or opaque, is one element with the see-through fill below
/// it only when one operator draws both. Stroked by an operator of its own it goes over the glyphs drawn
/// since the fill, whether another operator of the page fills and strokes or not, also where that one
/// draws the same glyph in the same place.
#[test]
fn a_stroke_with_text_knockout_off_goes_over_the_fill_of_its_own_operator_only() {
    // `ka` filled at x 20, then another glyph 8 pt right of it, then `ka` stroked where it was filled.
    let apart = "0 Tr <ka> Tj 1 0 0 1 28 100 Tm 0 0.5 0 rg <ka> Tj 1 0 0 1 20 100 Tm 1 Tr <ka> Tj";
    let group = (BlendMode::Normal, false, 2);
    for (content, paths, groups) in [
        (apart.to_string(), 3, vec![]),
        (format!("{apart} 1 0 0 1 20 40 Tm 2 Tr <ka> Tj"), 5, vec![group]),
        (format!("1 0 0 1 20 40 Tm 2 Tr <ka> Tj 1 0 0 1 20 100 Tm {apart}"), 5, vec![group]),
        ("0 Tr <ka> Tj 1 0 0 1 20 100 Tm 2 Tr <ka> Tj".into(), 3, vec![group]),
        ("2 Tr <ka> Tj 1 0 0 1 20 100 Tm 1 Tr <ka> Tj".into(), 3, vec![group]),
        ("2 Tr <ka> Tj 1 0 0 1 20 100 Tm <ka> Tj".into(), 4, vec![group; 2]),
        ("2 Tr [<ka> 300 <ka>] TJ".into(), 4, vec![group; 2]),
        ("2 Tr <ka> '".into(), 2, vec![group]),
        ("2 Tr 0 0 <ka> \"".into(), 2, vec![group]),
    ] {
        let ops = |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg 0 0 1 RG 4 w /G gs {BEGIN} {}", content.replace("<ka>", &id(KA)));
        for stroke in ["0.5", "1"] {
            let state = format!("/ExtGState << /G << /ca 0.5 /CA {stroke} /TK false >> >>");
            let [_, d] = both_ways(&page_with(ops, &state, &[], None));
            assert_eq!((outlines(&d), knockout_groups(&d)), (paths, groups.clone()), "/CA {stroke}: {content}");
        }
    }
}

/// See-through glyphs drawn alike in two text objects show through each other where they overlap, with
/// text knockout on too and no path between the objects. On one line of type they come in as outlines for
/// that, with the note. Those of one text object do not show through, and opaque ones or ones side by side
/// stay type.
#[test]
fn translucent_glyphs_drawn_alike_in_two_text_objects_show_through_each_other() {
    // The second starts 8 pt after the first, over it, or where the first one's advance ends.
    let (one, two, beside) = ("8 0 Td", "ET BT /F1 40 Tf 28 100 Td", "ET BT /F1 40 Tf <beside> 100 Td");
    // Whether the two show through each other, and the paths they are as outlines.
    for (state, next, shows, paths) in [
        ("/ca 0.5", one, false, 1),
        ("/ca 0.5", two, true, 2),
        ("/ca 0.5", beside, false, 2),
        ("/BM /Multiply", one, false, 1),
        ("/BM /Multiply", two, true, 2),
        ("/ca 1", two, false, 1),
    ] {
        for ops in ["<text> Tj <next> <text> Tj", "<text> Tj <next> <text> '"] {
            let ops = |id: &dyn Fn(char) -> String| {
                let beside = 20.0 + TestFont::matra().glyph(KA).1 * 0.04;
                let shown = ops.replace("<text>", &id(KA)).replace("<next>", next).replace("<beside>", &beside.to_string());
                format!("ET 1 0 0 rg /G gs {BEGIN} {shown}")
            };
            let bytes = page_with(ops, &format!("/ExtGState << /G << {state} >> >>"), &[], None);
            let report = open(&bytes);
            let as_type = &report.document;
            let want = if shows { (vec![], 2) } else { (vec![format!("{KA}{KA}")], 0) };
            assert_eq!((texts(as_type), outlines(as_type)), want, "{state} {next}");
            assert_eq!(report.warnings.iter().any(|w| w == OVERLAPPING_GLYPHS_NOTE), shows, "{state} {next}: {:?}", report.warnings);
            let [_, as_outlines] = both_ways(&bytes);
            assert_eq!(outlines(&as_outlines), paths, "{state} {next}");
            for d in [as_type, &as_outlines] {
                assert_eq!(knockout_groups(d), [], "{state} {next}");
                if state == "/ca 0.5" {
                    assert_eq!(twice_covered(d) > 0, shows, "{state} {next}: darker where they overlap");
                }
            }
        }
    }
}

/// In a file opened as outlines, see-through glyphs in two colors knock each other out within one
/// text object, and composite across two.
#[test]
fn translucent_glyphs_opened_as_outlines_in_two_colors_knock_out_within_a_text_object() {
    let ops = |between: &'static str| {
        move |id: &dyn Fn(char) -> String| format!("ET /G gs 1 0 0 rg {BEGIN} {} Tj {between} 0 0 1 rg {} Tj", id(KA), id(KA))
    };
    let open = |between| {
        let bytes = page_with(ops(between), "/ExtGState << /G << /ca 0.5 >> >>", &[], None);
        let [_, d] = both_ways(&bytes);
        d
    };
    // The second Ka starts 8 pt after the first, over it.
    let d = open("8 0 Td");
    assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![(BlendMode::Normal, false, 2)]));
    assert_eq!(twice_covered(&d), 0);
    let d = open("ET BT /F1 40 Tf 28 100 Td");
    assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![]));
    assert!(twice_covered(&d) > 0);
}

/// Opaque glyphs cover each other either way: `TK` false leaves them one path.
#[test]
fn outlined_opaque_glyphs_are_one_path_with_text_knockout_off() {
    let ops = |id: &dyn Fn(char) -> String| format!("ET /G gs {BEGIN} {} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I));
    let bytes = page_with(ops, "/ExtGState << /G << /TK false >> >>", &[], None);
    assert_eq!(outlines(&open(&bytes).document), 1);
}

/// `TK` false set between two paths counts for the text between them only, and `Q` ends it. Opaque
/// text between them, which `TK` does not change, leaves it so.
#[test]
fn text_knockout_turned_off_ends_with_the_graphics_state() {
    let text = |id: &dyn Fn(char) -> String| format!("{} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I));
    let ops = |id: &dyn Fn(char) -> String| {
        format!(
            "ET BT /F1 40 Tf 200 100 Td {} Tj ET q /A gs BT /F1 40 Tf 20 100 Td {} ET Q 200 10 5 5 re f \
             q /G gs BT /F1 40 Tf 20 40 Td {} ET Q 220 10 5 5 re f BT",
            id(KA),
            text(id),
            text(id)
        )
    };
    let bytes = page_with(ops, "/ExtGState << /A << /ca 0.5 /TK false >> /G << /ca 0.5 >> >>", &[], None);
    assert_eq!(outlines(&open(&bytes).document), 3 + 1);
}

/// See-through text has the text knockout it is shown with, also where text before or after it has the
/// other one and no path is painted between them.
#[test]
fn text_knockout_that_changes_between_two_paths_counts_for_the_text_shown_with_it() {
    let text = |id: &dyn Fn(char) -> String| format!("{} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I));
    for between in ["", "S", "200 10 m h S"] {
        let ops = |id: &dyn Fn(char) -> String| format!("ET /A gs {BEGIN} {} ET {between} /G gs BT /F1 40 Tf 20 40 Td {}", text(id), text(id));
        for (first, second, paths) in [(false, true, 3 + 1), (true, false, 1 + 3), (true, true, 1 + 1), (false, false, 3 + 3)] {
            let state = format!("/ExtGState << /A << /ca 0.5 /TK {first} >> /G << /ca 0.5 /TK {second} >> >>");
            let report = open(&page_with(ops, &state, &[], None));
            assert_eq!(outlines_and_knockout_warnings(&report), (paths, 0), "{first} {second} {between}: {:?}", report.warnings);
        }
    }
}

/// Draws a form with a path in a clip that leaves no area: the reader skips the form.
const SKIPPED_FORM: &str = "q 10 10 10 10 re W n 100 100 10 10 re W n /Fm0 Do Q";
/// [`SKIPPED_FORM`] below a curve whose control points are past the form's clip, though it isn't.
const FORM_PAST_A_CURVE: &str = "q 10 10 m 10 100 20 100 20 10 c h W n 10 80 10 10 re W n /Fm0 Do Q";
/// [`SKIPPED_FORM`] below text that becomes a clip where its text object ends, though it was shown in a
/// graphics state restored before that.
const FORM_PAST_CLIPPING_TEXT: &str = "q 200 10 10 10 re W n BT /F1 40 Tf 20 100 Td q 7 Tr <glyphs> Q ET /Fm0 Do Q";
/// [`FORM_PAST_CLIPPING_TEXT`] with the mode set before the text object, and a text object without
/// glyphs between the two.
const FORM_PAST_TEXT_IN_A_KEPT_MODE: &str = "q 200 10 10 10 re W n q 7 Tr BT ET BT /F1 40 Tf 20 100 Td <glyphs> Q ET /Fm0 Do Q";
/// Draws a form after text objects in a clipping mode that show no glyph, so they clip nothing.
const FORM_PAST_NO_GLYPHS: &str = "q 7 Tr BT ET BT /F1 40 Tf () Tj ET /Fm0 Do Q";
/// Paints a shading of a type there is none of: the reader draws nothing.
const UNREAD_SHADING: &str = "/Sh0 sh";
/// Paints a shading the reader draws.
const READ_SHADING: &str = "/Sh1 sh";
/// The resources of the two.
const SHADINGS: &str = "/Shading << /Sh0 << /ShadingType 99 >> /Sh1 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 300 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0.9] /N 1 >> >> >>";
/// Fills a path.
const PATH: &str = "200 60 5 5 re f";

/// A file with a page for each of `pages`, which draws its items in turn: three overlapping glyphs in
/// a text object of their own for the name of a graphics state, and any other as it is, with the three
/// for `<glyphs>` in it. `/A` and `/K` are see-through with text knockout off and on, `/O` is opaque
/// with it off. The form `/Fm2` draws `/A`, a path, `/K` and a path. The pages have what
/// [`SKIPPED_FORM`], [`SHADINGS`] and the art in
/// [`see_through_text_keeps_its_knockout_after_other_art`] refer to.
fn pages_of_text_and_paths(pages: &[&[&str]]) -> Vec<u8> {
    let font = TestFont::matra();
    FontDb::global().add_font(font.program.clone());
    let shown = [KA, KA, SIGN_I].map(|c| format!("<{:04X}> Tj", font.glyph(c).0)).join(" ");
    let line = |state: &str, y: u32| format!("q {state} gs BT /F1 40 Tf 20 {y} Td {shown} ET Q");
    let x = first_extra(pages.len()) + 4;
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 300 200]";
    let objects = [
        stream(form, "0 0 5 5 re f"),
        stream("", "1000 0 d0 0 0 500 500 re f"),
        stream(
            &format!(
                "{form} /Resources << /Font << /F3 << /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a {} 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [1000] >> >> >>",
                x + 1
            ),
            "BT /F3 10 Tf 230 30 Td (a) Tj ET",
        ),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 5 5] /XStep 5 /YStep 5 /Resources << >>",
            "1 0 0 rg 0 0 2 2 re f 2 2 2 2 re f",
        ),
        stream(&format!("{form} /Group << /S /Transparency /CS /DeviceGray >>"), "1 g 0 0 300 200 re f 0.5 g 0 0 9 9 re f"),
        "<< /Type /OCG /Name (Hidden) >>".to_string(),
        stream(form, &format!("{} {PATH} {} {PATH}", line("/A", 100), line("/K", 40))),
    ];
    let extra = format!(
        "/ExtGState << /A << /ca 0.5 /TK false >> /K << /ca 0.5 /TK true >> /O << /TK false >> /M << /SMask << /S /Luminosity /G {} 0 R >> >> >> /XObject << /Fm0 {x} 0 R /Fm1 {} 0 R /Fm2 {} 0 R >> /Pattern << /P0 {} 0 R >> {SHADINGS} /Properties << /MC0 {} 0 R >>",
        x + 4,
        x + 2,
        x + 6,
        x + 3,
        x + 5
    );
    let catalog = format!("/OCProperties << /OCGs [{0} 0 R] /D << /OFF [{0} 0 R] >> >> ", x + 5);
    let ops: Vec<_> = pages
        .iter()
        .map(|&items| {
            let (line, shown) = (&line, &shown);
            move |_: &dyn Fn(char) -> String| {
                let mut baselines = [100, 40, 160].iter();
                let drawn: Vec<String> = items
                    .iter()
                    .map(|item| match *item {
                        "/A" | "/K" | "/O" => line(item, *baselines.next().expect("three lines fit on a page")),
                        art => art.replace("<glyphs>", shown),
                    })
                    .collect();
                format!("ET {} BT", drawn.join(" "))
            }
        })
        .collect();
    let ops: Vec<&Ops<'_>> = ops.iter().map(|ops| ops as &Ops<'_>).collect();
    pages_of(&font, "Identity-H", &ops, &extra, &catalog, &objects, None)
}

/// How many paths `report`'s glyphs are, and how many of its warnings are about text knockout.
fn outlines_and_knockout_warnings(report: &ImportReport) -> (usize, usize) {
    (outlines(&report.document), report.warnings.iter().filter(|w| w.contains("text knockout")).count())
}

/// Before, between and after art the reader skips, see-through text has its own text knockout (ISO
/// 32000-1, 9.3.8), not that of other text.
#[test]
fn see_through_text_after_skipped_art_does_not_take_the_knockout_of_other_text() {
    for skipped in [SKIPPED_FORM, FORM_PAST_A_CURVE, FORM_PAST_CLIPPING_TEXT, FORM_PAST_TEXT_IN_A_KEPT_MODE, UNREAD_SHADING] {
        let files: [(&[&str], usize); _] = [
            (&[skipped, "/A", PATH, "/A", PATH], 3 + 3),
            (&[skipped, "/K", PATH, "/A", PATH], 1 + 3),
            (&[skipped, "/A", PATH, "/K", PATH], 3 + 1),
            (&["/A", PATH, skipped, "/K", PATH], 3 + 1),
            (&["/A", PATH, "/K", PATH, skipped], 3 + 1),
            (&["/A", skipped, "/A", PATH], 3 + 3),
            (&["/A", skipped, "/K", PATH], 3 + 1),
            (&["/K", skipped, "/A", PATH], 1 + 3),
            (&[READ_SHADING, "/A", PATH, "/K", PATH, skipped, "/K", PATH], 3 + 1 + 1),
            (&[READ_SHADING, "/K", PATH, "/K", PATH, skipped, "/A", PATH], 1 + 1 + 3),
            // Opaque text is one path either way, and its state counts for none of the other text.
            (&["/O", skipped, "/K", PATH], 1 + 1),
            (&[skipped, "/O", PATH, "/O", PATH], 1 + 1),
        ];
        for (items, paths) in files {
            let report = open(&pages_of_text_and_paths(&[items]));
            assert_eq!(outlines_and_knockout_warnings(&report), (paths, 0), "{items:?}: {:?}", report.warnings);
        }
    }
}

/// Art between text leaves each text its own text knockout: hidden optional content, paths that paint
/// nothing, the art of a Type 3 glyph, of a pattern's cell and of a soft mask's group, and a form that is
/// drawn.
#[test]
fn see_through_text_keeps_its_knockout_after_other_art() {
    for art in [
        "",
        "/OC /MC0 BDC 230 10 5 5 re f EMC",
        "/OC /MC0 BDC /Fm0 Do EMC",
        "230 10 m h S 230 10 5 5 re n",
        "/Fm1 Do",
        "q /Pattern cs /P0 scn 230 10 5 5 re f Q",
        "q /M gs 230 10 5 5 re f Q",
        "/Fm0 Do",
    ] {
        let report = open(&pages_of_text_and_paths(&[&[art, "/A", PATH, "/K", PATH]]));
        assert_eq!(outlines_and_knockout_warnings(&report), (3 + 1, 0), "{art}: {:?}", report.warnings);
    }
}

/// Past the reader's limit on saved graphics states, a `Q` leaves it the clipping mode set after the
/// `q`. The text after it still has its own text knockout.
#[test]
fn see_through_text_keeps_its_knockout_after_text_past_the_limit_on_saved_states() {
    let (saves, restores) = ("q ".repeat(5000), "Q ".repeat(5000));
    let art = format!("q 200 10 10 10 re W n BT /F1 40 Tf 20 100 Td {saves} q 7 Tr Q <glyphs> {restores} ET /Fm0 Do Q");
    let report = open(&pages_of_text_and_paths(&[&[&art, "/K", PATH, "/A", PATH]]));
    assert_eq!(outlines_and_knockout_warnings(&report), (1 + 3, 0), "{:?}", report.warnings);
}

/// A clipping mode that no glyph is shown in clips nothing, so the form after it is drawn, and each text
/// has its own text knockout.
#[test]
fn see_through_text_keeps_its_knockout_after_a_clipping_mode_that_shows_no_glyph() {
    let report = open(&pages_of_text_and_paths(&[&[FORM_PAST_NO_GLYPHS, "/A", PATH, "/K", PATH, UNREAD_SHADING]]));
    assert_eq!(outlines_and_knockout_warnings(&report), (3 + 1, 0), "{:?}", report.warnings);
}

/// A form drawn in clips that leave no area and then as it shows: the text after the first has its
/// own text knockout, and so does that of the form where it shows, also beside art the reader skips.
#[test]
fn see_through_text_in_a_form_keeps_its_knockout_beside_a_copy_the_clip_leaves_out() {
    let hidden = "q 10 10 10 10 re W n 100 100 10 10 re W n /Fm2 Do Q";
    let files: [(&[&str], (usize, usize)); 4] = [
        (&[hidden, "/Fm2 Do"], (3 + 1, 0)),
        (&[hidden, "/K", PATH, "/K", PATH], (1 + 1, 0)),
        (&[UNREAD_SHADING, "/Fm2 Do"], (3 + 1, 0)),
        (&["q 0 0 300 200 re W n", UNREAD_SHADING, hidden, "/Fm2 Do Q"], (3 + 1, 0)),
    ];
    for (items, expected) in files {
        let report = open(&pages_of_text_and_paths(&[items]));
        assert_eq!(outlines_and_knockout_warnings(&report), expected, "{items:?}: {:?}", report.warnings);
    }
}

/// The text of each page has its own text knockout, also on a page beside one with skipped art.
#[test]
fn see_through_text_keeps_its_knockout_on_a_page_beside_one_with_skipped_art() {
    let (skips, whole): (&[&str], &[&str]) = (&["/A", SKIPPED_FORM, "/K", PATH], &["/A", PATH, "/K", PATH]);
    for pages in [[whole, whole], [skips, whole], [whole, skips], [skips, skips]] {
        let report = open(&pages_of_text_and_paths(&pages));
        assert_eq!(outlines_and_knockout_warnings(&report), (4 + 4, 0), "{pages:?}: {:?}", report.warnings);
    }
}

/// Many text operators with no path between them each keep their own text knockout.
#[test]
fn every_one_of_many_text_operators_keeps_its_knockout() {
    let mut items = vec![];
    for _ in 0..2000 {
        items.extend(["q /A gs BT () Tj ET Q", "q /K gs BT () Tj ET Q"]);
    }
    items.extend(["/A", "/K"]);
    let report = open(&pages_of_text_and_paths(&[items.as_slice()]));
    assert_eq!(outlines_and_knockout_warnings(&report), (3 + 1, 0), "{:?}", report.warnings);
}

/// Before and after art the reader skips, see-through text filled and stroked by one operator is a
/// knockout group, though the text after the next path is stroked only. So are glyphs in two colors
/// of one text object, in a file opened as outlines.
#[test]
fn see_through_text_beside_skipped_art_is_knocked_out_within_its_text_object() {
    let extra = &format!("/ExtGState << /G << /ca 0.5 /CA 0.5 >> >> {SHADINGS}");
    let group = (BlendMode::Normal, false, 2);
    for (before, after) in [(UNREAD_SHADING, ""), ("", UNREAD_SHADING), (READ_SHADING, UNREAD_SHADING)] {
        let stroked = |id: &dyn Fn(char) -> String| {
            let text = format!("[{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
            format!("ET {before} 1 0 0 rg 0 0 1 RG 4 w /G gs 2 Tr {BEGIN} {text} ET {PATH} 1 Tr BT /F1 40 Tf 20 40 Td {text} ET {PATH} {after} BT")
        };
        for d in both_ways(&page_with(stroked, extra, &[], None)) {
            assert_eq!((outlines(&d), knockout_groups(&d)), (2 + 1, vec![group]), "{before} {after}");
        }
        // A stroke in a text object of its own isn't of the fill below it, see-through or opaque.
        for (fill, stroke) in [("/G gs", ""), ("", "/G gs")] {
            let apart = |id: &dyn Fn(char) -> String| {
                let text = format!("[{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
                format!(
                    "ET {before} 1 0 0 rg 0 0 1 RG 4 w {fill} {BEGIN} {text} ET {stroke} {BEGIN} 1 Tr {text} ET {PATH} 2 Tr BT /F1 40 Tf 20 40 Td {text} ET {PATH} {after} BT"
                )
            };
            for d in both_ways(&page_with(apart, extra, &[], None)) {
                assert_eq!((outlines(&d), knockout_groups(&d)), (2 + 2, vec![group]), "{before} {after} {fill}");
            }
        }
        let colors = |id: &dyn Fn(char) -> String| {
            let text = format!("1 0 0 rg {} Tj 8 0 Td 0 0 1 rg {} Tj", id(KA), id(KA));
            format!("ET {before} /G gs {BEGIN} {text} ET {PATH} BT /F1 40 Tf 20 40 Td {text} ET {PATH} {after} BT")
        };
        let [_, d] = both_ways(&page_with(colors, extra, &[], None));
        assert_eq!((outlines(&d), knockout_groups(&d)), (2 + 2, vec![group; 2]), "{before} {after}");
    }
}

/// Text operators that show no glyph draw nothing, so neither their text knockout nor their text
/// object counts for the glyphs before them.
#[test]
fn text_operators_without_glyphs_leave_the_text_knockout_of_the_glyphs() {
    let state = "/ExtGState << /G << /ca 0.5 >> /A << /ca 0.5 /TK false >> /K << /ca 0.5 /TK true >> >>";
    for empty in ["() Tj", "[] TJ", "[-250] TJ", "() '", "0 0 () \""] {
        // Knockout off stays off, with no warning.
        let ops = |id: &dyn Fn(char) -> String| {
            let (ka, sign) = (id(KA), id(SIGN_I));
            format!("ET 1 0 0 rg /A gs {BEGIN} {ka} Tj 0 0 1 rg [300 {ka}] TJ {ka} Tj {sign} Tj ET /K gs BT /F1 40 Tf {empty}")
        };
        let report = open(&page_with(ops, state, &[], None));
        assert_eq!((outlines(&report.document), knockout_groups(&report.document)), (4, vec![]), "{empty}");
        assert!(!report.warnings.iter().any(|w| w.contains("text knockout")), "{empty}: {:?}", report.warnings);
        // Glyphs in two colors are still of one text object.
        let ops =
            |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg /G gs {BEGIN} {} Tj 8 0 Td 0 0 1 rg {} Tj ET BT /F1 40 Tf {empty}", id(KA), id(KA));
        let [_, d] = both_ways(&page_with(ops, state, &[], None));
        assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![(BlendMode::Normal, false, 2)]), "{empty}");
    }
}

/// Overlapping see-through glyphs in two colors can't be one path: a knockout group of a path for
/// each color shows only the later one where they overlap, and still does once exported.
#[test]
fn outlined_translucent_glyphs_in_two_colors_knock_each_other_out() {
    let ops = |back: u32| {
        move |id: &dyn Fn(char) -> String| {
            format!("ET 1 0 0 rg /G gs {BEGIN} {} Tj 0 0 1 rg [{back} {}] TJ {} Tj {} Tj", id(KA), id(KA), id(KA), id(SIGN_I))
        }
    };
    let state = "/ExtGState << /G << /ca 0.5 >> >>";
    let d = open(&page_with(ops(300), state, &[], None)).document;
    assert_eq!(texts(&d), [""; 0]);
    assert_eq!(outlines(&d), 2, "a path for each color");
    assert_eq!(knockout_groups(&d), [(BlendMode::Normal, false, 2)]);
    assert_eq!(twice_covered(&d), 0, "nothing shows through the later glyph");
    let back = import(&export(&d, &PdfOptions::default()).unwrap()).unwrap();
    assert_eq!(twice_covered(&back), 0, "nor once exported");
    // Apart, they need no group. With knockout off they show through each other.
    let d = open(&page_with(ops(0), state, &[], None)).document;
    assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![]));
    let d = open(&page_with(ops(300), "/ExtGState << /G << /ca 0.5 /TK false >> >>", &[], None)).document;
    assert_eq!((outlines(&d), knockout_groups(&d)), (4, vec![]));
    assert!(twice_covered(&d) > 0);
}

/// Opaque glyphs of a text object are replaced by the see-through ones over them too. Those of
/// another text object show through.
#[test]
fn opaque_glyphs_opened_as_outlines_are_knocked_out_by_see_through_ones_of_their_text_object() {
    // Half-opaque blue over opaque red.
    let mixed =
        |d: &Document| vectorcraft_testkit::raster::render_artboard(d).count(|p| p[0].abs_diff(128) < 5 && p[1] < 5 && p[2].abs_diff(128) < 5);
    for (between, groups) in [("8 0 Td /G gs", 1), ("ET /G gs BT /F1 40 Tf 28 100 Td", 0)] {
        let ops = |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg {BEGIN} {} Tj {between} 0 0 1 rg {} Tj", id(KA), id(KA));
        let [_, d] = both_ways(&page_with(ops, "/ExtGState << /G << /ca 0.5 >> >>", &[], None));
        assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![(BlendMode::Normal, false, 2); groups]), "{between}");
        assert_eq!(mixed(&d) > 0, groups == 0, "{between}");
    }
}

/// Opaque glyphs of two text objects, drawn alike, come in as one path. A see-through glyph of the second
/// object replaces the opaque one of that object below it, and the first object stays out of their group.
#[test]
fn a_see_through_glyph_replaces_the_opaque_one_of_its_text_object_drawn_like_the_object_before() {
    for (over, groups) in [("", 0), ("8 0 Td /G gs 0 0 1 rg <ka> Tj", 1)] {
        let ops =
            |id: &dyn Fn(char) -> String| format!("ET 1 0 0 rg {BEGIN} <ka> Tj ET BT /F1 40 Tf 20 40 Td <ka> Tj {over}").replace("<ka>", &id(KA));
        let [_, d] = both_ways(&page_with(ops, "/ExtGState << /G << /ca 0.5 >> >>", &[], None));
        assert_eq!((outlines(&d), knockout_groups(&d)), (1 + 2 * groups, vec![(BlendMode::Normal, false, 2); groups]), "{over}");
    }
}

/// A page that draws a form, a knockout group: `ops` over a red box, with `state` as `/G`, after
/// `clip`, and the page's font. The form's box is smaller than the page. Object
/// `first_extra(1) + 5` is a soft mask's form, dark on the left.
fn knockout_form(state: &str, clip: &str, ops: impl Fn(&dyn Fn(char) -> String) -> String) -> Document {
    open(&knockout_form_page(state, clip, ops)).document
}

/// The file of [`knockout_form`].
fn knockout_form_page(state: &str, clip: &str, ops: impl Fn(&dyn Fn(char) -> String) -> String) -> Vec<u8> {
    let font = TestFont::matra();
    FontDb::global().add_font(font.program.clone());
    let id = |c| format!("<{:04X}>", font.glyph(c).0);
    // The page's font, whose objects are the first of the page's extra ones ([`page_of`]).
    let n = first_extra(1);
    let form = stream(
        &format!(
            "/Type /XObject /Subtype /Form /BBox [-10 60 200 180] /Group << /S /Transparency /K true >> /Resources << /ExtGState << /G << {state} >> >> /Font << /F1 << /Type /Font /Subtype /Type0 /BaseFont /MatratestSans-Regular /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >> >> >>",
            n + 2,
            n + 3
        ),
        &format!("1 0 0 rg 0 80 150 80 re f {clip} /G gs {BEGIN} {} ET", ops(&id)),
    );
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.2 g 0 0 50 200 re f 0.9 g 50 0 250 200 re f",
    );
    page_with(|_| "ET /X0 Do BT".to_string(), &format!("/XObject << /X0 {} 0 R >>", n + 4), &[form, mask], None)
}

/// How many pixels of `d` are blue drawn on white at the opacity that leaves `rest` of the red and
/// green.
fn blue_on_white(d: &Document, rest: u8) -> usize {
    vectorcraft_testkit::raster::render_artboard(d).count(|p| p[0].abs_diff(rest) < 5 && p[1].abs_diff(rest) < 5 && p[2] > 250)
}

/// In a knockout group of the file, half-opaque glyphs of a text object replace all of the art below
/// them in that group, as any element of it does: the red doesn't show through them.
#[test]
fn outlined_glyphs_in_a_knockout_group_replace_the_art_below_them() {
    let ops = |id: &dyn Fn(char) -> String| format!("0 1 0 rg {} Tj 0 0 1 rg [300 {}] TJ {} Tj {} Tj", id(KA), id(KA), id(KA), id(SIGN_I));
    let d = knockout_form("/ca 0.5", "", ops);
    assert_eq!(outlines(&d), 2);
    assert_eq!(knockout_groups(&d), [(BlendMode::Normal, false, 2); 2], "the file's group, and the glyphs' in it");
    assert!(blue_on_white(&d, 128) > 0, "half-opaque blue on white, not on red");
}

/// Fills and strokes at different opacities in a knockout group of the file are elements of that
/// group: each replaces the art below it, the strokes the fills too. A clip that covers the page
/// leaves them so, and a soft mask masks each.
#[test]
fn outlined_glyphs_filled_and_stroked_in_a_knockout_group_replace_the_art_below_them() {
    let ops = |id: &dyn Fn(char) -> String| format!("0 1 0 rg 0 0 1 RG 4 w 2 Tr [{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
    let state = "/ca 0.5 /CA 0.25";
    for clip in ["", "0 0 300 200 re W n"] {
        let d = knockout_form(state, clip, ops);
        assert_eq!(outlines(&d), 2, "{clip}");
        assert_eq!(knockout_groups(&d), [(BlendMode::Normal, false, 3)], "{clip}: the box, the fills and the strokes");
        assert!(blue_on_white(&d, 191) > 0, "{clip}: the strokes on white, not on red or green");
    }
    // A clip in the form's box that cuts the bottom of the glyphs off goes round the fills and the
    // strokes apart.
    let d = knockout_form(state, "0 105 200 75 re W n", ops);
    assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![(BlendMode::Normal, false, 3)]));
    let mut clipped = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
            clipped.push(((n.opacity * 100.0).round(), n.children().map_or(0, |c| c.len())));
        }
    });
    assert_eq!(clipped, [(50.0, 2), (25.0, 2)], "the clipping path and the fills, and it and the strokes");
    assert!(blue_on_white(&d, 191) > 0, "the strokes on white, not on red or green");
    let mask = format!("{state} /SMask << /S /Luminosity /G {} 0 R >>", first_extra(1) + 5);
    let d = knockout_form(&mask, "", ops);
    assert_eq!((outlines(&d), masked_outlines(&d)), (2, 2));
    assert_eq!(knockout_groups(&d), [(BlendMode::Normal, false, 3)]);
}

/// How many objects `d` holds, the art of its soft masks included.
fn objects_with_masks(d: &Document) -> usize {
    let mut n = 0;
    d.walk(|node| n += 1 + node.extras().mask.as_ref().map_or(0, |m| m.art.count_with_masks()));
    n
}

/// Masked fills and strokes that become elements of the file's knockout group each take a copy of the
/// mask's art, as long as the import's objects have room for all the copies. One object short of that,
/// the group of the two keeps its one mask, and nothing is left out.
#[test]
fn the_mask_copies_of_glyph_outlines_in_a_knockout_group_stay_within_the_objects() {
    let ops = |id: &dyn Fn(char) -> String| format!("0 1 0 rg 0 0 1 RG 4 w 2 Tr [{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
    let state = format!("/ca 0.5 /CA 0.25 /SMask << /S /Luminosity /G {} 0 R >>", first_extra(1) + 5);
    let bytes = knockout_form_page(&state, "", ops);
    let within = |limit: usize| {
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() });
        crate::import::TEST_MAX_OBJECTS.set(old);
        r.unwrap()
    };
    // The box and the mask's two rectangles take three objects.
    let enough = (4..100).find(|&limit| masked_outlines(&within(limit).document) == 2).expect("room for a mask on each");
    let d = within(enough).document;
    assert_eq!((outlines(&d), knockout_groups(&d)), (2, vec![(BlendMode::Normal, false, 3)]));
    assert!(objects_with_masks(&d) <= enough, "{} objects within {enough}", objects_with_masks(&d));
    let short = within(enough - 1);
    assert_eq!((outlines(&short.document), masked_outlines(&short.document)), (2, 0));
    assert_eq!(knockout_groups(&short.document), [(BlendMode::Normal, false, 2), (BlendMode::Normal, true, 2)]);
    assert!(!short.warnings.iter().any(|w| w.contains("left out")), "{:?}", short.warnings);
}

/// See-through glyphs filled or stroked with a tiling pattern, whose cell is read for each glyph, are
/// one element as those in a plain color are: the fills share a path, and the strokes of an operator go
/// in the group of the glyphs it filled. With text knockout off each glyph stays apart, its stroke in one
/// group with its fill.
#[test]
fn outlined_translucent_glyphs_painted_with_a_tiling_pattern_are_one_element() {
    let cell = stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>", "0 0 1 rg 0 0 10 10 re f");
    let group = (BlendMode::Normal, false, 2);
    let filled = ("/Pattern cs /P0 scn", (1, vec![]), (3, vec![]));
    let stroked = ("1 0 0 rg /Pattern CS /P0 SCN 4 w 2 Tr", (2, vec![group]), (6, vec![group; 3]));
    for (set, together, apart) in [filled, stroked] {
        let ops = |id: &dyn Fn(char) -> String| format!("ET {set} /G gs {BEGIN} [{} 300 {}{}] TJ", id(KA), id(KA), id(SIGN_I));
        let page = |tk: &str| {
            let extra = format!("/Pattern << /P0 {} 0 R >> /ExtGState << /G << /ca 0.5 /CA 0.5 {tk} >> >>", first_extra(1) + 4);
            page_with(ops, &extra, std::slice::from_ref(&cell), None)
        };
        for d in both_ways(&page("")) {
            assert_eq!(texts(&d), [""; 0], "{set}");
            assert_eq!((outlines(&d), knockout_groups(&d)), together, "{set}");
        }
        for d in both_ways(&page("/TK false")) {
            assert_eq!((outlines(&d), knockout_groups(&d)), apart, "{set}");
        }
    }
}

/// The knockout group of a text object counts as an object of the import, as its paths do. Without
/// room for the group the paths stay.
#[test]
fn the_knockout_group_of_glyph_outlines_counts_as_an_object() {
    let ops = |id: &dyn Fn(char) -> String| format!("1 0 0 rg /G gs {} Tj 0 0 1 rg [300 {}] TJ {} Tj {} Tj", id(KA), id(KA), id(KA), id(SIGN_I));
    let bytes = page_with(ops, "/ExtGState << /G << /ca 0.5 >> >>", &[], None);
    let within = |limit: usize| {
        let old = crate::import::TEST_MAX_OBJECTS.replace(limit);
        let r = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() });
        crate::import::TEST_MAX_OBJECTS.set(old);
        let d = r.unwrap().document;
        (outlines(&d), knockout_groups(&d).len())
    };
    assert_eq!([within(3), within(2), within(1)], [(2, 1), (2, 0), (1, 0)]);
}

/// Glyphs under a soft mask are one element too, masked once. With text knockout off the mask is
/// applied to each glyph.
#[test]
fn outlined_glyphs_under_a_soft_mask_are_masked_once() {
    // A luminosity mask (object `first_extra(1) + 4`) of mid gray over the page.
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>", "0.5 g 0 0 300 200 re f");
    for (tk, paths) in [("", 1), ("/TK false", 3)] {
        let mask = format!("/ExtGState << /M << {tk} /SMask << /S /Luminosity /G {} 0 R >> >> >>", first_extra(1) + 4);
        let ops = |id: &dyn Fn(char) -> String| format!("ET /M gs {BEGIN} {} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I));
        let bytes = page_with(ops, &mask, std::slice::from_ref(&group), None);
        let report = open(&bytes);
        assert_eq!(texts(&report.document), [""; 0], "{tk}");
        assert_eq!(outlines(&report.document), paths, "{tk}");
    }
}

/// The strokes of blended or masked glyphs replace the fills below them: the blend mode and the
/// mask are applied once, to the group of both.
#[test]
fn outlined_glyphs_filled_and_stroked_take_a_blend_mode_or_mask_as_one() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.2 g 0 0 150 200 re f 0.9 g 150 0 150 200 re f",
    );
    let mask = format!("/SMask << /S /Luminosity /G {} 0 R >>", first_extra(1) + 4);
    for (state, blend, masked) in [("/BM /Multiply", BlendMode::Multiply, false), (mask.as_str(), BlendMode::Normal, true)] {
        let ops = |id: &dyn Fn(char) -> String| format!("/G gs 1 0 0 rg 0 0 1 RG 2 Tr 4 w [{}{}{}] TJ", id(KA), id(KA), id(SIGN_I));
        let bytes = page_with(ops, &format!("/ExtGState << /G << {state} >> >>"), std::slice::from_ref(&group), None);
        let d = open(&bytes).document;
        assert_eq!(texts(&d), [""; 0], "{state}");
        assert!(outlines(&d) > 1, "{state}: fills and strokes");
        assert_eq!(knockout_groups(&d), [(blend, masked, outlines(&d))], "{state}");
        assert_eq!(masked_outlines(&d), 0, "{state}");
    }
}

/// What the glyph outlines of `d` draw: how many path elements, and the box round them all.
fn outline_geometry(d: &Document) -> (usize, Rect) {
    let (mut elements, mut bounds) = (0, None::<Rect>);
    d.walk(|n| {
        if is_glyph_outlines(n)
            && let Some(p) = n.path_data()
        {
            let path = p.to_bezpath();
            elements += path.elements().len();
            let b = path.bounding_box();
            bounds = Some(bounds.map_or(b, |u| u.union(b)));
        }
    });
    (elements, bounds.unwrap_or(Rect::ZERO))
}

/// A line kept as outlines draws the glyphs where they are drawn when the file is opened as
/// outlines: none dropped or moved.
#[test]
fn kept_glyphs_are_where_the_file_draws_them() {
    for (drawn, sign_width) in [(vec![KA, KA, SIGN_I], None), (vec![KA, SIGN_I], Some(0.0))] {
        let bytes = page(&drawn, sign_width);
        let kept = open(&bytes);
        let all = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
        assert_eq!(texts(&kept.document), [""; 0], "the line is kept as outlines");
        let (kept, all) = (outline_geometry(&kept.document), outline_geometry(&all.document));
        assert!(all.0 > 0, "the glyphs have outlines");
        assert_eq!(kept.0, all.0, "every outline element is kept");
        for (a, b) in [(kept.1.x0, all.1.x0), (kept.1.y0, all.1.y0), (kept.1.x1, all.1.x1), (kept.1.y1, all.1.y1)] {
            assert!((a - b).abs() < 1e-6, "{:?} vs {:?}", kept.1, all.1);
        }
    }
}

/// How many glyph outlines carry a soft mask of their own.
fn masked_outlines(d: &Document) -> usize {
    let mut n = 0;
    d.walk(|node| n += usize::from(is_glyph_outlines(node) && node.extras().mask.is_some()));
    n
}

/// A mask that isn't constant (dark on the left, light on the right) is one mask on the path of all
/// the glyphs of a text object. With text knockout off (`TK` false) it is a mask of its own on each
/// glyph: those that overlap composite one by one.
#[test]
fn outlined_glyphs_under_a_varying_soft_mask_are_masked_as_one() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.2 g 0 0 150 200 re f 0.9 g 150 0 150 200 re f",
    );
    for (tk, paths) in [("", 1), ("/TK false", 3)] {
        let mask = format!("/ExtGState << /M << {tk} /SMask << /S /Luminosity /G {} 0 R >> >> >>", first_extra(1) + 4);
        let ops = |id: &dyn Fn(char) -> String| format!("ET /M gs {BEGIN} {} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I));
        let bytes = page_with(ops, &mask, std::slice::from_ref(&group), None);
        let report = open(&bytes);
        assert_eq!(texts(&report.document), [""; 0], "{tk}");
        assert_eq!(outlines(&report.document), paths, "{tk}");
        assert_eq!(masked_outlines(&report.document), paths, "{tk}: each path has its own mask");
        // Opened as outlines too.
        let all = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
        assert_eq!((outlines(&all.document), masked_outlines(&all.document)), (paths, paths), "{tk}");
    }
}

/// Opaque overlapping glyphs stay type when the mask fully shows or hides the art at each point.
#[test]
fn overlapping_opaque_glyphs_under_a_black_and_white_soft_mask_stay_type() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>",
        "1 g 0 0 150 200 re f 0 g 150 0 150 200 re f",
    );
    for (tk, paths) in [("", 1), ("/TK false", 2)] {
        let mask = format!("/ExtGState << /M << {tk} /SMask << /S /Luminosity /G {} 0 R >> >> >>", first_extra(1) + 4);
        let ops = |id: &dyn Fn(char) -> String| format!("ET /M gs {BEGIN} [{} 300 {}] TJ", id(KA), id(KA));
        let bytes = page_with(ops, &mask, std::slice::from_ref(&group), None);
        let report = open(&bytes);
        let d = &report.document;
        assert_eq!(texts(d), [format!("{KA}{KA}")], "{tk}");
        assert_eq!(outlines(d), 0, "{tk}");
        assert!(!report.warnings.iter().any(|w| w == OVERLAPPING_GLYPHS_NOTE), "{tk}: {:?}", report.warnings);

        let [_, outlined] = both_ways(&bytes);
        assert_eq!(outlines(&outlined), paths, "{tk}");
    }
}

/// A vertical line (upright glyphs) with one glyph filled and stroked stays type: it doesn't come
/// in as the outlines of that glyph alone, losing the glyph filled only. Every glyph comes in
/// filled (#8015).
#[test]
fn a_vertical_line_with_one_glyph_filled_and_stroked_keeps_every_glyph_filled() {
    let bytes = page_in("Identity-V", |id| format!("1 0 0 rg 0 0 1 RG 2 w {} Tj 2 Tr {} Tj 0 Tr", id(KA), id(SIGN_I)), "", &[], None);
    let report = open(&bytes);
    let mut runs = vec![];
    report.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            runs.extend(t.runs.iter().map(|r| (r.text.clone(), !r.style.fill.is_none(), !r.style.stroke.is_none())));
        }
    });
    let filled: String = runs.iter().filter(|r| r.1).map(|r| r.0.as_str()).collect();
    assert_eq!(filled, format!("{KA}{SIGN_I}"), "every glyph filled: {runs:?}");
    let stroked: String = runs.iter().filter(|r| r.2).map(|r| r.0.as_str()).collect();
    assert_eq!(stroked, SIGN_I.to_string(), "{runs:?}");
}
