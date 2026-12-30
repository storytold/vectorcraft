//! Type in a script whose letters reorder as they are set (here Devanagari), in a font the PDF
//! carries for a family that isn't installed: it opens as type in that font when the type draws what
//! the file drew, and keeps the file's glyphs as outlines otherwise. The file is written from the PDF
//! specification (ISO 32000-1 §9.7, composite fonts), its font program a renamed test font over
//! Source Sans 3 ([`vectorcraft_text::test_fonts::matra_font`]).

use std::fmt::Write;

use kurbo::Shape;
use vectorcraft_doc::{Document, NodeKind, TextObject};
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{matra_font, source_sans_gid};

use crate::import::VISIBILITY_READS;
use crate::tests::actual_text::{custom_pdf_catalog, stream};
use crate::tests::live_text::{renamed, texts};
use crate::*;

/// The glyphs of the font: the Source Sans 3 letter that draws each, and the characters it shows.
/// Ka, the vowel sign I (drawn before its consonant), the conjunct of Ka and Ssa, and Ka with the sign.
const GLYPHS: [(char, &str); 4] = [('a', "\u{0915}"), ('i', "\u{093F}"), ('N', "\u{0915}\u{094D}\u{0937}"), ('U', "\u{0915}\u{093F}")];
/// The type's size on the page.
const SIZE: f64 = 20.0;

fn gid(letter: char) -> u16 {
    source_sans_gid(letter).expect("Source Sans 3 has the letter")
}

/// The advance of `letter` in thousandths of an em.
fn width(letter: char) -> f64 {
    let face = FontDb::global().face("Source Sans 3", "Regular").expect("Source Sans 3 is bundled");
    (face.advance(u32::from(gid(letter))) * 1000.0 / face.units_per_em()).round()
}

/// The operator that shows the glyphs of `letters` ([`GLYPHS`]).
fn show(letters: &str) -> String {
    format!("<{}> Tj", letters.chars().map(|c| format!("{:04X}", gid(c))).collect::<String>())
}

/// A page with a line of the glyphs of each of `lines` ([`show`]), 80 pt apart, in a font of a family
/// no machine has installed, embedded with a ToUnicode map.
fn page(lines: &[&str]) -> Vec<u8> {
    page_with_art(lines, "", "", vec![])
}

/// A page with the same font and optional art after the text. Extra objects start at 10.
fn page_with_art(lines: &[&str], art: &str, resources: &str, extra: Vec<Vec<u8>>) -> Vec<u8> {
    pages_with_art(lines, art, resources, extra, 1)
}

fn pages_with_art(lines: &[&str], art: &str, resources: &str, extra: Vec<Vec<u8>>, pages: usize) -> Vec<u8> {
    pages_with_catalog(lines, art, resources, extra, pages, "")
}

/// [`pages_with_art`] with `catalog` among the entries of the file's catalog.
pub(super) fn pages_with_catalog(lines: &[&str], art: &str, resources: &str, extra: Vec<Vec<u8>>, pages: usize, catalog: &str) -> Vec<u8> {
    pages_showing(&GLYPHS, lines, art, resources, extra, pages, catalog)
}

/// [`pages_with_catalog`] whose font shows the characters `glyphs` gives, as [`GLYPHS`] does.
fn pages_showing(glyphs: &[(char, &str)], lines: &[&str], art: &str, resources: &str, extra: Vec<Vec<u8>>, pages: usize, catalog: &str) -> Vec<u8> {
    let program = renamed(&matra_font().expect("the test font builds"), &[("Matratest", "Carrytest")]);
    let utf16 = |text: &str| text.encode_utf16().map(|unit| format!("{unit:04X}")).collect::<String>();
    let rows: Vec<String> = glyphs.iter().map(|&(letter, text)| format!("<{:04X}> <{}>", gid(letter), utf16(text))).collect();
    let widths: Vec<String> = glyphs.iter().map(|&(letter, _)| format!("{} [{}]", gid(letter), width(letter))).collect();
    let map = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange {} beginbfchar {} endbfchar endcmap end end",
        rows.len(),
        rows.join(" ")
    );
    let descendant = format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /CarrytestSans-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity /DW 1000 /W [{}] >>",
        widths.join(" ")
    );
    let descriptor = "<< /Type /FontDescriptor /FontName /CarrytestSans-Regular /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1024 /Descent -400 /CapHeight 660 /StemV 80 /FontFile2 8 0 R >>";
    let font = b"<< /Type /Font /Subtype /Type0 /BaseFont /CarrytestSans-Regular /Encoding /Identity-H /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>";
    let mut content = lines.iter().map(|line| show(line)).collect::<Vec<_>>().join(" 0 -80 Td ");
    if !art.is_empty() {
        content.push_str(&format!(" ET {art} BT"));
    }
    let program = stream(&format!("/Length1 {}", program.len()), &program);
    let mut objects = vec![descendant.into_bytes(), descriptor.into(), program, stream("", map.as_bytes())];
    objects.extend(extra);
    custom_pdf_catalog(&content, font, resources, &objects, pages, catalog)
}

/// `bytes` opened with its text as type, and how many times its pages were read.
fn open(bytes: &[u8]) -> (ImportReport, usize) {
    let before = imports_of(bytes);
    let report = import_with_report(bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    (report, imports_of(bytes) - before)
}

/// The left edge of each glyph with ink that `t` lays out, all in a font kept with the document.
fn lefts(t: &TextObject) -> Vec<f64> {
    let db = FontDb::global();
    let laid = vectorcraft_text::layout(db, t);
    let inked = laid.glyphs.iter().filter(|g| !g.outline.elements().is_empty());
    inked
        .map(|g| {
            assert!(db.is_file_font(g.font_id), "{} is set in the file's font", t.plain_text());
            (t.xf * g.outline.clone()).bounding_box().x0
        })
        .collect()
}

/// Where a line of `letters` that starts at `x` = 20 has the left edge of each glyph's ink.
fn drawn_lefts(letters: &str) -> Vec<f64> {
    let db = FontDb::global();
    let face = db.face("Source Sans 3", "Regular").expect("Source Sans 3 is bundled");
    let mut x = 20.0;
    let mut out = vec![];
    for letter in letters.chars() {
        let ink = db.outline(&face, u32::from(gid(letter))).bounding_box();
        out.push(x + ink.x0 * SIZE / face.units_per_em());
        x += width(letter) * SIZE / 1000.0;
    }
    out
}

/// Asserts that `t` reads `text` and draws the glyphs of `letters` where the file does.
fn assert_draws(t: &TextObject, text: &str, letters: &str) {
    assert_eq!(t.plain_text(), text);
    let (got, want) = (lefts(t), drawn_lefts(letters));
    assert_eq!(got.len(), want.len(), "{text}: {got:?} for {want:?}");
    for (got, want) in got.iter().zip(&want) {
        assert!((got - want).abs() < SIZE * 0.03, "{text}: {got} for {want}");
    }
}

fn outlined(d: &Document) -> usize {
    let mut n = 0;
    d.walk(|node| n += usize::from(is_glyph_outlines(node) && matches!(node.kind, NodeKind::Path { .. })));
    n
}

/// Consonants in reading order, and a line whose vowel sign is drawn before the Ka it follows (R15 of
/// the Unicode Standard, section 12.1), open as type in the font the file carries, the second line in
/// reading order. The fonts come from the first reading of the pages, so there are two.
#[test]
fn a_line_in_a_font_the_file_carries_opens_as_type_in_it() {
    let bytes = page(&["aa", "aia"]);
    let (report, readings) = open(&bytes);
    let lines = texts(&report.document);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_draws(&lines[0], "\u{0915}\u{0915}", "aa");
    assert_draws(&lines[1], "\u{0915}\u{0915}\u{093F}", "aia");
    assert_eq!(outlined(&report.document), 0);
    assert!(!report.warnings.iter().any(|w| is_outlines_note(w)), "{:?}", report.warnings);
    assert_eq!(readings, 2);
}

/// The same with a conjunct the file draws as one glyph on the line: it stays one glyph, and the
/// vowel signs of the conjunct and of the Ka after it are drawn before them. A Ka and its sign that
/// the file draws once as one glyph and once as two stay one glyph and two.
#[test]
fn a_conjunct_and_a_vowel_sign_in_a_font_the_file_carries_open_as_type() {
    let (report, _) = open(&page(&["iNia", "Uia"]));
    let lines = texts(&report.document);
    assert_eq!(lines.len(), 2, "{:?}", report.warnings);
    assert_draws(&lines[0], "\u{0915}\u{094D}\u{0937}\u{093F}\u{0915}\u{093F}", "iNia");
    assert_draws(&lines[1], "\u{0915}\u{093F}\u{0915}\u{093F}", "Uia");
    assert_eq!(outlined(&report.document), 0);
}

/// The Khmer Ka and its vowel sign E, which the file draws once as one glyph and once as two, stay one
/// glyph and two in type.
#[test]
fn a_khmer_letter_drawn_as_one_glyph_with_its_vowel_sign_opens_as_type() {
    let glyphs = [('a', "\u{1780}"), ('i', "\u{17C1}"), ('U', "\u{1780}\u{17C1}")];
    let (report, _) = open(&pages_showing(&glyphs, &["Uia"], "", "", vec![], 1, ""));
    let lines = texts(&report.document);
    assert_eq!(lines.len(), 1, "{:?}", report.warnings);
    assert_draws(&lines[0], "\u{1780}\u{17C1}\u{1780}\u{17C1}", "Uia");
    assert_eq!(outlined(&report.document), 0);
}

/// A vowel sign with no consonant after it to belong to, alone or at the end of a line, and two signs
/// before one consonant: the line keeps the file's glyphs, with the note, though the line above it
/// opens as type. Type of "i" or "iia" as drawn would show the file's glyphs in their places, with
/// the sign stored before its consonant.
#[test]
fn a_line_of_uncertain_order_in_a_font_the_file_carries_stays_outlines() {
    for letters in ["aai", "iai", "iia", "i"] {
        let (report, _) = open(&page(&["aa", letters]));
        let lines = texts(&report.document);
        assert_eq!(lines.len(), 1, "{letters}: {lines:?}");
        assert_draws(&lines[0], "\u{0915}\u{0915}", "aa");
        assert_eq!(outlined(&report.document), 1, "{letters}");
        assert!(report.warnings.iter().any(|w| w == RESHAPED_TEXT_NOTE), "{letters}: {:?}", report.warnings);
    }
}

/// A vowel sign drawn at another size than the Ka after it is a run of its own, which would draw as
/// the file did with the sign before its Ka in the text. The line keeps the file's glyphs, with the
/// note.
#[test]
fn a_vowel_sign_at_another_size_than_its_consonant_stays_outlines() {
    let art = format!("BT /F 10 Tf 1 0 0 1 20 500 Tm {} /F 20 Tf {} ET", show("i"), show("a"));
    let (report, _) = open(&page_with_art(&["aa"], &art, "", vec![]));
    let lines = texts(&report.document);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_draws(&lines[0], "\u{0915}\u{0915}", "aa");
    assert!(outlined(&report.document) > 0);
    assert!(report.warnings.iter().any(|w| w == RESHAPED_TEXT_NOTE), "{:?}", report.warnings);
}

/// Pages none of whose lines would open as type in the fonts the file carries are read once.
#[test]
fn pages_whose_lines_all_stay_outlines_are_read_once() {
    let bytes = page(&["aai"]);
    let (report, readings) = open(&bytes);
    assert_eq!(texts(&report.document).len(), 0);
    assert_eq!(outlined(&report.document), 1);
    assert_eq!(readings, 1);
}

/// When shadings use more than half the budget, the importer reads the pages once and keeps the
/// line as outlines.
#[test]
fn a_line_stays_outlines_when_shadings_take_more_than_half_the_budget() {
    let _held = crate::tests::import_fidelity::SHADINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut patterns = String::new();
    let mut art = String::new();
    let mut functions = Vec::new();
    for i in 0..40 {
        let w = 100 + i;
        let s = 100.0 / f64::from(w);
        let object = 10 + i;
        write!(
            patterns,
            "/P{i} << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 {w} 0 1] /Matrix [{s} 0 0 100 0 0] /Function {object} 0 R >> >> "
        )
        .unwrap();
        write!(art, "/Pattern cs /P{i} scn 0 {i} 100 1 re f ").unwrap();
        let stripes = b"{ pop dup truncate sub 0.5 le { 1 0 0 } { 1 1 1 } ifelse }";
        functions.push(stream(&format!("/FunctionType 4 /Domain [0 {w} 0 1] /Range [0 1 0 1 0 1]"), stripes));
    }
    let bytes = page_with_art(&["aa"], &art, &format!("/Pattern << {patterns}>>"), functions);
    let before = function_evaluations_of(&bytes);
    let (report, readings) = open(&bytes);
    let used = function_evaluations_of(&bytes) - before;
    let limit = crate::import_shading::MAX_FUNCTION_EVALUATIONS;
    assert!(used > limit / 2 && used <= limit, "{used} evaluations");
    assert_eq!(readings, 1);
    assert!(texts(&report.document).is_empty());
    assert_eq!(outlined(&report.document), 1);
}

/// Repeated forms share the page's scan allowance across readings.
#[test]
fn repeated_forms_leave_the_line_outlined_when_a_second_scan_exceeds_the_allowance() {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            crate::import_scan::TEST_FORM_CONTENT_LIMIT.set(None);
        }
    }
    crate::import_scan::TEST_FORM_CONTENT_LIMIT.set(Some(4096));
    let _restore = Restore;
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10] /Resources << >>", &vec![b' '; 1024]);
    let bytes = page_with_art(&["aa"], "/X Do /X Do /X Do", "/XObject << /X 10 0 R >>", vec![form]);
    let before = form_content_of(&bytes);
    let before_readings = imports_of(&bytes);
    let report = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    let readings = imports_of(&bytes) - before_readings;
    let used = form_content_of(&bytes) - before;
    assert!(used > 4096 / 2 && used <= 4096, "{used} bytes");
    assert_eq!(readings, 1);
    assert!(texts(&report.document).is_empty());
    assert_eq!(outlined(&report.document), 1);
}

/// A file with a hidden layer looks through its pages for art that a copy with every layer on would
/// show wrongly. It does so once, though the pages are read twice, and the layer's art still opens on
/// its own hidden layer.
#[test]
fn the_pages_are_searched_for_hidden_layers_once_for_both_readings() {
    let group = b"<< /Type /OCG /Name (Hidden) >>".to_vec();
    let art = "/OC /G BDC 0 0 1 rg 100 100 50 50 re f EMC";
    let catalog = "/OCProperties << /OCGs [10 0 R] /D << /Order [10 0 R] /OFF [10 0 R] >> >>";
    let bytes = pages_with_catalog(&["aa"], art, "/Properties << /G 10 0 R >>", vec![group], 2, catalog);
    let (imports, searched) = (imports_of(&bytes), VISIBILITY_READS.get());
    // On this thread, whose count it is.
    let report = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(imports_of(&bytes) - imports, 2);
    assert_eq!(VISIBILITY_READS.get() - searched, 2, "one search of each of the two pages");
    let lines = texts(&report.document);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_draws(&lines[0], "\u{0915}\u{0915}", "aa");
    let hidden: Vec<_> = report.document.layers.iter().filter(|l| l.name.as_deref() == Some("Hidden")).collect();
    assert_eq!(hidden.len(), 1, "{:?}", report.warnings);
    assert!(!hidden[0].visible);
    assert_eq!(hidden[0].children().map(|c| c.len()), Some(2), "a square of each page");
}

/// A page step: its count, its total, and whether it is of the second reading.
type Step = (u64, u64, bool);

/// The page steps of an import of `bytes` while the step at index `stop` cancels the import, and how
/// many times the pages were read.
fn page_steps(bytes: &[u8], stop: Option<usize>) -> (Result<ImportReport, PdfError>, Vec<Step>, usize) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{self, CancelToken, ProgressSink};

    let token = CancelToken::new();
    let seen = Rc::new(RefCell::new(vec![]));
    let sink: ProgressSink = {
        let (seen, token) = (seen.clone(), token.clone());
        Rc::new(move |done, total, what| {
            assert!(what == PAGE_STEP || what == PAGE_AGAIN_STEP, "{what}");
            seen.borrow_mut().push((done, total, what == PAGE_AGAIN_STEP));
            if Some(seen.borrow().len() - 1) == stop {
                token.cancel();
            }
        })
    };
    let before = imports_of(bytes);
    let opts = ImportOptions { text_as: TextAs::Text, ..Default::default() };
    let result = cancel::scope(&token, Some(sink), || import_with_report(bytes, &opts));
    let seen = seen.borrow().clone();
    (result, seen, imports_of(bytes) - before)
}

/// The steps of the second reading go on from the last page of the first one, in their count and in
/// their share of the total, and count its pages. Cancel at any step of either reading stops there.
#[test]
fn progress_moves_through_both_readings_of_the_pages() {
    let bytes = pages_with_art(&["aa"], "", "", vec![], 3);
    let every = [(0, 3, false), (1, 3, false), (2, 3, false), (6, 9, true), (7, 9, true), (8, 9, true), (9, 9, true)];
    let (result, seen, readings) = page_steps(&bytes, None);
    assert_eq!(result.unwrap().document.artboards.len(), 3);
    assert_eq!(seen, every);
    assert_eq!(readings, 2);
    let again: Vec<_> = seen.iter().filter(|s| s.2).map(|&(done, total, _)| pages_read_again(done, total)).collect();
    assert_eq!(again, [(0, 3), (1, 3), (2, 3), (3, 3)]);
    for stop in 0..every.len() {
        let (result, seen, readings) = page_steps(&bytes, Some(stop));
        assert_eq!(result.unwrap_err(), PdfError::Cancelled, "step {stop}");
        assert_eq!(seen, every[..=stop], "step {stop}");
        assert_eq!(readings, if stop < 3 { 1 } else { 2 }, "step {stop}");
    }
}

/// Pages that are read once count to the last page, and a file of one page reports no steps in
/// either reading.
#[test]
fn pages_read_once_and_a_single_page_report_no_second_reading() {
    let (result, seen, readings) = page_steps(&pages_with_art(&["aai"], "", "", vec![], 3), None);
    assert_eq!(result.unwrap().document.artboards.len(), 3);
    assert_eq!((seen, readings), (vec![(0, 3, false), (1, 3, false), (2, 3, false), (3, 3, false)], 1));
    let (result, seen, readings) = page_steps(&page(&["aa"]), None);
    assert_eq!(result.unwrap().document.artboards.len(), 1);
    assert_eq!((seen, readings), (vec![], 2));
}
