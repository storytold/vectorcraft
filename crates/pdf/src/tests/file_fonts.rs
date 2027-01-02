//! Type in a font the PDF carries for a family that isn't installed keeps the file's glyphs and
//! their places until its text is edited ([`vectorcraft_doc::FileFonts`]): drawn as it is in the
//! same PDF whose font is installed, saved and read back so, and in the substitute once edited.

use craft::pdf::write::backend as krilla;
use krilla::geom::Point as KPoint;
use krilla::page::PageSettings;
use krilla::text::{Font, GlyphId, KrillaGlyph, TextDirection};
use kurbo::{Point, Rect, Shape};
use vectorcraft_doc::{Document, FILE_FONT_MIME, TextObject};
use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
use vectorcraft_text::test_fonts::{with_fs_type, with_tables};
use vectorcraft_text::{FontDb, FontMatch, MAX_LIGATURE_CHARS};

use crate::tests::actual_text::{custom_pdf, stream};
use crate::tests::live_text::{SOURCE_SERIF, outlines, renamed, texts, uninstalled_serif};
use crate::*;

/// Type set in the font its file carries overprints as the file sets it. On a page with a shading that can't be
/// read, all objects knock out, and that type does too.
#[test]
fn type_in_a_file_font_knocks_out_where_the_overprint_cant_be_read() {
    let program = uninstalled_serif();
    let widths = ["500"; 26].join(" ");
    let font = format!(
        "<< /Type /Font /Subtype /TrueType /BaseFont /SourceSerif9-Regular /Encoding /WinAnsiEncoding /FontDescriptor 6 0 R /FirstChar 65 \
         /LastChar 90 /Widths [{widths}] >>"
    );
    let descriptor = "<< /Type /FontDescriptor /FontName /SourceSerif9-Regular /Flags 32 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 \
                      /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 7 0 R >>";
    let extra = [descriptor.as_bytes().to_vec(), stream(&format!("/Length1 {}", program.len()), &program)];
    let resources = "/ExtGState << /On << /OP true /op true >> >> /Shading << /Sh0 << /ShadingType 99 >> >>";
    // The type is read as overprinting in both: the shading comes after it.
    for (content, overprints) in [("/On gs (WAVE) Tj", true), ("/On gs (WAVE) Tj /Sh0 sh", false)] {
        let r = import_with_report(&custom_pdf(content, font.as_bytes(), resources, &extra), &ImportOptions::default()).unwrap();
        let lines = texts(&r.document);
        assert_eq!(lines.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["WAVE"], "{content}");
        assert!(lines[0].file_fonts.is_some(), "{content}: set in the file's font");
        let runs: Vec<bool> = lines[0].runs.iter().map(|run| run.style.overprint_fill).collect();
        assert_eq!(runs, [overprints], "{content}: {:?}", r.warnings);
    }
}

/// Lines of (x, y from the top, size, text): kerned pairs, a long line, two sizes.
const LINES: &[(f32, f32, f32, &str)] =
    &[(20.0, 40.0, 24.0, "AVATAR Toyota"), (20.0, 80.0, 11.0, "Wavy quartz jumps over 12 lazy dogs."), (20.0, 120.0, 30.0, "Ky Wo")];
/// A line set glyph by glyph, each 2 pt further on than its advance (as `Tc` or `TJ` set it).
const SPACED: (f32, f32, f32, &str) = (20.0, 160.0, 14.0, "Spaced out");

/// A page of [`LINES`] and [`SPACED`] in `font` (Source Serif 4 or a renamed copy), written as
/// writers write type: a subset of the font embedded as a CID-keyed TrueType font (Identity-H) with
/// a ToUnicode map.
fn page_pdf(font: Vec<u8>) -> Vec<u8> {
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut s = page.surface();
    let kfont = Font::new(font.into(), 0).unwrap();
    for &(x, y, size, text) in LINES {
        s.draw_text(KPoint::from_xy(x, y), kfont.clone(), size, text, false, TextDirection::Auto);
    }
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let (x, y, size, text) = SPACED;
    let glyphs: Vec<KrillaGlyph> = text
        .char_indices()
        .map(|(i, c)| {
            let g = face.glyph_for(c);
            let advance = face.advance(g) / face.units_per_em() + 2.0 / f64::from(size);
            KrillaGlyph::new(GlyphId::new(g), advance as f32, 0.0, 0.0, 0.0, i..i + c.len_utf8(), None)
        })
        .collect();
    s.draw_glyphs(KPoint::from_xy(x, y), &glyphs, kfont, text, size, false);
    s.finish();
    page.finish();
    pdf.finish().unwrap()
}

fn import(bytes: &[u8]) -> ImportReport {
    import_with_report(bytes, &ImportOptions::default()).unwrap()
}

/// A drawn line: its text, and its glyphs' origins and ink boxes (document space).
type DrawnLine = (String, Vec<(Point, Option<Rect>)>);

/// Each line `db` lays the type of `d` out in ([`DrawnLine`]), sorted by text.
fn drawn(db: &FontDb, d: &Document) -> Vec<DrawnLine> {
    let mut out = vec![];
    for t in texts(d) {
        let lay = vectorcraft_text::layout(db, &t);
        let plain = t.plain_text();
        for (i, line) in lay.lines.iter().enumerate() {
            let glyphs = lay
                .glyphs
                .iter()
                .filter(|g| g.line == i)
                .map(|g| {
                    let ink = (!g.outline.elements().is_empty()).then(|| (t.xf * g.outline.clone()).bounding_box());
                    (t.xf * g.origin, ink)
                })
                .collect();
            out.push((plain[line.start..line.end].trim().to_string(), glyphs));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The largest distance between the glyphs of `a` and `b`, line by line (their texts the same).
fn farthest(a: &[DrawnLine], b: &[DrawnLine]) -> f64 {
    assert_eq!(a.iter().map(|l| &l.0).collect::<Vec<_>>(), b.iter().map(|l| &l.0).collect::<Vec<_>>(), "the same lines");
    let mut far: f64 = 0.0;
    for ((text, ga), (_, gb)) in a.iter().zip(b) {
        assert_eq!(ga.len(), gb.len(), "{text}");
        for ((pa, ia), (pb, ib)) in ga.iter().zip(gb) {
            far = far.max((*pa - *pb).hypot());
            match (ia, ib) {
                (Some(ia), Some(ib)) => {
                    far = far.max((ia.x0 - ib.x0).abs().max((ia.x1 - ib.x1).abs()).max((ia.y0 - ib.y0).abs()).max((ia.y1 - ib.y1).abs()))
                }
                (None, None) => {}
                _ => panic!("{text}: ink on one side only"),
            }
        }
    }
    far
}

fn text_of<'a>(d: &'a [TextObject], text: &str) -> &'a TextObject {
    d.iter()
        .find(|t| t.plain_text() == text)
        .unwrap_or_else(|| panic!("no `{text}` among {:?}", d.iter().map(TextObject::plain_text).collect::<Vec<_>>()))
}

#[test]
fn type_in_a_font_the_file_carries_keeps_its_glyphs_and_places() {
    let db = FontDb::global();
    let installed = import(&page_pdf(SOURCE_SERIF.to_vec()));
    let carried = import(&page_pdf(uninstalled_serif()));
    let t = texts(&carried.document);
    assert_eq!(t.len(), LINES.len() + 1, "a line stays a line: {:?}", t.iter().map(TextObject::plain_text).collect::<Vec<_>>());
    // Named by the file's font, which stays missing (Find Font and the Missing Fonts dialog list it).
    let st = text_of(&t, "AVATAR Toyota").first_style();
    assert_eq!(st.font_family, "Source Serif 9");
    assert_eq!(db.resolve(&st.font_family, &st.font_style).map(|(_, m)| m), Some(FontMatch::Missing));
    // Drawn as the same file whose font is installed: the file's glyphs, where the file put them.
    let far = farthest(&drawn(db, &carried.document), &drawn(db, &installed.document));
    assert!(far < 0.02, "glyphs {far} pt off the installed font's");
    // Every glyph from the font the file carries, which the document keeps.
    for t in &t {
        let lay = vectorcraft_text::layout(db, t);
        assert!(lay.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{}", t.plain_text());
        let key = &t.file_fonts.as_ref().unwrap().fonts[0].key;
        assert_eq!(carried.document.images[key].mime, FILE_FONT_MIME);
    }
    assert_eq!(carried.document.images.values().filter(|b| b.mime == FILE_FONT_MIME).count(), 1, "one font for the family and style");
    // Where the file put them: the ink is the file's own glyphs' (read as outlines).
    let as_outlines = import_with_report(&page_pdf(uninstalled_serif()), &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
    let ink = drawn(db, &carried.document).iter().flat_map(|(_, g)| g.iter().filter_map(|(_, i)| *i)).reduce(|a, b| a.union(b)).unwrap();
    let file = outlines(&as_outlines.document).bounding_box();
    let off = (ink.x0 - file.x0).abs().max((ink.x1 - file.x1).abs()).max((ink.y0 - file.y0).abs()).max((ink.y1 - file.y1).abs());
    assert!(off < 0.05, "{ink:?} vs the file's {file:?}");
    // Spacing measured from the file's widths, as with the font installed (not a stand-in's, #3756).
    let tracking = |d: &Document| text_of(&texts(d), "Spaced out").first_style().tracking;
    assert!(
        (tracking(&carried.document) - tracking(&installed.document)).abs() < 1.0,
        "{} vs {}",
        tracking(&carried.document),
        tracking(&installed.document)
    );
    assert!(carried.warnings.iter().any(|w| w.contains("Source Serif 9") && w.contains("until their text is edited")), "{:?}", carried.warnings);
}

#[test]
fn edited_type_takes_the_substitute_and_unedited_type_keeps_the_files_font() {
    let db = FontDb::global();
    let carried = import(&page_pdf(uninstalled_serif()));
    let t = text_of(&texts(&carried.document), "AVATAR Toyota").clone();
    let from_file = |t: &TextObject| vectorcraft_text::layout(db, t).glyphs.iter().filter(|g| db.is_file_font(g.font_id)).count();
    assert_eq!(from_file(&t), vectorcraft_text::layout(db, &t).glyphs.len(), "every glyph");
    // Moved or resized, the text is the file's: still its font.
    let mut moved = t.clone();
    moved.xf = kurbo::Affine::translate((40.0, 10.0)) * moved.xf;
    for r in &mut moved.runs {
        r.style.size *= 2.0;
    }
    assert!(from_file(&moved) > 0);
    // Edited: the substitute (the run still names the missing font).
    let mut edited = t.clone();
    edited.runs[0].text.insert(0, 'Z');
    assert!(edited.file_fonts_in_use().is_empty());
    assert_eq!(from_file(&edited), 0);
    assert_eq!(edited.first_style().font_family, "Source Serif 9");
    // Undone, the file's again.
    edited.runs[0].text.remove(0);
    assert_eq!(from_file(&edited), from_file(&t));
}

#[test]
fn a_font_that_is_installed_keeps_drawing_its_type() {
    // With the family installed nothing is kept: the type is set in the installed font as before.
    let installed = import(&page_pdf(SOURCE_SERIF.to_vec()));
    assert!(!installed.document.images.values().any(|b| b.mime == FILE_FONT_MIME));
    assert!(texts(&installed.document).iter().all(|t| t.file_fonts.is_none()));
}

/// `ImportOptions::embedded_fonts` on (the default): type in an embedded font the machine lacks
/// carries the file's glyphs (a font blob kept with the document) and the text keeps naming the
/// file's font.
#[test]
fn embedded_fonts_on_keeps_the_files_glyphs() {
    let r = import_with_report(&page_pdf(uninstalled_serif()), &ImportOptions { embedded_fonts: true, ..Default::default() }).unwrap();
    assert!(r.document.images.values().any(|b| b.mime == FILE_FONT_MIME), "a font kept with the document");
    assert!(texts(&r.document).iter().any(|t| t.file_fonts.is_some()), "its type draws in the file's font");
}

/// Off (Preferences › File Handling › Use fonts embedded in imported PDFs): import behaves as it
/// did without the feature: no font is kept, the type is set in the fallback font and the missing
/// font is warned about.
#[test]
fn embedded_fonts_off_sets_type_in_the_fallback_font_with_the_warning() {
    let r = import_with_report(&page_pdf(uninstalled_serif()), &ImportOptions { embedded_fonts: false, ..Default::default() }).unwrap();
    assert!(!r.document.images.values().any(|b| b.mime == FILE_FONT_MIME), "no font kept");
    assert!(texts(&r.document).iter().all(|t| t.file_fonts.is_none()), "no type draws in a file font");
    assert!(r.warnings.iter().any(|w| w.contains("Source Serif 9")), "the missing font is named: {:?}", r.warnings);
    let st = texts(&r.document)[0].first_style().clone();
    assert_eq!(st.font_family, "Source Serif 9", "the text still names the file's font");
}

/// A page with the glyph of `a`, then of `b`, then of `a` again, each on its own line and each
/// named `a` by the ToUnicode map: two different glyphs of the embedded font for one character.
fn two_glyphs_pdf() -> Vec<u8> {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut s = page.surface();
    let font = Font::new(uninstalled_serif().into(), 0).unwrap();
    // Glyph `from` standing for the character "a", on its own line at y.
    let mut draw = |y: f32, from: char| {
        let g = KrillaGlyph::new(GlyphId::new(face.glyph_for(from)), 0.5, 0.0, 0.0, 0.0, 0..1, None);
        s.draw_glyphs(KPoint::from_xy(20.0, y), &[g], font.clone(), "a", 30.0, false);
    };
    draw(40.0, 'a');
    draw(100.0, 'b');
    draw(160.0, 'a');
    s.finish();
    page.finish();
    pdf.finish().unwrap()
}

/// The ink box of the glyph on each of the page's three lines (set at 40, 100 and 160 pt from the
/// top) as `d` draws it: type laid out by `db` and outline paths, which an import may merge into
/// one path for the page, so their subpaths are told apart by the line they lie on.
fn glyph_ink(db: &FontDb, d: &Document) -> Vec<Rect> {
    line_subpaths(db, d).into_iter().filter_map(|l| l.into_iter().reduce(|a, b| a.union(b))).collect()
}

/// The ink boxes of the separate glyphs on each of the page's three lines as `d` draws them (see
/// [`glyph_ink`]), left to right. Subpaths whose boxes overlap belong to one glyph (a letter and its
/// counters).
fn glyph_boxes(db: &FontDb, d: &Document) -> Vec<Vec<Rect>> {
    let overlaps = |a: &Rect, b: &Rect| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
    line_subpaths(db, d)
        .into_iter()
        .filter(|l| !l.is_empty())
        .map(|subpaths| {
            let mut glyphs: Vec<Rect> = Vec::new();
            for mut ink in subpaths {
                while let Some(i) = glyphs.iter().position(|g| overlaps(g, &ink)) {
                    ink = ink.union(glyphs.swap_remove(i));
                }
                glyphs.push(ink);
            }
            glyphs.sort_by(|a, b| a.x0.total_cmp(&b.x0));
            glyphs
        })
        .collect()
}

/// The ink box of each subpath `d` draws, by the line of the page it lies on (see [`glyph_ink`]).
fn line_subpaths(db: &FontDb, d: &Document) -> [Vec<Rect>; 3] {
    let mut lines: [Vec<Rect>; 3] = Default::default();
    let mut add = |path: &kurbo::BezPath| {
        let mut start = 0;
        let els = path.elements();
        for end in (1..=els.len()).filter(|&e| e == els.len() || matches!(els[e], kurbo::PathEl::MoveTo(_))) {
            let ink = kurbo::BezPath::from_vec(els[start..end].to_vec()).bounding_box();
            let line = usize::from(ink.center().y > 70.0) + usize::from(ink.center().y > 130.0);
            lines[line].push(ink);
            start = end;
        }
    };
    for t in texts(d) {
        for g in vectorcraft_text::layout(db, &t).glyphs {
            add(&(t.xf * g.outline.clone()));
        }
    }
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Path { path, .. } = &n.kind {
            add(&path.to_bezpath());
        }
    });
    lines
}

/// Two different glyphs of the embedded font that map to one character (a normal and an alternate
/// `a`, here the glyphs of `a` and `b` both named `a` by the ToUnicode map) can't both go into the
/// font kept with the document, which has one glyph per character: the line with the other glyph is
/// kept as outlines. Each glyph is the one the file draws, where it draws it: the outlines of the same page
/// imported as outlines are the reference (the save and reopen half is `two_glyphs_for_one_character_survive_a_native_save_and_reopen` in the engine).
#[test]
fn two_glyphs_for_one_character_both_survive_import() {
    let db = FontDb::global();
    let bytes = two_glyphs_pdf();
    let reference = glyph_ink(db, &import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document);
    assert_eq!(reference.len(), 3, "the file draws three glyphs: {reference:?}");
    assert!((reference[0].height() - reference[1].height()).abs() > 2.0, "the file's two glyphs differ in shape: {reference:?}");
    assert!((reference[0].height() - reference[2].height()).abs() < 0.01, "and the first and third are the same glyph: {reference:?}");

    let imported = import(&bytes).document;
    let text: Vec<String> = texts(&imported).iter().map(|t| t.plain_text()).collect();
    assert!(text.iter().any(|t| t == "a"), "the glyphs the font keeps stay live type: {text:?}");
    assert!(text.len() < 3, "the line with the other glyph is not live type: {text:?}");

    let close = |got: &[Rect], what: &str| {
        assert_eq!(got.len(), reference.len(), "{what}: {got:?}");
        for (got, want) in got.iter().zip(&reference) {
            let off = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
            assert!(off < 0.25, "{what}: {got:?} is {off} pt from the file's {want:?}");
        }
    };
    close(&glyph_ink(db, &imported), "imported");
}

/// The line kept as outlines for its other glyph of `a` is Latin type: the warning names the glyph
/// conflict, not a script whose letters join, and is one of the warnings on outlines (which a `.ai`
/// read from its layers drops when no outlines are left).
#[test]
fn a_line_kept_as_outlines_for_another_glyph_names_the_glyph_conflict() {
    let warnings = import(&two_glyphs_pdf()).warnings;
    assert!(warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE && is_outlines_note(w)), "{warnings:?}");
    assert!(warnings.iter().all(|w| !is_outlines_note(w) || w == CONFLICTING_GLYPHS_NOTE), "{warnings:?}");
}

/// The glyph of Source Serif 4 the file draws for `text`: a letter's own, or the ligature of `ff`,
/// `fi` or `ffi` (its presentation form's glyph), which the ToUnicode map names with its letters.
fn serif_glyph(face: &vectorcraft_text::FontFace, text: &str) -> u32 {
    let ch = match text {
        "ff" => '\u{FB00}',
        "fi" | "f i" => '\u{FB01}',
        "ffi" | "fff" => '\u{FB03}',
        _ => text.chars().next().unwrap(),
    };
    let g = face.glyph_for(ch);
    assert_ne!(g, 0, "Source Serif 4 has a glyph for {text}");
    g
}

/// A page with each of `lines` (y from the top, the text of each glyph) in `font` (Source Serif 4
/// or a renamed copy) at 30 pt from x = 20, each glyph on its own advance ([`serif_glyph`]) plus
/// `spacing` in ems.
fn ligature_pdf(font: Vec<u8>, lines: &[(f32, &[&str])], spacing: f64) -> Vec<u8> {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut s = page.surface();
    let font = Font::new(font.into(), 0).unwrap();
    for &(y, parts) in lines {
        let text: String = parts.concat();
        let mut at = 0;
        let glyphs: Vec<KrillaGlyph> = parts
            .iter()
            .map(|part| {
                let g = serif_glyph(&face, part);
                let advance = face.advance(g) / face.units_per_em() + spacing;
                let glyph = KrillaGlyph::new(GlyphId::new(g), advance as f32, 0.0, 0.0, 0.0, at..at + part.len(), None);
                at += part.len();
                glyph
            })
            .collect();
        s.draw_glyphs(KPoint::from_xy(20.0, y), &glyphs, font.clone(), &text, 30.0, false);
    }
    s.finish();
    page.finish();
    pdf.finish().unwrap()
}

/// The text of each glyph of `text`, each `fi` one glyph.
fn fi_parts(text: &str) -> Vec<&str> {
    let mut parts = vec![];
    let mut i = 0;
    while i < text.len() {
        let len = if text[i..].starts_with("fi") { 2 } else { text[i..].chars().next().map_or(1, char::len_utf8) };
        parts.push(&text[i..i + len]);
        i += len;
    }
    parts
}

/// Each glyph's text and where it starts along the line (points from the first glyph) as `db` lays
/// out `t`.
fn glyphs_along(db: &FontDb, t: &TextObject) -> Vec<(String, f64)> {
    let plain = t.plain_text();
    clusters_along(&plain, t, vectorcraft_text::layout(db, t).glyphs.iter())
}

fn clusters_along<'a>(plain: &str, t: &TextObject, glyphs: impl Iterator<Item = &'a vectorcraft_text::PositionedGlyph>) -> Vec<(String, f64)> {
    let glyphs: Vec<(String, f64)> = glyphs.map(|g| (plain[g.byte..g.byte + g.len].to_string(), (t.xf * g.origin).x)).collect();
    let first = glyphs.first().map_or(0.0, |g| g.1);
    glyphs.into_iter().map(|(text, x)| (text, x - first)).collect()
}

/// Each glyph's text and where the file put it along the line, for glyphs of `parts` at 30 pt
/// with `spacing` ems added to each advance.
fn file_glyphs_along(parts: &[&str], spacing: f64) -> Vec<(String, f64)> {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let mut x = 0.0;
    parts
        .iter()
        .map(|part| {
            let at = x;
            x += (face.advance(serif_glyph(&face, part)) / face.units_per_em() + spacing) * 30.0;
            (part.to_string(), at)
        })
        .collect()
}

/// `got` draws the glyphs of `want` that aren't spaces, each within 0.05 pt of where `want` puts it.
fn same_glyphs(got: &[(String, f64)], want: &[(String, f64)]) {
    let inked = |v: &[(String, f64)]| v.iter().filter(|(t, _)| !t.trim().is_empty()).cloned().collect::<Vec<_>>();
    let (got, want) = (inked(got), inked(want));
    let texts = |v: &[(String, f64)]| v.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>();
    assert_eq!(texts(&got), texts(&want), "the glyphs");
    for ((text, at), (_, want)) in got.iter().zip(&want) {
        assert!((at - want).abs() < 0.05, "{text} at {at}, the file put it at {want}");
    }
}

fn assert_retained_ligature_line(db: &FontDb, texts: &[TextObject], parts: &[&str]) {
    let expected = parts.concat();
    for text in texts {
        let plain = text.plain_text();
        let laid = vectorcraft_text::layout(db, text);
        if let Some(index) = laid.lines.iter().position(|line| plain[line.start..line.end].trim() == expected) {
            let glyphs: Vec<_> = laid.glyphs.iter().filter(|glyph| glyph.line == index).collect();
            assert!(!glyphs.is_empty(), "{expected} has glyphs");
            assert!(glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{expected}: the kept font");
            same_glyphs(&clusters_along(&plain, text, glyphs.into_iter()), &file_glyphs_along(parts, 0.0));
            return;
        }
    }
    panic!("no line contains `{expected}`");
}

/// Where the file drew characters apart that a ligature of the font kept with the document (from
/// another line) would join, they stay apart, each where the file put it: separate `f` and `i`
/// glyphs, an `ff` glyph before a separate `i`, and an `f` glyph before an `fi` glyph.
#[test]
fn characters_the_file_drew_apart_stay_apart_in_a_font_with_their_ligature() {
    let db = FontDb::global();
    let lines: [(f32, &[&str]); 5] = [
        (30.0, &["fi", "t"]),
        (65.0, &["o", "ffi", "c", "e"]),
        (100.0, &["f", "i", "s", "t"]),
        (135.0, &["o", "ff", "i", "s"]),
        (170.0, &["o", "f", "fi", "x"]),
    ];
    let report = import(&ligature_pdf(uninstalled_serif(), &lines, 0.0));
    let t = texts(&report.document);
    for (_, parts) in lines {
        assert_retained_ligature_line(db, &t, parts);
    }
}

/// Wide character spacing keeps the file's `fi` glyph, even when the kept font has no ink for an
/// `f` of its own.
#[test]
fn wide_tracking_keeps_the_files_ligature() {
    let db = FontDb::global();
    let parts = ["o", "x", "fi"];
    let spacing = 0.1;
    let report = import(&ligature_pdf(uninstalled_serif(), &[(60.0, &parts)], spacing));
    let t = texts(&report.document);
    let text = text_of(&t, &parts.concat());
    same_glyphs(&glyphs_along(db, text), &file_glyphs_along(&parts, spacing));
    let laid = vectorcraft_text::layout(db, text);
    assert!(!laid.glyphs.is_empty(), "the line has glyphs");
    assert!(
        laid.glyphs.iter().all(|g| db.is_file_font(g.font_id) && !g.outline.elements().is_empty()),
        "every glyph has ink from the font kept with the document"
    );
}

fn vertical_file_pdf(glyphs: &[(&str, &str)], adjustments: &[i32], rendering: u8, first_actual: Option<&str>) -> Vec<u8> {
    let mut codes = Vec::new();
    for (i, (glyph, _)) in glyphs.iter().enumerate() {
        codes.push(serif_code(glyph));
        codes.extend(adjustments.get(i).map(i32::to_string));
    }
    let content = if let Some(actual) = first_actual {
        format!("{rendering} Tr /Span << /ActualText ({actual}) >> BDC {} Tj EMC [{}] TJ", codes[0], codes[1..].join(" "))
    } else {
        format!("{rendering} Tr [{}] TJ", codes.join(" "))
    };
    vertical_file_page(glyphs, &content)
}

/// The string of a PDF that shows [`serif_glyph`] `glyph`.
fn serif_code(glyph: &str) -> String {
    format!("<{:04X}>", serif_glyph(&FontDb::global().face("Source Serif 4", "Regular").unwrap(), glyph))
}

/// A page with `content` in vertical writing, at (20, 700) in 20 pt type, in a font that only the file has.
/// The font's map names the [`serif_glyph`] and the text of each of `glyphs`.
fn vertical_file_page(glyphs: &[(&str, &str)], content: &str) -> Vec<u8> {
    use std::fmt::Write;

    let font = b"<< /Type /Font /Subtype /Type0 /BaseFont /SourceSerif9-Regular /Encoding /Identity-V /DescendantFonts [6 0 R] /ToUnicode 9 0 R >>";
    let descendant = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /SourceSerif9-Regular /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor 7 0 R /CIDToGIDMap /Identity /DW 1000 /DW2 [880 -1000] >>".to_vec();
    let descriptor = b"<< /Type /FontDescriptor /FontName /SourceSerif9-Regular /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 8 0 R >>".to_vec();
    let program = uninstalled_serif();
    let program = stream(&format!("/Length1 {}", program.len()), &program);
    let mut map = format!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange {} beginbfchar ",
        glyphs.len()
    );
    for &(glyph, text) in glyphs {
        write!(map, "{} <", serif_code(glyph)).unwrap();
        for unit in text.encode_utf16() {
            write!(map, "{unit:04X}").unwrap();
        }
        map.push_str("> ");
    }
    map.push_str("endbfchar endcmap end end");
    custom_pdf(content, font, "", &[descendant, descriptor, program, stream("", map.as_bytes())])
}

/// A column with characters of two sizes in a font kept with the document is one type object. Each character
/// is where the file draws it: below the end of the one before it, and on the column's center line.
#[test]
fn a_column_of_two_sizes_keeps_its_places_in_a_kept_font() {
    let db = FontDb::global();
    let glyphs = ["§", "±", "×"];
    for sizes in [[20.0, 20.0, 10.0], [10.0, 20.0, 20.0], [20.0, 10.0, 20.0]] {
        let content: String = glyphs.iter().zip(sizes).map(|(glyph, size)| format!("/F {size} Tf {} Tj ", serif_code(glyph))).collect();
        let report = import(&vertical_file_page(&glyphs.map(|c| (c, c)), &content));
        let t = texts(&report.document);
        assert_eq!(t.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["§±×"], "{content}");
        let laid = vectorcraft_text::layout(db, &t[0]);
        assert_eq!(laid.glyphs.len(), 3, "{content}");
        // The font sets a glyph's origin 0.88 em below the top of its cell, which is an em high.
        let mut top = 100.0;
        for (g, size) in laid.glyphs.iter().zip(sizes) {
            assert!(db.is_file_font(g.font_id), "{content}: the kept font");
            let half = db.face_by_id(g.font_id).expect("the kept font").advance(g.gid) * 0.5;
            let (origin, middle) = (t[0].xf * g.xf * Point::ORIGIN, t[0].xf * g.xf * Point::new(half, 0.0));
            assert!((origin.y - (top + 0.88 * size)).abs() < 0.02, "{content}: {origin:?} in the cell from {top} on");
            assert!((middle.x - 20.0).abs() < 0.02, "{content}: {middle:?} is the middle of the glyph");
            top += size;
        }
    }
}

#[test]
fn vertical_file_ligature_keeps_its_ink_with_wide_tracking() {
    let db = FontDb::global();
    for adjustments in [[400, 400], [250, 550]] {
        let bytes = vertical_file_pdf(&[("o", "o"), ("fi", "fi"), ("x", "x")], &adjustments, 0, None);
        let report = import(&bytes);
        let texts = texts(&report.document);
        let text = text_of(&texts, "ofix");
        assert!(text.vertical);
        assert!(text.runs.iter().any(|r| r.text.contains("fi") && r.style.tracking > vectorcraft_text::LIGATURE_TRACKING_LIMITS.1));
        let laid = vectorcraft_text::layout(db, text);
        assert_eq!(laid.glyphs.len(), 3, "the file drew three glyphs");
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id) && !g.outline.elements().is_empty()));
        let steps = [laid.glyphs[0].advance, laid.glyphs[1].advance];
        let expected = adjustments.map(|n| 20.0 * (1.0 + f64::from(n) / 1000.0));
        assert!(steps.iter().zip(expected).all(|(got, want)| (got - want).abs() < 0.05), "{adjustments:?}: {steps:?}");
    }
}

#[test]
fn vertical_file_ligature_too_long_keeps_the_painted_outlines() {
    let long = "f".repeat(MAX_LIGATURE_CHARS + 1);
    for actual in [None, Some("X")] {
        let bytes = vertical_file_pdf(&[("x", "x"), ("f", &long)], &[400], 2, actual);
        let reference = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
        let report = import(&bytes);
        assert!(texts(&report.document).is_empty());
        assert!(report.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
        let paths = outlines(&report.document);
        assert!(!paths.elements().is_empty());
        assert_eq!(paths.bounding_box(), outlines(&reference.document).bounding_box(), "ActualText {actual:?}");
    }
}

#[test]
fn a_retained_glyph_split_by_shaping_keeps_its_ink() {
    for text in ["א1", "aα"] {
        for vertical in [false, true] {
            let mut bytes = vertical_file_pdf(&[("A", "A"), ("fi", text)], &[0], 0, None);
            if !vertical {
                let encoding = b"/Identity-V";
                let start = bytes.windows(encoding.len()).position(|bytes| bytes == encoding).unwrap();
                bytes[start + encoding.len() - 1] = b'H';
            }
            let reference = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
            let report = import(&bytes);
            assert!(texts(&report.document).is_empty(), "{text}, vertical={vertical}");
            assert!(report.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{text}: {:?}", report.warnings);
            let expected = outlines(&reference.document);
            assert!(!expected.elements().is_empty());
            assert_eq!(outlines(&report.document).elements(), expected.elements(), "{text}, vertical={vertical}");
        }
    }
}

#[test]
fn adjacent_file_ligatures_keep_their_boundary() {
    let db = FontDb::global();
    let parts = ["ff", "ff", "s"];
    let lines: [(f32, &[&str]); 2] = [(40.0, &["o", "fff", "e"]), (145.0, &parts)];
    let report = import(&ligature_pdf(uninstalled_serif(), &lines, 0.0));
    assert_retained_ligature_line(db, &texts(&report.document), &parts);
}

#[test]
fn wide_tracking_preserves_a_space_inside_a_file_ligature() {
    let db = FontDb::global();
    let parts = ["o", "x", "f i"];
    let spacing = 0.1;
    let report = import(&ligature_pdf(uninstalled_serif(), &[(60.0, &parts)], spacing));
    let text = texts(&report.document);
    let line = text_of(&text, &parts.concat());
    same_glyphs(&glyphs_along(db, line), &file_glyphs_along(&parts, spacing));
}

#[test]
fn reordered_file_text_keeps_separate_glyphs() {
    let db = FontDb::global();
    let face = db.face("Source Serif 4", "Regular").unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut surface = page.surface();
    let font = Font::new(uninstalled_serif().into(), 0).unwrap();
    let glyph = |c, range| {
        let id = face.glyph_for(c);
        KrillaGlyph::new(GlyphId::new(id), (face.advance(id) / face.units_per_em()) as f32, 0.0, 0.0, 0.0, range, None)
    };
    surface.draw_glyphs(KPoint::from_xy(20.0, 40.0), &[glyph('A', 0..4)], font.clone(), "אב", 30.0, false);
    surface.draw_glyphs(KPoint::from_xy(20.0, 145.0), &[glyph('C', 0..2), glyph('B', 2..4)], font, "בא", 30.0, false);
    surface.finish();
    page.finish();

    let report = import(&pdf.finish().unwrap());
    let text = texts(&report.document);
    assert_eq!(text.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["אב", "אב"]);
    let glyph_lengths = |text| vectorcraft_text::layout(db, text).glyphs.iter().map(|g| g.len).collect::<Vec<_>>();
    assert_eq!(glyph_lengths(&text[0]), [4], "the file drew one ligature");
    assert_eq!(glyph_lengths(&text[1]), [2, 2], "the file drew two separate glyphs");
}

/// The brackets of right-to-left type are typed in reading order and drawn as the file draws them, whether
/// its ToUnicode map names the bracket a glyph draws or the one it stands for.
#[test]
fn right_to_left_brackets_are_typed_as_they_read_and_drawn_as_in_the_file() {
    let db = FontDb::global();
    let face = db.face("Source Serif 4", "Regular").unwrap();
    // The glyphs of each line from left to right, their characters in the file, and the type they are.
    let lines = [
        ("(A)", "(א)", "(א)"),
        ("(A)", ")א(", "(א)"),
        ("(A", "(א", "א)"),
        ("(A", ")א", "א)"),
        ("[A]", "[א]", "[א]"),
        ("A(B)", "a(b)", "a(b)"),
        ("A(B)", "a)b(", "a(b)"),
    ];
    for (drawn, named, typed) in lines {
        let mut pdf = krilla::Document::new();
        let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
        let mut surface = page.surface();
        let font = Font::new(uninstalled_serif().into(), 0).unwrap();
        let glyphs: Vec<KrillaGlyph> = drawn
            .chars()
            .zip(named.char_indices())
            .map(|(glyph, (at, name))| {
                let id = face.glyph_for(glyph);
                let advance = (face.advance(id) / face.units_per_em()) as f32;
                KrillaGlyph::new(GlyphId::new(id), advance, 0.0, 0.0, 0.0, at..at + name.len_utf8(), None)
            })
            .collect();
        surface.draw_glyphs(KPoint::from_xy(20.0, 40.0), &glyphs, font, named, 30.0, false);
        surface.finish();
        page.finish();

        // The document holds the font that its type is drawn in.
        let report = import(&pdf.finish().unwrap());
        let text = texts(&report.document);
        assert_eq!(text.iter().map(TextObject::plain_text).collect::<Vec<_>>(), [typed], "{drawn} named {named}");
        let laid = vectorcraft_text::layout(db, &text[0]);
        assert_eq!(laid.glyphs.len(), glyphs.len(), "{drawn} named {named}");
        assert!(laid.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{drawn} named {named}: the kept font");
        for (glyph, bracket) in laid.glyphs.iter().zip(drawn.chars()).filter(|(_, c)| !c.is_alphabetic()) {
            let ink = glyph.outline.bounding_box();
            let closed_at_left = glyph.outline.contains(Point::new(ink.x0 + 0.1 * ink.width(), ink.center().y));
            assert_eq!(closed_at_left, matches!(bracket, '(' | '['), "{bracket} of {drawn} named {named}");
        }
    }
}

/// Vertical type isn't mirrored, and its brackets can be drawn turned: they keep the characters of the map.
#[test]
fn vertical_brackets_keep_the_characters_of_the_file() {
    let report = import(&vertical_file_pdf(&[("A", "A"), ("(", ")")], &[0], 0, None));
    assert_eq!(texts(&report.document).iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["A)"]);
}

/// The fi ligature of a font the file carries stays in the type, which stays live: drawn as the
/// same file whose font is installed draws it (one glyph for `fi`, where the file put it), also
/// where the file drew `f` only in the ligature.
#[test]
fn a_ligature_in_a_font_the_file_carries_draws_as_the_files_glyph() {
    let db = FontDb::global();
    let text = "fill it fit";
    let parts = fi_parts(text);
    let installed = import(&ligature_pdf(SOURCE_SERIF.to_vec(), &[(60.0, parts.as_slice())], 0.0));
    let carried = import(&ligature_pdf(uninstalled_serif(), &[(60.0, parts.as_slice())], 0.0));
    let t = texts(&carried.document);
    assert_eq!(t.iter().map(TextObject::plain_text).collect::<Vec<_>>(), [text], "the line stays type");
    let lay = vectorcraft_text::layout(db, &t[0]);
    assert!(lay.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "every glyph from the font kept with the document");
    let ligatures = |t: &TextObject| vectorcraft_text::layout(db, t).glyphs.iter().filter(|g| g.len == 2).count();
    assert_eq!(ligatures(&texts(&installed.document)[0]), 2, "the installed font draws each fi as one glyph");
    same_glyphs(&glyphs_along(db, &t[0]), &file_glyphs_along(&parts, 0.0));
    let far = farthest(&drawn(db, &carried.document), &drawn(db, &installed.document));
    assert!(far < 0.05, "glyphs {far} pt off the installed font's");
    assert!(!carried.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", carried.warnings);
}

/// Two different glyphs that the ToUnicode map both names `fi` (the fi and the fl ligature here)
/// can't both go into the kept font: the line with the second is kept as outlines, as for two
/// glyphs of one character.
#[test]
fn two_glyphs_for_one_ligature_keep_the_second_line_as_outlines() {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut s = page.surface();
    let font = Font::new(uninstalled_serif().into(), 0).unwrap();
    for (y, from) in [(40.0, '\u{FB01}'), (100.0, '\u{FB02}')] {
        let g = face.glyph_for(from);
        assert_ne!(g, 0, "{from}");
        let glyphs = [KrillaGlyph::new(GlyphId::new(g), 0.55, 0.0, 0.0, 0.0, 0..2, None)];
        s.draw_glyphs(KPoint::from_xy(20.0, y), &glyphs, font.clone(), "fi", 30.0, false);
    }
    s.finish();
    page.finish();
    let report = import(&pdf.finish().unwrap());
    let text: Vec<String> = texts(&report.document).iter().map(TextObject::plain_text).collect();
    assert_eq!(text, ["fi"], "the first stays type, the second is outlines");
    assert!(report.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
}

/// A glyph the ToUnicode map names with more characters than a ligature of the kept font holds
/// can't go into it: its line is kept as outlines, with the warning.
#[test]
fn a_ligature_too_long_for_the_kept_font_keeps_its_line_as_outlines() {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut s = page.surface();
    let font = Font::new(uninstalled_serif().into(), 0).unwrap();
    let text = "f".repeat(MAX_LIGATURE_CHARS + 1);
    let g = face.glyph_for('f');
    let glyphs = [KrillaGlyph::new(GlyphId::new(g), 0.55, 0.0, 0.0, 0.0, 0..text.len(), None)];
    s.draw_glyphs(KPoint::from_xy(20.0, 40.0), &glyphs, font, &text, 30.0, false);
    s.finish();
    page.finish();
    let report = import(&pdf.finish().unwrap());
    assert!(texts(&report.document).is_empty(), "the line is outlines");
    assert!(report.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", report.warnings);
}

/// A page of lines in the embedded font, each `(y, glyphs, text, ranges)`: the glyphs of the
/// characters `glyphs`, at `y` pt from the top, standing for `text`, glyph `i` for the bytes
/// `ranges[i]` of it. The writer names a glyph's characters in the ToUnicode map the first time it
/// draws the glyph, and wraps a later use for other characters, or a cluster of glyphs for one
/// stretch of text, in a span with those characters as its ActualText.
fn tagged_pdf(lines: &[(f32, &str, &str, &[std::ops::Range<usize>])]) -> Vec<u8> {
    tagged_pdf_with_spacing(lines, |_, _| 0.0)
}

fn tagged_pdf_with_spacing(lines: &[(f32, &str, &str, &[std::ops::Range<usize>])], extra_advance: impl Fn(usize, usize) -> f32) -> Vec<u8> {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 200.0).unwrap());
    let mut s = page.surface();
    let font = Font::new(uninstalled_serif().into(), 0).unwrap();
    for (line, &(y, glyphs, text, ranges)) in lines.iter().enumerate() {
        let glyphs: Vec<KrillaGlyph> = glyphs
            .chars()
            .zip(ranges)
            .enumerate()
            .map(|(index, (c, r))| {
                let g = face.glyph_for(c);
                let advance = (face.advance(g) / face.units_per_em()) as f32 + extra_advance(line, index);
                KrillaGlyph::new(GlyphId::new(g), advance, 0.0, 0.0, 0.0, r.clone(), None)
            })
            .collect();
        s.draw_glyphs(KPoint::from_xy(20.0, y), &glyphs, font.clone(), text, 30.0, false);
    }
    s.finish();
    page.finish();
    pdf.finish().unwrap()
}

/// One glyph per character of a three-letter text.
const EACH: &[std::ops::Range<usize>] = &[0..1, 1..2, 2..3];

/// Capitals whose spans name lowercase letters (type set in All Caps, its text kept in lowercase),
/// in a font the file carries whose lowercase letters are drawn too: the font kept with the document
/// would draw that line with the lowercase glyphs, so the line comes in as the capitals' outlines,
/// where the file draws them, with the glyph conflict warning; the lines around it stay live type.
#[test]
fn capitals_named_as_lowercase_by_their_actual_text_keep_their_outlines() {
    let db = FontDb::global();
    // Drawn in this order so the capitals' own characters are named before the tagged line.
    let bytes = tagged_pdf(&[(40.0, "abc", "abc", EACH), (160.0, "ABC", "ABC", EACH), (100.0, "ABC", "abc", EACH)]);
    let reference = glyph_ink(db, &import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document);
    assert_eq!(reference.len(), 3, "the file draws three lines: {reference:?}");

    let imported = import(&bytes);
    let mut text: Vec<String> = texts(&imported.document).iter().map(|t| t.plain_text()).collect();
    text.sort();
    assert_eq!(text, ["ABC", "abc"], "the tagged line is not live type");
    assert!(imported.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", imported.warnings);
    let got = glyph_ink(db, &imported.document);
    assert_eq!(got.len(), reference.len(), "{got:?}");
    for (got, want) in got.iter().zip(&reference) {
        let off = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
        assert!(off < 0.25, "{got:?} is {off} pt from the file's {want:?}");
    }
    // Each glyph, not only each line's ink, is where the file draws it.
    let want = glyph_boxes(db, &import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap().document);
    assert_eq!(want.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 3], "the file draws three glyphs on each line: {want:?}");
    let got = glyph_boxes(db, &imported.document);
    assert_eq!(got.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 3], "{got:?}");
    for (got, want) in got.iter().flatten().zip(want.iter().flatten()) {
        let off = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
        assert!(off < 0.25, "glyph {got:?} is {off} pt from the file's {want:?}");
    }
}

/// A span whose ActualText names the characters its glyphs draw (two glyphs set as one cluster)
/// stays live type in the font kept with the document; one whose ActualText names a character its
/// glyphs don't draw comes in as outlines, since the kept font would draw that character too.
#[test]
fn a_span_keeps_its_type_only_when_its_glyphs_draw_its_actual_text() {
    let cluster = tagged_pdf(&[(40.0, "ab", "ab", &[0..1, 1..2]), (100.0, "ab", "ab", &[0..2, 0..2])]);
    let r = import(&cluster);
    let text: Vec<String> = texts(&r.document).iter().map(|t| t.plain_text()).collect();
    assert_eq!(text.join("\n"), "ab\nab", "both lines stay live type");
    assert!(texts(&r.document).iter().all(|t| t.file_fonts.is_some()), "in the file's font");
    assert!(!r.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", r.warnings);

    let longer = tagged_pdf(&[(40.0, "ab", "ab", &[0..1, 1..2]), (100.0, "a", "ab", std::slice::from_ref(&(0..2)))]);
    let r = import(&longer);
    let text: Vec<String> = texts(&r.document).iter().map(|t| t.plain_text()).collect();
    assert_eq!(text, ["ab"], "the line whose span names an undrawn `b` is not live type");
    assert!(r.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{:?}", r.warnings);
    let db = FontDb::global();
    let outline = import_with_report(&longer, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
    let expected = glyph_boxes(db, &outline.document);
    let actual = glyph_boxes(db, &r.document);
    assert_eq!(expected.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
    assert_eq!(actual.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1], "the conflicting line keeps its drawn glyph");
    let (got, want) = (actual[1][0], expected[1][0]);
    let offset = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
    assert!(offset < 0.25, "glyph {got:?} is {offset} pt from the file's {want:?}");
}

#[test]
fn an_actual_text_ligature_keeps_its_outline_when_the_file_font_has_no_mapping() {
    let db = FontDb::global();
    let bytes = tagged_pdf(&[(40.0, "fix", "fix", EACH), (100.0, "ﬁ", "fi", std::slice::from_ref(&(0..2))), (160.0, "ﬁx", "fix", &[0..3, 0..3])]);
    let outline = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
    let expected = glyph_boxes(db, &outline.document);
    let actual = glyph_boxes(db, &import(&bytes).document);
    assert_eq!(expected.len(), 3);
    assert_eq!(actual.len(), 3);
    assert_eq!(expected[2].len(), 2);
    assert_eq!(actual[2].len(), expected[2].len(), "the ActualText line keeps its ligature as one glyph");
    for (got, want) in actual[2].iter().zip(&expected[2]) {
        let offset = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
        assert!(offset < 0.25, "glyph {got:?} is {offset} pt from the file's {want:?}");
    }
}

#[test]
fn actual_text_keeps_blank_ink_and_nonstandard_spacing_in_a_file_font() {
    let lines = [
        (40.0, "abc ", "abc ", &[0..1, 1..2, 2..3, 3..4][..]),
        (100.0, " ", "b", std::slice::from_ref(&(0..1))),
        (160.0, "abc", "abc", &[0..3, 0..3, 0..3]),
    ];
    let bytes = tagged_pdf_with_spacing(&lines, |line, glyph| match (line, glyph) {
        (2, 0) => 0.18,
        (2, 1) => -0.07,
        _ => 0.0,
    });
    let outline = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Outlines, ..Default::default() }).unwrap();
    let imported = import(&bytes);
    let db = FontDb::global();
    let expected = glyph_boxes(db, &outline.document);
    let actual = glyph_boxes(db, &imported.document);
    assert_eq!(expected.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3]);
    assert_eq!(actual.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3]);
    assert!(imported.warnings.iter().any(|warning| warning == CONFLICTING_GLYPHS_NOTE));
    let editable_lines: usize =
        texts(&imported.document).iter().map(|text| text.plain_text().lines().filter(|line| line.trim() == "abc").count()).sum();
    assert_eq!(editable_lines, 2);
    for (got, want) in actual[1].iter().zip(&expected[1]) {
        let offset = (got.x0 - want.x0).abs().max((got.x1 - want.x1).abs()).max((got.y0 - want.y0).abs()).max((got.y1 - want.y1).abs());
        assert!(offset < 0.25, "glyph {got:?} is {offset} pt from the file's {want:?}");
    }
}

/// The license flags (OS/2 `fsType`) of the font a PDF carries go with the font the document keeps:
/// a restricted font (0x0002) still draws its type, and a PDF saved from the document draws that
/// type as outlines with the license warning instead of embedding the font again.
#[test]
fn a_restricted_font_the_file_carries_is_not_embedded_again() {
    let mut font = renamed(SOURCE_SERIF, &[("SourceSerif4", "SourceSerif7"), ("Source Serif 4", "Source Serif 7")]);
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let os2 = (0..tables).map(|i| 12 + 16 * i).find(|r| &font[*r..*r + 4] == b"OS/2").unwrap();
    let at = u32::from_be_bytes(font[os2 + 8..os2 + 12].try_into().unwrap()) as usize;
    font[at + 8..at + 10].copy_from_slice(&0x0002u16.to_be_bytes());

    let carried = import(&page_pdf(font));
    let t = texts(&carried.document);
    assert!(t.iter().any(|t| t.file_fonts.is_some()), "the file's font draws its type");

    let saved = export_with_report(&carried.document, &PdfOptions::default()).unwrap();
    assert!(saved.warnings.iter().any(|w| w.contains("Source Serif 7") && w.contains("doesn't allow embedding")), "{:?}", saved.warnings);
    let back = import(&saved.bytes);
    assert!(
        texts(&back.document).is_empty(),
        "no type in the saved file: {:?}",
        texts(&back.document).iter().map(TextObject::plain_text).collect::<Vec<_>>()
    );
    assert!(!back.document.images.values().any(|b| b.mime == FILE_FONT_MIME), "no font in the saved file");
}

/// Two programs of one family and style share one kept font. It already holds the glyphs it can
/// take from the second program, whose flags count when one of its lines stays live, even if that
/// line is invisible. A glyph conflict, a mismatched ActualText, or translucent glyphs that show
/// through each other can instead leave the line as outlines.
#[test]
fn a_program_drawn_as_outlines_leaves_the_kept_fonts_license_flags() {
    let face = FontDb::global().face("Source Serif 4", "Regular").unwrap();
    let [a, b, c] = ['a', 'b', 'c'].map(|ch| face.glyph_for(ch));
    let same = format!("<{a:04X}{b:04X}> Tj");
    let conflict = format!("<{a:04X}{c:04X}> Tj");
    let actual = format!("/Span << /ActualText (ab) >> BDC {same} EMC");
    let overlap = format!("[<{a:04X}> 380 <{a:04X}>] TJ");
    for (case, first, second, line, live, want) in [
        ("restricted", 8, 2, same.as_str(), Some("ab"), 2),
        ("preview and print", 8, 4, &same, Some("ab"), 4),
        ("conflict", 8, 2, &conflict, None, 8),
        ("permissive conflict", 2, 8, &conflict, None, 2),
        ("matching ActualText", 8, 2, &actual, Some("ab"), 2),
        ("invisible conflict", 8, 2, &format!("3 Tr <{c:04X}> Tj"), Some("b"), 2),
        ("invisible ActualText", 8, 2, &format!("3 Tr {actual}"), Some("ab"), 2),
        ("overlap", 8, 2, &overlap, None, 8),
    ] {
        let paint = if line == overlap { "/G gs" } else { "" };
        // The last line is always a mismatched ActualText in the second program. The second line starts
        // past the end of the first, so that the two are not lines of one type object.
        let content = format!(
            "BT /F1 30 Tf 20 160 Td {same} ET q {paint} BT /F2 30 Tf 200 100 Td {line} ET Q \
             BT /F2 30 Tf 20 40 Td /Span << /ActualText (c) >> BDC <{a:04X}> Tj EMC ET"
        );
        let n = first_extra(1);
        let map = format!(
            "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange \
             3 beginbfchar <{a:04X}> <0061> <{b:04X}> <0062> <{c:04X}> <0062> endbfchar endcmap end end"
        );
        let mut objects = vec![String::from_utf8(stream("", map.as_bytes())).unwrap()];
        for (i, fs_type) in [first, second].into_iter().enumerate() {
            let font = n + 1 + 4 * i;
            let name = ["AAAAAA+SourceSerif9-Regular", "BBBBBB+SourceSerif9-Regular"][i];
            let program = with_tables(&with_fs_type(uninstalled_serif(), fs_type).unwrap(), &[]).unwrap();
            let hex = program.iter().map(|b| format!("{b:02X}")).collect::<String>() + ">";
            objects.extend([
                format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {n} 0 R >>", font + 1),
                format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /CIDToGIDMap /Identity /DW 500 >>", font + 2),
                format!("<< /Type /FontDescriptor /FontName /{name} /Flags 4 /FontBBox [-500 -300 1500 1000] /ItalicAngle 0 /Ascent 1000 /Descent -300 /CapHeight 700 /StemV 80 /FontFile2 {} 0 R >>", font + 3),
                String::from_utf8(stream(&format!("/Length1 {} /Filter /ASCIIHexDecode", program.len()), hex.as_bytes())).unwrap(),
            ]);
        }
        let page = PdfPage {
            resources: format!("/Font << /F1 {} 0 R /F2 {} 0 R >> /ExtGState << /G << /ca 0.5 /TK false >> >>", n + 1, n + 5),
            ..PdfPage::new(400.0, 200.0, &content)
        };
        let report = import(&pdf_with(&[page], &objects.iter().map(String::as_str).collect::<Vec<_>>(), None));
        let d = report.document;
        let t = texts(&d);
        let expected: Vec<_> = std::iter::once("ab").chain(live).collect();
        assert_eq!(t.iter().map(TextObject::plain_text).collect::<Vec<_>>(), expected, "{case}");
        assert!(t.iter().all(|t| t.file_fonts.is_some()), "{case}: drawn in the kept font");
        if line.starts_with("3 Tr") {
            assert!(!t[1].runs.is_empty(), "{case}: the invisible line has text");
            assert!(t[1].runs.iter().all(|r| r.style.fill.is_none() && !r.style.has_stroke()), "{case}: invisible type");
        }
        assert!(report.warnings.iter().any(|w| w == CONFLICTING_GLYPHS_NOTE), "{case}: {:?}", report.warnings);
        assert_eq!(report.warnings.iter().any(|w| w == OVERLAPPING_GLYPHS_NOTE), line == overlap, "{case}: {:?}", report.warnings);

        let kept: Vec<_> = d.images.values().filter(|blob| blob.mime == FILE_FONT_MIME).collect();
        let [blob] = kept[..] else { panic!("{case}: one font is kept for both programs") };
        assert_eq!(FontDb::global().keep_file_font(blob).unwrap().fs_type(), want, "{case}");
    }
}

/// Two fonts a document keeps whose files gave them no PostScript name, or one outside ASCII, stay
/// two fonts in a saved PDF: each line opens as type in its own font, though both draw an `x`.
#[test]
fn kept_fonts_without_a_postscript_name_stay_apart_in_a_saved_pdf() {
    use vectorcraft_doc::{CharStyle, FileFont, FileFonts, ImageBlob, Node, NodeKind};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let db = FontDb::global();
    for (case, fonts) in [
        ("unnamed", [("Nameless Kept One", ""), ("Nameless Kept Two", "")]),
        ("outside ASCII", [("甲乙", "甲乙"), ("丙丁", "丙丁")]),
        ("reserved characters", [("Nova Kept", ""), ("Nova (Kept)", "")]),
    ] {
        let mut d = Document::new(200.0, 200.0);
        let layer = d.layers[0].id;
        for (i, (family, postscript)) in fonts.into_iter().enumerate() {
            let width = [300.0, 800.0][i];
            let info = FileFontInfo { family: family.into(), style: "Regular".into(), postscript: postscript.into(), ..Default::default() };
            let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, width, 700.0).to_path(0.1), advance: width + 100.0 };
            let key = format!("font{i}");
            d.images.insert(key.clone(), ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap()));
            let style = CharStyle { font_family: family.into(), size: 50.0, ..Default::default() };
            let mut t = TextObject::point(Point::new(20.0, 60.0 + 80.0 * i as f64), "x", style);
            t.file_fonts = Some(Box::new(FileFonts::new(vec![FileFont { family: family.into(), style: "Regular".into(), key }], "x")));
            let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            d.insert(Some(layer), usize::MAX, node).unwrap();
        }
        assert_eq!(db.bind_document_file_fonts(&mut d), Vec::<String>::new(), "{case}");

        let back = import(&export_with_report(&d, &PdfOptions::default()).unwrap().bytes).document;
        let mut lines = texts(&back);
        lines.sort_by(|a, b| a.xf.translation().y.total_cmp(&b.xf.translation().y));
        assert_eq!(lines.iter().map(TextObject::plain_text).collect::<Vec<_>>(), ["x", "x"], "{case}: both lines are type");
        let families: Vec<_> = lines.iter().map(|t| t.first_style().font_family.clone()).collect();
        assert_ne!(families[0], families[1], "{case}");
        if case == "unnamed" {
            assert_eq!(families, ["Nameless Kept One", "Nameless Kept Two"]);
        }
        for (t, width) in lines.iter().zip([15.0, 40.0]) {
            let glyphs = vectorcraft_text::layout(db, t).glyphs;
            assert!(glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{case}: drawn in the file's font");
            let ink = glyphs[0].outline.bounding_box().width();
            assert!((ink - width).abs() < 0.1, "{case}: {ink} for {width}");
        }
    }
}
