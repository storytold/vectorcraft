//! Letters typed with combining marks (`e` and U+0301) in fonts that have the composed letter (`é`)
//! and no glyph for the mark.

use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::{CharStyle, Justify, TextRun};

use super::{area, point, style};
use crate::test_fonts::remapped_source_sans;
use crate::*;

const FAMILY: &str = "Composed Accents Test";

/// A font database with a font that draws each character of `mapping` as a Source Sans 3 letter and
/// has no others, and that font's face.
fn db_with(mapping: &[(char, char)]) -> (FontDb, Arc<FontFace>) {
    let db = FontDb::with_font_dirs(vec![]);
    let font = remapped_source_sans(FAMILY, "ComposedAccentsTest-Regular", mapping).expect("the test font builds");
    assert_eq!(db.add_font(font), 1);
    let face = db.face(FAMILY, "Regular").expect("the test font is registered");
    (db, face)
}

fn in_test_font() -> CharStyle {
    CharStyle { font_family: FAMILY.into(), font_style: "Regular".into(), ..style(20.0) }
}

/// Each glyph of `t`: its font, its glyph id and the bytes of its cluster.
fn glyphs(db: &FontDb, t: &TextObject) -> Vec<(u32, u32, usize, usize)> {
    layout(db, t).glyphs.iter().map(|g| (g.font_id, g.gid, g.byte, g.len)).collect()
}

#[test]
fn a_decomposed_accent_is_drawn_with_the_fonts_composed_letter() {
    let (db, face) = db_with(&[('e', 'e'), ('é', 'é'), ('É', 'É')]);
    let typed = in_test_font();
    let capitals = CharStyle { all_caps: true, ..typed.clone() };
    for (st, letter) in [(&typed, 'é'), (&capitals, 'É')] {
        for text in ["é", "e\u{301}"] {
            let expected = [(face.id(), face.glyph_for(letter), 0, text.len())];
            assert_eq!(glyphs(&db, &point(text, st.clone())), expected, "{text:?} as {letter}");
            assert_eq!(undrawn_chars(Some(&face), text, st), Vec::<char>::new(), "{text:?} as {letter}");
        }
    }
    // The font has no ê: the whole letter falls back.
    assert!(glyphs(&db, &point("e\u{302}", typed.clone())).iter().all(|g| g.0 != face.id() && g.1 != 0));
    assert_eq!(undrawn_chars(Some(&face), "e\u{302}", &typed), ['\u{302}']);
}

/// An accent in a color of its own needs its own glyph, so the letter falls back with it.
#[test]
fn an_accent_in_its_own_color_is_not_composed() {
    let (db, face) = db_with(&[('e', 'e'), ('é', 'é')]);
    let typed = in_test_font();
    let mut t = point("e\u{301}e", typed.clone());
    let red = CharStyle { fill: Paint::solid(Color::rgb8(200, 30, 30)), ..typed };
    t.runs.push(TextRun { text: "\u{301}".into(), style: red, ..t.runs[0].clone() });
    let layout = layout(&db, &t);
    let [composed, letter, accent] = layout.glyphs.as_slice() else { panic!("expected three glyphs") };
    assert_eq!((composed.font_id, composed.gid), (face.id(), face.glyph_for('é')));
    assert_eq!((letter.run, accent.run), (0, 1));
    assert!([letter, accent].iter().all(|g| g.font_id != face.id() && g.gid != 0));
    assert_eq!(undrawn_in_text(&t, |_| Some(face.clone())), ['\u{301}']);
}

#[test]
fn a_variation_selector_keeps_a_letter_from_decomposing() {
    let (db, face) = db_with(&[('e', 'e'), ('ê', 'e'), ('ẹ', 'e'), ('ệ', 'e'), ('\u{302}', 'e')]);
    let drawn = glyphs(&db, &point("ê\u{323}\u{FE0F}", in_test_font()));
    assert!(!drawn.is_empty());
    assert!(drawn.iter().all(|g| g.0 != face.id() && g.1 != 0));
}

#[test]
fn a_joiner_is_left_out_of_missing_characters_without_a_face() {
    let text = "e\u{301}\u{200D}";
    let st = in_test_font();
    assert_eq!(undrawn_chars(None, text, &st), ['e', '\u{301}']);
    assert_eq!(undrawn_in_text(&point(text, st), |_| None), ['e', '\u{301}']);
}

/// The fallback font can be one with the composed letter alone. No bundled font has Balinese letters.
#[test]
fn a_fallback_font_with_only_the_composed_letter_draws_it() {
    let (db, face) = db_with(&[('\u{1B06}', 'A')]);
    let text = "\u{1B05}\u{1B35}";
    let drawn = glyphs(&db, &point(text, style(20.0)));
    assert_eq!(drawn, [(face.id(), face.glyph_for('\u{1B06}'), 0, text.len())]);
}

/// The first font loaded with the mark has no letter, and only the parts of the typed letter lead to
/// the font that draws both.
#[test]
fn a_fallback_font_is_found_by_the_parts_of_a_letter() {
    let (db, mark_only) = db_with(&[('\u{1B02}', 'a')]);
    let mapping = [('\u{1B05}', 'A'), ('\u{1B35}', 'b'), ('\u{1B02}', 'c')];
    let font = remapped_source_sans("Letter Parts Test", "LetterPartsTest-Regular", &mapping).expect("the test font builds");
    assert_eq!(db.add_font(font), 1);
    let parts = db.face("Letter Parts Test", "Regular").expect("the test font is registered");
    let drawn = glyphs(&db, &point("\u{1B06}\u{1B02}", style(20.0)));
    let gids: Vec<u32> = drawn.iter().map(|g| g.1).collect();
    assert_eq!(gids, ['\u{1B05}', '\u{1B35}', '\u{1B02}'].map(|c| parts.glyph_for(c)));
    assert_ne!(parts.id(), mark_only.id());
    assert_eq!(drawn.iter().map(|g| g.0).collect::<Vec<_>>(), [parts.id(); 3]);
}

/// Characters that show nothing stay with the letters beside them in a font with no glyph for them.
#[test]
fn hidden_characters_stay_in_a_font_without_them() {
    let (db, face) = db_with(&[('e', 'e'), (' ', ' ')]);
    let text = "e\u{180B}e\u{200B}e\u{2060}e\u{34F}";
    let drawn = glyphs(&db, &point(text, in_test_font()));
    assert_eq!(drawn.iter().filter(|g| g.1 == face.glyph_for('e')).count(), 4);
    assert!(drawn.iter().all(|g| g.0 == face.id()), "{drawn:?}");
    assert_eq!(undrawn_chars(Some(&face), text, &in_test_font()), Vec::<char>::new());
}

/// A word joiner keeps its line together in a font that has no glyph for it and none for a space,
/// which would stand in for it.
#[test]
fn a_word_joiner_keeps_a_line_together_in_a_font_without_a_space() {
    let (db, _) = db_with(&[('a', 'a'), ('-', '-')]);
    let lines = |text: &str| {
        let mut t = area(text, in_test_font(), Rect::new(0.0, 0.0, 38.0, 200.0), Justify::Left);
        t.para.composer = Composer::SingleLine;
        layout(&db, &t).lines.iter().map(|l| text[l.start..l.end].to_string()).collect::<Vec<_>>()
    };
    assert_eq!(lines("a-a-a"), ["a-a-", "a"]);
    assert_eq!(lines("a-a-\u{2060}a"), ["a-", "a-\u{2060}a"]);
}

#[test]
fn a_hidden_character_between_fallback_letters_uses_the_fallback_font() {
    let (db, _) = db_with(&[('e', 'e'), (' ', ' '), ('\u{2060}', ' ')]);
    let mapping = [('\u{1B05}', 'A'), (' ', ' ')];
    let font = remapped_source_sans("Fallback Space Test", "FallbackSpaceTest-Regular", &mapping).expect("the test font builds");
    assert_eq!(db.add_font(font), 1);
    let face = db.face("Fallback Space Test", "Regular").expect("the test font is registered");
    for text in ["\u{1B05}\u{200B}\u{1B05}", "\u{1B05}\u{2060}\u{1B05}"] {
        let drawn = glyphs(&db, &point(text, in_test_font()));
        assert_eq!(drawn.len(), 3);
        assert_eq!(drawn.iter().filter(|g| g.1 == face.glyph_for('\u{1B05}')).count(), 2);
        assert!(drawn.iter().any(|g| g.2 == '\u{1B05}'.len_utf8()), "{drawn:?}");
        assert!(drawn.iter().all(|g| g.0 == face.id()), "{drawn:?}");
    }
}

#[test]
fn every_composer_uses_the_fonts_composition_rules() {
    // A Standard composer sets Arabic glyph by glyph.
    let (db, face) = db_with(&[('\u{622}', 'A')]);
    let text = "\u{627}\u{653}";
    for composer in [Composer::EveryLine, Composer::StandardEveryLine] {
        let mut t = point(text, in_test_font());
        t.para.composer = composer;
        assert_eq!(glyphs(&db, &t), [(face.id(), face.glyph_for('\u{622}'), 0, text.len())], "{composer:?}");
    }

    let db = FontDb::with_font_dirs(vec![]);
    let info = FileFontInfo { family: FAMILY.into(), style: "Regular".into(), ..Default::default() };
    let letters = ['\u{09A1}', '\u{09BC}', '\u{09BF}'].map(|ch| FileGlyph { ch, outline: kurbo::BezPath::new(), advance: 600.0 });
    assert_eq!(db.add_font(build_file_font(&info, &letters).unwrap()), 1);
    let face = db.face(FAMILY, "Regular").unwrap();
    // Keep the Bengali cluster in the test face.
    db.set_system_fallback(false);
    db.write_faces().retain(|f| f.id() == face.id());
    let parts = ['\u{09A1}', '\u{09BC}'].map(|c| face.glyph_for(c));
    let mut t = point("\u{09DC}\u{09BF}", in_test_font());
    for composer in [Composer::EveryLine, Composer::StandardEveryLine] {
        t.para.composer = composer;
        let drawn = glyphs(&db, &t);
        assert!(drawn.iter().any(|g| g.1 == 0), "{composer:?}: {drawn:?}");
        assert!(drawn.iter().all(|g| g.0 == face.id() && !parts.contains(&g.1)), "{composer:?}: {drawn:?}");
    }
}

/// A joiner after a letter that a Standard composer draws composed shows nothing, also in a font
/// without a space, whose missing-glyph box it would take.
#[test]
fn a_joiner_after_a_composed_letter_shows_no_box() {
    let (db, face) = db_with(&[('\u{622}', 'A')]);
    let text = "\u{627}\u{653}\u{200D}";
    let mut t = point(text, in_test_font());
    t.para.composer = Composer::StandardEveryLine;
    assert_eq!(glyphs(&db, &t), [(face.id(), face.glyph_for('\u{622}'), 0, text.len())]);
}
