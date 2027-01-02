//! Type a PDF-compatible `.ai` reads from its editing data, set in a font that isn't available
//! and that its PDF part carries: drawn in the PDF part's copy of the font, as the PDF part's type
//! is ([`crate::PageFonts`]).

use kurbo::{Point, Rect, Shape};
use vectorcraft_doc::{
    CharStyle, Document, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, InlineArt, Node, NodeId, NodeKind, PatternDef, PatternEdit, TextObject,
    TextRun,
};
use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font, build_merged_file_font};

use super::file_fonts::keep_copied_page_fonts;
use super::tests_native::{
    ascii85, layer, native_with_text, private, symbol_area_object, symbol_def, text_document, text_object, unsplit_text_document, utf16,
};
use crate::PageFonts;

/// A font named `postscript` holding a glyph for each character of `text`, under the family and
/// style the PDF part's import gives it (which differ from those its PostScript name gives).
fn page_font(postscript: &str, text: &str) -> ImageBlob {
    let glyphs: Vec<FileGlyph> =
        text.chars().map(|ch| FileGlyph { ch, outline: Rect::new(50.0, 0.0, 450.0, 700.0).to_path(0.1), advance: 500.0 }).collect();
    let info = FileFontInfo {
        family: "Page Family".into(),
        style: "Page Style".into(),
        postscript: postscript.into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &glyphs).unwrap())
}

/// Type `text` in `style` at `at`, drawn in the file's font `fonts` when it has one.
fn type_node(doc: &mut Document, at: Point, text: &str, style: CharStyle, fonts: Option<Vec<FileFont>>) -> Node {
    let mut t = TextObject::point(at, text, style);
    t.file_fonts = fonts.map(|f| Box::new(FileFonts::new(f, text)));
    Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)))
}

/// The document read from a PDF part whose type, `text`, is drawn in a font the file carries under
/// PostScript name `postscript`, kept as the PDF part's import keeps it.
fn page(postscript: &str, text: &str) -> Document {
    let mut page = Document::new(100.0, 100.0);
    let blob = page_font(postscript, text);
    let key = blob.content_key();
    page.images.insert(key.clone(), blob);
    let font = FileFont { family: "Page Family".into(), style: "Page Style".into(), key };
    let style = CharStyle { font_family: "Page Family".into(), font_style: "Page Style".into(), size: 14.0, ..Default::default() };
    // Where the editing copy's story ([`editing_copy`]) puts its type.
    let node = type_node(&mut page, Point::new(58.5, 38.5), text, style, Some(vec![font]));
    let layer = page.layers[0].id;
    page.insert(Some(layer), usize::MAX, node).unwrap();
    page
}

/// The editing copy of a file with one story, `Hi`, set in the font of PostScript name `font`.
fn editing_copy(font: &str) -> Vec<u8> {
    editing_copy_with_text(font, "Hi\r")
}

fn editing_copy_with_text(font: &str, text: &str) -> Vec<u8> {
    let mut doc = text_document(&[(text, 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]).replace("(Helvetica)", &format!("({font})"));
    if !text.is_ascii() {
        doc = doc.replace(&format!("({text})"), &format!("({})", utf16(text)));
    }
    // Keep ASCII85's end marker on one line.
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    private(&native_with_text(&layer("Type", true, &text_object(0)), &doc))
}

fn texts(doc: &Document) -> Vec<&TextObject> {
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            out.push(&**t);
        }
    });
    out
}

/// How many of the glyphs `t` is laid out in come from a font a file carried, of all of them.
fn file_glyphs(t: &TextObject) -> (usize, usize) {
    let db = FontDb::global();
    let laid = vectorcraft_text::layout(db, t);
    (laid.glyphs.iter().filter(|g| db.is_file_font(g.font_id)).count(), laid.glyphs.len())
}

#[test]
fn type_from_the_editing_data_is_drawn_in_the_font_the_pdf_part_carries() {
    let page = page("PageOnlySans-Bold", "Hi");
    let blob = page.images.values().next().unwrap().bytes.clone();
    let (doc, notes, read) = crate::layered_ai(&editing_copy("PageOnlySans-Bold"), page, vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let [t] = texts(&doc)[..] else { panic!("one text object: {:?} {notes:?}", texts(&doc)) };
    assert_eq!(t.plain_text(), "Hi");
    let run = &t.runs[0].style;
    let fonts = &t.file_fonts.as_ref().expect("the type takes the PDF part's font").fonts;
    assert_eq!(fonts.len(), 1, "{fonts:?}");
    // The font named for the family and style the type is set in, which the editing data's
    // PostScript name gives, not the PDF part's.
    assert_eq!((fonts[0].family.as_str(), fonts[0].style.as_str()), (run.font_family.as_str(), run.font_style.as_str()));
    assert_ne!(run.font_family, "Page Family");
    let kept = doc.images.get(&fonts[0].key).expect("the font is kept with the document");
    assert_eq!(kept.bytes, blob);
    assert_eq!(file_glyphs(t), (2, 2), "both characters drawn in the file's font");
    // The caches are measured in the file's font.
    let laid = vectorcraft_text::layout(FontDb::global(), t);
    assert_eq!(t.cached_baselines, laid.baselines());
    assert_eq!(t.cached_ink.map(|(b, _)| b), Some(laid.bounds));
}

#[test]
fn type_from_the_editing_data_takes_a_subset_without_a_variation_selector_glyph() {
    let postscript = "PageOnlySans-Bold";
    let page = page(postscript, "Hi");
    let key = page.images.keys().next().unwrap().clone();
    let (mut doc, _) = crate::ai_alone(&editing_copy_with_text(postscript, "H\u{fe0f}i\r")).unwrap();

    PageFonts::of(&page).keep_in(&mut doc);

    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    assert_eq!(t.plain_text(), "H\u{fe0f}i");
    let [font] = t.file_fonts_in_use() else { panic!("expected a covering file font") };
    assert_eq!(font.key, key);
}

#[test]
fn an_empty_run_does_not_make_an_incomplete_subset_bindable() {
    let postscript = "PageOnlySans-Bold";
    let (mut doc, _) = crate::ai_alone(&editing_copy(postscript)).unwrap();
    let style = texts(&doc)[0].runs[0].style.clone();
    let empty = type_node(&mut doc, Point::new(58.5, 58.5), "", style, None);
    doc.insert(Some(doc.layers[0].id), usize::MAX, empty).unwrap();

    assert!(!PageFonts::of(&page(postscript, "H")).can_bind_to(&doc));
    assert!(PageFonts::of(&page(postscript, "Hi")).can_bind_to(&doc));
}

#[test]
fn an_empty_run_does_not_make_the_pdf_part_wanted() {
    let postscript = "PageOnlySans-Bold";
    let (family, style, _) = crate::import::document_font(postscript, None, None);
    let missing = CharStyle { font_family: family, font_style: style, ..Default::default() };
    let mut doc = Document::new(100.0, 100.0);
    let empty = type_node(&mut doc, Point::new(10.0, 40.0), "", missing, None);
    let id = empty.id;
    doc.insert(Some(doc.layers[0].id), usize::MAX, empty).unwrap();

    assert!(!PageFonts::wanted_by(&doc, [postscript]));

    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a text object") };
    t.runs[0].text.push_str("Hi");
    assert!(PageFonts::wanted_by(&doc, [postscript]));
}

#[test]
fn a_whitespace_only_run_takes_the_page_font() {
    let postscript = "PageOnlySans-Bold";
    let page = page(postscript, "Hi ");
    let key = page.images.keys().next().unwrap();
    let (family, style, _) = crate::import::document_font(postscript, None, None);
    let missing = CharStyle { font_family: family, font_style: style, ..Default::default() };
    let mut doc = Document::new(100.0, 100.0);
    let space = type_node(&mut doc, Point::new(10.0, 40.0), " ", missing, None);
    doc.insert(Some(doc.layers[0].id), usize::MAX, space).unwrap();

    let fonts = PageFonts::of(&page);
    assert!(fonts.can_bind_to(&doc));
    fonts.keep_in(&mut doc);

    let [t] = texts(&doc)[..] else { panic!("expected one text object") };
    let [font] = t.file_fonts_in_use() else { panic!("expected the space to use the page font") };
    assert_eq!(&font.key, key);
}

/// While a pattern is edited, the tile that Cancel puts back takes the page's font too, and the font stays with the
/// other images of the document.
#[test]
fn type_in_the_original_of_an_edited_pattern_takes_the_page_font() {
    let postscript = "PageOnlySans-Bold";
    let page = page(postscript, "Hi");
    let key = page.images.keys().next().unwrap();
    let (family, style, _) = crate::import::document_font(postscript, None, None);
    let missing = CharStyle { font_family: family, font_style: style, ..Default::default() };
    let mut doc = Document::new(100.0, 100.0);
    let text = type_node(&mut doc, Point::new(10.0, 40.0), "Hi", missing, None);
    let original = PatternDef::new("Editing", vec![std::sync::Arc::new(text)]);
    doc.pattern_edit = Some(PatternEdit { pattern: "Editing".into(), layer: NodeId(0), original: Some(original) });
    let picture = ImageBlob::new("image/png", vec![1, 2, 3]);
    doc.images.insert("picture".into(), picture.clone());

    let fonts = PageFonts::of(&page);
    assert!(fonts.can_bind_to(&doc));
    fonts.keep_in(&mut doc);

    let original = doc.pattern_edit.as_ref().unwrap().original.as_ref().unwrap();
    let NodeKind::Text(t) = &original.art[0].kind else { panic!("expected a text object") };
    let [font] = t.file_fonts_in_use() else { panic!("expected the type to use the page font") };
    assert_eq!(&font.key, key);
    assert_eq!(doc.images.get(key), page.images.get(key));
    assert_eq!(doc.images.get("picture"), Some(&picture));
}

#[test]
fn type_with_inline_art_takes_a_subset_covering_its_text() {
    let postscript = "PageOnlySans-Bold";
    let page = page(postscript, "Hi");
    let key = page.images.keys().next().unwrap();
    let (mut doc, _) = crate::ai_alone(&editing_copy(postscript)).unwrap();
    let id = doc.layers[0].children().unwrap()[0].id;
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected a text object") };
    t.runs.push(TextRun::inline(InlineArt::new("Mark"), t.runs[0].style.clone()));

    PageFonts::of(&page).keep_in(&mut doc);

    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    let [font] = t.file_fonts_in_use() else { panic!("expected a covering file font") };
    assert_eq!(&font.key, key);
}

#[test]
fn type_copied_into_an_unread_slot_keeps_its_page_font_blob() {
    let mut page = page("PageOnlySans-Bold", "Hi");
    let key = "page-font";
    let (content_key, blob) = page.images.pop_first().unwrap();
    let bytes = blob.bytes.clone();
    page.images.insert(key.into(), blob);
    let images = std::mem::take(&mut page.images);
    let id = page.layers[0].children().unwrap()[0].id;
    let NodeKind::Text(t) = &mut page.node_mut(id).unwrap().kind else { panic!("not text") };
    t.file_fonts.as_mut().unwrap().map_keys(|k| {
        assert_eq!(*k, content_key);
        *k = key.into();
    });
    let db = FontDb::global();
    assert!(db.bind_file_fonts(t, |k| images.get(k)));
    t.cached_bounds = Some(vectorcraft_text::layout(db, t).bounds);
    page.images = images;
    // The editing copy has a slot for a story its text document doesn't contain.
    let stories = unsplit_text_document(&[("Other\r", 0, (8200.0, 8180.0), (0.0, 0.0), 0.0)]);
    let editing = private(&native_with_text(&layer("Unread story", true, &text_object(1)), &stories));

    let (doc, notes, read) = crate::layered_ai(&editing, page, vec![], false, false, 1.0).unwrap();

    assert!(read, "{notes:?}");
    assert_eq!(doc.layers[0].name.as_deref(), Some("Unread story"));
    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    assert_eq!(t.plain_text(), "Hi");
    let [font] = t.file_fonts_in_use() else { panic!("expected the copied text's file font") };
    assert_eq!(font.key, key);
    let kept = doc.images.get(&font.key).expect("the copied text's font is kept");
    assert_eq!(kept.mime, FILE_FONT_MIME);
    assert_eq!(kept.bytes, bytes);
    assert_eq!(file_glyphs(t), (2, 2));
}

#[test]
fn copied_page_type_and_existing_type_keep_their_own_fonts_when_keys_collide() {
    let page = page("PageOnlySans-Bold", "Hi");
    let (key, page_blob) = page.images.first_key_value().unwrap();
    let mut doc = Document::new(100.0, 100.0);
    let original_blob = page_font("PageOnlySans-Bold", "XY");
    assert_ne!(original_blob.bytes, page_blob.bytes);
    doc.images.insert(key.clone(), original_blob.clone());

    let db = FontDb::global();
    let layer = doc.layers[0].id;
    let mut copied = page.layers[0].children().unwrap()[0].as_ref().clone();
    let NodeKind::Text(t) = &mut copied.kind else { panic!("not text") };
    assert!(db.bind_file_fonts(t, |k| page.images.get(k)));
    let style = t.runs[0].style.clone();
    let font = t.file_fonts_in_use()[0].clone();
    let mut original = type_node(&mut doc, Point::new(10.0, 20.0), "XY", style, Some(vec![font]));
    let NodeKind::Text(t) = &mut original.kind else { panic!("not text") };
    assert!(db.bind_file_fonts(t, |k| doc.images.get(k)));
    let original_id = original.id;
    doc.insert(Some(layer), usize::MAX, original).unwrap();
    copied.id = doc.alloc_id();
    let copied_id = copied.id;
    doc.insert(Some(layer), usize::MAX, copied).unwrap();

    keep_copied_page_fonts(&mut doc, Some(&page));

    // Bind from the destination's stored keys, as on reopen.
    let images = doc.images.clone();
    for (id, blob) in [(original_id, &original_blob), (copied_id, page_blob)] {
        let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
        assert!(db.bind_file_fonts(t, |k| images.get(k)));
        let laid = vectorcraft_text::layout(db, t);
        assert_eq!(laid.glyphs.len(), 2);
        for glyph in laid.glyphs {
            assert_eq!(db.face_by_id(glyph.font_id).unwrap().file_data(), blob.bytes.as_slice());
        }
    }
}

#[test]
fn type_from_the_editing_data_takes_the_first_subset_that_covers_it() {
    let postscript = "PageOnlySans-Bold";
    let mut page = page("ABCDEF+PageOnlySans-Bold", "H");
    // Keep the first subset first in painting order, on a separate layer so the two runs
    // at the same baseline are collected as separate page text objects.
    std::sync::Arc::make_mut(&mut page.layers[0]).visible = false;
    let blob = page_font(postscript, "Hi");
    let key = blob.content_key();
    page.images.insert(key.clone(), blob);
    let font = FileFont { family: "Page Family".into(), style: "Page Style".into(), key: key.clone() };
    let style = texts(&page)[0].runs[0].style.clone();
    let mut second = type_node(&mut page, Point::new(58.5, 38.5), "Hi", style, Some(vec![font]));
    let NodeKind::Text(t) = &mut second.kind else { panic!("not text") };
    let db = FontDb::global();
    assert!(db.bind_file_fonts(t, |key| page.images.get(key)));
    t.cached_bounds = Some(vectorcraft_text::layout(db, t).bounds);
    let layer = page.add_layer(Some("PDF text"));
    page.insert(Some(layer), usize::MAX, second).unwrap();

    let (doc, notes, read) = crate::layered_ai(&editing_copy(postscript), page, vec![], false, true, 1.0).unwrap();

    assert!(read, "{notes:?}");
    assert_eq!(doc.layers[0].name.as_deref(), Some("Type"));
    let [t] = texts(&doc)[..] else { panic!("one text object: {:?} {notes:?}", texts(&doc)) };
    assert_eq!(t.plain_text(), "Hi");
    let [font] = t.file_fonts_in_use() else { panic!("expected a covering file font") };
    assert_eq!(font.key, key);
    assert_eq!(file_glyphs(t), (2, 2));
}

#[test]
fn type_from_the_editing_data_keeps_the_fallback_when_page_font_names_collide() {
    let postscript = "PageOnlySans-Bold";
    let other = "PageOnlySans-Bd";
    assert_eq!(crate::import::document_font(postscript, None, None), crate::import::document_font(other, None, None));
    let mut page = page(postscript, "Hi");
    let blob = page_font(other, "Hi");
    let key = blob.content_key();
    page.images.insert(key.clone(), blob);
    let style = texts(&page)[0].runs[0].style.clone();
    let font = FileFont { family: style.font_family.clone(), style: style.font_style.clone(), key };
    let second = type_node(&mut page, Point::new(58.5, 78.5), "Hi", style, Some(vec![font]));
    let layer = page.layers[0].id;
    page.insert(Some(layer), usize::MAX, second).unwrap();

    let (mut doc, _) = crate::ai_alone(&editing_copy(postscript)).unwrap();
    PageFonts::of(&page).keep_in(&mut doc);

    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    assert_eq!(t.plain_text(), "Hi");
    assert!(t.file_fonts.is_none(), "{:?}", t.file_fonts);
    assert!(doc.images.values().all(|b| b.mime != FILE_FONT_MIME));
    assert!(PageFonts::wanted_by(&doc, ["ABCDEF+PageOnlySans-Bold", "GHIJKL+PageOnlySans-Bold"]));
    assert!(PageFonts::wanted_by(&doc, [postscript, other]));
}

/// A font the PDF import built from the glyphs of two names that map to one family and style is not
/// taken, though it covers the text and neither name's glyphs conflict.
#[test]
fn type_from_the_editing_data_keeps_the_fallback_when_the_page_font_merges_two_names() {
    let (postscript, other) = ("PageOnlySans-Bold", "PageOnlySans-Bd");
    for (others, taken) in [(vec![other.to_string()], false), (vec![], true)] {
        let mut page = page(postscript, "Hi");
        let info = FileFontInfo { postscript: postscript.into(), family: "Page Family".into(), style: "Page Style".into(), ..Default::default() };
        let glyphs = ['H', 'i'].map(|ch| FileGlyph { ch, outline: Rect::new(50.0, 0.0, 450.0, 700.0).to_path(0.1), advance: 500.0 });
        let blob = ImageBlob::new(FILE_FONT_MIME, build_merged_file_font(&info, &others, &glyphs, &[]).unwrap());
        *page.images.values_mut().next().unwrap() = blob;
        let (mut doc, _) = crate::ai_alone(&editing_copy(postscript)).unwrap();

        let fonts = PageFonts::of(&page);
        assert_eq!(fonts.can_bind_to(&doc), taken, "{others:?}");
        fonts.keep_in(&mut doc);

        let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
        assert_eq!(t.file_fonts.is_some(), taken, "{others:?}");
    }
}

/// All Caps and Small Caps type takes a subset when it has the capitals the type is drawn in,
/// whether or not it has the letters as typed.
#[test]
fn cased_type_takes_a_subset_with_the_capitals_it_is_drawn_in() {
    let postscript = "PageOnlySans-Bold";
    let (doc, _) = crate::ai_alone(&editing_copy(postscript)).unwrap();
    let plain = texts(&doc)[0].runs[0].style.clone();
    let all_caps = CharStyle { all_caps: true, ..plain.clone() };
    let small_caps = CharStyle { small_caps: Some(70.0), ..plain.clone() };
    for (style, subset, taken) in [
        (&plain, "Hi", true),
        (&plain, "HI", false),
        (&all_caps, "Hi", false),
        (&all_caps, "HI", true),
        (&all_caps, "HIi", true),
        (&small_caps, "Hi", false),
        (&small_caps, "HI", true),
        (&small_caps, "HIi", true),
    ] {
        let mut doc = doc.clone();
        let cased = type_node(&mut doc, Point::new(58.5, 58.5), "Hi", style.clone(), None);
        let id = cased.id;
        doc.insert(Some(doc.layers[0].id), usize::MAX, cased).unwrap();
        PageFonts::of(&page(postscript, subset)).keep_in(&mut doc);
        let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("not text") };
        let case = (style.all_caps, style.small_caps, subset);
        assert_eq!(t.file_fonts.is_some(), taken, "{case:?}");
        if taken {
            assert_eq!(file_glyphs(t), (2, 2), "{case:?}");
            assert!(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().all(|g| g.gid != 0), "{case:?}");
        }
    }
}

/// Type whose accent is a combining mark takes a subset that has the composed letter and no glyph for
/// the mark.
#[test]
fn type_with_a_combining_mark_takes_a_subset_with_the_composed_letter() {
    let postscript = "PageOnlySans-Bold";
    let (doc, _) = crate::ai_alone(&editing_copy(postscript)).unwrap();
    let plain = texts(&doc)[0].runs[0].style.clone();
    let all_caps = CharStyle { all_caps: true, ..plain.clone() };
    for (style, subset, taken) in [(&plain, "Hé", true), (&plain, "He", false), (&all_caps, "Hé", false), (&all_caps, "HÉ", true)] {
        let mut doc = doc.clone();
        let accented = type_node(&mut doc, Point::new(58.5, 58.5), "He\u{301}", style.clone(), None);
        let id = accented.id;
        doc.insert(Some(doc.layers[0].id), usize::MAX, accented).unwrap();
        PageFonts::of(&page(postscript, subset)).keep_in(&mut doc);
        let NodeKind::Text(t) = &doc.node(id).unwrap().kind else { panic!("not text") };
        let case = (style.all_caps, subset);
        assert_eq!(t.file_fonts.is_some(), taken, "{case:?}");
        if taken {
            assert_eq!(file_glyphs(t), (2, 2), "{case:?}");
            assert!(vectorcraft_text::layout(FontDb::global(), t).glyphs.iter().all(|g| g.gid != 0), "{case:?}");
        }
    }
}

/// The layers match the page's type when the comparison measures both in the font the file carries.
#[test]
fn the_untrusted_layer_comparison_measures_type_in_the_font_the_page_carries() {
    let postscript = "PageOnlyWide-Bold";
    let private = editing_copy(postscript);
    let (mut page, _) = crate::ai_alone(&private).unwrap();
    let mut id = None;
    page.walk(|n| {
        if matches!(n.kind, NodeKind::Text(_)) {
            assert!(id.replace(n.id).is_none());
        }
    });
    let db = FontDb::global();
    let glyphs: Vec<FileGlyph> =
        "Hi".chars().map(|ch| FileGlyph { ch, outline: Rect::new(50.0, 0.0, 1750.0, 700.0).to_path(0.1), advance: 1800.0 }).collect();
    let info = FileFontInfo {
        family: "Page Wide".into(),
        style: "Regular".into(),
        postscript: postscript.into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &glyphs).unwrap());
    let key = blob.content_key();
    page.images.insert(key.clone(), blob);
    let images = page.images.clone();
    let NodeKind::Text(t) = &mut page.node_mut(id.unwrap()).unwrap().kind else { panic!("not text") };
    let fallback = vectorcraft_text::layout(db, t).bounds;
    let font = FileFont { family: t.runs[0].style.font_family.clone(), style: t.runs[0].style.font_style.clone(), key };
    t.file_fonts = Some(Box::new(FileFonts::new(vec![font], &t.plain_text())));
    assert!(db.bind_file_fonts(t, |key| images.get(key)));
    let carried = vectorcraft_text::layout(db, t).bounds;
    t.cached_bounds = Some(carried);
    assert!(fallback.inflate(6.0, 6.0).intersect(carried).area() < carried.area() / 2.0, "{fallback:?} vs {carried:?}");

    let (doc, notes, read) = crate::layered_ai(&private, page, vec![], false, false, 1.0).unwrap();

    assert!(read, "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("the page's type has no text object")), "{notes:?}");
    assert!(!notes.iter().any(|n| n.contains("the type on the layers differs")), "{notes:?}");
    assert_eq!(file_glyphs(texts(&doc)[0]), (2, 2));
    assert_eq!(doc.images.values().filter(|b| b.mime == FILE_FONT_MIME).count(), 1);
}

#[test]
fn a_font_bound_to_type_pruned_by_the_comparison_is_dropped() {
    let postscript = "PageOnlyUnseen-Bold";
    let mut page = page(postscript, "Hi");
    // Hidden page type supplies the font without drawing anything at the slot.
    std::sync::Arc::make_mut(&mut page.layers[0]).visible = false;
    let (doc, notes, read) = crate::layered_ai(&editing_copy(postscript), page, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert!(texts(&doc).is_empty(), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("doesn't draw")), "{notes:?}");
    assert!(doc.images.values().all(|b| b.mime != FILE_FONT_MIME), "the pruned text's font should be dropped");
}

#[test]
fn type_in_a_font_the_pdf_part_does_not_carry_keeps_the_fallback() {
    let page = page("OtherSans-Regular", "Hi");
    let (doc, notes, read) = crate::layered_ai(&editing_copy("PageOnlySans-Bold"), page, vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    assert!(t.file_fonts.is_none(), "{:?}", t.file_fonts);
    assert_eq!(file_glyphs(t).0, 0);
    assert!(doc.images.values().all(|b| b.mime != FILE_FONT_MIME), "no font the type doesn't use is kept");
}

/// Area type in a symbol's art is fitted in the font the PDF part carries: a frame tall enough for
/// that font's line, and too short for the fallback's, keeps its height and first baseline.
#[test]
fn area_type_in_a_symbol_is_fitted_in_the_font_the_pdf_part_carries() {
    let postscript = "PageOnlySymbol-Bold";
    // The frame 10 20 60 35 of the symbol's space, its 14 pt line's baseline 0.8 em below its top.
    let corners = [(10.0, 20.0), (60.0, 20.0), (60.0, 35.0), (10.0, 35.0), (10.0, 20.0)];
    let path: String = corners.windows(2).map(|w| format!("{0} {1} {0} {1} {2} {3} {2} {3} ", w[0].0, w[0].1, w[1].0, w[1].1)).collect();
    let mut doc = text_document(&[("Hi\r", 0, (10.0, 31.2), (0.0, 0.0), 0.0)])
        .replace("(Helvetica)", &format!("({postscript})"))
        .replace("/2 << /2 [ 1 0 0 1 0 0 ] >>", &format!("/1 << /0 [ {path}] >> /2 << /0 1 >>"));
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let defs = symbol_def("Typed", &symbol_area_object(0, (10.0, 20.0, 60.0, 35.0)), 5);
    // The instance puts the frame round the page's type.
    let art = layer("Art", true, "/SymbolInstance :\n(Typed) /SymbolRef ,\n1 0 0 -1 45 93 /RTransformMatrix\n;\n9 () XW\n");
    let file = private(&native_with_text(&format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{art}"), &doc));
    let (doc, notes, read) = crate::layered_ai(&file, page(postscript, "Hi"), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let mut found = vec![];
    vectorcraft_doc::swatches::walk_with_masks(&doc.symbols[0].art, &mut |n| {
        if let NodeKind::Text(t) = &n.kind {
            found.push((**t).clone());
        }
    });
    let [t] = &found[..] else { panic!("one text object: {found:?} {notes:?}") };
    assert_eq!(file_glyphs(t), (2, 2), "{notes:?}");
    let vectorcraft_doc::TextKind::Area { frame } = &t.kind else { panic!("area type: {:?}", t.kind) };
    let height = t.xf.transform_rect_bbox(frame.bounds().unwrap()).height();
    assert!((height - 15.0).abs() < 1e-6, "{height} {notes:?}");
    assert_eq!(t.area.first_baseline, vectorcraft_doc::FirstBaseline::default());
}

/// A page whose type is all drawn by symbol instances is compared as one whose layers' type is laid
/// out again: type in a font that isn't available doesn't keep the layers from being read.
#[test]
fn a_page_whose_type_is_all_in_symbols_is_compared_with_its_type_laid_out_again() {
    let text = "HiHiHi";
    // Solid blocks, which the fallback font's letters differ from over more than the comparison allows.
    let glyphs: Vec<FileGlyph> =
        "Hi".chars().map(|ch| FileGlyph { ch, outline: Rect::new(0.0, -200.0, 500.0, 1000.0).to_path(0.1), advance: 500.0 }).collect();
    let info = FileFontInfo {
        family: "Page Family".into(),
        style: "Page Style".into(),
        postscript: "PageBlocks-Regular".into(),
        ascent: 1000.0,
        descent: -200.0,
        fs_type: None,
    };
    let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &glyphs).unwrap());
    let key = blob.content_key();
    let mut pdf = Document::new(100.0, 100.0);
    pdf.images.insert(key.clone(), blob);
    let font = FileFont { family: "Page Family".into(), style: "Page Style".into(), key };
    let style = CharStyle { font_family: "Page Family".into(), font_style: "Page Style".into(), size: 30.0, ..Default::default() };
    let node = type_node(&mut pdf, Point::new(5.0, 50.0), text, style, Some(vec![font]));
    let on = pdf.layers[0].id;
    pdf.insert(Some(on), usize::MAX, node).unwrap();

    let mut doc = text_document(&[(&format!("{text}\r"), 0, (5.0, 12.0), (0.0, 0.0), 0.0)])
        .replace("(Helvetica)", "(NotCarried-Bold)")
        .replace("/1 14.0", "/1 30.0");
    while ascii85(doc.as_bytes()).len() % 60 == 1 {
        doc.push('\n');
    }
    let defs = symbol_def("Typed", &text_object(0), 5);
    // The instance puts the type at (5, 50).
    let art = layer("Art", true, "/SymbolInstance :\n(Typed) /SymbolRef ,\n1 0 0 -1 0 62 /RTransformMatrix\n;\n9 () XW\n");
    let file = private(&native_with_text(&format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n{art}"), &doc));
    let (doc, notes, read) = crate::layered_ai(&file, pdf, vec![], false, false, 1.0).unwrap();
    assert!(read, "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("the type on the layers differs")), "{notes:?}");
    assert!(matches!(doc.layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }));
}

/// The PDF part's copy of a font holds only the glyphs its pages draw: type with a character it
/// has no glyph for stays in the font that stands in.
#[test]
fn type_with_a_character_the_pdf_parts_copy_lacks_keeps_the_fallback() {
    let page = page("PageOnlySans-Bold", "H");
    let (doc, notes, read) = crate::layered_ai(&editing_copy("PageOnlySans-Bold"), page, vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    assert!(t.file_fonts.is_none(), "{:?}", t.file_fonts);
    assert!(doc.images.values().all(|b| b.mime != FILE_FONT_MIME), "no font the type doesn't use is kept");
}

#[test]
fn type_in_an_available_font_keeps_it_over_the_pdf_parts_copy() {
    let db = FontDb::global();
    let installed = db.face(&CharStyle::default().font_family, "Regular").expect("the bundled default face");
    let name = installed.postscript_name();
    let page = page(&name, "Hi");
    let (doc, notes, read) = crate::layered_ai(&editing_copy(&name), page, vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let [t] = texts(&doc)[..] else { panic!("one text object: {:?}", texts(&doc)) };
    assert!(t.file_fonts.is_none(), "{:?}", t.file_fonts);
    assert!(!PageFonts::wanted_by(&doc, [name.as_str()]), "the PDF part isn't imported for a font that is available");
}

#[test]
fn type_in_a_group_takes_the_font_and_type_with_its_own_file_font_keeps_it() {
    let page = page("PageOnlySans-Bold", "Hi");
    let (family, style, _) = crate::import::document_font("PageOnlySans-Bold", None, None);
    let missing = CharStyle { font_family: family, font_style: style, size: 14.0, ..Default::default() };
    let mut doc = Document::new(100.0, 100.0);
    let grouped = type_node(&mut doc, Point::new(10.0, 40.0), "Hi", missing.clone(), None);
    let own = FileFont { family: missing.font_family.clone(), style: missing.font_style.clone(), key: "own".into() };
    let keeps = type_node(&mut doc, Point::new(10.0, 80.0), "Hi", missing, Some(vec![own.clone()]));
    let group = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(grouped)]);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, group).unwrap();
    doc.insert(Some(layer), usize::MAX, keeps).unwrap();
    assert!(PageFonts::wanted_by(&doc, ["PageOnlySans-Bold"]), "the grouped type is in a font the PDF part carries");
    assert!(!PageFonts::wanted_by(&doc, ["OtherSans-Regular"]), "the PDF part carries no font the type is set in");

    PageFonts::of(&page).keep_in(&mut doc);

    let all = texts(&doc);
    assert_eq!(all.len(), 2);
    let grouped = all.iter().find(|t| t.file_fonts.as_ref().is_some_and(|f| f.fonts[0].key != "own")).expect("the grouped type takes the font");
    assert_eq!(file_glyphs(grouped), (2, 2));
    assert!(all.iter().any(|t| t.file_fonts.as_ref().is_some_and(|f| f.fonts == [own.clone()])), "type with its own file font keeps it");
    assert_eq!(doc.images.values().filter(|b| b.mime == FILE_FONT_MIME).count(), 1);
    assert!(!PageFonts::wanted_by(&doc, ["PageOnlySans-Bold"]), "no type is left in the fallback font");
}
