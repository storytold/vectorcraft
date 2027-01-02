//! Real text: type exported as selectable, searchable text in embedded subset fonts with a
//! ToUnicode map, where the outlines would be; fonts whose licence forbids it stay outlines.

use std::sync::Arc;

use craft_geom::{Affine, BezPath, PathData, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientPaint, Paint};
use vectorcraft_doc::text::{Bullet, NumberStyle, ParaList};
use vectorcraft_doc::{CharStyle, Document, Effect, Node, NodeKind, ParaStyle, PathEffect, TextKind, TextObject, TextRun};
use vectorcraft_text::{FALLBACK_FAMILY, FontDb};

use crate::*;

fn style(size: f64) -> CharStyle {
    CharStyle { size, fill: Paint::solid(Color::BLACK), ..Default::default() }
}

/// A document holding `texts`.
fn doc(texts: Vec<TextObject>) -> Document {
    let mut d = Document::new(400.0, 300.0);
    let l = d.layers[0].id;
    for (i, t) in texts.into_iter().enumerate() {
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// The export of `d` with real text (or outlines), content streams left readable.
fn pdf(d: &Document, outline_text: bool) -> ExportReport {
    let settings: PdfSettings =
        serde_json::from_value(json!({"compression": {"compressText": false}, "advanced": {"outlineText": outline_text}})).unwrap();
    export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap()
}

fn import_as(bytes: &[u8], text_as: TextAs) -> Document {
    import_with_report(bytes, &ImportOptions { text_as, ..Default::default() }).unwrap().document
}

/// The text of the type objects of `d`.
fn texts(d: &Document) -> Vec<String> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push(t.plain_text());
        }
    });
    out
}

/// The bounds of the paths of `d` that draw (the outlines type imports as), all together.
fn ink(d: &Document) -> Rect {
    let mut b: Option<Rect> = None;
    d.walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
            && (n.appearance.has_drawn_fill() || n.appearance.has_drawn_stroke())
            && let Some(r) = n.geometric_bounds()
        {
            b = Some(b.map_or(r, |b| b.union(r)));
        }
    });
    b.unwrap()
}

#[test]
fn type_is_written_as_text_in_embedded_subset_fonts() {
    let d = doc(vec![TextObject::point(Point::new(20.0, 60.0), "Hello World", style(24.0))]);
    let r = pdf(&d, false);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let text = String::from_utf8_lossy(&r.bytes);
    assert!(text.contains("/FontFile2") || text.contains("/FontFile3"), "an embedded font program");
    assert!(text.contains("/ToUnicode") && text.contains("/Type0"));
    // A subset: the font's name carries the subset tag.
    assert!(text.contains(&format!("+{}", FALLBACK_FAMILY.replace(' ', ""))), "a subset");
    assert!(text.contains(" Tf") && text.contains("TJ"));
    // Selectable and searchable: reopened, it is type again, spaces included.
    assert_eq!(texts(&import_as(&r.bytes, TextAs::Text)), ["Hello World"]);
    // Outlined text has no font.
    assert!(!String::from_utf8_lossy(&pdf(&d, true).bytes).contains("/Font"));
}

/// Independent character fill alpha is written with both live text and glyph outlines.
#[test]
fn character_fill_opacity_survives_pdf_export() {
    let mut st = style(24.0);
    st.fill_opacity = 0.375;
    let d = doc(vec![TextObject::point(Point::new(20.0, 60.0), "Translucent label", st)]);
    for outline in [false, true] {
        let r = pdf(&d, outline);
        let bytes = String::from_utf8_lossy(&r.bytes);
        assert!(bytes.contains("/ca 0.375"), "missing character fill alpha (outline={outline})");
        if !outline {
            assert_eq!(texts(&import_as(&r.bytes, TextAs::Text)), ["Translucent label"]);
        }
    }
}

/// A see-through fill paints a run's glyphs and bars as one path, under invisible text. An opaque one
/// paints the glyphs as text.
#[test]
fn see_through_decorated_type_paints_one_fill_with_invisible_text() {
    for (underline, strikethrough) in [(true, false), (false, true)] {
        for fill_opacity in [0.5, 1.0] {
            let st = CharStyle { fill_opacity, underline, strikethrough, ..style(40.0) };
            let d = doc(vec![TextObject::point(Point::new(20.0, 60.0), "Hg", st)]);
            assert_eq!(ops(&d).contains("3 Tr"), fill_opacity < 1.0, "{underline}, {strikethrough}, {fill_opacity}");
        }
    }
}

/// A see-through run stays live when overlapping glyphs share one PDF text object.
#[test]
fn see_through_run_outlines_only_overlaps_across_text_objects() {
    for (text, tracking, leading, fill_opacity, outlined) in
        [("HHH", -500.0, 60.0, 0.5, false), ("H\nH", 0.0, 60.0, 0.5, false), ("H\nH", 0.0, 1.0, 0.5, true), ("H\nH", 0.0, 1.0, 1.0, false)]
    {
        let st = CharStyle { fill_opacity, tracking, leading: Some(leading), ..style(48.0) };
        let t = TextObject::point(Point::new(20.0, 80.0), text, st);
        let written = ops(&doc(vec![t]));
        assert!(written.contains(" BT "), "{text:?} at {leading}: expected text");
        assert_eq!(written.contains(" 3 Tr "), outlined, "{text:?} at {leading}, opacity {fill_opacity}");
    }
}

/// Gradient alpha counts when glyphs meet across text objects or with decoration bars.
#[test]
fn gradient_fill_outlines_only_visible_translucent_overlaps() {
    for (text, underline) in [("Hg", true), ("H\nH", false)] {
        for (stop_opacity, fill_opacity, outlined) in [(0.0, 1.0, false), (0.0, 0.5, false), (0.5, 1.0, true), (1.0, 1.0, false)] {
            let mut gradient = Gradient::default();
            for stop in &mut gradient.stops {
                stop.opacity = stop_opacity;
            }
            let fill = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let st = CharStyle { fill, fill_opacity, underline, leading: Some(1.0), ..style(48.0) };
            let t = TextObject::point(Point::new(20.0, 80.0), text, st);
            let written = ops(&doc(vec![t]));
            assert_eq!(written.contains(" 3 Tr "), outlined, "{text:?}, stop opacity {stop_opacity}, fill opacity {fill_opacity}");
        }
    }
}

/// Type that a Transform effect only moves and copies, on the type or on its group, is written as
/// text, the copies too.
#[test]
fn type_copied_by_a_transform_effect_is_written_as_text() {
    let copies = Effect { id: "distort.transform".into(), params: json!({"moveH": 200, "copies": 1}), visible: true };
    for on_group in [false, true] {
        let mut d = Document::new(400.0, 300.0);
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 60.0), "Hello", style(24.0)))));
        if on_group {
            n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        }
        n.appearance.effects.push(copies.clone());
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&back), ["Hello", "Hello"], "on the group: {on_group}");
    }
}

/// Area type 120 points wide holding `text` in `style`, hyphenated (Paragraph panel › Hyphenate)
/// when `hyphenate` is set.
fn hyphenated(text: &str, style: CharStyle, hyphenate: bool) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, text, style);
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 140.0, 280.0)) };
    t.xf = Affine::IDENTITY;
    t.para.hyphenate = hyphenate;
    t
}

/// The characters the canvas draws for the type objects of `d`, in layout order (a hyphen for
/// each glyph that stands for no character), and the origin of each such glyph in document space.
fn drawn_with_hyphens(d: &Document) -> (String, Vec<Point>) {
    let (mut drawn, mut hyphens) = (String::new(), vec![]);
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let text = t.plain_text();
            for g in &vectorcraft_text::layout(FontDb::global(), t).glyphs {
                if g.len == 0 {
                    drawn.push('-');
                    hyphens.push(t.xf * g.origin);
                } else if let Some(c) = text.get(g.byte..).and_then(|s| s.chars().next()).filter(|c| !c.is_control() && *c != '\u{AD}') {
                    drawn.push(c);
                }
            }
        }
    });
    (drawn, hyphens)
}

/// The origins in document space of the glyphs of the type objects of `d` that stand for '-'.
fn hyphen_origins(d: &Document) -> Vec<Point> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let text = t.plain_text();
            let lay = vectorcraft_text::layout(FontDb::global(), t);
            out.extend(lay.glyphs.iter().filter(|g| g.len > 0 && text.get(g.byte..).is_some_and(|s| s.starts_with('-'))).map(|g| t.xf * g.origin));
        }
    });
    out
}

/// The hyphen at the end of a line that area type breaks inside a word (Hyphenate) is written as
/// text: reopened, the export reads each line's characters and then the hyphen where the canvas
/// draws one, the hyphen sits where the canvas draws it, and the type's ink bounds match those of
/// outlined type. Type without paint, written as invisible text, holds the hyphens too.
#[test]
fn line_break_hyphens_are_written_as_text_where_the_canvas_draws_them() {
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    for paint in [Paint::solid(Color::BLACK), Paint::None] {
        let d = doc(vec![hyphenated(text, CharStyle { fill: paint.clone(), ..style(14.0) }, true)]);
        let (drawn, hyphens) = drawn_with_hyphens(&d);
        assert!(!hyphens.is_empty(), "the layout hyphenates: {drawn}");
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        let all = texts(&back).concat();
        let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        assert_eq!(solid(&all), solid(&drawn), "{paint:?}");
        // Each hyphen follows its line's last character, with no space between them.
        assert!(!all.chars().zip(all.chars().skip(1)).any(|(a, b)| a.is_whitespace() && b == '-'), "{paint:?}: {all:?}");
        let got = hyphen_origins(&back);
        for p in &hyphens {
            assert!(got.iter().any(|g| g.distance(*p) < 0.1), "{paint:?}: a hyphen at {p:?}: {got:?}");
        }
    }
    let d = doc(vec![hyphenated(text, style(14.0), true)]);
    let (real, outlined) = (ink(&import_as(&pdf(&d, false).bytes, TextAs::Outlines)), ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines)));
    let off = [real.x0 - outlined.x0, real.y0 - outlined.y0, real.x1 - outlined.x1, real.y1 - outlined.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
    assert!(off < 0.5, "{real:?} vs {outlined:?}");
}

/// The hyphen that a font without one takes from the fallback font is written as text in that font:
/// reopened, the export reads back whole, each hyphen where the canvas draws it.
#[test]
fn a_line_break_hyphen_from_the_fallback_font_is_written_as_text() {
    let font = vectorcraft_text::test_fonts::limited_font("Pdfnohyphen Sans", "PdfnohyphenSans-Regular", "internatolz ").unwrap();
    assert_eq!(FontDb::global().add_font(font), 1);
    let st = CharStyle { font_family: "Pdfnohyphen Sans".into(), ..style(20.0) };
    let d = doc(vec![hyphenated("internationalization internationalization", st, true)]);
    let (drawn, hyphens) = drawn_with_hyphens(&d);
    assert!(!hyphens.is_empty(), "the layout hyphenates: {drawn}");
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    assert_eq!(solid(&texts(&back).concat()), solid(&drawn));
    let got = hyphen_origins(&back);
    for p in &hyphens {
        assert!(got.iter().any(|g| g.distance(*p) < 0.1), "a hyphen at {p:?}: {got:?}");
    }
}

#[test]
#[ignore = "requires pinned language data; run in packed-hyphenation workflow"]
fn rfc93_packed_regional_pdf_de_ch() {
    assert!(std::env::var_os("VECTORCRAFT_EXPECT_PROOF_PATTERNS").is_some(), "packed data is required for this validation");
    let text = "Silbentrennung Silbentrennung Silbentrennung Silbentrennung";
    let mut s = style(14.0);
    s.language = Some("de-CH".into());
    let d = doc(vec![hyphenated(text, s, true)]);
    let (drawn, hyphens) = drawn_with_hyphens(&d);
    assert!(!hyphens.is_empty(), "de-CH layout must use embedded patterns: {drawn:?}");
    let solid = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    let all = texts(&back).concat();
    assert_eq!(solid(&all), solid(&drawn), "exported text must follow the canvas layout");
    let got = hyphen_origins(&back);
    for p in &hyphens {
        assert!(got.iter().any(|g| g.distance(*p) < 0.1), "hyphen at {p:?}: {got:?}");
    }
}

/// Right-to-left area type broken at its soft hyphens writes each hyphen as text where the canvas
/// draws it, and its letters come back in their order. Skipped without a font that covers Hebrew.
#[test]
fn line_break_hyphens_of_right_to_left_lines_are_written_as_text_where_the_canvas_draws_them() {
    let db = FontDb::global();
    let Some(face) = super::hebrew_face() else {
        eprintln!("SKIPPED: line_break_hyphens_of_right_to_left_lines_are_written_as_text_where_the_canvas_draws_them; no font covers Hebrew");
        return;
    };
    let text = "שלוםעולם\u{AD}גדולמאוד\u{AD}ומאוד ירושלים\u{AD}שלזהב\u{AD}ובתלאביב";
    let mut t = hyphenated(text, CharStyle { font_family: face.family.clone(), ..style(14.0) }, true);
    t.para.justify = vectorcraft_doc::Justify::Auto;
    let lines = vectorcraft_text::layout(db, &t).lines.len();
    let d = doc(vec![t]);
    let (_, hyphens) = drawn_with_hyphens(&d);
    assert!(!hyphens.is_empty(), "the lines break at soft hyphens");
    let r = pdf(&d, false);
    // Each line's letters are still marked as written in reverse (/ReversedChars), the hyphenated
    // lines too.
    let reversed = String::from_utf8_lossy(&r.bytes).matches("/ReversedChars").count();
    assert!(reversed >= lines, "{reversed} reversed runs for {lines} lines");
    let back = import_as(&r.bytes, TextAs::Text);
    let got = hyphen_origins(&back);
    for p in &hyphens {
        assert!(got.iter().any(|g| g.distance(*p) < 0.1), "a hyphen at {p:?}: {got:?}");
    }
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).collect::<String>();
    assert_eq!(letters(&texts(&back).concat()), letters(text));
}

/// The kashidas of justified Arabic type (Insert Kashidas), which stand for no character either,
/// are drawn as paths: reopened, the type holds its letters and no hyphen or tatweel. Skipped
/// without an OpenType font that covers Arabic and the tatweel.
#[test]
fn kashidas_are_not_written_as_hyphens() {
    let db = FontDb::global();
    let Some(face) = ["Noto Sans Arabic", "Arial", "Geeza Pro"]
        .into_iter()
        .filter_map(|f| db.face(f, "Regular"))
        .find(|f| f.covers('ب') && f.covers('د') && f.covers('\u{0640}'))
    else {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "Noto Sans Arabic is required");
        eprintln!("SKIPPED: kashidas_are_not_written_as_hyphens; no font covers Arabic and the tatweel");
        return;
    };
    let text = "كتب ورد محمد";
    let mut t = TextObject::point(Point::ZERO, text, CharStyle { font_family: face.family.clone(), ..style(20.0) });
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(20.0, 20.0, 320.0, 280.0)) };
    t.xf = Affine::IDENTITY;
    t.para.justify = vectorcraft_doc::Justify::JustifyAll;
    t.para.kashida = vectorcraft_doc::text::Kashida::Medium;
    let tatweel = face.glyph_for('\u{0640}');
    assert!(
        vectorcraft_text::layout(db, &t).glyphs.iter().any(|g| g.len == 0 && g.gid == tatweel),
        "{}: justified layout inserts a kashida",
        face.family
    );
    let back = texts(&import_as(&pdf(&doc(vec![t]), false).bytes, TextAs::Text));
    assert!(!back.is_empty(), "{}: the PDF's type comes back", face.family);
    assert!(!back.concat().contains(['-', '\u{2010}', '\u{0640}']), "{back:?}");
    // Every letter comes back, at least as often as the text holds it (the justified words may
    // come back as type objects of their own).
    let all = back.concat();
    let count = |s: &str, c: char| s.chars().filter(|&x| x == c).count();
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        assert!(count(&all, c) >= count(text, c), "{c}: {back:?}");
    }
}

/// Area type without Hyphenate comes back with its characters only, and no hyphen.
#[test]
fn type_without_line_break_hyphens_comes_back_without_hyphens() {
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    let d = doc(vec![hyphenated(text, style(14.0), false)]);
    let (drawn, hyphens) = drawn_with_hyphens(&d);
    assert!(hyphens.is_empty(), "{drawn}");
    let all = texts(&import_as(&pdf(&d, false).bytes, TextAs::Text)).concat();
    assert_eq!(all.split_whitespace().collect::<String>(), text.split_whitespace().collect::<String>());
}

/// The marker of a hyphenated bulleted list, which stands for no character of the text either, is
/// not written as a hyphen: reopened, the type holds one hyphen for each line-break hyphen only.
#[test]
fn list_markers_are_not_written_as_line_break_hyphens() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    for bullet in [Bullet::Dash, Bullet::Dot] {
        let mut t = hyphenated(text, style(14.0), true);
        t.para.list = Some(ParaList::bulleted(bullet));
        let lay = vectorcraft_text::layout(FontDb::global(), &t);
        assert!(!lay.markers.is_empty(), "{bullet:?}: the paragraph has a marker");
        let breaks = lay.glyphs.iter().enumerate().filter(|&(i, g)| g.len == 0 && lay.marker_of(i).is_none()).count();
        assert!(breaks > 0, "{bullet:?}: the layout hyphenates");
        let all = texts(&import_as(&pdf(&doc(vec![t]), false).bytes, TextAs::Text)).concat();
        assert_eq!(all.matches(['-', '\u{2010}']).count(), breaks, "{bullet:?}: {all:?}");
    }
}

/// A curve type runs along.
fn arc() -> PathData {
    let mut p = BezPath::new();
    p.move_to((20.0, 250.0));
    p.curve_to((120.0, 150.0), (260.0, 150.0), (380.0, 250.0));
    PathData::from_bezpath(&p)
}

#[test]
fn real_text_lands_within_half_a_point_of_the_outlines() {
    let plain = TextObject::point(Point::new(20.0, 60.0), "Hg fly", style(36.0));
    let mut turned = TextObject::point(Point::new(60.0, 160.0), "Wave AV", CharStyle { h_scale: 80.0, tracking: 120.0, ..style(30.0) });
    turned.xf *= Affine::rotate(-0.5) * Affine::skew(0.2, 0.0);
    let mut mixed = TextObject::point(Point::new(200.0, 60.0), "", style(20.0));
    mixed.runs = vec![
        TextRun { text: "x".into(), style: style(20.0), inline: None },
        TextRun { text: "2".into(), style: CharStyle { baseline_shift: 8.0, v_scale: 140.0, ..style(12.0) }, inline: None },
        TextRun { text: " o".into(), style: CharStyle { rotation: 20.0, ..style(20.0) }, inline: None },
        TextRun { text: "k".into(), style: CharStyle { rotation: 90.0, ..style(20.0) }, inline: None },
    ];
    let mut on_path = TextObject::point(Point::ZERO, "along the arc", style(18.0));
    on_path.kind = TextKind::OnPath { path: arc(), start: 0.0, end: None };
    on_path.xf = Affine::IDENTITY;
    for t in [plain, turned, mixed, on_path] {
        let what = t.plain_text();
        let d = doc(vec![t]);
        let real = import_as(&pdf(&d, false).bytes, TextAs::Outlines);
        let outlined = import_as(&pdf(&d, true).bytes, TextAs::Outlines);
        let (a, b) = (ink(&real), ink(&outlined));
        let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(off < 0.5, "{what}: {a:?} vs {b:?}");
        assert_eq!(texts(&import_as(&pdf(&d, false).bytes, TextAs::Text)).concat().replace(' ', ""), what.replace(' ', ""), "{what}");
    }
}

/// A page that ends at the ink of its type opens without a clip group, though the boxes of the lines
/// reach past it. One that cuts the letters clips them, with a note.
#[test]
fn type_on_a_page_as_large_as_its_ink_opens_without_a_clip() {
    let at = Point::new(60.0, 160.0);
    let level = TextObject::point(at, "Title", style(40.0));
    let vertical = TextObject { vertical: true, ..level.clone() };
    let turned = TextObject { xf: level.xf * Affine::rotate(-0.5), ..level.clone() };
    let on_path = TextObject { kind: TextKind::OnPath { path: arc(), start: 0.0, end: None }, xf: Affine::IDENTITY, ..level.clone() };
    // The lines after the first don't fit the frame.
    let mut overset = TextObject::point(at, "Title words that are long", style(40.0));
    (overset.kind, overset.xf) = (TextKind::Area { frame: shapes::rectangle(Rect::new(60.0, 100.0, 160.0, 160.0)) }, Affine::IDENTITY);
    for (what, t) in [("level", level), ("vertical", vertical), ("turned", turned), ("on a path", on_path), ("overset", overset)] {
        let mut d = doc(vec![t]);
        let drawn = vectorcraft_effects::outline_art(None, &d.layers[0].children().unwrap()[0], None).unwrap();
        let ink = drawn.visual_bounds().unwrap();
        for (page, clipped) in [(ink, false), (ink.inflate(-1.0, -1.0), true)] {
            d.artboards[0].rect = page;
            let r = import_with_report(&pdf(&d, false).bytes, &ImportOptions::default()).unwrap();
            let mut clips = 0;
            r.document.walk(|n| clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
            assert_eq!(texts(&r.document).concat(), "Title", "{what}, clipped: {clipped}");
            assert_eq!(clips > 0, clipped, "{what}: {clips} clip groups");
            assert_eq!(r.warnings.iter().any(|w| w == PAST_PAGE_NOTE), clipped, "{what}: {:?}", r.warnings);
        }
    }
}

/// Type on an open path that starts before the path writes only the characters drawn on the path,
/// as text and as outlines.
#[test]
fn type_starting_before_its_open_path_writes_only_what_is_drawn() {
    let mut line = BezPath::new();
    line.move_to((20.0, 150.0));
    line.line_to((380.0, 150.0));
    let mut t = TextObject::point(Point::ZERO, "A C DEF", style(20.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    t.xf = Affine::IDENTITY;
    let laid = vectorcraft_text::layout(FontDb::global(), &t);
    // Four glyphs, two of them spaces, and a little more before the start: "DEF" is drawn.
    let lead: f64 = laid.glyphs.iter().take(4).map(|g| g.advance).sum::<f64>() + 1.0;
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: -lead / 360.0, end: None };
    let d = doc(vec![t]);
    assert_eq!(texts(&import_as(&pdf(&d, false).bytes, TextAs::Text)).concat(), "DEF");
    let outlined = ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines));
    assert!(outlined.x0 > 20.0 - 1e-6, "{outlined:?}");
}

/// Area type 200 points wide holding `text`, its paragraphs in lists `lists`, with an 18 pt
/// hanging indent.
fn listed(text: &str, lists: &[Option<ParaList>]) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, text, style(12.0));
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 20.0, 220.0, 280.0)) };
    t.xf = Affine::IDENTITY;
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let styles = lists.iter().map(|&list| ParaStyle { list, ..t.para.clone() }).collect();
    t.set_paragraph_styles(styles);
    t
}

/// The origins (document space) of the glyphs of each list marker of the type objects of `d`, in
/// the order they are drawn, the marker's tab left out.
fn marker_origins(d: &Document) -> Vec<Vec<Point>> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let lay = vectorcraft_text::layout(FontDb::global(), t);
            for m in &lay.markers {
                out.push(m.glyphs.clone().filter(|&i| i != m.tab).map(|i| t.xf * lay.glyphs[i].origin).collect());
            }
        }
    });
    out
}

/// Each glyph of the type objects of `d` that stands for characters of its text: the first of
/// them and the glyph's origin in document space.
fn glyph_chars(d: &Document) -> Vec<(char, Point)> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let text = t.plain_text();
            for g in vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().filter(|g| g.len > 0) {
                if let Some(c) = text.get(g.byte..).and_then(|s| s.chars().next()) {
                    out.push((c, t.xf * g.origin));
                }
            }
        }
    });
    out
}

/// Does `text` hold `a` before `b`?
fn before(text: &str, a: &str, b: &str) -> bool {
    matches!((text.find(a), text.find(b)), (Some(x), Some(y)) if x < y)
}

/// `back`, the export of `d` reopened, has glyphs of the characters `drawn` (each list marker's,
/// in the order the canvas draws them) within `near` points of where `d` draws its markers'
/// glyphs.
fn assert_markers_in_place(d: &Document, back: &Document, drawn: &[&str], near: f64) {
    let want = marker_origins(d);
    assert_eq!(want.len(), drawn.len(), "{drawn:?}");
    let got = glyph_chars(back);
    for (origins, chars) in want.iter().zip(drawn) {
        assert_eq!(origins.len(), chars.chars().count(), "{chars}");
        for (p, c) in origins.iter().zip(chars.chars()) {
            assert!(got.iter().any(|(gc, gp)| *gc == c && gp.distance(*p) < near), "{c:?} at {p:?}: {got:?}");
        }
    }
}

/// List markers (Paragraph panel › Bullets and Numbered List) are written as text: reopened, the
/// export holds each bullet and number as characters, before its paragraph's text and where the
/// canvas draws them, and the page looks as it does with outlined type.
#[test]
fn list_markers_are_written_as_text_where_the_canvas_draws_them() {
    let number = Some(ParaList::numbered(NumberStyle::Arabic));
    for (bullet, character) in [(Bullet::Dot, "\u{2022}"), (Bullet::Dash, "\u{2013}"), (Bullet::Circle, "\u{25E6}"), (Bullet::Square, "\u{25AA}")] {
        let bullet = Some(ParaList::bulleted(bullet));
        let t = listed("alpha beta gamma delta epsilon zeta eta theta\nbullet\nfirst\nsecond", &[bullet, bullet, number, number]);
        let d = doc(vec![t]);
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        let all = texts(&back).concat();
        assert_eq!(all.matches(character).count(), 2, "{all}");
        assert!(before(&all, character, "alpha") && before(&all, "1.", "first") && before(&all, "2.", "second"), "{all}");
        assert_markers_in_place(&d, &back, &[character, character, "1.", "2."], 0.1);
        let (real, outlined) = (ink(&import_as(&pdf(&d, false).bytes, TextAs::Outlines)), ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines)));
        let off =
            [real.x0 - outlined.x0, real.y0 - outlined.y0, real.x1 - outlined.x1, real.y1 - outlined.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(off < 0.5, "{character}: {real:?} vs {outlined:?}");
    }
}

/// A right-to-left numbered paragraph's number is written as its characters where the canvas
/// draws them (the period, then 1 and 2, from the left), and the paragraph's own text comes back
/// as it does without a list.
#[test]
fn a_right_to_left_number_is_written_as_text_where_the_canvas_draws_it() {
    let hebrew = "שלום עולם";
    let mut plain = listed(hebrew, &[None]);
    plain.edit_paras(None, |p| p.justify = vectorcraft_doc::Justify::Auto);
    let mut numbered = plain.clone();
    numbered.edit_paras(None, |p| p.list = Some(ParaList::numbered(NumberStyle::Arabic)));
    numbered.list_count = 11;
    let d = doc(vec![numbered]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    // The reader tracks a reopened right-to-left line as a whole, and the gap before the number
    // comes back as a space of the Hebrew font's width, so the number may sit up to a tenth of an
    // em (1.2 pt) away; its characters keep their spacing to within 0.1 pt.
    assert_markers_in_place(&d, &back, &[".12"], 1.2);
    let drawn = marker_origins(&d).concat();
    let got = glyph_chars(&back);
    let at = |c: char| got.iter().find(|(gc, _)| *gc == c).map(|(_, p)| p.x);
    for (k, (a, b)) in [('.', '1'), ('1', '2')].into_iter().enumerate() {
        let (Some(pa), Some(pb), Some(da), Some(db)) = (at(a), at(b), drawn.get(k), drawn.get(k + 1)) else {
            panic!("{a:?} and {b:?} in {got:?}");
        };
        assert!(((pb - pa) - (db.x - da.x)).abs() < 0.1, "{a:?} to {b:?}: {} against {}", pb - pa, db.x - da.x);
    }
    let without = texts(&import_as(&pdf(&doc(vec![plain]), false).bytes, TextAs::Text)).concat();
    let all = texts(&back).concat();
    assert!(all.contains(without.trim()), "{all:?} holds {without:?}");
}

/// Type on a path writes its bullet as text where the canvas draws it along the path.
#[test]
fn a_bullet_on_a_path_is_written_as_text_where_the_canvas_draws_it() {
    let mut t = TextObject::point(Point::ZERO, "along the arc", style(18.0));
    t.kind = TextKind::OnPath { path: arc(), start: 0.0, end: None };
    t.xf = Affine::IDENTITY;
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    let d = doc(vec![t]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert!(texts(&back).concat().contains('\u{2022}'), "{:?}", texts(&back));
    assert_markers_in_place(&d, &back, &["\u{2022}"], 0.3);
}

/// Threaded frames write each marker their layouts draw as text, the number of the paragraph the
/// first frame splits included, in each frame where the canvas draws it.
#[test]
fn numbers_in_threaded_frames_are_written_as_text_in_each_frame() {
    let numbered =
        ParaStyle { list: Some(ParaList::numbered(NumberStyle::Arabic)), left_indent: 18.0, first_line_indent: -18.0, ..Default::default() };
    let frame = |r: Rect| {
        let mut t = TextObject::point(Point::ZERO, "", style(12.0));
        t.kind = TextKind::Area { frame: shapes::rectangle(r) };
        t.xf = Affine::IDENTITY;
        t
    };
    let (mut a, mut b) = (frame(Rect::new(20.0, 20.0, 180.0, 80.0)), frame(Rect::new(200.0, 20.0, 360.0, 280.0)));
    let text = format!("One\nTwo\n{}\nFour", "The quick brown fox jumps over the lazy dog. ".repeat(4));
    let story = vec![TextRun { text, style: style(12.0), inline: None }];
    let parts = vectorcraft_text::thread::distribute(FontDb::global(), &[&a, &b], &story, &vec![numbered; 4]);
    for (f, part) in [&mut a, &mut b].into_iter().zip(&parts) {
        f.runs = part.runs.clone();
        f.set_paragraph_styles(part.paras.clone());
        f.list_count = part.list_count;
    }
    let first = a.plain_text();
    assert!(first.contains("quick") && !first.ends_with('\n'), "the first frame splits the third paragraph: {first:?}");
    let d = doc(vec![a, b]);
    let mut drawn: Vec<String> = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            drawn.extend(vectorcraft_text::layout(FontDb::global(), t).markers.into_iter().map(|m| m.text));
        }
    });
    assert!(drawn.contains(&"4.".to_string()), "{drawn:?}");
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_markers_in_place(&d, &back, &drawn.iter().map(String::as_str).collect::<Vec<_>>(), 0.1);
}

/// The numbers of list paragraphs at a deeper level are written as text where the canvas draws
/// them, 18 pt further in, each level with its own count.
#[test]
fn numbers_at_a_deeper_list_level_are_written_as_text_where_the_canvas_draws_them() {
    let number = |level| Some(ParaList::numbered(NumberStyle::Arabic).at_level(level));
    let d = doc(vec![listed("first\nsecond\nthird\nfourth", &[number(1), number(2), number(2), number(1)])]);
    let origins = marker_origins(&d);
    let x = |m: usize| origins.get(m).and_then(|o| o.first()).map_or(f64::NAN, |p| p.x);
    assert!((x(1) - x(0) - 18.0).abs() < 1e-6 && (x(3) - x(0)).abs() < 1e-6, "{origins:?}");
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    let all = texts(&back).concat();
    assert!(before(&all, "1.", "first") && before(&all, "2.", "third") && all.matches("2.").count() == 2, "{all}");
    assert_markers_in_place(&d, &back, &["1.", "1.", "2.", "2."], 0.1);
}

/// The glyphs of the type of `d` in the order drawn: each one's face and id, and where its origin is.
fn drawn_glyphs(d: &Document) -> Vec<((u32, u32), Point)> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.extend(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().map(|g| ((g.font_id, g.gid), t.xf * g.xf * Point::ORIGIN)));
        }
    });
    out
}

/// The type of `back`, the export of `d` reopened, draws the glyphs of `d` in their places.
fn assert_same_glyphs(d: &Document, back: &Document, what: &str) {
    assert_glyphs_near(&drawn_glyphs(back), &drawn_glyphs(d), 0.1, what);
}

/// The glyphs `got` are those of `want` in the same order, each of them less than `reach` points from its place.
fn assert_glyphs_near(got: &[((u32, u32), Point)], want: &[((u32, u32), Point)], reach: f64, what: &str) {
    let ids = |glyphs: &[((u32, u32), Point)]| glyphs.iter().map(|(id, _)| *id).collect::<Vec<_>>();
    assert_eq!(ids(got), ids(want), "{what}");
    for ((id, at), (_, wanted)) in got.iter().zip(want) {
        assert!(at.distance(*wanted) < reach, "{what}: glyph {id:?} at {at:?} for {wanted:?}");
    }
}

/// The text of the type of `d` in stretches of the same OpenType features, each with them.
fn featured(d: &Document) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    d.walk(|n| {
        let NodeKind::Text(t) = &n.kind else { return };
        for run in &t.runs {
            let features = run.style.features.join(" ");
            match out.last_mut() {
                Some((text, last)) if *last == features => text.push_str(&run.text),
                _ => out.push((run.text.clone(), features)),
            }
        }
    });
    out
}

/// Old style figures, small capitals, a fraction, an ordinal and a discretionary ligature open as live
/// type that draws the same glyphs in the same places, with the feature on the words that had it. The
/// same figures without it in the same line have none. Standard ligatures stay disabled when they
/// would prevent the discretionary ligature from forming. A ligature of small capitals keeps both
/// features. The first glyph can identify its face even when an OpenType feature supplies its form.
#[test]
fn opentype_forms_come_back_with_their_features() {
    use crate::import_forms::LOST_FORMS_NOTE;
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, TYPED_LIGATURES_FAMILY, substitutions_in_text_font, typed_ligatures_font};
    type Row = (&'static str, &'static [(&'static str, &'static str)]);
    const SANS: &str = "Source Sans 3";
    FontDb::global().add_font(substitutions_in_text_font().unwrap());
    FontDb::global().add_font(typed_ligatures_font(TYPED_LIGATURES_FAMILY).unwrap());
    let rows: [Row; _] = [
        (SANS, &[("1984", "onum")]),
        (SANS, &[("1984 ", ""), ("1984", "onum")]),
        (SANS, &[("Hello World", "smcp")]),
        (SANS, &[("1/2", "frac"), (" cup", "")]),
        (SANS, &[("2a", "ordn")]),
        (SANS, &[("plain 1/2", "")]),
        (SUBSTITUTIONS_IN_TEXT_FAMILY, &[("xfiy", "dlig")]),
        (SUBSTITUTIONS_IN_TEXT_FAMILY, &[("xcbiy", "-liga dlig")]),
        (SUBSTITUTIONS_IN_TEXT_FAMILY, &[("ab", "")]),
        (SUBSTITUTIONS_IN_TEXT_FAMILY, &[("cb", "")]),
        (TYPED_LIGATURES_FAMILY, &[("xbb", "dlig smcp")]),
    ];
    for (family, runs) in rows {
        let set = |features: &str| CharStyle {
            font_family: family.into(),
            features: features.split_whitespace().map(str::to_string).collect(),
            ..style(24.0)
        };
        let mut t = TextObject::point(Point::new(20.0, 80.0), "", style(24.0));
        t.runs = runs.iter().map(|(text, features)| TextRun::new(*text, set(features))).collect();
        let d = doc(vec![t]);
        let report = import_with_report(&pdf(&d, false).bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
        let back = report.document;
        let found = featured(&back);
        let found: Vec<(&str, &str)> = found.iter().map(|(text, features)| (text.as_str(), features.as_str())).collect();
        assert_eq!(found, runs);
        assert_same_glyphs(&d, &back, &format!("{runs:?}"));
        if family == SUBSTITUTIONS_IN_TEXT_FAMILY && matches!(runs, [("ab" | "cb", "")]) {
            if runs[0].0 == "cb" {
                let face = FontDb::global().face(family, "Regular").unwrap();
                let glyphs = drawn_glyphs(&d);
                assert_eq!(glyphs.len(), 1, "The font draws a standard ligature.");
                assert_eq!(glyphs[0].0, (face.id(), face.glyph_for('V')));
            }
            assert_eq!(texts(&back), [runs[0].0]);
            back.walk(|n| {
                if let NodeKind::Text(t) = &n.kind {
                    assert!(t.runs.iter().all(|run| run.style.features.is_empty() && run.style.glyph_alternate.is_none()));
                }
            });
            assert!(!report.warnings.iter().any(|note| note == LOST_FORMS_NOTE), "{:?}", report.warnings);
        }
    }
}

/// Type at 24 pt in `family`, each of `runs` a text with its OpenType features.
fn featured_type(family: &str, tracking: f64, runs: &[(&str, &str)]) -> TextObject {
    let set = |features: &str| CharStyle {
        font_family: family.into(),
        tracking,
        features: features.split_whitespace().map(str::to_string).collect(),
        ..style(24.0)
    };
    let mut t = TextObject::point(Point::new(20.0, 80.0), "", set(""));
    t.runs = runs.iter().map(|(text, features)| TextRun::new(*text, set(features))).collect();
    t
}

/// Type with its standard ligatures turned off opens with them off and each letter where it was. The feature is
/// on the whole line, or only on the words that need it where the file draws a ligature of the font in the line.
#[test]
fn letters_drawn_one_by_one_open_with_their_ligatures_off() {
    const SANS: &str = "Source Sans 3";
    const SERIF: &str = "Source Serif 4";
    type Row = (&'static str, f64, &'static [(&'static str, &'static str)]);
    let rows: [Row; _] = [
        (SANS, 0.0, &[("office", "-liga")]),
        (SERIF, 0.0, &[("office", "-liga")]),
        (SERIF, 30.0, &[("office", "-liga")]),
        (SERIF, 0.0, &[("An office is fit", "-liga")]),
        (SERIF, 0.0, &[("office", "-liga"), (" fit", "")]),
        (SERIF, 0.0, &[("fit a ", ""), ("stiff", "-liga"), (" one", "")]),
        // A ligature and letters that the font would join in one word.
        (SERIF, 0.0, &[("fi", ""), ("toffice", "-liga")]),
        (SANS, 0.0, &[("office ", "-liga"), ("1984", "-liga onum")]),
    ];
    for (family, tracking, runs) in rows {
        let what = format!("{runs:?} in {family}, tracked {tracking}");
        let text: String = runs.iter().map(|(text, _)| *text).collect();
        let d = doc(vec![featured_type(family, tracking, runs)]);
        let joined = doc(vec![featured_type(family, tracking, &[(text.as_str(), "")])]);
        assert!(drawn_glyphs(&joined).len() < drawn_glyphs(&d).len(), "{what}: the font joins letters of it");
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&back), [text]);
        let found = featured(&back);
        let found: Vec<(&str, &str)> = found.iter().map(|(text, features)| (text.as_str(), features.as_str())).collect();
        assert_eq!(found, runs, "{what}");
        assert_same_glyphs(&d, &back, &what);
    }
}

/// A letter in the form that the font's ligature features give it keeps that form beside letters that the file draws
/// one by one, in the same word and in another one. Where the font gives the form only after a ligature, it goes
/// with the ligature, and the import notes that.
#[test]
fn a_form_of_the_ligature_features_stays_beside_letters_drawn_one_by_one() {
    use crate::import_forms::LOST_FORMS_NOTE;
    use vectorcraft_text::test_fonts::{SOURCE_SANS, Substitution, with_features};
    const ALONE: &str = "Ligature Formtest Sans";
    const AFTER: &str = "Ligature Aftertest Sans";
    let db = FontDb::global();
    let (joins, form) = (Substitution::Ligature("fi", 'F'), Substitution::Single(&[('a', 'A')]));
    let names = (ALONE, "Regular", "Version 1.000", "LigatureFormtestSans-Regular");
    db.add_font(with_features(SOURCE_SANS, names, &[(b"clig", &[1]), (b"liga", &[0])], &[joins, form]).unwrap());
    let names = (AFTER, "Regular", "Version 1.000", "LigatureAftertestSans-Regular");
    db.add_font(with_features(SOURCE_SANS, names, &[(b"liga", &[0, 1])], &[joins, Substitution::After('F', "a", 2), form]).unwrap());
    let open = |d: &Document| import_with_report(&pdf(d, false).bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    let notes = |warnings: &[String]| warnings.iter().filter(|note| *note == LOST_FORMS_NOTE).count();

    let gid = |family: &str, c: char| FontDb::global().face(family, "Regular").unwrap().glyph_for(c);
    let rows: [&[(&str, &str)]; 2] = [&[("fi", "-liga"), ("a", "")], &[("fi ", "-liga"), ("a", ""), ("n", "-liga")]];
    for runs in rows {
        let d = doc(vec![featured_type(ALONE, 0.0, runs)]);
        assert!(drawn_glyphs(&d).iter().any(|((_, glyph), _)| *glyph == gid(ALONE, 'A')), "{runs:?}: the letter has its form");
        let report = open(&d);
        let found = featured(&report.document);
        let found: Vec<(&str, &str)> = found.iter().map(|(text, features)| (text.as_str(), features.as_str())).collect();
        assert_eq!(found, runs);
        assert_same_glyphs(&d, &report.document, &format!("{runs:?}"));
        assert_eq!(notes(&report.warnings), 0, "{runs:?}: {:?}", report.warnings);
    }

    let mut t = featured_type(AFTER, 0.0, &[("fi", "-liga"), ("a", "")]);
    t.runs[1].style.glyph_alternate = Some(FontDb::global().face(AFTER, "Regular").unwrap().choice('a', gid(AFTER, 'A')));
    let d = doc(vec![t]);
    let drawn: Vec<u32> = drawn_glyphs(&d).into_iter().map(|((_, glyph), _)| glyph).collect();
    assert_eq!(drawn, ['f', 'i', 'A'].map(|c| gid(AFTER, c)));
    let report = open(&d);
    let opened: Vec<u32> = drawn_glyphs(&report.document).into_iter().map(|((_, glyph), _)| glyph).collect();
    assert_eq!(opened, ['f', 'i', 'a'].map(|c| gid(AFTER, c)));
    assert_eq!(notes(&report.warnings), 1, "{:?}", report.warnings);
}

/// Letterspaced type has no ligatures, and it opens with its letterspacing alone. Only close to the smallest
/// letterspacing that turns them off does the feature come with it.
#[test]
fn letterspaced_type_opens_without_a_feature_for_its_ligatures() {
    for (tracking, features) in [(-60.0, ""), (60.0, "-liga"), (100.0, "")] {
        let what = format!("tracked {tracking}");
        let d = doc(vec![featured_type("Source Serif 4", tracking, &[("office", "")])]);
        assert_eq!(drawn_glyphs(&d).len(), "office".len(), "{what}: a glyph for each letter");
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(featured(&back), [("office".to_string(), features.to_string())], "{what}");
        assert_same_glyphs(&d, &back, &what);
    }
}

#[test]
fn letters_drawn_one_by_one_on_a_path_open_with_their_ligatures_off() {
    let text = "an office on a hill";
    let kind = TextKind::OnPath { path: arc(), start: 0.0, end: None };
    let d = doc(vec![TextObject { kind, xf: Affine::IDENTITY, ..featured_type("Source Serif 4", 0.0, &[(text, "-liga")]) }]);
    assert_eq!(drawn_glyphs(&d).len(), text.len(), "a glyph for each character");
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    let mut on_path = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            on_path.push(matches!(t.kind, TextKind::OnPath { .. }));
        }
    });
    assert_eq!(on_path, [true]);
    assert_eq!(featured(&back), [(text.to_string(), "-liga".to_string())]);
    assert_glyphs_near(&drawn_glyphs(&back), &drawn_glyphs(&d), 0.5, text);
}

/// Type in a font that is not installed opens without the feature, also where the font that is shown in its
/// place joins letters.
#[test]
fn letters_of_a_font_that_is_not_installed_open_without_a_ligature_feature() {
    let shown = FontDb::global().face(FALLBACK_FAMILY, "Regular").unwrap();
    // The letters are as wide as those of the font shown, so the line needs no letterspacing.
    let widths: Vec<String> = ('c'..='o').map(|c| (shown.advance(shown.glyph_for(c)) * 1000.0 / shown.units_per_em()).to_string()).collect();
    let widths = widths.join(" ");
    let font = format!("<< /Type /Font /Subtype /Type1 /BaseFont /Vctestmissing-Regular /FirstChar 99 /LastChar 111 /Widths [{widths}] >>");
    let back = import_as(&super::actual_text::custom_pdf("(office) Tj", font.as_bytes(), "", &[]), TextAs::Text);
    assert!(drawn_glyphs(&back).len() < "office".len(), "the font shown joins letters");
    assert_eq!(featured(&back), [("office".to_string(), String::new())]);
}

/// Letters that the file draws one by one stay apart with a mark below them too, and a ligature that the file
/// draws stays whole with its mark.
#[test]
fn letters_with_a_mark_below_them_open_as_the_file_draws_them() {
    use super::actual_text::{custom_pdf, stream, to_unicode};
    const SERIF: &str = "Source Serif 4";
    type Case = (&'static str, &'static [(&'static str, &'static str)]);
    let db = FontDb::global();
    let face = db.face(SERIF, "Regular").unwrap();
    let joined = vectorcraft_text::layout(db, &featured_type(SERIF, 0.0, &[("fi", "")]));
    assert_eq!(joined.glyphs.len(), 1, "the font joins the letters");
    // In the font of the file, "a" is the code of the ligature and "b" that of the mark.
    let glyph = |code: char| match code {
        'a' => joined.glyphs[0].gid,
        'b' => face.glyph_for('\u{331}'),
        _ => face.glyph_for(code),
    };
    let widths: Vec<String> = ('a'..='t').map(|code| (face.advance(glyph(code)) * 1000.0 / face.units_per_em()).to_string()).collect();
    let font = format!(
        "<< /Type /Font /Subtype /Type1 /BaseFont /SourceSerif4-Regular /FirstChar 97 /LastChar 116 /Widths [{}] /ToUnicode 6 0 R >>",
        widths.join(" ")
    );
    let map = to_unicode(&[("61", "00660069"), ("62", "0331"), ("66", "0066"), ("69", "0069"), ("74", "0074")]);
    let map = [stream("", map.as_bytes())];
    let cases: [Case; _] =
        [("fibt", &[("fi\u{331}t", "-liga")]), ("abt", &[("fi\u{331}t", "")]), ("abtfib", &[("fi\u{331}", ""), ("tfi\u{331}", "-liga")])];
    for (codes, want) in cases {
        let back = import_as(&custom_pdf(&format!("({codes}) Tj"), font.as_bytes(), "", &map), TextAs::Text);
        let found = featured(&back);
        let found: Vec<(&str, &str)> = found.iter().map(|(text, features)| (text.as_str(), features.as_str())).collect();
        assert_eq!(found, want, "{codes}");
        let drawn: Vec<u32> = drawn_glyphs(&back).iter().map(|((_, gid), _)| *gid).collect();
        assert_eq!(drawn, codes.chars().map(glyph).collect::<Vec<_>>(), "{codes}");
    }
}

/// A discretionary ligature and the glyphs around it keep their positions when the ligature
/// has its own tracking.
#[test]
fn a_ligature_keeps_its_own_tracking() {
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    let db = FontDb::global();
    db.add_font(substitutions_in_text_font().unwrap());
    let plain = CharStyle { font_family: SUBSTITUTIONS_IN_TEXT_FAMILY.into(), features: vec!["dlig".into()], ..style(24.0) };
    let mut t = TextObject::point(Point::new(20.0, 80.0), "", plain.clone());
    let tracked = CharStyle { tracking: 100.0, ..plain.clone() };
    t.runs = vec![TextRun::new("x", plain.clone()), TextRun::new("fi", tracked), TextRun::new("y", plain)];
    let d = doc(vec![t]);
    let face = db.face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").unwrap();
    let glyphs = drawn_glyphs(&d);
    assert_eq!(glyphs.len(), 3);
    assert_eq!(glyphs[1].0, (face.id(), face.glyph_for('W')));
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(texts(&back), ["xfiy"]);
    assert_same_glyphs(&d, &back, "tracking after a discretionary ligature");
}

/// Type `text` with `feature`, in `version` of `family`, comes back from a PDF with that feature in that version of
/// the font, where the family and style alone give version `named`.
fn assert_version_comes_back(family: &str, [version, named]: [&str; 2], text: &str, feature: &str) {
    use crate::import_forms::LOST_FORMS_NOTE;
    assert_eq!(FontDb::global().face(family, "Regular").unwrap().version, named, "the version of the family and style");
    let version = Some(version.to_string());
    let st = CharStyle { font_family: family.into(), font_version: version.clone(), features: vec![feature.into()], ..style(24.0) };
    let d = doc(vec![TextObject::point(Point::new(20.0, 80.0), text, st)]);
    assert_eq!(drawn_glyphs(&d).len(), text.len() - 1, "{text}: one ligature of two letters");
    let report = import_with_report(&pdf(&d, false).bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    let back = report.document;
    assert_eq!(featured(&back), [(text.to_string(), feature.to_string())]);
    let mut versions = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            versions.extend(t.runs.iter().map(|run| run.style.font_version.clone()));
        }
    });
    versions.dedup();
    assert_eq!(versions, [version], "{text}");
    assert_same_glyphs(&d, &back, text);
    assert!(!report.warnings.iter().any(|note| note == LOST_FORMS_NOTE), "{text}: {:?}", report.warnings);
}

/// A discretionary ligature opens with its feature in the version of its font that draws it, where the family
/// and style alone give a version without the ligature. It tells the version also on a line without other glyphs.
#[test]
fn a_ligature_of_another_version_of_the_font_comes_back() {
    use vectorcraft_text::test_fonts::{named_copy, typed_ligatures_font};
    const FAMILY: &str = "Ligature Versiontest Sans";
    let db = FontDb::global();
    // The family and style give the version that is added first.
    db.add_font(named_copy(true, (FAMILY, "Regular", "Version 2.000", "LigatureVersiontestSans-Regular")).unwrap());
    db.add_font(typed_ligatures_font(FAMILY).unwrap());
    for text in ["qxa", "qx"] {
        assert_version_comes_back(FAMILY, ["Version 1.000", "Version 2.000"], text, "dlig");
    }
}

/// A ligature that two versions of a font give with different features opens with that of the version which a
/// later glyph tells.
#[test]
fn a_ligature_takes_the_feature_of_the_version_that_a_later_glyph_tells() {
    use vectorcraft_text::test_fonts::{SOURCE_SANS, Substitution, typed_ligatures_font, with_features};
    const FAMILY: &str = "Ligature Featuretest Sans";
    let names = (FAMILY, "Regular", "Version 2.000", "LigatureFeaturetestSans-Regular");
    // Only this version draws an `a` as an `o`.
    let lookups = [Substitution::Ligature("qx", 'Q'), Substitution::Single(&[('a', 'o')])];
    let newer = with_features(SOURCE_SANS, names, &[(b"calt", &[1]), (b"ss01", &[0])], &lookups);
    let db = FontDb::global();
    db.add_font(typed_ligatures_font(FAMILY).unwrap());
    db.add_font(newer.unwrap());
    assert_version_comes_back(FAMILY, ["Version 2.000", "Version 1.000"], "qxa", "ss01");
}

/// Where two versions of a font give a ligature that the version of the family and style lacks, a later glyph tells
/// which of them the type is in, also after a letter that all three draw alike. Without such a glyph it is the
/// first of the two.
#[test]
fn a_later_glyph_tells_which_of_two_versions_has_drawn_a_ligature() {
    use vectorcraft_text::test_fonts::{SOURCE_SANS, Substitution, named_copy, with_features};
    const FAMILY: &str = "Ligature Choicetest Sans";
    let names = |version: &'static str| (FAMILY, "Regular", version, "LigatureChoicetestSans-Regular");
    let lookups = [Substitution::Ligature("qx", 'Q'), Substitution::Single(&[('a', 'o')])];
    let db = FontDb::global();
    db.add_font(named_copy(false, names("Version 1.000")).unwrap());
    db.add_font(with_features(SOURCE_SANS, names("Version 2.000"), &[(b"ss02", &[0])], &lookups).unwrap());
    // Only this version draws an `a` as an `o`.
    db.add_font(with_features(SOURCE_SANS, names("Version 3.000"), &[(b"calt", &[1]), (b"ss01", &[0])], &lookups).unwrap());
    for (version, text, feature) in [("Version 3.000", "qxea", "ss01"), ("Version 3.000", "qxa", "ss01"), ("Version 2.000", "qxe", "ss02")] {
        assert_version_comes_back(FAMILY, [version, "Version 1.000"], text, feature);
    }
}

/// Adds two versions of `family`. The first one, which the family and style give, is made from `base` and has the
/// `features`: lookup 0 gives the form of ！ and lookup 1 that of ？. The second one has both forms for a column, in
/// deeper cells, and another form of ？.
fn add_cell_versions(family: &str, base: Option<Vec<u8>>, features: &[(&[u8; 4], &[u16])]) {
    use vectorcraft_text::test_fonts::{Substitution, tall_punctuation_font, with_features};
    let db = FontDb::global();
    let postscript = format!("{}-Regular", family.replace(' ', ""));
    let both: &[(&[u8; 4], &[u16])] = &[(b"vert", &[0, 1])];
    for (version, base, form, features) in [("Version 1.000", base, 'J', features), ("Version 2.000", tall_punctuation_font(), 'L', both)] {
        let forms = [Substitution::Single(&[('!', 'I')]), Substitution::Single(&[('?', form)])];
        db.add_font(with_features(&base.unwrap(), (family, "Regular", version, postscript.as_str()), features, &forms).unwrap());
    }
    assert_eq!(db.face(family, "Regular").unwrap().version, "Version 1.000", "the version of the family and style");
}

/// Two marks in a column, in `version` of `family`.
fn marks_in_a_column(family: &str, version: &str) -> Document {
    let st = CharStyle { font_family: family.into(), font_version: Some(version.into()), ..style(24.0) };
    doc(vec![TextObject { vertical: true, ..TextObject::point(Point::new(200.0, 60.0), "！？", st) }])
}

/// The marks of a column are placed by the cells of the version of their font that a later mark tells. The version
/// of the family and style has the form of the first mark in a shorter cell, gives it by a feature for level type,
/// or draws it by default. It has no cell for the mark in the last two cases.
#[test]
fn a_column_takes_the_cells_of_the_version_that_a_later_mark_tells() {
    use vectorcraft_text::test_fonts::{upright_punctuation_font, vertical_punctuation_font};
    const SHORTER: &str = "Cell Versiontest Sans";
    const FEATURE: &str = "Cell Featuretest Sans";
    const DEFAULT: &str = "Cell Defaulttest Sans";
    add_cell_versions(SHORTER, vertical_punctuation_font(false), &[(b"vert", &[0, 1])]);
    add_cell_versions(FEATURE, vertical_punctuation_font(false), &[(b"ss01", &[0]), (b"vert", &[1])]);
    add_cell_versions(DEFAULT, upright_punctuation_font(), &[(b"vert", &[1])]);
    for (family, version, readings) in
        [(SHORTER, "Version 1.000", 1), (SHORTER, "Version 2.000", 2), (FEATURE, "Version 2.000", 2), (DEFAULT, "Version 2.000", 2)]
    {
        let d = marks_in_a_column(family, version);
        let bytes = pdf(&d, false).bytes;
        let before = imports_of(&bytes);
        let back = import_as(&bytes, TextAs::Text);
        assert_eq!(imports_of(&bytes) - before, readings, "{family}, {version}: how often the pages are read");
        assert_eq!(texts(&back), ["！？"], "{family}, {version}");
        assert_same_glyphs(&d, &back, &format!("{family}, {version}"));
    }
}

/// A file with vertical writing places the marks of a column by its own metrics. Its pages are read once, also when a
/// later mark tells a version of the font that gives an earlier one a cell.
#[test]
fn a_column_placed_by_the_metrics_of_the_file_is_read_once() {
    use vectorcraft_text::test_fonts::vertical_punctuation_font;
    const FAMILY: &str = "Cell Metricstest Sans";
    add_cell_versions(FAMILY, vertical_punctuation_font(false), &[(b"ss01", &[0]), (b"vert", &[1])]);
    let mut bytes = pdf(&marks_in_a_column(FAMILY, "Version 2.000"), false).bytes;
    let encoding = b"/Identity-H";
    let at = bytes.windows(encoding.len()).position(|name| name == encoding).expect("the encoding of the font");
    bytes[at + encoding.len() - 1] = b'V';
    let before = imports_of(&bytes);
    let back = import_as(&bytes, TextAs::Text);
    assert_eq!(imports_of(&bytes) - before, 1, "how often the pages are read");
    assert_eq!(texts(&back).concat(), "！？");
}

/// A vertical form chosen in level type opens in the version of its font that a later glyph tells, as the glyph that
/// has its outline there, where the version of the family and style gives another glyph with that outline.
#[test]
fn a_chosen_vertical_form_opens_in_the_version_that_a_later_glyph_tells() {
    use crate::import_forms::LOST_FORMS_NOTE;
    use vectorcraft_text::test_fonts::{Substitution, source_sans_gid, vertical_punctuation_font, with_features};
    const FAMILY: &str = "Mark Versiontest Sans";
    // The Latin and the Cyrillic o are two glyphs with one outline.
    const FORMS: [char; 2] = ['o', '\u{43E}'];
    let base = vertical_punctuation_font(false).unwrap();
    let db = FontDb::global();
    // Only the second version draws an L as a C.
    let features: [&[(&[u8; 4], &[u16])]; 2] = [&[(b"vert", &[0])], &[(b"calt", &[1]), (b"vert", &[0])]];
    for ((version, form), features) in ["Version 1.000", "Version 2.000"].into_iter().zip(FORMS).zip(features) {
        let names = (FAMILY, "Regular", version, "MarkVersiontestSans-Regular");
        let lookups = [Substitution::Single(&[('!', form)]), Substitution::Single(&[('L', 'C')])];
        db.add_font(with_features(&base, names, features, &lookups).unwrap());
    }
    let named = db.face(FAMILY, "Regular").unwrap();
    assert_eq!(named.version, "Version 1.000", "the version of the family and style");
    let face = db.versions(&named).into_iter().find(|face| face.version == "Version 2.000").unwrap();
    let [mark, letter] = [FORMS[1], 'C'].map(|c| u32::from(source_sans_gid(c).unwrap()));
    let plain = CharStyle { font_family: FAMILY.into(), font_version: Some(face.version.clone()), ..style(24.0) };
    let chosen = CharStyle { glyph_alternate: Some(face.choice('！', mark)), ..plain.clone() };
    let mut t = TextObject::point(Point::new(20.0, 80.0), "", plain.clone());
    t.runs = vec![TextRun::new("！", chosen), TextRun::new("L", plain)];
    let d = doc(vec![t]);
    let drawn: Vec<(u32, u32)> = drawn_glyphs(&d).into_iter().map(|(id, _)| id).collect();
    assert_eq!(drawn, [mark, letter].map(|glyph| (face.id(), glyph)));
    let report = import_with_report(&pdf(&d, false).bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(texts(&report.document), ["！L"]);
    assert_same_glyphs(&d, &report.document, "a chosen vertical form of another version");
    assert!(!report.warnings.iter().any(|note| note == LOST_FORMS_NOTE), "{:?}", report.warnings);
}

/// A form that no OpenType feature of a character style gives, such as the small capital of a capital,
/// opens as the glyph chosen for its character, each in a run of its own.
#[test]
fn a_form_without_a_style_feature_comes_back_as_the_glyph_of_its_character() {
    let plain = CharStyle { font_family: "Source Sans 3".into(), ..style(24.0) };
    let face = FontDb::global().face(&plain.font_family, &plain.font_style).unwrap();
    let small = face.feature_glyphs(&[face.glyph_for('H')]).glyphs.into_iter().find(|g| g.features == [(*b"c2sc", 1)]).unwrap();
    let chosen = CharStyle { glyph_alternate: Some(face.choice('H', small.gid)), ..plain.clone() };
    let mut t = TextObject::point(Point::new(20.0, 80.0), "", plain.clone());
    t.runs = vec![TextRun::new("H", chosen.clone()), TextRun::new("H", chosen), TextRun::new("ot", plain)];
    let d = doc(vec![t]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(texts(&back), ["HHot"]);
    assert_same_glyphs(&d, &back, "two small capitals for capitals");
    let mut glyphs = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            glyphs.extend(t.runs.iter().filter_map(|run| Some((run.text.clone(), run.style.glyph_alternate.as_ref()?.gid))));
        }
    });
    assert_eq!(glyphs, [("H".to_string(), small.gid), ("H".to_string(), small.gid)]);
}

/// A contextual form without the letter that calls for it opens as a glyph choice.
#[test]
fn an_isolated_contextual_form_comes_back_as_a_glyph_choice() {
    use crate::import_forms::LOST_FORMS_NOTE;
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    let db = FontDb::global();
    db.add_font(substitutions_in_text_font().unwrap());
    let face = db.face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").unwrap();
    let chosen = face.choice('a', face.glyph_for('C'));
    let st = CharStyle { font_family: SUBSTITUTIONS_IN_TEXT_FAMILY.into(), glyph_alternate: Some(chosen.clone()), ..style(24.0) };
    let d = doc(vec![TextObject::point(Point::new(20.0, 80.0), "a", st)]);
    let report = import_with_report(&pdf(&d, false).bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(texts(&report.document), ["a"]);
    assert_same_glyphs(&d, &report.document, "an isolated contextual form");
    report.document.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            assert_eq!(t.first_style().glyph_alternate.as_ref(), Some(&chosen));
        }
    });
    assert!(!report.warnings.iter().any(|note| note == LOST_FORMS_NOTE), "{:?}", report.warnings);
}

/// The marks of a vertical column open in their vertical forms, as vertical type, also next to a
/// character of the column that has none and in a font whose cells are taller than an em. In level type
/// of the same font they keep their usual glyphs.
#[test]
fn marks_of_vertical_type_come_back_in_their_vertical_forms() {
    use vectorcraft_text::test_fonts::{TALL_PUNCTUATION_FAMILY, VERTICAL_PUNCTUATION_FAMILY, tall_punctuation_font, vertical_punctuation_font};
    for font in [vertical_punctuation_font(true), tall_punctuation_font()] {
        FontDb::global().add_font(font.unwrap());
    }
    for (family, text, vertical, mark) in [
        (VERTICAL_PUNCTUATION_FAMILY, "！", true, 'I'),
        (VERTICAL_PUNCTUATION_FAMILY, "！？", true, 'I'),
        (VERTICAL_PUNCTUATION_FAMILY, "！L？", true, 'I'),
        (VERTICAL_PUNCTUATION_FAMILY, "！？", false, '！'),
        (TALL_PUNCTUATION_FAMILY, "！？", true, 'I'),
    ] {
        let st = CharStyle { font_family: family.into(), ..style(24.0) };
        let face = FontDb::global().face(&st.font_family, &st.font_style).unwrap();
        let t = TextObject { vertical, ..TextObject::point(Point::new(200.0, 60.0), text, st) };
        let what = format!("{text} in {family}, vertical: {vertical}");
        let d = doc(vec![t]);
        assert_eq!(drawn_glyphs(&d).first().map(|((_, gid), _)| *gid), Some(face.glyph_for(mark)), "{what}: the form of the first mark");
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&back).concat(), text, "{what}");
        assert_same_glyphs(&d, &back, &what);
        let mut upright = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind
                && t.plain_text().contains(['！', '？'])
            {
                upright.push(t.vertical);
            }
        });
        upright.dedup();
        assert_eq!(upright, [vertical], "{what}: how the marks are set");
    }
}

/// A line of level type at a tracking, in which each `！` is set as the glyph of its vertical form, and the
/// glyphs of that form and of `L`.
fn marks_in_vertical_forms(text: &str, tracking: f64) -> (TextObject, [(u32, u32); 2]) {
    use vectorcraft_text::test_fonts::{VERTICAL_PUNCTUATION_FAMILY, vertical_punctuation_font};
    let db = FontDb::global();
    db.add_font(vertical_punctuation_font(true).unwrap());
    let face = db.face(VERTICAL_PUNCTUATION_FAMILY, "Regular").unwrap();
    let [mark, letter] = ['I', 'L'].map(|c| face.glyph_for(c));
    let plain = CharStyle { font_family: VERTICAL_PUNCTUATION_FAMILY.into(), tracking, ..style(24.0) };
    let chosen = CharStyle { glyph_alternate: Some(face.choice('！', mark)), ..plain.clone() };
    let mut t = TextObject::point(Point::new(20.0, 80.0), "", plain.clone());
    t.runs = text.chars().map(|c| TextRun::new(c, if c == '！' { chosen.clone() } else { plain.clone() })).collect();
    (t, [(face.id(), mark), (face.id(), letter)])
}

/// A vertical glyph choice stays on a horizontal baseline at the start, middle, or end of a line.
#[test]
fn vertical_forms_stay_on_a_horizontal_baseline() {
    for text in ["L！L", "！L", "L！", "！！L", "L！！L", "！！"] {
        let (t, [mark, _]) = marks_in_vertical_forms(text, 0.0);
        let d = doc(vec![t]);
        assert!(drawn_glyphs(&d).iter().any(|(id, _)| *id == mark), "{text}");
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&back), [text]);
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                assert!(!t.vertical, "{text}");
            }
        });
        assert_same_glyphs(&d, &back, text);
    }
}

/// Level type tracked wider than a space stays one line beside a vertical glyph choice too: a space is read
/// from each gap, and the glyphs keep their places.
#[test]
fn a_wide_gap_beside_a_vertical_form_reads_as_a_space() {
    for text in ["L！L", "！L", "L！", "！！L", "L！！L", "！！"] {
        let (t, glyphs) = marks_in_vertical_forms(text, 600.0);
        let d = doc(vec![t]);
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        let characters: Vec<String> = text.chars().map(String::from).collect();
        assert_eq!(texts(&back), [characters.join(" ")]);
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                assert!(!t.vertical, "{text}");
            }
        });
        // The font has no space, so the spaces are glyphs of another font.
        let inked = |d: &Document| drawn_glyphs(d).into_iter().filter(|(id, _)| glyphs.contains(id)).collect::<Vec<_>>();
        let (got, want) = (inked(&back), inked(&d));
        assert_eq!(want.len(), characters.len(), "{text}: the glyphs of the line");
        assert_glyphs_near(&got, &want, 0.1, text);
    }
}

/// A vertical glyph choice stays on a curve with the letters beside it.
#[test]
fn a_vertical_form_stays_on_a_curve_with_its_letters() {
    for text in ["LLL！LL", "！LLLL", "LLLL！"] {
        let (t, _) = marks_in_vertical_forms(text, 0.0);
        let kind = TextKind::OnPath { path: arc(), start: 0.0, end: None };
        let d = doc(vec![TextObject { kind, xf: Affine::IDENTITY, ..t }]);
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&back), [text]);
        let mut on_path = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                on_path.push(matches!(t.kind, TextKind::OnPath { .. }));
            }
        });
        assert_eq!(on_path, [true], "{text}");
        assert_glyphs_near(&drawn_glyphs(&back), &drawn_glyphs(&d), 0.3, text);
    }
}

/// The marks of a column that are not evenly apart stay where they are.
#[test]
fn a_column_keeps_its_uneven_spaces() {
    use vectorcraft_text::test_fonts::{VERTICAL_PUNCTUATION_FAMILY, vertical_punctuation_font};
    FontDb::global().add_font(vertical_punctuation_font(true).unwrap());
    let set = |tracking: f64| CharStyle { font_family: VERTICAL_PUNCTUATION_FAMILY.into(), tracking, ..style(24.0) };
    let mut t = TextObject { vertical: true, ..TextObject::point(Point::new(200.0, 60.0), "", style(24.0)) };
    t.runs = vec![TextRun::new("！", set(500.0)), TextRun::new("！？", set(0.0))];
    let d = doc(vec![t]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(texts(&back), ["！！？"]);
    assert_same_glyphs(&d, &back, "a column with a wider space after its first mark");
}

/// Vertical type at 24 pt, each of `runs` a font family, a text and its tracking. The families of the fonts with
/// vertical forms of marks can be among them.
fn column_of(runs: &[(&str, &str, f64)]) -> TextObject {
    use vectorcraft_text::test_fonts::{tall_punctuation_font, vertical_punctuation_font};
    for font in [vertical_punctuation_font(true), tall_punctuation_font()] {
        FontDb::global().add_font(font.unwrap());
    }
    let set = |family: &str, tracking: f64| CharStyle { font_family: family.into(), tracking, ..style(24.0) };
    let mut t = TextObject { vertical: true, ..TextObject::point(Point::new(200.0, 40.0), "", style(24.0)) };
    t.runs = runs.iter().map(|(family, text, tracking)| TextRun::new(*text, set(family, *tracking))).collect();
    t
}

/// The text of each type object of `d`, and whether it is vertical type.
fn directions(d: &Document) -> Vec<(String, bool)> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push((t.plain_text(), t.vertical));
        }
    });
    out
}

/// A column with marks in their vertical forms and with characters that have none opens as one vertical type
/// object. It draws the same glyphs in the same places and has the column's letterspacing, also when the column is
/// turned and when the cells of one of its fonts are deeper than an em.
#[test]
fn a_column_in_fonts_with_horizontal_writing_opens_as_one_vertical_object() {
    use vectorcraft_text::test_fonts::{TALL_PUNCTUATION_FAMILY as TALL, VERTICAL_PUNCTUATION_FAMILY as MARKS};
    type Row = (f64, &'static [(&'static str, &'static str, f64)]);
    const SANS: &str = "Source Sans 3";
    let rows: [Row; _] = [
        (0.0, &[(MARKS, "！", 0.0), (SANS, "§×", 0.0), (MARKS, "？", 0.0)]),
        (0.0, &[(SANS, "§", 0.0), (MARKS, "！？", 0.0), (SANS, "×", 0.0)]),
        (30.0, &[(MARKS, "！", 0.0), (SANS, "§×", 0.0)]),
        (0.0, &[(MARKS, "！", 200.0), (SANS, "§×", 200.0), (MARKS, "？", 200.0)]),
        (0.0, &[(MARKS, "！", -100.0), (SANS, "§×", -100.0)]),
        (0.0, &[(MARKS, "！", 500.0), (SANS, "§", 0.0), (SANS, "×", 300.0), (MARKS, "？", 300.0)]),
        (0.0, &[(TALL, "！", 0.0), (SANS, "§", 0.0), (TALL, "？", 0.0)]),
    ];
    for (turn, runs) in rows {
        let what = format!("{runs:?} turned by {turn} degrees");
        let mut t = column_of(runs);
        t.xf *= craft_geom::rotate_deg(turn);
        let text = t.plain_text();
        let d = doc(vec![t]);
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(directions(&back), [(text, true)], "{what}");
        assert_same_glyphs(&d, &back, &what);
        let mut found = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                found.extend(t.runs.iter().map(|run| (run.style.font_family.clone(), run.text.clone(), run.style.tracking.round())));
            }
        });
        let found: Vec<(&str, &str, f64)> = found.iter().map(|(family, text, tracking)| (family.as_str(), text.as_str(), *tracking)).collect();
        assert_eq!(found, runs, "{what}");
    }
}

/// A letter and a digit that stand upright in a column open with the option that sets them so, and the
/// characters that stand upright anyway open without it.
#[test]
fn letters_that_stand_upright_in_a_column_open_with_their_option() {
    use vectorcraft_text::test_fonts::VERTICAL_PUNCTUATION_FAMILY as MARKS;
    let mut t = column_of(&[(MARKS, "！", 0.0), ("Source Sans 3", "A7", 0.0), ("Source Sans 3", "§", 0.0)]);
    t.runs[1].style.standard_vertical_roman = true;
    let d = doc(vec![t]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(directions(&back), [("！A7§".to_string(), true)]);
    let mut options = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            options.extend(t.runs.iter().map(|run| (run.text.clone(), run.style.standard_vertical_roman)));
        }
    });
    assert_eq!(options, [("！".to_string(), false), ("A7".to_string(), true), ("§".to_string(), false)]);
    assert_same_glyphs(&d, &back, "a letter and a digit in a column");
}

/// An em left out between a mark and a character without a vertical form reads as a space, and the characters
/// after it stay in their places.
#[test]
fn a_gap_of_an_em_between_two_fonts_of_a_column_reads_as_a_space() {
    use vectorcraft_text::test_fonts::VERTICAL_PUNCTUATION_FAMILY as MARKS;
    let d = doc(vec![column_of(&[(MARKS, "！", 1000.0), ("Source Sans 3", "§", 0.0), (MARKS, "？", 0.0)])]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(directions(&back), [("！ §？".to_string(), true)]);
    let want = drawn_glyphs(&d);
    // The space is a glyph too.
    let characters: Vec<_> = drawn_glyphs(&back).into_iter().filter(|(id, _)| want.iter().any(|(wanted, _)| wanted == id)).collect();
    assert_glyphs_near(&characters, &want, 0.1, "a column with a space");
}

/// The same gap after a character of a font that draws its space adds no space, which would show a mark that
/// the file doesn't have.
#[test]
fn a_gap_in_a_column_adds_no_space_that_its_font_draws() {
    use vectorcraft_text::test_fonts::{INKED_SPACE_FAMILY as INKED, VERTICAL_PUNCTUATION_FAMILY as MARKS, inked_space_font};
    FontDb::global().add_font(inked_space_font().unwrap());
    let d = doc(vec![column_of(&[(MARKS, "！", 0.0), (INKED, "§", 1000.0), (INKED, "§", 0.0)])]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(texts(&back).concat().replace('\n', ""), "！§§");
    assert_same_glyphs(&d, &back, "a gap in a font that draws its space");
}

/// Each column of point type with two of them opens as a vertical type object of its own.
#[test]
fn two_columns_side_by_side_open_as_two_vertical_objects() {
    use vectorcraft_text::test_fonts::VERTICAL_PUNCTUATION_FAMILY as MARKS;
    let d = doc(vec![column_of(&[(MARKS, "！", 0.0), ("Source Sans 3", "§\n§", 0.0), (MARKS, "？", 0.0)])]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(directions(&back), [("！§".to_string(), true), ("§？".to_string(), true)]);
    assert_same_glyphs(&d, &back, "two columns");
}

/// A character right below a mark is in one column with it. One that is beside the center line of the column, too far
/// below it, turned, smaller or paler stays an object of its own. So does each character of a column in which
/// none has a vertical form, as level type.
#[test]
fn a_character_that_does_not_go_on_with_a_column_stays_apart() {
    use vectorcraft_text::test_fonts::VERTICAL_PUNCTUATION_FAMILY as MARKS;
    const SANS: &str = "Source Sans 3";
    let section = |x: f64, y: f64| TextObject { xf: Affine::translate((x, y)), ..column_of(&[(SANS, "§", 0.0)]) };
    let turned = TextObject { xf: section(200.0, 64.0).xf * craft_geom::rotate_deg(10.0), ..section(200.0, 64.0) };
    let [mut smaller, mut paler] = [section(200.0, 64.0), section(200.0, 64.0)];
    smaller.runs[0].style.size = 12.0;
    paler.runs[0].style.fill_opacity = 0.5;
    for (what, character, joins) in [
        ("right below", section(200.0, 64.0), true),
        ("beside the center line", section(203.0, 64.0), false),
        ("two ems below", section(200.0, 112.0), false),
        ("turned", turned, false),
        ("smaller", smaller, false),
        ("paler", paler, false),
    ] {
        let back = import_as(&pdf(&doc(vec![column_of(&[(MARKS, "！", 0.0)]), character]), false).bytes, TextAs::Text);
        let want = if joins { vec![("！§".to_string(), true)] } else { vec![("！".to_string(), true), ("§".to_string(), false)] };
        assert_eq!(directions(&back), want, "{what}");
    }
    let back = import_as(&pdf(&doc(vec![column_of(&[(SANS, "§×§", 0.0)])]), false).bytes, TextAs::Text);
    assert_eq!(texts(&back).concat().replace('\n', ""), "§×§");
    let mut vertical: Vec<bool> = directions(&back).into_iter().map(|(_, vertical)| vertical).collect();
    vertical.dedup();
    assert_eq!(vertical, [false], "a column without a vertical form");
}

/// See-through characters of a column that are clear of each other open as one type object. Where two of them
/// overlap, the file paints one over the other, so the characters of that column stay apart.
#[test]
fn see_through_characters_of_a_column_that_overlap_stay_apart() {
    use craft_geom::Shape;
    use vectorcraft_text::test_fonts::VERTICAL_PUNCTUATION_FAMILY as MARKS;
    const SANS: &str = "Source Sans 3";
    let rows: [(f64, &[(&str, bool)]); _] = [(24.0, &[("！†§", true)]), (17.0, &[("！", true), ("†", false), ("§", false)])];
    for (step, want) in rows {
        let characters = [(MARKS, "！", 40.0), (SANS, "†", 64.0), (SANS, "§", 64.0 + step)].map(|(family, text, y)| {
            let mut t = TextObject { xf: Affine::translate((200.0, y)), ..column_of(&[(family, text, 0.0)]) };
            t.runs[0].style.fill_opacity = 0.5;
            t
        });
        let [_, dagger, section] =
            characters.each_ref().map(|t| (t.xf * vectorcraft_text::layout(FontDb::global(), t).glyphs[0].outline.clone()).bounding_box());
        assert_eq!(dagger.y1 > section.y0, want.len() > 1, "{step} points apart: whether the two overlap");
        let back = import_as(&pdf(&doc(characters.into()), false).bytes, TextAs::Text);
        let found = directions(&back);
        let found: Vec<(&str, bool)> = found.iter().map(|(text, vertical)| (text.as_str(), *vertical)).collect();
        assert_eq!(found, want, "{step} points apart");
    }
}

/// A column with a character that the edge of the page cuts is one object too, in one clip group.
#[test]
fn a_column_that_the_edge_of_the_page_cuts_is_clipped_once() {
    use vectorcraft_text::test_fonts::VERTICAL_PUNCTUATION_FAMILY as MARKS;
    let mut d = doc(vec![column_of(&[(MARKS, "！", 0.0), ("Source Sans 3", "§", 0.0)])]);
    d.artboards[0].rect = Rect::new(0.0, 0.0, 400.0, 80.0);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    let mut clips = 0;
    back.walk(|n| clips += usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. })));
    assert_eq!((clips, directions(&back)), (1, vec![("！§".to_string(), true)]));
}

/// An import looks for the forms of a limited number of glyphs. The characters of the glyphs past it open
/// with their usual ones, and a note tells of them. The font draws the 8 alike in both kinds of figures, so
/// three of the four are looked for.
#[test]
fn forms_past_the_limit_of_an_import_are_noted() {
    use crate::import_forms::{LOST_FORMS_NOTE, TEST_MAX_FORM_SEARCHES};
    let figures = CharStyle { font_family: "Source Sans 3".into(), features: vec!["onum".into()], ..style(24.0) };
    let bytes = pdf(&doc(vec![TextObject::point(Point::new(20.0, 80.0), "H1984", figures)]), false).bytes;
    for (limit, runs, notes) in [(3, vec![("H1984", "onum")], 0), (2, vec![("H198", "onum"), ("4", "")], 1)] {
        let old = TEST_MAX_FORM_SEARCHES.replace(limit);
        // The import uses this thread's search limit.
        let read = crate::import::read(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() });
        TEST_MAX_FORM_SEARCHES.set(old);
        let report = read.unwrap();
        let found = featured(&report.document);
        let found: Vec<(&str, &str)> = found.iter().map(|(text, features)| (text.as_str(), features.as_str())).collect();
        assert_eq!(found, runs, "{limit} glyphs looked for");
        let noted = report.warnings.iter().filter(|note| *note == LOST_FORMS_NOTE).count();
        assert_eq!(noted, notes, "{limit} glyphs looked for: {:?}", report.warnings);
    }
}

/// A ligature that live type cannot draw opens as its characters with one import note.
#[test]
fn an_unavailable_ligature_is_noted() {
    use crate::import_forms::LOST_FORMS_NOTE;
    use craft::pdf::write::backend as krilla;
    use krilla::geom::Point as KPoint;
    use krilla::page::PageSettings;
    use krilla::text::{Font, GlyphId, KrillaGlyph};
    use vectorcraft_text::test_fonts::{TYPED_LIGATURES_FAMILY, source_sans_gid, typed_ligatures_font};

    let db = FontDb::global();
    let bytes = typed_ligatures_font(TYPED_LIGATURES_FAMILY).unwrap();
    db.add_font(bytes.clone());
    let face = db.face(TYPED_LIGATURES_FAMILY, "Regular").unwrap();
    let glyph = |gid, range| {
        let advance = face.advance(gid) / face.units_per_em();
        KrillaGlyph::new(GlyphId::new(gid), advance as f32, 0.0, 0.0, 0.0, range, None)
    };
    let glyphs = [glyph(face.glyph_for('x'), 0..1), glyph(u32::from(source_sans_gid('T').unwrap()), 1..3)];
    let mut pdf = krilla::Document::new();
    let mut page = pdf.start_page_with(PageSettings::from_wh(400.0, 300.0).unwrap());
    let mut surface = page.surface();
    surface.draw_glyphs(KPoint::from_xy(20.0, 80.0), &glyphs, Font::new(bytes.into(), 0).unwrap(), "xzz", 24.0, false);
    surface.finish();
    page.finish();
    let bytes = pdf.finish().unwrap();
    let report = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(texts(&report.document), ["xzz"]);
    assert_eq!(report.warnings.iter().filter(|note| *note == LOST_FORMS_NOTE).count(), 1, "{:?}", report.warnings);
}

/// A number set in oldstyle figures (the first character's OpenType features) is written as its
/// digits, though the character map gives the digits other glyphs, and opens in the same figures.
#[test]
fn a_number_in_oldstyle_figures_is_written_as_its_digits() {
    let number = Some(ParaList::numbered(NumberStyle::Arabic));
    let mut t = listed("first\nsecond", &[number, number]);
    for r in &mut t.runs {
        r.style.features = vec!["onum".into()];
    }
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    let one = &lay.glyphs[lay.markers[0].glyphs.start];
    let face = FontDb::global().face_by_id(one.font_id).unwrap();
    assert_ne!(face.glyph_for('1'), one.gid, "an oldstyle 1, not the character map's");
    let d = doc(vec![t]);
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    let all = texts(&back).concat();
    assert!(before(&all, "1.", "first") && before(&all, "2.", "second"), "{all:?}");
    let got = glyph_chars(&back);
    for (origins, digit) in marker_origins(&d).iter().zip(['1', '2']) {
        assert!(got.iter().any(|(c, p)| *c == digit && p.distance(origins[0]) < 0.1), "{digit} at {:?}: {got:?}", origins[0]);
    }
    let figures = drawn_glyphs(&back).into_iter().filter(|(id, _)| *id == (one.font_id, one.gid)).count();
    assert_eq!(figures, 1, "the oldstyle 1 of the first number");
}

/// A run shifted two billion points off its baseline is left out, as real text or outlines, and
/// the rest of the type is written. On a page 50 points high, the page's y flip puts the shifted
/// run's baseline at -2,147,483,648, which the PDF writer panics on in builds with overflow checks.
#[test]
fn a_run_shifted_two_billion_points_is_left_out() {
    let mut t = TextObject::point(Point::new(5.0, 40.0), "", style(12.0));
    t.runs = vec![
        TextRun { text: "in".into(), style: style(12.0), inline: None },
        TextRun { text: "out".into(), style: CharStyle { baseline_shift: -2_147_483_649.0, ..style(12.0) }, inline: None },
    ];
    let mut d = doc(vec![t]);
    d.artboards[0].rect = Rect::new(0.0, 0.0, 50.0, 50.0);
    assert_eq!(texts(&import_as(&pdf(&d, false).bytes, TextAs::Text)), ["in"]);
    let b = ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines));
    assert!(b.y0 > 0.0 && b.y1 < 50.0, "{b:?}");
}

/// An overprinting run is written, or left out, as the same run is without overprint: the form
/// marked to overprint the run holds the type's transform. For type moved 2,147,483,689 points down
/// with its run shifted back onto a page 50 points high, a form placed through that transform would
/// sit at y = -2,147,483,648, which the PDF writer panics on in builds with overflow checks. For
/// type scaled 3 times, a form without that transform would hold a run shifted 500,000,000 points
/// up, and the export would write the run 1,500,000,000 points up.
#[test]
fn overprinting_runs_are_written_or_left_out_as_other_runs_are() {
    let moved = |overprint_fill| {
        let back = CharStyle { baseline_shift: 2_147_483_649.0, overprint_fill, ..style(12.0) };
        TextObject::point(Point::new(5.0, 2_147_483_689.0), "moved", back)
    };
    let scaled = |overprint_fill| {
        let mut t = TextObject::point(Point::new(5.0, 40.0), "", style(12.0));
        t.xf *= Affine::scale(3.0);
        let up = CharStyle { baseline_shift: 500_000_000.0, overprint_fill, ..style(12.0) };
        t.runs = vec![TextRun { text: "in".into(), style: style(12.0), inline: None }, TextRun { text: "out".into(), style: up, inline: None }];
        t
    };
    let written = |mut t: TextObject| {
        // The export culls type by the laid-out bounds that the engine keeps in `cached_bounds`.
        t.cached_bounds = Some(vectorcraft_text::layout(FontDb::global(), &t).bounds);
        let mut d = doc(vec![t]);
        d.artboards[0].rect = Rect::new(0.0, 0.0, 50.0, 50.0);
        pdf(&d, false).bytes
    };
    let text_of = |bytes: &[u8]| texts(&import_as(bytes, TextAs::Text));
    let (on, off) = (written(moved(true)), written(moved(false)));
    assert!(String::from_utf8_lossy(&on).contains("/VCop gs"), "an overprinting form");
    assert_eq!(text_of(&on), ["moved"]);
    assert_eq!(text_of(&off), ["moved"]);
    assert_eq!(text_of(&written(scaled(true))), ["in"]);
    assert_eq!(text_of(&written(scaled(false))), ["in"]);
}

/// A named instance of a variable font is real text in that instance: its embedded subset draws
/// the instance's glyphs where the outlines would be, not the default instance's (#296).
#[test]
fn variable_font_instances_are_real_text_in_their_own_glyphs() {
    use vectorcraft_text::test_fonts::{VARIABLE_CHARS, VARIABLE_FAMILY, variable_font};
    FontDb::global().add_font(variable_font().unwrap());
    let mut widths = vec![];
    for s in ["Regular", "Bold"] {
        let st = CharStyle { font_family: VARIABLE_FAMILY.into(), font_style: s.into(), ..style(48.0) };
        let d = doc(vec![TextObject::point(Point::new(20.0, 80.0), VARIABLE_CHARS, st)]);
        let r = pdf(&d, false);
        assert!(r.warnings.is_empty(), "{s}: {:?}", r.warnings);
        assert_eq!(texts(&import_as(&r.bytes, TextAs::Text)), [VARIABLE_CHARS], "{s}: real text");
        let (real, outlined) = (ink(&import_as(&r.bytes, TextAs::Outlines)), ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines)));
        let off =
            [real.x0 - outlined.x0, real.y0 - outlined.y0, real.x1 - outlined.x1, real.y1 - outlined.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(off < 0.5, "{s}: {real:?} vs {outlined:?}");
        widths.push(real.width());
    }
    assert!(widths[1] > widths[0] * 1.2, "Bold is wider: {widths:?}");
}

/// Type with Variable Font settings is real text in a font embedded at those settings: it draws
/// where its outlines would, between the named instances on either side.
#[test]
fn variable_font_settings_are_real_text_in_their_own_glyphs() {
    use vectorcraft_text::test_fonts::{TWO_AXIS_FAMILY, VARIABLE_CHARS, two_axis_font};
    FontDb::global().add_font(two_axis_font().unwrap());
    let mut widths = vec![];
    for (s, wght) in [("Regular", None), ("Regular", Some(650.0)), ("Bold", None)] {
        let font_axes = wght.map(|w| [("wght".to_string(), w)].into_iter().collect()).unwrap_or_default();
        let st = CharStyle { font_family: TWO_AXIS_FAMILY.into(), font_style: s.into(), font_axes, ..style(48.0) };
        let d = doc(vec![TextObject::point(Point::new(20.0, 80.0), VARIABLE_CHARS, st)]);
        let r = pdf(&d, false);
        assert!(r.warnings.is_empty(), "{s} {wght:?}: {:?}", r.warnings);
        assert_eq!(texts(&import_as(&r.bytes, TextAs::Text)), [VARIABLE_CHARS], "{s} {wght:?}: real text");
        let (real, outlined) = (ink(&import_as(&r.bytes, TextAs::Outlines)), ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines)));
        let off =
            [real.x0 - outlined.x0, real.y0 - outlined.y0, real.x1 - outlined.x1, real.y1 - outlined.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(off < 0.5, "{s} {wght:?}: {real:?} vs {outlined:?}");
        widths.push(real.width());
    }
    assert!(widths[0] * 1.1 < widths[1] && widths[1] < widths[2], "{widths:?}");
}

/// A font whose `post` table ends inside its version, or whose list of glyph names is missing, is
/// embedded all the same: such a table once made the whole export fail.
#[test]
fn type_in_a_font_with_a_damaged_post_table_is_real_text() {
    use vectorcraft_text::test_fonts::{limited_font, with_tables};
    let mut no_list = vec![0; 32];
    no_list[1] = 2;
    for (family, postscript, post) in
        [("Pdfshortpost Sans", "PdfshortpostSans-Regular", vec![0, 3]), ("Pdfcutpost Sans", "PdfcutpostSans-Regular", no_list)]
    {
        let font = limited_font(family, postscript, "Type").unwrap();
        assert_eq!(FontDb::global().add_font(with_tables(&font, &[(b"post", Some(post))]).unwrap()), 1, "{family}");
        let st = CharStyle { font_family: family.into(), ..style(24.0) };
        let r = pdf(&doc(vec![TextObject::point(Point::new(20.0, 60.0), "Type", st)]), false);
        assert!(r.warnings.is_empty(), "{family}: {:?}", r.warnings);
        assert_eq!(texts(&import_as(&r.bytes, TextAs::Text)), ["Type"], "{family}");
    }
}

#[test]
fn gradients_on_real_text_stay_where_they_were() {
    let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut t = TextObject::point(Point::new(30.0, 80.0), "Gradient", CharStyle { fill, ..style(40.0) });
    t.xf *= Affine::rotate(0.3);
    let d = doc(vec![t]);
    let geom = |outline: bool| {
        let back = import_as(&pdf(&d, outline).bytes, TextAs::Outlines);
        let mut g = None;
        back.walk(|n| {
            if let Paint::Gradient(p) = n.appearance.fill_paint() {
                g = g.or(p.geom);
            }
        });
        g.unwrap()
    };
    let (real, outlined) = (geom(false), geom(true));
    assert!((real.start - outlined.start).hypot() < 0.1 && (real.end - outlined.end).hypot() < 0.1, "{real:?} vs {outlined:?}");
}

/// The bundled fallback face as another family `family` (13 characters, like the bundled name),
/// whose licence flags (OS/2 `fsType`) are `fs`.
fn licensed(family: &str, fs: u16) -> String {
    let face = FontDb::global().face(FALLBACK_FAMILY, "Regular").unwrap();
    let mut bytes = face.file_data().to_vec();
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16(FALLBACK_FAMILY), utf16(family)), (FALLBACK_FAMILY.as_bytes().to_vec(), family.as_bytes().to_vec())] {
        assert_eq!(from.len(), to.len());
        let mut at = 0;
        while let Some(i) = bytes[at..].windows(from.len()).position(|w| w == from) {
            bytes[at + i..at + i + from.len()].copy_from_slice(&to);
            at += i + from.len();
        }
    }
    let tables = u16::from_be_bytes([bytes[4], bytes[5]]) as usize;
    let os2 = (0..tables).map(|i| 12 + 16 * i).find(|r| &bytes[*r..*r + 4] == b"OS/2").unwrap();
    let off = u32::from_be_bytes(bytes[os2 + 8..os2 + 12].try_into().unwrap()) as usize;
    bytes[off + 8..off + 10].copy_from_slice(&fs.to_be_bytes());
    FontDb::global().add_font(bytes);
    assert!(FontDb::global().has_family(family));
    family.into()
}

#[test]
fn fonts_whose_licence_forbids_embedding_fall_back_to_outlines() {
    let locked = licensed("Locked Sans 3", 0x0002);
    let whole = licensed("Entire Sans 3", 0x0100);
    let d = doc(vec![
        TextObject::point(Point::new(20.0, 40.0), "Open", style(24.0)),
        TextObject::point(Point::new(20.0, 100.0), "Shut", CharStyle { font_family: locked.clone(), ..style(24.0) }),
        TextObject::point(Point::new(20.0, 160.0), "Full", CharStyle { font_family: whole.clone(), ..style(24.0) }),
    ]);
    let r = pdf(&d, false);
    assert!(r.warnings.iter().any(|w| w.contains(&locked) && w.contains("doesn't allow embedding")), "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains(&whole) && w.contains("whole")), "{:?}", r.warnings);
    // Only the open font is text; the others are drawn as their outlines.
    let back = import_as(&r.bytes, TextAs::Text);
    assert_eq!(texts(&back), ["Open"]);
    let mut paths = 0;
    back.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })));
    assert!(paths >= 2, "{paths} outlined words");
}

#[test]
fn type_with_outline_object_is_written_as_paths_with_no_font() {
    let mut d = doc(vec![TextObject::point(Point::new(20.0, 60.0), "Hello World", style(24.0))]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: "path.outlineObject".into(), params: json!({}), visible: true });
    let r = pdf(&d, false);
    let text = String::from_utf8_lossy(&r.bytes);
    assert!(!text.contains("/FontFile") && !text.contains("/Font"), "no font");
    // Reopened, it is paths, even when type is asked for.
    let back = import_as(&r.bytes, TextAs::Text);
    assert!(texts(&back).is_empty());
    let b = ink(&back);
    assert!(b.width() > 50.0 && b.height() > 10.0, "{b:?}");
}

#[test]
fn subset_thresholds_below_100_percent_are_accepted_with_a_warning() {
    let d = doc(vec![TextObject::point(Point::new(20.0, 60.0), "Subset", style(24.0))]);
    let settings: PdfSettings = serde_json::from_value(json!({"advanced": {"outlineText": false, "fontSubsetPercent": 40}})).unwrap();
    let r = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap();
    assert!(r.setting_notes.iter().any(|w| w.contains("subset")), "{:?}", r.setting_notes);
    assert_eq!(texts(&import_as(&r.bytes, TextAs::Text)), ["Subset"]);
}

/// The outlines in `d` draw, and all of its paths, also those without paint, are below y = 100.
fn assert_only_the_visible_line(d: &Document, what: &str) {
    let drawn = ink(d);
    assert!(drawn.y0 > 100.0, "{what}: {drawn:?}");
    d.walk(|n| {
        let path = n.path_data().and_then(|p| p.bounds());
        assert!(path.is_none_or(|b| b.y0 > 100.0), "{what}: an outline of the invisible text: {path:?}");
    });
}

/// Characters with neither fill nor stroke (a scanned page's recognized text, as a PDF opens) are
/// written as invisible text, in rendering mode 3: searchable, drawing nothing, and type without
/// paint again when the file opens. Compressed or not, in PDF/X-1a and PDF/A too (#2675).
#[test]
fn type_without_paint_is_written_as_invisible_text() {
    let unpainted = CharStyle { fill: Paint::None, ..style(24.0) };
    let d = doc(vec![
        TextObject::point(Point::new(20.0, 60.0), "Recognized", unpainted),
        TextObject::point(Point::new(20.0, 160.0), "Visible", style(24.0)),
    ]);
    let r = pdf(&d, false);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let ops = String::from_utf8_lossy(&r.bytes).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(ops.contains("3 Tr") && ops.contains("0 Tr"), "the invisible text in mode 3, the visible in mode 0");
    let written = |v: serde_json::Value| {
        let settings: PdfSettings = serde_json::from_value(v).unwrap();
        export(&d, &PdfOptions { settings, created: Some(0), ..Default::default() }).unwrap()
    };
    let files = [
        ("uncompressed", r.bytes.clone()),
        ("compressed", written(json!({"advanced": {"outlineText": false}}))),
        ("PDF/X-1a", written(json!({"standard": "pdfX1a", "compatibility": "1.3", "advanced": {"outlineText": false}}))),
        ("PDF/A-2b", written(json!({"standard": "pdfA2b", "advanced": {"outlineText": false}}))),
    ];
    for (what, bytes) in files {
        let back = import_as(&bytes, TextAs::Text);
        assert_eq!(texts(&back), ["Recognized", "Visible"], "{what}");
        let mut paints = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                paints.push(t.runs.iter().all(|r| r.style.fill.is_none() && !r.style.has_stroke()));
            }
        });
        assert_eq!(paints, [true, false], "{what}: only the recognized text has no paint");
        // It draws nothing: as outlines, only the visible text is there (its baseline on 160).
        assert_only_the_visible_line(&import_as(&bytes, TextAs::Outlines), what);
    }
    // Text exported as outlines has no invisible text: there is nothing to draw.
    let outlined = import_as(&pdf(&d, true).bytes, TextAs::Text);
    assert!(texts(&outlined).is_empty());
    assert_only_the_visible_line(&outlined, "outlined");
}

#[test]
fn pdf_a_takes_real_text() {
    let d = doc(vec![TextObject::point(Point::new(20.0, 60.0), "Archive", style(24.0))]);
    let settings: PdfSettings = serde_json::from_value(json!({"standard": "pdfA2b", "advanced": {"outlineText": false}})).unwrap();
    let bytes = export(&d, &PdfOptions { settings, created: Some(0), ..Default::default() }).unwrap();
    assert_eq!(texts(&import_as(&bytes, TextAs::Text)), ["Archive"]);
}

/// A named instance comes back as live type in that style (not the default instance's).
#[test]
fn a_variable_font_instance_comes_back_in_its_own_style() {
    use vectorcraft_text::test_fonts::{VARIABLE_CHARS, VARIABLE_FAMILY, variable_font};
    FontDb::global().add_font(variable_font().unwrap());
    let st = CharStyle { font_family: VARIABLE_FAMILY.into(), font_style: "Bold".into(), ..style(48.0) };
    let d = doc(vec![TextObject::point(Point::new(20.0, 80.0), VARIABLE_CHARS, st)]);
    let back = crate::import_with_report(&pdf(&d, false).bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap().document;
    let mut styles = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            styles.extend(t.runs.iter().map(|r| r.style.font_style.clone()));
        }
    });
    assert_eq!(styles, ["Bold"]);
}

/// The export of `text` (one point type object) with its ToUnicode map rewritten so that the
/// digits map to U+FFFD, as some files have it (#708). Each `<003D>` of a digit becomes `<FFFD>`, so
/// the file's offsets still hold.
fn digits_unnamed(text: &str) -> Vec<u8> {
    let d = doc(vec![TextObject::point(Point::new(20.0, 50.0), text, style(24.0))]);
    let bytes = pdf(&d, false).bytes;
    let at = bytes.windows(11).position(|w| w == b"beginbfchar").expect("a readable ToUnicode map");
    let end = at + bytes[at..].windows(9).position(|w| w == b"endbfchar").unwrap();
    let mut out = bytes.clone();
    for i in at..end.saturating_sub(5) {
        // `<0030>` … `<0039>` after a space: a digit's character (each line's code comes first).
        if &bytes[i..i + 4] == b"<003" && bytes[i + 4].is_ascii_digit() && bytes[i + 5] == b'>' && bytes[i - 1] == b' ' {
            out[i + 1..i + 5].copy_from_slice(b"FFFD");
        }
    }
    assert_ne!(out, bytes, "digits were mapped");
    out
}

/// #708, #811: a glyph whose ToUnicode value is U+FFFD isn't type showing `\u{FFFD}`. This subset font
/// has no character map of its own, but the font is installed: each digit is found by its outline
/// there, so the whole text stays one type object, with no outlines left behind.
#[test]
fn unnamed_glyphs_of_an_installed_font_are_found_by_their_outline() {
    let bytes = digits_unnamed("Tel 02-12345");
    let report = import_with_report(&bytes, &ImportOptions { text_as: TextAs::Text, ..Default::default() }).unwrap();
    assert_eq!(texts(&report.document), ["Tel 02-12345"]);
    let mut paths = 0;
    report.document.walk(|n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })));
    assert_eq!(paths, 0, "no outlines left: {:?}", report.warnings);
    assert!(!report.warnings.iter().any(|w| w.contains("U+FFFD")), "{:?}", report.warnings);
}

/// #811: an outline is named only by a glyph that draws it exactly; one moved off its place, or an
/// empty glyph (which every space draws), stays unnamed and keeps its outlines.
#[test]
fn glyphs_are_named_only_by_an_exact_outline() {
    let db = FontDb::global();
    let face = db.face("Source Sans 3", "Regular").unwrap();
    let k = 1000.0 / face.units_per_em();
    let pdf_space = |c: char| Affine::new([k, 0.0, 0.0, -k, 0.0, 0.0]) * db.outline(&face, face.glyph_for(c)).as_ref().clone();
    for c in ['R', 'a', '7', '&', 'é'] {
        assert_eq!(crate::import::identify_glyph(&face, &pdf_space(c)), Some(c));
    }
    assert_eq!(crate::import::identify_glyph(&face, &(Affine::translate((100.0, 0.0)) * pdf_space('R'))), None);
    assert_eq!(crate::import::identify_glyph(&face, &BezPath::new()), None);
}

/// #708: where the embedded font program has a character map, a glyph's character comes from it.
#[test]
fn an_embedded_fonts_own_cmap_names_its_glyphs() {
    let data = std::fs::read(vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/SourceSans3-Regular.ttf")).unwrap();
    let chars = crate::import::font_chars(&data).unwrap();
    use skrifa::MetadataProvider;
    let font = skrifa::FontRef::new(&data).unwrap();
    for c in ['0', '7', 'A', 'z'] {
        let g = font.charmap().map(c).unwrap().to_u32();
        assert_eq!(chars.get(&g), Some(&c));
    }
    assert!(crate::import::font_chars(b"not a font").is_none());
}

/// Type whose text matrix shears its glyphs (slanted as a whole, as Illustrator writes type
/// turned and skewed) reopens as type that still leans: drawn, it covers what its outlines do.
#[test]
fn slanted_type_reopens_as_type_that_still_leans() {
    for (turn, lean) in [(0.0, 0.25), (-0.2, 0.25), (0.3, -0.15)] {
        let mut t = TextObject::point(Point::new(80.0, 150.0), "LEAN", style(60.0));
        t.xf *= Affine::rotate(turn) * Affine::skew(lean, 0.0);
        let d = doc(vec![t]);
        let reopened = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&reopened), ["LEAN"], "{turn} {lean}: reopened as type");
        let (a, b) = (ink(&import_as(&pdf(&reopened, true).bytes, TextAs::Outlines)), ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines)));
        let off = [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().fold(0.0f64, |m, v| m.max(v.abs()));
        assert!(off < 0.5, "{turn} {lean}: {a:?} vs {b:?}");
    }
}

/// Type set in an installed font's older version (a library keeps both, one name) reopens as type
/// in that version: the file's glyphs are matched to it rather than kept as outlines, and the type
/// names the version, which the family and style alone don't pick.
#[test]
fn type_in_another_installed_version_reopens_in_that_version() {
    use vectorcraft_text::test_fonts::{TWIN_FAMILY, TWIN_VERSIONS, twin_font};
    // The newer version first: the one the family and style resolve to.
    FontDb::global().add_font(twin_font(true).unwrap());
    FontDb::global().add_font(twin_font(false).unwrap());
    for version in [None, Some(TWIN_VERSIONS[0])] {
        let st = CharStyle { font_family: TWIN_FAMILY.into(), font_version: version.map(Into::into), ..style(40.0) };
        let d = doc(vec![TextObject::point(Point::new(20.0, 80.0), "Hamburgefonstiv", st)]);
        let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
        let mut found = vec![];
        back.walk(|n| {
            if let NodeKind::Text(t) = &n.kind {
                found.push((t.plain_text(), t.first_style().font_version.clone()));
            }
        });
        assert_eq!(found, [("Hamburgefonstiv".to_string(), version.map(String::from))], "{version:?}");
    }
}

/// The glyph origins of the type objects of `d`, in document space, in order.
fn origins(d: &Document) -> Vec<Point> {
    let mut out = vec![];
    d.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.extend(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().map(|g| t.xf * g.origin));
        }
    });
    out
}

/// Type spaced glyph by glyph (character tightening, optical kerning) comes back with each glyph
/// in its place, not evened out by one tracking value; evenly spaced type keeps one run.
#[test]
fn glyphs_spaced_each_their_own_way_keep_their_place() {
    let runs = [("T", 0.0), ("i", -120.0), ("g", 160.0), ("h", -60.0), ("tl", 0.0), ("y", 0.0)];
    let mut t = TextObject::point(Point::new(20.0, 100.0), "", style(40.0));
    t.runs = runs.iter().map(|(s, tr)| TextRun { text: s.to_string(), style: CharStyle { tracking: *tr, ..style(40.0) }, inline: None }).collect();
    let d = doc(vec![t]);
    let want = origins(&d);
    let back = import_as(&pdf(&d, false).bytes, TextAs::default());
    let got = origins(&back);
    assert_eq!(got.len(), want.len(), "{:?}", texts(&back));
    for (g, w) in got.iter().zip(&want) {
        assert!((g.x - w.x).abs() < 0.1 && (g.y - w.y).abs() < 0.1, "{got:?}\nvs {want:?}");
    }
    let mut runs_back = 0;
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            runs_back += t.runs.len();
        }
    });
    assert!(runs_back > 1, "one tracking can't place them");
    // Evenly tracked: one run.
    let even = doc(vec![TextObject::point(Point::new(20.0, 100.0), "Tightly", CharStyle { tracking: -50.0, ..style(40.0) })]);
    let back = import_as(&pdf(&even, false).bytes, TextAs::default());
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            assert_eq!(t.runs.len(), 1, "{:?}", t.runs.iter().map(|r| r.style.tracking).collect::<Vec<_>>());
        }
    });
}

/// Words set apart by spaces tracked past an em (#2384) come back with each glyph in its place:
/// the file draws each space and leaves the gap after it. Evenly tracked words keep one run.
#[test]
fn words_set_apart_by_spaces_tracked_past_an_em_keep_their_place() {
    let runs = [("Hooks", 0.0), (" ", 1800.0), ("and", 0.0), (" ", 2400.0), ("leads", 0.0)];
    let mut t = TextObject::point(Point::new(20.0, 100.0), "", style(12.0));
    t.runs = runs.iter().map(|(s, tr)| TextRun { text: s.to_string(), style: CharStyle { tracking: *tr, ..style(12.0) }, inline: None }).collect();
    let d = doc(vec![t]);
    let want = origins(&d);
    let back = import_as(&pdf(&d, false).bytes, TextAs::default());
    assert_eq!(texts(&back), ["Hooks and leads"]);
    let got = origins(&back);
    assert_eq!(got.len(), want.len());
    for (g, w) in got.iter().zip(&want) {
        assert!((g.x - w.x).abs() < 0.1 && (g.y - w.y).abs() < 0.1, "{got:?}\nvs {want:?}");
    }
    // Evenly tracked, the spaces too: one run.
    let even = doc(vec![TextObject::point(Point::new(20.0, 100.0), "Hooks and leads", CharStyle { tracking: 150.0, ..style(12.0) })]);
    let back = import_as(&pdf(&even, false).bytes, TextAs::default());
    assert_eq!(texts(&back), ["Hooks and leads"]);
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            assert_eq!(t.runs.len(), 1, "{:?}", t.runs.iter().map(|r| r.style.tracking).collect::<Vec<_>>());
        }
    });
}

/// Evenly tracked type on a path comes back with its tracking: each glyph where it was along the
/// curve, not closed up to the font's advances.
#[test]
fn evenly_tracked_type_on_a_path_keeps_its_length() {
    let mut arc = BezPath::new();
    arc.move_to((40.0, 200.0));
    arc.curve_to((100.0, 80.0), (260.0, 80.0), (320.0, 200.0));
    let mut t = TextObject::point(Point::ORIGIN, "ARCHING TYPE", CharStyle { tracking: 80.0, ..style(24.0) });
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&arc), start: 0.0, end: None };
    let d = doc(vec![t]);
    let want = origins(&d);
    let back = import_as(&pdf(&d, false).bytes, TextAs::default());
    let got = origins(&back);
    assert_eq!(got.len(), want.len(), "{:?}", texts(&back));
    for (g, w) in got.iter().zip(&want) {
        assert!(g.distance(*w) < 0.3, "{got:?}\nvs {want:?}");
    }
}

/// Type filled with a dithered gradient is an image clipped to its outlines, sampled at the raster
/// effects resolution on the page however the type is scaled, with its characters under it as
/// invisible text (rendering mode 3), so they can still be selected and searched.
#[test]
fn dithered_type_keeps_its_resolution_when_scaled_and_stays_searchable() {
    let fill = Paint::Gradient(Box::new(GradientPaint::new(Gradient { dither: true, ..Default::default() })));
    let big = TextObject::point(Point::new(20.0, 80.0), "Dither", CharStyle { fill: fill.clone(), ..style(40.0) });
    let mut scaled = TextObject::point(Point::new(5.0, 20.0), "Dither", CharStyle { fill, ..style(10.0) });
    scaled.xf = Affine::scale(4.0) * scaled.xf;
    let width = |bytes: &[u8]| -> u32 {
        let s = String::from_utf8_lossy(bytes);
        s.split("/Width ").nth(1).and_then(|w| w.split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok()).unwrap()
    };
    let (big, scaled) = (pdf(&doc(vec![big]), false).bytes, pdf(&doc(vec![scaled]), false).bytes);
    let (wb, ws) = (width(&big), width(&scaled));
    // At 72 ppi a pixel a point: 40 pt "Dither" is about 100 points wide.
    assert!(wb >= 80 && wb.abs_diff(ws) <= 2, "40 pt type {wb} pixels wide, 10 pt type scaled 4 times {ws}");
    let ops = String::from_utf8_lossy(&scaled).split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(ops.contains("3 Tr"), "the characters as invisible text");
    assert_eq!(texts(&import_as(&scaled, TextAs::Text)), ["Dither"]);
}

/// Japanese type in the default font and Arabic type in Noto Sans Arabic draw in the craft-fonts
/// faces, which desktop builds read from the font folder, and are written as text in embedded
/// subsets of those faces.
#[test]
fn japanese_and_arabic_type_is_written_in_the_craft_fonts_faces() {
    use skrifa::MetadataProvider;
    let fonts = vectorcraft_text::craft_fonts::document_fonts();
    let (Some(jp), Some(ar)) = (fonts.iter().find(|f| f.has_script("Jpan")), fonts.iter().find(|f| f.family == "Noto Sans Arabic")) else {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "the Japanese and Arabic craft-fonts faces are required");
        eprintln!("SKIPPED: needs the craft-fonts Japanese faces and Noto Sans Arabic");
        return;
    };
    let postscript = |f: &vectorcraft_text::EmbeddedFace| {
        let font = skrifa::FontRef::from_index(vectorcraft_text::craft_fonts::with_bytes(f).bytes, f.index).unwrap();
        font.localized_strings(skrifa::string::StringId::POSTSCRIPT_NAME).english_or_first().unwrap().to_string()
    };
    let d = doc(vec![
        TextObject::point(Point::new(20.0, 60.0), "日本語の文字", style(24.0)),
        TextObject::point(Point::new(20.0, 120.0), "مرحبا", CharStyle { font_family: ar.family.to_string(), ..style(24.0) }),
    ]);
    let r = pdf(&d, false);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let text = String::from_utf8_lossy(&r.bytes);
    for face in [jp, ar] {
        assert!(text.contains(&format!("+{}", postscript(face))), "a subset of {} {}", face.family, face.style);
    }
    assert!(texts(&import_as(&r.bytes, TextAs::Text)).iter().any(|t| t == "日本語の文字"), "the Japanese type comes back as text");
}

/// Exact craft-fonts face: a substituted Arabic font would miss Noto's dot decomposition.
fn mark_text(text: &str) -> Option<TextObject> {
    mark_text_in("Noto Sans Arabic", text)
}

/// Type `text` in the Regular face of `family` that craft-fonts holds.
fn mark_text_in(family: &str, text: &str) -> Option<TextObject> {
    // The craft-fonts build of the face: a system font of the same family (Linux distributions
    // install one) can lack the Latin and digit glyphs these fixtures shape with it.
    let bundled = vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.family == family && f.style == "Regular");
    let face = FontDb::global().face(family, "Regular").filter(|f| bundled && f.family == family);
    let Some(face) = face else {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "{family} is required");
        eprintln!("SKIPPED: PDF mark-text regression needs craft-fonts {family}");
        return None;
    };
    Some(TextObject::point(Point::new(30.0, 100.0), text, CharStyle { font_family: face.family.clone(), ..style(32.0) }))
}

/// Decode semantic cluster mappings directly: ActualText replaces its enclosed glyphs, whose
/// CIDs otherwise resolve through the active font's ToUnicode. A shared mark glyph can only
/// carry one ToUnicode value; its other clusters must still occur exactly once via ActualText.
/// → the text batches of the first page and its forms, the replacements, and all that is read.
fn mark_stream(bytes: &[u8]) -> (usize, Vec<String>, Vec<String>) {
    use craft::pdf::syntax::{Pdf, object::Dict};
    let file = Pdf::new(Arc::new(bytes.to_vec())).unwrap();
    let page = &file.pages()[0];
    marks_in(page.page_stream().unwrap(), &page.raw().get::<Dict<'_>>(b"Resources").unwrap())
}

/// [`mark_stream`] of `content`, whose resources are `resources`.
fn marks_in(content: &[u8], resources: &craft::pdf::syntax::object::Dict<'_>) -> (usize, Vec<String>, Vec<String>) {
    use craft::pdf::syntax::{
        content::UntypedIter,
        object::{Dict, Object, Stream},
    };
    let fonts = resources.get::<Dict<'_>>(b"Font").unwrap_or_default();
    let mut font_maps = std::collections::BTreeMap::new();
    for name in fonts.keys() {
        let font = fonts.get::<Dict<'_>>(name.as_ref()).unwrap();
        let cmap = font.get::<Stream<'_>>(b"ToUnicode").unwrap().decoded().unwrap();
        let cmap = std::str::from_utf8(&cmap).unwrap();
        let mut mappings = std::collections::BTreeMap::new();
        // The writer emits bfchar entries with a hexadecimal UTF-16BE destination.
        for block in cmap.split("beginbfchar").skip(1) {
            for entry in block.split("endbfchar").next().unwrap().lines().filter(|l| l.trim_start().starts_with('<')) {
                let mut pair = entry.split_whitespace();
                let cid = u16::from_str_radix(pair.next().unwrap().trim_matches(['<', '>']), 16).unwrap();
                let value = pair.next().unwrap().trim_matches(['<', '>']);
                let units = (0..value.len()).step_by(4).map(|i| u16::from_str_radix(&value[i..i + 4], 16).unwrap()).collect::<Vec<_>>();
                assert!(mappings.insert(cid, String::from_utf16(&units).unwrap()).is_none());
            }
        }
        let unique: std::collections::BTreeSet<_> = mappings.values().collect();
        assert_eq!(unique.len(), mappings.len(), "a cluster must not be assigned to multiple glyphs: {mappings:?}");
        font_maps.insert(name.as_ref().to_vec(), mappings);
    }
    let mut ops = UntypedIter::new(content);
    let (mut batches, mut actual, mut mapped) = (0, vec![], vec![]);
    let (mut marked, mut font) = (vec![], vec![]);
    while let Some(op) = ops.next() {
        match &**op.operator {
            b"BT" => batches += 1,
            b"Do" => {
                let Some(Object::Name(name)) = op.operands().next() else { panic!("form name") };
                let form = resources.get::<Dict<'_>>(b"XObject").unwrap().get::<Stream<'_>>(name.as_ref()).unwrap();
                if let Some(own) = form.dict().get::<Dict<'_>>(b"Resources") {
                    assert!(!marked.contains(&true), "a form's own replacements aren't nested");
                    let inner = marks_in(&form.decoded().unwrap(), &own);
                    batches += inner.0;
                    actual.extend(inner.1);
                    mapped.extend(inner.2);
                }
            }
            b"Tf" => {
                let Some(Object::Name(name)) = op.operands().next() else { panic!("font name") };
                font = name.as_ref().to_vec();
            }
            b"BMC" | b"BDC" => {
                let replacement = op.operands().find_map(|operand| {
                    if let Object::Dict(d) = operand {
                        d.get::<craft::pdf::syntax::object::String<'_>>(b"ActualText").map(|s| crate::import_scan::text_string(s.as_bytes()))
                    } else {
                        None
                    }
                });
                if let Some(text) = &replacement {
                    assert!(!marked.contains(&true), "no nested replacement in these fixtures");
                    actual.push(text.clone());
                    mapped.push(text.clone());
                }
                marked.push(replacement.is_some());
            }
            b"EMC" => {
                marked.pop().unwrap();
            }
            b"Tj" | b"TJ" if !marked.contains(&true) => {
                let strings: Vec<_> = op
                    .operands()
                    .flat_map(|o| match o {
                        Object::String(s) => vec![s.clone()],
                        Object::Array(a) => a.iter::<craft::pdf::syntax::object::String<'_>>().collect(),
                        _ => vec![],
                    })
                    .collect();
                for string in strings {
                    let (cids, trailing) = string.as_bytes().as_chunks::<2>();
                    assert!(trailing.is_empty());
                    for cid in cids {
                        let cid = u16::from_be_bytes(*cid);
                        mapped.push(font_maps[&font].get(&cid).expect("unspanned glyph needs a Unicode mapping").clone());
                    }
                }
            }
            _ => {}
        }
    }
    assert!(marked.is_empty());
    (batches, actual, mapped)
}

/// Every contour, including each dot and harakat, must stay at the outline export's position.
fn mark_placement(real: &[u8], outlined: &[u8]) {
    use craft_geom::{PathEl, Shape};
    let contours = |bytes: &[u8]| {
        let mut boxes = vec![];
        import_as(bytes, TextAs::Outlines).walk(|n| {
            let paths = match &n.kind {
                NodeKind::Path { path, .. } => vec![path.to_bezpath()],
                _ => vec![],
            };
            for path in paths {
                let mut contour = BezPath::new();
                for el in path.elements() {
                    if matches!(el, PathEl::MoveTo(_)) && contour.elements().len() > 1 {
                        boxes.push(std::mem::take(&mut contour).bounding_box());
                    }
                    contour.push(*el);
                }
                if contour.elements().len() > 1 {
                    boxes.push(contour.bounding_box());
                }
            }
        });
        boxes
    };
    let (got, mut want) = (contours(real), contours(outlined));
    assert!(!got.is_empty());
    assert_eq!(got.len(), want.len(), "every outline contour is retained");
    for a in got {
        let (i, distance) = want
            .iter()
            .enumerate()
            .map(|(i, b)| (i, [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().map(f64::abs).fold(0.0, f64::max)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!(distance < 0.05, "contour {a:?} moved by {distance} pt; nearest {:?}", want[i]);
        want.remove(i);
    }
}

fn check_mark_clusters(text: &str) {
    let Some(t) = mark_text(text) else { return };
    let layout = vectorcraft_text::layout(FontDb::global(), &t);
    let face = FontDb::global().face("Noto Sans Arabic", "Regular").unwrap();
    assert!(layout.glyphs.iter().all(|g| g.font_id == face.id() && g.gid != 0), "no fallback or missing glyphs");
    assert_eq!(layout.lines.len(), 1);
    let mut clusters = std::collections::BTreeMap::<_, Vec<_>>::new();
    for g in &layout.glyphs {
        clusters.entry((g.byte, g.len)).or_default().push(g);
    }
    let repeated: Vec<_> = clusters.iter().filter(|(_, glyphs)| glyphs.len() > 1).collect();
    assert!(!repeated.is_empty(), "fixture must shape into multi-glyph clusters");
    assert!(
        repeated.iter().any(|(_, gs)| gs.windows(2).any(|w| (w[0].xf.as_coeffs()[5] - w[1].xf.as_coeffs()[5]).abs() > 0.01)),
        "marks have vertical offsets"
    );
    assert!(repeated.iter().any(|(_, gs)| gs.iter().any(|g| g.advance.abs() < 1e-6)), "zero-advance marks, including dots in unvocalized شنطة");
    let d = doc(vec![t]);
    let r = pdf(&d, false);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let (batches, actual, mappings) = mark_stream(&r.bytes);
    assert_eq!(batches, 1, "one batch per compatible layout line: {text}");
    let mut expected_actual: Vec<_> = repeated.iter().map(|((byte, len), _)| text[*byte..byte + len].to_string()).collect();
    let mut actual = actual;
    actual.sort();
    expected_actual.sort();
    assert_eq!(actual, expected_actual, "each multi-glyph cluster has exactly one semantic replacement");
    let mut expected: Vec<_> = clusters.keys().map(|(byte, len)| text[*byte..byte + len].to_string()).collect();
    let mut mappings = mappings;
    expected.sort();
    mappings.sort();
    assert_eq!(mappings, expected, "each source cluster maps exactly once through ActualText or ToUnicode");
    mark_placement(&r.bytes, &pdf(&d, true).bytes);
}

#[test]
fn mark_text_harakat_clusters_are_mapped_once() {
    check_mark_clusters("مُحَمَّد");
}

#[test]
fn mark_text_zero_advance_dot_clusters_are_mapped_once() {
    check_mark_clusters("شنطة");
}

#[test]
fn mark_text_mixed_arabic_latin_and_digits_are_mapped_once() {
    check_mark_clusters("ABC 12 مُحَمَّد شنطة");
}

#[test]
fn mark_text_columns_and_rotations_keep_their_boundaries() {
    let mut vertical = TextObject::point(Point::new(200.0, 30.0), "§§\n§§", style(24.0));
    vertical.vertical = true;
    let layout = vectorcraft_text::layout(FontDb::global(), &vertical);
    assert_eq!(layout.lines.len(), 2);
    let d = doc(vec![vertical]);
    let r = pdf(&d, false);
    assert_eq!(mark_stream(&r.bytes).0, 2, "one text batch per vertical column");
    mark_placement(&r.bytes, &pdf(&d, true).bytes);

    let mut arc = BezPath::new();
    arc.move_to((40.0, 200.0));
    arc.curve_to((100.0, 80.0), (260.0, 80.0), (320.0, 200.0));
    let mut t = TextObject::point(Point::ZERO, "CURVE", style(24.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&arc), start: 0.0, end: None };
    let layout = vectorcraft_text::layout(FontDb::global(), &t);
    assert!(layout.glyphs.windows(2).all(|w| (w[0].angle - w[1].angle).abs() > 1e-4));
    let d = doc(vec![t]);
    let r = pdf(&d, false);
    assert_eq!(mark_stream(&r.bytes).0, layout.glyphs.len(), "different rotations still split");
    mark_placement(&r.bytes, &pdf(&d, true).bytes);
}

/// Type `text` with clusters of several glyphs along an arc, its glyphs turned or slanted by `effect`.
fn mark_text_on_an_arc(family: &str, text: &str, effect: PathEffect) -> Option<TextObject> {
    let mut arc = BezPath::new();
    arc.move_to((40.0, 200.0));
    arc.curve_to((100.0, 80.0), (260.0, 80.0), (320.0, 200.0));
    let mut t = mark_text_in(family, text)?;
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&arc), start: 0.0, end: None };
    t.path_effect = effect;
    Some(t)
}

/// Type `text` on an arc is read once and stands where its outlines do; `bends` tells whether the arc
/// bends its glyphs.
fn check_mark_text_on_an_arc(family: &str, text: &str, effect: PathEffect, bends: bool) {
    let Some(t) = mark_text_on_an_arc(family, text, effect) else { return };
    let layout = vectorcraft_text::layout(FontDb::global(), &t);
    assert_eq!(layout.glyphs.iter().any(|g| g.bend.is_some()), bends, "{family}, {effect:?}");
    let apart = |w: &[vectorcraft_text::PositionedGlyph]| (w[0].byte, w[0].len) == (w[1].byte, w[1].len) && (w[0].angle - w[1].angle).abs() > 1e-4;
    assert!(layout.glyphs.windows(2).any(apart), "a mark is turned otherwise than its letter: {family}, {effect:?}");
    let clusters: std::collections::BTreeSet<_> = layout.glyphs.iter().map(|g| (g.byte, g.len)).collect();
    let mut want: Vec<_> = clusters.into_iter().map(|(byte, len)| text[byte..byte + len].to_string()).collect();
    let d = doc(vec![t]);
    let r = pdf(&d, false);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let (_, _, mut read) = mark_stream(&r.bytes);
    want.sort();
    read.sort();
    assert_eq!(read, want, "{family}, {effect:?}");
    mark_placement(&r.bytes, &pdf(&d, true).bytes);
}

/// The glyphs of a cluster are turned by their own angles on a curved path, so they aren't written in
/// one line of text; the cluster is still read once.
#[test]
fn mark_text_on_a_curved_path_is_read_once() {
    for effect in [PathEffect::Skew, PathEffect::Rainbow] {
        // The arc bends the glyphs of letters that join, whose text is written unseen.
        check_mark_text_on_an_arc("Noto Sans Arabic", "مُحَمَّد", effect, true);
        // It turns or slants the glyphs of other letters.
        check_mark_text_on_an_arc("Noto Sans Hebrew", "שָׁלוֹם", effect, false);
    }
}

/// A mark with a color of its own is written apart from its letter, whose text holds both characters.
#[test]
fn a_mark_of_another_color_is_read_with_its_letter() {
    let Some(mut t) = mark_text("\u{628}") else { return };
    let red = CharStyle { fill: Paint::solid(Color::rgb(1.0, 0.0, 0.0)), ..t.runs[0].style.clone() };
    t.runs.push(TextRun::new("\u{64E}", red));
    let layout = vectorcraft_text::layout(FontDb::global(), &t);
    assert!(layout.glyphs.windows(2).any(|g| g[0].byte == g[1].byte && g[0].run != g[1].run), "the letter and its mark share a cluster");
    let read_of = |t: TextObject| mark_stream(&pdf(&doc(vec![t]), false).bytes).2;
    assert_eq!(read_of(t.clone()).concat(), "\u{628}\u{64E}");

    // A letter with a stroke alone is drawn as a path, so its mark is written with the cluster's text.
    let letter = &mut t.runs[0].style;
    (letter.fill, letter.stroke, letter.stroke_width) = (Paint::None, Paint::solid(Color::BLACK), 1.0);
    assert_eq!(read_of(t.clone()).concat(), "\u{628}\u{64E}");

    // So is it when the letter's gradient is too far away to be written.
    let far = GradientGeom { start: Point::new(1e9, 0.0), end: Point::new(2e9, 0.0), aspect: 1.0, focal: None };
    let letter = &mut t.runs[0].style;
    letter.fill = Paint::Gradient(Box::new(GradientPaint { geom: Some(far), ..GradientPaint::new(Gradient::default()) }));
    letter.stroke = Paint::None;
    assert_eq!(read_of(t).concat(), "\u{628}\u{64E}");
}

#[test]
fn mark_text_pdf_x_variants_export() {
    let Some(t) = mark_text("مُحَمَّد شنطة") else { return };
    let d = doc(vec![t]);
    for (standard, compatibility) in [("pdfX1a", "1.3"), ("pdfX3", "1.3"), ("pdfX4", "1.6")] {
        let settings: PdfSettings =
            serde_json::from_value(json!({"standard": standard, "compatibility": compatibility, "advanced": {"outlineText": false}})).unwrap();
        let r = export_with_report(&d, &PdfOptions { settings, ..Default::default() }).unwrap();
        assert_eq!(mark_stream(&r.bytes).0, 1, "{standard}");
        mark_placement(&r.bytes, &pdf(&d, true).bytes);
    }
}

/// The font draws the dots and vowel marks of a letter as glyphs of their own, off the baseline, and the
/// export gives such a letter as an ActualText span. Every line comes back as one object that reads as it was
/// typed, in the style it was set in, with its letters where they were.
#[test]
fn arabic_lines_come_back_as_they_were_typed() {
    use kurbo::Shape;
    let db = FontDb::global();
    for text in
        ["السلام عليكم", "النص العربي يكتب من اليمين إلى اليسار", "قرأ مع 123 أرقام", "مُحَمَّد رسول", "شنطة", "بيت (جديد)", "النص العربي يكتب من PDF"]
    {
        let Some(mut t) = mark_text(text) else { return };
        let width = vectorcraft_text::layout(db, &t).bounds.width();
        assert!(width > 0.0 && width < 900.0, "{text}");
        t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        // Right-to-left point type goes to the left of where it is set.
        t.xf = Affine::translate((950.0, 100.0));
        let mut d = Document::new(1000.0, 200.0);
        let layer = d.layers[0].id;
        let node = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone())));
        d.insert(Some(layer), 0, node).unwrap();
        let opened = import_as(&pdf(&d, false).bytes, TextAs::Text);
        assert_eq!(texts(&opened), [text]);
        let ink = |t: &TextObject| {
            let laid = vectorcraft_text::layout(db, t);
            laid.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| (t.xf * g.outline.clone()).bounding_box()).collect::<Vec<_>>()
        };
        opened.walk(|n| {
            let NodeKind::Text(read) = &n.kind else { return };
            assert!(!read.runs.is_empty(), "{text}");
            assert!(read.runs.iter().all(|run| run.style.font_style == "Regular" && run.style.baseline_shift == 0.0), "{text}: {:?}", read.runs);
            let (was, is) = (ink(&t), ink(read));
            assert!(!was.is_empty(), "{text}");
            assert_eq!(is.len(), was.len(), "{text}");
            let off = was.iter().zip(&is).map(|(a, b)| (a.center() - b.center()).hypot()).fold(0.0, f64::max);
            assert!(off < 1.0, "{text}: a glyph moved by {off} pt");
        });
    }
}

/// Type `runs` (with no paint of their own) styled by one solid fill under a solid stroke `weight`
/// wide, at `size` and scaled `scale` times.
fn fill_under_stroke(runs: Vec<TextRun>, size: f64, scale: f64, weight: f64) -> Document {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    let mut t = TextObject::point(Point::new(20.0, 60.0), "", style(size));
    t.runs = runs;
    t.xf *= Affine::scale(scale);
    let mut d = doc(vec![t]);
    let id = d.layers[0].children().unwrap()[0].id;
    d.node_mut(id).unwrap().appearance.items = vec![
        AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.7, 0.2)))),
        AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::rgb(0.9, 0.3, 0.1)), weight)),
    ];
    d
}

/// A run of `text` with no paint, at `size`.
fn unpainted(text: &str, size: f64) -> TextRun {
    TextRun { text: text.into(), style: CharStyle { fill: Paint::None, ..style(size) }, inline: None }
}

/// The operators of `d`'s export with real text, space-separated.
fn ops(d: &Document) -> String {
    String::from_utf8_lossy(&pdf(d, false).bytes).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Type whose characters have no paint, styled by one solid fill under one solid stroke, is
/// written as its own text, filled then stroked (rendering mode 2), not as outlines with invisible
/// text: a PDF editor that changes the text changes what shows (#9311). The stroke keeps its
/// weight through the type's scale. A stroke under the fill paints differently from text that is
/// filled then stroked, so that stays as it was.
#[test]
fn type_styled_by_a_fill_under_a_stroke_is_written_as_filled_and_stroked_text() {
    let d = fill_under_stroke(vec![unpainted("Styled", 24.0)], 24.0, 2.0, 1.5);
    let written = ops(&d);
    assert!(written.contains("2 Tr") && !written.contains("3 Tr"), "filled and stroked text, no invisible copy");
    let back = import_as(&pdf(&d, false).bytes, TextAs::Text);
    assert_eq!(texts(&back), ["Styled"]);
    let mut weights = vec![];
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let scale = t.xf.determinant().abs().sqrt();
            weights.extend(t.runs.iter().filter(|r| !r.style.fill.is_none() && r.style.has_stroke()).map(|r| r.style.stroke_width * scale));
        }
    });
    assert!(!weights.is_empty() && weights.iter().all(|w| (w - 1.5).abs() < 0.05), "the stroke's weight on the page: {weights:?}");
    let mut under = d.clone();
    let id = under.layers[0].children().unwrap()[0].id;
    under.node_mut(id).unwrap().appearance.items.reverse();
    let under = ops(&under);
    assert!(!under.contains("2 Tr") && under.contains("3 Tr"), "a stroke under the fill stays outlines with invisible text");
}

/// Type styled by a fill under a stroke with a glyph that its font would draw in colours the layout
/// leaves out (a bitmap past the size cap) is painted as outlines, that glyph's too.
#[test]
fn a_glyph_whose_colours_are_left_out_is_filled_and_stroked_as_outlines() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, colour_bitmap_font_as, solid_png};
    const FAMILY: &str = "Realtext Oversized";
    FontDb::global().add_font(colour_bitmap_font_as(FAMILY, true, &solid_png(1025, COLOUR_LARGE)).unwrap());
    let styled = |text: &str| {
        let mut run = unpainted(text, 24.0);
        run.style.font_family = FAMILY.into();
        fill_under_stroke(vec![run], 24.0, 1.0, 1.0)
    };
    assert!(ops(&styled("F")).contains("2 Tr"), "other glyphs are filled and stroked text");
    let written = ops(&styled(&format!("{COLOUR_CHAR}F")));
    assert!(!written.contains("2 Tr") && written.contains("3 Tr"), "outlines with invisible text");
    assert!(!written.contains("/Type3"), "no bitmap in either");

    let glyph = pdf(&styled(&COLOUR_CHAR.to_string()), false);
    let mut filled = false;
    let mut stroked = false;
    import_as(&glyph.bytes, TextAs::Text).walk(|n| {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            filled |= n.appearance.has_drawn_fill();
            stroked |= n.appearance.has_drawn_stroke();
        }
    });
    assert!(filled && stroked, "the glyph's outline is filled and stroked");
}

/// Type whose characters have no paint, styled by a see-through solid fill under (or over) a
/// stroke, is written as text filled at that opacity, with the stroke as a path, not as outlines
/// with invisible text. An overprinting fill, which text isn't written for, stays outlines.
#[test]
fn type_with_a_see_through_fill_of_its_own_is_written_as_filled_text() {
    let styled = |overprint| {
        let mut d = fill_under_stroke(vec![unpainted("Styled", 24.0)], 24.0, 1.0, 1.5);
        let id = d.layers[0].children().unwrap()[0].id;
        if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut d.node_mut(id).unwrap().appearance.items[0] {
            (f.opacity, f.overprint) = (0.5, overprint);
        }
        d
    };
    let d = styled(false);
    assert!(!ops(&d).contains("3 Tr"), "no invisible copy");
    let mut filled = vec![];
    import_as(&pdf(&d, false).bytes, TextAs::Text).walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            filled.push((t.plain_text(), t.first_style().fill.color()));
        }
    });
    assert_eq!(filled.len(), 1, "one type object: {filled:?}");
    assert_eq!(filled[0].0, "Styled");
    assert!(filled[0].1.is_some(), "the text itself is filled");
    assert!(ops(&styled(true)).contains("3 Tr"), "an overprinting fill stays outlines with invisible text");
    // The stroke under the characters, the fill over them.
    let mut under = styled(false);
    let id = under.layers[0].children().unwrap()[0].id;
    let ap = &mut under.node_mut(id).unwrap().appearance;
    ap.items.swap(0, 1);
    ap.set_contents_at(1);
    assert!(!ops(&under).contains("3 Tr"), "no invisible copy over a stroke either");
}

/// The style's stroke paints over every fill. A strikethrough bar is a path: it is filled before
/// the text and stroked after it, so its fill doesn't cover the glyphs' stroke. Type whose glyphs
/// overlap, stroke included, stays outlines, where one path takes the fill and then the stroke.
#[test]
fn the_stroke_of_type_written_filled_and_stroked_stays_over_every_fill() {
    let struck = TextRun { style: CharStyle { strikethrough: true, ..unpainted("Struck", 48.0).style }, ..unpainted("Struck", 48.0) };
    let written = ops(&fill_under_stroke(vec![struck], 48.0, 1.0, 1.0));
    // The page's content stream: the one that writes the text.
    let bt = written.find(" BT ").unwrap();
    let content = &written[written[..bt].rfind(" stream ").unwrap()..];
    let content = &content[..content.find(" endstream ").unwrap()];
    let (bt, et) = (content.find(" BT ").unwrap(), content.rfind(" ET ").unwrap());
    assert!(content[..bt].contains(" f ") && !content[..bt].contains(" S "), "the bar filled before the text: {content}");
    assert!(content[et..].contains(" S ") && !content[et..].contains(" f "), "the bar stroked after it: {content}");
    // Glyphs tracked into each other stay outlines: filled and stroked text paints glyph by glyph,
    // so the second H's fill would cover the first's stroke.
    let tracked = TextRun { style: CharStyle { tracking: -300.0, ..unpainted("HH", 48.0).style }, ..unpainted("HH", 48.0) };
    let written = ops(&fill_under_stroke(vec![tracked], 48.0, 1.0, 1.0));
    assert!(!written.contains("2 Tr") && written.contains("3 Tr"), "overlapping glyphs stay outlines with invisible text");
    // So do the lines of one run set on 1 pt leading: the second line's stems reach the first's.
    let tight = TextRun { style: CharStyle { leading: Some(1.0), ..unpainted("H", 48.0).style }, ..unpainted("H\nH", 48.0) };
    let tight = fill_under_stroke(vec![tight], 48.0, 1.0, 1.0);
    let written = ops(&tight);
    assert!(!written.contains("2 Tr") && written.contains("3 Tr"), "overlapping lines stay outlines with invisible text");
    // So does a glyph that holds another's later part well clear of its edges: a square over the
    // dot of an exclamation mark, under its stem.
    let mark = TextRun { style: CharStyle { kerning: Some(-300.0), ..unpainted("!", 100.0).style }, ..unpainted("!", 100.0) };
    let square = TextRun { style: CharStyle { baseline_shift: -11.55, ..unpainted("\u{25A0}", 50.0).style }, ..unpainted("\u{25A0}", 50.0) };
    let written = ops(&fill_under_stroke(vec![mark, square], 100.0, 1.0, 1.0));
    assert!(!written.contains("2 Tr") && written.contains("3 Tr"), "a glyph inside another stays outlines with invisible text");
    // The stroke's corners count: two x's whose mitered tips reach each other stay outlines, though
    // with beveled corners they stay clear and are written as text.
    let joined = |join| {
        let xx = TextRun { style: CharStyle { tracking: 26.0, ..unpainted("xx", 48.0).style }, ..unpainted("xx", 48.0) };
        let mut d = fill_under_stroke(vec![xx], 48.0, 1.0, 4.0);
        let id = d.layers[0].children().unwrap()[0].id;
        if let vectorcraft_doc::AppearanceItem::Stroke(st) = &mut d.node_mut(id).unwrap().appearance.items[1] {
            st.join = join;
        }
        ops(&d)
    };
    let (mitered, beveled) = (joined(vectorcraft_doc::LineJoin::Miter), joined(vectorcraft_doc::LineJoin::Bevel));
    assert!(!mitered.contains("2 Tr") && mitered.contains("3 Tr"), "mitered tips that reach a neighbour stay outlines");
    assert!(beveled.contains("2 Tr"), "the same type with beveled corners is written as text");
}

/// With Trim Inner Stroke Lobes on, a stroke wide enough to fold inside a glyph's tight curves is
/// drawn as its trimmed outline, as other strokes are: type with it stays outlines, which text
/// filled and stroked can't paint. The same type with trimming off is written as text.
#[test]
fn type_whose_stroke_trims_inner_lobes_stays_outlines() {
    use vectorcraft_effects::stroke::with_trim_inner_lobes;
    let d = fill_under_stroke(vec![unpainted("e", 12.0)], 12.0, 1.0, 4.0);
    let (trimmed, kept) = (with_trim_inner_lobes(true, || ops(&d)), with_trim_inner_lobes(false, || ops(&d)));
    assert!(!trimmed.contains("2 Tr") && trimmed.contains("3 Tr"), "a trimmed stroke stays outlines with invisible text");
    assert!(kept.contains("2 Tr"), "the same type without trimming is written as text");
    // Lobes are found on the page: the same stroke on type set 100 times smaller and scaled up
    // 100 times stays outlines too.
    let scaled = fill_under_stroke(vec![unpainted("e", 0.12)], 0.12, 100.0, 4.0);
    let trimmed = with_trim_inner_lobes(true, || ops(&scaled));
    assert!(!trimmed.contains("2 Tr") && trimmed.contains("3 Tr"), "a trimmed stroke on scaled type stays outlines");
}

/// A stroke whose width in text space passes the writer's coordinate limit is not written as text:
/// it takes the outline route. A narrower stroke on the same type is written as text.
#[test]
fn type_whose_stroke_is_too_wide_to_write_stays_outlines() {
    let wide = ops(&fill_under_stroke(vec![unpainted("H", 24.0)], 24.0, 1e-3, 2e6));
    let narrow = ops(&fill_under_stroke(vec![unpainted("H", 24.0)], 24.0, 1e-3, 1e-3));
    assert!(!wide.contains("2 Tr"), "a stroke past the coordinate limit is not written as text");
    assert!(narrow.contains("2 Tr"), "a stroke within it is written as text");
}

/// Exporting type reads its glyphs a fixed number of times, not once for each of its runs: type in
/// 60 runs reads as many glyphs as the same type in one run, as text, as outlines, as invisible
/// text, as filled and stroked text and with ruby. The bars of 60 underlined runs, one for each
/// run, are each read twice: into the index and out of it.
#[test]
fn type_in_many_runs_reads_its_glyphs_as_often_as_in_one() {
    const CHARS: usize = 60;
    let runs = |n: usize, st: CharStyle| -> Vec<TextRun> { (0..n).map(|_| TextRun::new("n".repeat(CHARS / n), st.clone())).collect() };
    let typed = |runs: Vec<TextRun>| TextObject { runs, ..TextObject::point(Point::new(20.0, 60.0), "", style(6.0)) };
    let painted = |n: usize| doc(vec![typed(runs(n, style(6.0)))]);
    let invisible = |n: usize| doc(vec![typed(runs(n, CharStyle { fill: Paint::None, ..style(6.0) }))]);
    let filled_and_stroked = |n: usize| fill_under_stroke(runs(n, CharStyle { fill: Paint::None, ..style(6.0) }), 6.0, 1.0, 0.05);
    let ruby = |n: usize| doc(vec![TextObject { ruby: vec![vectorcraft_doc::RubySpan::new(0, 1, "x")], ..typed(runs(n, style(6.0))) }]);
    let reads = |d: &Document, outline: bool| {
        let before = vectorcraft_text::test_fonts::run_items_on_this_thread();
        pdf(d, outline);
        vectorcraft_text::test_fonts::run_items_on_this_thread() - before
    };
    assert!(ops(&filled_and_stroked(CHARS)).contains("2 Tr"), "filled and stroked text");
    type Build<'a> = &'a dyn Fn(usize) -> Document;
    let cases: [(&str, Build, bool); 5] = [
        ("text", &painted, false),
        ("outlines", &painted, true),
        ("invisible text", &invisible, false),
        ("filled and stroked text", &filled_and_stroked, false),
        ("ruby", &ruby, false),
    ];
    for (name, build, outline) in cases {
        let one = reads(&build(1), outline);
        assert!(one >= 2 * CHARS as u64, "{name}: every glyph is read into the index and out of it: {one}");
        assert_eq!(reads(&build(CHARS), outline), one, "{name}");
    }
    let underlined = doc(vec![typed(runs(CHARS, CharStyle { underline: true, ..style(6.0) }))]);
    assert_eq!(reads(&underlined, false) - reads(&painted(CHARS), false), 2 * CHARS as u64, "a bar for each run");
}

/// A line real text leaves out (its pen beyond the writer's coordinate limit, though the type is
/// small on the page) is drawn as the outlines it stands for, as type with this style was before.
#[test]
fn a_filled_and_stroked_line_too_long_to_write_as_text_is_drawn_as_outlines() {
    let d = fill_under_stroke(vec![unpainted(&"H".repeat(16_000), 100_000.0)], 100_000.0, 1e-4, 1.0);
    let drawn = ink(&import_as(&pdf(&d, false).bytes, TextAs::Outlines));
    let outlined = ink(&import_as(&pdf(&d, true).bytes, TextAs::Outlines));
    assert!(drawn.width() > outlined.width() * 0.99, "{drawn:?} against {outlined:?}");
}

/// The see-through fill of a line real text leaves out is drawn as outlines too, not lost: a fill
/// of the object's own that the characters' text would stand in for.
#[test]
fn a_see_through_line_too_long_to_write_as_text_keeps_its_fill() {
    let mut d = fill_under_stroke(vec![unpainted(&"H".repeat(16_000), 100_000.0)], 100_000.0, 1e-4, 1.0);
    let id = d.layers[0].children().unwrap()[0].id;
    if let vectorcraft_doc::AppearanceItem::Fill(f) = &mut d.node_mut(id).unwrap().appearance.items[0] {
        f.opacity = 0.5;
    }
    let filled = |outline_text| {
        let mut widths = vec![];
        import_as(&pdf(&d, outline_text).bytes, TextAs::Outlines).walk(|n| {
            if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.appearance.fill().is_some() {
                widths.extend(n.geometric_bounds().map(|b| b.width()));
            }
        });
        widths.into_iter().fold(0.0, f64::max)
    };
    let (drawn, outlined) = (filled(false), filled(true));
    assert!(outlined > 400.0 && drawn > outlined * 0.99, "{drawn} against {outlined}");
}
