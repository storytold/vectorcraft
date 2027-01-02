//! Original, synthetic PDF content; no external fonts needed for semantic coverage.

use crate::{ImportOptions, ImportReport, TextAs, import_with_report};
use std::sync::Arc;
use vectorcraft_color::{BlendMode, Color};
use vectorcraft_doc::{Knockout, Node, NodeKind, TextObject};
use vectorcraft_testkit::pdf::PdfPage;

pub(super) fn stream(entries: &str, content: &[u8]) -> Vec<u8> {
    let mut bytes = format!("<< /Length {} {entries} >>\nstream\n", content.len()).into_bytes();
    bytes.extend_from_slice(content);
    bytes.extend_from_slice(b"\nendstream");
    bytes
}

fn document(objects: &[Vec<u8>]) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![0];
    for (i, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend(format!("{} 0 obj\n", i + 1).bytes());
        bytes.extend_from_slice(object);
        bytes.extend_from_slice(b"\nendobj\n");
    }
    let xref = bytes.len();
    bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len()).bytes());
    for offset in offsets.iter().skip(1) {
        bytes.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    bytes.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len()).bytes());
    bytes
}

fn pdf(pages: &[&str]) -> Vec<u8> {
    let kids = (0..pages.len()).map(|i| format!("{} 0 R", 4 + i * 2)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {} >>", pages.len()).into_bytes(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    for (i, content) in pages.iter().enumerate() {
        objects.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Resources << /Font << /F 3 0 R >> /Properties << /Named << /ActualText (Named) >> >> >> /Contents {} 0 R >>", 5 + i * 2).into_bytes());
        objects.push(stream("", format!("BT /F 20 Tf 1 0 0 1 20 700 Tm {content} ET").as_bytes()));
    }
    document(&objects)
}

fn open(content: &str) -> ImportReport {
    import_with_report(&pdf(&[content]), &ImportOptions::default()).unwrap()
}

// Geometry assertions need the PDF and layout to use the same widths. Unembedded
// Helvetica is not installed on every platform; missing-font layout fits the overall
// line length, so removing characters changes even an ordinary suffix's position.
fn open_positioned(content: &str) -> ImportReport {
    open_mapped(content, None)
}

/// [`open_positioned`], with a `ToUnicode` map in the font.
fn open_mapped(content: &str, map: Option<&str>) -> ImportReport {
    let data = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf");
    let face = vectorcraft_text::FontDb::global().find_postscript("SourceSans3-Regular").unwrap();
    assert_eq!(face.file_data(), data);
    let widths = (32u8..=126)
        .map(|c| {
            let glyph = face.glyph_for(char::from(c));
            assert_ne!(glyph, 0);
            (face.advance(glyph) * 1000.0 / face.units_per_em()).to_string()
        })
        .collect::<Vec<_>>()
        .join(" ");
    let to_unicode = if map.is_some() { "/ToUnicode 8 0 R" } else { "" };
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R /FirstChar 32 /LastChar 126 /Widths [{widths}] {to_unicode} >>"
    );
    let descriptor = b"<< /Type /FontDescriptor /FontName /SourceSans3-Regular /Flags 32 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>".to_vec();
    let mut objects = vec![descriptor, stream("", data)];
    objects.extend(map.map(|map| stream("", map.as_bytes())));
    let bytes = custom_pdf(content, font.as_bytes(), "", &objects);
    import_with_report(&bytes, &ImportOptions::default()).unwrap()
}

/// A `ToUnicode` map of one-byte codes with these `bfchar` entries.
fn to_unicode(entries: &[(&str, &str)]) -> String {
    let rows: String = entries.iter().map(|(code, text)| format!("<{code}> <{text}> ")).collect();
    let count = entries.len();
    format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange {count} beginbfchar {rows}endbfchar endcmap end end"
    )
}

fn texts(report: &ImportReport) -> Vec<TextObject> {
    let mut result = vec![];
    report.document.walk(|node| {
        if let NodeKind::Text(text) = &node.kind {
            result.push((**text).clone());
        }
    });
    result
}

fn plain(report: &ImportReport) -> String {
    texts(report).iter().map(TextObject::plain_text).collect()
}

fn utf16(text: &str) -> String {
    format!("<FEFF{}>", text.encode_utf16().map(|u| format!("{u:04X}")).collect::<String>())
}

fn character_origin(report: &ImportReport, character: char) -> kurbo::Point {
    for text in texts(report) {
        let plain = text.plain_text();
        if let Some(byte) = plain.find(character) {
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
            let glyph = layout.glyphs.iter().find(|g| g.byte == byte).unwrap();
            return text.xf * glyph.origin;
        }
    }
    panic!("missing {character}");
}

#[test]
fn actual_text_replaces_once_and_keeps_suffix_position() {
    let replaced = open_positioned("/Span << /ActualText (AB) >> BDC (xy) Tj EMC (C) Tj");
    let ordinary = open_positioned("(xyC) Tj");
    assert_eq!(plain(&replaced), "ABC");
    let delta = character_origin(&replaced, 'C') - character_origin(&ordinary, 'C');
    assert!(delta.hypot() < 0.05, "suffix moved: {delta:?}");
}

#[test]
fn actual_text_empty_and_nested_owners() {
    for (content, expected) in [
        ("(P) Tj /Span << /ActualText () >> BDC (xy) Tj EMC (C) Tj", "PC"),
        ("/Span << /ActualText (AB) >> BDC /Span << /ActualText (INNER) >> BDC (x) Tj EMC (y) Tj EMC (C) Tj", "ABC"),
        ("/Span << /ActualText () >> BDC /Span << /ActualText (INNER) >> BDC (xy) Tj EMC EMC (C) Tj", "C"),
        ("/Span BMC /Span << /ActualText (AB) >> BDC (xy) Tj EMC EMC (C) Tj", "ABC"),
        ("/Span << /ActualText (A) >> BDC (x) Tj EMC /Span << /ActualText (B) >> BDC (y) Tj EMC (C) Tj", "ABC"),
    ] {
        assert_eq!(plain(&open(content)), expected, "{content}");
    }
}

/// Glyphs in a span whose ActualText is empty have no text, but they still draw: they stay on the
/// page as outlines in their paint, filled and stroked as the text rendering mode says (#6971).
#[test]
fn empty_actual_text_keeps_the_glyphs_art() {
    let outlines = |report: &ImportReport| {
        let mut found = vec![];
        report.document.walk(|node| {
            if matches!(node.kind, NodeKind::Path { .. }) {
                found.push((node.appearance.fill().is_some(), node.appearance.stroke().is_some(), node.geometric_bounds()));
            }
        });
        found
    };
    for (mode, fill, stroke) in [("0", true, false), ("1", false, true), ("2", true, true)] {
        let content = format!("/Span << /ActualText () >> BDC 1 0 0 rg 0 0 1 RG 3 w {mode} Tr (Halo) Tj 0 Tr EMC 0 0 0 rg (C) Tj");
        let report = open(&content);
        assert_eq!(plain(&report), "C", "mode {mode}: the span adds no text");
        let found = outlines(&report);
        assert!(found.iter().any(|(f, _, _)| *f == fill) && found.iter().any(|(_, s, _)| *s == stroke), "mode {mode}: the glyphs' art: {found:?}");
        let ink = found.iter().filter_map(|(_, _, b)| *b).fold(None, |acc: Option<kurbo::Rect>, b| Some(acc.map_or(b, |a| a.union(b))));
        let ink = ink.unwrap_or_else(|| panic!("mode {mode}: no outlines"));
        assert!(ink.x0 >= 15.0 && ink.x1 > 40.0 && ink.y0 > 50.0 && ink.y1 < 140.0, "mode {mode}: where the word is set: {ink:?}");
    }
}

/// A soft hyphen that replaces the hyphen drawn where a line breaks a word leaves the visible hyphen in
/// the type. Over other glyphs, and in a longer replacement text, it is a character like the others.
#[test]
fn a_hyphen_read_as_a_soft_hyphen_stays_visible() {
    for (replacement, drawn, expected) in
        [("\u{ad}", "-", "ab-C"), ("\u{ad}", "x", "ab\u{ad}C"), ("\u{ad}", "--", "ab\u{ad}C"), ("x\u{ad}y", "xy", "abx\u{ad}yC")]
    {
        let content = format!("(ab) Tj /Span << /ActualText {} >> BDC ({drawn}) Tj EMC (C) Tj", utf16(replacement));
        assert_eq!(plain(&open_positioned(&content)), expected, "{content}");
    }
    // An invisible hyphen shows nothing, so its authored text stays.
    let content = format!("3 Tr (ab) Tj /Span << /ActualText {} >> BDC (-) Tj EMC (C) Tj", utf16("\u{ad}"));
    assert_eq!(plain(&open_positioned(&content)), "ab\u{ad}C", "invisible");
    // So does that of a glyph without an outline that the font maps to a hyphen.
    let map = to_unicode(&[("20", "002D"), ("43", "0043"), ("61", "0061"), ("62", "0062")]);
    let content = format!("(ab) Tj /Span << /ActualText {} >> BDC ( ) Tj EMC (C) Tj", utf16("\u{ad}"));
    assert_eq!(plain(&open_mapped(&content, Some(&map))), "ab\u{ad}C", "a blank glyph");
    // A path ends the line within the span, whose second glyph is still to come.
    let content = format!("(ab) Tj /Span << /ActualText {} >> BDC (-) Tj ET 300 300 20 20 re f BT /F 20 Tf 20 600 Td (x) Tj EMC", utf16("\u{ad}"));
    assert_eq!(plain(&open_positioned(&content)), "ab\u{ad}", "the soft hyphen replaces both glyphs");
}

#[test]
fn actual_text_decodes_pdf_strings_and_preserves_authored_order() {
    for (encoded, expected) in [
        (utf16("ل\u{200d}ا\u{200c}ب"), "ل\u{200d}ا\u{200c}ب"),
        ("<8093A0>".into(), "•ﬁ€"),
        ("<EFBBBF4162>".into(), "Ab"),
        ("( A )".into(), " A "),
        ("( )".into(), " "),
        (utf16("A\nB"), "A\nB"),
    ] {
        assert_eq!(plain(&open(&format!("/Span << /ActualText {encoded} >> BDC (xy) Tj EMC"))), expected);
    }
    assert_eq!(plain(&open("/Span /Named BDC (xy) Tj EMC")), "Named");
}

#[test]
fn actual_text_across_operations_styles_and_line_flushes() {
    // One word over two styles stays whole, in the first glyph's style.
    let report = open_positioned("/Span << /ActualText (AB) >> BDC (x) Tj [(y) -400 (z)] TJ 1 0 0 rg /F 24 Tf (w) Tj EMC (C) Tj");
    assert_eq!(lines(&report), ["ABC"]);
    let styles = by_fill(&report);
    assert_eq!(styles.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["AB", "C"]);
    // Over two lines, each line takes a character.
    let report = open_positioned("/Span << /ActualText (AB) >> BDC (x) Tj 0 -100 Td (y) Tj EMC (C) Tj");
    assert_eq!(lines(&report), ["A", "BC"]);
    let ordinary = open_positioned("(x) Tj 0 -100 Td (yC) Tj");
    assert!((character_origin(&report, 'C') - character_origin(&ordinary, 'C')).hypot() < 0.05);
}

/// The text of each type object `report` imported, in order. The lines of the tests that use it are
/// five times their type's size apart, too far to come in as one object.
fn lines(report: &ImportReport) -> Vec<String> {
    texts(report).iter().map(TextObject::plain_text).collect()
}

/// The text of `report` in stretches of one fill.
fn by_fill(report: &ImportReport) -> Vec<(String, vectorcraft_color::Paint)> {
    let mut stretches: Vec<(String, vectorcraft_color::Paint)> = vec![];
    for run in texts(report).into_iter().flat_map(|t| t.runs) {
        match stretches.last_mut() {
            Some((text, fill)) if *fill == run.style.fill => text.push_str(&run.text),
            _ => stretches.push((run.text, run.style.fill)),
        }
    }
    stretches
}

/// Glyphs that draw the characters their ActualText names give each line those it draws, where the
/// file draws them. The space at the end of a line, which no glyph draws, stays with that line, and a
/// hyphen that breaks a word there is none of the text.
#[test]
fn actual_text_is_divided_over_lines_where_its_glyphs_draw_it() {
    let report = open_positioned("/Span << /ActualText (ab cd) >> BDC (ab) Tj 0 -100 Td (cd) Tj EMC (e) Tj");
    assert_eq!(lines(&report), ["ab ", "cde"]);
    let ordinary = open_positioned("(ab) Tj 0 -100 Td (cde) Tj");
    for c in ['a', 'c', 'e'] {
        let moved = (character_origin(&report, c) - character_origin(&ordinary, c)).hypot();
        assert!(moved < 0.05, "{c} is {moved} pt from where the file draws it");
    }
    let report = open_positioned("/Span << /ActualText (wonder) >> BDC (won-) Tj 0 -100 Td (der) Tj EMC");
    assert_eq!(lines(&report), ["won", "der"]);
}

/// Lines of a divided ActualText that make one object come in with the one space or line break their
/// text has between them.
#[test]
fn lines_of_a_divided_actual_text_join_with_the_space_or_break_between_them() {
    for (text, want) in [("ab cd", "ab cd"), ("ab\\ncd", "ab\ncd")] {
        let report = open_positioned(&format!("/Span << /ActualText ({text}) >> BDC (ab) Tj 0 -24 Td (cd) Tj EMC"));
        assert_eq!(lines(&report), [want]);
    }
    // A word broken over the lines gets no space or break.
    let report = open_positioned("/Span << /ActualText (wonder) >> BDC (won-) Tj 0 -24 Td (der) Tj EMC");
    assert_eq!(plain(&report), "wonder");
}

/// A space drawn first, on a line of its own or in another style, takes none of the text: it goes
/// where the glyphs that show it are.
#[test]
fn a_space_before_an_actual_texts_glyphs_does_not_place_it() {
    let report = open_positioned("/Span << /ActualText (ab cd) >> BDC ( ) Tj 0 -100 Td (ab) Tj 0 -100 Td (cd) Tj EMC");
    assert_eq!(lines(&report), ["ab ", "cd"]);
    let ordinary = open_positioned("0 -100 Td (ab) Tj 0 -100 Td (cd) Tj");
    for c in ['a', 'c'] {
        let moved = (character_origin(&report, c) - character_origin(&ordinary, c)).hypot();
        assert!(moved < 0.05, "{c} is {moved} pt from where the file draws it");
    }
}

/// A space in another color drawn first on the same line takes only a space the text starts with: the
/// characters after it come in where, and in the color, the file draws them.
#[test]
fn a_space_in_another_color_before_an_actual_texts_glyphs_does_not_color_it() {
    let one = "1 0 0 rg ( ) Tj 0 g (ab) Tj";
    let two = "1 0 0 rg ( ) Tj 0 g ( ab) Tj";
    for (before, text, glyphs, want) in [
        ("", "ab", one, &["ab"][..]),
        ("", " ab", one, &[" ", "ab"][..]),
        ("", "  ab", two, &[" ", " ab"][..]),
        ("", " ab", two, &[" ab"][..]),
        ("0 g (P) Tj ", "ab", one, &["Pab"][..]),
    ] {
        let report = open_positioned(&format!("{before}/Span << /ActualText ({text}) >> BDC {glyphs} EMC"));
        let ordinary = open_positioned(&format!("{before}{glyphs}"));
        let styles = by_fill(&report);
        assert_eq!(styles.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), want, "{before}{text:?}");
        assert_eq!(styles.last().map(|s| &s.1), by_fill(&ordinary).last().map(|s| &s.1), "{before}{text:?}: the fill of `ab`");
        let moved = |c| (character_origin(&report, c) - character_origin(&ordinary, c)).hypot();
        assert!(moved('a') < 0.05, "{before}{text:?}: `a` is {} pt from where the file draws it", moved('a'));
        assert!(moved('b') < 0.5, "{before}{text:?}: `b`, set after `a`, is {} pt from where the file draws it", moved('b'));
    }
}

/// A blank glyph drawn first takes the space the text starts with when its font names it a control
/// character, so the characters after it stay where the file draws them.
#[test]
fn a_leading_space_the_font_does_not_name_a_space_takes_the_actual_texts() {
    let map = to_unicode(&[("20", "0003"), ("61", "0061"), ("62", "0062")]);
    // The first line has a glyph that tells which installed face the font is.
    let report = open_mapped("(b) Tj 0 -100 Td /Span << /ActualText ( ab) >> BDC ( ab) Tj EMC", Some(&map));
    assert_eq!(lines(&report), ["b", " ab"]);
    let moved = (character_origin(&report, 'a') - character_origin(&open_positioned("(b) Tj 0 -100 Td ( ab) Tj"), 'a')).hypot();
    assert!(moved < 0.5, "`a` is {moved} pt from where the file draws it");
}

/// Glyphs in several styles give each style the characters they draw, and no space is read from a gap
/// between two parts of the text, which holds its own spaces. The gap is not the spacing of the
/// characters after it.
#[test]
fn actual_text_is_divided_over_styles_where_its_glyphs_draw_it() {
    for (text, glyphs, want) in [
        ("ab cd", "(ab ) Tj 1 0 0 rg (cd) Tj", ["ab ", "cd"]),
        ("abcd", "(ab) Tj 1 0 0 rg [-400 (cd)] TJ", ["ab", "cd"]),
        ("acd", "(a) Tj 1 0 0 rg [-400 (cd)] TJ", ["a", "cd"]),
    ] {
        let content = &format!("/Span << /ActualText ({text}) >> BDC {glyphs} EMC");
        let report = open_positioned(content);
        let ordinary = open_positioned(glyphs);
        for c in ['c', 'd'] {
            let moved = (character_origin(&report, c) - character_origin(&ordinary, c)).hypot();
            assert!(moved < 0.5, "{content}: {c} is {moved} pt from where the file draws it");
        }
        assert_eq!(lines(&report), [want.concat()], "{content}: one line");
        let styles = by_fill(&report);
        assert_eq!(styles.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), want, "{content}");
    }
}

/// Glyphs that draw other characters than their ActualText names share it over their lines: whole
/// words where there are enough, else whole characters (a letter with its accent, a character of two
/// UTF-16 units). Right-to-left text keeps its order.
#[test]
fn actual_text_other_glyphs_draw_is_shared_over_their_lines() {
    for (text, first, second, want) in [
        ("one three four", "xxxx", "xxxx", ["one ", "three four"]),
        ("e\u{301}\u{1d400}", "x", "y", ["e\u{301}", "\u{1d400}"]),
        ("\u{5d0}\u{5d1} \u{5d2}\u{5d3}", "xy", "xy", ["\u{5d0}\u{5d1} ", "\u{5d2}\u{5d3}"]),
    ] {
        let report = open(&format!("/Span << /ActualText {} >> BDC ({first}) Tj 0 -100 Td ({second}) Tj EMC", utf16(text)));
        assert_eq!(lines(&report), want, "{text:?}");
    }
}

/// A span whose clip ends after its last glyph, before the span does, is divided too.
#[test]
fn actual_text_is_divided_where_a_clip_ends_before_the_span() {
    let content = "ET /Span << /ActualText (one two) >> BDC q 0 0 600 800 re W n BT /F 20 Tf 1 0 0 1 20 700 Tm (x) Tj 0 -100 Td (y) Tj ET Q EMC BT";
    assert_eq!(lines(&open(content)), ["one ", "two"]);
}

/// The objects `nodes`, bottom first: the text of type, a clip or another group with what is in it, or
/// a path, each with the opacity, blend mode and mask it has.
fn drawn(nodes: &[Arc<Node>]) -> Vec<String> {
    let object = |node: &Arc<Node>| {
        let mut object = match &node.kind {
            NodeKind::Text(text) => text.plain_text(),
            NodeKind::Group { children, clip: true } => format!("clip[{}]", drawn(&children[1..]).join(", ")),
            NodeKind::Group { children, clip: false } => format!("group[{}]", drawn(children).join(", ")),
            _ => "path".to_string(),
        };
        if node.opacity < 1.0 {
            object += &format!(" at {:.2}", node.opacity);
        }
        if node.blend != BlendMode::Normal {
            object += &format!(" in {:?}", node.blend);
        }
        if node.extras().mask.is_some() {
            object += " masked";
        }
        object
    };
    nodes.iter().map(object).collect()
}

/// `content` in a span with ActualText (one two), whose line `(x)` is at height 700 and `(y)` at 600.
/// Its resources have a blend mode `/M`, an opacity `/H`, a mask `/S`, a pattern `/P` and a form `/G`,
/// a transparency group that shows `(y)`.
fn open_changing(content: &str) -> ImportReport {
    let group = "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Group << /S /Transparency >> /Resources << /Font << /F 3 0 R >> >>";
    let mask = "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Group << /S /Transparency /CS /DeviceGray >>";
    let pattern = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>";
    let bytes = custom_pdf(
        &format!("ET /Span << /ActualText (one two) >> BDC {content} EMC BT"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "/ExtGState << /M << /BM /Multiply >> /H << /ca 0.5 >> /S << /SMask << /S /Luminosity /G 7 0 R >> >> >> /XObject << /G 6 0 R >> /Pattern << /P 8 0 R >>",
        &[
            stream(group, SECOND.as_bytes()),
            stream(mask, b"0.2 g 0 0 600 400 re f 0.8 g 0 400 600 400 re f"),
            stream(pattern, b"1 0 0 rg 0 0 5 5 re f"),
        ],
    );
    import_with_report(&bytes, &ImportOptions::default()).unwrap()
}

/// The objects of the page of `report` ([`drawn`]).
fn page_art(report: &ImportReport) -> Vec<String> {
    report.document.layers.iter().filter_map(|layer| layer.children()).flat_map(|art| drawn(art)).collect()
}

/// The lines of the spans of [`open_changing`].
const FIRST: &str = "BT /F 20 Tf 1 0 0 1 20 700 Tm (x) Tj ET";
const SECOND: &str = "BT /F 20 Tf 1 0 0 1 20 600 Tm (y) Tj ET";

/// Clips round [`FIRST`] and [`SECOND`]: no rectangles, so that they stay round the type.
const ROUND_FIRST: &str = "0 680 m 300 680 l 300 720 l 0 730 l h W n";
const ROUND_SECOND: &str = "0 580 m 300 580 l 300 620 l 0 630 l h W n";

/// A replacement is divided over the lines of its span also when each is in a clip of its own, or one
/// is in another blend mode, a transparency group or a soft mask, or painted with a pattern. Each line
/// stays in the clip, the group, the blend mode and the mask it was drawn in.
#[test]
fn actual_text_is_divided_over_lines_in_clips_groups_and_blend_modes_of_their_own() {
    let nested = format!("/Span << /ActualText (IN) >> BDC {FIRST} EMC");
    let same_baseline = SECOND.replace("20 600", "100 700");
    for (content, want) in [
        (format!("q {ROUND_FIRST} {FIRST} Q q {ROUND_SECOND} {SECOND} Q"), &["clip[one ]", "clip[two]"][..]),
        (format!("q {ROUND_FIRST} {nested} Q q {ROUND_SECOND} {SECOND} Q"), &["clip[one ]", "clip[two]"]),
        (format!("{FIRST} q {ROUND_SECOND} /M gs {SECOND} Q"), &["one ", "clip[two in Multiply]"]),
        (format!("{FIRST} q /M gs {SECOND} Q"), &["one ", "two in Multiply"]),
        (format!("q /M gs {FIRST} Q {SECOND}"), &["one  in Multiply", "two"]),
        (format!("{FIRST} q /M gs {same_baseline} Q"), &["one ", "two in Multiply"]),
        (format!("{FIRST} q /H gs /G Do Q"), &["one ", "two at 0.50"]),
        (format!("{FIRST} q /S gs {SECOND} Q"), &["one ", "two masked"]),
        (format!("{FIRST} /Pattern cs /P scn {SECOND}"), &["one ", "two"]),
    ] {
        assert_eq!(page_art(&open_changing(&content)), want, "{content}");
    }
}

/// Alpha becomes shape within a span. In a knockout group each line keeps its part of the replacement, and the
/// see-through one goes in a group that does not knock out. Outside one the line stays whole.
#[test]
fn actual_text_is_divided_where_alpha_becomes_shape_in_a_knockout_group_only() {
    let states = "/ExtGState << /A << /AIS true >> /H << /ca 0.5 >> >>";
    let open = |content: &str, form: &str| {
        let group = format!(
            "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Group << /S /Transparency /K true >> /Resources << /Font << /F 3 0 R >> {states} >>"
        );
        let bytes = custom_pdf(
            &format!("ET /Span << /ActualText (one two) >> BDC {content} EMC BT"),
            b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            &format!("{states} /XObject << /G 6 0 R >>"),
            &[stream(&group, form.as_bytes())],
        );
        import_with_report(&bytes, &ImportOptions::default()).unwrap()
    };
    let r = open("/G Do", &format!("{FIRST} q /A gs /H gs {SECOND} Q"));
    assert_eq!(lines(&r), ["one ", "two"]);
    let mut apart = vec![];
    r.document.walk(|n| {
        if n.knockout == Knockout::Off {
            apart
                .extend(n.children().into_iter().flatten().filter_map(|c| if let NodeKind::Text(t) = &c.kind { Some(t.plain_text()) } else { None }));
        }
    });
    assert_eq!(apart, ["two"]);
    assert_eq!(lines(&open("BT /F 20 Tf 1 0 0 1 20 700 Tm (x) Tj /A gs (y) Tj ET", "")), ["one two"]);
}

/// A letter of a Type 3 font drawn again at its place comes in as its art. With alpha as shape that art goes in a
/// group that does not knock out in a knockout group, also one that starts within the span.
#[test]
fn a_type3_letter_drawn_again_with_alpha_as_shape_is_a_group_in_a_knockout_group() {
    let font = "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /x 7 0 R >> \
                /Encoding << /Type /Encoding /Differences [120 /x] >> /FirstChar 120 /LastChar 120 /Widths [1000] /Resources << >> >>";
    let states = "/ExtGState << /A << /AIS true >> /O << /AIS false >> /H << /ca 0.5 >> >>";
    let span = "/Span << /ActualText (one two) >> BDC";
    let before = SECOND.replace("(y)", "(x)");
    for (alpha, groups) in [("/A gs", 1), ("/O gs", 0)] {
        let letters = format!("q 1 0 0 rg {FIRST} {alpha} /H gs 0 0 1 rg {FIRST} Q");
        for (page, form) in
            [("ET /G Do BT".to_string(), format!("{span} {letters} EMC")), (format!("ET {span} {before} /G Do EMC BT"), letters.clone())]
        {
            let dict = "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Group << /S /Transparency /K true >>";
            let group = format!("{dict} /Resources << /Font << /F 3 0 R >> {states} >>");
            let glyph = stream("", b"1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f");
            let form = stream(&group, format!("{form} 0 1 0 rg 100 100 5 5 re f").as_bytes());
            let bytes = custom_pdf(&page, font.as_bytes(), &format!("{states} /XObject << /G 6 0 R >>"), &[form, glyph]);
            let r = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
            let (mut paths, mut apart) = (0, 0);
            r.document.walk(|n| {
                paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
                let holds_path = n.children().is_some_and(|c| c.iter().any(|c| matches!(c.kind, NodeKind::Path { .. })));
                apart += usize::from(n.knockout == Knockout::Off && holds_path);
            });
            assert_eq!((paths, apart), (2, groups), "{page} {alpha}: the letter and the square");
        }
    }
}

/// Each type object takes part of the right-to-left replacement when a clip splits one baseline.
#[test]
fn rtl_actual_text_is_divided_at_a_clip_on_the_same_baseline() {
    let replacement = utf16("אב");
    let report = open(&format!(
        "/Span << /ActualText {replacement} >> BDC (xy) Tj ET \
         q {ROUND_FIRST} BT /F 20 Tf 1 0 0 1 100 700 Tm (zw) Tj ET Q EMC BT"
    ));
    assert_eq!(page_art(&report), ["א", "clip[ב]"]);
}

/// Earlier glyphs keep their colors when a clip moves the replacement text backward.
#[test]
fn a_clip_that_moves_actual_text_backward_preserves_earlier_colors() {
    let report = open(
        "/Span << /ActualText (ABC) >> BDC 1 0 0 1 60 700 Tm (A) Tj 1 0 0 rg (B) Tj ET \
         q 0 680 m 40 680 l 40 730 l 0 720 l h W n \
         BT /F 20 Tf 1 0 0 1 10 700 Tm 0 0 1 rg (C) Tj ET Q EMC BT",
    );
    assert_eq!(page_art(&report), ["AB", "clip[C]"]);
    let fills = by_fill(&report);
    assert_eq!(fills.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["A", "B", "C"]);
}

/// A clip to the artboard of a `.ai` does nothing: glyphs in it stay on the line of those before it, and
/// share its part of the text with them, after a change of blend mode in the span too.
#[test]
fn a_clip_to_the_artboard_does_not_divide_a_line_of_an_actual_text() {
    let open = |second: &str| {
        open_artboard_clip_span(&format!(
            "/Span << /ActualText (one two six) >> BDC BT /F1 20 Tf 10 80 Td (x) Tj ET /M gs BT 10 40 Td (y) Tj {second} ET EMC"
        ))
    };
    let (clipped, plain) = (open("0 0 100 100 re W n (z) Tj"), open("(z) Tj"));
    assert_eq!(lines(&clipped), ["one ", "two six"]);
    let moved = character_origin(&clipped, 's') - character_origin(&plain, 's');
    assert!(moved.hypot() < 0.05, "the clip moved the text by {moved:?}");
}

/// Two clips to one open path round the artboard end the line of type where the inner one ends: the
/// glyphs after it have their own part of the text.
#[test]
fn actual_text_is_divided_at_the_end_of_a_repeated_page_clip() {
    let content = format!(
        "/Span << /ActualText (ABC) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj ET Q /M gs \
         q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /F1 20 Tf 10 40 Td (B) Tj ET Q BT /F1 20 Tf 23.34 40 Td (C) Tj ET Q EMC"
    );
    assert_eq!(page_art(&open_artboard_clip_span(&content)), ["clip[A]", "B in Multiply", "C in Multiply"]);
}

/// When a space leaves the inner artboard clip empty, closing the outer clip gives each
/// letter its own part of the replacement.
#[test]
fn actual_text_is_divided_after_an_empty_repeated_page_clip() {
    let content = format!(
        "q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} /Span << /ActualText (AB) >> BDC BT /F1 20 Tf 10 40 Td ( ) Tj ET \
         Q BT /F1 20 Tf 15.56 40 Td (A) Tj ET Q BT /F1 20 Tf 28.9 40 Td (B) Tj ET EMC"
    );
    assert_eq!(lines(&open_artboard_clip_span(&content)), ["A", "B"]);
}

/// The inner artboard clip is empty too when the span drew a letter before it and has a space alone in it,
/// also a space of a Type 3 font that paints a box.
#[test]
fn actual_text_is_divided_after_a_repeated_page_clip_with_a_space_alone() {
    for font in ["F1", "T3"] {
        let content = format!(
            "/Span << /ActualText (ABC) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj ET Q \
             q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /{font} 20 Tf 10 40 Td ( ) Tj ET Q \
             BT /F1 20 Tf 15.56 40 Td (B) Tj ET Q BT /F1 20 Tf 28.9 40 Td (C) Tj ET EMC"
        );
        assert_eq!(lines(&open_artboard_clip_span(&content)), ["A", "B", "C"], "a space in {font}");
    }
}

/// When the inner artboard clip contains a visible letter, the letters on either side
/// of the outer clip's end share a line of replacement text.
#[test]
fn actual_text_stays_on_one_line_after_a_nonempty_repeated_page_clip() {
    let content = format!(
        "q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} /Span << /ActualText (ABC) >> BDC BT /F1 20 Tf 10 40 Td (A) Tj ET \
         Q BT /F1 20 Tf 23.34 40 Td (B) Tj ET Q BT /F1 20 Tf 36.68 40 Td (C) Tj ET EMC"
    );
    assert_eq!(lines(&open_artboard_clip_span(&content)), ["A", "BC"]);
}

/// The box that a space of a Type 3 font paints over one of another color at the same place is kept as art, so
/// the inner artboard clip isn't empty. One drawn just as before adds nothing to it.
#[test]
fn a_type3_space_drawn_again_in_a_repeated_page_clip_counts_if_its_art_is_kept() {
    for (color, want) in [("1 0 0 rg", &["A", "BC"][..]), ("0 g", &["A", "B", "C"][..])] {
        let content = format!(
            "0 g /Span << /ActualText (ABC) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj ET Q \
             q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /T3 20 Tf 10 40 Td ( ) Tj 0 0 Td {color} ( ) Tj ET Q \
             BT /F1 20 Tf 15.56 40 Td (B) Tj ET Q BT /F1 20 Tf 28.9 40 Td (C) Tj ET EMC"
        );
        assert_eq!(lines(&open_artboard_clip_span(&content)), want, "the second space after {color}");
    }
    // A space between two alike hides what the first painted, unless it is drawn again itself after them. Spaces
    // drawn again after one of another font that shows a letter are over it.
    for (spaces, want) in [
        ("( ) Tj 10 0 Td ( ) Tj -10 0 Td ( ) Tj", &["A", "BC"][..]),
        ("( ) Tj 10 0 Td ( ) Tj -10 0 Td ( ) Tj 10 0 Td ( ) Tj", &["A", "B", "C"][..]),
        ("( ) Tj 10 0 Td ( ) Tj /F2 20 Tf (A) Tj /T3 20 Tf -10 0 Td ( ) Tj 10 0 Td ( ) Tj", &["A", "BC"][..]),
    ] {
        let content = format!(
            "0 g /Span << /ActualText (ABC) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj ET Q \
             q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /T3 20 Tf 10 40 Td {spaces} ET Q \
             BT /F1 20 Tf 15.56 40 Td (B) Tj ET Q BT /F1 20 Tf 28.9 40 Td (C) Tj ET EMC"
        );
        assert_eq!(lines(&open_artboard_clip_span(&content)), want, "after {spaces}");
    }
    // An invisible glyph elsewhere has the art of the space read. It isn't kept the first time, nor when it is
    // drawn just as before with a space clear of it between the two.
    for spaces in ["( ) Tj", "( ) Tj 40 0 Td ( ) Tj -40 0 Td ( ) Tj"] {
        let content = format!(
            "/Span << /ActualText (AxBC) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj 3 Tr (x) Tj 0 Tr ET Q \
             q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /T3 20 Tf 10 40 Td {spaces} ET Q \
             BT /F1 20 Tf 15.56 40 Td (B) Tj ET Q BT /F1 20 Tf 28.9 40 Td (C) Tj ET EMC"
        );
        let drawn = lines(&open_artboard_clip_span(&content));
        assert!(drawn.ends_with(&["B".to_string(), "C".to_string()]), "each on a line of its own after {spaces}: {drawn:?}");
    }
}

/// A letter of a Type 3 font that paints nothing leaves nothing in the inner artboard clip when the span drew it
/// at the same place before the clip.
#[test]
fn a_type3_letter_without_ink_drawn_again_leaves_a_repeated_page_clip_empty() {
    let content = format!(
        "/Span << /ActualText (AxBC) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj /T4 20 Tf 20 0 Td (x) Tj ET Q \
         q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /T4 20 Tf 30 80 Td (x) Tj ET Q \
         BT /F1 20 Tf 15.56 40 Td (B) Tj ET Q BT /F1 20 Tf 28.9 40 Td (C) Tj ET EMC"
    );
    let drawn = lines(&open_artboard_clip_span(&content));
    assert!(drawn.ends_with(&["B".to_string(), "C".to_string()]), "each on a line of its own: {drawn:?}");
}

/// An open path around the artboard.
const OPEN_PAGE_CLIP: &str = "0 0 m 100 0 l 100 100 l 0 100 l W n";

/// A clip round the type at height 80 alone. Its end puts that type in the art before a clip after it
/// opens. A blend mode set between them doesn't: it is in effect only when something is drawn in it.
const ROUND_UPPER: &str = "0 70 m 100 70 l 100 98 l 0 99 l h W n";

/// Opens a 100 pt `.ai` page that draws `content`, with Helvetica as `/F1` and as `/F2`, where the letter A stands
/// for a space, a Type 3 font `/T3` whose space paints a box, another, `/T4`, whose letter x paints nothing, and a
/// blend mode `/M`. The page states its trim box, as one written from an artboard does: only text on a page
/// without one is the notice of a file saved without its PDF part.
fn open_artboard_clip_span(content: &str) -> ImportReport {
    use vectorcraft_testkit::pdf::{first_extra, pdf_with};
    let t3 = first_extra(1);
    let box_font = super::textstroke::type3_font(t3, ' ', 600.0, "0 0 600 700 re f");
    let t4 = t3 + box_font.len();
    let bare_font = super::textstroke::type3_font(t4, 'x', 600.0, "");
    let map = t4 + bare_font.len();
    let inked_space = super::textstroke::to_unicode_map(&[(b'A', " ")]);
    let extras: Vec<&str> = box_font.iter().chain(&bare_font).chain([&inked_space]).map(String::as_str).collect();
    let page = PdfPage {
        resources: format!(
            "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> \
             /F2 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode {map} 0 R >> /T3 {t3} 0 R /T4 {t4} 0 R >> \
             /ExtGState << /M << /BM /Multiply >> >>"
        ),
        entries: "/TrimBox [0 0 100 100] /PieceInfo << /Illustrator << /Private << /AIPrivateData1 7 /NumBlock 1 >> >> >>".into(),
        ..PdfPage::new(100.0, 100.0, content)
    };
    import_with_report(&pdf_with(&[page], &extras, None), &ImportOptions::default()).unwrap()
}

/// Each stroked type object gets replacement text when a matching page clip splits the second baseline.
#[test]
fn matching_page_clips_divide_stroked_actual_text_on_the_second_baseline() {
    let content = format!(
        "q {OPEN_PAGE_CLIP} /Span << /ActualText (ABCD) >> BDC \
         BT /F1 20 Tf 1 Tr 60 80 Td (AB) Tj -50 -40 Td (C) Tj ET \
         q {OPEN_PAGE_CLIP} BT /F1 20 Tf 1 Tr 24.44 40 Td (D) Tj ET Q EMC Q"
    );
    assert_eq!(lines(&open_artboard_clip_span(&content)), ["AB", "C", "D"]);
}

/// The end of the second of two identical open artboard clips keeps the text on its baseline together
/// when type is drawn between the two openings.
#[test]
fn closing_a_no_op_inner_page_clip_keeps_actual_text_together() {
    let open = |close_before_last| {
        let last = "BT /F1 20 Tf 36.68 40 Td (C) Tj ET";
        let tail = if close_before_last { format!("Q {last}") } else { format!("{last} Q") };
        let content = format!(
            "/Span << /ActualText (one two six red) >> BDC q {ROUND_UPPER} BT /F1 20 Tf 10 80 Td (A) Tj ET Q /M gs \
             q {OPEN_PAGE_CLIP} BT /F1 20 Tf 10 40 Td (A) Tj ET q {OPEN_PAGE_CLIP} BT /F1 20 Tf 23.34 40 Td (B) Tj ET {tail} Q EMC"
        );
        open_artboard_clip_span(&content)
    };
    let (after, before) = (open(true), open(false));
    assert_eq!(lines(&after), ["one ", "two ", "six red"]);
    let moved = character_origin(&after, 'r') - character_origin(&before, 'r');
    assert!(moved.hypot() < 0.05, "closing the clip moved the text by {moved:?}");
}

/// Closing the innermost of three identical open artboard clips keeps replacement text
/// together on one baseline.
#[test]
fn closing_the_third_identical_open_page_clip_keeps_actual_text_together() {
    let open = |close_before_last| {
        let last = "BT /F1 20 Tf 23.34 40 Td (C) Tj ET";
        let tail = if close_before_last { format!("Q {last}") } else { format!("{last} Q") };
        let content = format!(
            "/Span << /ActualText (one two six) >> BDC BT /F1 20 Tf 10 80 Td (A) Tj ET /M gs \
             q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /F1 20 Tf 10 40 Td (B) Tj ET {tail} Q Q EMC"
        );
        open_artboard_clip_span(&content)
    };
    let (after, before) = (open(true), open(false));
    assert_eq!(lines(&after), ["one ", "two six"]);
    let moved = character_origin(&after, 's') - character_origin(&before, 's');
    assert!(moved.hypot() < 0.05, "closing the clip moved the text by {moved:?}");
}

/// A matching artboard clip keeps replacement text together on one baseline when a change of blend
/// mode adds type to the art between the clip openings.
#[test]
fn matching_page_clips_keep_actual_text_together_after_a_blend_change() {
    let outer = format!("q {OPEN_PAGE_CLIP}");
    let first = "BT /F1 20 Tf 10 80 Td (A) Tj ET";
    for (before, after) in [(outer.as_str(), first), (first, outer.as_str())] {
        let content = format!(
            "/Span << /ActualText (ABCD) >> BDC {before} {after} BT /F1 20 Tf 23.34 80 Td (B) Tj ET /M gs \
             BT /F1 20 Tf 10 40 Td (C) Tj ET q {OPEN_PAGE_CLIP} BT /F1 20 Tf 24.44 40 Td (D) Tj ET Q Q EMC"
        );
        assert_eq!(lines(&open_artboard_clip_span(&content)), ["AB", "CD"]);
    }
}

/// When the inner page clip opening flushes text from before both clips, closing it keeps the
/// replacement text on the same baseline together.
#[test]
fn matching_page_clips_keep_actual_text_together_after_flushing_earlier_text() {
    let open = |close_before_last| {
        let last = "BT /F1 20 Tf 23.34 40 Td (C) Tj ET";
        let tail = if close_before_last { format!("Q {last}") } else { format!("{last} Q") };
        let content = format!(
            "/Span << /ActualText (one two six) >> BDC BT /F1 20 Tf 10 80 Td (A) Tj ET \
             q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /F1 20 Tf 10 40 Td (B) Tj ET {tail} Q EMC"
        );
        open_artboard_clip_span(&content)
    };
    let (after, before) = (open(true), open(false));
    assert_eq!(lines(&after), ["one ", "two six"]);
    let moved = character_origin(&after, 's') - character_origin(&before, 's');
    assert!(moved.hypot() < 0.05, "closing the clip moved the text by {moved:?}");
}

/// A third identical open artboard clip keeps replacement text together on the second baseline
/// when the second clip flushes text from before both earlier clips.
#[test]
fn third_matching_page_clip_keeps_actual_text_together_after_flushing_earlier_text() {
    let content = format!(
        "/Span << /ActualText (ABC) >> BDC BT /F1 20 Tf 10 80 Td (A) Tj ET \
         q {OPEN_PAGE_CLIP} q {OPEN_PAGE_CLIP} BT /F1 20 Tf 10 40 Td (B) Tj ET \
         q {OPEN_PAGE_CLIP} BT /F1 20 Tf 23.34 40 Td (C) Tj ET Q Q Q EMC"
    );
    assert_eq!(lines(&open_artboard_clip_span(&content)), ["A", "BC"]);
}

/// A glyph with no outline that the file maps to a letter shows nothing: a letter stroked at its origin
/// in another blend mode takes the text.
#[test]
fn an_empty_outline_mapped_to_a_letter_leaves_actual_text_with_the_visible_stroke() {
    let map = to_unicode(&[("20", "0058"), ("41", "0041")]);
    let bytes = custom_pdf(
        "/Span << /ActualText (A) >> BDC ( ) Tj /M gs 1 Tr 1 0 0 1 20 700 Tm (A) Tj EMC",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding /ToUnicode 6 0 R >>",
        "/ExtGState << /M << /BM /Multiply >> >>",
        &[stream("", map.as_bytes())],
    );
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "A");
    let mut strokes = Vec::new();
    report.document.walk(|node| {
        if let NodeKind::Text(text) = &node.kind {
            let style = text.first_style();
            if style.has_stroke() {
                strokes.push((text.plain_text(), node.blend, style.fill.is_none()));
            }
        }
    });
    assert_eq!(strokes, [("A".to_string(), BlendMode::Multiply, true)]);
}

/// Strokes over the lines of a span, drawn after them in clips of their own, are type of their own, each
/// with the text its line took.
#[test]
fn strokes_in_other_clips_have_the_text_of_the_lines_they_go_over() {
    let fills = format!("q {ROUND_FIRST} {FIRST} Q q {ROUND_SECOND} {SECOND} Q");
    let report = open_changing(&format!("{fills} 1 Tr {fills}"));
    assert_eq!(page_art(&report), ["clip[one ]", "clip[two]", "clip[one ]", "clip[two]"]);
    let strokes: Vec<bool> = texts(&report).iter().map(|text| text.first_style().has_stroke()).collect();
    assert_eq!(strokes, [false, false, true, true]);
}

/// A replacement goes to the glyphs before a path drawn in its span, also when its lines are in clips
/// of their own. The path stays over the type before it, with a clip that ends between them.
#[test]
fn actual_text_goes_to_the_clipped_lines_before_a_path() {
    let path = "0 650 5 5 re f";
    let content = format!("q {ROUND_FIRST} {FIRST} Q {path} q {ROUND_SECOND} {SECOND} Q");
    assert_eq!(page_art(&open_changing(&content)), ["clip[one two]", "path"], "{content}");
    let content = format!("q {ROUND_FIRST} {FIRST} Q q {ROUND_SECOND} {SECOND} Q {path}");
    assert_eq!(page_art(&open_changing(&content)), ["clip[one ]", "clip[two]", "path"], "{content}");
}

/// The glyphs and clips kept for the end of a span are bounded: past the most glyphs, or past the bytes
/// of a very long clip path, the replacement goes to the glyphs kept, not to the line after them too.
#[test]
fn actual_text_over_more_glyphs_and_clips_than_are_kept_comes_in_once() {
    let many = format!("BT /F 20 Tf 1 0 0 1 20 700 Tm {}ET", "(x) Tj 0 0 Td ".repeat(17_000));
    let clip = |corners: usize| format!("0 0 m {}W n", "600 0 l 0 800 l ".repeat(corners));
    for (first, clip, want) in [(FIRST, clip(1), &["one ", "two"][..]), (FIRST, clip(80_000), &["one two"]), (many.as_str(), clip(1), &["one two"])] {
        let report = open_changing(&format!("{first} q {clip} {SECOND} Q"));
        assert_eq!(lines(&report), want, "{} bytes of the first line, {} of the clip", first.len(), clip.len());
    }
}

/// An ActualText with fewer characters than its glyphs have lines goes whole to the first line. One
/// with art drawn between its glyphs goes to the glyphs before the art.
#[test]
fn actual_text_with_no_sensible_division_goes_to_the_first_line() {
    for (content, want) in [
        ("/Span << /ActualText (AB) >> BDC (x) Tj 0 -100 Td (y) Tj 0 -100 Td (z) Tj EMC", "AB"),
        ("/Span << /ActualText (one two) >> BDC (x) Tj ET 0 0 10 10 re f BT /F 20 Tf 1 0 0 1 20 600 Tm (y) Tj EMC", "one two"),
    ] {
        assert_eq!(lines(&open(content)), [want], "{content}");
    }
}

/// A span of more glyphs than are kept for its end is divided over those kept only: its ActualText
/// goes whole to their one line, not to the line after them too. A warning says that the line after them is
/// left out, if there is one.
#[test]
fn actual_text_over_more_glyphs_than_are_kept_comes_in_once() {
    for (glyphs, after, want, told) in
        [(17_000, "0 -100 Td (y) Tj", &["one two"][..], 1), (17_000, "", &["one two"][..], 0), (2, "0 -100 Td (y) Tj", &["one ", "two"][..], 0)]
    {
        let content = format!("/Span << /ActualText (one two) >> BDC {} {after} EMC", "(x) Tj 0 0 Td ".repeat(glyphs));
        let report = open(&content);
        assert_eq!(lines(&report), want, "{glyphs} glyphs, then {after:?}");
        let warnings = report.warnings.iter().filter(|w| w.as_str() == crate::import::SPAN_TEXT_ON_FIRST_LINES).count();
        assert_eq!(warnings, told, "{glyphs} glyphs, then {after:?}: {:?}", report.warnings);
    }
}

/// So is a span whose few glyphs each stand for a very long text: past the bytes kept for its end, its
/// ActualText goes whole to the line of the glyphs kept, not to the line after them too. Glyphs in one
/// look share its names, however long.
#[test]
fn actual_text_over_glyphs_that_stand_for_very_long_texts_comes_in_once() {
    let content = format!("/Span << /ActualText (one two) >> BDC {} 0 -100 Td (y) Tj EMC", "(x) Tj 0 0 Td ".repeat(200));
    for (text, name, want) in [(2, 1, &["one ", "two"][..]), (60_000, 1, &["one two"][..]), (2, 60_000, &["one ", "two"][..])] {
        let map = to_unicode(&[("78", &"0078".repeat(text)), ("79", "0079")]);
        let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica{} /ToUnicode 6 0 R >>", "x".repeat(name));
        let bytes = custom_pdf(&content, font.as_bytes(), "", &[stream("", map.as_bytes())]);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), want, "each glyph stands for {text} characters, in a font whose name ends in {name} more");
    }
}

#[test]
fn actual_text_fill_and_stroke_is_not_duplicated() {
    let report = open("2 Tr /Span << /ActualText (AB) >> BDC [(xy) 0 (zw)] TJ EMC (C) Tj");
    assert_eq!(plain(&report), "ABC");
    // test-lint: allow all-unguarded the characters asserted above, ABC, are in runs
    assert!(texts(&report).iter().flat_map(|t| &t.runs).all(|r| r.style.has_stroke()));
}

#[test]
fn actual_text_page_reset_and_unbalanced_end() {
    let bytes = pdf(&["/Span << /ActualText (AB) >> BDC (xy) Tj", "EMC (C) Tj"]);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "ABC");
}

#[test]
fn actual_text_outlines_are_unchanged() {
    let outline = |content| {
        let report = import_with_report(&pdf(&[content]), &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
        assert!(texts(&report).is_empty());
        let mut paths = vec![];
        report.document.walk(|n| {
            if let NodeKind::Path { path, .. } = &n.kind {
                paths.push(path.to_bezpath());
            }
        });
        paths
    };
    assert_eq!(outline("/Span << /ActualText (AB) >> BDC (xy) Tj EMC"), outline("(xy) Tj"));
}

#[test]
fn actual_text_bounded_replacements_recover_siblings() {
    let oversized = "A".repeat(64 * 1024 + 1);
    let report = open(&format!("/Span << /ActualText ({oversized}) >> BDC (x) Tj EMC /Span << /ActualText (B) >> BDC (y) Tj EMC"));
    assert_eq!(plain(&report), "xB");
    assert!(report.warnings.iter().any(|w| w.contains("ActualText beyond")));
    let deep = format!(
        "{} /Span << /ActualText (ignored) >> BDC (x) Tj EMC {} /Span << /ActualText (B) >> BDC (y) Tj EMC",
        "/Span BMC ".repeat(128),
        "EMC ".repeat(128)
    );
    assert_eq!(plain(&open(&deep)), "xB");
}

#[test]
fn actual_text_survives_reader_windows() {
    let content = format!("/Span << /ActualText (AB) >> BDC (x) Tj {} (y) Tj EMC (C) Tj", "q Q ".repeat(20_000));
    assert_eq!(plain(&open(&content)), "ABC");
}

/// A 600 × 800 pt page that shows `content` in font dictionary `font` (object 3) at 20 pt, with
/// `resources` beside the font and the objects `extra` from object 6 on.
pub(super) fn custom_pdf(content: &str, font: &[u8], resources: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    custom_pdf_pages(content, font, resources, extra, 1)
}

pub(super) fn custom_pdf_pages(content: &str, font: &[u8], resources: &str, extra: &[Vec<u8>], pages: usize) -> Vec<u8> {
    custom_pdf_catalog(content, font, resources, extra, pages, "")
}

/// [`custom_pdf_pages`] with `catalog` among the entries of its catalog.
pub(super) fn custom_pdf_catalog(content: &str, font: &[u8], resources: &str, extra: &[Vec<u8>], pages: usize, catalog: &str) -> Vec<u8> {
    let mut objects = vec![
        format!("<< /Type /Catalog /Pages 2 0 R {catalog} >>").into_bytes(),
        b"<< /Type /Pages /Kids [4 0 R] /Count 1 >>".to_vec(),
        font.to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Resources << /Font << /F 3 0 R >> {resources} >> /Contents 5 0 R >>")
            .into_bytes(),
        stream("", format!("BT /F 20 Tf 1 0 0 1 20 700 Tm {content} ET").as_bytes()),
    ];
    objects.extend_from_slice(extra);
    let mut kids = vec!["4 0 R".to_string()];
    for _ in 1..pages {
        kids.push(format!("{} 0 R", objects.len() + 1));
        objects.push(objects[3].clone());
    }
    objects[1] = format!("<< /Type /Pages /Kids [{}] /Count {pages} >>", kids.join(" ")).into_bytes();
    document(&objects)
}

#[test]
fn actual_text_mixed_line_still_reconstructs_ordinary_rtl() {
    let map = stream("", b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <00> <FF> endcodespacerange 4 beginbfchar <78> <05DD> <79> <05D5> <7A> <05DC> <77> <05E9> endbfchar endcmap end end");
    let content = format!("(xyzw) Tj /Span << /ActualText {} >> BDC (xy) Tj EMC (xyzw) Tj", utf16("ل\u{200d}ا"));
    let bytes = custom_pdf(&content, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /ToUnicode 6 0 R >>", "", &[map]);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(texts(&report).len(), 1);
    assert_eq!(plain(&report), "שלוםل\u{200d}اשלום");
}

/// Spans drawn next to each other from left to right are read from right to left, among letters with
/// mappings of their own. In each span the font's glyph `m`, which has no advance and is drawn below or above
/// the baseline, comes before or after its letter.
#[test]
fn spans_of_right_to_left_letters_with_marks_make_one_line_in_reading_order() {
    let map = stream("", to_unicode(&[("6D", "05BC"), ("77", "05E9"), ("78", "05DD")]).as_bytes());
    let widths = "/FirstChar 109 /LastChar 122 /Widths [0 500 500 500 500 500 500 500 500 500 500 500 500 500]";
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica {widths} /ToUnicode 6 0 R >>");
    let span = |letter: &str, glyphs: &str| format!("/Span << /ActualText {} >> BDC {glyphs} EMC ", utf16(letter));
    let at = |x: f64, y: f64, glyph: char| format!("1 0 0 1 {x} {y} Tm ({glyph}) Tj ");
    // The same with every glyph a drawing of its own, where the marks and their letters have no character.
    let drawn = format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 500 700] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /dot 7 0 R /box 8 0 R >> \
         /Encoding << /Type /Encoding /Differences [109 /dot /box 119 /box /box] >> {widths} /ToUnicode 9 0 R >>"
    );
    let unnamed = to_unicode(&[("6D", "0000"), ("6E", "0000"), ("77", "05E9"), ("78", "05DD")]);
    let (dot, letter) = ("0 0 0 0 100 100 d1 0 0 100 100 re f", "500 0 0 0 400 600 d1 0 0 400 600 re f");
    let glyphs = [dot, letter, &unnamed].map(|content| stream("", content.as_bytes()));
    let objects: Vec<_> = std::iter::once(map).chain(glyphs).collect();
    let cases = [(true, 696.0), (false, 696.0), (true, 714.0), (false, 714.0)].into_iter().flat_map(|case| [(&font, case), (&drawn, case)]);
    for (font, (mark_first, second)) in cases {
        let pair = |x: f64, y: f64| {
            let (mark, letter) = (at(x + 7.0, y, 'm'), at(x, 700.0, 'n'));
            if mark_first { mark + &letter } else { letter + &mark }
        };
        // From the left: final mem, vav, lamed, shin.
        let content = at(20.0, 700.0, 'x') + &span("ו", &pair(30.0, 697.0)) + &span("ל", &pair(40.0, second)) + &at(50.0, 700.0, 'w');
        let report = import_with_report(&custom_pdf(&content, font.as_bytes(), "", &objects), &ImportOptions::default()).unwrap();
        let read = texts(&report);
        assert_eq!(read.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["שלום"], "mark first: {mark_first}, at {second}, {font}");
        assert!(!read[0].runs.is_empty());
        assert!(read[0].runs.iter().all(|run| run.style.baseline_shift == 0.0), "the letters stay on the baseline: {:?}", read[0].runs);
    }
    // The same glyph as a letter of its own is on a line of its own.
    let map = stream("", to_unicode(&[("6D", "0062"), ("6E", "0061")]).as_bytes());
    let content = span("ab", &(at(30.0, 700.0, 'n') + &at(37.0, 716.0, 'm')));
    let report = import_with_report(&custom_pdf(&content, font.as_bytes(), "", &[map]), &ImportOptions::default()).unwrap();
    assert_eq!(texts(&report).iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["a", "b"]);
}

/// A later stroke over the mark of a letter alone, or over the letter alone, is of the part of the replacement
/// that its glyph takes. One over both strokes the whole text.
#[test]
fn a_stroke_over_a_mark_or_its_letter_alone_starts_a_style() {
    let map = stream("", to_unicode(&[("6D", "0301"), ("6E", "0061")]).as_bytes());
    let font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 109 /LastChar 110 /Widths [0 500] /ToUnicode 6 0 R >>";
    let cases = [("30 700 Tm (m)", ["two"].as_slice()), ("20 700 Tm (n)", &["one "]), ("20 700 Tm (nm)", &["one two"])];
    for (stroke, want) in cases {
        let content = format!("/Span << /ActualText (one two) >> BDC 0 Tr (nm) Tj 1 Tr 1 0 0 1 {stroke} Tj EMC");
        let report = import_with_report(&custom_pdf(&content, font, "", std::slice::from_ref(&map)), &ImportOptions::default()).unwrap();
        assert_eq!(plain(&report), "one two", "{stroke}");
        let read = texts(&report);
        let stroked: Vec<_> = read.iter().flat_map(|t| &t.runs).filter(|run| run.style.has_stroke()).map(|run| run.text.as_str()).collect();
        assert_eq!(stroked, want, "{stroke}");
    }
}

/// Two glyphs with the same outline, one a zero-width mark and the other a letter.
fn open_mark_before_letter(content: &str) -> ImportReport {
    let map = stream("", to_unicode(&[("48", "05BC"), ("49", "05D1")]).as_bytes());
    let font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 72 /LastChar 73 /Widths [0 500] \
                 /Encoding << /Type /Encoding /Differences [72 /H /H] >> /ToUnicode 6 0 R >>";
    let content = format!("/Span << /ActualText {} >> BDC {content} EMC", utf16("אב"));
    import_with_report(&custom_pdf(&content, font, "", &[map]), &ImportOptions::default()).unwrap()
}

#[test]
fn a_mark_drawn_first_in_another_fill_stays_below_its_overlapping_letter() {
    // The two outlines overlap, and their baselines are far enough apart to make separate objects.
    let report = open_mark_before_letter("1 0 0 rg 1 0 0 1 20 711 Tm (H) Tj 0 0 1 rg 1 0 0 1 20 700 Tm (I) Tj");
    assert_eq!(page_art(&report), ["א", "ב"]);
    let fills: Vec<_> = by_fill(&report).into_iter().map(|(_, fill)| fill.color()).collect();
    assert_eq!(fills, [Some(Color::rgb(1.0, 0.0, 0.0)), Some(Color::rgb(0.0, 0.0, 1.0))]);
}

#[test]
fn a_clip_between_a_mark_and_its_letter_keeps_them_apart() {
    // The glyphs do not overlap, so the clip is what prevents the letter from moving first.
    let report = open_mark_before_letter(&format!("1 0 0 rg (H) Tj ET q {ROUND_FIRST} BT /F 20 Tf 0 0 1 rg 1 0 0 1 60 700 Tm (I) Tj ET Q BT"));
    assert_eq!(page_art(&report), ["א", "clip[ב]"]);
    let fills: Vec<_> = by_fill(&report).into_iter().map(|(_, fill)| fill.color()).collect();
    assert_eq!(fills, [Some(Color::rgb(1.0, 0.0, 0.0)), Some(Color::rgb(0.0, 0.0, 1.0))]);
}

#[test]
fn a_blank_before_a_mark_and_its_letter_keeps_the_letters_baseline() {
    let map = stream("", to_unicode(&[("20", "0020"), ("21", "05BC"), ("22", "05D1")]).as_bytes());
    let font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 34 /Widths [250 0 500] \
                 /Encoding << /Type /Encoding /Differences [32 /space /m /n] >> /ToUnicode 6 0 R >>";
    let open = |mark| {
        let content = format!("/Span << /ActualText {} >> BDC 1 0 0 1 20 700 Tm ( ) Tj {mark} 1 0 0 1 25 700 Tm <22> Tj EMC", utf16("ב"));
        import_with_report(&custom_pdf(&content, font, "", std::slice::from_ref(&map)), &ImportOptions::default()).unwrap()
    };
    let marked = open("1 0 0 1 29 714 Tm (!) Tj");
    assert_eq!(page_art(&marked), ["ב"]);
    let (got, want) = (character_origin(&marked, 'ב'), character_origin(&open(""), 'ב'));
    assert!((got - want).hypot() < 0.01, "the letter moved from {want:?} to {got:?}");
}

/// A wrapped line of right-to-left type has its last space at the left. Its letters stay where the file draws
/// them.
#[test]
fn a_space_at_the_end_of_a_right_to_left_line_moves_no_letter() {
    let map = stream("", to_unicode(&[("20", "0020"), ("77", "05E9"), ("78", "05DD")]).as_bytes());
    let widths = "/FirstChar 119 /LastChar 120 /Widths [500 500]";
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica {widths} /ToUnicode 6 0 R >>");
    let open = |content: &str| {
        let bytes = custom_pdf(content, font.as_bytes(), "", std::slice::from_ref(&map));
        import_with_report(&bytes, &ImportOptions::default()).unwrap()
    };
    let bare = open("1 0 0 1 25 700 Tm (xw) Tj");
    let spaced = open("5 Tw 1 0 0 1 20 700 Tm ( xw) Tj");
    assert_eq!((plain(&bare).trim_end(), plain(&spaced).trim_end()), ("שם", "שם"));
    for letter in ['ש', 'ם'] {
        let (bare, spaced) = (character_origin(&bare, letter), character_origin(&spaced, letter));
        assert!((bare - spaced).hypot() < 0.01, "{letter}: {bare:?}, with a space {spaced:?}");
    }

    // Give the no-break space and letters their layout advances so the PDF needs no tracking.
    let text = "שם\u{a0}";
    let mut style = texts(&bare)[0].first_style();
    style.tracking = 0.0;
    let mut reference = TextObject::point(kurbo::Point::ORIGIN, text, style);
    reference.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &reference);
    let glyph = |c| laid.glyphs.iter().find(|g| Some(g.byte) == text.find(c)).unwrap();
    let mut widths = vec!["0".to_string(); 120 - 32 + 1];
    for (code, c) in [(b'!', '\u{a0}'), (b'w', 'ש'), (b'x', 'ם')] {
        widths[usize::from(code - 32)] = (glyph(c).advance * 50.0).to_string();
    }
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /FirstChar 32 /LastChar 120 /Widths [{}] \
         /Encoding << /Type /Encoding /Differences [33 /space] >> /ToUnicode 6 0 R >>",
        widths.join(" ")
    );
    let map = stream("", to_unicode(&[("20", "0020"), ("21", "00A0"), ("77", "05E9"), ("78", "05DD")]).as_bytes());
    let bytes = custom_pdf("( ) Tj 1 0 0 1 25 700 Tm (!xw) Tj", font.as_bytes(), "", &[map]);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "שם\u{a0} ");
    for letter in ['ש', 'ם'] {
        let want = 25.0 + glyph(letter).origin.x;
        let got = character_origin(&report, letter).x;
        assert!((got - want).abs() < 0.01, "{letter}: at {got}, expected {want}");
    }
}

#[test]
fn actual_text_rescues_a_glyph_without_unicode() {
    // Identity-H with no ToUnicode or embedded font: CID 65535 has no character mapping.
    let font = b"<< /Type /Font /Subtype /Type0 /BaseFont /Unmapped /Encoding /Identity-H /DescendantFonts [6 0 R] >>";
    let descendant = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Unmapped /CIDSystemInfo << /Registry (Unknown) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /DW 500 >>".to_vec();
    let descriptor = b"<< /Type /FontDescriptor /FontName /Unmapped /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 >>".to_vec();
    let extra = [descendant, descriptor];
    let import = |content| import_with_report(&custom_pdf(content, font, "", &extra), &ImportOptions::default()).unwrap();
    assert!(plain(&import("3 Tr <FFFF> Tj")).is_empty(), "the fixture really has no usable mapping");
    assert_eq!(plain(&import("3 Tr /Span << /ActualText (AB) >> BDC <FFFFFFFF> Tj EMC")), "AB");
}

#[test]
fn actual_text_matches_embedded_glyph_identity_not_replacement() {
    let font = b"<< /Type /Font /Subtype /TrueType /BaseFont /SourceSans3-Regular /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R /FirstChar 120 /LastChar 121 /Widths [500 500] >>";
    let descriptor = b"<< /Type /FontDescriptor /FontName /SourceSans3-Regular /Flags 32 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>".to_vec();
    let data = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf");
    let bytes = custom_pdf("/Span << /ActualText (AB) >> BDC (xy) Tj EMC", font, "", &[descriptor, stream("", data)]);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "AB");
    assert!(!report.warnings.iter().any(|w| w.contains("differ from the installed font")), "{:?}", report.warnings);
}

#[test]
fn actual_text_nested_mask_interpretation_does_not_consume_page_owner() {
    let mask = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 600 800] /Group << /S /Transparency /CS /DeviceGray >> /Resources << /Font << /F 3 0 R >> >>",
        b"/Span << /ActualText (MASK) >> BDC BT /F 20 Tf 1 0 0 1 20 700 Tm (mask) Tj ET EMC 1 g 0 0 600 800 re f",
    );
    let bytes = custom_pdf(
        "/Span << /ActualText (AB) >> BDC /Mask gs (xy) Tj EMC",
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
        "/ExtGState << /Mask << /SMask << /S /Luminosity /G 6 0 R >> >> >>",
        &[mask],
    );
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "AB");
}

#[test]
fn actual_text_empty_span_keeps_following_position_without_slots() {
    for (content, baseline) in [
        ("(P) Tj /Span << /ActualText () >> BDC (xy) Tj EMC (CD) Tj", "(PxyCD) Tj"),
        ("/Span << /ActualText () >> BDC (xy) Tj EMC (CD) Tj", "(xyCD) Tj"),
    ] {
        let report = open_positioned(content);
        let ordinary = open_positioned(baseline);
        assert_eq!(plain(&report), if content.starts_with("(P)") { "PCD" } else { "CD" });
        for c in ['C', 'D'] {
            assert!((character_origin(&report, c) - character_origin(&ordinary, c)).hypot() < 0.05, "{content}: {c}");
        }
    }
}

#[test]
fn actual_text_waits_for_a_placeable_glyph() {
    let report = open("/Span << /ActualText (AB) >> BDC -1 0 0 1 20 700 Tm (x) Tj 1 0 0 1 20 660 Tm (y) Tj EMC (C) Tj");
    assert_eq!(plain(&report), "ABC");
}

#[test]
fn actual_text_stroke_does_not_restyle_ordinary_prefix() {
    let report = open("(P) Tj 2 Tr /Span << /ActualText (AB) >> BDC (xyzw) Tj EMC");
    assert_eq!(plain(&report), "PAB");
    for text in texts(&report) {
        for run in text.runs {
            assert_eq!(run.style.has_stroke(), !run.text.contains('P'), "{:?}", run.text);
        }
    }
}

#[test]
fn actual_text_vertical_column_keeps_replacement_once() {
    let font = b"<< /Type /Font /Subtype /Type0 /BaseFont /Vertical /Encoding /Identity-V /DescendantFonts [6 0 R] /ToUnicode 8 0 R >>";
    let descendant = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Vertical /CIDSystemInfo << /Registry (Unknown) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /DW 500 /DW2 [880 -1000] >>".to_vec();
    let descriptor = b"<< /Type /FontDescriptor /FontName /Vertical /Flags 4 /FontBBox [0 0 1000 1000] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 >>".to_vec();
    let map = stream("", b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 3 beginbfchar <0001> <0078> <0002> <0079> <0003> <0043> endbfchar endcmap end end");
    let extra = [descendant, descriptor, map];
    for (replacement, expected) in [("AB", "ABC"), ("", "C")] {
        let content = format!("/Span << /ActualText ({replacement}) >> BDC <00010002> Tj EMC <0003> Tj");
        let bytes = custom_pdf(&content, font, "", &extra);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(plain(&report), expected);
        let found = texts(&report);
        assert!(!found.is_empty(), "{replacement:?}: no type came in");
        assert!(found.iter().all(|text| text.vertical), "{replacement:?}: type that isn't vertical");
    }
    // Two columns take a word each.
    let content = "/Span << /ActualText (one two) >> BDC <00010002> Tj 100 0 Td <00010002> Tj EMC";
    let report = import_with_report(&custom_pdf(content, font, "", &extra), &ImportOptions::default()).unwrap();
    let columns: Vec<_> = texts(&report).iter().map(|text| (text.plain_text(), text.vertical)).collect();
    assert_eq!(columns, [("one ".to_string(), true), ("two".to_string(), true)]);
    // A see-through stroke that replaces an opaque fill is a column of its own over the filled one.
    let content = "/G gs 1 0 0 rg 0 0 1 RG 2 Tr /Span << /ActualText (AB) >> BDC <00010002> Tj EMC";
    let bytes = custom_pdf(content, font, "/ExtGState << /G << /ca 1 /CA 0.5 >> >>", &extra);
    let mut columns = vec![];
    import_with_report(&bytes, &ImportOptions::default()).unwrap().document.walk(|n| {
        if let NodeKind::Text(text) = &n.kind {
            columns.push((text.plain_text(), text.vertical, n.opacity, text.first_style().has_stroke()));
        }
    });
    assert_eq!(columns, [("AB".to_string(), true, 1.0, false), ("AB".to_string(), true, 128.0 / 255.0, true)]);
    // One over a glyph of the column alone is a column of that glyph's text, where the column draws the
    // glyph: how far down that is depends on the advances of the font that stands in for the file's.
    let drawn_at = |text: &TextObject, character: char| {
        let byte = text.plain_text().find(character).unwrap();
        let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
        text.xf * laid.glyphs.iter().find(|g| g.byte == byte).unwrap().xf * kurbo::Point::ORIGIN
    };
    for (modes, character) in [([2, 0], 'x'), ([0, 2], 'y')] {
        let [first, second] = modes;
        let content = format!("/G gs 1 0 0 rg 0 0 1 RG /Span << /ActualText (xy) >> BDC {first} Tr <0001> Tj {second} Tr <0002> Tj EMC");
        let bytes = custom_pdf(&content, font, "/ExtGState << /G << /ca 1 /CA 0.5 >> >>", &extra);
        let (mut columns, mut found) = (vec![], vec![]);
        import_with_report(&bytes, &ImportOptions::default()).unwrap().document.walk(|n| {
            if let NodeKind::Text(text) = &n.kind {
                columns.push((text.plain_text(), text.vertical, n.opacity, text.first_style().has_stroke()));
                found.push(text.clone());
            }
        });
        assert_eq!(columns, [("xy".to_string(), true, 1.0, false), (character.to_string(), true, 128.0 / 255.0, true)], "{content}");
        let (filled, stroked) = (drawn_at(&found[0], character), drawn_at(&found[1], character));
        assert!((stroked - filled).hypot() < 0.05, "{content}: the stroke at {stroked:?}, the glyph at {filled:?}");
        assert!(drawn_at(&found[0], 'y').y - drawn_at(&found[0], 'x').y > 5.0, "{content}: the glyphs are one below the other");
    }
    // Columns as long, of the same letters, are spaced alike: the space the first one ends with,
    // which no glyph draws, takes none of its length.
    let content = "/Span << /ActualText (AB AB) >> BDC <00010002> Tj 100 0 Td <00010002> Tj EMC";
    let report = import_with_report(&custom_pdf(content, font, "", &extra), &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["AB ", "AB"]);
    let tracking: Vec<f64> = texts(&report).iter().map(|text| text.first_style().tracking).collect();
    assert!((tracking[0] - tracking[1]).abs() < 1e-6, "{tracking:?}");
}

/// A column that ends with one space drawn, and whose text ends with three, is spaced as one whose
/// text ends with that space alone: the two that no glyph draws take none of its length. So too when
/// the font names the space a control character.
#[test]
fn a_columns_spacing_counts_only_the_end_spaces_its_glyphs_draw() {
    let data = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf");
    let face = vectorcraft_text::FontDb::global().find_postscript("SourceSans3-Regular").unwrap();
    let [a, b, space] = ['a', 'b', ' '].map(|c| face.glyph_for(c));
    let font = b"<< /Type /Font /Subtype /Type0 /BaseFont /SourceSans3-Regular /Encoding /Identity-V /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>";
    let descendant = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /SourceSans3-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity /DW 500 /DW2 [880 -1000] >>".to_vec();
    let descriptor = b"<< /Type /FontDescriptor /FontName /SourceSans3-Regular /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 8 0 R >>".to_vec();
    // The tracking of the first of two columns of `replacement`, `ab` and a space, then `ab`.
    let tracking = |replacement: &str, named: &str| {
        let map = format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 3 beginbfchar <{a:04X}> <0061> <{b:04X}> <0062> <{space:04X}> <{named}> endbfchar endcmap end end"
        );
        let extra = [descendant.clone(), descriptor.clone(), stream("", data), stream("", map.as_bytes())];
        let content = format!("/Span << /ActualText ({replacement}) >> BDC <{a:04X}{b:04X}{space:04X}> Tj 100 0 Td <{a:04X}{b:04X}> Tj EMC");
        let report = import_with_report(&custom_pdf(&content, font, "", &extra), &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), [replacement.trim_end_matches("ab"), "ab"], "{replacement:?} <{named}>");
        let first = &texts(&report)[0];
        assert!(first.vertical, "{replacement:?} <{named}>");
        first.first_style().tracking
    };
    let drawn = tracking("ab ab", "0020");
    for (replacement, named) in [("ab   ab", "0020"), ("ab ab", "0003"), ("ab   ab", "0003")] {
        let got = tracking(replacement, named);
        assert!((got - drawn).abs() < 1e-6, "{replacement:?} <{named}>: {got}, not {drawn}");
    }
}

/// The glyph id of `c` in Source Serif 4 and its advance in thousandths of an em. The fixtures
/// below embed that font under a name that isn't installed, so its glyphs go into a font kept with
/// the document.
fn kept_glyph(c: char) -> (u32, f64) {
    use skrifa::MetadataProvider;
    use skrifa::instance::{LocationRef, Size};
    let font = skrifa::FontRef::new(crate::tests::live_text::SOURCE_SERIF).unwrap();
    let glyph = font.charmap().map(c).unwrap();
    let advance = font.glyph_metrics(Size::unscaled(), LocationRef::default()).advance_width(glyph).unwrap();
    let em = font.metrics(Size::unscaled(), LocationRef::default()).units_per_em;
    (glyph.to_u32(), f64::from(advance) * 1000.0 / f64::from(em))
}

/// A page showing `content` in Source Serif 4 ([`kept_glyph`]) as a TrueType font with
/// WinAnsiEncoding.
fn kept_pdf(content: &str) -> Vec<u8> {
    kept_pdf_with(content, "", &[])
}

/// [`kept_pdf`], with these `resources` beside the font and `extra` objects from object 8 on.
fn kept_pdf_with(content: &str, resources: &str, extra: &[Vec<u8>]) -> Vec<u8> {
    let [font, descriptor, program] = kept_font();
    let mut objects = vec![descriptor, program];
    objects.extend_from_slice(extra);
    custom_pdf(content, &font, resources, &objects)
}

/// The font of [`kept_pdf`], its descriptor (object 6) and its font program (object 7).
fn kept_font() -> [Vec<u8>; 3] {
    let widths = (32u8..=126).map(|c| kept_glyph(char::from(c)).1.to_string()).collect::<Vec<_>>().join(" ");
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /SourceSerif9-Regular /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R /FirstChar 32 /LastChar 126 /Widths [{widths}] >>"
    );
    let descriptor = b"<< /Type /FontDescriptor /FontName /SourceSerif9-Regular /Flags 32 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>".to_vec();
    [font.into_bytes(), descriptor, stream("", &crate::tests::live_text::uninstalled_serif())]
}

/// A font that only a graphics state selects opens as type as one in the page's resources does: the type of
/// a Type 3 font with a ToUnicode map, and type in a font kept with the document.
#[test]
fn a_font_that_only_a_graphics_state_selects_opens_as_type() {
    let states = "/ExtGState << /G << /Font [8 0 R 20] >> >>";
    let type3 = super::text_placement::type3_with_to_unicode(8, 1000.0).into_iter().map(String::into_bytes).collect::<Vec<_>>();
    let [font, descriptor, program] = kept_font();
    let helvetica = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>";
    let kept = custom_pdf("/G gs (ab) Tj", helvetica, states, &[descriptor, program, font]);
    for (bytes, in_file_font) in [(kept_pdf_with("/G gs (ab) Tj", states, &type3), false), (kept, true)] {
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), ["ab"], "{:?}", report.warnings);
        assert_eq!(texts(&report)[0].file_fonts.is_some(), in_file_font, "{:?}", report.warnings);
        assert_no_outline(&report);
    }
}

/// Strokes over the glyphs of a span, apart from their fills, draw the replacement text again: in a
/// font kept with the document they are type too when they draw all of it, and outlines otherwise.
#[test]
fn a_stroke_apart_from_its_fill_draws_the_text_again_in_a_kept_font() {
    let open = |strokes: &str| {
        let content = format!("/Span << /ActualText (ab) >> BDC 0 Tr (ab) Tj /M gs 1 Tr 1 0 0 1 20 700 Tm {strokes} Tj EMC");
        import_with_report(&kept_pdf_with(&content, "/ExtGState << /M << /BM /Multiply >> >>", &[]), &ImportOptions::default()).unwrap()
    };
    let whole = open("(ab)");
    assert_eq!(lines(&whole), ["ab", "ab"], "{:?}", whole.warnings);
    assert_no_outline(&whole);

    let part = open("(a)");
    assert_eq!(lines(&part), ["ab"], "{:?}", part.warnings);
    assert!(path_ink(&part).is_some(), "the stroke over `a` is an outline");
}

/// A see-through stroke over the later glyphs of a span is type with their characters alone, each
/// where the file puts it, as those of the filled type below are: the kerning between them is kept.
#[test]
fn a_stroke_over_part_of_a_span_keeps_its_characters_in_place() {
    let content = "/G gs /Span << /ActualText (xabc) >> BDC 0 Tr (x) Tj 2 Tr [(a) -300 (b) 100 (c)] TJ EMC";
    let bytes = kept_pdf_with(content, "/ExtGState << /G << /ca 1 /CA 0.5 >> >>", &[]);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["xabc", "abc"], "{:?}", report.warnings);
    // From the origin of the `x` on, in points: 20-point type, kerned in thousandths of an em.
    let advance = |c: char| kept_glyph(c).1 * 0.02;
    let a = advance('x');
    let b = a + advance('a') + 6.0;
    let c = b + advance('b') - 2.0;
    for text in texts(&report) {
        let plain = text.plain_text();
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
        for (character, want) in [('a', a), ('b', b), ('c', c)] {
            let byte = plain.find(character).unwrap();
            let glyph = layout.glyphs.iter().find(|g| g.byte == byte).unwrap();
            let at = (text.xf * glyph.origin).x - 20.0;
            assert!((at - want).abs() < 0.05, "{character} of {plain:?} is {at} points on, not {want}");
        }
    }
}

/// A page showing `content` in Source Serif 4 ([`kept_glyph`]) written vertically (a Type 0 font,
/// Identity-V, glyph ids as CIDs), whose ToUnicode map names the glyphs of `a` and `b` both as `a`.
fn kept_vertical_pdf(content: &str) -> Vec<u8> {
    let mappings = format!("<{:04X}> <0061> <{:04X}> <0061>", kept_glyph('a').0, kept_glyph('b').0);
    kept_cid_pdf(content, "", "Identity-V", 2, &mappings)
}

fn kept_cid_pdf(content: &str, resources: &str, encoding: &str, mappings_count: usize, mappings: &str) -> Vec<u8> {
    kept_cid_pdf_with_program(content, resources, encoding, mappings_count, mappings, &crate::tests::live_text::uninstalled_serif())
}

fn kept_cid_pdf_with_program(content: &str, resources: &str, encoding: &str, mappings_count: usize, mappings: &str, program: &[u8]) -> Vec<u8> {
    let font =
        format!("<< /Type /Font /Subtype /Type0 /BaseFont /SourceSerif9-Regular /Encoding /{encoding} /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>");
    let descendant = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /SourceSerif9-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity /DW 1000 >>".to_vec();
    let descriptor = b"<< /Type /FontDescriptor /FontName /SourceSerif9-Regular /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 8 0 R >>".to_vec();
    let map = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange {mappings_count} beginbfchar {mappings} endbfchar endcmap end end"
    );
    let extra = [descendant, descriptor, stream("", program), stream("", map.as_bytes())];
    custom_pdf(content, font.as_bytes(), resources, &extra)
}

/// The space of a font kept with the document may have an outline, here that of a `W`. A see-through
/// stroke on it is an object of its own between the strokes at another opacity before and after it that
/// it touches, and one on such a space after a span is kept too. In the substitute font of an import
/// that keeps no fonts, the space shows nothing and has none. Two spaces in place of the one the file
/// draws may reach farther than its glyph, so the stroke after them stays over theirs; one in place of
/// one reaches no farther.
#[test]
fn a_stroke_on_a_space_with_an_outline_keeps_its_place_in_a_kept_font() {
    const HALF: f32 = 128.0 / 255.0;
    const QUARTER: f32 = 64.0 / 255.0;
    let (letter, space) = (kept_glyph('M').0, kept_glyph('W').0);
    let mappings = format!("<{letter:04X}> <004D> <{space:04X}> <0020>");
    let show = |state: &str, x: usize, glyph: u32| format!("/{state} gs 1 0 0 1 {x} 700 Tm <{glyph:04X}> Tj ");
    let states = "/ExtGState << /Q << /CA 0.25 /TK false >> /H << /CA 0.5 /TK false >> /O << /CA 1 /TK false >> >>";
    // Each type object of `content`: its opacity, its text and which characters it strokes.
    let stroked = |content: &str, embedded_fonts: bool| {
        let bytes = kept_cid_pdf(&format!("1 w 0 0 1 RG {content}"), states, "Identity-H", 2, &mappings);
        let report = import_with_report(&bytes, &ImportOptions { embedded_fonts, ..Default::default() }).unwrap();
        let mut stroked: Vec<(f32, String, Vec<usize>)> = vec![];
        report.document.walk(|node| {
            if let NodeKind::Text(t) = &node.kind {
                let strokes = t.runs.iter().flat_map(|r| r.text.chars().map(|_| r.style.has_stroke()));
                stroked.push((node.opacity, t.plain_text(), strokes.enumerate().filter(|(_, stroke)| *stroke).map(|(i, _)| i).collect()));
            }
        });
        stroked
    };
    let line = |opacity, text: &str, strokes| (opacity, text.to_string(), strokes);
    // One span draws them, since type after a span that its see-through stroke reaches starts a line.
    let shown = show("Q", 20, letter) + &show("H", 34, space) + &show("Q", 48, letter);
    let one_span = format!("1 j 2 Tr /Span << /ActualText (M M) >> BDC {shown}EMC");
    let want = [line(1.0, "M M", vec![]), line(QUARTER, "M", vec![0]), line(HALF, " ", vec![0]), line(QUARTER, "M", vec![0])];
    assert_eq!(stroked(&one_span, true), want, "{one_span}");
    let mut texts: Vec<String> = stroked(&one_span, false).into_iter().map(|(_, text, _)| text).collect();
    texts.dedup();
    assert_eq!(texts, ["M M"], "{one_span}");
    // The corners of the stroke before the space may reach the opaque one on it.
    let (span, after) = (show("H", 20, letter), show("O", 42, space));
    let after_span = format!("2 Tr /Span << /ActualText (M) >> BDC {span}EMC {after}0 Tr {}", show("O", 72, letter));
    let want = [line(1.0, "M M", vec![]), line(HALF, "M", vec![0]), line(1.0, " ", vec![0])];
    assert_eq!(stroked(&after_span, true), want, "{after_span}");
    // The glyphs set apart, and which characters the stroke of each object is over.
    let shown = show("Q", 20, letter) + &show("H", 50, space) + &show("Q", 80, letter);
    let apart = [(QUARTER, "M"), (QUARTER, "M"), (HALF, " ")];
    let two_spaces = [(QUARTER, "M"), (HALF, "  "), (QUARTER, "M")];
    for (text, want) in [("M M", apart), ("M  M", two_spaces)] {
        let content = format!("1 j 2 Tr /Span << /ActualText ({text}) >> BDC {shown}EMC");
        let over = stroked(&content, true).into_iter().filter(|(.., strokes)| !strokes.is_empty());
        let over: Vec<(f32, String)> = over
            .map(|(opacity, text, strokes)| (opacity, text.chars().enumerate().filter(|(i, _)| strokes.contains(i)).map(|(_, c)| c).collect()))
            .collect();
        assert_eq!(over, want.map(|(opacity, text)| (opacity, text.to_string())), "{content}");
    }
}

/// A visible glyph after an invisible one of a span, in a font kept with the document, takes the text where
/// it draws it. Where it is another character, at the place of the invisible one or apart from it, the
/// invisible type keeps the text and the visible glyph is an outline.
#[test]
fn a_visible_glyph_after_an_invisible_one_takes_the_text_it_draws_in_a_kept_font() {
    for (x, glyph, taken) in [(20, 'a', true), (200, 'a', true), (20, 'b', false), (200, 'b', false)] {
        let content = format!("/Span << /ActualText (a) >> BDC 3 Tr 1 0 0 1 20 700 Tm (a) Tj 0 Tr 1 0 0 1 {x} 700 Tm ({glyph}) Tj EMC");
        let report = import_with_report(&kept_pdf(&content), &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), ["a"], "{content}: {:?}", report.warnings);
        assert_eq!(!texts(&report)[0].first_style().fill.is_none(), taken, "{content}: the type is visible");
        assert_eq!(path_ink(&report).is_none(), taken, "{content}: an outline of the visible glyph");
        assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{content}: {:?}", report.warnings);
    }
    // The kept font holds no ligature, so one that is visible doesn't take the text either.
    let ligature = kept_glyph('\u{FB01}').0;
    let show = format!("1 0 0 1 20 700 Tm <{ligature:04X}> Tj");
    let content = format!("/Span << /ActualText (fi) >> BDC 3 Tr {show} 0 Tr {show} EMC");
    let bytes = kept_cid_pdf(&content, "", "Identity-H", 1, &format!("<{ligature:04X}> <00660069>"));
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["fi"], "{:?}", report.warnings);
    assert!(path_ink(&report).is_some(), "the visible ligature is an outline");
}

/// A visible glyph farther left on the same baseline comes in as an outline when it draws only part
/// of the replacement. The invisible type keeps the whole text.
#[test]
fn a_visible_glyph_that_draws_only_part_of_the_replacement_leaves_it_in_invisible_type() {
    let content = "/Span << /ActualText (AB) >> BDC 3 Tr 1 0 0 1 200 700 Tm (A) Tj 0 Tr 1 0 0 1 20 700 Tm (B) Tj EMC";
    let report = import_with_report(&kept_pdf(content), &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["AB"], "{:?}", report.warnings);
    assert!(texts(&report)[0].first_style().fill.is_none());
    assert!(path_ink(&report).is_some_and(|ink| ink.x0 < 100.0), "the visible B is an outline");
}

/// A painted ordinary space on the line of the invisible type, after it, before it or back over it, doesn't
/// take the replacement away from that type, and the visible letter after the space is an outline.
#[test]
fn a_painted_space_on_the_invisible_line_leaves_the_replacement_there_in_a_kept_font() {
    for (replacement, show) in
        [("A", "3 Tr (A) Tj 0 Tr ( B) Tj"), ("A", "0 Tr ( ) Tj 3 Tr (A) Tj 0 Tr (B) Tj"), ("i", "3 Tr (i) Tj 0 Tr 1 0 0 1 20 700 Tm ( B) Tj")]
    {
        let content = format!("/Span << /ActualText ({replacement}) >> BDC {show} EMC");
        let report = import_with_report(&kept_pdf(&content), &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), [replacement], "{content}: {:?}", report.warnings);
        assert!(texts(&report)[0].first_style().fill.is_none(), "{content}: the type is invisible");
        assert!(path_ink(&report).is_some(), "{content}: the visible B is an outline");
        assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{content}: {:?}", report.warnings);
    }
}

/// Visible glyphs that draw only the start of the replacement are outlines also where the invisible glyph
/// comes after them. The invisible type keeps the whole text.
#[test]
fn visible_glyphs_before_an_invisible_one_leave_the_replacement_to_it_in_a_kept_font() {
    let content = "/Span << /ActualText (ABC) >> BDC 0 Tr (AB) Tj 3 Tr 0 -100 Td (C) Tj EMC";
    let report = import_with_report(&kept_pdf(content), &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["ABC"], "{:?}", report.warnings);
    assert!(texts(&report)[0].first_style().fill.is_none());
    let second = 20.0 + kept_glyph('A').1 * 0.02;
    assert!(path_ink(&report).is_some_and(|ink| ink.x0 < second && ink.x1 > second), "the visible A and B are outlines");
    assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
}

/// A space drawn with the outline of a W counts toward the replacement. The visible line takes the text
/// when it includes the space. Otherwise the invisible line keeps the text and both marks are outlines.
#[test]
fn a_space_with_an_outline_must_match_the_replacement_in_a_kept_font() {
    let (letter, space) = (kept_glyph('A').0, kept_glyph('W').0);
    let mappings = format!("<{letter:04X}> <0041> <{space:04X}> <0020>");
    for (replacement, taken) in [("A", false), ("A ", true)] {
        let content =
            format!("/Span << /ActualText ({replacement}) >> BDC 3 Tr <{letter:04X}> Tj 0 Tr 1 0 0 1 20 600 Tm <{letter:04X}{space:04X}> Tj EMC");
        let bytes = kept_cid_pdf(&content, "", "Identity-H", 2, &mappings);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), [replacement], "{content}: {:?}", report.warnings);
        assert_eq!(!texts(&report)[0].first_style().fill.is_none(), taken, "{content}: the type is visible");
        if taken {
            assert_no_outline(&report);
        } else {
            assert!(path_ink(&report).is_some_and(|ink| ink.x0 < 30.0 && ink.x1 > 45.0), "{content}: both visible glyphs are outlines");
        }
    }
}

/// When a nonbreaking space has an outline, the visible glyphs take the replacement that includes both kinds of space.
#[test]
fn an_ordinary_space_counts_alongside_a_space_with_an_outline() {
    let [letter, inked, blank] = ['A', 'W', ' '].map(|c| kept_glyph(c).0);
    let mappings = format!("<{letter:04X}> <0041> <{inked:04X}> <00A0> <{blank:04X}> <0020>");
    let replacement = "A\u{00A0} A";
    let content = format!(
        "/Span << /ActualText {} >> BDC 3 Tr <{letter:04X}> Tj 0 Tr 1 0 0 1 20 600 Tm <{letter:04X}{inked:04X}{blank:04X}{letter:04X}> Tj EMC",
        utf16(replacement)
    );
    let bytes = kept_cid_pdf(&content, "", "Identity-H", 3, &mappings);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), [replacement], "{:?}", report.warnings);
    assert!(!texts(&report)[0].first_style().fill.is_none());
    assert_no_outline(&report);
}

/// A painted blank claims its character in the kept font. The later outline for that character
/// comes in as a path, and the invisible line keeps the replacement.
#[test]
fn a_painted_blank_claims_its_character_before_a_visible_glyph() {
    let [letter, blank] = ['A', ' '].map(|c| kept_glyph(c).0);
    let mappings = format!("<{letter:04X}> <0041> <{blank:04X}> <0041>");
    let content = format!("/Span << /ActualText (A) >> BDC 3 Tr <{letter:04X}> Tj 0 Tr 1 0 0 1 20 600 Tm <{blank:04X}{letter:04X}> Tj EMC");
    let bytes = kept_cid_pdf(&content, "", "Identity-H", 2, &mappings);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["A"], "{:?}", report.warnings);
    assert!(texts(&report)[0].first_style().fill.is_none());
    assert!(path_ink(&report).is_some(), "the visible A is an outline");
}

/// An unmapped glyph with ink comes in as an outline. The invisible type keeps the replacement even
/// when the mapped visible glyph spells the whole replacement.
#[test]
fn an_unmapped_visible_glyph_leaves_the_replacement_in_invisible_type() {
    let letter = kept_glyph('A').0;
    // Source Serif 4 draws a slashed zero at glyph 427 without a character mapping.
    let unmapped = 427;
    let mappings = format!("<{letter:04X}> <0041>");
    let content = format!("/Span << /ActualText (A) >> BDC 3 Tr <{letter:04X}> Tj 0 Tr 1 0 0 1 20 600 Tm <{letter:04X}{unmapped:04X}> Tj EMC");
    let bytes = kept_cid_pdf(&content, "", "Identity-H", 1, &mappings);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["A"], "{:?}", report.warnings);
    assert!(texts(&report)[0].first_style().fill.is_none());
    assert!(path_ink(&report).is_some_and(|ink| ink.x0 < 30.0 && ink.x1 > 45.0), "both visible glyphs are outlines");
}

/// The invisible type keeps the replacement where a visible glyph of a kept font and one of a Type 3 font
/// spell it together: the first comes in as an outline and the second as its art.
#[test]
fn a_mixed_font_visible_line_leaves_the_replacement_in_invisible_type() {
    let content = "/Span << /ActualText (Ab) >> BDC 3 Tr (Ab) Tj 0 Tr 1 0 0 1 20 600 Tm (A) Tj \
                   /G gs 1 0 0 1 200 600 Tm (b) Tj EMC";
    let type3 = super::text_placement::type3_with_to_unicode(8, 1000.0).into_iter().map(String::into_bytes).collect::<Vec<_>>();
    let bytes = kept_pdf_with(content, "/ExtGState << /G << /Font [8 0 R 20] >> >>", &type3);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["Ab"], "{:?}", report.warnings);
    assert!(texts(&report)[0].first_style().fill.is_none());
    assert!(path_ink(&report).is_some_and(|ink| ink.x0 < 30.0 && ink.x1 > 200.0), "the outline and Type 3 art both stay");
}

/// The invisible glyph keeps the replacement when the kept font already holds another glyph for its character.
/// The visible glyph of the span comes in as an outline, also after a painted blank that conflicts first:
/// the replacement is lost when the glyphs after that blank aren't looked at.
#[test]
fn a_conflicting_visible_glyph_leaves_the_replacement_in_invisible_type() {
    let [a, b, blank] = ['a', 'b', ' '].map(|c| kept_glyph(c).0);
    let mappings = format!("<{a:04X}> <0061> <{b:04X}> <0061> <{blank:04X}> <0061>");
    let show = format!("1 0 0 1 200 600 Tm <{b:04X}> Tj");
    for first in [String::new(), format!("1 0 0 1 20 500 Tm <{blank:04X}> Tj")] {
        let content = format!("<{a:04X}> Tj /Span << /ActualText (a) >> BDC 3 Tr {show} 0 Tr {first} {show} EMC");
        let bytes = kept_cid_pdf(&content, "", "Identity-H", 3, &mappings);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), ["a", "a"], "{content}: {:?}", report.warnings);
        let invisible: Vec<_> = texts(&report).iter().map(|text| text.first_style().fill.is_none()).collect();
        assert_eq!(invisible, [false, true], "{content}");
        assert!(path_ink(&report).is_some_and(|ink| ink.x0 > 150.0), "{content}: the visible glyph of the span is an outline");
    }
}

#[test]
fn an_unwritable_visible_glyph_leaves_the_replacement_in_invisible_type() {
    let source = crate::tests::live_text::uninstalled_serif();
    let font = skrifa::FontRef::new(&source).unwrap();
    // At 48 units per em, A still fits the kept font, but the wider W exceeds its coordinate limit.
    let mut head = font.table_data(skrifa::Tag::new(b"head")).unwrap().as_bytes().to_vec();
    head[18..20].copy_from_slice(&48u16.to_be_bytes());
    let program = vectorcraft_text::test_fonts::with_tables(&source, &[(b"head", Some(head))]).unwrap();
    let [a, w] = ['A', 'W'].map(|c| kept_glyph(c).0);
    let mappings = format!("<{a:04X}> <0041> <{w:04X}> <0057>");
    let show = format!("1 0 0 1 20 600 Tm <{w:04X}> Tj");
    let content = format!("/F 4 Tf <{a:04X}> Tj /Span << /ActualText (W) >> BDC 3 Tr {show} 0 Tr {show} EMC");
    let bytes = kept_cid_pdf_with_program(&content, "", "Identity-H", 2, &mappings, &program);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["A", "W"], "{:?}", report.warnings);
    assert!(texts(&report)[1].first_style().fill.is_none());
    assert!(path_ink(&report).is_some(), "the visible W is an outline");
    // Without the invisible W the line has no type that could draw another glyph.
    let content = format!("/F 4 Tf <{a:04X}> Tj /Span << /ActualText (W) >> BDC {show} EMC");
    let bytes = kept_cid_pdf_with_program(&content, "", "Identity-H", 2, &mappings, &program);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["A"], "{:?}", report.warnings);
    assert!(path_ink(&report).is_some(), "the only W is an outline");
}

/// The visible glyphs of a span take the replacement only when the kept fonts have room for all their
/// new characters together. Otherwise the invisible type keeps it and they come in as outlines.
#[test]
fn visible_glyphs_past_the_glyph_limit_leave_the_replacement_in_invisible_type() {
    use crate::import_fonts::TEST_MAX_GLYPHS;

    let most = TEST_MAX_GLYPHS.get();
    // The text drawn before the span, the replacement, the most glyphs, and whether the visible glyphs take it.
    for (before, replacement, max, taken) in
        [("", "AB", 1, false), ("", "ABA", 2, true), ("C", "AB", 2, false), ("C", "AB", 3, true), ("AB", "AB", 2, true)]
    {
        let content = format!(
            "({before}) Tj /Span << /ActualText ({replacement}) >> BDC 3 Tr 1 0 0 1 20 600 Tm ({replacement}) Tj 0 Tr 1 0 0 1 20 500 Tm ({replacement}) Tj EMC"
        );
        TEST_MAX_GLYPHS.set(max);
        // On this thread, which has the lowered limit.
        let report = crate::import::read(&kept_pdf(&content), &ImportOptions::default());
        TEST_MAX_GLYPHS.set(most);
        let report = report.unwrap();
        let case = format!("{before} {replacement} {max}: {:?}", report.warnings);
        let texts = texts(&report);
        let span = texts.last().unwrap();
        assert_eq!(span.plain_text(), replacement, "{case}");
        assert_eq!(!span.first_style().fill.is_none(), taken, "{case}: the type is visible");
        assert_eq!(path_ink(&report).is_none(), taken, "{case}: outlines of the visible glyphs");
    }
}

/// Visible glyphs in a kept font take the whole replacement, even when they appear on separate lines.
#[test]
fn visible_lines_take_the_replacement_from_one_invisible_line_in_a_kept_font() {
    let content = "/Span << /ActualText (AB) >> BDC 3 Tr (AB) Tj 0 Tr 1 0 0 1 20 700 Tm (A) Tj 0 -100 Td (B) Tj EMC";
    let report = import_with_report(&kept_pdf(content), &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["A", "B"], "{:?}", report.warnings);
    let invisible: Vec<_> = texts(&report).iter().map(|text| text.first_style().fill.is_none()).collect();
    assert_eq!(invisible, [false, false]);
    assert_no_outline(&report);
}

/// Invisible type keeps the replacement when the visible glyphs cannot draw it and the Type 3 artwork comes in on another line.
#[test]
fn invisible_type_keeps_the_replacement_with_type3_art_on_another_line() {
    let content = "/Span << /ActualText (AB) >> BDC 3 Tr (AB) Tj 0 Tr 1 0 0 1 200 650 Tm (C) Tj \
                   /G gs 1 0 0 1 20 600 Tm (b) Tj EMC";
    let type3 = super::text_placement::type3_with_to_unicode(8, 1000.0).into_iter().map(String::into_bytes).collect::<Vec<_>>();
    let bytes = kept_pdf_with(content, "/ExtGState << /G << /Font [8 0 R 20] >> >>", &type3);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["AB"], "{:?}", report.warnings);
    assert!(texts(&report)[0].first_style().fill.is_none());
    assert!(path_ink(&report).is_some_and(|ink| ink.x0 < 100.0), "the Type 3 glyph comes in as art");
}

/// After a change of blend mode, strokes over some glyphs of a filled span in a font kept with the document
/// are outlines without the glyph conflict warning, since the font has those glyphs. A space that the font
/// draws with an outline, here that of a `W`, counts as one of them: a stroke on it alone stays, and strokes
/// over the letters alone are not over all of the text.
#[test]
fn strokes_apart_from_the_fill_of_a_span_go_over_a_space_with_an_outline_in_a_kept_font() {
    let (letter, space) = (kept_glyph('M').0, kept_glyph('W').0);
    let mappings = format!("<{letter:04X}> <004D> <{space:04X}> <0020>");
    let show = |x: usize, glyph: u32| format!("1 0 0 1 {x} 700 Tm <{glyph:04X}> Tj ");
    let (first, second, last) = (show(20, letter), show(40, space), show(60, letter));
    // Where the outlines of the strokes start, if any come in.
    for (strokes, types, starts) in [
        (second.clone(), 1, Some(38.0..50.0)),
        (first.clone(), 1, Some(18.0..30.0)),
        (format!("{first}{last}"), 1, Some(18.0..30.0)),
        (format!("{first}{second}{last}"), 2, None),
    ] {
        let content = format!("/Span << /ActualText (M M) >> BDC 0 Tr {first}{second}{last}/M gs 1 Tr {strokes}EMC");
        let bytes = kept_cid_pdf(&content, "/ExtGState << /M << /BM /Multiply >> >>", "Identity-H", 2, &mappings);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), vec!["M M"; types], "{content}: {:?}", report.warnings);
        assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{content}: {:?}", report.warnings);
        let left = path_ink(&report).map(|ink| ink.x0);
        assert_eq!(left.map(|x| starts.as_ref().is_some_and(|starts| starts.contains(&x))), starts.as_ref().map(|_| true), "{content}: {left:?}");
    }
}

/// Blend changes separate the fills at (20, 700) and (20, 600) from each other and from the strokes.
/// The stroke over A stays type on its own and with B in the same text object. B's stroke stays an outline over its fill.
#[test]
fn strokes_over_a_later_outlined_glyph_stay_outlines_in_a_kept_font() {
    let (a, b) = (kept_glyph('A').0, kept_glyph('B').0);
    let mappings = format!("<{a:04X}> <0041> <{b:04X}> <0042>");
    let states = "/ExtGState << /M << /BM /Multiply /TK false >> /S << /BM /Screen /TK false >> >>";
    let first = format!("1 0 0 1 20 700 Tm <{a:04X}> Tj ");
    let second = format!("1 0 0 1 20 600 Tm <{b:04X}> Tj ");
    let both = format!("{first}{second}");
    for (strokes, stroke_a, stroke_b) in [(first.as_str(), true, false), (second.as_str(), false, true), (both.as_str(), true, true)] {
        let content = format!("0 0 1 RG /Span << /ActualText (A) >> BDC 0 Tr {first}/S gs {second}ET /M gs BT /F 20 Tf 1 Tr {strokes}EMC");
        let bytes = kept_cid_pdf(&content, states, "Identity-H", 2, &mappings);
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        assert_eq!(lines(&report), vec!["A"; 1 + usize::from(stroke_a)], "{content}: {:?}", report.warnings);
        assert_eq!(texts(&report).iter().filter(|t| t.first_style().has_stroke()).count(), usize::from(stroke_a), "{content}");
        let mut paths = Vec::new();
        report.document.walk(|node| {
            let (fill, stroke) = (node.appearance.has_drawn_fill(), node.appearance.has_drawn_stroke());
            if matches!(node.kind, NodeKind::Path { .. }) && (fill || stroke) {
                let bounds = node.geometric_bounds().unwrap();
                assert!((195.0..205.0).contains(&bounds.y1), "{content}: B's outline at y 200: {bounds:?}");
                paths.push((fill, stroke));
            }
        });
        let expected = [(true, false), (false, true)];
        assert_eq!(paths, expected[..1 + usize::from(stroke_b)], "{content}");
    }
}

/// Two filled spaces in place of the one the file draws with an outline may reach farther than its
/// glyph, but not back over the letters far before them: an opaque stroke there still goes over the
/// see-through one it touches.
#[test]
fn spaces_with_an_outline_far_from_a_stroke_do_not_keep_it_on_the_line() {
    let (letter, space) = (kept_glyph('M').0, kept_glyph('W').0);
    let mappings = format!("<{letter:04X}> <004D> <{space:04X}> <0020>");
    let states = "/ExtGState << /H << /CA 0.5 /TK false >> /O << /CA 1 /TK false >> >>";
    let show = |state: &str, x: usize, glyph: u32| format!("/{state} gs 1 0 0 1 {x} 700 Tm <{glyph:04X}> Tj ");
    let in_span = |text: &str, shown: &str| format!("/Span << /ActualText ({text}) >> BDC {shown}EMC ");
    let touching = in_span("MM", &(show("H", 20, letter) + &show("O", 34, letter)));
    let filled = in_span("M", &show("O", 110, letter)) + &in_span("  ", &show("O", 185, space));
    let bytes = kept_cid_pdf(&format!("1 j 1 w 0 0 1 RG 2 Tr {touching}0 Tr {filled}"), states, "Identity-H", 2, &mappings);
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    let mut strokes: Vec<(f32, String)> = vec![];
    report.document.walk(|node| {
        if let NodeKind::Text(t) = &node.kind {
            let stroked: String = t.runs.iter().filter(|r| r.style.has_stroke()).map(|r| r.text.as_str()).collect();
            // The space read from the gap after a letter goes with it.
            strokes.extend((!stroked.is_empty()).then(|| (node.opacity, stroked.trim_end().to_string())));
        }
    });
    assert_eq!(strokes, [(128.0 / 255.0, "M".to_string()), (1.0, "M".to_string())], "{:?}", report.warnings);
}

/// The union of the bounds of the paths `report` imported that draw.
fn path_ink(report: &ImportReport) -> Option<kurbo::Rect> {
    let mut ink: Option<kurbo::Rect> = None;
    report.document.walk(|node| {
        if matches!(node.kind, NodeKind::Path { .. })
            && (node.appearance.has_drawn_fill() || node.appearance.has_drawn_stroke())
            && let Some(b) = node.geometric_bounds()
        {
            ink = Some(ink.map_or(b, |i| i.union(b)));
        }
    });
    ink
}

/// `report` imported no outline, also none without paint.
fn assert_no_outline(report: &ImportReport) {
    report.document.walk(|node| {
        let outline = node.path_data().and_then(|p| p.bounds());
        assert_eq!(outline, None, "an outline came in: {:?}", node.kind);
    });
}

/// `bytes` imported as type and as outlines: the type came in as the outlines of every glyph, where
/// the file draws them, with the glyph conflict warning.
fn assert_kept_as_outlines(bytes: &[u8]) {
    let report = import_with_report(bytes, &ImportOptions::default()).unwrap();
    assert!(texts(&report).is_empty(), "no type: {:?}", plain(&report));
    assert!(report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
    let reference = import_with_report(bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
    let (got, want) = (path_ink(&report).unwrap(), path_ink(&reference).unwrap());
    let off = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
    assert!(off < 0.25, "{got:?} is {off} pt from the file's {want:?}");
}

/// In a font kept with the document, each line of a span whose glyphs draw its ActualText holds the
/// characters they draw, so all of them stay type in that font.
#[test]
fn a_span_over_two_lines_stays_type_in_a_kept_font() {
    let bytes = kept_pdf("/Span << /ActualText (ab) >> BDC (a) Tj 0 -100 Td (b) Tj EMC (c) Tj");
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert_eq!(lines(&report), ["a", "bc"]);
    for text in texts(&report) {
        assert!(text.file_fonts.is_some(), "{:?} in the kept font", text.plain_text());
    }
    assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
}

/// The lines of a span in an installed font draw their parts of its ActualText, so those in a font kept
/// with the document before and after them stay type in that font, also where the installed one draws its
/// part with a glyph for another character. So does the installed one at the end of the span.
#[test]
fn a_line_in_an_installed_font_leaves_the_other_lines_of_a_span_type_in_a_kept_font() {
    let installed = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec();
    let kept = "0 -100 Td /F 20 Tf";
    let other = "0 -100 Td /I gs";
    for (content, want) in [
        (format!("/Span << /ActualText (ab) >> BDC /I gs (a) Tj {kept} (b) Tj EMC (c) Tj"), vec![("a", false), ("bc", true)]),
        (format!("/Span << /ActualText (ab) >> BDC (a) Tj {other} (b) Tj EMC"), vec![("a", true), ("b", false)]),
        (format!("/Span << /ActualText (abc) >> BDC (a) Tj {other} (b) Tj {kept} (c) Tj EMC"), vec![("a", true), ("b", false), ("c", true)]),
        (format!("/Span << /ActualText (ab) >> BDC /I gs (A) Tj {kept} (b) Tj EMC"), vec![("a", false), ("b", true)]),
    ] {
        let bytes = kept_pdf_with(&content, "/ExtGState << /I << /Font [8 0 R 20] >> >>", std::slice::from_ref(&installed));
        let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
        let got: Vec<(String, bool)> = texts(&report).iter().map(|text| (text.plain_text(), text.file_fonts.is_some())).collect();
        let want: Vec<(String, bool)> = want.into_iter().map(|(text, kept)| (text.to_string(), kept)).collect();
        assert_eq!(got, want, "{content}: {:?}", report.warnings);
        assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{content}: {:?}", report.warnings);
        assert_no_outline(&report);
    }
}

/// An invisible glyph on a line of its own holds its part of the ActualText as type, so a later line of the
/// span in a font kept with the document stays type in that font. The invisible glyph is in an installed font
/// or in the kept one, after a line in a Type 3 font.
#[test]
fn an_invisible_line_leaves_a_later_line_of_a_span_type_in_a_kept_font() {
    let mut fonts = super::text_placement::type3_with_to_unicode(8, 1000.0).into_iter().map(String::into_bytes).collect::<Vec<_>>();
    fonts.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec());
    let states = "/ExtGState << /G << /Font [8 0 R 20] >> /I << /Font [14 0 R 20] >> >>";
    for unseen in ["/I gs", "/F 20 Tf"] {
        let content = format!("/Span << /ActualText (abc) >> BDC /G gs (a) Tj 3 Tr {unseen} 0 -100 Td (b) Tj 0 Tr 0 -100 Td /F 20 Tf (c) Tj EMC");
        let report = import_with_report(&kept_pdf_with(&content, states, &fonts), &ImportOptions::default()).unwrap();
        let last: Vec<bool> = texts(&report).iter().filter(|text| text.plain_text() == "c").map(|text| text.file_fonts.is_some()).collect();
        assert_eq!(last, [true], "{content}: {:?}, {:?}", lines(&report), report.warnings);
        assert!(!report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{content}: {:?}", report.warnings);
    }
}

/// In a font kept with the document, a glyph of a span drawn on a line after the one its
/// ActualText went to (it goes to the glyphs before art drawn within the span) draws characters on
/// that earlier line: type on its own line couldn't draw it, so that line comes in as outlines, type
/// after the span included.
#[test]
fn a_spans_glyph_on_a_later_line_keeps_its_outline_in_a_kept_font() {
    assert_kept_as_outlines(&kept_pdf("/Span << /ActualText (ab) >> BDC (a) Tj ET 20 650 5 5 re f BT /F 20 Tf 1 0 0 1 20 600 Tm (b) Tj EMC (c) Tj"));
}

#[test]
fn a_tagged_ligature_stays_as_outlines_when_the_kept_font_has_only_its_letters() {
    let f = kept_glyph('f').0;
    let i = kept_glyph('i').0;
    let ligature = kept_glyph('\u{FB01}').0;
    let mappings = format!("<{f:04X}> <0066> <{i:04X}> <0069> <{ligature:04X}> <00660069>");
    let content = format!("<{f:04X}{i:04X}> Tj 0 -60 Td /Span << /ActualText (fi) >> BDC <{ligature:04X}> Tj EMC");
    let report = import_with_report(&kept_cid_pdf(&content, "", "Identity-H", 3, &mappings), &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "fi", "only the separate letters stay editable");
    assert!(report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
    assert!(path_ink(&report).is_some(), "the ligature keeps its ink");
}

/// A span whose ActualText names a letter its glyphs never draw goes on, after a line break, with
/// only a blank glyph: the line its ActualText went to comes in as outlines, while type after the
/// span on the later line, which holds none of the ActualText, stays type.
#[test]
fn undrawn_actual_text_outlines_only_its_own_line_in_a_kept_font() {
    let report =
        import_with_report(&kept_pdf("/Span << /ActualText (ab) >> BDC (a) Tj 0 -40 Td ( ) Tj EMC (c) Tj"), &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "c", "the later line stays type");
    assert!(report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
    assert!(path_ink(&report).is_some(), "the first line's outlines");
}

/// A line whose only glyph is a space under ActualText naming a letter, in a font kept with the
/// document, draws nothing in the file: it comes in as nothing, with the glyph conflict warning,
/// instead of as type that draws the letter. The line before it stays type.
#[test]
fn a_blank_glyph_under_actual_text_naming_a_letter_draws_nothing_in_a_kept_font() {
    let report = import_with_report(&kept_pdf("(a) Tj 0 -40 Td /Span << /ActualText (a) >> BDC ( ) Tj EMC"), &ImportOptions::default()).unwrap();
    assert_eq!(plain(&report), "a", "only the first line is type");
    assert!(report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
    assert_no_outline(&report);
}

#[test]
fn unpainted_replacement_glyphs_do_not_supply_ink() {
    let bytes = kept_pdf("/Span << /ActualText (a) >> BDC ( ) Tj 3 Tr (a) Tj EMC");
    let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
    assert!(texts(&report).is_empty(), "the visible artwork is blank");
    assert!(report.warnings.iter().any(|w| w == crate::CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
    assert_no_outline(&report);
}

#[test]
fn a_leading_blank_does_not_move_the_first_painted_actual_text_character() {
    let options = ImportOptions::default();
    let reference = import_with_report(&kept_pdf("( ab) Tj"), &options).unwrap();
    let tagged = import_with_report(&kept_pdf("/Span << /ActualText (ab) >> BDC ( ab) Tj EMC"), &options).unwrap();
    assert_eq!(plain(&tagged), "ab");
    let distance = (character_origin(&reference, 'a') - character_origin(&tagged, 'a')).hypot();
    assert!(distance < 0.05, "the first painted glyph moved {distance} pt");
}

/// `TJ` adjustments between the glyphs of a span whose ActualText names their characters, in a
/// font kept with the document, space the type as they do without the span: each character takes
/// its own spacing.
#[test]
fn spacing_within_a_matching_span_is_kept_in_a_kept_font() {
    // The tracking after `a` and after `b`, which places `b` and `c` (the tracking after the last
    // character places nothing).
    let tracking = |content: &str| {
        let report = import_with_report(&kept_pdf(content), &ImportOptions::default()).unwrap();
        let texts = texts(&report);
        assert_eq!(texts.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["abc"], "{content}");
        assert!(texts.iter().all(|t| t.file_fonts.is_some()), "{content}: in the kept font");
        texts.iter().flat_map(|t| &t.runs).flat_map(|r| r.text.chars().map(|_| r.style.tracking)).take(2).collect::<Vec<f64>>()
    };
    let untagged = tracking("[(a) -60 (b) -150 (c)] TJ");
    assert!(untagged.len() == 2 && (untagged[1] - untagged[0]).abs() > 50.0, "the adjustments differ: {untagged:?}");
    let tagged = tracking("/Span << /ActualText (abc) >> BDC [(a) -60 (b) -150 (c)] TJ EMC");
    assert!(tagged.len() == untagged.len(), "{tagged:?}");
    for (t, u) in tagged.iter().zip(&untagged) {
        assert!((t - u).abs() < 5.0, "{tagged:?} within the span, {untagged:?} without it");
    }
}

/// A vertical line in a font kept with the document that the kept font can't draw (two glyphs for
/// one character, or a span's glyph for another character than its ActualText names) comes in as
/// the outlines of its upright glyphs, filled, or filled and stroked.
#[test]
fn a_vertical_line_the_kept_font_cannot_draw_keeps_its_outlines() {
    let (a, b) = (kept_glyph('a').0, kept_glyph('b').0);
    // The union of the bounds of the paths filled, and of those stroked.
    let painted = |bytes: &[u8]| {
        let report = import_with_report(bytes, &ImportOptions::default()).unwrap();
        let (mut filled, mut stroked): (Option<kurbo::Rect>, Option<kurbo::Rect>) = (None, None);
        report.document.walk(|node| {
            if let (NodeKind::Path { .. }, Some(b)) = (&node.kind, node.geometric_bounds()) {
                if node.appearance.fill().is_some() {
                    filled = Some(filled.map_or(b, |f| f.union(b)));
                }
                if node.appearance.stroke().is_some() {
                    stroked = Some(stroked.map_or(b, |s| s.union(b)));
                }
            }
        });
        (filled, stroked)
    };
    for mode in ["0", "2"] {
        for content in [format!("{mode} Tr <{a:04X}{b:04X}> Tj"), format!("{mode} Tr /Span << /ActualText (b) >> BDC <{a:04X}> Tj EMC")] {
            let bytes = kept_vertical_pdf(&format!("0 0 1 RG 1 w {content}"));
            assert_kept_as_outlines(&bytes);
            let report = import_with_report(&bytes, &ImportOptions::default()).unwrap();
            let all = path_ink(&report);
            let (filled, stroked) = painted(&bytes);
            let close = |a: Option<kurbo::Rect>, b: Option<kurbo::Rect>| match (a, b) {
                (Some(a), Some(b)) => (a.x0 - b.x0).abs().max((a.x1 - b.x1).abs()).max((a.y0 - b.y0).abs()).max((a.y1 - b.y1).abs()) < 0.01,
                (a, b) => a == b,
            };
            assert!(close(filled, all), "{content}: every glyph filled: {filled:?} of {all:?}");
            let want = if mode == "2" { all } else { None };
            assert!(close(stroked, want), "{content}: every glyph stroked as the file strokes it, or none: {stroked:?} of {want:?}");
        }
    }
}
