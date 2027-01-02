//! Composite fonts: each class of character set in its part's font.

use std::collections::BTreeSet;

use crate::*;
use craft_geom::PathData;
use vectorcraft_doc::{CharStyle, CompositeFont, TextKind, TextRun};

/// Base (Kanji) Source Sans 3; Roman in JetBrains Mono at half size, raised by a tenth of the size;
/// Numerals in Inter, scaled to 80% across; Kana scaled to 50% up from the center.
fn mixed(name: &str) -> CompositeFont {
    let mut f = CompositeFont::new(name, "Source Sans 3", "Regular");
    f.parts.roman.font = "JetBrains Mono".into();
    f.parts.roman.size = 50.0;
    f.parts.roman.baseline = 10.0;
    f.parts.numerals.font = "Inter".into();
    f.parts.numerals.h_scale = 80.0;
    f.parts.kana.v_scale = 50.0;
    f.parts.kana.scale_at_center = true;
    f
}

fn style(family: &str, size: f64) -> CharStyle {
    CharStyle { font_family: family.into(), size, ..CharStyle::default() }
}

fn face_id(db: &FontDb, family: &str) -> u32 {
    db.face(family, "Regular").unwrap().id()
}

/// Each run in a composite font splits where the class changes; a grapheme cluster stays with its
/// first character, runs in other fonts are kept, and each piece remembers its run.
#[test]
fn composite_runs_split_by_class() {
    let db = FontDb::with_font_dirs(vec![]);
    let font = mixed("Mixed");
    db.set_composite_font(&font);
    let _lent = db.lend_composite_fonts(std::slice::from_ref(&font));
    let mut t = TextObject::point(Point::ZERO, "Ae\u{301}12\u{304B}\u{3099}国", style("Mixed", 20.0));
    t.runs.insert(0, TextRun::new("x", style("Inter", 12.0)));
    let (split, from) = db.composite_split(&t).expect("split");
    let pieces: Vec<(&str, &str)> = split.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str())).collect();
    assert_eq!(
        pieces,
        [("x", "Inter"), ("Ae\u{301}", "JetBrains Mono"), ("12", "Inter"), ("\u{304B}\u{3099}", "Source Sans 3"), ("国", "Source Sans 3")]
    );
    assert_eq!(from, [0, 1, 1, 1, 1]);
    assert_eq!(split.plain_text(), t.plain_text());
    let font = db.composite_font("Mixed").expect("composite font");
    assert_eq!(db.composite_run_count_for_font(&font, "Ae\u{301}12か"), Some(3), "adjacent graphemes in one class share a composite run");
    let roman = &split.runs[1].style;
    assert_eq!((roman.size, roman.baseline_shift, roman.h_scale, roman.v_scale), (10.0, 2.0, 100.0, 100.0));
    let numerals = &split.runs[2].style;
    assert_eq!((numerals.size, numerals.h_scale), (20.0, 80.0));
    // Kana at half height, raised by half the em box's center so the center stays put.
    let kana = &split.runs[3].style;
    let centre = db.face("Source Sans 3", "Regular").unwrap().ideographic_centre();
    assert_eq!(kana.v_scale, 50.0);
    assert!((kana.baseline_shift - 20.0 * centre * 0.5).abs() < 1e-9, "{}", kana.baseline_shift);
    assert_eq!(split.runs[4].style.baseline_shift, 0.0);
    // Text in no composite font is not split.
    assert!(db.composite_split(&TextObject::point(Point::ZERO, "Ab", style("Inter", 12.0))).is_none());
}

/// A custom character set takes the characters it lists ahead of their class, the later of two
/// sets wins a character both list, and the set's part sizes, raises and scales them. The fonts
/// used for the text, how it is covered and the face of one character follow the sets too.
#[test]
fn custom_character_sets_take_their_characters_first() {
    use vectorcraft_doc::{CompositePart, CustomCharSet};
    let db = FontDb::with_font_dirs(vec![]);
    let mut f = mixed("Custom");
    let mut part = CompositePart::new("Inter", "Regular");
    part.size = 150.0;
    part.baseline = -10.0;
    part.h_scale = 90.0;
    let mut first = CustomCharSet::new("Letters", CompositePart::new("Source Sans 3", "Regular"));
    first.characters = "Bか".into();
    let mut second = CustomCharSet::new("B only", part);
    second.characters = "B".into();
    f.custom = vec![first, second];
    db.set_composite_font(&f);
    let t = TextObject::point(Point::ZERO, "ABか1", style("Custom", 20.0));
    let (split, from) = db.composite_split(&t).expect("split");
    let pieces: Vec<(&str, &str)> = split.runs.iter().map(|r| (r.text.as_str(), r.style.font_family.as_str())).collect();
    assert_eq!(pieces, [("A", "JetBrains Mono"), ("B", "Inter"), ("か", "Source Sans 3"), ("1", "Inter")]);
    assert_eq!(from, [0, 0, 0, 0]);
    let b = &split.runs[1].style;
    assert_eq!((b.size, b.baseline_shift, b.h_scale, b.v_scale), (30.0, -2.0, 90.0, 100.0));
    // か is in a set, so the Kana part's Scale at Center does not apply to it.
    let ka = &split.runs[2].style;
    assert_eq!((ka.v_scale, ka.baseline_shift), (100.0, 0.0));
    assert_eq!(db.composite_face("Custom", 'B').map(|(_, id)| id), Some(face_id(&db, "Inter")));
    let fonts = db.composite_fonts_for("Custom", "BA").unwrap();
    assert_eq!(fonts, [("Inter".to_string(), "Regular".to_string()), ("JetBrains Mono".to_string(), "Regular".to_string())]);
    let l = layout(&db, &t);
    let ids: Vec<u32> = l.glyphs.iter().map(|g| g.font_id).collect();
    assert_eq!(ids[1], face_id(&db, "Inter"));
    // A changed set is a changed definition: lending it lays the type out again.
    let mut changed = f.clone();
    changed.custom[1].characters = "A".into();
    let g0 = db.generation();
    let lent = db.lend_composite_fonts(&[changed]);
    assert_ne!(db.generation(), g0);
    let (split, _) = db.composite_split(&t).expect("split");
    assert_eq!(split.runs[0].style.font_family, "Inter");
    drop(lent);
}

/// Laid out, each character is drawn in its class's font, sized by its part, and the glyphs still
/// name the run of the text they belong to.
#[test]
fn composite_type_draws_each_class_in_its_font() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Mixed"));
    let mut t = TextObject::point(Point::ZERO, "x", style("Inter", 12.0));
    t.runs.push(TextRun::new("A1", style("Mixed", 20.0)));
    let l = layout(&db, &t);
    let fonts: Vec<(usize, u32)> = l.glyphs.iter().map(|g| (g.run, g.font_id)).collect();
    assert_eq!(fonts, [(0, face_id(&db, "Inter")), (1, face_id(&db, "JetBrains Mono")), (1, face_id(&db, "Inter"))]);
    // `A` is set as JetBrains Mono at 10 pt would set it.
    let alone = layout(&db, &TextObject::point(Point::ZERO, "A", style("JetBrains Mono", 10.0)));
    assert!((l.glyphs[1].advance - alone.glyphs[0].advance).abs() < 1e-9);
}

/// A file font and a composite font can share one text object without losing either face or the
/// original run indices when the composite run splits.
#[test]
fn file_fonts_and_composite_fonts_draw_together() {
    use vectorcraft_doc::{FileFont, FileFonts};

    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Mixed"));
    let info = FileFontInfo { family: "Carried Test".into(), style: "Regular".into(), ..Default::default() };
    let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
    let blob = vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap());
    let mut t = TextObject::point(Point::ZERO, "x", style("Carried Test", 12.0));
    t.runs.push(TextRun::new("A1", style("Mixed", 20.0)));
    t.runs.push(TextRun::new("x", style("Carried Test", 12.0)));
    t.file_fonts = Some(Box::new(FileFonts::new(
        vec![FileFont { family: "Carried Test".into(), style: "Regular".into(), key: "carried-test".into() }],
        &t.plain_text(),
    )));
    assert!(db.bind_file_fonts(&mut t, |key| (key == "carried-test").then_some(&blob)));
    let carried = db.file_faces(&t)[0].as_ref().unwrap().id();
    let l = layout(&db, &t);
    let fonts: Vec<(usize, u32)> = l.glyphs.iter().map(|g| (g.run, g.font_id)).collect();
    assert_eq!(fonts, [(0, carried), (1, face_id(&db, "JetBrains Mono")), (1, face_id(&db, "Inter")), (2, carried)]);
    assert_eq!(t.runs[0].style.font_family, "Carried Test", "layout does not rename the source runs");
    // Editing the text drops the file faces, but not the composite font's class-specific faces.
    t.runs[0].text.push('x');
    let edited = layout(&db, &t);
    assert!(edited.glyphs.iter().all(|g| !db.is_file_font(g.font_id)));
    let composite: Vec<u32> = edited.glyphs.iter().filter(|g| g.run == 1).map(|g| g.font_id).collect();
    assert_eq!(composite, [face_id(&db, "JetBrains Mono"), face_id(&db, "Inter")]);
}

/// A ruby reading over type in a composite font is set in the parts its own characters fall in.
#[test]
fn ruby_over_composite_type_is_set_in_its_own_parts() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Ruby Parts"));
    let mut t = TextObject::point(Point::ZERO, "\u{56FD}", style("Ruby Parts", 20.0));
    t.ruby = vec![vectorcraft_doc::text::RubySpan::new(0, 3, "A")];
    let l = layout(&db, &t);
    let fonts: Vec<u32> = l.ruby.iter().map(|g| g.font_id).collect();
    assert_eq!(fonts, [face_id(&db, "JetBrains Mono")]);
    assert_eq!(l.ruby[0].run, 0);
    // Over a Roman base (a 50% part), the reading is half the 20 pt type, scaled once by its part:
    // 5 pt, not the base's 10 pt halved twice.
    let mut t = TextObject::point(Point::ZERO, "A", style("Ruby Parts", 20.0));
    t.ruby = vec![vectorcraft_doc::text::RubySpan::new(0, 1, "a")];
    let l = layout(&db, &t);
    let alone = layout(&db, &TextObject::point(Point::ZERO, "a", style("JetBrains Mono", 5.0)));
    assert_eq!(l.ruby.len(), 1);
    // The width each glyph is drawn at, in text space.
    let width = |g: &crate::PositionedGlyph| {
        use kurbo::Shape;
        g.outline.bounding_box().width()
    };
    let (reading, expected) = (width(&l.ruby[0]), width(&alone.glyphs[0]));
    assert!(expected > 0.0 && (reading - expected).abs() < 1e-6, "{reading} vs {expected}");
    // It sits above the base as drawn (10 pt), not above the 20 pt the text sets it in.
    let rise = l.glyphs[0].origin.y - l.ruby[0].origin.y;
    assert!(rise > 8.0 && rise < 15.0, "the reading is {rise} pt above the base's baseline");
}

/// Lent composite fonts are available while a guard lends them, in place of a font of the same name
/// the database holds, which the database keeps. A font named like an installed family is lent, in
/// place of the installed one, and of two fonts of one name the first is.
#[test]
fn lent_composite_fonts_last_as_long_as_a_guard() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Held"));
    let mut held = mixed("Held");
    held.parts.roman.size = 75.0;
    db.add_font(crate::test_fonts::named_copy(true, ("CF Installed", "Regular", "1.0", "CFInstalled")).unwrap());
    assert!(db.has_installed_family("CF Installed"));
    let (installed, part) = (advance(&db, "CF Installed", 20.0), advance(&db, "JetBrains Mono", 10.0));
    assert!((installed - part).abs() > 1e-6, "the installed font draws otherwise");
    let fonts = [mixed("Lent"), held, mixed("CF Installed")];
    let first = db.lend_composite_fonts(&fonts);
    assert!(db.composite_font("lent").is_some());
    assert_eq!(db.composite_font("Held").unwrap().parts.roman.size, 75.0);
    assert!((advance(&db, "CF Installed", 20.0) - part).abs() < 1e-9, "the lent font, not the installed one");
    assert_eq!(db.composite_font_names(), ["Held"], "the database's own fonts stay");
    let second = db.lend_composite_fonts(&fonts);
    drop(first);
    assert!(db.composite_font("Lent").is_some());
    assert_eq!(db.composite_font("Held").unwrap().parts.roman.size, 75.0);
    drop(second);
    assert!((advance(&db, "CF Installed", 20.0) - installed).abs() < 1e-9);
    assert!(db.composite_font("Lent").is_none());
    assert_eq!(db.composite_font("Held").unwrap().parts.roman.size, 50.0);
    // A font set in the database while one of that name is lent doesn't change the one in use, and
    // is used once the guard drops.
    let lent = db.lend_composite_fonts(&fonts[..1]);
    let mut replaced = mixed("Lent");
    replaced.parts.roman.size = 60.0;
    db.set_composite_font(&replaced);
    assert_eq!(db.composite_font("Lent").unwrap().parts.roman.size, 50.0);
    drop(lent);
    assert_eq!(db.composite_font("Lent").unwrap().parts.roman.size, 60.0);
    let mut other = mixed("LENT");
    other.parts.roman.size = 70.0;
    let lent = db.lend_composite_fonts(&[mixed("Lent"), other]);
    assert_eq!(db.composite_font("lent").unwrap().parts.roman.size, 50.0);
    drop(lent);
}

/// Work handed to a thread with a deep stack uses the composite fonts lent where it was handed
/// over, the latest loan of a database last, and the caller's loans stay as they are.
#[test]
fn a_deep_stack_thread_has_the_callers_loans() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("CF Front"));
    let (outer, mut inner) = (mixed("CF Deep"), mixed("CF Deep"));
    inner.parts.roman.size = 75.0;
    let seen = || (db.composite_font("CF Deep").map(|f| f.parts.roman.size), db.composite_font("CF Front").is_some(), db.generation());
    let unlent = seen();
    assert_eq!((unlent.0, unlent.1), (None, true));
    assert_eq!(with_deep_stack(seen), unlent);
    let first = db.lend_composite_fonts(std::slice::from_ref(&outer));
    let second = db.lend_composite_fonts(std::slice::from_ref(&inner));
    let lent = seen();
    assert_eq!((lent.0, lent.1), (Some(75.0), false));
    assert_eq!(with_deep_stack(seen), lent);
    assert_eq!(seen(), lent, "the caller's loans stay");
    drop(second);
    assert_eq!(with_deep_stack(|| seen().0), Some(50.0));
    let none = db.lend_document_composite_fonts(&[]);
    assert_eq!(with_deep_stack(|| (seen().0, seen().1)), (None, false), "a loan of no fonts too");
    drop(none);
    drop(first);
    assert_eq!(seen(), unlent);
}

/// A composite font named like the font a part set in a composite font falls back to is looked up
/// once: a file whose definitions name each other, or themselves, still lays out.
#[test]
fn a_composite_font_named_like_the_fallback_font_does_not_lead_back_to_itself() {
    let db = FontDb::with_font_dirs(vec![]);
    let plain = db.face(FALLBACK_FAMILY, "Regular").unwrap().id();
    let own = CompositeFont::new(FALLBACK_FAMILY, FALLBACK_FAMILY, "Regular");
    let to_it = CompositeFont::new("CF To Fallback", FALLBACK_FAMILY, "Regular");
    let _lent = db.lend_composite_fonts(&[own, to_it]);
    for family in [FALLBACK_FAMILY, "CF To Fallback"] {
        assert_eq!(db.face(family, "Regular").map(|f| f.id()), Some(plain), "{family}");
        assert_eq!(db.resolve(family, "Regular").map(|(f, _)| f.id()), Some(plain), "{family}");
        assert_eq!(db.similar_families(family, &[family.to_string()]), [family], "{family}");
        assert!(advance(&db, family, 20.0) > 0.0, "{family}");
    }
}

/// A composite font `name` whose Roman part is set at `size` percent.
fn roman_at(name: &str, size: f64) -> CompositeFont {
    let mut f = mixed(name);
    f.parts.roman.size = size;
    f
}

/// The advance of `A` set at `size` points in `family`.
fn advance(db: &FontDb, family: &str, size: f64) -> f64 {
    layout(db, &TextObject::point(Point::ZERO, "A", style(family, size))).glyphs[0].advance
}

/// Two documents that define one name differently each lay out in their own definition, also when
/// one's guard lends inside the other's (a document placed in another): the inner definition is
/// used until its guard drops, then the outer one again, also after a panic inside the inner one.
/// The generation tells the layouts apart, and lending changes nothing the database holds.
#[test]
fn nested_loans_of_one_name_use_each_documents_definition() {
    let db = FontDb::with_font_dirs(vec![]);
    let (a, b) = (roman_at("CF Shared", 50.0), roman_at("CF Shared", 75.0));
    db.set_composite_font(&a);
    let (half, three_quarters) = (advance(&db, "JetBrains Mono", 10.0), advance(&db, "JetBrains Mono", 15.0));
    // Looking a name up among the installed families catalogs them the first time.
    assert!(!db.has_installed_family("CF Shared"));
    let plain = db.generation();
    let outer = db.lend_composite_fonts(std::slice::from_ref(&a));
    assert_eq!(db.generation(), plain, "the database's own definition");
    assert!((advance(&db, "CF Shared", 20.0) - half).abs() < 1e-9);
    {
        let _inner = db.lend_composite_fonts(std::slice::from_ref(&b));
        assert_eq!(db.composite_font("cf shared").unwrap().parts.roman.size, 75.0);
        assert!((advance(&db, "CF Shared", 20.0) - three_quarters).abs() < 1e-9);
        assert_ne!(db.generation(), plain, "another definition lays out under another generation");
        let elsewhere =
            std::thread::scope(|s| s.spawn(|| (db.generation(), db.composite_font("CF Shared").unwrap().parts.roman.size)).join().unwrap());
        assert_eq!(elsewhere, (plain, 50.0), "other threads keep the database's");
    }
    assert!((advance(&db, "CF Shared", 20.0) - half).abs() < 1e-9);
    assert_eq!(db.generation(), plain);
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _inner = db.lend_composite_fonts(std::slice::from_ref(&b));
        panic!("a render that fails");
    }));
    assert!(caught.is_err());
    assert_eq!(db.composite_font("CF Shared").unwrap().parts.roman.size, 50.0);
    drop(outer);
    let next = db.lend_composite_fonts(std::slice::from_ref(&b));
    assert_eq!(db.composite_font("CF Shared").unwrap().parts.roman.size, 75.0);
    drop(next);
    assert_eq!(db.composite_font("CF Shared").unwrap().parts.roman.size, 50.0);
    assert_eq!(db.generation(), plain);
}

/// While one document's composite fonts are lent, a name only another document defines (the one
/// the database holds, or one an outer guard lends) is no composite font: type set in it lays out
/// as in a missing font, also after it was laid out in that definition with nothing lent.
#[test]
fn a_lent_document_does_not_use_another_documents_composite_font() {
    let db = FontDb::with_font_dirs(vec![]);
    let (a, b) = (roman_at("CF Only A", 50.0), roman_at("CF Only B", 50.0));
    // The session registered B's font, and A's (the same definition) as well.
    db.set_composite_font(&a);
    db.set_composite_font(&b);
    let half = advance(&db, "JetBrains Mono", 10.0);
    assert!((advance(&db, "CF Only B", 20.0) - half).abs() < 1e-9);
    let missing = advance(&db, "CF Nowhere", 20.0);
    assert!((missing - half).abs() > 1e-6, "the missing font draws otherwise");
    // Looking a name up among the installed families catalogs them the first time.
    assert!(!db.has_installed_family("CF Only A"));
    let plain = db.generation();
    {
        let _a = db.lend_composite_fonts(std::slice::from_ref(&a));
        assert!(db.composite_font("CF Only A").is_some());
        assert!(db.composite_font("cf only b").is_none());
        assert!(db.composite_fonts_for("CF Only B", "A").is_none());
        assert_ne!(db.generation(), plain, "type laid out with B's font is not reused");
        assert!((advance(&db, "CF Only B", 20.0) - missing).abs() < 1e-9);
        assert!((advance(&db, "CF Only A", 20.0) - half).abs() < 1e-9);
        // A document placed in A that defines B's font sees only its own.
        let _b = db.lend_composite_fonts(std::slice::from_ref(&b));
        assert!(db.composite_font("CF Only A").is_none());
        assert!((advance(&db, "CF Only B", 20.0) - half).abs() < 1e-9);
    }
    assert_eq!(db.generation(), plain);
    assert!((advance(&db, "CF Only B", 20.0) - half).abs() < 1e-9);
}

/// A document that defines no composite font, drawn or lent as a document, uses none of the
/// database's. A temporary document that defines none, drawn inside another document's guard,
/// keeps that guard's fonts; with no guard at all, the database's stay in use.
#[test]
fn a_document_without_composite_fonts_uses_none_and_a_preview_is_unchanged() {
    let db = FontDb::with_font_dirs(vec![]);
    let (a, b) = (roman_at("CF Held A", 50.0), roman_at("CF Held B", 50.0));
    db.set_composite_font(&b);
    let half = advance(&db, "JetBrains Mono", 10.0);
    let missing = advance(&db, "CF Nowhere Else", 20.0);
    let plain = db.generation();
    for lend in [FontDb::lend_composite_fonts, FontDb::lend_document_composite_fonts] {
        let _none = lend(&db, &[]);
        assert!(db.composite_font("CF Held B").is_none());
        assert_ne!(db.generation(), plain);
        assert!((advance(&db, "CF Held B", 20.0) - missing).abs() < 1e-9);
    }
    {
        let _a = db.lend_composite_fonts(std::slice::from_ref(&a));
        // A temporary document drawn inside it lends nothing and keeps A's fonts.
        let _preview = db.lend_composite_fonts(&[]);
        assert!(db.composite_font("CF Held A").is_some());
        assert!(db.composite_font("CF Held B").is_none());
        // A document placed in it that defines none uses none of A's.
        let _placed = db.lend_document_composite_fonts(&[]);
        assert!(db.composite_font("CF Held A").is_none());
    }
    assert_eq!(db.generation(), plain);
    assert!(db.composite_font("CF Held B").is_some());
    assert!((advance(&db, "CF Held B", 20.0) - half).abs() < 1e-9);
}

/// Two threads that lend different definitions of one name at once each lay out in their own.
#[test]
fn threads_lending_one_name_at_once_use_their_own_definitions() {
    let db = FontDb::with_font_dirs(vec![]);
    let (half, three_quarters) = (advance(&db, "JetBrains Mono", 10.0), advance(&db, "JetBrains Mono", 15.0));
    let (both_lent, both_read) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
    let lend = |size: f64| {
        let _lent = db.lend_composite_fonts(&[roman_at("CF Threads", size)]);
        both_lent.wait();
        let read = (advance(&db, "CF Threads", 20.0), db.generation());
        both_read.wait();
        read
    };
    let ((a, ga), (b, gb)) = std::thread::scope(|s| {
        let a = s.spawn(|| lend(50.0));
        let b = s.spawn(|| lend(75.0));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!((a - half).abs() < 1e-9, "{a} vs {half}");
    assert!((b - three_quarters).abs() < 1e-9, "{b} vs {three_quarters}");
    assert_ne!(ga, gb);
    assert!(db.composite_font("CF Threads").is_none());
}

/// The fonts a composite font sets text in are those of the parts its characters fall in, and
/// coverage is checked against each character's part.
#[test]
fn composite_fonts_for_text_follow_each_characters_part() {
    let db = FontDb::with_font_dirs(vec![]);
    let mut f = mixed("Parts");
    f.parts.kana.font = "No Such Kana Font".into();
    db.set_composite_font(&f);
    let fonts = |text: &str| db.composite_fonts_for("parts", text).unwrap();
    let pair = |family: &str| (family.to_string(), "Regular".to_string());
    assert_eq!(fonts("A1"), [pair("JetBrains Mono"), pair("Inter")]);
    assert_eq!(fonts(""), [pair("Source Sans 3")]);
    assert_eq!(fonts("\n"), [], "a line break alone draws no glyph");
    assert_eq!(fonts("\nA\t"), [pair("JetBrains Mono")]);
    assert!(db.composite_fonts_for("Inter", "A").is_none());
    let exact = db.composite_coverage("Parts", &["A1"]).unwrap();
    assert_eq!((exact.status, exact.lacking.len()), (FontMatch::Exact, 0));
    let missing = db.composite_coverage("Parts", &["A\u{304B}"]).unwrap();
    assert_eq!(missing.status, FontMatch::Missing);
    assert_eq!(missing.face.map(|f| f.family.clone()).as_deref(), Some(FALLBACK_FAMILY));
    // Each run is split on its own: a combining mark that starts a run is a Roman character.
    f.parts.kana.font = "Source Sans 3".into();
    f.parts.roman.font = "No Such Roman Font".into();
    db.set_composite_font(&f);
    assert_eq!(db.composite_coverage("Parts", &["\u{304B}\u{301}"]).unwrap().status, FontMatch::Exact);
    assert_eq!(db.composite_coverage("Parts", &["\u{304B}", "\u{301}"]).unwrap().status, FontMatch::Missing);
    assert_eq!(db.stored_family("parts", "Regular").as_deref(), Some("Parts"));
    assert_eq!(db.stored_family("No Such Kana Font", "Regular"), None);
}

/// Coverage in a case setting is checked on the characters drawn: the capitals in All Caps, and in
/// place of the lowercase letters in Small Caps.
#[test]
fn composite_cased_coverage_checks_the_characters_drawn() {
    let db = FontDb::with_font_dirs(vec![]);
    let outline = kurbo::Rect::new(50.0, 0.0, 450.0, 700.0).to_path(0.1);
    let glyphs = ['H', 'a', 'á'].map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 500.0 });
    let info = FileFontInfo { family: "Cased Roman Test".into(), style: "Regular".into(), ..Default::default() };
    assert_eq!(db.add_font(build_file_font(&info, &glyphs).unwrap()), 1);
    let mut f = mixed("Cased");
    f.parts.roman.font = "Cased Roman Test".into();
    db.set_composite_font(&f);
    let lacking = |st: &CharStyle| db.composite_cased_coverage("Cased", &["hHa"], st).unwrap().lacking;
    let plain = CharStyle::default();
    assert_eq!(lacking(&plain), ['h']);
    assert_eq!(lacking(&CharStyle { all_caps: true, ..plain.clone() }), ['A']);
    assert_eq!(lacking(&CharStyle { small_caps: Some(70.0), ..plain.clone() }), ['A']);
    // The part's font has á and no glyph for its accent alone.
    assert_eq!(db.composite_cased_coverage("Cased", &["a\u{301}"], &plain).unwrap().lacking, Vec::<char>::new());
    assert_eq!(db.composite_coverage("Cased", &["a\u{301}H\u{301}"]).unwrap().lacking, ['\u{301}']);
}

/// A composite font resolves to its base font as an exact match, lists first in the font menus,
/// and is gone from them once removed.
#[test]
fn composite_fonts_resolve_to_their_base_and_list_first() {
    let db = FontDb::with_font_dirs(vec![]);
    let generation = db.generation();
    db.set_composite_font(&mixed("Zeta Mixed"));
    assert_ne!(db.generation(), generation);
    let (face, how) = db.resolve("zeta mixed", "Regular").unwrap();
    assert_eq!((face.family.as_str(), how), ("Source Sans 3", FontMatch::Exact));
    assert!(db.has_family("Zeta Mixed"));
    assert_eq!(db.menu_family_list().first().map(String::as_str), Some("Zeta Mixed"));
    // While a guard lends other fonts, the menus list those instead, and an empty loan lists none.
    let starts = |names: &[&str]| {
        let menu = db.menu_family_list();
        assert_eq!(menu[..names.len()], *names);
        assert!(!menu[names.len()..].iter().any(|f| f.ends_with(" Mixed")), "{menu:?}");
    };
    {
        let _lent = db.lend_document_composite_fonts(&[mixed("Omega Mixed"), mixed("Alpha Mixed")]);
        starts(&["Alpha Mixed", "Omega Mixed"]);
        let _none = db.lend_document_composite_fonts(&[]);
        starts(&[]);
    }
    starts(&["Zeta Mixed"]);
    // Registering the same definition again changes nothing.
    let generation = db.generation();
    db.set_composite_font(&mixed("Zeta Mixed"));
    assert_eq!(db.generation(), generation);
    // A base naming a composite font falls back rather than looping.
    let mut odd = mixed("Odd");
    odd.parts.kanji.font = "Zeta Mixed".into();
    db.set_composite_font(&odd);
    assert_eq!(db.face("Odd", "Regular").unwrap().family, FALLBACK_FAMILY);
    assert!(db.remove_composite_font("ZETA MIXED"));
    assert!(!db.remove_composite_font("Zeta Mixed"));
    assert!(!db.menu_family_list().iter().any(|f| f == "Zeta Mixed"));
    assert!(!db.has_family("Zeta Mixed"));
}

/// The families that `t` draws each run in, in name order.
fn drawn_families(db: &FontDb, t: &TextObject) -> Vec<Vec<String>> {
    let fonts = db.drawn_fonts(t, &layout(db, t));
    fonts.into_iter().map(|run| run.into_iter().map(|(family, _)| family).collect()).collect()
}

#[test]
fn inline_graphic_counts_only_its_reading_fonts() {
    let db = FontDb::with_font_dirs(vec![]);
    let mut font = mixed("Inline Reading");
    font.parts.roman.font = "Missing Inline Reading Part".into();
    db.set_composite_font(&font);
    let mut t = TextObject::point(Point::ZERO, "漢", style("Source Sans 3", 20.0));
    let art = vectorcraft_doc::InlineArt { bounds: Some(Rect::new(0.0, 0.0, 20.0, 10.0)), ..vectorcraft_doc::InlineArt::new("Mark") };
    t.runs.push(TextRun::inline(art, style(&font.name, 20.0)));
    assert!(drawn_families(&db, &t)[1].is_empty());

    t.ruby.push(vectorcraft_doc::RubySpan::new(3, 6, "ab"));
    let lay = layout(&db, &t);
    assert_eq!(lay.ruby_readings.first().map(|r| r.run), Some(1));
    let expected = BTreeSet::from([(font.parts.roman.font, "Regular".into())]);
    assert_eq!(db.drawn_fonts(&t, &lay)[1], expected);
    assert_eq!(db.composite_ruby_fonts(&t), expected);

    let mut written = WrittenType::default();
    written.note_outlined(&db, &t, &lay, &|st| st.font_family == font.name, &|_| false);
    assert_eq!(written.outlined_fonts, expected);

    let omitted = crate::layout::with_ruby_work_limit(0, || layout(&db, &t));
    assert!(omitted.ruby_omitted && !omitted.overflow);
    assert!(omitted.ruby_readings.is_empty());
    assert_eq!(crate::layout::with_ruby_work_limit(0, || db.composite_ruby_fonts(&t)), expected);
    assert!(db.drawn_fonts(&t, &omitted)[1].is_empty());
}

/// Laid out type in a composite font counts only the parts of the characters it draws: those past
/// the frame don't count, and the readings and list markers do.
#[test]
fn drawn_fonts_are_those_of_the_characters_ruby_and_markers_with_glyphs() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Drawn"));
    let mut t = TextObject::point(Point::ZERO, "漢字12", style("Drawn", 20.0));
    assert_eq!(drawn_families(&db, &t), [["Inter", "Source Sans 3"]]);
    let frame = Rect::new(0.0, 0.0, 24.0, 30.0);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&frame.to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    let lay = layout(&db, &t);
    assert!(!lay.glyphs.is_empty() && lay.glyphs.iter().all(|g| g.byte < 6), "CONTROL: the numerals don't fit");
    assert_eq!(drawn_families(&db, &t), [["Source Sans 3"]]);

    // A run in a font of its own that doesn't fit draws nothing.
    t.runs.push(TextRun::new("A", style("Inter", 20.0)));
    assert_eq!(drawn_families(&db, &t), [vec!["Source Sans 3".to_string()], vec![]]);

    let mut ruby = TextObject::point(Point::ZERO, "漢字", style("Drawn", 20.0));
    ruby.runs.push(TextRun::new("1", style("Drawn", 20.0)));
    ruby.ruby = vec![vectorcraft_doc::RubySpan::new(0, 3, "ab")];
    assert!(db.has_composite_ruby(&ruby));
    assert_eq!(drawn_families(&db, &ruby), [vec!["JetBrains Mono", "Source Sans 3"], vec!["Inter"]]);
    let readings: Vec<String> = db.composite_ruby_fonts(&ruby).into_iter().map(|(family, _)| family).collect();
    assert_eq!(readings, ["JetBrains Mono"]);
    ruby.runs[0].style.font_family = "Inter".into();
    assert!(db.composite_ruby_fonts(&ruby).is_empty(), "a reading over type in a plain font uses that font");

    let mut listed = TextObject::point(Point::ZERO, "漢", style("Drawn", 20.0));
    listed.para.list = Some(vectorcraft_doc::text::ParaList::numbered(vectorcraft_doc::text::NumberStyle::Arabic));
    let lay = layout(&db, &listed);
    let marker = lay.glyphs[lay.markers.first().expect("a list marker").glyphs.start].font_id;
    assert_eq!(marker, face_id(&db, "Source Sans 3"), "CONTROL: the marker takes the part of the first character");
    assert_eq!(drawn_families(&db, &listed), [["Source Sans 3"]]);
}

/// The hyphen of a line that breaks at a soft hyphen counts with the letters before it, not with the
/// numerals after it that don't fit the frame.
#[test]
fn drawn_fonts_leave_out_the_character_after_a_line_end_hyphen() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Hyphened"));
    // The class of the soft hyphen itself is that of the Kanji part, which is also in the first line.
    let mut t = TextObject::point(Point::ZERO, "漢ab\u{AD}123456", style("Hyphened", 20.0));
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 60.0, 30.0).to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    let lay = layout(&db, &t);
    let numerals = "漢ab\u{AD}".len();
    assert!(lay.glyphs.iter().any(|g| g.len == 0 && g.byte == numerals), "CONTROL: the line ends in a hyphen");
    assert!(lay.glyphs.iter().all(|g| g.len == 0 || g.byte < numerals), "CONTROL: the numerals don't fit");
    assert_eq!(drawn_families(&db, &t), [["JetBrains Mono", "Source Sans 3"]]);
}

/// Line breaks draw no glyph, so the part they fall in doesn't count, and they keep the characters
/// around them apart.
#[test]
fn drawn_fonts_leave_out_line_breaks() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Breaks"));
    let t = TextObject::point(Point::ZERO, "漢\n字", style("Breaks", 20.0));
    assert_eq!(drawn_families(&db, &t), [["Source Sans 3"]]);
    let whole = db.composite_fonts_for("Breaks", "漢\n字").unwrap();
    assert_eq!(whole, [("Source Sans 3".to_string(), "Regular".to_string())]);

    let accent = TextObject::point(Point::ZERO, "漢\n\u{301}", style("Breaks", 20.0));
    assert!(layout(&db, &accent).glyphs.iter().any(|g| g.byte == 4), "CONTROL: the accent has a glyph");
    assert_eq!(drawn_families(&db, &accent), [["JetBrains Mono", "Source Sans 3"]]);
}

/// A list marker and a tab leader draw glyphs at a tab, so the part that the tab falls in counts for
/// them, in outlined and in live type. A tab without either still counts for nothing.
#[test]
fn fonts_of_markers_and_tab_leaders_count_in_type_of_tabs_alone() {
    use vectorcraft_doc::text::{NumberStyle, ParaList, TabAlign, TabStop};

    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Tabs"));
    let plain = TextObject::point(Point::ZERO, "\t", style("Tabs", 20.0));
    let mut listed = plain.clone();
    listed.para.list = Some(ParaList::numbered(NumberStyle::Arabic));
    let mut led = plain.clone();
    led.para.tabs = vec![TabStop { position: 100.0, align: TabAlign::Left, leader: ".".into(), align_on: '.' }];

    let lay = layout(&db, &listed);
    let marker = lay.glyphs[lay.markers.first().expect("a list marker").glyphs.start].font_id;
    assert_eq!(marker, face_id(&db, "JetBrains Mono"), "CONTROL: the marker takes the part of the tab");
    let lay = layout(&db, &led);
    let tab = lay.glyphs.first().expect("the tab");
    assert!(!tab.outline.elements().is_empty(), "CONTROL: the leader is drawn");
    assert_eq!(tab.font_id, face_id(&db, "JetBrains Mono"), "CONTROL: the leader takes the part of the tab");

    let roman = BTreeSet::from([("JetBrains Mono".to_string(), "Regular".to_string())]);
    for (what, t, expected) in [("plain", &plain, BTreeSet::new()), ("listed", &listed, roman.clone()), ("led", &led, roman)] {
        assert_eq!(db.drawn_fonts(t, &layout(&db, t)), std::slice::from_ref(&expected), "{what}");
        let mut written = WrittenType::default();
        written.note_live(&db, t, &|_| false);
        assert_eq!(written.live_fonts, expected, "{what}");
        let mut carried = WrittenType::default();
        carried.note_live(&db, t, &|_| true);
        assert_eq!(carried.live_fonts, BTreeSet::new(), "{what}: the document carries the font");
    }
}

/// Type of a placed file counts the parts of that file's composite font, also when the document has
/// another of the same name.
#[test]
fn drawn_fonts_of_placed_type_are_those_of_its_file() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Placed"));
    let mut t = TextObject::point(Point::ZERO, "漢", style("Placed", 20.0));
    t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 3, "a")];
    assert_eq!(drawn_families(&db, &t), [["JetBrains Mono", "Source Sans 3"]]);
    let mut own = mixed("Placed");
    own.parts.kanji.font = "Inter".into();
    own.parts.roman.font = "Source Serif 4".into();
    t.placed_composite_fonts = Some(vectorcraft_doc::Shared::new(vec![own]));
    assert_eq!(drawn_families(&db, &t), [["Inter", "Source Serif 4"]]);
    let expected = BTreeSet::from([("Source Serif 4".to_string(), "Regular".to_string())]);
    assert_eq!(db.composite_ruby_fonts(&t), expected);

    // Type on a path draws no readings.
    let line = kurbo::Line::new((0.0, 0.0), (200.0, 0.0)).to_path(0.1);
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    assert!(db.composite_ruby_fonts(&t).is_empty());
    assert_eq!(drawn_families(&db, &t), [["Inter"]]);
}

/// A reading over a base on two lines is split between them, and each piece is set in the font of its
/// own line's base text.
#[test]
fn drawn_fonts_split_a_reading_between_the_lines_of_its_base() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_composite_font(&mixed("Split"));
    let mut t = TextObject::point(Point::ZERO, "漢", style("Split", 20.0));
    t.runs.push(TextRun::new("字", style("Source Sans 3", 20.0)));
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 24.0, 200.0).to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 6, "a1")];
    let lay = layout(&db, &t);
    let parts: Vec<(usize, &str)> = lay.ruby_readings.iter().map(|r| (r.run, r.text.as_str())).collect();
    assert_eq!(parts, [(0, "a"), (1, "1")]);
    assert_eq!(drawn_families(&db, &t), [vec!["JetBrains Mono", "Source Sans 3"], vec!["Source Sans 3"]]);
    let readings = |t: &TextObject| -> Vec<String> { db.composite_ruby_fonts(t).into_iter().map(|(family, _)| family).collect() };
    assert_eq!(readings(&t), ["JetBrains Mono"]);
    // Text after the base that doesn't fit leaves the parts of a reading that does as they are.
    let mut longer = t.clone();
    longer.runs.push(TextRun::new("漢".repeat(20), style("Source Sans 3", 20.0)));
    assert!(layout(&db, &longer).overflow, "CONTROL: the text after the base doesn't fit");
    assert_eq!(readings(&longer), ["JetBrains Mono"]);
    // The composite font on the second line sets only the numeral.
    t.runs[0].style.font_family = "Source Sans 3".into();
    t.runs[1].style.font_family = "Split".into();
    assert_eq!(readings(&t), ["Inter"]);
    // The line of the base doesn't fit: the whole reading counts in the font of its first base character.
    t.ruby[0].start = 3;
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 24.0, 30.0).to_path(0.1)) };
    let lay = layout(&db, &t);
    assert!(lay.overflow && lay.ruby_readings.is_empty(), "CONTROL: only the first line fits");
    assert_eq!(readings(&t), ["Inter", "JetBrains Mono"]);
}
