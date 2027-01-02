//! #722: type from a PDF lands where the file draws it. Each file here is written from scratch
//! from the PDF specification (ISO 32000-1 §9, "Text": the text state, text-positioning and
//! text-showing operators, Type 0, Type 3 and TrueType fonts, vertical writing), with Source Sans 3
//! from this repo's assets embedded as its font program. What the file draws (its glyphs opened as
//! outlines) and what the type it opens as draws must match contour by contour.

use std::sync::Arc;

use kurbo::{BezPath, PathEl, Point, Rect, Shape};
use vectorcraft_doc::{Document, NodeKind, TextKind, TextObject};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_text::{FontDb, FontFace};

use crate::tests_import_fidelity::stream;
use crate::*;

const SOURCE_SANS: &[u8] = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf");

fn sans() -> Arc<FontFace> {
    FontDb::global().find_postscript("SourceSans3-Regular").expect("Source Sans 3 is built in")
}

/// Source Sans 3's advance of `c`, in thousandths of an em (as a PDF's widths give it).
fn width(c: char) -> f64 {
    let face = sans();
    (face.advance(face.glyph_for(c)) * 1000.0 / face.units_per_em()).round()
}

/// The font program of Source Sans 3 Regular as a stream (ASCII hex).
fn font_file() -> String {
    let hex: String = SOURCE_SANS.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
    stream(&format!("/Length1 {} /Filter /ASCIIHexDecode", SOURCE_SANS.len()), &hex)
}

/// A font descriptor for the font program in object `file`.
fn descriptor(file: usize) -> String {
    format!(
        "<< /Type /FontDescriptor /FontName /SourceSans3-Regular /Flags 32 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1024 /Descent -400 /CapHeight 660 /StemV 80 /FontFile2 {file} 0 R >>"
    )
}

/// A simple TrueType font (WinAnsi, Source Sans 3's widths) described by object `desc`.
fn simple(desc: usize) -> String {
    let widths: Vec<String> = (32u8..=126).map(|c| width(c as char).to_string()).collect();
    format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /FirstChar 32 /LastChar 126 /Widths [{}] /FontDescriptor {desc} 0 R /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    )
}

/// The characters the Type 0 fonts map: printable ASCII, and symbols that stand upright in
/// vertical type and are narrower than an em.
fn cid_chars() -> impl Iterator<Item = char> {
    (32u8..=126).map(char::from).chain("§±×".chars())
}

/// `text` as a string of Source Sans 3's glyph ids, two bytes each (Identity-H or Identity-V,
/// CIDToGIDMap Identity).
fn gids(text: &str) -> String {
    let face = sans();
    let hex: String = text.chars().map(|c| format!("{:04X}", face.glyph_for(c))).collect();
    format!("<{hex}>")
}

/// A ToUnicode map of Source Sans 3's glyph ids for [`cid_chars`].
fn to_unicode() -> String {
    let face = sans();
    let rows: Vec<String> = cid_chars().map(|c| format!("<{:04X}> <{:04X}>", face.glyph_for(c), c as u32)).collect();
    let data = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /Test-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange {} beginbfchar\n{}\nendbfchar endcmap CMapName currentdict /CMap defineresource pop end end",
        rows.len(),
        rows.join("\n")
    );
    stream("", &data)
}

/// A CID-keyed TrueType font (the descendant of the Type 0 fonts) of Source Sans 3 with its
/// widths (/W), described by object `desc`.
fn cid_font(desc: usize) -> String {
    let face = sans();
    let w: Vec<String> = cid_chars().map(|c| format!("{} [{}]", face.glyph_for(c), width(c))).collect();
    format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /SourceSans3-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc} 0 R /CIDToGIDMap /Identity /DW 1000 /W [{}] >>",
        w.join(" ")
    )
}

/// [`cid_font`] with vertical metrics (/W2: each glyph's position vector half its width across,
/// 880 up) and no /W (every width the default, an em).
fn cid_font_w2(desc: usize) -> String {
    let face = sans();
    let w2: Vec<String> = cid_chars().map(|c| format!("{} [-1000 {} 880]", face.glyph_for(c), width(c) / 2.0)).collect();
    format!(
        "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /SourceSans3-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc} 0 R /CIDToGIDMap /Identity /DW 1000 /DW2 [880 -1000] /W2 [{}] >>",
        w2.join(" ")
    )
}

/// A Type 3 font (object `first`, its glyph procedures the two after it) whose glyph space is
/// 1/`upm` of text space (FontMatrix [1/upm 0 0 1/upm 0 0]): `a` is half an em wide and draws a box
/// 0.4 em wide, `b` an em wide with a box of 0.9 em; both boxes are 0.7 em tall on the baseline.
fn type3(first: usize, upm: f64) -> Vec<String> {
    let s = 1.0 / upm;
    let (h, w) = (upm * 0.5, upm);
    let a = stream("", &format!("{h} 0 d0 0 0 {} {} re f", h * 0.8, upm * 0.7));
    let b = stream("", &format!("{w} 0 d0 0 0 {} {} re f", w * 0.9, upm * 0.7));
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 {w} {w}] /FontMatrix [{s} 0 0 {s} 0 0] /CharProcs << /a {} 0 R /b {} 0 R >> /Encoding << /Type /Encoding /Differences [97 /a /b] >> /FirstChar 97 /LastChar 98 /Widths [{h} {w}] /Resources << >> >>",
        first + 1,
        first + 2
    );
    vec![font, a, b]
}

/// A Type 3 font with a ToUnicode CMap. Its `c` is half an em wide and strokes a slanted line with the
/// pen of the page. Its `d` strokes an `A` of `/F1` ([`page`]) with that pen, in a space twice as wide as
/// high.
pub(super) fn type3_with_to_unicode(first: usize, upm: f64) -> Vec<String> {
    let s = 1.0 / upm;
    let (h, w) = (upm * 0.5, upm);
    let a = stream("", &format!("{h} 0 0 0 {h} {upm} d1 0 0 {} {} re f", h * 0.8, upm * 0.7));
    let b = stream("", &format!("{w} 0 0 0 {w} {upm} d1 0 0 {} {} re f", w * 0.9, upm * 0.7));
    let c = stream("", &format!("{h} 0 0 0 {h} {upm} d1 0 0 m {} {} l S", h * 0.8, upm * 0.7));
    let d = stream("", &format!("{w} 0 0 0 {w} {upm} d1 2 0 0 1 0 0 cm BT /F1 {} Tf 1 Tr (A) Tj ET", upm * 0.7));
    let to_u = stream(
        "",
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap \
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /T3-UCS def /CMapType 2 def \
         1 begincodespacerange <00> <FF> endcodespacerange 4 beginbfchar\n<61> <0061>\n<62> <0062>\n<63> <0063>\n<64> <0064>\n\
         endbfchar endcmap CMapName currentdict /CMap defineresource pop end end",
    );
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 {w} {w}] /FontMatrix [{s} 0 0 {s} 0 0] \
         /CharProcs << /a {} 0 R /b {} 0 R /c {} 0 R /d {} 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a /b /c /d] >> /FirstChar 97 /LastChar 100 /Widths [{h} {w} {h} {w}] \
         /ToUnicode {} 0 R /Resources << /Font << /F1 {} 0 R >> >> >>",
        first + 1,
        first + 2,
        first + 3,
        first + 4,
        first + 5,
        first_extra(1) + 2
    );
    vec![font, a, b, c, d, to_u]
}

/// A 300 × 200 pt page drawing `content`, plus `entries` in the page dictionary, with fonts:
/// - `/F1`: Source Sans 3, embedded, a simple TrueType font;
/// - `/F4`: Source Sans 3 as a Type 0 font, Identity-H (two-byte glyph ids, see [`gids`]);
/// - `/F5`: the same, Identity-V (vertical writing);
/// - `/F6`: the same with vertical metrics (/W2) and no widths (/W), Identity-V;
/// - `/T3`, `/T30`: Type 3 fonts of 1000 and of 100 units an em;
/// - `/HV`: Helvetica, not embedded;
///
/// and the graphics state `/M`, which sets the blend mode Multiply.
fn page(content: &str, entries: &str) -> Vec<u8> {
    sized_page(300.0, 200.0, content, entries)
}

/// [`page`], `w` × `h` pt.
fn sized_page(w: f64, h: f64, content: &str, entries: &str) -> Vec<u8> {
    let n = first_extra(1);
    let type0 = |enc: &str, cid: usize| {
        format!(
            "<< /Type /Font /Subtype /Type0 /BaseFont /SourceSans3-Regular /Encoding /{enc} /DescendantFonts [{cid} 0 R] /ToUnicode {} 0 R >>",
            n + 4
        )
    };
    let mut objs = vec![
        font_file(),                // n
        descriptor(n),              // n + 1
        simple(n + 1),              // n + 2: F1
        cid_font(n + 1),            // n + 3
        to_unicode(),               // n + 4
        type0("Identity-H", n + 3), // n + 5: F4
        type0("Identity-V", n + 3), // n + 6: F5
        cid_font_w2(n + 1),         // n + 7
        type0("Identity-V", n + 7), // n + 8: F6
    ];
    let t3 = n + objs.len();
    objs.extend(type3(t3, 1000.0));
    objs.extend(type3(t3 + 3, 100.0));
    let t3u = t3 + 6;
    objs.extend(type3_with_to_unicode(t3u, 1000.0));
    let t30u = n + objs.len();
    objs.extend(type3_with_to_unicode(t30u, 100.0));
    let refs: Vec<&str> = objs.iter().map(String::as_str).collect();
    let resources = format!(
        "/Font << /F1 {} 0 R /F4 {} 0 R /F5 {} 0 R /F6 {} 0 R /T3 {t3} 0 R /T30 {} 0 R /T3U {t3u} 0 R /T30U {t30u} 0 R /HV << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >> >> /ExtGState << /M << /BM /Multiply >> >>",
        n + 2,
        n + 5,
        n + 6,
        n + 8,
        t3 + 3
    );
    pdf_with(&[PdfPage { resources, entries: entries.into(), ..PdfPage::new(w, h, content) }], &refs, None)
}

fn open_as(bytes: &[u8], text_as: TextAs) -> Document {
    import_with_report(bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document
}

fn texts(d: &Document) -> Vec<TextObject> {
    let mut v = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            v.push((**t).clone());
        }
    });
    v
}

fn plain(d: &Document) -> Vec<String> {
    texts(d).iter().map(TextObject::plain_text).collect()
}

/// The largest difference between two boxes' edges.
fn off(a: Rect, b: Rect) -> f64 {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()))
}

/// The bounds of each contour of `bp` (each subpath).
fn contours_of(bp: &BezPath, out: &mut Vec<Rect>) {
    let mut cur = BezPath::new();
    for el in bp.elements() {
        if matches!(el, PathEl::MoveTo(_)) && cur.elements().len() > 1 {
            out.push(std::mem::take(&mut cur).bounding_box());
        }
        if matches!(el, PathEl::MoveTo(_)) {
            cur = BezPath::new();
        }
        cur.push(*el);
    }
    if cur.elements().len() > 1 {
        out.push(cur.bounding_box());
    }
}

/// The contours `d` draws: its paths' and its type's glyphs', in document space.
fn contours(d: &Document) -> Vec<Rect> {
    let mut out = vec![];
    d.walk(|n| match &n.kind {
        NodeKind::Path { path, .. } => contours_of(&path.to_bezpath(), &mut out),
        NodeKind::Text(t) => {
            for g in vectorcraft_text::layout(FontDb::global(), t).glyphs {
                contours_of(&(t.xf * g.outline), &mut out);
            }
        }
        _ => {}
    });
    out
}

/// How far (points) the glyphs of the type `bytes` opens as are from where the file draws them:
/// the furthest any contour the file draws is from the nearest one the type draws, or the other
/// way round.
fn displacement(bytes: &[u8]) -> f64 {
    let drawn = contours(&open_as(bytes, TextAs::Outlines));
    let typed = contours(&open_as(bytes, TextAs::Text));
    assert!(!drawn.is_empty() && !typed.is_empty(), "the file draws glyphs");
    let worst = |a: &[Rect], b: &[Rect]| a.iter().map(|r| b.iter().map(|s| off(*r, *s)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max);
    worst(&drawn, &typed).max(worst(&typed, &drawn))
}

/// The type `content` opens as lands where the file draws it, as `want` (its objects' text).
#[track_caller]
fn lands(content: &str, entries: &str, want: &[&str]) {
    let bytes = page(content, entries);
    assert_eq!(plain(&open_as(&bytes, TextAs::Text)), want, "{content}");
    let d = displacement(&bytes);
    assert!(d < 0.02, "{content}: glyphs {d:.3} pt from where the file draws them");
}

/// Three lines wrapped in a frame (each wrapped line ends in a space).
const PARAGRAPH: &str = "(The quick brown fox ) Tj T* (jumps over the lazy ) Tj T* (dog and runs away.) Tj";
const PARAGRAPH_TEXT: &str = "The quick brown fox jumps over the lazy dog and runs away.";

/// The text-positioning operators and the text matrix under any CTM: lines start where the file
/// starts them, the glyphs of each where it draws them.
#[test]
fn text_positioning_and_the_ctm_put_type_where_the_file_draws_it() {
    let lines = ["Line one\nLine two\nLine three"];
    for (content, entries, want) in [
        ("BT /F1 24 Tf 20 50 Td (Hello World) Tj ET", "", &["Hello World"][..]),
        ("BT /F1 1 Tf 24 0 0 24 20 50 Tm (Hello World) Tj ET", "", &["Hello World"]),
        ("q 2 0 0 2 10 10 cm BT /F1 12 Tf 10 20 Td (Hello World) Tj ET Q", "", &["Hello World"]),
        // A y-down CTM with a text matrix that turns the type upright again.
        ("q 1 0 0 -1 0 200 cm BT /F1 12 Tf 1 0 0 -1 20 50 Tm (Hello World) Tj ET Q", "", &["Hello World"]),
        ("BT /F1 12 Tf 14 TL 20 150 Td (Line one) Tj T* (Line two) Tj T* (Line three) Tj ET", "", &lines),
        ("BT /F1 12 Tf 20 150 Td (Line one) Tj 0 -16 TD (Line two) Tj T* (Line three) Tj ET", "", &lines),
        // ' moves to the next line; " also sets word and character spacing.
        ("BT /F1 12 Tf 14 TL 20 150 Td (Line one) Tj (Line two) ' 2 1 (Line three) \" ET", "", &lines),
        ("BT /F1 18 Tf 0.866 0.5 -0.5 0.866 40 40 Tm (Turned line) Tj ET", "", &["Turned line"]),
        ("BT /F1 1 Tf 30 0 0 15 20 50 Tm (Squashed) Tj ET", "", &["Squashed"]),
        ("q 1 0 0 0.5 0 0 cm BT /F1 20 Tf 20 100 Td (Squashed) Tj ET Q", "", &["Squashed"]),
        ("BT /F1 24 Tf 60 80 Td (Cropped) Tj ET", "/CropBox [40 30 260 180]", &["Cropped"]),
        ("BT /F1 24 Tf 20 50 Td (Turned page) Tj ET", "/Rotate 90", &["Turned page"]),
    ] {
        lands(content, entries, want);
    }
}

/// Horizontal scaling, character and word spacing, and `TJ`'s adjustments: each glyph keeps the
/// place the file gave it (they used to be evened out over the line, and laid out with the font's
/// kerning where the file had none, so the glyphs between the ends slid).
#[test]
fn spacing_and_scaling_keep_each_glyph_where_the_file_put_it() {
    for (content, want) in [
        ("BT /F1 20 Tf 50 Tz 20 50 Td (Narrow type) Tj ET", "Narrow type"),
        ("BT /F1 20 Tf 150 Tz 20 50 Td (Wide type) Tj ET", "Wide type"),
        ("BT /F1 16 Tf 2 Tc 20 50 Td (Spaced out) Tj ET", "Spaced out"),
        ("BT /F1 16 Tf -0.8 Tc 20 50 Td (Tight type here) Tj ET", "Tight type here"),
        ("BT /F1 16 Tf 6 Tw 20 50 Td (Word space here) Tj ET", "Word space here"),
        ("BT /F1 16 Tf 1.5 Tc 80 Tz 20 50 Td (Spaced and narrow) Tj ET", "Spaced and narrow"),
        ("BT /F1 16 Tf 20 50 Td [(A) 120 (V) -80 (A) 300 (Tower)] TJ ET", "AVATower"),
        ("BT /F1 16 Tf 20 50 Td (AVATAR WAVE) Tj ET", "AVATAR WAVE"),
    ] {
        lands(content, "", &[want]);
    }
    // Two-byte codes of a Type 0 font alike (word spacing applies only to single-byte code 32,
    // ISO 32000-1 §9.3.3: none here).
    for content in ["BT /F4 24 Tf 70 Tz 3 Ts 20 50 Td <> Tj ET", "BT /F4 24 Tf 9 Tw 2 Tc 20 50 Td <> Tj ET"] {
        lands(&content.replace("<>", &gids("Hello World")), "", &["Hello World"]);
    }
}

/// Character spacing in horizontally scaled type: a PDF scales `Tc` by its horizontal scaling
/// (ISO 32000-1 §9.4.4), as layout scales tracking by the Horizontal Scale
/// (`vectorcraft_text::spacing_scale`), so the type's tracking is the file's `Tc` in thousandths of
/// its size: 1.5 pt at 16 pt is 93.75, set 80% wide.
#[test]
fn character_spacing_in_horizontally_scaled_type_is_the_files_tc() {
    let bytes = page("BT /F1 16 Tf 1.5 Tc 80 Tz 20 50 Td (Spaced and narrow) Tj ET", "");
    let t = texts(&open_as(&bytes, TextAs::Text));
    assert_eq!(t.len(), 1);
    assert!(t[0].runs.iter().all(|r| (r.style.h_scale - 80.0).abs() < 1e-6), "{:?}", t[0].runs);
    let tracking: Vec<f64> = t[0].runs.iter().map(|r| r.style.tracking).collect();
    assert!(!tracking.is_empty() && tracking.iter().all(|v| (v - 93.75).abs() < 0.5), "{tracking:?}");
    assert!(displacement(&bytes) < 0.02);
}

/// Word spacing stays on the spaces, as tracking of their own; evenly spaced letters keep one
/// tracking value for the line, and a file that didn't kern opens with kerning off.
#[test]
fn word_spacing_is_tracking_on_the_spaces_and_unkerned_type_opens_unkerned() {
    let d = open_as(&page("BT /F1 16 Tf 6 Tw 20 50 Td (Word space here) Tj ET", ""), TextAs::Text);
    let t = texts(&d);
    let letters: Vec<f64> = t[0].runs.iter().filter(|r| r.text != " ").map(|r| r.style.tracking).collect();
    let spaces: Vec<f64> = t[0].runs.iter().filter(|r| r.text == " ").map(|r| r.style.tracking).collect();
    assert_eq!(spaces.len(), 2, "{:?}", t[0].runs);
    for s in &spaces {
        assert!((s - 375.0).abs() < 0.5, "6 pt at 16 pt is 375/1000 em: {spaces:?}");
    }
    assert!(letters.iter().all(|l| l.abs() < 0.5), "the letters as the font spaces them: {letters:?}");
    // "AV", "VA", "WA" kern in Source Sans 3; this file set them on their widths alone.
    let d = open_as(&page("BT /F1 16 Tf 20 50 Td (AVATAR WAVE) Tj ET", ""), TextAs::Text);
    let t = texts(&d);
    assert_eq!(t[0].runs.len(), 1, "{:?}", t[0].runs);
    assert_eq!(t[0].runs[0].style.kerning, Some(0.0), "kerning off, as the file set it");
    assert!(t[0].runs[0].style.tracking.abs() < 0.5);
}

/// Type the font's kerning spaced (as editors write it) keeps the font's kerning.
#[test]
fn kerned_type_keeps_the_fonts_kerning() {
    let bytes = crate::tests_live_text::text_pdf(&[(20.0, 50.0, 24.0, "AVATAR WAVE")], false);
    let d = open_as(&bytes, TextAs::Text);
    let t = texts(&d);
    assert_eq!(t.len(), 1);
    assert!(t[0].runs.iter().all(|r| r.style.kerning.is_none()), "{:?}", t[0].runs);
    assert!(displacement(&bytes) < 0.02);
}

/// Text rise (`Ts`): a superscript or subscript stays in its line as baseline shift (it used to be
/// pulled onto the baseline within 0.15 em of it, or split off as an object of its own), and a line
/// that starts raised keeps the baseline of the rest of its text.
#[test]
fn raised_and_lowered_characters_stay_in_their_line_shifted_off_its_baseline() {
    for (content, want) in [
        ("BT /F1 12 Tf 20 50 Td 5 Ts (Raised line) Tj ET", "Raised line"),
        ("BT /F1 12 Tf 20 50 Td (E = mc) Tj 5 Ts (2) Tj 0 Ts ( here) Tj ET", "E = mc2 here"),
        ("BT /F1 12 Tf 20 50 Td (H) Tj -3 Ts (2) Tj 0 Ts (O water) Tj ET", "H2O water"),
        ("BT /F1 12 Tf 20 50 Td (H) Tj 1.5 Ts (2) Tj 0 Ts (O water) Tj ET", "H2O water"),
        ("BT /F1 12 Tf 20 50 Td (CO) Tj -1.2 Ts /F1 8 Tf (2) Tj 0 Ts /F1 12 Tf ( gas) Tj ET", "CO2 gas"),
        ("BT /F1 12 Tf 20 50 Td 1.5 Ts (1) Tj 0 Ts (Footnote text) Tj ET", "1Footnote text"),
    ] {
        lands(content, "", &[want]);
    }
    // Under a sheared text matrix (slanted type) text rise moves a glyph along the slant, as the
    // type's slant draws its baseline shift: the shifted glyphs land where the file draws them.
    for (content, want) in [
        ("BT /F1 12 Tf 1 0 0.2 1 20 50 Tm (E = mc) Tj 5 Ts (2) Tj ET", "E = mc2"),
        ("BT /F1 12 Tf 1 0 0.2 1 20 50 Tm (E = mc) Tj 5 Ts (2) Tj 0 Ts ( here) Tj ET", "E = mc2 here"),
        ("BT /F1 12 Tf 1 0 -0.3 1 20 50 Tm (H) Tj -3 Ts (2) Tj 0 Ts (O water) Tj ET", "H2O water"),
        ("BT /F1 12 Tf 1 0 0.2 1 20 50 Tm 1.5 Ts (1) Tj 0 Ts (Footnote text) Tj ET", "1Footnote text"),
        ("BT /F1 12 Tf 1 0 0.2 1 20 50 Tm 4 Ts (Raised) Tj ET", "Raised"),
    ] {
        lands(content, "", &[want]);
    }
    let t = texts(&open_as(&page("BT /F1 12 Tf 20 50 Td 1.5 Ts (1) Tj 0 Ts (Footnote text) Tj ET", ""), TextAs::Text));
    let origin = t[0].xf * Point::ZERO;
    assert!((origin.y - 150.0).abs() < 1e-6, "on the text's baseline, not the mark's: {origin:?}");
    assert_eq!(t[0].runs[0].text, "1");
    assert!((t[0].runs[0].style.baseline_shift - 1.5).abs() < 1e-6, "{:?}", t[0].runs[0].style.baseline_shift);
    assert!(t[0].runs[1..].iter().all(|r| r.style.baseline_shift == 0.0));
}

/// Slanted type whose widths aren't the font's is spaced by its gaps and its length. A raised glyph is
/// drawn further along by the slant, which is no part of either: the type is spaced as without the rise.
#[test]
fn text_rise_on_slanted_type_is_no_part_of_the_gap_before_it() {
    let tracking = |rise: &str| {
        let content = format!("BT /F1 28 Tf 1 0 0.6 1 10 25 Tm [(A) -250] TJ {rise} Ts (A) Tj ET");
        let bytes = crate::tests::reader_compat::text_pdf_with("/ca 1 /CA 1", &content);
        let t = texts(&open_as(&bytes, TextAs::Text));
        assert_eq!(t.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["A A"], "{rise}");
        t[0].runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.tracking)).collect::<Vec<_>>()
    };
    let level = tracking("0");
    assert_eq!(level.len(), 3);
    // The gap is a quarter em, which is less than Inter's space.
    assert!((level[1] + 31.0).abs() <= 1.0, "{level:?}");
    for rise in ["4", "-4"] {
        let shifted = tracking(rise);
        assert_eq!(shifted.len(), level.len(), "{rise}");
        assert!(shifted.iter().zip(&level).all(|(a, b)| (a - b).abs() <= 1.0), "{rise}: {shifted:?}, not {level:?}");
    }
}

/// Lines wrapped in a frame (area type, as an editor writes it: each line placed with `T*` or `Td`)
/// come back as one area type object whose glyphs are where the lines' were: aligned left, or
/// justified with word spacing (`Tw`) on each wrapped line.
#[test]
fn text_boxes_open_where_their_lines_were() {
    for content in [
        format!("BT /F1 12 Tf 14 TL 20 150 Td {PARAGRAPH} ET"),
        format!("BT /F1 12 Tf 14 TL 4 Ts 80 Tz 20 150 Td {PARAGRAPH} ET"),
        format!("q 1.5 0 0 1.5 5 5 cm BT /F1 8 Tf 10 TL 10 90 Td {PARAGRAPH} ET Q"),
        format!("BT /F1 12 Tf 14 TL 0.866 0.5 -0.5 0.866 40 40 Tm {PARAGRAPH} ET"),
    ] {
        let t = texts(&open_as(&page(&content, ""), TextAs::Text));
        assert_eq!(t.len(), 1, "{content}: one text box");
        assert!(matches!(t[0].kind, TextKind::Area { .. }), "{content}");
        lands(&content, "", &[PARAGRAPH_TEXT]);
    }
    // Justified: every wrapped line spaced out to the frame's width with word spacing.
    let lines = ["The quick brown fox ", "jumps over the lazy ", "dog and runs away."];
    let (size, frame) = (12.0, 110.0);
    let mut content = format!("BT /F1 {size} Tf 20 170 Td ");
    for (i, l) in lines.iter().enumerate() {
        let natural = l.trim_end().chars().map(width).sum::<f64>() * size / 1000.0;
        let spaces = l.trim_end().matches(' ').count() as f64;
        let tw = if i + 1 < lines.len() { (frame - natural) / spaces } else { 0.0 };
        if i > 0 {
            content += "0 -14.4 Td ";
        }
        content += &format!("{tw:.4} Tw ({l}) Tj ");
    }
    content += "ET";
    let t = texts(&open_as(&page(&content, ""), TextAs::Text));
    assert_eq!(t.len(), 1, "one text box: {:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    assert_eq!(t[0].para.justify, vectorcraft_doc::Justify::JustifyLeft);
    lands(&content, "", &[PARAGRAPH_TEXT]);
}

/// Vertical writing (Identity-V): the file puts each glyph's origin half its width (/W) left of
/// the column (ISO 32000-1 §9.7.4.3); glyphs narrower than an em stay centred on it.
#[test]
fn vertical_glyphs_narrower_than_an_em_stay_on_their_column() {
    lands(&format!("BT /F5 24 Tf 150 180 Td {} Tj ET", gids("§±×")), "", &["§±×"]);
}

/// A number between the strings of `TJ` moves the next glyph down the column when it is positive, and up
/// when it is negative (ISO 32000-1 §9.4.3). The glyphs before and after it stay where they are, next to
/// the space that a wide gap reads as too.
#[test]
fn unevenly_spaced_glyphs_stay_in_their_places_down_the_column() {
    let [section, plus_minus, times] = ["§", "±", "×"].map(gids);
    for font in ["F5", "F6"] {
        for (shown, text) in [
            (format!("{section} 400 {plus_minus} -200 {times}"), "§±×"),
            (format!("{section} 200 {plus_minus} -200 {times}"), "§±×"),
            (format!("{section} {plus_minus} 950 {times}"), "§± ×"),
        ] {
            lands(&format!("BT /{font} 24 Tf 150 180 Td [{shown}] TJ ET"), "", &[text]);
        }
    }
}

/// A column with characters of several sizes opens as one type object without tracking. Each character is
/// where the file draws it: below the end of the one before it, and on the column's center line.
#[test]
fn a_column_of_several_sizes_is_one_object() {
    let rows: [&[(&str, f64)]; _] =
        [&[("§±", 20.0), ("×±", 10.0)], &[("§±", 10.0), ("×±", 20.0)], &[("§", 20.0), ("±", 10.0), ("×", 20.0)], &[("§", 10.0), ("±×", 24.0)]];
    for row in rows {
        let text: String = row.iter().map(|(text, _)| *text).collect();
        for font in ["F5", "F6"] {
            let shown: String = row.iter().map(|(text, size)| format!("/{font} {size} Tf {} Tj ", gids(text))).collect();
            let content = format!("BT 150 180 Td {shown}ET");
            lands(&content, "", &[text.as_str()]);
            let t = texts(&open_as(&page(&content, ""), TextAs::Text));
            let runs: Vec<_> = t[0].runs.iter().map(|run| (run.text.as_str(), run.style.size, run.style.tracking)).collect();
            let want: Vec<_> = row.iter().map(|&(text, size)| (text, size, 0.0)).collect();
            assert_eq!(runs, want, "{content}");
        }
    }
}

/// A character that the file sets beside the center line of a column stays there with a baseline shift, and
/// the others have none. Characters of two sizes that the file sets on one baseline have none either.
#[test]
fn a_character_beside_the_center_of_a_column_stays_there() {
    let [section, plus_minus, times, both] = ["§", "±", "×", "±×"].map(gids);
    let rows: [(String, &[(&str, f64)]); _] = [
        (format!("{section} Tj 3 -20 Td {plus_minus} Tj -3 -20 Td {times} Tj"), &[("§", 0.0), ("±", 3.0), ("×", 0.0)]),
        (format!("{section} Tj -3 -20 Td {plus_minus} Tj 0 -20 Td {times} Tj"), &[("§", 3.0), ("±×", 0.0)]),
        // The center of 10 point type is 3.8 points nearer to the baseline than that of 20 point type.
        (format!("{section} Tj /F5 10 Tf -3.8 -20 Td {both} Tj"), &[("§", 0.0), ("±×", 0.0)]),
    ];
    for (shown, want) in rows {
        let content = format!("BT /F5 20 Tf 150 180 Td {shown} ET");
        lands(&content, "", &["§±×"]);
        let t = texts(&open_as(&page(&content, ""), TextAs::Text));
        let shifts: Vec<_> = t[0].runs.iter().map(|run| (run.text.as_str(), run.style.baseline_shift)).collect();
        assert_eq!(shifts, want, "{content}");
    }
}

/// A gap between two characters of a column reads as a space when almost an em of the smaller one is left
/// out, whichever of them comes first.
#[test]
fn a_gap_between_two_sizes_in_a_column_reads_as_a_space_of_the_smaller_one() {
    for (first, then) in [(20.0, 10.0), (10.0, 20.0)] {
        for (gap, text) in [(9.5, "§ ±"), (5.0, "§±")] {
            let [section, plus_minus] = ["§", "±"].map(gids);
            let down = first + gap;
            lands(&format!("BT /F5 {first} Tf 150 180 Td {section} Tj /F5 {then} Tf 0 -{down} Td {plus_minus} Tj ET"), "", &[text]);
        }
    }
}

/// Type 3 glyphs (drawn by their procedures, kept as outlines) are scaled by the font's matrix:
/// the same boxes at 1000 and at 100 units an em.
#[test]
fn type3_glyphs_follow_the_font_matrix() {
    for font in ["T3", "T30"] {
        let d = open_as(&page(&format!("BT /{font} 20 Tf 20 50 Td (ab) Tj ET"), ""), TextAs::Text);
        assert!(texts(&d).is_empty(), "Type 3 text without ToUnicode keeps its outlines");
        let mut groups = 0;
        d.walk(|n| {
            if let NodeKind::Group { .. } = &n.kind
                && n.name.as_deref() == Some("<g>")
            {
                groups += 1;
            }
        });
        assert_eq!(groups, 1, "{font}: Type 3 text run must be preserved inside named group <g>");
        let mut boxes = contours(&d);
        boxes.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        // `a` at x 20 (0.4 em = 8 pt wide), `b` after its half-em advance; 0.7 em = 14 pt tall,
        // standing on the baseline at y 150 (200 - 50).
        let want = [Rect::new(20.0, 136.0, 28.0, 150.0), Rect::new(30.0, 136.0, 48.0, 150.0)];
        assert_eq!(boxes.len(), 2, "{font}: {boxes:?}");
        for (b, w) in boxes.iter().zip(want) {
            assert!(off(*b, w) < 1e-3, "{font}: {b:?} vs {w:?}");
        }
    }
}

/// Type 3 fonts with ToUnicode import as live text in Text mode, and as named groups <g> in Paths mode.
/// Tests both 1000 UPM (/T3U) and 100 UPM (/T30U) to verify FontMatrix scaling.
#[test]
fn type3_font_with_to_unicode_imports_as_live_text() {
    for font in ["T3U", "T30U"] {
        let d_text = open_as(&page(&format!("BT /{font} 20 Tf 20 50 Td (ab) Tj ET"), ""), TextAs::Text);
        let t = texts(&d_text);
        assert_eq!(t.len(), 1, "{font}: Type 3 with ToUnicode should import as live text");
        assert_eq!(t[0].plain_text(), "ab");
        let run = &t[0].runs[0];
        assert!((run.style.size - 20.0).abs() < 1e-3, "{font}: font size should be 20 pt, got {}", run.style.size);

        let d_paths = open_as(&page(&format!("BT /{font} 20 Tf 20 50 Td (ab) Tj ET"), ""), TextAs::Outlines);
        assert!(texts(&d_paths).is_empty(), "In Outlines mode, Type 3 text should be outlines");
        let mut groups = 0;
        d_paths.walk(|n| {
            if let NodeKind::Group { .. } = &n.kind
                && n.name.as_deref() == Some("<g>")
            {
                groups += 1;
            }
        });
        assert_eq!(groups, 1, "In Paths mode, Type 3 text should be grouped in <g>");
    }
}

/// How the glyphs of [`type3_letters`] are drawn.
#[derive(Clone, Copy, Debug)]
enum Drawn {
    Path,
    /// In a glyph space whose y axis points down, which the font's matrix turns up again.
    YDown,
    /// By a form named in the font's own resources.
    Form,
    /// Stroked with a thick line, whose outer edge is the box.
    Stroked,
    /// Stroked with the thinnest line, which adds nothing to the box.
    Hairline,
    /// By stroked text in Source Sans 3, whose outer edge is as tall as the box.
    StrokedText,
    /// At codes past 64 letters and digits of the font's encoding that have no glyph.
    HighCodes,
    /// As a 64 × 64 bitmap, blank around the letter.
    Bitmap,
    /// With a margin of half an em all around, as a blurred shadow has.
    Halo,
    /// Hung from the baseline, as TeX's extension font draws its radicals.
    Hung,
}

/// A 300 × 200 pt page drawing `content` with `/T`, a Type 3 font with a ToUnicode map whose `a` and
/// `b` are filled boxes as large as Source Sans 3's letters and as far apart, in a glyph space of
/// `units` an em that `scale` takes to text space.
fn type3_letters(drawn: Drawn, scale: f64, units: f64, content: &str) -> Vec<u8> {
    let face = sans();
    let n = first_extra(1);
    let k = units / face.units_per_em();
    let glyph = |c: char| {
        let b = FontDb::global().outline(&face, face.glyph_for(c)).bounding_box();
        // Source Sans 3's outlines are y-down.
        let (x0, y0, x1, y1) = (b.x0 * k, -b.y1 * k, b.x1 * k, -b.y0 * k);
        let up = format!("{x0} {y0} {} {} re f", x1 - x0, y1 - y0);
        let art = match drawn {
            Drawn::Path | Drawn::HighCodes => up.clone(),
            Drawn::Stroked => {
                let w = units * 0.1;
                format!("{w} w {} {} {} {} re S", x0 + w / 2.0, y0 + w / 2.0, x1 - x0 - w, y1 - y0 - w)
            }
            Drawn::StrokedText => {
                // The letter is as much smaller as its stroke is wide.
                let w = units * 0.1;
                let size = units * (y1 - y0 - w) / (y1 - y0);
                format!("BT /S {size} Tf 1 Tr 1 j {w} w 0 {} Td ({c}) Tj ET", y0 + w / 2.0 - y0 * size / units)
            }
            Drawn::Hairline => format!("0 w {x0} {y0} {} {} re S", x1 - x0, y1 - y0),
            Drawn::YDown => format!("{x0} {} {} {} re f", -y1, x1 - x0, y1 - y0),
            Drawn::Form => format!("/{c} Do"),
            Drawn::Hung => format!("{x0} {} {} {} re f", y0 - y1, x1 - x0, y1 - y0),
            Drawn::Halo => format!("{} {} {} {} re f", x0 - units * 0.5, y0 - units * 0.5, x1 - x0 + units, y1 - y0 + units),
            Drawn::Bitmap => {
                // Its top row is 48 units above the baseline; a 0 paints.
                let mut data = String::new();
                for row in 0..64 {
                    let y = 47.5 - f64::from(row);
                    let paints = |x: u32| (y0..y1).contains(&y) && (x0..x1).contains(&(f64::from(x) + 0.5));
                    let bits = (0..64).fold(0u64, |bits, x| bits << 1 | u64::from(!paints(x)));
                    data += &format!("{bits:016X}");
                }
                format!("q 64 0 0 64 0 -16 cm BI /W 64 /H 64 /IM true /BPC 1 /F /AHx ID {data}> EI Q")
            }
        };
        let w = width(c) * units / 1000.0;
        (
            w,
            stream("", &format!("{w} 0 0 0 {w} {units} d1 {art}")),
            stream(&format!("/Type /XObject /Subtype /Form /BBox [0 {} {units} {units}]", -units), &up),
        )
    };
    let ((aw, a, a_form), (bw, b, b_form)) = (glyph('a'), glyph('b'));
    let map = stream(
        "",
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /T def /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 2 beginbfchar <61> <0061> <62> <0062> endbfchar endcmap end end",
    );
    let y = if matches!(drawn, Drawn::YDown) { -scale } else { scale };
    // The codes of the glyphs, their names there, and the encoding that names them.
    let (first, names, encoding) = match drawn {
        Drawn::HighCodes => (0xE0, ["agrave", "aacute"], "/WinAnsiEncoding"),
        _ => (0x61, ["a", "b"], "<< /Type /Encoding /Differences [97 /a /b] >>"),
    };
    let codes = |text: &str| text.replace("<61>", &format!("<{first:02X}>")).replace("<62>", &format!("<{:02X}>", first + 1));
    let map = codes(&map);
    let content = if first == 0x61 { content.to_string() } else { content.replace("(abab)", "<E0E1E0E1>") };
    let font = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 {} {units} {units}] /FontMatrix [{scale} 0 0 {y} 0 0] /CharProcs << /{} {} 0 R /{} {} 0 R >> /Encoding {encoding} /FirstChar {first} /LastChar {} /Widths [{aw} {bw}] /ToUnicode {} 0 R /Resources << /XObject << /a {} 0 R /b {} 0 R >> /Font << /S {} 0 R >> >> >>",
        -units,
        names[0],
        n + 1,
        names[1],
        n + 2,
        first + 1,
        n + 3,
        n + 4,
        n + 5,
        n + 8
    );
    let page = PdfPage { resources: format!("/Font << /T {n} 0 R >>"), ..PdfPage::new(300.0, 200.0, &content) };
    pdf_with(&[page], &[&font, &a, &b, &map, &a_form, &b_form, &font_file(), &descriptor(n + 6), &simple(n + 7)], None)
}

/// Type in a Type 3 font is as large as the font draws its letters, whatever the units of its glyph
/// space (#14326): the same letters as in Source Sans 3 at 20 pt open as they do.
#[test]
fn type3_type_is_as_large_as_its_font_draws_it() {
    // One size for the em and the text space unit, and glyph spaces that need 200 and 2 pt for it.
    let fonts = [
        (Drawn::Path, 0.001, 1000.0),
        (Drawn::Bitmap, 0.025, 40.0),
        (Drawn::Path, 0.01, 10.0),
        (Drawn::Path, 0.0001, 1000.0),
        (Drawn::Path, 1.0, 10.0),
        (Drawn::Path, 0.01, 1000.0),
        (Drawn::YDown, 0.01, 10.0),
        (Drawn::Form, 0.01, 10.0),
        (Drawn::Stroked, 0.01, 10.0),
        (Drawn::StrokedText, 0.01, 10.0),
        (Drawn::Hairline, 0.01, 10.0),
        (Drawn::HighCodes, 0.01, 10.0),
        (Drawn::Bitmap, 0.0025, 40.0),
    ];
    for content in [
        "BT /FONT SIZE Tf 20 50 Td (abab) Tj ET",
        "BT /FONT 1 Tf SIZE 0 0 SIZE 20 50 Tm (abab) Tj ET",
        "BT /FONT SIZE Tf 50 Tz 5 Ts 20 50 Td (abab) Tj ET",
        "q 0.5 0 0 0.5 0 0 cm BT /FONT SIZE Tf 0.866 0.5 -0.5 0.866 40 40 Tm (abab) Tj ET Q",
    ] {
        let shown = |font: &str, size: f64| content.replace("FONT", font).replace("SIZE", &size.to_string());
        let ink = |d: &Document| contours(d).into_iter().reduce(|a, b| a.union(b)).expect("the type draws letters");
        let reference = open_as(&page(&shown("F1", 20.0), ""), TextAs::Text);
        let want = texts(&reference)[0].runs[0].style.size;
        for (drawn, scale, units) in fonts {
            let d = open_as(&type3_letters(drawn, scale, units, &shown("T", 20.0 / (scale * units))), TextAs::Text);
            let case = format!("{content}: {drawn:?}, {units} units an em at {scale}");
            assert_eq!(plain(&d), ["abab"], "{case}");
            let size = texts(&d)[0].runs[0].style.size;
            // A bitmap's edges are up to a pixel, 1/40 em, off.
            let near = if matches!(drawn, Drawn::Bitmap) { want * 0.05 } else { want * 1e-3 };
            assert!((size - want).abs() < near, "{case}: {size} pt, not {want}");
            assert!(off(ink(&d), ink(&reference)) < near + 0.02, "{case}: {:?}, not {:?}", ink(&d), ink(&reference));
            if (scale * units - 1.0).abs() < 1e-9 {
                assert!((size - want).abs() < 1e-6, "{case}: a font whose em is the text space unit keeps its size, not {size}");
            }
        }
    }
}

/// Type 3 glyphs drawn larger than their text's size on purpose keep it: letters with a blurred
/// shadow, which advance as the plain ones do, and brackets and radicals of a mathematical font.
#[test]
fn type3_shadows_and_tall_brackets_keep_the_size_of_their_text() {
    let content = "BT /T 20 Tf 20 50 Td (ab) Tj ET";
    let shadow = type3_letters(Drawn::Halo, 0.001, 1000.0, content);
    let radicals = type3_letters(Drawn::Hung, 0.003, 1000.0, content);
    let letters = type3_letters(Drawn::Path, 0.003, 1000.0, content);
    let brackets = String::from_utf8(letters.clone()).unwrap().replace("<0061>", "<0028>").replace("<0062>", "<0029>").into_bytes();
    let sizes = |bytes: &[u8]| texts(&open_as(bytes, TextAs::Text)).iter().map(|t| t.runs[0].style.size.round()).collect::<Vec<_>>();
    assert_eq!(sizes(&letters), [60.0], "letters three times as large");
    let text = String::from_utf8(letters.clone()).unwrap();
    let (from, to) = text
        .split_once("/Widths [")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(w, _)| (w, "0 ".repeat(w.len() / 2) + &" ".repeat(w.len() % 2)))
        .unwrap();
    let placed = text.replace(&format!("/Widths [{from}]"), &format!("/Widths [{to}]")).into_bytes();
    let placed = sizes(&placed);
    assert!(!placed.is_empty() && placed.iter().all(|s| *s == 60.0), "letters without advances: {placed:?}");
    assert_eq!(sizes(&shadow), [20.0], "a shadow");
    for (name, bytes) in [("brackets", &brackets), ("radicals", &radicals)] {
        let sizes = sizes(bytes);
        assert!(!sizes.is_empty() && sizes.iter().all(|s| *s == 20.0), "{name}: {sizes:?}");
    }
}

/// The ToUnicode map of a Type 3 font names the bracket that a glyph draws: a bracket at the left of a Hebrew
/// letter closes after it.
#[test]
fn type3_brackets_of_right_to_left_text_are_typed_as_they_read() {
    let mut bytes = page("BT /T3U 20 Tf 20 50 Td (ab) Tj ET", "");
    for (from, to) in [(b"<61> <0061>", b"<61> <0028>"), (b"<62> <0062>", b"<62> <05D0>")] {
        let starts: Vec<usize> = bytes.windows(from.len()).enumerate().filter(|(_, w)| w == from).map(|(at, _)| at).collect();
        assert!(!starts.is_empty(), "the map is in the file as text");
        for at in starts {
            bytes[at..at + to.len()].copy_from_slice(to);
        }
    }
    let t = texts(&open_as(&bytes, TextAs::Text));
    assert_eq!(t.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["א)"]);
}

/// Invisible Type 3 text (mode 3) with ToUnicode imports as searchable text.
#[test]
fn type3_invisible_with_to_unicode_imports_as_searchable_text() {
    let d = open_as(&page("BT /T3U 20 Tf 3 Tr 20 50 Td (ab) Tj ET", ""), TextAs::Text);
    let t = texts(&d);
    assert_eq!(t.len(), 1, "Invisible Type 3 text with ToUnicode imports as searchable text");
    assert_eq!(t[0].plain_text(), "ab");
    for r in &t[0].runs {
        assert!(r.style.fill.is_none(), "Invisible text has no fill: {:?}", r.style.fill);
        assert!(!r.style.has_stroke(), "Invisible text has no stroke");
    }
}

/// Type 3 text with ActualText replacement honors authored text or suppression.
#[test]
fn type3_with_actual_text() {
    // Authored replacement "XYZ" over Type 3 glyphs (ab)
    let d = open_as(&page("/Span << /ActualText (XYZ) >> BDC BT /T3U 20 Tf 20 50 Td (ab) Tj ET EMC", ""), TextAs::Text);
    let t = texts(&d);
    assert_eq!(t.len(), 1, "Type 3 with ActualText should import as live text");
    assert_eq!(t[0].plain_text(), "XYZ");

    // Two pieces of type on one baseline take a word each.
    let d = open_as(&page("/Span << /ActualText (XY Z) >> BDC BT /T3U 20 Tf 20 50 Td (a) Tj 150 0 Td (b) Tj ET EMC", ""), TextAs::Text);
    assert_eq!(plain(&d), ["XY ", "Z"]);

    // Empty ActualText suppresses mapped text while keeping both glyphs' artwork.
    let empty = page("/Span << /ActualText () >> BDC BT /T3U 20 Tf 20 50 Td (ab) Tj ET EMC", "");
    let d_empty = open_as(&empty, TextAs::Text);
    assert!(texts(&d_empty).is_empty(), "Empty ActualText should suppress text");
    let outline_contours = contours(&open_as(&empty, TextAs::Outlines));
    assert_eq!(outline_contours.len(), 2, "The fixture draws two glyph boxes");
    assert_eq!(contours(&d_empty), outline_contours, "Empty ActualText should keep both glyph drawings");
}

/// A glyph of a Type 3 font drawn again at its place in a span with replacement text comes in as its
/// art over the type, in its own color and blend mode, and the text stays once. One drawn just as
/// before adds nothing, unless another glyph was drawn over it in between or it draws lines, whose pen
/// may be another one.
#[test]
fn a_type3_letter_drawn_again_in_an_actual_text_span_comes_in_as_art() {
    use vectorcraft_color::{BlendMode, Color};
    let (red, blue) = (Some(Color::rgb(1.0, 0.0, 0.0)), Some(Color::rgb(0.0, 0.0, 1.0)));
    let (normal, multiply) = (BlendMode::Normal, BlendMode::Multiply);
    let at = "1 0 0 1 20 50 Tm";
    for (text, shows, want) in [
        ("XY", format!("(a) Tj 0 0 1 rg {at} (a) Tj"), vec![(normal, blue)]),
        ("XY", format!("(a) Tj /M gs {at} (a) Tj"), vec![(multiply, red)]),
        ("XY", format!("(a) Tj {at} (a) Tj {at} (a) Tj"), vec![]),
        ("XY", format!("(c) Tj 200 w {at} (c) Tj"), vec![(normal, red)]),
        ("XY", format!("(ab) Tj {at} (ab) Tj"), vec![]),
        ("XY", format!("(a) Tj {at} 0 0 1 rg (b) Tj {at} 1 0 0 rg (a) Tj"), vec![(normal, red)]),
        ("X Y", format!("(a) Tj 0 0 1 rg {at} (a) Tj (b) Tj"), vec![(normal, blue)]),
    ] {
        let content = format!("1 0 0 rg /Span << /ActualText ({text}) >> BDC BT /T3U 20 Tf {at} {shows} ET EMC");
        let d = open_as(&page(&content, ""), TextAs::Text);
        assert_eq!(plain(&d).concat(), text, "{content}");
        let (mut art, mut boxes) = (vec![], vec![]);
        d.walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                art.push((n.blend, n.appearance.items.first().and_then(|i| i.paint().color())));
                contours_of(&path.to_bezpath(), &mut boxes);
            }
        });
        assert_eq!(art, want, "{content}");
        // The box that `a` draws and the line of `c` crosses, 0.4 em by 0.7 em, where the glyph is drawn.
        assert_eq!(boxes.is_empty(), want.is_empty(), "{content}: {boxes:?}");
        for b in &boxes {
            let far = (b.x0 - 20.0).abs().max((b.width() - 8.0).abs()).max((b.height() - 14.0).abs());
            assert!(far < 0.01, "{content}: {boxes:?}");
        }
    }
}

/// A visible glyph of a Type 3 font after an invisible one of the span, in its font or another, stays on
/// the page: it takes the text, also after a change of blend mode, or comes in as its art where a path was drawn
/// after the invisible one, which has the text by then.
#[test]
fn a_type3_letter_after_an_invisible_one_in_an_actual_text_span_is_kept() {
    let at = "1 0 0 1 20 50 Tm";
    for font in ["/T3U", "/F1"] {
        // The path between the letters counts too.
        for (between, art) in [("", 0), ("/M gs", 0), ("ET 0 0 1 1 re f BT", 2)] {
            let shows = format!("{font} 20 Tf 3 Tr {at} (a) Tj {between} /T3U 20 Tf 0 Tr {at} (a) Tj");
            let content = format!("1 0 0 rg /Span << /ActualText (X) >> BDC BT {shows} ET EMC");
            let d = open_as(&page(&content, ""), TextAs::Text);
            assert_eq!(plain(&d), ["X"], "{content}");
            assert_eq!(!texts(&d)[0].first_style().fill.is_none(), art == 0, "{content}: the type is visible");
            let mut paths = 0;
            d.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
            assert_eq!(paths, art, "{content}");
        }
    }
}

/// A blended glyph of a Type 3 font drawn over itself in one text object of a span replaces it in the file,
/// which a warning tells that its art doesn't. There is none for an opaque one, or in two text objects.
#[test]
fn a_blended_type3_letter_over_itself_in_an_actual_text_span_is_told_with_a_warning() {
    let show = "/T3U 20 Tf 1 0 0 1 20 50 Tm";
    for (between, told) in [("/M gs", true), ("0 0 1 rg", false), ("/M gs ET BT", false)] {
        let content = format!("1 0 0 rg /Span << /ActualText (XY) >> BDC BT {show} (a) Tj {between} {show} (a) Tj ET EMC");
        let report = import_with_report(&page(&content, ""), &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
        let warnings = report.warnings.iter().filter(|w| *w == crate::import::SPAN_LETTERS_SHOW_BELOW).count();
        assert_eq!(warnings, usize::from(told), "{content}: {:?}", report.warnings);
    }
}

/// Type that a Type 3 glyph strokes in a stretched space comes in as the outline of its lines, a filled
/// path. The glyph drawn again with another pen of the page still counts as one that draws lines, so its
/// art comes in over the type.
#[test]
fn a_type3_letter_that_strokes_type_in_a_stretched_space_comes_in_again_with_another_pen() {
    let at = "1 0 0 1 20 50 Tm";
    let content = format!("1 0 0 rg /Span << /ActualText (XY) >> BDC BT /T3U 20 Tf {at} (d) Tj 200 w {at} (d) Tj ET EMC");
    let d = open_as(&page(&content, ""), TextAs::Text);
    assert_eq!(plain(&d).concat(), "XY");
    let mut art = vec![];
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. }) {
            art.push((is_glyph_line_outlines(n), n.appearance.stroke().is_some()));
        }
    });
    assert_eq!(art, [(true, false)], "the outline of the line round `A`, without a stroke");
}

/// Invisible Type 3 glyphs in a span whose ActualText is empty are no text: they are left out
/// with the invisible-text note, as invisible outline glyphs are, not typed with no characters.
#[test]
fn invisible_type3_in_empty_actual_text_is_left_out() {
    let open = |content: &str| import_with_report(&page(content, ""), &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    let r = open("/Span << /ActualText () >> BDC BT /T3U 20 Tf 3 Tr 20 50 Td (ab) Tj ET EMC");
    assert!(texts(&r.document).is_empty(), "{:?}", plain(&r.document));
    assert!(r.warnings.iter().any(|w| w == INVISIBLE_TEXT_NOTE), "{:?}", r.warnings);
    assert!(contours(&r.document).is_empty(), "invisible glyphs draw nothing");

    // A replacement that has text still makes the invisible glyphs searchable type.
    let r = open("/Span << /ActualText (XY) >> BDC BT /T3U 20 Tf 3 Tr 20 50 Td (ab) Tj ET EMC");
    assert_eq!(plain(&r.document), ["XY"]);
    assert!(!r.warnings.iter().any(|w| w == INVISIBLE_TEXT_NOTE), "{:?}", r.warnings);
}

/// A font that isn't embedded or installed is set in a stand-in: the line still starts where
/// the file starts it, on its baseline, and is as long as the file's.
#[test]
fn type_in_a_stand_in_font_still_starts_where_the_file_starts_it() {
    let t = texts(&open_as(&page("BT /HV 12 Tf 6 Tw 20 50 Td 5 Ts (Raised word line) Tj ET", ""), TextAs::Text));
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].plain_text(), "Raised word line");
    let origin = t[0].xf * Point::ZERO;
    assert!((origin.x - 20.0).abs() < 1e-6 && (origin.y - 145.0).abs() < 1e-6, "{origin:?}");
}

/// Type on a gentle arc: each glyph turned a little from the one before, the first few within a
/// hair of the first's direction. They sit on the curve; none is shifted off it as well (which
/// moved them off the curve by the shift twice over).
#[test]
fn type_on_a_gentle_arc_sits_on_its_curve_unshifted() {
    let text = "Gentle arc of type here";
    let (size, r) = (12.0, 450.0);
    let (cx, cy) = (150.0, -300.0);
    let mut phi = 100f64.to_radians();
    let mut content = format!("BT /F1 {size} Tf ");
    for c in text.chars() {
        let a = phi - std::f64::consts::FRAC_PI_2;
        let (x, y) = (cx + r * phi.cos(), cy + r * phi.sin());
        let esc = if c == ' ' { " ".to_string() } else { c.to_string() };
        content += &format!("{:.6} {:.6} {:.6} {:.6} {x:.4} {y:.4} Tm ({esc}) Tj ", a.cos(), a.sin(), -a.sin(), a.cos());
        phi -= width(c) * size / 1000.0 / r;
    }
    content += "ET";
    let t = texts(&open_as(&page(&content, ""), TextAs::Text));
    assert_eq!(t.len(), 1, "{:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    assert_eq!(t[0].plain_text(), text);
    assert!(matches!(t[0].kind, TextKind::OnPath { .. }), "type on a path");
    assert!(t[0].runs.iter().all(|r| r.style.baseline_shift == 0.0), "{:?}", t[0].runs);
    let d = displacement(&page(&content, ""));
    assert!(d < 0.05, "glyphs {d:.3} pt off the curve");
}

/// A line with as many raised characters as level ones keeps the baseline of its first glyph:
/// "m²" sits on the m's baseline, the 2 shifted up.
#[test]
fn a_tie_keeps_the_first_glyphs_baseline() {
    let content = "BT /F1 12 Tf 20 50 Td (m) Tj 5 Ts (2) Tj ET";
    lands(content, "", &["m2"]);
    let t = texts(&open_as(&page(content, ""), TextAs::Text));
    let origin = t[0].xf * Point::ZERO;
    assert!((origin.y - 150.0).abs() < 1e-6, "on the m's baseline: {origin:?}");
    assert_eq!(t[0].runs.len(), 2, "{:?}", t[0].runs);
    assert_eq!(t[0].runs[0].style.baseline_shift, 0.0);
    assert!((t[0].runs[1].style.baseline_shift - 5.0).abs() < 1e-6, "{:?}", t[0].runs[1].style);
}

/// The cells of a table's row whose baselines differ a little (a third of an em) stay objects of
/// their own: only a character that follows on from the one before is raised in its line.
#[test]
fn table_cells_a_little_apart_stay_apart() {
    for content in [
        "BT /F1 12 Tf 20 50 Td (Cell one) Tj 60 3.6 Td (Cell two) Tj ET",
        "BT /F1 12 Tf 20 50 Td (Cell one) Tj 60 -3.6 Td (Cell two) Tj ET",
        "BT /F1 12 Tf 20 50 Td (Cell one) Tj 3.6 Ts 60 0 Td (Cell two) Tj ET",
    ] {
        lands(content, "", &["Cell one", "Cell two"]);
    }
}

/// Vertical writing with the font's own vertical metrics (/W2): each glyph's position vector puts
/// the column's centre where the font says (ISO 32000-1 §9.7.4.3), not half the default width.
#[test]
fn vertical_type_takes_the_fonts_position_vectors() {
    lands(&format!("BT /F6 24 Tf 150 180 Td {} Tj ET", gids("§±×")), "", &["§±×"]);
}

/// A vertical font's metrics as the file gives them: /W2 first, then half the width from /W, then
/// half /DW; glyphs mapped back to their CIDs through a /CIDToGIDMap stream; a CFF font's glyphs
/// (whose charset maps them) take /DW's.
#[test]
fn vertical_font_metrics_are_read_from_w2_w_and_dw() {
    use craft::pdf::syntax::Pdf;
    use craft::pdf::syntax::object::{Dict, ObjectIdentifier};
    let n = first_extra(1);
    // CID → glyph: 10 → 5, 20 → 6, 30 → 7, 31 → 9, 40 → 8 (others 0).
    let mut map = [0u16; 41];
    for (cid, gid) in [(10, 5), (20, 6), (30, 7), (31, 9), (40, 8)] {
        map[cid] = gid;
    }
    let hex: String = map.iter().map(|g| format!("{g:04X}")).collect::<String>() + ">";
    let descendant = |subtype: &str, gid_map: &str| {
        format!(
            "<< /Type /Font /Subtype /{subtype} /BaseFont /Test /DW 900 /W [10 20 600 30 [400 500]] /W2 [10 [-1000 222 880] 40 41 -1000 333 880] {gid_map} >>"
        )
    };
    let type0 = |enc: &str, d: usize| format!("<< /Type /Font /Subtype /Type0 /BaseFont /Test /Encoding /{enc} /DescendantFonts [{d} 0 R] >>");
    let objs = [
        stream("/Filter /ASCIIHexDecode", &hex),                      // n
        descendant("CIDFontType2", &format!("/CIDToGIDMap {n} 0 R")), // n + 1
        type0("Identity-V", n + 1),                                   // n + 2
        descendant("CIDFontType2", ""),                               // n + 3
        type0("Identity-V", n + 3),                                   // n + 4
        descendant("CIDFontType0", ""),                               // n + 5
        type0("Identity-V", n + 5),                                   // n + 6
        type0("Identity-H", n + 3),                                   // n + 7
    ];
    let refs: Vec<&str> = objs.iter().map(String::as_str).collect();
    let bytes = pdf_with(&[PdfPage::new(100.0, 100.0, "")], &refs, None);
    let pdf = Pdf::new(Arc::new(bytes)).unwrap();
    let font = |k: usize| pdf.xref().get::<Dict<'_>>(ObjectIdentifier::new((n + k) as i32, 0)).unwrap();
    let mapped = crate::import_scan::vertical_metrics(&font(2), true).expect("vertical");
    for (gid, want) in [(5, 222.0), (6, 300.0), (7, 200.0), (9, 250.0), (8, 333.0), (100, 450.0)] {
        assert_eq!(mapped.centre(gid), want, "glyph {gid}");
    }
    // CIDToGIDMap /Identity: glyph ids are CIDs.
    let identity = crate::import_scan::vertical_metrics(&font(4), true).expect("vertical");
    for (gid, want) in [(10, 222.0), (15, 300.0), (31, 250.0), (41, 333.0), (42, 450.0)] {
        assert_eq!(identity.centre(gid), want, "glyph {gid}");
    }
    // A font the file doesn't carry, or a CFF one: its glyphs can't be told by CID.
    let stand_in = crate::import_scan::vertical_metrics(&font(4), false).expect("vertical");
    let cff = crate::import_scan::vertical_metrics(&font(6), true).expect("vertical");
    assert_eq!((stand_in.centre(10), cff.centre(10)), (450.0, 450.0));
    assert!(crate::import_scan::vertical_metrics(&font(7), true).is_none(), "horizontal");
}

/// Area type whose lines the file spaced a hair unevenly (`TJ` adjustments of a few thousandths
/// of an em) still comes back as one text box.
#[test]
fn text_boxes_with_a_hair_of_uneven_spacing_still_open_as_one() {
    let content =
        "BT /F1 12 Tf 14 TL 20 150 Td [(The qu) -4 (ick brown fox )] TJ T* [(jumps o) 5 (ver the) -3 ( lazy )] TJ T* (dog and runs away.) Tj ET";
    let t = texts(&open_as(&page(content, ""), TextAs::Text));
    assert_eq!(t.len(), 1, "one text box: {:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    assert!(matches!(t[0].kind, TextKind::Area { .. }));
    assert_eq!(t[0].plain_text(), PARAGRAPH_TEXT);
    assert!(displacement(&page(content, "")) < 0.1);
}

/// Word spacing the same on every line of a text box, its last line too, is the type's: it comes
/// back as one text box, aligned left, its spaces tracked apart.
#[test]
fn text_boxes_word_spaced_throughout_open_as_one() {
    let content = format!("BT /F1 12 Tf 14 TL 2 Tw 20 150 Td {PARAGRAPH} ET");
    let t = texts(&open_as(&page(&content, ""), TextAs::Text));
    assert_eq!(t.len(), 1, "one text box: {:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    assert!(matches!(t[0].kind, TextKind::Area { .. }));
    assert_eq!(t[0].para.justify, vectorcraft_doc::Justify::Left);
    let spaces: Vec<f64> = t[0].runs.iter().filter(|r| r.text.trim().is_empty()).map(|r| r.style.tracking).collect();
    assert!(!spaces.is_empty() && spaces.iter().all(|s| (s - 2.0 / 12.0 * 1000.0).abs() < 1.0), "{:?}", t[0].runs);
    lands(&content, "", &[PARAGRAPH_TEXT]);
}

/// A font the file names but doesn't carry, drawn with the installed one of that name, whose
/// advances (2048 units an em) its widths give only to the thousandth of an em: the spacing the
/// file set is measured from its widths, so letters a hair off the font's widths still take one
/// tracking value, not each character its own (a run each). Inter is built in, so this doesn't
/// depend on the fonts installed.
#[test]
fn widths_rounded_off_the_installed_fonts_advances_keep_one_tracking() {
    let inter = FontDb::global().find_postscript("Inter-Regular").expect("Inter is built in");
    let upm = inter.units_per_em();
    assert!(upm != 1000.0, "advances finer than the file's widths: {upm}");
    let widths: Vec<String> = (32u8..=126).map(|c| (inter.advance(inter.glyph_for(c as char)) * 1000.0 / upm).round().to_string()).collect();
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /Inter-Regular /FirstChar 32 /LastChar 126 /Widths [{}] /Encoding /WinAnsiEncoding >>",
        widths.join(" ")
    );
    let resources = format!("/Font << /IN {} 0 R >>", first_extra(1));
    let content = "BT /IN 12 Tf 20 50 Td [(Next) -1000 (line here)] TJ ET";
    let bytes = pdf_with(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content) }], &[&font], None);
    let t = texts(&open_as(&bytes, TextAs::Text));
    assert_eq!(t.len(), 1);
    let runs: Vec<&str> = t[0].runs.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(runs, ["Next", " ", "line here"], "{:?}", t[0].runs);
    assert!(t[0].runs[0].style.tracking.abs() < 0.5 && t[0].runs[2].style.tracking.abs() < 0.5, "{:?}", t[0].runs);
    assert!(t[0].runs[1].style.tracking > 500.0, "the em's gap on the space: {:?}", t[0].runs);
}

/// A long line whose file widths are each a little off the font's advances (0.8% wider or
/// narrower, within the 1% that still counts as the same font) opens with its glyphs where the
/// file draws them, in one run: the differences add up along the line (with only the spacing the
/// file set, none, the glyphs would end points away from the file's), so the line takes their
/// share after every character. A line the font kerns (laid out without its kerning, as the file
/// sets it) and one it doesn't (laid out as the type is). Source Sans 3 is embedded: what the file
/// draws and what the type draws are the same outlines, so their contours tell where each glyph is.
#[test]
fn a_long_line_of_widths_a_little_off_the_fonts_advances_lands_in_one_run() {
    let n = first_extra(1);
    let resources = format!("/Font << /F1 {} 0 R >>", n + 2);
    for scale in [1.008, 0.992] {
        let widths: Vec<String> = (32u8..=126).map(|c| (width(c as char) * scale).round().to_string()).collect();
        let font = format!(
            "<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /FirstChar 32 /LastChar 126 /Widths [{}] /FontDescriptor {} 0 R /Encoding /WinAnsiEncoding >>",
            widths.join(" "),
            n + 1
        );
        for line in [
            "Gather the quick brown fox over the lazy dogs while the waves roll in",
            "minimum minimum minimum minimum minimum minimum minimum minimum",
        ] {
            let content = format!("BT /F1 12 Tf 10 50 Td ({line}) Tj ET");
            let page = PdfPage { resources: resources.clone(), ..PdfPage::new(600.0, 200.0, &content) };
            let bytes = pdf_with(&[page], &[&font_file(), &descriptor(n), &font], None);
            let t = texts(&open_as(&bytes, TextAs::Text));
            assert_eq!(t.iter().map(TextObject::plain_text).collect::<Vec<_>>(), [line]);
            assert_eq!(t[0].runs.len(), 1, "{scale} {line:?}: {:?}", t[0].runs);
            let d = displacement(&bytes);
            assert!(d < 12.0 * 0.02, "{scale} {line:?}: glyphs {d:.3} pt from where the file draws them");
        }
    }
}

/// A text-heavy page: `columns` columns of `rows` lines of 10 pt type, alternately plain lines and
/// paragraphs wrapped in a frame (left aligned, and justified with word spacing).
fn text_heavy(columns: usize, rows: usize) -> Vec<u8> {
    const WORDS: [&str; 12] = ["Gather", "the", "quick", "brown", "fox", "over", "lazy", "dogs", "while", "AVATAR", "waves", "kerning"];
    let mut content = String::new();
    for c in 0..columns {
        let x = 20.0 + c as f64 * 200.0;
        content += &format!("BT /F1 10 Tf 12 TL {x} {} Td ", 40.0 + rows as f64 * 12.0);
        for r in 0..rows {
            let words: Vec<&str> = (0..6).map(|k| WORDS[(c * 7 + r * 5 + k) % WORDS.len()]).collect();
            let wrapped = c % 2 == 1 && r % 6 != 5;
            let tw = if c % 4 == 3 && wrapped { 1.5 } else { 0.0 };
            content += &format!("{tw} Tw ({}{}) Tj T* ", words.join(" "), if wrapped { " " } else { "" });
        }
        content += "ET ";
    }
    sized_page(40.0 + columns as f64 * 200.0, 80.0 + rows as f64 * 12.0, &content, "")
}

/// How long a text-heavy file takes to open as type (run by hand: `-- --ignored --nocapture`).
#[test]
#[ignore = "timing, run by hand"]
fn perf_text_heavy_open() {
    let bytes = text_heavy(20, 200);
    for _ in 0..2 {
        let start = std::time::Instant::now();
        let d = open_as(&bytes, TextAs::Text);
        let took = start.elapsed();
        let n = texts(&d).len();
        let start = std::time::Instant::now();
        let _ = open_as(&bytes, TextAs::Outlines);
        println!("4000 lines: {n} text objects in {took:?} (as outlines: {:?})", start.elapsed());
    }
}

/// Vertical type filled, then stroked (fill and stroke rendering draws a whole operator's glyphs
/// filled before it strokes them): one column, each glyph filled and stroked (#8015).
#[test]
fn a_vertical_column_filled_then_stroked_is_one_filled_and_stroked_type() {
    for mode in ["2", "6"] {
        let content = format!("0 0 1 RG 1 0 0 rg 2 w BT {mode} Tr /F6 24 Tf 150 180 Td {} Tj 0 Tr ET", gids("§±×"));
        let t = texts(&open_as(&page(&content, ""), TextAs::Text));
        assert_eq!(t.len(), 1, "{content}: {t:#?}");
        assert_eq!(t[0].plain_text(), "§±×");
        for r in &t[0].runs {
            assert!(!r.style.fill.is_none() && !r.style.stroke.is_none(), "{content}: {:?}", t[0].runs);
            assert!((r.style.stroke_width - 2.0).abs() < 1e-6, "{content}");
        }
    }
}
