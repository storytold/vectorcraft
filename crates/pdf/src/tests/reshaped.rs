//! #5235: type in a script whose letters reorder as they are set (here Devanagari) opens as type
//! only when that type draws what the file drew; otherwise the file's glyphs stay, as outlines.
//! The file is written from scratch from the PDF specification (ISO 32000-1 §9.7, composite
//! fonts), its font program a test font built in code over Source Sans 3
//! ([`vectorcraft_text::test_fonts::matra_font`]): Ka draws Source Sans 3's `a` and the vowel sign
//! I, set before its consonant, draws its `i`.

use kurbo::{Rect, Shape};
use vectorcraft_doc::{Document, NodeKind};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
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
}

impl TestFont {
    /// [`matra_font`]: Ka and the vowel sign I.
    fn matra() -> Self {
        Self { program: matra_font().expect("the test font builds"), family: MATRA_FAMILY, chars: vec![KA, SIGN_I] }
    }

    /// [`joining_alternates_font`]: beh, teh, noon and alef, each mapped to its isolated form.
    fn arabic() -> Self {
        Self { program: joining_alternates_font().expect("the test font builds"), family: JOINING_ALTERNATES_FAMILY, chars: JOINING_LETTERS.to_vec() }
    }

    /// The font's glyph of `c` (Source Sans 3's glyph of the Latin letter that draws it) and its
    /// advance in thousandths of an em.
    fn glyph(&self, c: char) -> (u32, f64) {
        let face = FontDb::global().face(self.family, "Regular").expect("the test font is added");
        let g = face.glyph_for(c);
        (g, (face.advance(g) * 1000.0 / face.units_per_em()).round())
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
    FontDb::global().add_font(font.program.clone());
    let (program, glyph) = (&font.program, |c| font.glyph(c));
    let name = format!("{}-Regular", font.family.replace(' ', ""));
    let hex: String = program.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
    let n = first_extra(1);
    let rows: Vec<String> = font.chars.iter().map(|&c| format!("<{:04X}> <{:04X}>", glyph(c).0, c as u32)).collect();
    let width = |c| sign_width.filter(|_| c == SIGN_I).unwrap_or(glyph(c).1);
    let widths: Vec<String> = font.chars.iter().map(|&c| format!("{} [{}]", glyph(c).0, width(c))).collect();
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
    let content = format!("BT /F1 40 Tf 20 100 Td {} ET", ops(&|c| format!("<{:04X}>", glyph(c).0)));
    pdf_with(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, &content) }], &refs, None)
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

/// Translucent glyphs the file fills one by one composite where they overlap, which one fill of
/// their joined outlines does not do: each keeps a path of its own.
#[test]
fn outlined_translucent_glyphs_stay_apart() {
    let bytes = page_with(|id| format!("/G gs {} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I)), "/ExtGState << /G << /ca 0.5 >> >>", &[], None);
    let report = open(&bytes);
    assert_eq!(texts(&report.document), [""; 0]);
    assert_eq!(outlines(&report.document), 3, "a path each");
}

/// Glyphs the file draws under a soft mask are not joined into one path: the mask would be applied
/// once to the whole, where the file applies it to each glyph.
#[test]
fn outlined_glyphs_under_a_soft_mask_stay_apart() {
    // A luminosity mask (object `first_extra(1) + 4`) of mid gray over the page.
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>", "0.5 g 0 0 300 200 re f");
    let mask = format!("/ExtGState << /M << /SMask << /S /Luminosity /G {} 0 R >> >> >>", first_extra(1) + 4);
    let bytes = page_with(|id| format!("/M gs {} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I)), &mask, &[group], None);
    let report = open(&bytes);
    assert_eq!(texts(&report.document), [""; 0]);
    assert_eq!(outlines(&report.document), 3, "a path each");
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

/// A mask that isn't constant (dark on the left, light on the right) is a mask of its own on each
/// glyph, not one on a group of them: glyphs that overlap composite one by one, as the file draws
/// them.
#[test]
fn outlined_glyphs_under_a_varying_soft_mask_are_masked_one_by_one() {
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceGray >>",
        "0.2 g 0 0 150 200 re f 0.9 g 150 0 150 200 re f",
    );
    let mask = format!("/ExtGState << /M << /SMask << /S /Luminosity /G {} 0 R >> >> >>", first_extra(1) + 4);
    let bytes = page_with(|id| format!("/M gs {} Tj {} Tj {} Tj", id(KA), id(KA), id(SIGN_I)), &mask, &[group], None);
    let report = open(&bytes);
    assert_eq!(texts(&report.document), [""; 0]);
    assert_eq!(outlines(&report.document), 3, "a path each");
    assert_eq!(masked_outlines(&report.document), 3, "each path has its own mask");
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
