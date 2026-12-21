//! Type in a font the PDF carries for a family that isn't installed keeps the file's glyphs and
//! their places until its text is edited ([`vectorcraft_doc::FileFonts`]): drawn as it is in the
//! same PDF whose font is installed, saved and read back so, and in the substitute once edited.

use craft::pdf::write::backend as krilla;
use krilla::geom::Point as KPoint;
use krilla::page::PageSettings;
use krilla::text::{Font, GlyphId, KrillaGlyph, TextDirection};
use kurbo::{Point, Rect, Shape};
use vectorcraft_doc::{Document, FILE_FONT_MIME, TextObject};
use vectorcraft_text::{FontDb, FontMatch};

use crate::tests::live_text::{SOURCE_SERIF, outlines, renamed, texts, uninstalled_serif};
use crate::*;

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
    // The two lines share their left edge, font and size, so the import joins them into one object
    // with a hard return between them (#12833).
    let text: Vec<String> = texts(&r.document).iter().flat_map(|t| t.plain_text().split('\n').map(str::to_owned).collect::<Vec<_>>()).collect();
    assert_eq!(text, ["ab", "ab"], "both lines stay live type");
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
